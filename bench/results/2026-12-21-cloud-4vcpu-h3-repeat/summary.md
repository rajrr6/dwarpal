3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 64,760 | 61,749 | 69,166 | 0.076 | 6.993 | 0 |
| 16 | dwarpal | 45,647 | 43,947 | 54,181 | 0.320 | 0.803 | 0 |
| 16 | nginx | 45,131 | 40,519 | 45,413 | 0.333 | 0.790 | 0 |
| 64 | baseline | 95,525 | 92,663 | 97,470 | 0.169 | 12.303 | 0 |
| 64 | dwarpal | 49,670 | 47,672 | 56,216 | 1.246 | 2.761 | 0 |
| 64 | nginx | 44,066 | 39,832 | 47,216 | 1.438 | 3.010 | 0 |
| 256 | baseline | 111,212 | 96,905 | 111,910 | 0.587 | 16.557 | 0 |
| 256 | dwarpal | 46,829 | 43,037 | 47,401 | 5.261 | 10.336 | 0 |
| 256 | nginx | 37,411 | 35,455 | 38,856 | 6.892 | 9.934 | 0 |

| Connections | Dwarpal vs NGINX (medians) | Runs Dwarpal was ahead |
|---:|---:|---:|
| 16 | +1.1% | 2 of 3 |
| 64 | +12.7% | 3 of 3 |
| 256 | +25.2% | 3 of 3 |

```
date_utc: 2026-12-21T14:47:23Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 81069a9
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 15s
concurrency: 16 64 256
scheme: h3
h3_client: bench/h3load (no GREASE frames)
image_dwarpal: dwarpal:bench sha256:8a61317ca61b8df38a8f66cd5c9248c2976a2a06f1669797224283a3c15679d4
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
```
