# Dwarpal design

## Goals

- **Small, readable core.** Every decision (route, auth, limit) is plain Rust
  with unit tests; the engines (`fastcore`, or Pingora) only move bytes and
  run the request lifecycle.
- **Secure by default.** Hashed keys, constant-time compare, credentials never
  forwarded upstream, identity headers set only by the gateway, nothing
  sensitive in logs.
- **One config file**, checked completely at startup.
- **Room to grow** into AI-aware traffic control and payments-grade security
  without a rewrite.

Non-goals so far: a database. Config stays one file per gateway; a fleet
shares it through a store (see Fleets below).

## Engines

`server.engine` picks how requests are served.

- **`core` (default):** Dwarpal's own proxy core in `src/fastcore.rs`,
  designed like NGINX. One worker thread per CPU core, each with its own
  listening socket (`SO_REUSEPORT`, so the kernel spreads connections), its
  own single-threaded runtime and its own upstream connection pool. HTTP/1.x
  is parsed with `httparse`; the head and a small body go out in one write.
  Bodies with `Content-Length` and chunked bodies are streamed both ways;
  requests with both `Content-Length` and `Transfer-Encoding`, conflicting
  lengths, a repeated or unknown `Transfer-Encoding`, or more than one `Host`
  are refused, to block request smuggling. It reads the same live config as
  the admin API, so changes apply at once. It connects to upstreams over TLS
  with rustls (the system's trusted certificates, or `SSL_CERT_FILE`), keeping
  TLS and plain connections in separate pools, and after a `101` answer to an
  upgrade request it passes bytes both ways untouched (WebSocket). With
  `[server.tls]` each worker also accepts HTTPS on its own `SO_REUSEPORT`
  socket (rustls, TLS 1.2 and 1.3, a 10 second handshake limit) and sets
  `x-forwarded-proto` to `https`. Clients that pick HTTP/2 there (ALPN) get
  it from the `h2` crate: each stream is written out as an HTTP/1.1 request
  head and goes through the same checks as HTTP/1 (routing, keys, limits,
  the smuggling checks), then to the upstream over HTTP/1.1 from the same
  pool, or over HTTP/2 for `http2` upstreams (see HTTP/2 upstreams and
  gRPC below). Split cookies are joined again, and a body with no length goes up
  chunked. With `http3 = true`, each worker also has its own `SO_REUSEPORT`
  UDP socket and QUIC endpoint (`quinn`, TLS 1.3), and HTTP/3 requests
  (`h3`) take the same path as HTTP/2. The kernel sends every packet from
  one client address to the same socket, so connection migration is off. Pingora's server still runs the admin API, health
  checks and signal handling.
- **`pingora`:** the `ProxyHttp` implementation in `src/proxy.rs`, described
  below. In the benchmarks in `bench/` it
  served about 40% as many requests per second as the core on the same
  machine.

## Why Pingora

Pingora is Cloudflare's Rust framework for building proxies, released under
Apache 2.0. It gives a multi-threaded async server, HTTP/1 and HTTP/2,
connection pooling, load balancing and health checks, and graceful restarts.
Dwarpal adds the gateway logic on top. Using it as a library dependency keeps
Dwarpal's own code original and its license simple.

Some Pingora APIs are still marked as changing between releases, so the
version is pinned in `Cargo.toml` and `Cargo.lock`.

## Architecture

```
client ──▶ Pingora HTTP service ──▶ Gateway (ProxyHttp)
                                     │
                                     ├─ request_filter
                                     │    request id → health path → Router
                                     │    → KeyStore (auth) → RateLimiter
                                     │    (answers 404/405/401/403/429 itself)
                                     ├─ upstream_peer
                                     │    route → upstream → LoadBalancer (round robin)
                                     ├─ upstream_request_filter
                                     │    strip prefix, remove key + consumer header,
                                     │    set consumer, x-request-id, x-forwarded-*
                                     ├─ response_filter
                                     │    x-request-id, RateLimit-* headers
                                     └─ logging
                                          one JSON access log line

background service: health checker (each upstream on its own interval)
admin service (own listener): dashboard + /api, behind the admin token
```

### Live config and reload

Everything built from one config (router, key store, a load balancer per
upstream) lives in a `Runtime`. The current runtime sits in an `ArcSwap`;
each request takes one `Arc` when it starts, so a change never alters the
rules halfway through a request, and in-flight requests finish on the old
runtime.

A change (from the admin API or a file reload) runs under one lock:
copy the config, apply the change, validate it fully, refuse it if the
listen addresses changed, build the new runtime, check the health of new
upstreams, save the file (temp file, then rename), then swap. Any failure
leaves the running gateway untouched. Rate-limit buckets and traffic
counters live outside the runtime, so they survive changes.

Upstreams whose config is unchanged keep their load balancer, with its
health state, so a change only resolves and checks the upstreams it touches.
Name lookups run on a blocking thread, and the first check of new upstreams
runs all at once, waiting at most 5 seconds.

The gateway keeps the SHA-256 of the config file as it last read or wrote
it. An admin change is refused (409 `config_file_changed`) if the file no
longer matches, so hand edits are never overwritten; reloading takes them in
and clears the refusal. A save keeps the file's permissions and writes
through a symlink.

A fleet's gateways also take changes from their site's store; see Fleets.

Upstream targets given as host names are looked up again every
`dns_refresh_secs` (default 30) by a background task, on a blocking
thread. When an upstream's addresses change, a new runtime is built under
the same write lock with a new balancer for that upstream only (its health
and breaker state start over, and it is checked before going live); the
config and the file stay as they are. A lookup that fails keeps the old
addresses. The new runtime is dropped if the config changed meanwhile, and
the next round looks again.

### Fleets and disaster recovery

`src/cluster.rs`. Each site has a store (Redis or Valkey) with three keys:
`tag` (`epoch.version.role`), `state` (the config as TOML, with its epoch,
version, role, writer and an HMAC-SHA256 over all of it with the fleet's
secret) and `nodes` (a hash of heartbeats).

- **A change** runs the usual apply (validate, build, check new upstreams),
  then writes `state` with a compare-and-set on `tag` (a Lua script), then
  saves the file and goes live. A gateway that hasn't picked up the latest
  version yet, or loses the race, gets 409 `cluster_changed`; a store that
  can't be reached refuses the change (503), so no gateway drifts alone.
- **Sync**, every `sync_secs`: read `tag`; on a new one read `state`, check
  the signature, parse and validate, and take this machine's own parts
  (`[server]`, `[metrics]`, `[tracing]`, `[rate_limit_store]`, `[cluster]`,
  and the listen and TLS settings of `[admin]` and `[portal]`) from the
  running config. If the result differs it is applied like a reload and
  saved, unless the file was edited by hand meanwhile. A config older than
  one this gateway just wrote is dropped. Then the heartbeat is written and
  both sites' heartbeats read for the fleet view.
- **At start** a gateway reads its site's store on a runtime of its own and
  starts with that config if it is good, so it never serves an old one.
- **Standby**: before its own store, each gateway reads the peer store; a
  newer primary config is copied, re-signed, into its own store with the
  same compare-and-set (one gateway of the site wins, the rest see it
  done), and then picked up as above. Changes are refused.
- **Promote** writes the site's own store as primary with epoch
  `max(own, peer) + 1` and the newest config either has, then, if the peer
  store answers, rewrites it as standby with that epoch. A primary that
  reads a peer primary with a higher epoch marks its own site standby, so
  an old primary that comes back, or was only cut off, steps down by
  itself.
- **Idempotency keys** go to the site's store too: a Lua script claims a new
  key and counts it against the caller's quota, and its answer (or unknown, or free) is written there afterwards,
  so another gateway answers a retry the same way. Four connections are
  used in turn; after a failure the store is skipped for 5 seconds and
  each gateway uses its own keys.

### Certificates

`src/certs.rs` keeps the HTTPS certificate behind a rustls certificate
resolver that every TLS listener asks on every handshake (the core
engine's TCP and QUIC listeners, the Pingora engine's, and HTTPS on the
admin and metrics listeners), so a new certificate is used from the next
connection on. The proxy's certificate is loaded once, and
`server_certificate = true` on `[admin.tls]` or `[metrics.tls]` shares it.

- **Files:** checked every 10 seconds; a changed pair that loads replaces
  the old one, and one that fails is logged and ignored.
- **ACME:** a background thread with its own runtime (`instant-acme`)
  keeps an account and the certificate in `cache_dir`, written owner-only.
  It starts from the cached certificate, or a self-signed placeholder until
  the first one is issued, and renews once a third of the lifetime is left
  (30 days for Let's Encrypt's 90-day certificates), retrying with backoff
  from 30 seconds to 30 minutes. Three challenges:
  - **HTTP-01** (default): both engines answer
    `/.well-known/acme-challenge/` on the plain listener, which the
    certificate authority reaches on port 80.
  - **TLS-ALPN-01** (core engine): the HTTPS listener also offers ALPN
    `acme-tls/1`; a handshake that asks for it gets a self-signed
    certificate carrying the key authorization's digest (RFC 8737) and is
    then closed. Pingora's listener cannot offer that ALPN, so the config
    refuses it there.
  - **DNS-01**, the only one that can get wildcards: `src/dns.rs` adds
    `_acme-challenge` TXT records through Cloudflare's, Route 53's or
    DigitalOcean's API or the operator's own program, waits
    `propagation_secs`, and removes them
    when the order ends, however it ends. `tests/acme/pebble.sh` checks
  the whole flow against Pebble, Let's Encrypt's test server, in CI, for
  each challenge (DNS-01 with a wildcard, through Pebble's test DNS
  server) and each engine.

### Metrics

`[metrics]` opens a listener that answers `GET /metrics` in Prometheus's
text format, with no token, so it is loopback-only unless
`allow_remote = true`. Every series is read from the counters the admin
dashboard already keeps (`src/stats.rs`); the one cost per request is a
latency histogram bucket. Requests in flight come from the core engine's
own count; the Pingora engine has none to report.
External authorization services add their own counters and call latency
histogram, by service, kept in `extauth::Counters`; token introspection
endpoints likewise, in `introspect::Counters`.

### Tracing

`[tracing]` turns on OpenTelemetry tracing (`src/otel.rs`). Each request
gets one server span. A client's W3C `traceparent` is continued when there
is exactly one valid copy (its sampling flag decides), and `tracestate` is
passed on; otherwise a new trace starts, sampled at `sample_ratio`. The
upstream gets a `traceparent` whose parent is the gateway's span, so its own
spans hang under it. Health checks and ACME challenges get no span.

Finished spans go into a bounded queue (4,096) and one background thread
sends them to the collector as OTLP/HTTP JSON, in batches of up to 512, at
least once a second, over a fresh connection each time. A full queue drops
spans rather than slow a request; dropped, sent and failed spans are counted
in `dwarpal_trace_spans_total`. Ids come from a per-thread wyrand generator
seeded from the OS, which is fast and unique enough for trace ids but not
meant to be unguessable. A hand-written exporter keeps the OpenTelemetry SDK
and its gRPC stack out of the build; `tests/otel/jaeger.sh` checks the JSON
against a real Jaeger in CI. Tracing settings need a restart.

### Log shipping

`[[log_sink]]` (`src/logship.rs`) sends each access log entry to HTTP,
syslog, TCP or UDP sinks. Both engines end a request through
`access_log::emit`, which first asks the runtime's sinks which of them take
this request (a per-route table built once per config, then a per-thread
wyrand draw for `sample`). Only when stdout or a sink wants it is the
entry built and serialized, once; the JSON buffer becomes a `Bytes`
without a copy and is shared between sinks by reference count. Each sink
has a bounded `std::sync::mpsc` queue (`queue_max`) and its own thread; a
request only calls `try_send`, so a full queue drops the entry and counts
it instead of waiting. With no sinks the cost is one empty-list check.

The thread batches (HTTP: up to `batch_max`, waiting at most `flush_ms`;
TCP: whatever is queued; UDP: one entry per datagram, so a retry never
sends one twice) and sends with the blocking `http_client` or plain
sockets, retrying 3 times with doubling backoff on connection errors,
timeouts, 5xx, 408 and 429. The sinks live in the `Runtime`. On a reload a
sink whose settings (header values read from `header_files` included) are
unchanged keeps its thread and queue; another one is marked closed when its
last runtime is dropped, sends its queue once without retries (dropping the
rest at the first failure) and ends, so reloads leave no threads behind.
Counters are kept by sink name in a process-wide table so they only go up
across reloads, and `/metrics` shows those of the sinks in use.

### Admin

The admin service is a separate Pingora HTTP service on its own address.
Over plain HTTP its address must be loopback unless `allow_remote` is set;
with `[admin.tls]` it serves HTTPS and may listen anywhere. Static dashboard files need no token and hold no data. `/api` needs
the admin token (hashed in config, compared in constant time), checked before
the request body is read; failed attempts are throttled per client IP with
the same token buckets as the proxy. Each
change writes an `admin_audit` JSON line, hash-chained to the one before
(`src/audit.rs`: `seq`, `prev`, `hash`, HMAC when `admin.audit_key_env` is
set) so edits to the history are detectable. The dashboard is dependency-free
JavaScript under a CSP that allows only its own files.

| Module | Job |
|---|---|
| `config` | TOML types and validation |
| `router` | compile routes, match host/method/path, strip prefixes |
| `auth` | SHA-256 key store, client certificates, Basic users with PBKDF2 and a short cache, consumer groups |
| `hmacauth` | `auth = "hmac"`: draft-cavage signature parsing, signing string, date skew, body digest, replay cache |
| `terminate` | `[route.terminate]` and `[maintenance]`: answers without the upstream, and who still passes |
| `bots` | `[route.bots]`: user-agent regex sets and the built-in list |
| `ratelimit` | token buckets in a concurrent map, bounded memory |
| `otel` | W3C trace context, spans, and the OTLP/HTTP JSON exporter |
| `fastcore` | the `core` engine: workers, HTTP/1.x parsing, pools |
| `proxy` | the Pingora `ProxyHttp` implementation |
| `access_log` | JSON log lines |
| `runtime` | live config, atomic swap, saving, health checker |
| `stats` | per-route counters and recent requests |
| `admin` | admin API, dashboard files, audit log |
| `audit` | the hash-chained change history: record, check, export |

### Routing

Routes are sorted once at startup: exact host, then wildcard host, then any
host; within each group the longest path prefix wins; ties keep config order.
Prefixes match on whole path segments (`/users` matches `/users/1`, not
`/usersx`). If a path matches but no route allows the method, the answer is
405 rather than 404.

A route's `allow_ips` and `deny_ips` (`src/iplist.rs`) are checked right
after the match, before auth: a client in `deny_ips` gets 403, and when
`allow_ips` is not empty only its clients get through. The address checked
is the TCP peer, so behind a load balancer it is the balancer's; an IPv4
address mapped into IPv6 counts as IPv4. Lists are parsed once per config,
and a block with bits past its prefix (`10.0.0.1/8`) is refused as a typo.

### Request shaping

A route's `cors`, `request_headers`, `response_headers`, `rewrite`,
`redirect`, `https_only` and `max_body_bytes` are compiled once per config
into a `shaping::Shape` (`src/shaping.rs`), which both engines ask. Right
after the address checks and before any sign-in, it may answer the request
itself: a redirect, or a CORS preflight (an `OPTIONS` preflight that the
route's methods don't allow is matched by the method it asks about). A
body whose `content-length` is over the limit gets 413 there too; the core
engine reads a chunked body whole up to the limit, and Pingora counts it as
it streams. Header changes come out as the same set/remove lists plugins
produce, merged with a plugin's (the plugin wins), so each engine applies
them where it already applies a plugin's. Names the gateway writes itself
are refused in config. A path rewrite runs on the path after
`strip_prefix`, and its result must pass the same canonical-path check as a
request's.

With `compress`, `Shape::compression` decides per answer from the
request's `accept-encoding` and the answer's type, length and coding. The
core engine then takes the body's own framing off piece by piece, runs
each piece through a flushed brotli or gzip encoder and sends it chunked
(or as HTTP/2 and HTTP/3 data). On Pingora the route turns on Pingora's own
compression module, gzip only (its brotli stream is never finished), and
the same decision turns it off again for an answer it shouldn't touch.

### Body and query transforms

A route's `request_transform` and `response_transform` are compiled once
per config into a `transform::Transform` (`src/transform.rs`): paths
parsed into steps, values turned into the module's own JSON type, and the
`$header.` and `$query.` names the rules use listed, so a request keeps
only those. A route without transform blocks has `None` there and pays
nothing: no body is held, no extra header is looked at. Counters live in a
map by route name, fetched when the config is built, so they survive
reloads and a request only bumps an atomic.

The JSON type keeps an object's keys in order and a number's text as
written (serde_json without `preserve_order` and `arbitrary_precision`
would sort keys and round big numbers), with a depth limit of 128. An
object that repeats a key is refused as not valid: a path follows one
copy, and an upstream that keeps the last (as serde_json does) would read
another, so a `remove` or `set` could miss what the upstream sees. Rules
run remove, rename, set, add; a rename checks first that its new path can
be reached, so a value is never dropped.

A parsed body takes many times its text (a 32-byte node for 2 bytes of
`[0,0,...]`, three times over while a vector doubles), so the parser
charges a request body's nodes and strings to the gateway-wide body
budget (`signing::reserve_body`, 256 MiB, shared with `sign_body`,
idempotency and OpenAPI bodies) in 256 KiB steps as it builds; when the
budget is full the request gets 503. Answers are not charged. A budget
that clients can fill (slow uploads reserve room before they are read)
must never switch an answer's rules off, and refusing would not work
either: Pingora has sent the head before the body is parsed. So an
answer is always held and transformed, bounded per answer by its
`max_bytes` (at most `max_body_bytes`). Whether it passes unchanged
depends only on the answer itself: not JSON, compressed, too large,
invalid. Two copies a transformed request makes are not charged either,
each bounded by the request cap: the client's body, kept for the
idempotency fingerprint, and the rewritten body.

Idempotency keys are fingerprinted on the client's body and target, before
the transform (core keeps the target from before the query rules and a
copy of the body; Pingora keeps a copy of the body and already uses the
client's URI), since a rule may put in a value that differs per request
such as `$request_id`; the signature still covers the rewritten request.
The engines already differed here, and still do: core fingerprints the
target after `strip_prefix` and `rewrite` (as it did before transforms),
Pingora the client's URI. Both are stable across retries.

Requests: right after request header rules (so after sign-in, the OpenAPI
check and plugins), the query rules rewrite the upstream target's query,
after `strip_prefix` and `rewrite`. A JSON request body makes the request
one the gateway holds whole. The core engine reads it in `body_gate`, the
same place `sign_body`, idempotency and OpenAPI bodies are read, with the
transform's cap joining theirs, and writes the head again with the new
length; signing and the idempotency fingerprint see the rewritten body.
Pingora reads it in `request_filter` with replay buffering on (so at most
64 KiB, the replay buffer), keeps the result in `read_body` for signing
and idempotency, and `request_body_filter` sends it in place of the
client's at the end of the body, with `content-length` set in
`upstream_request_filter`.

Answers: the decision is made on the head (status, type, coding, length).
The core engine reads the body into its upstream buffer after the head
without taking it (`hold_body`), so an answer that grows past the cap, or
isn't valid JSON, is then sent from that buffer as if nothing had
happened. A rewritten one gets a new head in the buffer (new length, no
chunking, weak ETag), parsed again, so the OpenAPI answer check, the
cache recorder, idempotency, compression and HTTP/1.1, HTTP/2 and HTTP/3
writers all carry on unchanged with the new answer. Pingora decides in
`upstream_response_filter`, drops `content-length` (the head goes before
the body) and holds the pieces in `upstream_response_body_filter`, before
the cache, idempotency and OpenAPI taps there and before the compression
module, releasing what it holds as it is once it passes the cap. Pingora
hands an HTTP/2 upstream's body on without an end mark when trailers
follow, so a held answer could be lost there; config refuses a
`response_transform` to an `http2` upstream on that engine. Routes with a
response transform drop `accept-encoding` upstream so answers come back
unencoded; compressed ones are passed on and counted.

### Health checks

Each upstream with `health_check_interval_secs` above 0 is checked in the
background. The check opens a TCP connection, or, with `health_check_path`,
sends `GET <path>` with the upstream's TLS settings and passes on 2xx or
3xx. With `health_check_grpc_service` (`http2` upstreams) it calls
`grpc.health.v1.Health/Check` over HTTP/2 and passes on `SERVING` with
`grpc-status` 0; the request and answer protobufs are a few bytes each, so
they are written and read by hand (`src/grpc.rs`) rather than with a
protobuf library. A target must fail `health_check_failures` checks in a row to be taken
out and pass `health_check_successes` in a row to come back. A target out
of service gets no requests and no retries; when every target is out the
route answers 503. Both engines share the same checker.

### Picking a target

Each upstream keeps one Pingora `LoadBalancer`, which owns the resolved
targets, their weights and their health checks. `balance = "round_robin"`
(the default) is that balancer's weighted round robin, unchanged.
`least_connections` and `hash` pick from the same targets and health in
`src/balance.rs`:

- `least_connections` counts requests in flight per target, from the first
  byte sent until the answer has been passed on, and picks the lowest
  count for the target's weight. The scan starts one place further on for
  each request, so ties spread out. Only these upstreams pay for the count.
- `hash` places each target on a ring, 160 points for the heaviest target
  and fewer in proportion for lighter ones, with FNV-1a, so every gateway
  sends a key to the same target. A request goes to the first point at or
  after its key's hash, or on round the ring past targets that are down.
  Losing a target moves only the keys it had. A request with no key (the
  header or cookie is missing) goes round robin.

Retries pick another target the same way, skipping the ones this request
tried; a retried hash request is not sticky.

### Circuit breaker

Health checks find a dead target every few seconds; the circuit breaker
reacts to the requests themselves, like Envoy's outlier detection. Each
target counts failed requests in a row: a connection error, a timeout or
an answer in `failure_statuses`. At `failures` its circuit opens and it is
passed over for `open_secs`, and a `circuit_open` line goes to stdout. When
it comes back it is on probation: one failure opens it again, for
`open_secs` times the number of openings in a row (at most ten), and one
success closes it for good. Answers to requests that were already in flight
when it opened are ignored.

The breaker never opens more than `max_open_percent` of the targets, so an
upstream with one target is never opened, and when every closed target is
down or tried, an open one is used rather than answering 503. The fast core
counts in `exchange` for every try; the Pingora engine counts in
`fail_to_connect`, `error_while_proxy` (not when Pingora only replaces a
pooled connection the target had closed) and `upstream_response_filter`.
An upstream without `circuit_breaker` pays nothing.

### Idempotency keys

`src/idempotency.rs` keeps, per route and consumer (`api_key:alice`,
`jwt:<issuer>:sub`, or `ip:<peer>` on an open route), each key's request
fingerprint (SHA-256 over method, path and query, body) and state: in
progress, done with the answer, or unknown. A request with a key is read
whole first, like `sign_body` (on the Pingora engine, up to 64 KiB). Then:

- a new key is marked in progress and the request goes on; the answer's
  status, end-to-end headers and body are teed off as they pass to the
  client (the fast core through the same tap the LLM token counter uses,
  Pingora in `upstream_response_body_filter`), and kept once the body is
  through;
- the same key and fingerprint is answered from the kept answer with
  `idempotent-replayed: true`;
- a different fingerprint gets 422, a key in progress 409.

The failure cases are what make it safe for payments. If no target could
be connected to (refused, connect timeout, no healthy target) nothing was
sent, so the key is freed and a retry goes through. Any other failure
after the request was sent (a read timeout, a reset mid-answer, an answer
too large to keep) marks the key unknown, and retries get 409 until it
expires: the upstream may have carried the request out, and only the
client can find out. A dropped ticket defaults to unknown, so a panic or
cancelled task can never free a key that reached the upstream.

The store holds at most 1,000,000 keys and 256 MiB of answers. A key is
never dropped before its TTL, because a dropped key lets a retry through a
second time: when the store is full a new key is refused with 503 until
old ones expire, and an answer with no room left is not kept, so its key's
outcome is unknown. Each caller (route and consumer, or client address
past trusted proxies) has its own quota, `max_keys_per_caller`, past
which it gets 429, so one caller can't fill the store for everyone. An
upstream 429 or 503 frees the key. Tickets carry their entry's sequence
number, so a request that outlives its TTL never changes a newer entry
for the same key. It lives in `Shared`, so a config reload keeps it, and in
one gateway's memory: a fleet needs a consumer's requests on one gateway
until keys can be shared.

### Canary releases and mirroring

A route's `canary` is decided once per request, before a target is
picked: a forcing header wins; then a `sticky_on` key's FNV-1a hash mod
100, or, without one, a turn counter (turn × 37 mod 100, so 10% is every
tenth request rather than ten in a row). The rest of the request, signing,
`sign_body`, retries, the circuit breaker, runs against the upstream
chosen. A canary with no healthy target is skipped, so a broken release
never takes traffic down. LLM routes pick upstreams by model and refuse
`canary` and `mirror`.

`mirror` copies GET, HEAD and OPTIONS requests without a body, on both
engines; a request that changes something is never copied, since a mirror
that shares data with the real upstream would carry it out twice. The copy
is the request as sent upstream, rewritten to `connection: close` and
marked `x-dwarpal-mirror: 1`, without `x-dwarpal-signature` (made for the
route's own upstream, so a test system could replay it there) and, for a
TLS mirror, with the mirror's own name as `host`. It goes to a target of
the mirror upstream on a spawned task with a 30 s limit; the answer is read
and dropped. A global cap of 256 copies in flight means a slow mirror sheds
copies instead of holding memory. A copy is made once per request, not per retry.

### Upstream timeouts and retries

Each upstream sets `connect_timeout_ms` (TCP and TLS together) and
`read_timeout_secs` (the response head, and each read of the body after
it). A timeout answers 504, any other upstream failure 502.

`retries` is how many other targets of the same upstream a request may try.
A target that can't be connected to is skipped for any request, since
nothing reached it. A target that took the request and failed before any
response byte is skipped only for GET, HEAD and OPTIONS with no body, so a
POST is never sent twice. Each retry goes to a healthy target this request
has not tried; with one target there is nothing to retry. Separately, a
pooled connection the upstream had closed is replaced by a fresh one to the
same target, as before.

### HTTP/2 upstreams and gRPC

`http2 = true` on an upstream makes both engines speak HTTP/2 to it: by
ALPN over TLS, or cleartext with prior knowledge (h2c).

On Pingora this is Pingora's own HTTP/2 client (the peer's HTTP version is
set to 2 only, up to 100 streams per connection).

On the core engine (`src/fastcore/h2up.rs`) each worker keeps one
connection per target, driven by its own local task, and opens a stream
per request; a connection that fails or is closing is dropped from the pool
and replaced on the next request (a pooled one up to twice, as for
HTTP/1.1). The rest of the core keeps writing and reading HTTP/1.1, and
`h2up` translates: the head `prepare` wrote becomes the HTTP/2 request
(`host` becomes `:authority`, hop-by-hop headers go, `te: trailers` is
added), the body, as HTTP/1.1 framed it, goes out as DATA frames as fast as
the upstream's flow control allows, and the answer reads back as an
HTTP/1.1 response: as is when it has a length, otherwise chunked with the
HTTP/2 trailers as the chunked trailer section. A gRPC answer with a body is
always chunked, its length dropped, since only a chunked body carries the
trailers that hold `grpc-status`. An HTTP/1.1 client gets
that response as it is; for HTTP/2 and HTTP/3 clients the chunked trailers
become trailers again. So all the response handling (plugins, shaping,
idempotency, LLM accounting) is the same code for both kinds of upstream.

For HTTP/2 and HTTP/3 clients a request with a body is sent both ways at
once: a task of its own copies the client's body up while the answer comes
down, as bidirectional gRPC streams need, and is stopped when the answer
ends. HTTP/1.1 clients send their body first, then read the answer.

`server.h2c = true` accepts cleartext HTTP/2 on the plain listener: the
core engine peeks at the first 24 bytes of each connection for the
HTTP/2 preface (off: no peek at all), Pingora uses its own `h2c` option.

A request with `content-type: application/grpc` (not gRPC-Web) is marked
as gRPC. Refusals the gateway makes itself (no route, keys, limits, no
healthy target, upstream failures) then go out as gRPC's trailers-only
answer: HTTP 200 and `grpc-status`, `grpc-message` in a head that ends the
stream, with the HTTP status mapped as gRPC's own table does, except that
429 and 413 are `RESOURCE_EXHAUSTED`. On Pingora that head is written to
the HTTP/2 stream directly, because Pingora's session drops the
end-of-stream flag on a head. Every gRPC answer's `grpc-status` is in the
access log. gRPC-Web requests get the same refusals, with their own
content type.

gRPC-Web (`grpc_web`, `src/grpc.rs`) is a change of framing on the way
through, so it streams. Going up, the content type becomes
`application/grpc` and a `-text` body is base64-decoded as it comes, one
4-character group at a time so padded pieces decode too. Coming down, the
content type becomes the client's flavour, a `-text` answer is encoded
with up to two bytes held back, and the trailers become the body's last
message (flag 0x80). On the core engine this sits in `h2up` (the request
side in `H2Send`, the answer side in `H2Recv`, which then writes a chunked
body with no trailer section); on Pingora in the body and trailer filters,
where `response_trailer_filter` returning bytes makes them the last body
chunk. A trailers-only answer keeps its status in the head.

JSON transcoding (`grpc_json`, `src/grpc_json.rs`) is not done in the
stream. The HTTP status depends on `grpc-status`, which comes in the
trailers after the head would already have gone, and a `GET` has no body
for the engines to carry the message in. So after routing, sign-in and
limits the gateway reads the JSON body whole, builds the message
(`prost-reflect` over the descriptor set), and makes the call itself with
its own HTTP/2 client (one connection per target, shared by all workers,
another target tried when one can't be reached, health and in-flight
counts kept as for proxied requests); then it answers with the whole
reply as JSON. Bindings are sorted most specific first at load: templates
without `**`, then more literal segments.

### Auth

Config holds `key_sha256`, never a plain key. On each request the presented
key is hashed and compared to every stored hash with a constant-time compare,
so timing does not reveal which key, if any, matched. API keys are long random
secrets, so a fast hash is the right tool; passwords would need a slow one.

JWTs (`src/jwt.rs`) are checked with `ring`, without a JWT library. The
issuer is picked by the token's `iss`, and the algorithm must match the
issuer's key: a JWKS key's own `alg` and type, or HMAC only for an issuer
configured with a shared secret, and never from a JWKS. That rules out
`alg: none` and the HMAC-with-a-public-key trick. A `crit` header, a missing
`exp`, or a `sub` that could not be passed on safely in a header is refused.
JWKS URLs are fetched by a background thread (every 10 minutes, every 30
seconds after a failure) and shared across config reloads.

Mutual TLS pins each client by the SHA-256 of its leaf certificate, after
rustls has checked the chain against `client_auth.ca_file`. The core engine
takes the fingerprint from the TLS session (and from QUIC's peer identity
for HTTP/3); the Pingora engine from its TLS digest, which is the same
SHA-256. A CA alone admits no one: every client must also be listed.

HTTP Basic (`auth = "basic"`, `auth::BasicStore`) is the one mode with a
real password, so it is the one with a slow hash: PBKDF2-HMAC-SHA256 from
`ring` (no new crate; bcrypt and argon2 are not in the tree), stored as a
PHC string `$pbkdf2-sha256$i=<n>$<salt>$<hash>`, 10,000 to 10,000,000
iterations, 600,000 from `dwarpal hash-password`. `ring::pbkdf2::verify`
compares in constant time, and an unknown user is checked against a dummy
hash with the iteration count most users have (the higher on a tie), so a
wrong name costs what a wrong password does. With mixed counts, a user
whose count differs from the dummy's takes a different time and its name
can be told apart; one count for all users (the `hash-password` default)
avoids that. The header parser (`auth::parse_basic`) takes the
scheme in any case, base64 with or without padding, and splits at the first
colon, so passwords may hold colons; non-UTF-8, no colon or an empty user is
malformed. The decoded bytes are zeroed when dropped.

A slow hash on every request would make each request cost a fraction of a
CPU second, and wrong passwords a cheap way to burn the gateway's CPU. So:

- A credential that checked out is remembered for 60 seconds in a
  `DashMap` keyed by HMAC-SHA256 of `user:password` under a random key made
  with the store, so memory holds nothing a password can be guessed from
  offline. At most 10,000 entries; when full, expired ones are dropped, and
  if none are, the new one is not kept. Wrong passwords are never kept.
  A hit costs a base64 decode into one small buffer, one HMAC and one
  sharded map read, and no syscall.
- A miss runs the hash on tokio's blocking pool (`spawn_blocking`), so no
  core-engine worker or Pingora thread stalls, under one process-wide
  semaphore of half the cores (1 to 16). A request that waits 2 seconds for
  a permit gets `503 busy` with `retry-after: 1`; a flood of guesses takes
  at most those cores. When every permit is taken, a client address (as
  rate limits key it, IPv6 by /64) that already has half the permits'
  worth of checks under way doesn't join the queue: it polls (every 5 ms,
  backing off to 50 ms) for a permit that is free with nobody queued
  (tokio's semaphore hands a freed permit to the queue first), for up to
  the same 2 seconds. So one
  address flooding guesses can't keep the others waiting, while an app
  sending parallel sign-ins, or many users behind one proxy, still gets
  every permit the others leave.
- The route's `ip_rate_limit` is checked before any of this, and the 401s
  count for attack detection's brute-force threshold (which can block the
  address) and `dwarpal_auth_failed_total`, as for the other modes.

The store is an `Arc` in the `Runtime`. `Runtime::build_renewing` hands the
previous runtime's store on when `basic_auth_users` is unchanged, so DNS
refreshes (every 30 s by default), key edits, certificate and secret
renewals and cluster sync keep the cache. Any change to the users builds
a new store with a new key and an empty cache, so a removed user or changed
hash takes effect at once. The hash's semaphore permit moves into the
blocking closure, so a request dropped mid-hash keeps its slot until the
hash ends. On `basic` routes
both engines drop the `Authorization` header from the upstream request,
from plugins' view of the request and from gRPC JSON calls' metadata,
unless `forward_credentials` is set; the user is the consumer
(`x-consumer-auth: basic`, rate limits under `basic:<name>`).

Consumer groups (`groups` on API keys, Basic users, client certificates
and JWT issuers, plus a JWT's `groups_claim`, at most 64 from a claim) are
checked once a consumer has signed in and passed its own `routes`, in
`auth::check_groups`: `deny_groups` first, then `allow_groups`. A route
with neither list returns at once, so it costs nothing; a JWT's claim is
read only when its issuer has `groups_claim`. Both engines keep a borrowed slice of
the consumer's groups rather than cloning them. Consumers an ext_auth service names carry no
groups, so config validation refuses group lists on `ext` routes. The check
runs after every sign-in, the ext call included, in both engines.

External authorization (`src/extauth.rs`, `auth = "ext"`) runs in the
same place as the other sign-ins in both engines: after the address lists,
attack blocks, `ip_rate_limit` and the early shaping answers (redirects,
CORS preflights, body size), and before the consumer's rate limit, plugins
and request shaping. The core engine's `prepare` is already an async
function (plugins wait in it), so the call is one more `await` there, taken
only on `ext` routes: a route without it pays one comparison of its auth
mode, as before. Each route's service is looked up once per config build
(`Runtime::route_ext_auth`, by route index), like shapes and IP rules.

The call itself (`src/fastcore/authcall.rs`) reuses the core's upstream
parts: `connect` (plain TCP or rustls with the same trusted roots),
`read_response_head`, the framing checks that refuse smuggling shapes, and
the body reader, so auth answers are read as strictly as upstream answers.
Both engines use it. Idle connections are kept per thread, as the core
keeps upstream connections per worker: a Tokio socket belongs to the
runtime that opened it, and a thread runs one runtime at a time (a core
worker, or a Pingora service thread). The pool records the runtime's id
(`tokio::runtime::Handle::id`); on a thread found running another runtime
it closes the old connections instead of using them, and connections idle
over 30 seconds are closed when the pool is next touched. A pooled connection found closed before any
answer is replaced once with a fresh one; the auth request has no body, so
sending it again is safe. The whole call, connect included, is bounded by
`timeout_ms`. `http_client.rs` is not used: it blocks, connects per
request and returns no headers. Host names are looked up with Tokio's
resolver only when a new connection is needed and the last answer is over
30 seconds old.

What the upstream gets from an allowed answer is expressed as a plugin
`RequestAction` (headers to set and to remove) that plugins and shaping
then merge into, so the header rules are the engines' existing ones: the
client's copies of every `response_headers` name and of `consumer_header`
are removed, the answer's values set, and the gateway's own headers
(`x-consumer-name`, `x-request-id`, forwarding, signing) can't be set at
all (config validation refuses them). The consumer counts under
`ext:<service>:<name>` for rate limits and `x-consumer-auth: ext:<service>`,
so it never shares a bucket or an identity with an API key of that name.

The optional cache maps a SHA-256 of the auth request head (all of it but
`x-forwarded-for` and the request id) and the trusted client address to
the verdict, for `cache_secs`, in a `Mutex<HashMap>` per service of at most
10,000 entries: when full, expired entries go, and if all are fresh a
tenth are dropped, so no client can empty it by varying its requests.
Keying on the whole head, not only the forwarded credentials, means a
verdict for `GET /a` is never reused for `DELETE /b` or for another
client. The client's own `x-forwarded-for` chain is left out of the key,
so writing a new one each time makes no new entries.

The response cache (`src/cache.rs`) keys signed-in requests by consumer.
An `ext` route whose service named no consumer is signed in with no name,
so the caller is marked `unnamed` and such requests bypass the response
cache unless it is `shared`: the upstream may answer them per user (from a
copied header such as `x-user-id`) through a credential the key doesn't
hold.

Each engine sends the auth service the same `x-forwarded-for` it sends
upstream: the core extends the last header of that name, Pingora the
first. Only 2xx, 401 and 403 answers
without `set-cookie` are kept. Counters (allowed, denied, errors, cache
hits, latency buckets) and an unchanged service's cache carry over config
reloads by service name.

OAuth 2.0 token introspection (`src/introspect.rs`, `auth = "oauth"`,
RFC 7662) sits right after external authorization in both engines, in the
same place among the checks, and is looked up by route index
(`Runtime::route_oauth`) in the same way, so other routes pay one more
auth-mode comparison and nothing else. It sends its call over the same
`authcall` client and pool: the request is a form POST whose head and
body go out in one write, which `authcall::call` takes as one buffer.
Introspection only reads the server's state, so the one resend on a
pooled connection found closed is as safe as for `ext`. The head, with
the client's Basic credentials for `client_secret_basic`, is built once
per config build; per call the gateway only form-encodes the token and
writes the length. The client secret is read when the config loads (so a
reload picks up a new one), kept in that prebuilt head or body tail, and
never in the config the admin API shows or in `Debug` output.

An answer is parsed into `Inactive` or an `Active` token: the consumer
(`consumer_claim`, then `client_id`, then `username`), `exp`, `nbf`,
whether `aud` and `scope` pass the endpoint's `audience` and
`required_scopes`, and the `forward_claims` header values, which must be
valid header values of at most 4 KiB or are left out. The time checks run
on every request, cached answers included, so a cached token is refused
the moment its `exp` passes (with the same 60 s leeway as JWTs) and a
cached not-yet-valid one starts working at its `nbf`. An active answer
that names no consumer is an endpoint failure (503), not a pass: every
allowed request has a consumer, so the response cache keys `oauth`
routes per consumer and needs no `unnamed` case. There is deliberately no
`failure_mode`: an endpoint that can't be asked always denies.

The cache maps an HMAC-SHA256 of the token, under a key drawn from the
system RNG when the cache is made, to the parsed answer. Keying by a plain
hash would let anyone who could read memory or a dump test guessed tokens
against it; the keyed hash can't be checked without the key, and the map
never holds the token. An entry lives `cache_secs`, capped by the token's
`exp`, and an inactive answer at most 10 seconds. Bounds and eviction are
those of the `ext` cache (10,000 entries, a tenth dropped when all are
fresh). The cache (with its key) and the counters carry over reloads that
leave the endpoint's settings unchanged.

Misses for one token are merged: the first request registers a
`tokio::sync::watch` receiver under the token's HMAC in a second map and
keeps the sender in a guard; later requests clone the receiver and wait.
The guard removes the entry when the asking request finishes or is
dropped (a client gone mid-call), and the sender's drop wakes every
waiter, so none can hang. A woken waiter uses the cached answer, or, if
none was kept (the call failed, or the token had already expired), asks
itself in what is left of its `timeout_ms`, so no request waits longer
than that in all. The map only holds tokens being asked about right now.

Both engines remove a client's headers named by a `RequestAction`'s
`remove_headers` or `set_headers` under any spelling (`_` for `-`, any
case; `fastcore::eq_hdr`), since many frameworks read `x_user_id` as
`x-user-id`. This covers `forward_claims` and `ext_auth`'s
`response_headers` and `consumer_header`.

Refusals follow RFC 6750: `401` with `Bearer` when there is no token,
`Bearer error="invalid_token"` for an inactive, expired, not-yet-valid or
wrong-audience one, and `403` with `error="insufficient_scope"` and the
required scopes, precomputed per endpoint. Their outcomes are
`unauthorized` and `forbidden`, as for the other sign-ins, so they count
as failed sign-ins. What the upstream gets is, as for `ext`, a plugin
`RequestAction`: the client's copies of every `forward_claims` header are
removed and the claims set; config validation refuses headers the gateway
writes itself and framing headers. The consumer counts under
`oauth:<endpoint>:<name>` for rate limits, with
`x-consumer-auth: oauth:<endpoint>`.

Consumer groups on `oauth` routes come from the answer's `groups_claim`,
read with the JWT verifier's `claim_groups` (a list of strings or one
space-separated string, at most 64). Both engines put them where a JWT's
groups go, and the route's `allow_groups`/`deny_groups` check runs right
after the oauth block, before the rate limit, in the same order in both.
An endpoint has no static `groups` list (unlike a `[[jwt_issuer]]`), so a
route with group lists whose endpoint has no `groups_claim` is refused in
config: it could only refuse everyone. The groups are part of the cached
answer, so they follow the same cache lifetime as the other claims. The
client's `Authorization` header still goes upstream on `oauth` routes;
`strips_authorization` is true only for `basic` and `hmac` routes.

HMAC request signing (`src/hmacauth.rs`, `auth = "hmac"`) runs where the
other sign-ins do, in both engines, after Basic and before ext_auth.
`hmacauth::Store` holds the `[[hmac_credential]]`s by `key_id`, with their
secrets read (32 bytes or more, like signing secrets) when the runtime is
built. A request is checked in this order, so the cheap refusals come
first and an old capture costs no HMAC: parse `Authorization: Signature`
(quoted values, no escapes, duplicate parameters refused, at most 32
signed headers, 8 KiB), look the key id up, refuse any algorithm but
`hmac-sha256`/`hmac-sha512` (`hmac-sha1` by name), require
`(request-target)` and `date` or `x-date` (and `digest` with
`hmac_validate_body`) among the signed headers, check every signed date
against the route's skew, build the signing string (`name: value` lines;
`(request-target)` is the lower-case method and the target as sent; `host`
is the routed host, so HTTP/2's `:authority` works; repeated headers are
joined with `, `), and `ring::hmac::verify` it, which is constant time.

Replays: `Shared::hmac_replay` (a `hmacauth::ReplayCache`, in `Shared` so it
outlives reloads) maps the first 16 bytes of HMAC-SHA256(key id, 0,
signature) under a random per-process key to the second the entry may go:
the oldest signed date plus the skew. Only signatures that checked out are
recorded, so a client without a secret can't fill it. A live entry means
replay (401); an expired one is reused. The entries are split over 64
shards of its own, each a `Mutex<HashMap>` (one lock per check, as a
`DashMap` shard's), and its size is an `AtomicUsize`, so checking it takes
one shard lock. Expired entries go one shard at a time, so a request's share
of that work is bounded and holds one shard: one shard a second in turn,
and while the cache is full a check also sweeps its own shard and the next
one, each at most once a second. A full cache so makes room within 64
checks of its entries expiring, and a cache still full of live entries
answers 503 rather than forget one (fail closed). The bound is
`[hmac_auth] replay_cache_entries` (1,000,000 by default, about 30 MB).

The body digest is the one check that needs the body. With
`hmac_validate_body` the verifier returns the SHA-256 the signed
`digest: SHA-256=<base64>` names. A request with no body is compared with
the empty body's digest at once. Otherwise the core engine sets
`Forward::hmac_digest`, which makes `whole_body` true, so `body_gate` (the
same reader `sign_body`, idempotency keys and OpenAPI use) reads the body
up to the route's `max_body_bytes` (1 MiB without one) and compares before
anything goes upstream. The Pingora engine reads it in
`Gateway::hmac_body_check` after the OpenAPI check, with replay buffering
on (at most 64 KiB, as for `sign_body`), under the same gateway-wide body
permit, and leaves it in `Ctx::read_body` for idempotency, gRPC JSON and
signing to start from. LLM and MCP routes read bodies on their own path,
so `hmac_validate_body` is refused there in config. Outcomes are counted
in `dwarpal_hmac_auth_total{result}`.

### Request termination and bots

`[route.terminate]` and `[maintenance]` (`src/terminate.rs`) are resolved
once per config into `Runtime::terminate`, one `Option<Arc<Terminator>>`
per route: the route's own, else the global one when it is enabled and
lists the route (or lists none), else `None`. So a route that is not
terminated pays one `Option` check; maintenance costs nothing until it is
on. Both engines check it right after the early shaping answers (so a
CORS preflight still works and errors keep their CORS headers) and before
bots and sign-in. `allow_ips` are parsed blocks matched against the
address past `trusted_proxies`, worked out only when the list is not empty;
`allow_header`'s value is read from its file at build time and compared in
constant time (`subtle`). The bypass headers are dropped from the upstream
request in both engines, under either spelling, whether or not the route
is terminated now: `Runtime::bypass_headers` is one list for every route,
of every route's own `allow_header` and `[maintenance]`'s (enabled or not,
whatever routes it lists), so a tester who keeps sending one, or sends one
route's to another, never hands its value to an upstream. The same list
keeps them from plugins (`on_request`, like the API key), from request
shaping (`[route.request_headers]` never sees them, so no rule can copy
one), from a JSON call's gRPC metadata on Pingora (core's reuses the
stripped head), and from a transform rule's `$header.<name>`, which reads
as absent. Config validation also refuses an `ext_auth` service's
`forward_headers`, and a route's `request_headers` `set` or `rename`
(either side), naming one.
Mirrors copy the stripped upstream head on both engines; logs, traces and
attack detection record no header but fixed ones (user agent, referer,
forwarded-for), which a bypass header may not be. `allow_header` may not name a header the gateway or an upstream
relies on (framing and hop-by-hop headers, `authorization`, `cookie`,
`user-agent`, the forwarding and tracing headers, the API key and consumer
headers). A HEAD answer has no body on either engine. Without a `body` the answer is the gateway's JSON
error with code and outcome `terminated`; with one, the body and its
content type as given. The health path and ACME challenges are answered
before a route is found, and the admin, portal and metrics listeners
never look at routes, so none of them is ever terminated.
`POST /api/maintenance` changes `[maintenance]` through `Shared::apply` like
every admin change: validated, built, saved, swapped, synced to the fleet
and written to the history (`maintenance_on`/`maintenance_off`). It needs
`Access` on all projects (Owner or Admin). It does not take `allow_header`:
naming a file would pick which of the gateway's secrets is compared with
requests, so that stays in the config file; for the same reason a route
saved through the API with a new `terminate.allow_header.value_file`
needs Gateway on all projects, one without it keeps the old one, and the
config view shows `value_set` instead of the path.

`[route.bots]` (`src/bots.rs`) compiles `allow` and `deny` once per config
into one `regex::bytes::RegexSet` each (at most 32 patterns of 512 bytes,
1 MiB compiled, as `redact_patterns`), so a check is one pass over the
`user-agent` bytes, UTF-8 or not. `block_known` adds one process-wide
ASCII-case-insensitive Aho-Corasick automaton over `bots::KNOWN`: scanners
and two abusive crawlers, no generic HTTP clients. Order: `allow`, then an
empty agent (`deny_empty`), `deny`, the built-in list. Rules that can never
refuse (only `allow`) build to `None`. It runs after termination and
before sign-in, and answers 403 `bot_blocked`, counted in
`dwarpal_bot_blocked_total{reason}`. Attack detection treats a
`bot_blocked` outcome with a user agent as a `scanner_tool` signature hit,
so the usual three-hits rule can block the address.

Signed upstream requests (`src/signing.rs`) are an HMAC over the parts of
the request the gateway decided or wrote: method, target as sent, host,
request id and consumer. A client's own `x-dwarpal-signature` is dropped.

Each signature also carries `n`, 16 random bytes the gateway makes per
request, and a `v2` tag over the nonce, the same fields as `v1`, and the
body's digest (or an empty line). `v1` is unchanged. The request id `v1`
covers may be the client's own, so `v2`'s nonce is what lets a service
refuse a copied request.

With `sign_body = true` the upstream's requests are read whole first (up to
`sign_body_max_bytes`, 413 past it; Pingora reads at most 64 KiB), the same
way as on LLM routes, and sent with a length and `content-digest:
sha-256=:<base64>:` (RFC 9530), which `v2` covers, so a service that checks
`v2` knows the body is the one the gateway saw. A client's own
`content-digest` is replaced. WebSocket upgrades are never read whole, so
their `v2` has an empty digest line.

### Rate limiting

A token bucket per `(route, consumer)` (`jwt:<issuer>:<sub>`, `cert:<name>`,
`basic:<name>`, or the key's name), or `(route, client IP)` for public
routes, with IPv6 counted by /64. A consumer's own limit replaces the
route's. Two more can be set on a route: `ip_rate_limit`, per client address
and checked before auth, and `total_rate_limit`, one bucket for the route on
top of the caller's (a caller it refuses gets its own token back). The client
address is the connection's peer, or, from a peer in
`server.trusted_proxies`, the rightmost `X-Forwarded-For` entry not itself a
trusted proxy. Buckets live in memory per instance; when the map passes
100,000 entries, at most once a second, buckets idle for a minute that have
refilled and have nothing left to report are dropped. A bucket still
refilling is kept even past the bound, as dropping it would give its caller a
full burst back.

With `[rate_limit_store]`, instances share their limits through Redis
(`src/sharedlimit.rs`). Requests are still decided from the local buckets,
so none waits on the network. Every `sync_ms` a background task sends one
pipelined batch: `INCRBY` with what each bucket used within the last minute
spent here, and `PEXPIRE` to keep the counter 10 minutes. Redis answers
with the total all instances spent; the part this instance didn't spend is
taken out of its bucket, which may go down to minus its burst. A bucket
then refills at its rate once across all instances. Between reports each
instance can still let its own burst through, so with N instances a burst
can reach about N times `burst`; the steady rate holds to within one
report. Counters are per 10-second wall-clock window; for the first
2 seconds of a window the one before is still read, so an instance whose
clock is a little behind still counts. When Redis is down, each instance limits alone, keeps its counts
for the next report, and warns at most once a minute. The connection is
plain TCP with an optional password (AUTH), so Redis belongs on a private
network.

### LLM routes

A route with `[[llm.route]]` limits goes through `src/llm.rs` in both
engines. After auth and rate limits, the engine reads the request body whole
and calls `Llm::check`, which may refuse it (400, 413, 429, 503), pick
another upstream by model, and hand back the provider's key header.

- Core engine: `llm_gate` in `src/fastcore.rs` reads the body (any framing,
  including the chunked stream an HTTP/2 or HTTP/3 request is turned into),
  rewrites the upstream head that `prepare` built (length, host, key,
  signature) and sends head and body in one write. The answer's body is
  passed piece by piece, without chunk framing, to `Llm::feed`. An
  `LlmGuard` calls `Llm::finish` when it is dropped, so a request that ends
  early is still charged.
- Pingora: `request_filter` reads the body with replay buffering on, so
  Pingora sends it upstream from that buffer; the buffer is 64 KiB, which
  caps LLM bodies on this engine. `upstream_peer` uses the picked upstream,
  `upstream_request_filter` sets the length, host, key and signature,
  `response_body_filter` feeds the counter and `logging` finishes it.
- Routes without LLM limits take none of these steps.

`Llm::check` takes the providers that serve the request's model in config
order and picks the first whose key variable is set and whose upstream has a
healthy target (the engine passes that test in), so a provider that is down
falls back to the next before anything is sent. A provider that fails after
the request reached it is not retried on another: the body may have been
charged there.

Before reading a body the engine takes room for it from
`max_buffered_bytes`, counted as `max_body_bytes` per request whatever the
body's size, and gives it back when the request ends; with no room left the
answer is 503 with `Retry-After: 1`. So many slow clients sending large
bodies at once can't take the gateway's memory.

With `redact` or `redact_patterns`, `src/redact.rs` runs over the body
before anything else reads it: over JSON string values, or the whole text
for a body that isn't JSON. When something changed, the engine sends the
redacted body (the core engine writes it after the head; Pingora swaps it in
`request_body_filter`) with its own length. Patterns are compiled once per
config with a size limit, and the regex engine runs in linear time, so a
pattern can't stall a worker.

### Budgets, prompt cache and prompt checks

`Llm::check` runs, in order: the guard (on the text a person sent, before
redaction), redaction, `max_tokens_per_request`, the prompt cache, the
provider pick, the budget and the token bucket. So a blocked prompt is never
answered from the cache, and a cached answer is served even when every
provider is down, without using tokens or money.

- Money is counted in micro-dollars (a price in dollars per million tokens
  is micro-dollars per token), in `Window`s per `route|who` and `route|*`
  that reset on the UTC day and month. A request reserves its estimate's
  cost on both and `finish` replaces it with the reported cost. The two
  windows are `Arc<Mutex>`s taken out of the map first and locked key then
  route, so no map shard lock is held across both.
- The cache key is SHA-256 over scope (the caller, or nothing when
  shared), method, path and the body sent on. `finish` keeps a whole 200
  JSON answer with no `content-encoding`; the `Ticket` already holds such a
  body (up to 1 MiB) for its usage. A hit is `Decision::Respond`, which the
  core engine writes as `Answer::Plugin` and Pingora writes itself.
- Budgets, cache and tool counts live in `llm::State`, kept across reloads.

### MCP routes

`[[mcp.route]]` rides the LLM path: `Runtime::llm` is built when `[llm]` or
`[mcp]` is set, and `Llm::applies(route, method)` is true for a `POST` on an
MCP route, so both engines read and check its body the same way and send it
on with a length. `src/mcp.rs` holds the rules; a refused call is
`Decision::Respond` with a JSON-RPC error. MCP tickets count nothing, so
`feed` and `finish` skip them. Answers are not read, so `tools/list` is not
filtered and server-sent events pass untouched.

### Plugins

`src/plugins.rs` runs WebAssembly plugins (wasmi, no imports, a fresh
instance per call, fuel and memory limits). Both engines call
`Plugins::on_request_away` after auth and rate limits and
`Plugins::on_response_away` on the upstream's head. These copy what the
plugins see and run them on the serving thread first, with at most
`INLINE_FUEL` (100,000) for the route's plugins together, which most header
plugins finish within. A call that needs more runs again, from the start
and with its full fuel, with `spawn_blocking`, so the thread serving
connections waits on a future and goes on serving others; plugins import
nothing and get a fresh instance, so the second run gives the same answer.
At most four pool calls per CPU (16 or more) run at once; a call past that
waits for a slot until its time is up. A call that runs
past the timeouts of the route's plugins added together counts as failed:
500, unless every plugin on the route fails open. A plugin past its time
keeps its pool thread until its fuel runs out, which the fuel cap
(1,000,000,000) bounds. Routes without plugins skip all of this.

- Core engine: `prepare` runs the request plugins and writes their changes
  into the upstream head it builds; an answer becomes `Answer::Plugin`.
  `handle` and `handle_mux` run the response plugins before writing the
  client's head, and answer 500 when one fails closed.
- Pingora: `request_filter` runs the request plugins and answers for them,
  `upstream_request_filter` applies the path and headers, and
  `response_filter` applies the response changes or fails with 500.
- Headers the gateway owns are written after a plugin's and keep their
  values.

## Roadmap

See [ROADMAP.md](../ROADMAP.md) for what each release added and what comes
next.

## Licensing and naming rules

- Original code only, Apache 2.0, with `SPDX-License-Identifier` in every file.
- Dependencies must be under licenses in `deny.toml`; CI checks this.
- Ideas common to gateways (routing, limits, plugins) are used freely; no code
  is copied from NGINX or Kong, and neither name or logo is used in branding.
