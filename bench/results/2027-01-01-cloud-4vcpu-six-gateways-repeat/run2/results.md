| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 101,118 | 0.048 | 1.918 | 0 | n/a | n/a |
| 16 | dwarpal | 88,243 | 0.155 | 0.490 | 0 | 30.5 | 26.3 |
| 16 | nginx | 89,360 | 0.155 | 0.450 | 0 | 18.2 | 16.8 |
| 16 | kong | 45,233 | 0.332 | 0.845 | 0 | 301.2 | 174.2 |
| 16 | envoy | 28,460 | 0.522 | 1.459 | 0 | 19.1 | 14.9 |
| 16 | traefik | 26,125 | 0.496 | 4.271 | 0 | 44.6 | 17.6 |
| 16 | apisix | 63,954 | 0.227 | 0.612 | 0 | 89.0 | 68.8 |
| 64 | baseline | 130,202 | 0.135 | 12.177 | 0 | n/a | n/a |
| 64 | dwarpal | 114,227 | 0.192 | 11.945 | 0 | 43.8 | 26.3 |
| 64 | nginx | 103,679 | 0.187 | 12.024 | 0 | 21.5 | 16.8 |
| 64 | kong | 46,387 | 1.299 | 3.259 | 0 | 303.4 | 174.2 |
| 64 | envoy | 36,675 | 1.679 | 3.103 | 0 | 29.2 | 14.9 |
| 64 | traefik | 29,676 | 1.877 | 7.951 | 0 | 90.9 | 17.6 |
| 64 | apisix | 68,399 | 0.813 | 2.567 | 0 | 93.3 | 68.8 |
| 256 | baseline | 145,866 | 0.437 | 12.712 | 0 | n/a | n/a |
| 256 | dwarpal | 119,134 | 0.868 | 13.357 | 0 | 43.8 | 26.3 |
| 256 | nginx | 123,943 | 0.537 | 14.376 | 0 | 22.0 | 16.8 |
| 256 | kong | 41,991 | 5.776 | 14.706 | 0 | 304.2 | 174.2 |
| 256 | envoy | 35,343 | 7.160 | 10.121 | 0 | 29.7 | 14.9 |
| 256 | traefik | 24,740 | 9.352 | 24.849 | 0 | 110.4 | 17.6 |
| 256 | apisix | 60,185 | 4.144 | 10.071 | 0 | 95.1 | 68.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2027-01-01T08:34:18Z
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
