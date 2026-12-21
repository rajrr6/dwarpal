| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 63,439 | 0.070 | 8.851 | 0 | n/a | n/a |
| 16 | dwarpal-base | 60,656 | 0.233 | 0.761 | 0 | 22.6 | 15.8 |
| 16 | dwarpal | 73,110 | 0.192 | 0.578 | 0 | 24.6 | 17.6 |
| 64 | baseline | 91,320 | 0.183 | 12.312 | 0 | n/a | n/a |
| 64 | dwarpal-base | 71,020 | 0.316 | 12.407 | 0 | 22.6 | 15.8 |
| 64 | dwarpal | 63,577 | 0.517 | 12.421 | 0 | 24.6 | 17.6 |
| 256 | baseline | 106,171 | 0.586 | 13.317 | 0 | n/a | n/a |
| 256 | dwarpal-base | 74,757 | 1.100 | 16.609 | 0 | 34.1 | 15.8 |
| 256 | dwarpal | 79,854 | 1.290 | 16.761 | 0 | 36.1 | 17.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T17:41:22Z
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
