# Dwarpal roadmap

Dwarpal aims to beat NGINX and Kong where they are weakest for API traffic,
and to prove each claim with numbers anyone can reproduce.

## Done

- **v0.1:** routing, round-robin load balancing, health checks, hashed API
  keys, token-bucket rate limits, JSON access logs, CI with license checks.
- **v0.2:** admin dashboard and API, live config changes without reloads,
  traffic stats, audit log.
- **v0.3:** repeatable benchmarks against NGINX and Kong
  ([bench/](bench/README.md)), Dockerfile, access log switch.
- **v0.4:** leaner request path, 7 to 30% more requests per
  second on the same machine, level with Kong; optional `work_stealing`
  switch (about 20% more again, with less even load).
- **v0.5:** Dwarpal's own proxy core, now the default engine:
  one worker per CPU core like NGINX, 2.3 to 2.7 times the Pingora engine and
  between 6% behind and 11% ahead of NGINX on Alpine on the benchmark machine
  (within about 8% either way of NGINX on Debian, v0.7). Pingora stays
  as the `pingora` engine.
- **v0.6:** TLS to upstreams and WebSocket upgrades in the core
  engine, so it covers everything the Pingora engine did.
- **v0.7:** HTTPS listeners (`[server.tls]`) on both engines,
  and HTTPS benchmarks against NGINX.
- **v0.8:** HTTP/2 for clients on the HTTPS listener, on both
  engines, and HTTP/2 benchmarks against NGINX.
- **v0.9:** HTTP/3 over QUIC for clients in the core engine.
- **v0.10:** fuzzing of the core engine's HTTP handling
  ([fuzz/](fuzz/README.md)), which found a repeated `Content-Length` passing
  upstream; both engines now refuse it, and the Pingora engine runs the
  same smuggling checks as the core.
- **v0.11:** Prometheus metrics on their own listener.
- **v0.12:** automatic certificates over ACME and live reload
  of certificate files.
- **v0.13:** OpenTelemetry tracing: W3C trace context in and
  out, one span per request, OTLP/HTTP export, on both engines.
- **v0.14:** HTTPS for the admin and metrics listeners, and
  automatic certificates and certificate reload on the Pingora engine.
- **v0.15:** TLS-ALPN-01 and DNS-01 challenges, and wildcard
  certificates through Cloudflare or any DNS service with a script.
- **v0.16:** JWT bearer tokens, mutual TLS with pinned client
  certificates, and signed requests to upstreams.
- **v0.17 (first published release):** smarter load balancing, circuit
  breaker, canaries and mirroring; idempotency keys; request shaping;
  policies, attack detection and blocking; projects, users and roles;
  many gateways from one config; Kubernetes Gateway API and service
  discovery; AI spend budgets, prompt cache and MCP tool rules.
- **v0.18:** gRPC (HTTP/2 to upstreams, h2c, trailers, bidirectional
  streams, gRPC health checks); reliability targets with error budgets and
  burn-rate warnings; a tamper-evident change history; an HTTP response
  cache; OpenAPI import and request validation; secrets from Vault, AWS,
  Google Cloud and Azure; benchmarks against Envoy, Traefik and APISIX.
- **v0.19:** response cache and reliability counts shared across a
  site's gateways; OpenAPI checks on upstream answers; gRPC-Web, JSON to
  gRPC transcoding and Kubernetes GRPCRoute; load tests; faster API keys,
  routes, brotli and cached compression; security fixes.
- **v0.20:** external authorization, HTTP Basic, OAuth 2.0 token
  introspection and HMAC signing; consumer groups; JSON and query-string
  transforms; log shipping; maintenance mode and bot blocking; faster
  plugins and new HTTPS connections.

## Where Dwarpal can win

| # | Area | NGINX open source today | Dwarpal goal |
|---|---|---|---|
| 1 | Changes without reloads | Config changes apply by reloading, which starts new worker processes | Already live for routes, upstreams and keys. Extend to TLS certificates and plugins |
| 2 | Connection reuse | Each worker process keeps its own upstream keep-alive pool | Pingora shares one pool across threads. Cloudflare reported large CPU and memory savings from this when it replaced NGINX with Pingora; measure it for Dwarpal |
| 3 | Safe plugins | Extensions are C modules, njs or Lua (via OpenResty) | WebAssembly plugins: sandboxed, any language, hot-loaded |
| 4 | Built-in observability | Basic status page; tracing and metrics need extra modules | OpenTelemetry traces and Prometheus metrics built in (both in since v0.13) |
| 5 | Automatic HTTPS | ACME certificates need a separate module or tool | Certificates issued and renewed by themselves (in since v0.12, with HTTP/3 since v0.9) |
| 6 | AI and fintech traffic | Not built in | Token limits, spend budgets in dollars, a prompt cache, prompt checks and LLM provider routing; an MCP gateway with tool rules; mTLS, request signing, JWT |

## Proof

- **Benchmarks:** requests per second, p50/p99 latency and memory against
  NGINX and Kong on the same machine, with versions, hardware and configs
  published. Run on dedicated hardware before making any public claim.
- **Fuzzing and security review:** the request parser, chunked decoder and
  upstream request head are fuzzed in CI ([fuzz/](fuzz/README.md)). Next:
  the router, config parser and admin API; publish a threat model; invite an
  outside review.
- **Five-minute start:** docs and a one-line Docker start.

## Order of work

1. Benchmarks, then fix whatever they show is slow. The core engine (v0.5)
   closed most of the gap to NGINX, and its HTTP parser is fuzzed. Next: a benchmark on
   dedicated hardware with 8 or more cores and a faster upstream, with
   several runs, before any claim of beating NGINX.
2. OpenTelemetry tracing (in since v0.13, with Prometheus metrics since v0.11).
3. Certificates: in. TLS for the admin and metrics listeners and
   certificates on the Pingora engine since v0.14; TLS-ALPN-01, DNS-01
   and wildcards since v0.15. Next: more DNS providers built in.
4. WebAssembly plugins.
5. AI-aware limits and LLM routing; spend budgets, a prompt cache, prompt checks and an MCP gateway are in too.
6. mTLS, request signing and JWT (in since v0.16); fuzzing and security
   review.
7. Developer portal.

NGINX is a trademark of F5, Inc. Kong is a trademark of Kong Inc. Dwarpal is
not affiliated with either.
