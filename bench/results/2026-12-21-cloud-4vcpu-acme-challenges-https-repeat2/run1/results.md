| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 51,954 | 0.075 | 12.108 | 0 | n/a | n/a |
| 16 | dwarpal-base | 59,692 | 0.213 | 1.305 | 0 | 22.2 | 15.7 |
| 16 | dwarpal | 64,596 | 0.211 | 0.830 | 0 | 22.6 | 15.9 |
| 64 | baseline | 76,707 | 0.231 | 12.357 | 0 | n/a | n/a |
| 64 | dwarpal-base | 68,405 | 0.423 | 12.404 | 0 | 36.2 | 15.7 |
| 64 | dwarpal | 65,553 | 0.299 | 12.459 | 0 | 22.6 | 15.9 |
| 256 | baseline | 85,717 | 0.741 | 13.293 | 0 | n/a | n/a |
| 256 | dwarpal-base | 68,733 | 1.411 | 17.020 | 0 | 36.0 | 15.7 |
| 256 | dwarpal | 79,128 | 1.323 | 16.784 | 0 | 34.4 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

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
