| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 68,720 | 0.074 | 7.538 | 0 | n/a | n/a |
| 16 | dwarpal | 38,662 | 0.340 | 2.113 | 0 | 22.3 | 13.8 |
| 16 | nginx | 39,497 | 0.358 | 1.494 | 0 | 21.5 | 16.7 |
| 64 | baseline | 79,999 | 0.226 | 12.323 | 0 | n/a | n/a |
| 64 | dwarpal | 42,256 | 1.242 | 10.514 | 0 | 24.1 | 13.8 |
| 64 | nginx | 37,627 | 0.458 | 13.269 | 0 | 22.2 | 16.7 |
| 256 | baseline | 81,282 | 0.796 | 13.488 | 0 | n/a | n/a |
| 256 | dwarpal | 32,312 | 5.869 | 22.290 | 0 | 47.8 | 13.8 |
| 256 | nginx | 33,761 | 4.386 | 22.004 | 0 | 35.4 | 16.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T21:09:37Z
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
scheme: h2
h2_parallel: 1
image_dwarpal: dwarpal:bench sha256:e9b7a649bd287db8426dae60ee538b60bbde34b82bbbae02eb44cf60fb02e4f3
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
```
