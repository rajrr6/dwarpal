| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,384 | 0.088 | 4.465 | 0 | n/a | n/a |
| 16 | dwarpal-base | 65,835 | 0.218 | 0.593 | 0 | 22.1 | 17.9 |
| 16 | dwarpal | 63,193 | 0.225 | 0.680 | 0 | 21.6 | 15.9 |
| 64 | baseline | 84,461 | 0.221 | 12.351 | 0 | n/a | n/a |
| 64 | dwarpal-base | 70,682 | 0.309 | 12.397 | 0 | 22.1 | 17.9 |
| 64 | dwarpal | 79,044 | 0.301 | 12.298 | 0 | 21.6 | 15.9 |
| 256 | baseline | 89,708 | 0.776 | 14.057 | 0 | n/a | n/a |
| 256 | dwarpal-base | 80,768 | 1.988 | 16.759 | 0 | 31.4 | 17.9 |
| 256 | dwarpal | 81,684 | 2.288 | 14.846 | 0 | 31.1 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T22:06:39Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 2ec88e9
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal: dwarpal:bench sha256:9bbf0fc05d245c627dcb50ef1ca34d417b329448efab7e6a75de3b9fc52de209
image_dwarpal-base: dwarpal:main sha256:e9c5372023bf523b847948b7f73054a3513ce5355824c7e9754a66bbfab7030f
```
