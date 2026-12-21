# Dwarpal

**Dwarpal** (द्वारपाल, "gatekeeper") is a config-driven API gateway written in
Rust. Requests go through its own proxy core by default, built the way NGINX
is (one worker per CPU core), with [Pingora](https://github.com/cloudflare/pingora),
the open-source proxy framework from Cloudflare, as a second engine.

It sits in front of your services and decides, for every request: which
service it goes to, whether the caller is allowed in, and whether the caller
is over its limit. The long-term aim is a gateway with AI-aware traffic
controls and payments-grade security built in rather than bolted on.

> Status: **v0.2, early.** The core request path works and is tested. It is not
> production-hardened yet. See the [roadmap](#roadmap).

## What works today

- **Routing** by path prefix (whole segments), host (exact or `*.wildcard`) and
  method. Longest, most specific match wins. Optional prefix stripping.
  Prefixes match whatever the letter case, and a path an upstream could read
  differently (`..`, `//`, `;`, `%2F`, needless `%` escapes) is refused with
  400, so a route's key check can't be stepped around. Two routes whose
  prefixes differ only by case (`/Api` and `/api`) are refused in config.
- **Headers the gateway sets can't be forged.** A client's copy of the key,
  consumer, request id and forwarding headers is dropped, under the
  underscore spelling too (`x_consumer_name`), which many upstreams read as
  the same header. Chunked request trailers are not passed on, and a chunked
  body on HTTP/1.0 is refused.
- **Load balancing** round robin across targets, with **TCP health checks**.
- **HTTPS, HTTP/2 and HTTP/3 for clients** on a second listener, with your
  certificate and key (`[server.tls]`). HTTP/2 works on both engines,
  HTTP/3 (QUIC, over UDP on the same port) on the core engine. Upstreams
  are spoken to over HTTP/1.1. Benchmarks for each against NGINX are in
  [bench/](bench/README.md).
- **Automatic certificates** over ACME (Let's Encrypt or any ACME
  certificate authority), issued and renewed by themselves, and
  certificate files reloaded when they change, both with no restart, on
  both engines.
- **HTTPS for the admin and metrics listeners** (`[admin.tls]`,
  `[metrics.tls]`), with their own certificate files or the proxy's own
  certificate, ACME included.
- **TLS to upstreams**, checked against the system's trusted certificates
  (or `SSL_CERT_FILE`), and **WebSocket** and other upgrades passed through.
- **API key auth.** Keys are stored only as SHA-256 hashes and compared in
  constant time. Keys can be limited to some routes. The client's key is
  removed before the request reaches your service, which gets the consumer's
  name in a header instead (a client-sent copy of that header is dropped).
- **Rate limiting** with token buckets, per route and per consumer (or per
  client IP on public routes). Standard `RateLimit-Limit`,
  `RateLimit-Remaining` and `Retry-After` headers.
- **Prometheus metrics** on their own listener (`[metrics]`): requests by
  route and status class, a latency histogram per route, rate-limit, auth
  and upstream failures, requests in flight, and each upstream target's
  health.
- **OpenTelemetry tracing** (`[tracing]`): one span per request, sent to
  any OTLP/HTTP collector (OpenTelemetry Collector, Jaeger, Grafana Tempo
  and hosted services). A caller's W3C `traceparent` is continued and the
  upstream gets the gateway's span as its parent, so a request shows as one
  trace from client to service.
- **Structured access logs**, one JSON line per request, with a request id that
  is passed to the upstream and returned to the client. Query strings, keys and
  bodies are never logged. Gateway errors, including failed upstreams, are
  JSON with the request id. A target going down or recovering is logged as one
  `upstream_health` JSON line.
- **Config validation** that fails fast at startup with a clear message.
- **Admin dashboard and API** on a separate listener, behind an admin token:
  live traffic and per-route counts, upstream health, and adding or editing
  routes, upstreams and API keys. Changes go live at once without a restart,
  are saved to the config file, and are written to an audit log.
- **Developer portal**, invite only, on its own listener: API users see the
  routes they may call, their docs, limits and usage. See
  [Developer portal](#developer-portal).
- **Hot reload:** edit the config file and reload it from the dashboard or the
  API, with no dropped connections.

## Quick start

```sh
cargo build --release
./target/release/dwarpal validate --config examples/gateway.toml
./target/release/dwarpal run --config examples/gateway.toml
```

Make a random key and its hash for the config:

```sh
./target/release/dwarpal new-key
```

Or hash a key you already have (it is read from stdin, so it stays out of your
shell history):

```sh
printf '%s' 'your-long-random-key' | ./target/release/dwarpal hash-key
```

Call a protected route:

```sh
curl -H 'Host: api.example.com' -H 'x-api-key: your-long-random-key' \
     http://127.0.0.1:8080/api/payments/42
```

## Admin dashboard

Make a token with `dwarpal new-key`, add an `[admin]` section to the config
with its `sha256` line (see the commented-out section in the example), and open
`http://127.0.0.1:9901/` in a browser. Sign in with the token.

| Tab | What it does |
|---|---|
| Overview | request totals, requests per second, 5xx rate, rate-limit and auth failures, per-route table, upstream health, live list of recent requests |
| Routes | list, add, edit and delete routes |
| Upstreams | list, add, edit and delete upstreams (in-use upstreams are protected) |
| API keys | create keys (shown once, stored as a hash), scope them to routes, delete them |
| Settings | version, config file path, reload from file |

Security notes:

- Every `/api` call needs `Authorization: Bearer <admin token>`. The token is
  stored only as a SHA-256 hash. After 10 failed logins from one IP, further
  attempts wait (one every 6 seconds).
- The dashboard is plain JavaScript with no third-party code, served with a
  strict Content-Security-Policy, and never renders data as HTML.
- API key hashes are never returned by the API.
- Each change is checked in full before it goes live; a bad change is refused
  and nothing changes. Listen addresses need a restart.
- Deleting a route that some key is limited to alone is refused, since an
  empty route list would let that key call every `api_key` route. Change or
  delete the key first.
- If the config file was edited by hand since the gateway last loaded it,
  admin changes are refused until you reload it, so those edits are never
  overwritten.
- Saving rewrites the config file and drops its comments. The file keeps its
  permissions (a new one is owner-only) and a symlinked config is written
  through to its target.
- Over plain HTTP the admin listener must be loopback (`127.0.0.1` or
  `::1`). Add `[admin.tls]` to serve it over HTTPS on any address, or set
  `allow_remote = true` in `[admin]` to accept plain HTTP behind a trusted
  private network or a TLS proxy.

### Admin API

| Method and path | Does |
|---|---|
| `GET /api/status` | version, config file, counts |
| `GET /api/config` | current config (without key hashes) |
| `GET /api/stats` | counters per route and the last 200 requests |
| `GET /api/health` | health of every upstream target |
| `PUT /api/routes/{name}` / `DELETE` | create or replace / remove a route |
| `PUT /api/upstreams/{name}` / `DELETE` | create or replace / remove an upstream |
| `POST /api/keys` | create a key: `{"name", "routes"?, "rate_limit"?}`; returns the key once |
| `PUT /api/keys/{name}` / `DELETE` | replace a key's routes and limit: `{"routes", "rate_limit"?}`, `routes` required (`[]` means every `api_key` route) / remove it |
| `POST /api/invites` | invite an API user to the portal: `{"name", "routes"?, "rate_limit"?, "expires_in_hours"?}` (default 72, at most 720); returns the link once |
| `GET /api/invites` / `DELETE /api/invites/{name}` | list open invites / cancel one |
| `POST /api/reload` | re-read the config file |

```sh
curl -H "Authorization: Bearer $ADMIN_TOKEN" http://127.0.0.1:9901/api/stats
```

## Developer portal

A page where API users see the routes they may call, their docs, their
limits and their own usage. Access is by invite only: there is no sign-up
and no database.

1. Add a `[portal]` section, with docs per route under `[portal.docs]`:

   ```toml
   [portal]
   listen = "127.0.0.1:9902"
   public_url = "https://developers.example.com"
   gateway_url = "https://api.example.com"

   [portal.docs]
   orders = """
   GET /orders/{id} returns one order as JSON.
   """
   ```

2. Invite a user through the admin API, and send them the link:

   ```sh
   curl -H "Authorization: Bearer $ADMIN_TOKEN" -d '{"name":"carol","routes":["orders"]}' \
        http://127.0.0.1:9901/api/invites
   ```

3. The user opens the link. The portal turns the invite into an API key and
   shows it once; the invite then stops working. From then on the user signs
   in with the key.

How it stays safe:

- The invite token sits after `#` in the link, so browsers never send it to
  a server and it never shows in access logs. The config file holds only
  its SHA-256 hash, with an expiry, like keys.
- Using an invite removes it and adds the key in one config change, saved to
  the config file, so it works once and survives a restart.
- A user sees only the routes their key may call, plus open routes that have
  docs. Failed sign-ins and invite uses are throttled per client IP.
- Over plain HTTP the portal must be loopback, as for `[admin]`; add
  `[portal.tls]` to serve it on any address.
- Usage counts start again when the gateway restarts.

## Configuration

Config is TOML. A full example is in [`examples/gateway.toml`](examples/gateway.toml).

| Section | Key | Meaning |
|---|---|---|
| `[server]` | `listen` | `ip:port` to listen on |
| | `threads` | proxy worker threads (optional) |
| | `health_path` | path the gateway answers itself (default `/__dwarpal/health`) |
| | `api_key_header` | header that carries the key (default `x-api-key`) |
| | `consumer_header` | header set for the upstream (default `x-consumer-name`) |
| | `grace_period_secs` | after SIGTERM, seconds to keep accepting connections while a load balancer drains (default `0`) |
| | `shutdown_timeout_secs` | then, seconds in-flight requests get to finish (default `5`) |
| | `access_log` | one JSON log line per request on stdout (default `true`) |
| | `engine` | `"core"` (default) or `"pingora"` |
| | `work_stealing` | let idle threads take queued work from busy ones (default `true`); see [bench](bench/README.md) before turning it off |
| `[server.tls]` | `listen`, `cert_file`, `key_file` | HTTPS listener (optional): `ip:port`, and PEM files for the certificate chain and private key, reloaded when they change; the plain `listen` keeps serving HTTP |
| `[server.tls.acme]` | `domains`, `cache_dir`, `terms_agreed` | get the certificate over ACME instead of from files: the names on it, a private folder for the keys, and `true` once you accept the certificate authority's terms |
| | `contact`, `directory`, `ca_file` | email addresses for the account, the ACME directory URL (default Let's Encrypt), and extra roots to trust for a private certificate authority |
| | `http2` | offer HTTP/2 on the HTTPS listener as well as HTTP/1.1 (default `true`) |
| | `http3` | also serve HTTP/3 over QUIC on the same address, over UDP, and announce it with `alt-svc` (default `false`; core engine only) |
| `[admin]` | `listen`, `token_sha256` | admin API and dashboard (optional); `listen` must be loopback unless `[admin.tls]` is set |
| | `allow_remote` | allow a non-loopback admin address over plain HTTP (default `false`) |
| `[admin.tls]` | `cert_file`, `key_file` | serve the admin API and dashboard over HTTPS with these PEM files, reloaded when they change |
| | `server_certificate` | `true` to use `[server.tls]`'s certificate (files or ACME) instead |
| `[portal]` | `listen` | developer portal (optional); `listen` must be loopback unless `[portal.tls]` is set |
| | `public_url`, `gateway_url`, `title` | the portal's own address (for invite links), the gateway's address (for examples), the page title |
| | `allow_remote` | allow a non-loopback portal address over plain HTTP (default `false`) |
| `[portal.tls]` | `cert_file`, `key_file`, `server_certificate` | serve the portal over HTTPS, as for `[admin.tls]` |
| `[portal.docs]` | route name = text | docs shown to users for each route, as plain text |
| `[[portal.invite]]` | `name`, `token_sha256`, `expires`, `routes`, `rate_limit` | open invites, written by the admin API; each becomes an `[[api_key]]` when used |
| `[metrics]` | `listen` | address for `GET /metrics` in Prometheus's text format (optional, no token); must be loopback |
| | `allow_remote` | allow a non-loopback metrics address, for a private network (default `false`) |
| `[metrics.tls]` | `cert_file`, `key_file`, `server_certificate` | serve metrics over HTTPS, as for `[admin.tls]`; it adds no token, so a non-loopback address still needs `allow_remote` |
| `[tracing]` | `endpoint` | OTLP/HTTP traces URL of a collector, for example `http://127.0.0.1:4318/v1/traces` (optional) |
| | `service_name`, `sample_ratio` | `service.name` on every span (default `dwarpal`), and the share of new traces to record, 0 to 1 (default `1`; a caller's `traceparent` decides for its own trace) |
| | `headers` | extra headers to the collector, such as an API key |
| `[[upstream]]` | `name`, `targets` | a pool of `host:port` targets |
| | `tls`, `sni` | connect to targets over TLS |
| | `health_check_interval_secs` | TCP check interval, `0` turns it off (default `5`) |
| `[[route]]` | `name`, `path_prefix`, `upstream` | what to match and where it goes |
| | `host`, `methods` | optional extra match rules |
| | `strip_prefix` | remove `path_prefix` before forwarding |
| | `auth` | `"none"` (default) or `"api_key"` |
| | `rate_limit` | `{ requests_per_second, burst }` |
| `[[api_key]]` | `name`, `key_sha256` | a consumer and its key hash |
| | `routes` | routes this key may call (empty = all) |
| | `rate_limit` | replaces the route's limit for this consumer |

## Gateway responses

When the gateway answers a request itself it returns JSON with an `error`,
a `message` and the `request_id`:

| Status | `error` | When |
|---|---|---|
| 400 | `bad_request` | path not in plain form (`..`, `//`, `;`, `%2F`, …) |
| 404 | `no_route` | no route matches |
| 405 | `method_not_allowed` | path matches, method doesn't |
| 401 | `unauthorized` | key missing or wrong |
| 403 | `forbidden` | key valid but not allowed on this route |
| 429 | `rate_limited` | over the limit; see `Retry-After` |
| 502/503 | | upstream unreachable or no healthy target |

## Benchmarks

Each change, in the order it was merged, against stock NGINX on the same
4-vCPU cloud machine, with 2 CPUs for each gateway. Figures are Dwarpal's
requests per second against NGINX's at 16, 64 and 256 connections: above
0% means Dwarpal was faster. These are shared cloud machines, so a few
percent either way is noise; a claim of beating NGINX waits for dedicated
hardware. Scripts, configs and raw results are in [bench/](bench/README.md).

| Change | What was measured | 16 | 64 | 256 |
|---|---|---:|---:|---:|
| #5 first benchmark (Pingora engine) | HTTP, 1 run, NGINX on Alpine | −57% | −64% | −67% |
| #6 faster request path | HTTP, 1 run, NGINX on Alpine | −51% | −63% | −60% |
| #7 Dwarpal's own core becomes the default | HTTP, 1 run, NGINX on Alpine | +11% | −6% | −4% |
| #9 repeat benchmark | HTTP, median of 5, NGINX on Alpine | +20% | −2% | −4% |
| #10 HTTPS listeners | HTTP, median of 3, NGINX on Debian | −8% | −5% | +7% |
| #10 HTTPS listeners | HTTPS, median of 3 | +9% | −4% | +16% |
| #11 HTTP/2 for clients | HTTP/2, median of 3 | +13% | +17% | +12% |
| #12 HTTP/3 for clients | HTTP/3, median of 3 | +1% | +13% | +25% |
| #13 to #15 fuzzing, metrics, certificates | checked against the build before; no run kept | | | |

From here on, every change is also checked against main's build before it
is merged:

| Change | What was measured | 16 | 64 | 256 |
|---|---|---:|---:|---:|
| #16 OpenTelemetry tracing | this build against main, HTTP, median of 3 | +4% | +1% | +6% |
| #16 OpenTelemetry tracing | every request traced against tracing off | −17% | −1% | −8% |
| #17 HTTPS for admin and metrics, certificates on Pingora | this build against main, HTTPS, median of 3 (256 run again: the first had a noisy low) | −1% | 0% | −1% |

## Design

See [docs/DESIGN.md](docs/DESIGN.md) for the architecture and roadmap.

## Roadmap

See [ROADMAP.md](ROADMAP.md): where Dwarpal aims to beat NGINX and Kong, and
how each claim gets proved. Benchmark scripts and results are in
[bench/](bench/README.md).

## Development

Built and tested on stable Rust (1.97); CI uses the latest stable.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

`tests/gateway.rs` starts the real binary against a small echo backend and
checks routing, auth, header handling and rate limits end to end, and that
admin API changes and reloads take effect live. The core engine's HTTP
handling is also fuzzed; see [fuzz/](fuzz/README.md).

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

Dwarpal is an independent project. It is not affiliated with or endorsed by
Cloudflare, F5 (NGINX) or Kong Inc. Pingora, NGINX and Kong are trademarks of
their respective owners.
