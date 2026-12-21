| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,776 | 0.074 | 6.225 | 0 | n/a | n/a |
| 16 | dwarpal-base | 66,865 | 0.209 | 0.662 | 0 | 20.7 | 14.0 |
| 16 | dwarpal | 51,233 | 0.270 | 1.203 | 0 | 22.3 | 15.8 |
| 64 | baseline | 90,673 | 0.177 | 12.317 | 0 | n/a | n/a |
| 64 | dwarpal-base | 73,748 | 0.460 | 12.355 | 0 | 20.7 | 14.0 |
| 64 | dwarpal | 64,128 | 0.301 | 12.518 | 0 | 22.3 | 15.8 |
| 256 | baseline | 85,026 | 0.760 | 13.283 | 0 | n/a | n/a |
| 256 | dwarpal-base | 63,531 | 1.059 | 17.233 | 0 | 32.4 | 14.0 |
| 256 | dwarpal | 64,940 | 1.053 | 17.125 | 0 | 34.0 | 15.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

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
