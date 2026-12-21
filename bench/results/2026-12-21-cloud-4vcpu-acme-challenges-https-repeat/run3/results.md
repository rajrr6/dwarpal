| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 66,423 | 0.075 | 8.092 | 0 | n/a | n/a |
| 16 | dwarpal-base | 57,244 | 0.230 | 1.154 | 0 | 24.8 | 17.6 |
| 16 | dwarpal | 67,174 | 0.208 | 0.670 | 0 | 22.1 | 15.9 |
| 64 | baseline | 78,982 | 0.215 | 12.344 | 0 | n/a | n/a |
| 64 | dwarpal-base | 71,193 | 0.328 | 12.407 | 0 | 24.8 | 17.6 |
| 64 | dwarpal | 69,218 | 0.313 | 12.398 | 0 | 34.0 | 15.9 |
| 256 | baseline | 99,649 | 0.721 | 13.317 | 0 | n/a | n/a |
| 256 | dwarpal-base | 79,824 | 1.289 | 16.809 | 0 | 36.3 | 17.6 |
| 256 | dwarpal | 73,251 | 1.046 | 17.040 | 0 | 34.0 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T17:29:39Z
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
