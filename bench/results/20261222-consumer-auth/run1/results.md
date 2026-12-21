| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 68,827 | 0.057 | 7.393 | 0 | n/a | n/a |
| 16 | dwarpal-base | 71,794 | 0.188 | 0.777 | 0 | 18.2 | 13.7 |
| 16 | dwarpal | 70,666 | 0.196 | 0.674 | 0 | 20.1 | 15.6 |
| 64 | baseline | 91,764 | 0.176 | 12.297 | 0 | n/a | n/a |
| 64 | dwarpal-base | 80,428 | 0.291 | 12.326 | 0 | 29.4 | 13.7 |
| 64 | dwarpal | 81,739 | 0.288 | 12.266 | 0 | 20.1 | 15.6 |
| 256 | baseline | 92,691 | 0.689 | 16.401 | 0 | n/a | n/a |
| 256 | dwarpal-base | 86,724 | 2.289 | 13.497 | 0 | 29.4 | 13.7 |
| 256 | dwarpal | 95,329 | 0.736 | 16.761 | 0 | 29.4 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T21:37:06Z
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
