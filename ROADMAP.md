# Dwarpal roadmap

Dwarpal aims to beat NGINX and Kong where they are weakest for API traffic,
and to prove each claim with numbers anyone can reproduce.

## Done

- **v0.1:** routing, round-robin load balancing, health checks, hashed API
  keys, token-bucket rate limits, JSON access logs, CI with license checks.
- **v0.2:** admin dashboard and API, live config changes without reloads,
  traffic stats, audit log.
- **v0.3 (this round):** repeatable benchmarks against NGINX and Kong
  ([bench/](bench/README.md)), Dockerfile, access log switch.

## Where Dwarpal can win

| # | Area | NGINX open source today | Dwarpal goal |
|---|---|---|---|
| 1 | Changes without reloads | Config changes apply by reloading, which starts new worker processes | Already live for routes, upstreams and keys. Extend to TLS certificates and plugins |
| 2 | Connection reuse | Each worker process keeps its own upstream keep-alive pool | Pingora shares one pool across threads. Cloudflare reported large CPU and memory savings from this when it replaced NGINX with Pingora; measure it for Dwarpal |
| 3 | Safe plugins | Extensions are C modules, njs or Lua (via OpenResty) | WebAssembly plugins: sandboxed, any language, hot-loaded |
| 4 | Built-in observability | Basic status page; tracing and metrics need extra modules | OpenTelemetry traces and Prometheus metrics on by default |
| 5 | Automatic HTTPS | ACME certificates need a separate module or tool | Certificates issued and renewed by themselves, plus HTTP/3 to match NGINX |
| 6 | AI and fintech traffic | Not built in | Token-based limits and LLM provider routing; mTLS, request signing, JWT |

## Proof

- **Benchmarks:** requests per second, p50/p99 latency and memory against
  NGINX and Kong on the same machine, with versions, hardware and configs
  published. Run on dedicated hardware before making any public claim.
- **Fuzzing and security review:** fuzz the router, config parser and admin
  API; publish a threat model; invite an outside review.
- **Five-minute start:** docs and a one-line Docker start.

## Order of work

1. Benchmarks (this round), then fix whatever they show is slow.
2. Prometheus metrics and OpenTelemetry tracing.
3. TLS on all listeners, automatic certificates, live certificate reload.
4. WebAssembly plugins.
5. AI-aware limits and LLM routing.
6. mTLS, request signing, JWT; fuzzing and security review.
7. Developer portal.

NGINX is a trademark of F5, Inc. Kong is a trademark of Kong Inc. Dwarpal is
not affiliated with either.
