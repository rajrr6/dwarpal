| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,089 | 0.075 | 5.022 | 0 | n/a | n/a |
| 16 | dwarpal-base | 70,984 | 0.192 | 0.691 | 0 | 20.1 | 15.6 |
| 16 | dwarpal | 4,883 | 0.261 | 4.450 | 0 | 20.1 | 15.9 |
| 64 | baseline | 81,702 | 0.204 | 12.321 | 0 | n/a | n/a |
| 64 | dwarpal-base | 71,138 | 0.330 | 12.357 | 0 | 31.1 | 15.6 |
| 64 | dwarpal | 51,287 | 0.330 | 12.399 | 0 | 32.3 | 15.9 |
| 256 | baseline | 101,057 | 0.622 | 13.827 | 0 | n/a | n/a |
| 256 | dwarpal-base | 78,128 | 1.235 | 16.518 | 0 | 31.1 | 15.6 |
| 256 | dwarpal | 58,487 | 1.124 | 18.018 | 0 | 32.3 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T21:44:08Z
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
image_dwarpal-base: dwarpal:base sha256:e9c5372023bf523b847948b7f73054a3513ce5355824c7e9754a66bbfab7030f
image_dwarpal: dwarpal:bench sha256:9bbf0fc05d245c627dcb50ef1ca34d417b329448efab7e6a75de3b9fc52de209
```
