| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 60,756 | 0.080 | 7.262 | 0 | n/a | n/a |
| 16 | dwarpal | 45,437 | 0.330 | 0.729 | 0 | 30.1 | 15.9 |
| 16 | nginx | 38,792 | 0.393 | 0.731 | 0 | 24.5 | 16.9 |
| 64 | baseline | 85,797 | 0.219 | 12.313 | 0 | n/a | n/a |
| 64 | dwarpal | 48,187 | 1.274 | 2.480 | 0 | 31.7 | 15.9 |
| 64 | nginx | 35,992 | 1.668 | 3.680 | 0 | 26.3 | 16.9 |
| 256 | baseline | 85,345 | 0.771 | 13.306 | 0 | n/a | n/a |
| 256 | dwarpal | 44,178 | 5.564 | 9.303 | 0 | 68.5 | 15.9 |
| 256 | nginx | 35,107 | 7.398 | 9.997 | 0 | 49.3 | 16.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T21:20:07Z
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
image_dwarpal: dwarpal:bench sha256:e9b7a649bd287db8426dae60ee538b60bbde34b82bbbae02eb44cf60fb02e4f3
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
```
