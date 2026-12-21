| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 72,809 | 0.064 | 5.778 | 0 | n/a | n/a |
| 16 | dwarpal | 49,572 | 0.298 | 0.705 | 0 | 31.3 | 15.9 |
| 16 | nginx | 45,516 | 0.333 | 0.701 | 0 | 25.3 | 16.8 |
| 64 | baseline | 96,886 | 0.174 | 12.261 | 0 | n/a | n/a |
| 64 | dwarpal | 53,906 | 1.161 | 2.214 | 0 | 31.9 | 15.9 |
| 64 | nginx | 41,817 | 1.519 | 2.609 | 0 | 27.1 | 16.8 |
| 256 | baseline | 110,596 | 0.604 | 14.113 | 0 | n/a | n/a |
| 256 | dwarpal | 49,675 | 4.997 | 8.799 | 0 | 63.9 | 15.9 |
| 256 | nginx | 43,687 | 5.603 | 9.587 | 0 | 49.0 | 16.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T21:23:33Z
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
scheme: h3
h3_client: bench/h3load (no GREASE frames)
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
image_dwarpal: dwarpal:bench sha256:e9b7a649bd287db8426dae60ee538b60bbde34b82bbbae02eb44cf60fb02e4f3
```
