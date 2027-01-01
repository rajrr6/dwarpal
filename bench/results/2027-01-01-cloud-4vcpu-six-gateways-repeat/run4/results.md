| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 104,164 | 0.047 | 1.764 | 0 | n/a | n/a |
| 16 | dwarpal | 99,991 | 0.134 | 0.428 | 0 | 30.5 | 26.2 |
| 16 | nginx | 105,681 | 0.130 | 0.374 | 0 | 18.2 | 16.6 |
| 16 | kong | 40,737 | 0.315 | 1.131 | 0 | 299.4 | 173.2 |
| 16 | envoy | 34,660 | 0.438 | 0.840 | 0 | 19.1 | 14.9 |
| 16 | traefik | 24,837 | 0.522 | 4.325 | 0 | 42.5 | 17.1 |
| 16 | apisix | 61,179 | 0.240 | 0.619 | 0 | 88.9 | 69.2 |
| 64 | baseline | 127,285 | 0.137 | 12.185 | 0 | n/a | n/a |
| 64 | dwarpal | 126,349 | 0.192 | 9.176 | 0 | 43.5 | 26.2 |
| 64 | nginx | 118,846 | 0.192 | 9.276 | 0 | 21.0 | 16.6 |
| 64 | kong | 49,107 | 1.181 | 2.873 | 0 | 301.9 | 173.2 |
| 64 | envoy | 43,958 | 1.385 | 2.671 | 0 | 28.9 | 14.9 |
| 64 | traefik | 26,622 | 2.090 | 8.728 | 0 | 91.7 | 17.1 |
| 64 | apisix | 71,819 | 0.825 | 2.027 | 0 | 91.3 | 69.2 |
| 256 | baseline | 150,982 | 0.427 | 12.707 | 0 | n/a | n/a |
| 256 | dwarpal | 122,901 | 0.520 | 13.086 | 0 | 43.7 | 26.2 |
| 256 | nginx | 126,975 | 0.984 | 12.830 | 0 | 22.1 | 16.6 |
| 256 | kong | 50,135 | 5.013 | 11.835 | 0 | 302.1 | 173.2 |
| 256 | envoy | 43,399 | 5.710 | 9.488 | 0 | 29.7 | 14.9 |
| 256 | traefik | 24,575 | 9.456 | 24.841 | 0 | 110.6 | 17.1 |
| 256 | apisix | 63,894 | 3.828 | 7.953 | 0 | 94.3 | 69.2 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2027-01-01T08:47:07Z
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
image_apisix: apache/apisix:3.21.0-debian sha256:1741a8e1186e5c39ea10e6b4fb3e682534d1705efb8328195de5b41ad0657380
image_traefik: traefik:v3.8.3 sha256:1b619d8d1a5b81c0669c88bb131d09e8fbf578f5105e6d4bc516121ef7db0a09
image_envoy: envoyproxy/envoy:v1.40.2 sha256:8de97e654644827d62afdbf7e1d3dc9fee01a8690d410dd1c63a30dc6b6cecbb
image_kong: kong/kong:3.9.5 sha256:4bbd3148c708da48a8495bc75d86b4863e62ca056b9f22d6ff52e982a2446da1
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
image_dwarpal: dwarpal:bench sha256:4a4582fa59a6c3eb0db7b7988692f12b4484978716b28afd8c07399023433360
```
