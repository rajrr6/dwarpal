| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 65,887 | 0.072 | 8.126 | 0 | n/a | n/a |
| 16 | dwarpal-base | 69,789 | 0.198 | 0.631 | 0 | 20.2 | 13.7 |
| 16 | dwarpal | 61,726 | 0.213 | 0.964 | 0 | 22.5 | 15.6 |
| 64 | baseline | 94,450 | 0.180 | 12.322 | 0 | n/a | n/a |
| 64 | dwarpal-base | 59,164 | 0.290 | 12.476 | 0 | 31.6 | 13.7 |
| 64 | dwarpal | 70,699 | 0.394 | 12.375 | 0 | 22.5 | 15.6 |
| 256 | baseline | 98,507 | 0.652 | 13.181 | 0 | n/a | n/a |
| 256 | dwarpal-base | 64,535 | 1.086 | 17.024 | 0 | 32.1 | 13.7 |
| 256 | dwarpal | 74,881 | 1.231 | 16.948 | 0 | 34.3 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T17:37:51Z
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
image_dwarpal: dwarpal:bench sha256:4268ac4e0abe872b132e98c4ebba918b01dacdf5dcc0cf3cb7c9aa22438e2590
image_dwarpal-base: dwarpal:base sha256:79174e6cbb91dad7c85ef59dbb510fef5cd31db997f830d7b04a2f20ac3a896d
```
