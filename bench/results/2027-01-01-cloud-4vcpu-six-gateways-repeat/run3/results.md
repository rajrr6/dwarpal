| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 100,647 | 0.051 | 1.717 | 0 | n/a | n/a |
| 16 | dwarpal | 85,953 | 0.161 | 0.530 | 0 | 32.5 | 28.5 |
| 16 | nginx | 93,629 | 0.150 | 0.411 | 0 | 18.1 | 16.8 |
| 16 | kong | 42,612 | 0.341 | 1.182 | 0 | 299.2 | 172.9 |
| 16 | envoy | 32,915 | 0.461 | 0.898 | 0 | 19.0 | 14.9 |
| 16 | traefik | 23,468 | 0.554 | 4.361 | 0 | 47.8 | 18.0 |
| 16 | apisix | 58,254 | 0.239 | 0.724 | 0 | 90.6 | 69.1 |
| 64 | baseline | 116,849 | 0.138 | 12.218 | 0 | n/a | n/a |
| 64 | dwarpal | 120,040 | 0.197 | 10.173 | 0 | 44.0 | 28.5 |
| 64 | nginx | 117,970 | 0.161 | 11.583 | 0 | 21.5 | 16.8 |
| 64 | kong | 44,170 | 1.330 | 4.022 | 0 | 302.0 | 172.9 |
| 64 | envoy | 40,626 | 1.511 | 2.809 | 0 | 28.8 | 14.9 |
| 64 | traefik | 24,713 | 2.244 | 9.470 | 0 | 80.8 | 18.0 |
| 64 | apisix | 67,966 | 0.869 | 2.364 | 0 | 93.6 | 69.1 |
| 256 | baseline | 130,654 | 0.469 | 12.914 | 0 | n/a | n/a |
| 256 | dwarpal | 119,845 | 0.812 | 13.536 | 0 | 44.0 | 28.5 |
| 256 | nginx | 112,780 | 0.913 | 13.906 | 0 | 21.7 | 16.8 |
| 256 | kong | 40,490 | 6.083 | 13.973 | 0 | 302.0 | 172.9 |
| 256 | envoy | 35,572 | 7.138 | 11.349 | 0 | 29.3 | 14.9 |
| 256 | traefik | 21,065 | 11.130 | 28.276 | 0 | 99.0 | 18.0 |
| 256 | apisix | 59,598 | 4.283 | 7.996 | 0 | 96.0 | 69.1 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2027-01-01T08:40:42Z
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
