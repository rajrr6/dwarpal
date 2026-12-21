| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,253 | 0.058 | 6.612 | 0 | n/a | n/a |
| 16 | dwarpal | 52,249 | 0.284 | 0.655 | 0 | 30.4 | 15.8 |
| 16 | nginx | 49,139 | 0.301 | 0.659 | 0 | 25.1 | 16.8 |
| 64 | baseline | 98,245 | 0.167 | 12.240 | 0 | n/a | n/a |
| 64 | dwarpal | 58,079 | 1.013 | 2.238 | 0 | 33.5 | 15.8 |
| 64 | nginx | 49,317 | 1.193 | 2.566 | 0 | 27.1 | 16.8 |
| 256 | baseline | 110,871 | 0.589 | 13.421 | 0 | n/a | n/a |
| 256 | dwarpal | 47,743 | 5.352 | 8.191 | 0 | 70.1 | 15.8 |
| 256 | nginx | 41,149 | 5.800 | 10.000 | 0 | 47.9 | 16.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T21:27:10Z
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
