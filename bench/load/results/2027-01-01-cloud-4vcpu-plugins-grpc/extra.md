## Features under load

Each one on its own, at the most this machine can send (64 connections, 10s), next to the same gateway with nothing on.

| Feature | Requests/s | vs nothing on | Memory |
|---|---:|---:|---:|
| Nothing on (HTTP/1.1 upstream) | 116,502/s, p99 11.6 ms | 100% | 38 MiB |
| API key, per-key limit, counts shared through Redis | 110,113/s, p99 11.4 ms | 95% | 38 MiB |
| JWT (HS256) | 118,964/s, p99 4.0 ms | 102% | 38 MiB |
| WebAssembly plugin (security-headers) | 91,927/s, p99 1.4 ms | 79% | 40 MiB |
| Tracing, every request sampled | 92,094/s, p99 2.3 ms | 79% | 47 MiB |
| HTTP/2 upstream (h2c) | 102,235/s, p99 1.5 ms | 88% | 41 MiB |
| gRPC, unary calls, HTTP/2 both ways | 49,582/s, p99 4.4 ms | 43% | 54 MiB |
| AI gateway: token counts, spend, prompt check | 91,939/s, p99 2.3 ms | 79% | 43 MiB |

gRPC with h2load (64 connections, 1 or 10 calls at once on each), through the gateway and straight to the NGINX upstream:

| Calls at once per connection | NGINX alone | Through the gateway | Share |
|---:|---:|---:|---:|
| 1 | 53,411/s | 65,354/s (653,538 answered 200) | 122% |
| 10 | 75,181/s | 61,349/s (613,490 answered 200) | 82% |

