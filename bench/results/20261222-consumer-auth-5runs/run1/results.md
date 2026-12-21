| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 55,958 | 0.079 | 9.316 | 0 | n/a | n/a |
| 16 | dwarpal-base | 58,364 | 0.232 | 0.981 | 0 | 23.4 | 17.7 |
| 16 | dwarpal | 63,998 | 0.211 | 0.896 | 0 | 19.9 | 15.9 |
| 64 | baseline | 80,949 | 0.232 | 12.354 | 0 | n/a | n/a |
| 64 | dwarpal-base | 73,958 | 0.510 | 12.284 | 0 | 23.4 | 17.7 |
| 64 | dwarpal | 68,087 | 0.283 | 12.387 | 0 | 21.4 | 15.9 |
| 256 | baseline | 88,874 | 0.804 | 13.623 | 0 | n/a | n/a |
| 256 | dwarpal-base | 84,201 | 2.212 | 15.648 | 0 | 33.2 | 17.7 |
| 256 | dwarpal | 77,454 | 1.017 | 16.840 | 0 | 31.2 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T22:03:08Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 9d6b3a7
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:main sha256:e9c5372023bf523b847948b7f73054a3513ce5355824c7e9754a66bbfab7030f
image_dwarpal: dwarpal:bench sha256:9bbf0fc05d245c627dcb50ef1ca34d417b329448efab7e6a75de3b9fc52de209
```
