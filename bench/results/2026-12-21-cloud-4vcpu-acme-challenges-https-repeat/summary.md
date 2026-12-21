3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 66,423 | 60,118 | 69,776 | 0.075 | 8.092 | 0 |
| 16 | dwarpal-base | 65,447 | 57,244 | 66,865 | 0.209 | 0.759 | 0 |
| 16 | dwarpal | 55,923 | 51,233 | 67,174 | 0.248 | 0.942 | 0 |
| 64 | baseline | 82,080 | 78,982 | 90,673 | 0.215 | 12.339 | 0 |
| 64 | dwarpal-base | 71,193 | 70,831 | 73,748 | 0.341 | 12.385 | 0 |
| 64 | dwarpal | 64,960 | 64,128 | 69,218 | 0.313 | 12.428 | 0 |
| 256 | baseline | 85,026 | 81,869 | 99,649 | 0.760 | 13.317 | 0 |
| 256 | dwarpal-base | 70,443 | 63,531 | 79,824 | 1.109 | 16.892 | 0 |
| 256 | dwarpal | 64,940 | 61,311 | 73,251 | 1.053 | 17.110 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | -14.6% |
| 64 | -8.8% |
| 256 | -7.8% |

```
date_utc: 2026-12-21T17:22:37Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 4c41ed5
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: https
image_dwarpal-base: dwarpal:base sha256:79174e6cbb91dad7c85ef59dbb510fef5cd31db997f830d7b04a2f20ac3a896d
image_dwarpal: dwarpal:bench sha256:4268ac4e0abe872b132e98c4ebba918b01dacdf5dcc0cf3cb7c9aa22438e2590
```
