# Dwarpal threat model

What Dwarpal protects, from whom, how, and what it leaves to the operator.
It covers the gateway as built on `main`; features still being built
(mTLS, JWT, request signing, LLM limits, WebAssembly plugins) get their own
section when they land. Update this file with any change that adds a
listener, a secret, a header the gateway trusts, or a way to change config.

## What is worth protecting

| Asset | Where it lives | Harm if lost |
|---|---|---|
| Upstream services | behind the gateway | calls that skip a route's key check or limits |
| API keys | config holds SHA-256 hashes; clients hold the keys | someone calls APIs as another user |
| Basic passwords | config holds salted PBKDF2-SHA256 hashes; users hold the passwords | someone calls APIs as another user |
| HMAC signing secrets | files or `secret:NAME` the config points at; clients hold copies | someone signs requests as that client |
| Maintenance bypass values | files or `secret:NAME` the config points at; testers hold copies | someone reaches a route that is closed for maintenance |
| Admin token | config holds its hash; operators hold the token | full control: routes, upstreams, keys |
| Portal invites | config holds hashes and expiry; links hold the token | someone gets a key meant for another user |
| The config file | disk, written by the gateway | every hash above, all routes and upstream addresses |
| TLS private keys and the ACME account | files, `cache_dir` (owner-only) | impersonating the gateway's domains |
| Identity the gateway asserts | `x-consumer-name`, `x-consumer-auth`, `x-request-id`, `x-forwarded-*`, `traceparent` | an upstream trusts a forged user or client IP, or takes a token's subject for the API key user of the same name |
| Availability | every listener | an outage for every API behind it |

## Who might attack

- **Anyone on the internet** who can reach the proxy listeners (HTTP,
  HTTPS, HTTP/2, HTTP/3). The main threat.
- **An API user with a valid key**, trying to reach routes outside their
  scope, beat their limit, or pose as another user.
- **Someone on the network path** between clients and the gateway, or
  between the gateway and upstreams.
- **Someone who can reach the admin, metrics or portal listeners.** These
  are loopback-only over plain HTTP unless the operator opts out.
- **An upstream that misbehaves**, through bugs or after a compromise,
  sending malformed or hostile responses.

Out of scope: someone with a shell on the gateway host or write access to
its config file, and attacks on the upstreams themselves.

## Trust boundaries

```
 clients ──► proxy listeners ──► router ──► auth + limits ──► upstreams
                 │                                               ▲
 operators ──► admin listener ──► live config ──► config file    │
 API users ──► portal listener ─┘                                │
 scrapers  ──► metrics listener (read only)                      │
 ACME CA   ──► /.well-known/acme-challenge/ on the HTTP listener │
```

Everything left of the proxy listeners is untrusted. Upstreams are trusted
to serve their own APIs, not to be honest about framing.

## Threats and what stops them

### Reaching an upstream without the route's checks

| Threat | Defence | Where |
|---|---|---|
| A path the gateway and the upstream read differently: `/public/../orders`, `//orders`, `/orders;x`, `/%6Frders`, `%2F` | any such path is refused with 400 before routing; only plain canonical paths are routed | `router::path_problem`, both engines |
| Case tricks: `/ORDERS` reaching a case-insensitive upstream | prefixes match whatever the case; two prefixes that differ only by case are refused in config | `router::prefix_matches`, `config` |
| A prefix that can never match a canonical path, hiding a route | refused in config | `config::validate` |
| Request smuggling: two framing headers, repeated `Content-Length`, Transfer-Encoding on HTTP/1.0, bare LF, bad chunk sizes | refused with 400; the upstream gets one canonical framing header | `fastcore::body_framing`, Pingora's parser; fuzzed by `request_head`, `chunked`, `upstream_head` |
| Trailer fields added after the gateway checked the head | chunked request trailers are dropped | `fastcore::copy_body` |

### Forging identity

| Threat | Defence |
|---|---|
| A client sends its own `x-consumer-name`, `x-consumer-auth`, `x-request-id`, `x-forwarded-for`, `x-forwarded-proto` or trace headers | dropped and set by the gateway, on both engines, over HTTP/1.1, HTTP/2 and HTTP/3 |
| The same headers spelt with `_` (`x_consumer_name`), which CGI, PHP, Django and Rails read as `-` | dropped under either spelling |
| A client's API key reaching the upstream | the key header is removed (and its `_` spelling) |
| Guessing keys or the admin token | 256-bit random secrets (`dwarpal new-key`), SHA-256 hashed, compared in constant time against every entry |
| Guessing Basic passwords, or which user names exist | PBKDF2-SHA256 (600,000 iterations by default) compared in constant time; an unknown user costs a dummy hash; `ip_rate_limit` checked first; 401s count for brute-force blocking. Passwords are chosen by people, so the operator should set `ip_rate_limit` and `[attacks] brute_force` on public `basic` routes |
| A Basic password reaching the upstream or a plugin | the `Authorization` header is removed on `basic` routes unless `forward_credentials = true` |
| Replaying a captured signed request (`auth = "hmac"`) | the signed date must be within `clock_skew_secs` (300 s by default), and each signature that checks out is remembered (a keyed hash) until its date leaves the window, so it is good once; a full cache refuses new signatures with 503 instead of forgetting live ones. The method and target are always signed, so a signature can't be moved to another path |
| Replaying it to another gateway of a fleet | not stopped: each gateway keeps its own replay cache, so one capture can be sent once to each gateway within the skew window. Keep the skew short, use TLS so requests can't be captured, and have the upstream refuse a repeated `date`+`digest` for writes that matter |
| Changing a signed request's body | with `hmac_validate_body`, the signed `digest` must match the body read whole before anything goes upstream; without it, only the signed headers are covered, so set it on routes that take writes |
| Downgrading the signature | only `hmac-sha256` and `hmac-sha512`; `hmac-sha1` and everything else refused; signatures compared in constant time |
| An HMAC signature reaching the upstream or a plugin | the `Authorization` header is removed on `hmac` routes unless `forward_credentials = true` |
| Guessing a maintenance bypass value | at least 32 bytes from a file, compared in constant time; the header is removed before the upstream on every route it could apply to, whether or not maintenance is on, and may not be a header the gateway or upstream relies on; the admin API never shows where it is kept, and only an Owner may point a route at a new file |
| Bots and scanners pretending to be something else | `[route.bots]` matches the `user-agent`, which the client writes: it keeps out honest bots and default scanner settings, not a determined attacker. Refusals feed attack detection (`scanner_tool`), and rate limits and `[attacks]` do the rest |
| A consumer reaching a route its group is kept from | `deny_groups` then `allow_groups`, checked on both engines after sign-in; lists on a route without sign-in are refused in config |
| Guessing invite tokens | the same 256-bit tokens; failed portal sign-ins and invite uses throttled per IP |
| Reusing an invite | used invites are removed in the same config change that adds the key, under the config lock |
| Forging the claims an `auth = "oauth"` route passes upstream (`forward_claims`, such as `x-user-id`) | the client's own headers of those names are always removed, allowed or not, under any spelling (`x_user_id`, any case), on both engines, and the same holds for `ext_auth` `response_headers`; only the introspection answer's values are set; headers the gateway writes itself can't be targets (config check) |
| Getting a request through an `oauth` route while the introspection endpoint is down or slow | there is no fail-open setting: any failure, timeout, non-200 status or unreadable answer is a 503; an active answer naming no consumer is a failure too |
| Reusing a cached introspection answer past the token's life, or for another token | entries live at most `cache_secs` and never past `exp`; `exp`/`nbf` are checked again on every use; entries are keyed by the token's HMAC, so one token's answer is never found for another |

### Taking over the gateway's config

| Threat | Defence |
|---|---|
| Reaching the admin API | own listener; loopback-only over plain HTTP unless `allow_remote`; HTTPS with `[admin.tls]` |
| Guessing the admin token | constant-time check before the body is read; failed attempts throttled per IP; each attempt and change audited |
| A change that leaves a broken or weaker config | every change is validated, built and only then swapped in and saved; a key scoped to one route can't silently widen to all routes when that route goes |
| Overwriting edits made to the file by hand | the gateway refuses changes when the file changed since it last read or wrote it |
| Leaking hashes through the API | the config view leaves key and password hashes out |
| The dashboard or portal running injected script | no inline script, CSP `default-src 'none'` with only the pages' own files, data shown as text, `frame-ancestors 'none'` |

### Denial of service

| Threat | Defence | Gap |
|---|---|---|
| Floods of requests | token buckets per route and key (or IP); bucket map capped at 100,000 | limits are per instance, not shared across instances |
| Slow clients and huge heads | read timeouts; request heads capped at 64 KiB and 100 headers (431 past that); body size limits on admin (1 MiB) and portal (4 KiB) | no per-IP connection cap |
| A slow or dead upstream | health checks, timeouts, 502/503 | no circuit breaker yet |
| Floods of spans | bounded span queue that drops rather than blocks | |
| Floods of signed requests filling the replay cache | only signatures that check out are recorded, so it takes a valid secret; the cache is bounded (`replay_cache_entries`) and fails closed with 503 | one client with a secret can fill it within the window and keep other signed clients out. A consumer's `rate_limit` is checked after the signature, so it does not bound this; the route's `ip_rate_limit`, checked before, does |
| Slow bot regexes | linear-time `regex` sets with a 1 MiB compiled limit, at most 32 patterns of 512 bytes per list | |
| Floods of wrong Basic passwords, each costing a slow hash | hashes run on blocking threads, at most half the cores at once across the gateway (503 `busy` after a 2 s wait); when all are busy, an address that already has its share under way waits behind the other clients, so they get the next free slot; passwords that checked out are cached 60 s, at most 10,000, so good users skip the hash | a flood from many addresses without `ip_rate_limit` can still keep good users' first sign-in waiting |
| Floods of made-up credentials on `ext` and `oauth` routes, each a call to the auth service | at most 1,024 calls per service under way; past that 503 `auth_unavailable` at once, even with `failure_mode = "allow"`; the route's `ip_rate_limit` is checked before any call | the service still takes up to 1,024 calls at once per gateway; with `failure_mode = "allow"`, calls within the cap that time out under a flood still let their requests through |

### Network attackers

| Threat | Defence | Left to the operator |
|---|---|---|
| Reading or changing client traffic | HTTPS, HTTP/2 and HTTP/3 with rustls; certificates reloaded without restart; ACME | use HTTPS for every public listener |
| Reading or changing upstream traffic | `tls = true` with SNI per upstream | plain HTTP to upstreams is allowed; use it only on trusted networks |
| Stealing the admin token or API keys on the wire | plain HTTP admin and portal only on loopback by default | `allow_remote` accepts that risk |

### Hostile upstreams

Response heads are parsed with the same strict rules: conflicting or
repeated framing headers are answered with 502 instead of being passed on,
and an upstream connection is pooled again only when its response ended
cleanly.
`upstream_head` and `chunked` are fuzzed.

## Fuzzing

`fuzz/` holds cargo-fuzz targets, run for two minutes each in CI on changes
to the code they cover, weekly, and by hand. See [fuzz/README.md](../fuzz/README.md).

| Target | Covers |
|---|---|
| `request_head`, `chunked`, `upstream_head` | request parsing, body framing, the head sent upstream |
| `router` | path checks and route matching: an accepted path decodes to the same segments, and the longest prefix wins |
| `config` | config loading: never panics, and a loaded config saves and loads back the same |
| `admin` | the admin API: never panics, and the live config stays valid after any call |

## Known gaps

- **Rate limits are per instance.** Several gateways behind a load balancer
  each allow the full limit.
- **Keys have no expiry and no rotation flow.** Delete and re-create a key
  to rotate it. Invites do expire.
- **The admin token has all powers.** It is kept as a break-glass Owner;
  day-to-day access should use `[[admin.user]]` roles, which the history
  names by person.
- **The history is tamper-evident, not tamper-proof.** Entries are
  hash-chained (HMAC with `admin.audit_key_env`), so edits, deletions and
  reordering are found, but someone with root on the host can still delete
  the whole file or hold the key. Lines cut off the end after a restart are
  only caught against a head hash written down elsewhere or the stdout
  copy, so ship stdout somewhere the gateway host can't rewrite.
- **Metrics need no token.** They show route names and traffic, so keep the
  listener private.
- **Trace ids are unique, not secret.** Don't use them for anything that
  needs to be unguessable.
- **A revoked opaque token works until its cached answer expires.** With
  `[[oauth_introspection]]` caching on (the default, 60 s), a token the
  authorization server revokes is still accepted for up to `cache_secs`.
  Set `cache_secs = 0` where revocation must take effect at once. The
  cache key is an HMAC of the token under a random per-process key, so the
  cache itself holds no token and nothing to test guesses against; the
  introspection client secret lives in process memory like other secrets.
- **Secrets from `[secrets]` live in process memory** in plain form, as
  environment variables do. Anyone who can read the gateway's memory or
  attach a debugger as its user can read them. The identity the gateway
  signs in to Vault or its cloud with should read only its own secrets.
- **Usage counts in the portal reset on restart.**
- **ACME HTTP-01 needs port 80** to reach the plain listener.

## Next to add

Duet's mTLS, request signing and JWT checks, the LLM token limits and the
WebAssembly plugin host each add new trust decisions. Each should add its
rows here: what it trusts, what it refuses, and how it fails (closed by
default).
