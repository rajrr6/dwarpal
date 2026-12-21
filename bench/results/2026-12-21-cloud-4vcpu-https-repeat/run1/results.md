| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 67,108 | 0.059 | 6.882 | 0 | n/a | n/a |
| 16 | dwarpal | 73,816 | 0.185 | 0.709 | 0 | 15.9 | 11.4 |
| 16 | nginx | 56,566 | 0.261 | 0.762 | 0 | 21.4 | 16.7 |
| 64 | baseline | 86,693 | 0.194 | 12.314 | 0 | n/a | n/a |
| 64 | dwarpal | 80,937 | 0.203 | 12.305 | 0 | 31.9 | 11.4 |
| 64 | nginx | 71,333 | 0.650 | 7.641 | 0 | 30.8 | 16.7 |
| 256 | baseline | 108,760 | 0.598 | 16.584 | 0 | n/a | n/a |
| 256 | dwarpal | 82,784 | 0.791 | 17.131 | 0 | 31.9 | 11.4 |
| 256 | nginx | 66,412 | 3.243 | 17.059 | 0 | 33.6 | 16.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T13:49:02Z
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
