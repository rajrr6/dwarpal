# Dwarpal design

## Goals

- **Small, readable core.** Every decision (route, auth, limit) is plain Rust
  with unit tests; Pingora is used only for networking and the request
  lifecycle.
- **Secure by default.** Hashed keys, constant-time compare, credentials never
  forwarded upstream, identity headers set only by the gateway, nothing
  sensitive in logs.
- **One config file**, checked completely at startup.
- **Room to grow** into AI-aware traffic control and payments-grade security
  without a rewrite.

Non-goals for v0.1: a database, an admin API, a UI, or clustering.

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

background services: one TCP health check per upstream
```

| Module | Job |
|---|---|
| `config` | TOML types and validation |
| `router` | compile routes, match host/method/path, strip prefixes |
| `auth` | SHA-256 key store with constant-time lookup |
| `ratelimit` | token buckets in a concurrent map, bounded memory |
| `proxy` | the Pingora `ProxyHttp` implementation |
| `access_log` | JSON log lines |

### Routing

Routes are sorted once at startup: exact host, then wildcard host, then any
host; within each group the longest path prefix wins; ties keep config order.
Prefixes match on whole path segments (`/users` matches `/users/1`, not
`/usersx`). If a path matches but no route allows the method, the answer is
405 rather than 404.

### Auth

Config holds `key_sha256`, never a plain key. On each request the presented
key is hashed and compared to every stored hash with a constant-time compare,
so timing does not reveal which key, if any, matched. API keys are long random
secrets, so a fast hash is the right tool; passwords would need a slow one.

### Rate limiting

A token bucket per `(route, consumer)`, or `(route, client IP)` for public
routes. A consumer's own limit replaces the route's. Buckets live in memory per
instance; when the map passes 100,000 entries, buckets idle for a minute are
dropped. Shared state across instances (for example Redis) is planned.

## Roadmap

| Round | Scope |
|---|---|
| 1 (this) | routing, load balancing, TCP health checks, API keys, rate limits, JSON logs, CI |
| 2 | TLS listener, hot reload, Prometheus metrics, timeouts and retries, HTTP health checks |
| 3 | AI-aware: token-based limits from LLM responses, provider routing and fallback, spend budgets, PII redaction |
| 4 | Security: mTLS, HMAC request signing, JWT, IP allow lists, audit log |
| 5 | WebAssembly plugins, shared rate-limit store |

## Licensing and naming rules

- Original code only, Apache 2.0, with `SPDX-License-Identifier` in every file.
- Dependencies must be under licenses in `deny.toml`; CI checks this.
- Ideas common to gateways (routing, limits, plugins) are used freely; no code
  is copied from NGINX or Kong, and neither name or logo is used in branding.
