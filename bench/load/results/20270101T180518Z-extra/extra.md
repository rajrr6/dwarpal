## Features under load

Each one on its own, at the most this machine can send (64 connections, 10s), next to the same gateway with nothing on.

| Feature | Requests/s | vs nothing on | Memory |
|---|---:|---:|---:|
| Nothing on (HTTP/1.1 upstream) | 95,581/s, p99 10.3 ms | 100% | 36 MiB |
| API key, per-key limit, counts shared through Redis | 92,682/s, p99 8.3 ms | 97% | 36 MiB |
| JWT (HS256) | 91,367/s, p99 3.9 ms | 96% | 36 MiB |
| WebAssembly plugin (security-headers) | 31,082/s, p99 5.7 ms, 5954 failed ({'200': 304872, '500': 5954} {}) | 33% | 184 MiB |
| Tracing, every request sampled | 69,340/s, p99 3.4 ms | 73% | 43 MiB |
| HTTP/2 upstream (h2c) | 76,001/s, p99 2.6 ms | 80% | 40 MiB |
| gRPC, unary calls, HTTP/2 both ways | 39,451/s, p99 16.4 ms | 41% | 59 MiB |
| AI gateway: token counts, spend, prompt check | 80,362/s, p99 2.6 ms | 84% | 41 MiB |

