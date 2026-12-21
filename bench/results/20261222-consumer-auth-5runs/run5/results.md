| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 68,966 | 0.066 | 6.787 | 0 | n/a | n/a |
| 16 | dwarpal-base | 68,409 | 0.202 | 0.692 | 0 | 20.4 | 15.9 |
| 16 | dwarpal | 57,476 | 0.250 | 0.810 | 0 | 21.4 | 15.6 |
| 64 | baseline | 87,083 | 0.204 | 12.333 | 0 | n/a | n/a |
| 64 | dwarpal-base | 71,453 | 0.283 | 12.373 | 0 | 20.4 | 15.9 |
| 64 | dwarpal | 72,166 | 0.309 | 12.372 | 0 | 21.4 | 15.6 |
| 256 | baseline | 101,915 | 0.664 | 16.501 | 0 | n/a | n/a |
| 256 | dwarpal-base | 83,160 | 2.206 | 14.431 | 0 | 29.6 | 15.9 |
| 256 | dwarpal | 80,846 | 2.467 | 13.924 | 0 | 31.1 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T22:17:13Z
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
image_dwarpal-base: dwarpal:main sha256:e9c5372023bf523b847948b7f73054a3513ce5355824c7e9754a66bbfab7030f
image_dwarpal: dwarpal:bench sha256:9bbf0fc05d245c627dcb50ef1ca34d417b329448efab7e6a75de3b9fc52de209
```
