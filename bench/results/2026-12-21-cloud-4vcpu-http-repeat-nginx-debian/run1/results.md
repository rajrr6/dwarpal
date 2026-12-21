| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 55,735 | 0.075 | 9.858 | 0 | n/a | n/a |
| 16 | dwarpal | 67,298 | 0.195 | 0.961 | 0 | 15.8 | 11.5 |
| 16 | nginx | 74,671 | 0.183 | 0.710 | 0 | 18.0 | 16.8 |
| 64 | baseline | 88,341 | 0.175 | 12.325 | 0 | n/a | n/a |
| 64 | dwarpal | 81,782 | 0.269 | 12.263 | 0 | 26.7 | 11.5 |
| 64 | nginx | 85,774 | 0.325 | 11.178 | 0 | 21.4 | 16.8 |
| 256 | baseline | 106,304 | 0.615 | 16.542 | 0 | n/a | n/a |
| 256 | dwarpal | 94,141 | 0.744 | 16.879 | 0 | 26.7 | 11.5 |
| 256 | nginx | 95,969 | 1.203 | 16.708 | 0 | 21.6 | 16.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T13:57:23Z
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
scheme: http
image_dwarpal: dwarpal:bench sha256:62e34ba05984f86bae72633f031b20dd1b7a3317115093f530cf489a41caa51c
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
```
