| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 67,674 | 0.064 | 6.260 | 0 | n/a | n/a |
| 16 | dwarpal | 62,015 | 0.207 | 1.165 | 0 | 16.0 | 11.5 |
| 16 | nginx | 57,182 | 0.242 | 0.882 | 0 | 21.7 | 16.7 |
| 64 | baseline | 88,004 | 0.182 | 12.314 | 0 | n/a | n/a |
| 64 | dwarpal | 68,391 | 0.343 | 12.435 | 0 | 31.8 | 11.5 |
| 64 | nginx | 66,391 | 0.589 | 10.856 | 0 | 22.4 | 16.7 |
| 256 | baseline | 99,224 | 0.671 | 16.572 | 0 | n/a | n/a |
| 256 | dwarpal | 59,564 | 1.912 | 18.279 | 0 | 31.8 | 11.5 |
| 256 | nginx | 65,828 | 3.242 | 16.893 | 0 | 33.4 | 16.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T13:54:31Z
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
