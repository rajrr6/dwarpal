# Security review: Dwarpal `main` @ `fb48803`

**Date:** 2026-12-21
**Repository:** `rajrr6/dwarpal`, branch `main`, commit `fb48803` ("Merge fuzzing, Prometheus metrics and automatic certificates")
**Method:** code-only review; nothing was built or run. Each candidate finding got a separate false-positive check and a confidence score from 1 to 10. Findings below 8/10 are not reported as vulnerabilities.

## Result

**No vulnerabilities met the reporting bar (8/10 confidence or higher).**

Two of the filtered candidates are real gaps that depend on how the gateway is deployed. They are worth fixing as hardening (see below).

## Scope

The whole codebase on `main`, with most of the effort on code new since the last review (`dd38bc5`):

| Area | Files |
|---|---|
| Custom proxy core (HTTP/1.1, HTTP/2, HTTP/3, TLS listeners, WebSocket upgrades, upstream pool) | `src/fastcore.rs` |
| Automatic certificates (ACME HTTP-01, certificate reload) | `src/certs.rs` |
| Prometheus metrics | `src/metrics.rs` |
| Config, startup, Pingora engine, routing, stats, access log | `src/config.rs`, `src/main.rs`, `src/proxy.rs`, `src/router.rs`, `src/stats.rs`, `src/access_log.rs` |
| Container and CI | `Dockerfile`, `.github/workflows/*.yml` |

The admin API, dashboard, auth and runtime code were reviewed earlier and are unchanged. They were re-checked at lower priority. Benchmark result data, docs and test-only files were out of scope.

## Filtered out: below 8/10 confidence

### 1. Routing and auth use the raw path, with no normalisation (7/10)

- **Where:** `src/router.rs:135` (`prefix_matches`); call sites `src/fastcore.rs:1106`, `src/fastcore.rs:1125` and `src/proxy.rs:158-160`. Forwarding: `src/fastcore.rs:1238-1242`.
- **What:** The route, which decides auth mode, key scope (`may_call`), rate limit and method filter, comes from a case-sensitive prefix match on the raw request path. Neither engine decodes percent-escapes, case-folds, resolves `.` and `..`, merges `//`, or handles `;params`. The only check is that the target starts with `/`. The raw target is what goes to the upstream.
- **Example:** a public catch-all and a key-protected route on the same upstream:

  ```toml
  [[route]]
  name = "site"
  path_prefix = "/"
  upstream = "app"

  [[route]]
  name = "admin"
  path_prefix = "/admin"
  upstream = "app"
  auth = "api_key"
  ```

  Each of these requests, sent without a key, matches `site` and is forwarded unchanged:

  | Request | Upstreams that serve it as `/admin/users` |
  |---|---|
  | `GET /%61dmin/users` | servers that percent-decode (Spring, Kestrel, most servlet containers) |
  | `GET /ADMIN/users` | case-insensitive routers (Express default, ASP.NET Core) |
  | `GET /admin;x/users` | servers that strip path parameters (Tomcat, Spring, Jetty) |
  | `GET /x/../admin/users`, `GET //admin/users` | servers that clean dot-segments or merge slashes |

  The same trick lets a key limited to one route reach another route on the same upstream.
- **Why below the bar:** it needs a less-protected route that catches the altered path (such as a `/` catch-all), and an upstream that normalises paths. Without a catch-all, these requests get a 404.
- **Fix:** canonicalise the path once, before routing, in both engines:
  1. Decode unreserved percent-escapes.
  2. Resolve `.` and `..` (RFC 3986 §5.2.4) and merge repeated `/`.
  3. Reject ambiguous forms with 400: `%2F`, `%5C`, `%2E` dot-segments, `..` above the root, NUL, invalid escapes, and `;` in segments (or treat `;` as a delimiter).
  4. Route and forward the same canonical path, or reject any request whose raw and canonical forms differ.

  Document the behaviour in the README, and add tests for each form above on both engines.

### 2. Underscore spellings of the consumer header get through (6/10)

- **Where:** `src/fastcore.rs:1249-1257` (filter) and `src/fastcore.rs:1278-1280` (gateway value appended); `src/proxy.rs:323-329` (Pingora engine).
- **What:** Client copies of the API key and consumer headers are removed only on an exact, case-insensitive name match. `X_Consumer_Name: admin` reaches the upstream in both engines, over HTTP/1.1, HTTP/2 and HTTP/3. The README tells upstreams the client's copy of the consumer header is dropped.
- **Impact:** upstreams that treat `_` and `-` as the same name (CGI/WSGI-style `HTTP_X_CONSUMER_NAME`) see a client-chosen identity:
  - **Public routes:** the gateway sets no consumer header, so the forged value is the only one.
  - **Authenticated routes:** the client's copy comes before the gateway's, so the result depends on the server. For example, gunicorn before 22 joins them as `admin,realconsumer`.
- **Affected upstreams:** gunicorn before 22, Puma before 6.4.3 (CVE-2024-45614), some uWSGI, CGI and Rack setups. Not affected: modern gunicorn, Puma and Werkzeug, Apache, nginx with its default `underscores_in_headers off`, and Go, Node and Java servers.
- **Fix:** in both engines, compare header names with `_` treated as `-`, and drop any client header that then matches the API key header, the consumer header or `x-request-id`. Simpler: drop every header containing `_` by default, as NGINX does, with a setting to allow them. Add tests using `X_Consumer_Name` over HTTP/1.1 and HTTP/2.

### 3. Chunked request trailers forwarded unchanged (3/10, false positive)

- **Where:** `src/fastcore.rs:656-671` (decoder), `src/fastcore.rs:716-731` (`copy_body`). Core engine, HTTP/1.1 only.
- **What:** Trailer fields after the last chunk (for example `0\r\nx-consumer-name: admin\r\n\r\n`) reach the upstream unfiltered. HTTP/2 and HTTP/3 bodies already end with a clean `0\r\n\r\n`, and the Pingora engine does not pass trailers on.
- **Why a false positive:** it only matters if the upstream merges undeclared trailers into request headers. That is non-default and against RFC 9110 §6.5.1 on Node, Go, Apache, Tomcat, nginx and the Python servers.
- **Optional fix:** end forwarded request bodies with `0\r\n\r\n`, as the HTTP/2 and HTTP/3 paths do.

### 4. `Transfer-Encoding` accepted on HTTP/1.0 (2/10)

- **Where:** `src/fastcore.rs:548-556`.
- **Why below the bar:** no desync is possible, because the gateway never keeps an HTTP/1.0 upstream connection alive. Rejecting it, as NGINX does, would only match the project's NGINX-parity goal.

## Checked and found sound

### Request smuggling (core engine)
- `Content-Length` must be digits only and appear once (even `0` and `0000` together are refused).
- `Transfer-Encoding` must be exactly `chunked`; `Content-Length` and `Transfer-Encoding` together are refused.
- obs-fold, whitespace before the colon, and CTL or NUL characters in values are rejected. Bare-LF heads are rewritten with CRLF.
- The chunk decoder is strict: hex size of at most 15 digits, no bare LF, exact CRLF after data and in trailers.
- The upstream request always carries one canonical length.

### Auth on every request
- Every pipelined or keep-alive request, and every HTTP/2 and HTTP/3 stream, goes through the same checks.
- When the gateway answers itself (401, 404 and so on), the connection is kept only if the request had no body.
- Absolute-form targets (`GET http://host/...`) and repeated `Host` headers are refused.
- The route is chosen on the same host the upstream receives; `:authority` wins on HTTP/2 and HTTP/3.

### Header rewriting
- Every copy of the API key and consumer headers is removed (exact name, any case). The consumer header is set only from the authenticated key.
- `x-request-id` is kept only if valid, otherwise generated. `x-forwarded-proto` is overwritten, and `x-forwarded-for` appends the real peer address.
- Hop-by-hop headers are dropped. `Connection` is never forwarded, so a client can't make the upstream drop headers by naming them there.

### Upgrades and the upstream pool
- A tunnel opens only on an upstream 101 to a real upgrade request. After an upgrade, neither connection is reused.
- 1xx (except 101), HEAD, 204 and 304 responses are framed correctly. A body that runs until close is never pooled.
- A connection goes back to the pool only after a complete, cleanly framed exchange with an empty buffer. Any error drops it.
- The TLS pool is keyed by address and server name, so a connection for one name is never reused for another.

### HTTP/2 and HTTP/3
- The h2 crate rejects connection-specific headers and CR, LF and NUL, and enforces `content-length` against DATA frames. CONNECT is refused.
- Each stream is rebuilt as an HTTP/1.1 head and goes through the same checks as HTTP/1.1. 0-RTT is not enabled.

### Upstream TLS
- rustls with the system's trusted roots and standard WebPKI certificate and hostname checks; no verification bypass.
- The Pingora engine uses peer verification, on by default.

### ACME certificates
- Challenge tokens are served from an in-memory map with an exact match: no file access, so no path traversal. Only the gateway adds tokens, and they are removed after each order.
- Account and key files are written with mode `0600` and moved into place atomically.
- The self-signed placeholder is never treated as the issued certificate.

### Metrics
- Exposes counters, route names and upstream target addresses only; no secrets.
- Loopback is enforced unless `allow_remote` is set, and changing the listener needs a restart.
- Label values are escaped.

### Admin dashboard, Dockerfile and CI
- The dashboard renders data with `textContent` only, so recorded paths can't inject HTML.
- The image runs as a non-root user (uid 10001) and contains no secrets.
- No workflow uses `pull_request_target`. `workflow_dispatch` inputs reach shell commands only through `env:`, and every workflow has `contents: read` permissions.

## Suggested next steps

1. Normalise paths before routing (item 1). This is the most valuable fix: it turns route-level auth into a dependable boundary whatever the upstream.
2. Drop or match underscore variants of the identity headers (item 2).
3. Optionally, drop request trailers and reject `Transfer-Encoding` on HTTP/1.0 (items 3 and 4).
4. Add end-to-end tests for each case on both engines.
