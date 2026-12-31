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
- **Since:** `fuel` is capped at 1,000,000,000 per call (#40). Plugin calls run on tokio's blocking pool, never on a thread serving connections, with a time limit per plugin (`timeout_ms`, default 1 s); a call past it fails like any other plugin failure (#41).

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
   - At most four plugin calls per CPU (16 or more) run at once, those past their time limit included, so slow plugins can't fill the blocking pool; a call past that fails as a timed-out one does.
   - Response-only plugin routes no longer log a timeout on every request (fixed earlier).
3. Re-run this review after each feature that adds a new way to sign in or a new listener.
