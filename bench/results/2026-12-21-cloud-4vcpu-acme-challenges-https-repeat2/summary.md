3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 63,439 | 51,954 | 65,887 | 0.072 | 8.851 | 0 |
| 16 | dwarpal-base | 60,656 | 59,692 | 69,789 | 0.213 | 0.761 | 0 |
| 16 | dwarpal | 64,596 | 61,726 | 73,110 | 0.211 | 0.830 | 0 |
| 64 | baseline | 91,320 | 76,707 | 94,450 | 0.183 | 12.322 | 0 |
| 64 | dwarpal-base | 68,405 | 59,164 | 71,020 | 0.316 | 12.407 | 0 |
| 64 | dwarpal | 65,553 | 63,577 | 70,699 | 0.394 | 12.421 | 0 |
| 256 | baseline | 98,507 | 85,717 | 106,171 | 0.652 | 13.293 | 0 |
| 256 | dwarpal-base | 68,733 | 64,535 | 74,757 | 1.100 | 17.020 | 0 |
| 256 | dwarpal | 79,128 | 74,881 | 79,854 | 1.290 | 16.784 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | +6.5% |
| 64 | -4.2% |
| 256 | +15.1% |

```
date_utc: 2026-12-21T17:34:20Z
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
