3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,253 | 60,756 | 72,809 | 0.064 | 6.612 | 0 |
| 16 | dwarpal | 49,572 | 45,437 | 52,249 | 0.298 | 0.705 | 0 |
| 16 | nginx | 45,516 | 38,792 | 49,139 | 0.333 | 0.701 | 0 |
| 64 | baseline | 96,886 | 85,797 | 98,245 | 0.174 | 12.261 | 0 |
| 64 | dwarpal | 53,906 | 48,187 | 58,079 | 1.161 | 2.238 | 0 |
| 64 | nginx | 41,817 | 35,992 | 49,317 | 1.519 | 2.609 | 0 |
| 256 | baseline | 110,596 | 85,345 | 110,871 | 0.604 | 13.421 | 0 |
| 256 | dwarpal | 47,743 | 44,178 | 49,675 | 5.352 | 8.799 | 0 |
| 256 | nginx | 41,149 | 35,107 | 43,687 | 5.800 | 9.997 | 0 |

| Connections | Dwarpal vs NGINX (medians) | Runs Dwarpal was ahead |
|---:|---:|---:|
| 16 | +8.9% | 3 of 3 |
| 64 | +28.9% | 3 of 3 |
| 256 | +16.0% | 3 of 3 |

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
