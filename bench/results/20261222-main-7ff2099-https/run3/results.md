| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 60,123 | 0.073 | 9.292 | 0 | n/a | n/a |
| 16 | dwarpal | 55,973 | 0.247 | 0.968 | 0 | 20.6 | 13.9 |
| 16 | nginx | 64,248 | 0.226 | 0.666 | 0 | 21.9 | 16.7 |
| 64 | baseline | 89,007 | 0.188 | 12.299 | 0 | n/a | n/a |
| 64 | dwarpal | 73,352 | 0.331 | 12.349 | 0 | 20.6 | 13.9 |
| 64 | nginx | 68,927 | 0.704 | 8.536 | 0 | 22.1 | 16.7 |
| 256 | baseline | 104,693 | 0.862 | 13.643 | 0 | n/a | n/a |
| 256 | dwarpal | 67,913 | 1.147 | 17.033 | 0 | 32.1 | 13.9 |
| 256 | nginx | 73,910 | 1.985 | 17.007 | 0 | 34.1 | 16.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T21:06:06Z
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
