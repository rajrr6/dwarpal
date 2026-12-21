| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 66,690 | 0.057 | 7.747 | 0 | n/a | n/a |
| 16 | dwarpal-base | 71,214 | 0.195 | 0.631 | 0 | 18.0 | 14.0 |
| 16 | dwarpal | 68,157 | 0.201 | 0.787 | 0 | 23.4 | 17.9 |
| 64 | baseline | 88,449 | 0.178 | 12.314 | 0 | n/a | n/a |
| 64 | dwarpal-base | 81,010 | 0.338 | 12.300 | 0 | 29.5 | 14.0 |
| 64 | dwarpal | 80,384 | 0.425 | 12.251 | 0 | 23.4 | 17.9 |
| 256 | baseline | 114,726 | 0.582 | 14.493 | 0 | n/a | n/a |
| 256 | dwarpal-base | 78,408 | 1.533 | 16.421 | 0 | 29.5 | 14.0 |
| 256 | dwarpal | 80,129 | 2.233 | 15.044 | 0 | 33.4 | 17.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T21:40:37Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 62f7d86
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal: dwarpal:bench sha256:9bbf0fc05d245c627dcb50ef1ca34d417b329448efab7e6a75de3b9fc52de209
image_dwarpal-base: dwarpal:base sha256:e9c5372023bf523b847948b7f73054a3513ce5355824c7e9754a66bbfab7030f
```
