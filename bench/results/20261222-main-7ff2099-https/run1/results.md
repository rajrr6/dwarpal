| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,686 | 0.070 | 5.742 | 0 | n/a | n/a |
| 16 | dwarpal | 59,463 | 0.237 | 0.870 | 0 | 22.7 | 15.6 |
| 16 | nginx | 53,531 | 0.282 | 0.706 | 0 | 21.9 | 16.7 |
| 64 | baseline | 84,651 | 0.207 | 12.323 | 0 | n/a | n/a |
| 64 | dwarpal | 67,746 | 0.285 | 12.406 | 0 | 22.7 | 15.6 |
| 64 | nginx | 60,259 | 0.724 | 10.299 | 0 | 22.4 | 16.7 |
| 256 | baseline | 86,602 | 0.771 | 13.293 | 0 | n/a | n/a |
| 256 | dwarpal | 61,914 | 1.101 | 17.343 | 0 | 34.7 | 15.6 |
| 256 | nginx | 63,422 | 2.166 | 17.128 | 0 | 33.6 | 16.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T20:59:04Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 7ff2099
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: https
image_dwarpal: dwarpal:bench sha256:e9b7a649bd287db8426dae60ee538b60bbde34b82bbbae02eb44cf60fb02e4f3
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
```
