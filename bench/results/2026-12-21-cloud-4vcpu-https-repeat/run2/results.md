| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 68,657 | 0.072 | 6.479 | 0 | n/a | n/a |
| 16 | dwarpal | 58,929 | 0.241 | 0.776 | 0 | 17.8 | 11.3 |
| 16 | nginx | 61,795 | 0.230 | 0.733 | 0 | 21.7 | 16.7 |
| 64 | baseline | 86,688 | 0.186 | 12.300 | 0 | n/a | n/a |
| 64 | dwarpal | 68,695 | 0.313 | 12.406 | 0 | 31.8 | 11.3 |
| 64 | nginx | 71,499 | 0.603 | 9.413 | 0 | 30.9 | 16.7 |
| 256 | baseline | 94,898 | 0.679 | 16.632 | 0 | n/a | n/a |
| 256 | dwarpal | 77,004 | 1.068 | 17.039 | 0 | 31.8 | 11.3 |
| 256 | nginx | 74,625 | 2.630 | 16.878 | 0 | 33.6 | 16.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T13:51:46Z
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
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
image_dwarpal: dwarpal:bench sha256:62e34ba05984f86bae72633f031b20dd1b7a3317115093f530cf489a41caa51c
```
