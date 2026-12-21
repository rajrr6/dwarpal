| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 73,093 | 0.079 | 3.949 | 0 | n/a | n/a |
| 16 | dwarpal | 42,533 | 0.348 | 1.052 | 0 | 22.5 | 13.6 |
| 16 | nginx | 40,580 | 0.329 | 1.893 | 0 | 21.5 | 16.7 |
| 64 | baseline | 97,365 | 0.242 | 12.285 | 0 | n/a | n/a |
| 64 | dwarpal | 47,878 | 0.965 | 12.468 | 0 | 26.1 | 13.6 |
| 64 | nginx | 49,920 | 0.510 | 12.602 | 0 | 22.4 | 16.7 |
| 256 | baseline | 92,127 | 0.701 | 13.967 | 0 | n/a | n/a |
| 256 | dwarpal | 44,996 | 4.603 | 17.925 | 0 | 47.7 | 13.6 |
| 256 | nginx | 43,528 | 2.027 | 18.120 | 0 | 35.7 | 16.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T21:16:37Z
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
