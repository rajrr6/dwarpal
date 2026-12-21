3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 68,720 | 62,910 | 73,093 | 0.078 | 7.538 | 0 |
| 16 | dwarpal | 38,704 | 38,662 | 42,533 | 0.348 | 1.472 | 0 |
| 16 | nginx | 39,497 | 36,092 | 40,580 | 0.358 | 1.770 | 0 |
| 64 | baseline | 79,999 | 74,793 | 97,365 | 0.226 | 12.323 | 0 |
| 64 | dwarpal | 44,533 | 42,256 | 47,878 | 1.137 | 10.514 | 0 |
| 64 | nginx | 37,627 | 37,111 | 49,920 | 0.510 | 13.269 | 0 |
| 256 | baseline | 88,766 | 81,282 | 92,127 | 0.701 | 13.967 | 0 |
| 256 | dwarpal | 39,222 | 32,312 | 44,996 | 4.603 | 20.922 | 0 |
| 256 | nginx | 39,432 | 33,761 | 43,528 | 3.606 | 21.246 | 0 |

| Connections | Dwarpal vs NGINX (medians) | Runs Dwarpal was ahead |
|---:|---:|---:|
| 16 | -2.0% | 2 of 3 |
| 64 | +18.4% | 2 of 3 |
| 256 | -0.5% | 1 of 3 |

```
date_utc: 2026-12-21T21:09:37Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 7ff2099
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: h2
h2_parallel: 1
image_dwarpal: dwarpal:bench sha256:e9b7a649bd287db8426dae60ee538b60bbde34b82bbbae02eb44cf60fb02e4f3
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
```
