# Security review: Dwarpal `main` @ `7ff2099`

**Date:** 2026-12-22
**Repository:** `rajrr6/dwarpal`, branch `main`, commit `7ff2099` (after #16 to #31)
**Method:** code review of everything new since the last review (`fb48803`), with the end-to-end tests run on both engines for each fix. Each candidate finding got a false-positive check and a confidence score from 1 to 10. Findings below 8/10 are not reported as vulnerabilities; the ones worth fixing are fixed in the same change as this document.

## Result

**No vulnerabilities met the reporting bar (8/10 confidence or higher).**

One gap is real wherever more than one way to sign in is used (item 1), and one is a cheap hardening fix (item 2). Both are fixed in this change. The rest are limits to know about, with suggested follow-ups.

## Scope

| Area | Files | PRs |
|---|---|---|
| OpenTelemetry tracing | `src/otel.rs`, `src/http_client.rs` | #16 |
| HTTPS for admin and metrics, certificates on Pingora | `src/certs.rs`, `src/main.rs`, `src/config.rs` | #17 |
| Canonical paths, underscore headers, trailers | `src/router.rs`, `src/fastcore.rs`, `src/proxy.rs` | #18 |
| TLS-ALPN-01, DNS-01, wildcards, Route 53, DigitalOcean | `src/certs.rs`, `src/dns.rs` | #19, #27 |
| JWT, mutual TLS, signed upstream requests | `src/jwt.rs`, `src/auth.rs`, `src/signing.rs` | #25 |
| LLM token limits | `src/llm.rs`, `llm_gate` in `src/fastcore.rs`, `llm_check` in `src/proxy.rs` | #22, #29 |
| WebAssembly plugins | `src/plugins.rs`, plugin hooks in both engines | #23, #30 |
| Developer portal and invites | `src/portal.rs`, `src/portal/*`, `src/admin.rs`, `src/stats.rs` | #24 |
| CI | `.github/workflows/*.yml` | #16 to #28 |

## Findings

### 1. An API key, a token's subject and a client certificate share one name space (7/10, fixed)

- **Where:** the consumer is set from `ApiKey.name`, the JWT `sub` claim or `ClientCert.name` (`prepare` in `src/fastcore.rs`, `request_filter` in `src/proxy.rs`), and then used as one plain name in three places.
- **What:**
  1. **Upstreams** got `x-consumer-name: alice` for the API key `alice`, for any token whose `sub` is `alice` (from any accepted issuer), and for the client certificate named `alice`, with nothing to tell them apart.
  2. **LLM token budgets** were keyed by that name, so a token subject `alice` spent the API key `alice`'s budget.
  3. **The portal** counted, and listed as recent, requests by a token subject or certificate of the same name as the portal user's own.
- **Impact:** an upstream that authorizes by consumer name, behind routes with different sign-in modes, can be reached as another user by anyone who can get a token with a chosen `sub` (some identity providers let users pick a user name). The rate limiter was already namespaced (`jwt:<issuer>:<sub>`, `cert:<name>`).
- **Why below the bar:** it needs routes with more than one sign-in mode, an upstream that authorizes by consumer name only, and a token or certificate whose name matches an API key's.
- **Fix (in this change):**
  - The gateway sets `x-consumer-auth` next to the consumer header: `api_key`, `jwt:<issuer>` or `mtls`. Client copies, including underscore spellings, are dropped on both engines. Plugins can't set it. The README tells upstreams to check it.
  - LLM budgets are keyed by `jwt:<issuer>:<sub>` and `mtls:<name>` for those modes.
  - The portal counts and lists only requests made with an API key.
  - Tests: the JWT, mTLS and API key end-to-end tests check the header and that a client's copy is dropped; a stats test checks that the portal doesn't count a token subject with the same name.

### 2. An LLM provider key from the environment went into the request head unchecked (3/10, fixed)

- **Where:** `provider()` in `src/llm.rs`; written by `llm_gate` (core engine).
- **What:** a key variable containing a line break would have split the upstream request head on the core engine. Only someone who sets the gateway's environment can do this, which is why it scores low.
- **Fix (in this change):** a key that is not a valid header value counts as missing, so the provider answers 503, as for an unset key. Unit test added.

### 3. Signed requests cover the head, not the body (5/10, fixed in #40 and #41)

- **Where:** `src/signing.rs`.
- **What:** the signature covers the method, target, host, request id and consumer, and a timestamp. It does not cover the body. The request id is the client's own when it sends a valid one, so it is not a nonce.
- **Impact:** someone who can see a signed request between the gateway and the upstream can replay it, with any body, until the upstream's time window closes.
- **Suggested follow-up:** sign a body digest (`content-digest`, RFC 9530) when the body is read whole, as on LLM routes; generate the request id the signature covers instead of reusing the client's; and say in the README that upstreams should keep the window short and use TLS from the gateway.
- **Since:** an upstream with `sign_body = true` gets every request body read whole (up to `sign_body_max_bytes`), sent with `content-digest`, and covered by the signature's `v2` tag (#40). Every signature now carries `n`, a nonce the gateway makes at random, which `v2` covers (#41), so an upstream that keeps the nonces it has seen within its time window can refuse a copy. The README shows how.

### 4. Plugins run on the worker thread (4/10, fixed in #41)

- **Where:** `Plugins::on_request` and `on_response` are called inline in `prepare` and `handle` (core) and in the Pingora filters.
- **What:** the fuel limit stops a runaway plugin, but a plugin allowed `fuel = 10000000000` can hold one worker for seconds, and every connection on that worker waits.
- **Suggested follow-up:** cap `fuel` lower (for example 1,000,000,000), or run plugin calls on a blocking pool with a time limit.
- **Since:** `fuel` is capped at 1,000,000,000 per call (#40). Plugin calls run on tokio's blocking pool, never on a thread serving connections, with a time limit per plugin (`timeout_ms`, default 1 s); a call past it fails like any other plugin failure (#41). Since 2027-01-01 a call first runs on the serving thread with at most 100,000 fuel for the route's plugins together (`plugins::INLINE_FUEL`, under 0.3 ms), and only one that needs more moves to the pool: the round trip to the pool cost 40 us a call, ten times the plugin's own work. A worker is still never held for long.

### 5. LLM request bodies are held in memory (3/10, hardened in #38)

- **Where:** `read_whole` (core) and `llm_check` (Pingora).
- **What:** each request on an LLM route keeps its whole body, up to `max_body_bytes` (default 1 MiB, at most 64 MiB), in memory until the check is done. Many slow uploads at the maximum can use a lot of memory.
- **Suggested follow-up:** keep the default, document the product of `max_body_bytes` and expected concurrency, and consider a gateway-wide cap on bytes buffered at once.
- **Since:** `llm.max_buffered_bytes` (default 256 MiB) caps the room all LLM requests in progress hold, counted as `max_body_bytes` each; past it a request gets 503.

### 6. Smaller items (2/10 or less)

- **Portal throttle by client IP:** behind a reverse proxy every user shares one IP, so ten failed sign-ins lock the portal for everyone for a minute. Use the forwarded address only when the proxy is trusted.
- **JWKS refresh threads:** each `jwks_url` starts a thread that keeps running after a reload removes it. Harmless except for long-running gateways that change issuers often.
- **Pingora LLM bodies:** capped at 64 KiB by Pingora's replay buffer, as the README says. A larger body gets 413, never a partly checked request.

## Checked and found sound

### JWT (`src/jwt.rs`)
- The key decides the algorithm, never the token: `allows()` matches the key type and any `alg` in the JWKS, so `none`, RS/HS confusion and key-type swaps are refused.
- HMAC keys come only from `hmac_secret_file`, at least 32 bytes; a JWKS can't add one.
- `crit` is refused, `exp` is required, `nbf`, `iss` and `aud` are checked with the configured leeway, and the subject is plain printable ASCII of at most 256 bytes before it goes into a header.
- `jwks_url` must be `https://` except on loopback. Fetch failures keep the last good keys; with none, every token is refused.

### Mutual TLS and signing
- A client certificate must chain to the configured CA and match a listed SHA-256 fingerprint. Plain HTTP and missing certificates get 401 on `mtls` routes.
- Signing secrets are at least 32 bytes, read from files. Client copies of the signature header, including underscore spellings, are dropped on both engines.

### LLM routes (`llm_gate`, `llm_check`)
- The body is read in full, within the limit, before anything goes upstream, and sent with one `content-length`. `transfer-encoding` is removed.
- A provider on another upstream gets its own TLS name as `host` and its own signature, and the client's copy of the provider key header is replaced.
- A refused request (400, 413, 429, 503) never reaches an upstream.

### Plugins (`src/plugins.rs`)
- No imports, so no files, network or clock. A fresh instance per call, fuel and memory limits, and actions read only within the plugin's memory and at most 256 KiB.
- Header names and values are checked. Framing and connection headers are refused, and the gateway's own identity headers keep the gateway's values.
- A path must pass the same canonical-path check as client paths. A failing plugin fails closed with 500 unless `fail_open`.

### Developer portal (`src/portal.rs`)
- Invites are single use: checked again and removed under the config lock, so two people opening one link get one key. Hashes are compared in constant time.
- The invite token sits after `#` in the link, so it never reaches a server log. The API key is shown once and kept in `sessionStorage`.
- Every response carries `no-store`, `nosniff`, `DENY` framing and a strict CSP. The page script writes text with `textContent` only.
- Failed sign-ins and invites are throttled per IP. A non-loopback listener needs `[portal.tls]` or an explicit `allow_remote`. Invite creation and deletion are behind the admin token.

### Certificates and DNS
- TLS-ALPN-01 answers only for names in an order in progress, and `acme-tls/1` connections are closed after the handshake.
- The DNS command hook runs the configured program with arguments, not a shell. Cloudflare and DigitalOcean tokens come from files, and Route 53 credentials from the usual AWS environment variables. Records are removed after each order.

### Tracing (`src/otel.rs`)
- Spans carry the path without the query, so API keys or tokens in query strings don't reach the collector. `tracestate` is capped at 512 bytes.
- Exports go through the same HTTP client, with TLS verified, and a bounded queue drops spans rather than grow without limit.

### CI
- New jobs keep `contents: read`, use no `pull_request_target`, and pass no untrusted input to a shell.

## Suggested next steps

1. Done: body digests and a gateway-made nonce under the signature (item 3), plugin calls off the worker thread with a time limit (item 4), and the cap on buffered LLM bytes (item 5).
2. Done: the findings of the 2026-12-23 review of #32 to #41, fixed together:
   - The core engine no longer sends a request again after a read timeout on a pooled connection: only a pooled connection the upstream closed or reset is retried on a fresh one. Before, a POST with no body that timed out could reach the upstream twice.
   - Bodies read whole for `sign_body` take room under a gateway-wide cap (256 MiB, `signing::MAX_BUFFERED_BYTES`) before they are read; past it a request gets 503.
   - Card redaction finds a card written next to its CVV or expiry ("4111 1111 1111 1111 123", "12/28 4111…").
   - At most four plugin calls per CPU (16 or more) run at once, those past their time limit included, so slow plugins can't fill the blocking pool; a call past that waits for a slot, and fails as a timed-out one does only if none frees before its time is up (since v0.19.0).
   - Response-only plugin routes no longer log a timeout on every request (fixed earlier).
3. Re-run this review after each feature that adds a new way to sign in or a new listener.

## 2027-01-01: features added since `be8da04` (main @ `826fa80`)

An internal review, by reading code and reproducing findings against a running gateway. It doesn't replace an outside review. It covered shared config and standby sites, the AI and MCP gateway, the Kubernetes controller and service discovery, gRPC (HTTP/2 upstreams, gRPC-Web, JSON transcoding), reliability targets, the hash-chained change history, the response cache and its fleet sharing, OpenAPI import and validation, and secrets from Vault and the cloud KMSs. Slow-client connections are fixed separately (PR 84).

### Fixed

1. **High: a project Editor could read any of the gateway's secrets.** `PUT /api/upstreams/<new>` needed only Routes on some project, and an upstream's `discovery` may be a Consul lookup with `address` and `token_env`. The gateway then sent the variable named by `token_env` (any environment variable or `[secrets.env]` entry: the admin token, an LLM provider key, the fleet secret) as `X-Consul-Token` to the address the Editor chose. Reproduced: the Editor's server received the gateway's `PATH`. `sign_secret_file` (which may be `secret:NAME` or any file) let an Editor sign requests with another project's signing key in the same way. Now setting or changing either, on a new upstream or an existing one, needs Gateway on every project; editing the rest of an upstream that already has them stays project work.
2. **High (Pingora engine): an idempotency key skipped the MCP tool rules.** On a route with both `idempotency` and `[[mcp.route]]`, Pingora answered the key before the MCP check read the body, so a denied `tools/call` with an `Idempotency-Key` header reached the MCP server. Reproduced; the core engine was not affected. A config that puts idempotency keys on an MCP route, or `grpc_json` on an LLM or MCP route (which skips the rules the same way), is now refused. Such a config stops loading after this upgrade, by design.
3. **Medium: a change history rewritten without its key checked out.** With `audit_key_env` set, an entry with no `key` was still checked as plain SHA-256, so someone who could write the file could drop the keys, change entries and recompute the chain; `dwarpal audit verify` said `intact` (the running gateway's head check caught it only until a restart). Now, checked with a key, an unsigned entry after signed ones is `broken`, and a file with no entry signed by the key is `unverified`.
4. **Low: the OpenAPI views showed project users other projects' routes.** `GET /api/openapi` listed every route checking against a spec to a user scoped to one project, and the general trim dropped specs that had routes instead. Each spec now lists only the routes the user may see.

### Open, not fixed here

- Response cache: the key doesn't include the canary choice, so a canary answer can be served to non-canary callers (consistency, not access). Unkeyed headers the upstream reflects (such as `X-Forwarded-Host`) can poison a shared entry, as in any cache: list them in `key_headers`.
- LLM prompt cache: its per-caller scope is the consumer name without how it signed in (the response cache includes both). Only matters where an API key name and a JWT subject can be equal on one route.
- OpenAPI: `oneOf` and `anyOf` are checked branch by branch, up to 64 levels deep, so a spec with nested `oneOf` over recursive objects could make one body costly to check. Bounded by the body limit; an overall step budget would close it.
- Reliability counts shared through Redis are not signed (known): a store writer can raise false burn-rate warnings.

### Checked and found sound

- Shared config and cache copies are HMAC-signed with the fleet secret and checked with `ring::hmac::verify` (constant time); an unsigned or older config is never applied, and purges are signed too.
- The Kubernetes controller honours `allowedRoutes` and needs a ReferenceGrant to reach a Service in another namespace.
- The response cache lets requests with unchecked cookies or `Authorization` by, keeps answers per consumer unless `shared`, and never keeps `Set-Cookie`, `private`, `no-store`, `no-cache` or `Vary: *` answers.
- MCP checks fail closed on bodies that aren't JSON-RPC (including compressed ones).
- gRPC-Web text decoding streams; transcoding is bounded by `max_body_bytes`, serde_json's and prost's nesting limits.
- The secrets status API shows sources, versions and errors, never values; error text names fields, not their contents.

## 2027-01-02: the sign-in methods of v0.20.0 (main @ `562e0e2`)

An internal review of the four ways to sign in added in v0.20.0: external authorization (`auth = "ext"`, #91), HTTP Basic with consumer groups (#92), OAuth 2.0 token introspection (`auth = "oauth"`, #93) and HMAC request signing (`auth = "hmac"`, #95), on both engines, by reading code and reproducing findings against a running gateway. It doesn't replace an outside review.

### Fixed

1. **Medium: a second `Authorization` header reached the upstream unchecked.** On `jwt`, `oauth`, `basic` (with `forward_credentials`) and `hmac` routes the gateway checked the first `Authorization` header and passed every one on. Reproduced on both engines: `Authorization: Bearer alice` plus `Authorization: Bearer forged.jwt.value` was let through as `alice`, and the upstream got both. An upstream that reads the last one (or decodes a JWT itself, trusting the gateway) acted on a credential nobody checked. `Authorization` is a single-value header, so such a request now gets `400`. `ext` routes are unchanged: the auth service gets both and decides.
2. **Medium: refresh, ID and key-bound tokens passed as bearer tokens (`auth = "oauth"`).** Many authorization servers answer `"active": true` for a refresh token whatever `token_type_hint` says (Keycloak: `typ: Refresh`; Ory Hydra: `token_use: refresh_token`), so a long-lived refresh token worked as an access token. A token bound to a DPoP key or a client certificate (`cnf`, RFC 9449 and RFC 8705) passed without its proof, so a stolen one worked. Such answers are now refused with `401 invalid_token`.
3. **Medium: no bound on calls to an auth service (`ext` and `oauth`).** Each request with a new credential is a cache miss and a call, and calls had no cap, so a flood of made-up tokens opened as many connections to the auth service as it sent requests. Now at most 1,024 calls per service are under way (`authcall::MAX_IN_FLIGHT`); past that a request gets `503` at once, whatever `failure_mode` says. This bounds the load; it does not make `failure_mode = "allow"` safe under a flood, since calls within the cap that time out still let their requests through. Use `deny` with an `ip_rate_limit` where that matters.
4. **Low: one client could keep every Basic password check busy.** Slow hashes share a gateway-wide pool of half the cores; one address sending wrong passwords filled it, and everyone else's first sign-in waited and then got `503`. Now, when every slot is busy, an address that already has half the slots' worth of checks under way does not join the queue: it takes a slot only when one is free with nobody queued, so other clients get the next free slot first. It still gets every slot the others leave, so one app sending parallel sign-ins, or many users behind one proxy, is not refused.
5. **Low: HMAC signed header values were read lossily.** A signed value that was not UTF-8 was decoded with replacement characters, so `x-tenant: \xfe` checked out under a signature made for `x-tenant: \xff` (both read as U+FFFD). Reproduced on both engines. Such a value is now refused.
6. **Upgrade note:** after this change, requests with two `Authorization` headers on `jwt`, `basic`, `oauth` and `hmac` routes, and refresh, ID, DPoP-bound and certificate-bound tokens on `oauth` routes, are refused. Deployments that send sender-constrained tokens through an `oauth` route need another route kind for them.
7. **Low: config warnings.** `dwarpal validate` and startup now warn when an `[[ext_auth]]` or `[[oauth_introspection]]` URL is plain `http://` to a host other than loopback (the client's credentials, or the client secret and every token, cross the network unencrypted), and when an `[[oauth_introspection]]` sets no `audience` (any active token the server issued passes, including ones meant for other APIs).

### Open, not fixed here

- Introspection answers are cached up to `cache_secs` (default 60): a revoked token keeps working until its entry expires. Set `cache_secs` lower where revocation must be quick.
- The HMAC replay cache is per gateway: in a fleet a captured request can be replayed once to each other gateway within the clock skew (documented). `host` need not be signed, so a signature can be used once on another host with the same path; sign `host` where routes share paths.
- A Basic user whose hash has another iteration count than most takes a different time to refuse, so its name can be told apart (documented; `dwarpal hash-password` uses one count).
- With an `oauth` consumer taken from `client_id` or `username` (no `sub`), a client and a user with the same name share one consumer name; the upstream sees `x-consumer-auth: oauth:<endpoint>` for both.
- The auth services are reached with the system's trusted certificates only; there is no setting for a private CA.

### Checked and found sound

- External authorization: the request head sent to the service is built from values the client can't use to add lines (both engines' parsers refuse CR and LF), the client's `x-forwarded-*` can't be forwarded, the path is the router's checked path (no `..`, `//` or encoded slashes) so a client can't reach another path on the service, and the body is never sent. The answer cache keys on everything sent plus the trusted client address, not the request id or a client-written `x-forwarded-for`. Copied headers and the consumer header are removed from the client's request under any spelling (`x_user_id` too) on both engines, also on `failure_mode = "allow"`. Set-Cookie answers and redirects are never cached.
- Connections to auth services are read with the core's strict response parser; a `101` or a body over 64 KiB is an error, a connection with bytes past the answer is closed rather than reused, and a pooled connection is retried only when the service closed it before answering.
- Basic: PBKDF2-HMAC-SHA256 with ring's constant-time verify, at least 10,000 iterations; an unknown user costs a dummy hash; the cache holds an HMAC of `user:password` under a per-store random key and is dropped when users change; the password is removed before the upstream and plugins unless `forward_credentials`.
- Introspection: the client secret is never inline, never in the admin API or `Debug`; tokens over 16 KiB are refused without a call; cache keys are an HMAC of the token; `exp` and `nbf` are checked on every request, cached answers included, and a cache entry never outlives `exp`; an endpoint failure never lets a request through.
- HMAC: `hmac-sha1` is refused; `(request-target)` and a date must be signed (and `digest` with `hmac_validate_body`); dates are checked before any HMAC; the signature is compared in constant time; replays are keyed on the decoded signature, so another base64 spelling is no new signature; the replay cache fails closed when full. Digest checks run on the core's HTTP/1.1, HTTP/2 and HTTP/3 paths and on Pingora (up to 64 KiB), and `hmac_validate_body` is refused on LLM and MCP routes, whose bodies take another path.
