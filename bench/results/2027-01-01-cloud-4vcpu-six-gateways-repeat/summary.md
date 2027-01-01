5 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 101,118 | 98,515 | 105,278 | 0.047 | 1.918 | 0 |
| 16 | dwarpal | 99,991 | 85,953 | 113,164 | 0.137 | 0.428 | 0 |
| 16 | nginx | 93,629 | 88,640 | 110,780 | 0.150 | 0.411 | 0 |
| 16 | kong | 42,612 | 40,737 | 45,233 | 0.332 | 1.081 | 0 |
| 16 | envoy | 33,931 | 28,460 | 35,425 | 0.451 | 0.840 | 0 |
| 16 | traefik | 24,782 | 23,468 | 26,125 | 0.522 | 4.332 | 0 |
| 16 | apisix | 61,179 | 58,254 | 63,954 | 0.240 | 0.619 | 0 |
| 64 | baseline | 130,202 | 116,849 | 140,621 | 0.135 | 12.178 | 0 |
| 64 | dwarpal | 121,323 | 114,227 | 136,028 | 0.192 | 10.205 | 0 |
| 64 | nginx | 118,846 | 103,679 | 131,540 | 0.172 | 11.583 | 0 |
| 64 | kong | 46,387 | 41,773 | 49,753 | 1.299 | 3.259 | 0 |
| 64 | envoy | 41,672 | 36,675 | 45,943 | 1.484 | 2.801 | 0 |
| 64 | traefik | 26,622 | 24,713 | 29,676 | 2.090 | 8.728 | 0 |
| 64 | apisix | 68,399 | 66,700 | 73,593 | 0.825 | 2.094 | 0 |
| 256 | baseline | 148,871 | 130,654 | 166,103 | 0.432 | 12.709 | 0 |
| 256 | dwarpal | 122,901 | 119,134 | 151,612 | 0.576 | 13.197 | 0 |
| 256 | nginx | 123,943 | 112,780 | 142,580 | 0.911 | 13.189 | 0 |
| 256 | kong | 41,991 | 40,490 | 50,135 | 5.587 | 13.973 | 0 |
| 256 | envoy | 35,572 | 34,338 | 43,399 | 7.023 | 10.121 | 0 |
| 256 | traefik | 24,575 | 21,065 | 25,571 | 9.456 | 24.841 | 0 |
| 256 | apisix | 60,869 | 59,598 | 64,596 | 4.037 | 7.995 | 0 |

Dwarpal's median against each other gateway's, and in how many runs Dwarpal was ahead.

| Connections | vs nginx | vs kong | vs envoy | vs traefik | vs apisix |
|---:|---:|---:|---:|---:|---:|
| 16 | +6.8% (2 of 5) | +134.7% (5 of 5) | +194.7% (5 of 5) | +303.5% (5 of 5) | +63.4% (5 of 5) |
| 64 | +2.1% (4 of 5) | +161.5% (5 of 5) | +191.1% (5 of 5) | +355.7% (5 of 5) | +77.4% (5 of 5) |
| 256 | -0.8% (3 of 5) | +192.7% (5 of 5) | +245.5% (5 of 5) | +400.1% (5 of 5) | +101.9% (5 of 5) |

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
