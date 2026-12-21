# Dwarpal

**Dwarpal** (द्वारपाल, "gatekeeper") is a config-driven API gateway written in
Rust and built on [Pingora](https://github.com/cloudflare/pingora), the
open-source proxy framework from Cloudflare.

It sits in front of your services and decides, for every request: which
service it goes to, whether the caller is allowed in, and whether the caller
is over its limit. The long-term aim is a gateway with AI-aware traffic
controls and payments-grade security built in rather than bolted on.

> Status: **v0.1, early.** The core request path works and is tested. It is not
> production-hardened yet. See the [roadmap](#roadmap).

## What works today

- **Routing** by path prefix (whole segments), host (exact or `*.wildcard`) and
  method. Longest, most specific match wins. Optional prefix stripping.
- **Load balancing** round robin across targets, with **TCP health checks**.
- **API key auth.** Keys are stored only as SHA-256 hashes and compared in
  constant time. Keys can be limited to some routes. The client's key is
  removed before the request reaches your service, which gets the consumer's
  name in a header instead (a client-sent copy of that header is dropped).
- **Rate limiting** with token buckets, per route and per consumer (or per
  client IP on public routes). Standard `RateLimit-Limit`,
  `RateLimit-Remaining` and `Retry-After` headers.
- **Structured access logs**, one JSON line per request, with a request id that
  is passed to the upstream and returned to the client. Query strings, keys and
  bodies are never logged.
- **Config validation** that fails fast at startup with a clear message.

## Quick start

```sh
cargo build --release
./target/release/dwarpal validate --config examples/gateway.toml
./target/release/dwarpal run --config examples/gateway.toml
```

Make a key hash for the config (the key is read from stdin, so it stays out of
your shell history):

```sh
printf '%s' 'your-long-random-key' | ./target/release/dwarpal hash-key
```

Call a protected route:

```sh
curl -H 'Host: api.example.com' -H 'x-api-key: your-long-random-key' \
     http://127.0.0.1:8080/api/payments/42
```

## Configuration

Config is TOML. A full example is in [`examples/gateway.toml`](examples/gateway.toml).

| Section | Key | Meaning |
|---|---|---|
| `[server]` | `listen` | `ip:port` to listen on |
| | `threads` | proxy worker threads (optional) |
| | `health_path` | path the gateway answers itself (default `/__dwarpal/health`) |
| | `api_key_header` | header that carries the key (default `x-api-key`) |
| | `consumer_header` | header set for the upstream (default `x-consumer-name`) |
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
| 404 | `no_route` | no route matches |
| 405 | `method_not_allowed` | path matches, method doesn't |
| 401 | `unauthorized` | key missing or wrong |
| 403 | `forbidden` | key valid but not allowed on this route |
| 429 | `rate_limited` | over the limit; see `Retry-After` |
| 502/503 | | upstream unreachable or no healthy target |

## Design

See [docs/DESIGN.md](docs/DESIGN.md) for the architecture and roadmap.

## Roadmap

1. **Hardening:** TLS on the listener, hot config reload, Prometheus metrics,
   active HTTP health checks, retries and timeouts per route.
2. **AI-aware gateway:** token-based rate limits for LLM APIs, routing and
   fallback between LLM providers, per-consumer spend budgets, prompt/response
   redaction of personal data.
3. **Payments-grade security:** mTLS to clients and upstreams, HMAC request
   signing and verification, JWT auth, IP allow lists, audit logs.
4. **Plugins:** a WebAssembly plugin interface so custom logic runs sandboxed.
5. **Scale-out:** shared rate-limit state across instances.

## Development

Built and tested on stable Rust (1.97); CI uses the latest stable.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

`tests/gateway.rs` starts the real binary against a small echo backend and
checks routing, auth, header handling and rate limits end to end.

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

Dwarpal is an independent project. It is not affiliated with or endorsed by
Cloudflare, F5 (NGINX) or Kong Inc. Pingora, NGINX and Kong are trademarks of
their respective owners.
