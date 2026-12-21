3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 67,674 | 67,108 | 68,657 | 0.064 | 6.479 | 0 |
| 16 | dwarpal | 62,015 | 58,929 | 73,816 | 0.207 | 0.776 | 0 |
| 16 | nginx | 57,182 | 56,566 | 61,795 | 0.242 | 0.762 | 0 |
| 64 | baseline | 86,693 | 86,688 | 88,004 | 0.186 | 12.314 | 0 |
| 64 | dwarpal | 68,695 | 68,391 | 80,937 | 0.313 | 12.406 | 0 |
| 64 | nginx | 71,333 | 66,391 | 71,499 | 0.603 | 9.413 | 0 |
| 256 | baseline | 99,224 | 94,898 | 108,760 | 0.671 | 16.584 | 0 |
| 256 | dwarpal | 77,004 | 59,564 | 82,784 | 1.068 | 17.131 | 0 |
| 256 | nginx | 66,412 | 65,828 | 74,625 | 3.242 | 16.893 | 0 |

| Connections | Dwarpal vs NGINX (medians) | Runs Dwarpal was ahead |
|---:|---:|---:|
| 16 | +8.5% | 2 of 3 |
| 64 | -3.7% | 2 of 3 |
| 256 | +15.9% | 2 of 3 |

```
date_utc: 2026-12-21T13:49:02Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: a9a83c7
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 15s
concurrency: 16 64 256
scheme: https
image_dwarpal: dwarpal:bench sha256:62e34ba05984f86bae72633f031b20dd1b7a3317115093f530cf489a41caa51c
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
```
