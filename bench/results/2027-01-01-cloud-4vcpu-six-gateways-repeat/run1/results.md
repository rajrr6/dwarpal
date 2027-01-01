| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 105,278 | 0.041 | 1.974 | 0 | n/a | n/a |
| 16 | dwarpal | 113,164 | 0.123 | 0.331 | 0 | 30.4 | 26.4 |
| 16 | nginx | 110,780 | 0.124 | 0.339 | 0 | 21.0 | 19.6 |
| 16 | kong | 45,010 | 0.315 | 1.026 | 0 | 314.9 | 189.0 |
| 16 | envoy | 33,931 | 0.451 | 0.797 | 0 | 21.1 | 16.9 |
| 16 | traefik | 24,782 | 0.526 | 4.332 | 0 | 45.2 | 17.4 |
| 16 | apisix | 61,864 | 0.241 | 0.588 | 0 | 101.4 | 81.2 |
| 64 | baseline | 140,621 | 0.116 | 12.153 | 0 | n/a | n/a |
| 64 | dwarpal | 136,028 | 0.121 | 11.095 | 0 | 41.7 | 26.4 |
| 64 | nginx | 131,540 | 0.126 | 12.113 | 0 | 24.2 | 19.6 |
| 64 | kong | 49,753 | 1.204 | 3.188 | 0 | 316.9 | 189.0 |
| 64 | envoy | 41,672 | 1.484 | 2.801 | 0 | 30.6 | 16.9 |
| 64 | traefik | 25,804 | 2.148 | 8.993 | 0 | 79.1 | 17.4 |
| 64 | apisix | 73,593 | 0.824 | 1.963 | 0 | 101.9 | 81.2 |
| 256 | baseline | 166,103 | 0.413 | 12.528 | 0 | n/a | n/a |
| 256 | dwarpal | 151,612 | 0.412 | 12.651 | 0 | 41.7 | 26.4 |
| 256 | nginx | 142,580 | 0.437 | 12.821 | 0 | 24.8 | 19.6 |
| 256 | kong | 45,970 | 5.071 | 12.479 | 0 | 316.9 | 189.0 |
| 256 | envoy | 39,754 | 6.273 | 9.947 | 0 | 31.3 | 16.9 |
| 256 | traefik | 24,074 | 9.661 | 24.559 | 0 | 108.5 | 17.4 |
| 256 | apisix | 64,596 | 3.732 | 7.995 | 0 | 107.7 | 81.2 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2027-01-01T08:27:54Z
cpu: Intel(R) Xeon(R) Processor @ 2.30GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v5796
docker: 29.10.2
oha: oha 1.17.0
dwarpal_commit: 0e10e1e
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 15s
concurrency: 16 64 256
scheme: http
image_dwarpal: dwarpal:bench sha256:4a4582fa59a6c3eb0db7b7988692f12b4484978716b28afd8c07399023433360
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
image_kong: kong/kong:3.9.5 sha256:4bbd3148c708da48a8495bc75d86b4863e62ca056b9f22d6ff52e982a2446da1
image_envoy: envoyproxy/envoy:v1.40.2 sha256:8de97e654644827d62afdbf7e1d3dc9fee01a8690d410dd1c63a30dc6b6cecbb
image_traefik: traefik:v3.8.3 sha256:1b619d8d1a5b81c0669c88bb131d09e8fbf578f5105e6d4bc516121ef7db0a09
image_apisix: apache/apisix:3.21.0-debian sha256:1741a8e1186e5c39ea10e6b4fb3e682534d1705efb8328195de5b41ad0657380
```
