| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 60,118 | 0.077 | 8.919 | 0 | n/a | n/a |
| 16 | dwarpal-base | 65,447 | 0.208 | 0.759 | 0 | 22.3 | 15.6 |
| 16 | dwarpal | 55,923 | 0.248 | 0.942 | 0 | 20.6 | 13.6 |
| 64 | baseline | 82,080 | 0.223 | 12.339 | 0 | n/a | n/a |
| 64 | dwarpal-base | 70,831 | 0.341 | 12.385 | 0 | 22.3 | 15.6 |
| 64 | dwarpal | 64,960 | 0.319 | 12.428 | 0 | 20.6 | 13.6 |
| 256 | baseline | 81,869 | 0.775 | 13.321 | 0 | n/a | n/a |
| 256 | dwarpal-base | 70,443 | 1.109 | 16.892 | 0 | 34.1 | 15.6 |
| 256 | dwarpal | 61,311 | 1.311 | 17.110 | 0 | 32.3 | 13.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T17:26:08Z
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
