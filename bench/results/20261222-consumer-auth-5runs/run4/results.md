| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 59,365 | 0.077 | 10.604 | 0 | n/a | n/a |
| 16 | dwarpal-base | 65,465 | 0.226 | 0.608 | 0 | 19.6 | 13.6 |
| 16 | dwarpal | 71,662 | 0.191 | 0.657 | 0 | 20.1 | 15.6 |
| 64 | baseline | 82,531 | 0.223 | 12.330 | 0 | n/a | n/a |
| 64 | dwarpal-base | 76,748 | 0.273 | 12.339 | 0 | 19.6 | 13.6 |
| 64 | dwarpal | 74,151 | 0.393 | 12.342 | 0 | 31.1 | 15.6 |
| 256 | baseline | 88,510 | 0.906 | 13.282 | 0 | n/a | n/a |
| 256 | dwarpal-base | 80,727 | 1.857 | 16.178 | 0 | 29.1 | 13.6 |
| 256 | dwarpal | 83,542 | 2.236 | 15.811 | 0 | 31.1 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T22:13:41Z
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
