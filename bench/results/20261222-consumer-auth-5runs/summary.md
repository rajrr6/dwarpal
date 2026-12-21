5 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 59,365 | 50,895 | 69,384 | 0.079 | 9.316 | 0 |
| 16 | dwarpal-base | 65,465 | 58,364 | 68,409 | 0.218 | 0.667 | 0 |
| 16 | dwarpal | 63,998 | 57,476 | 71,662 | 0.211 | 0.807 | 0 |
| 64 | baseline | 82,531 | 79,057 | 87,083 | 0.223 | 12.342 | 0 |
| 64 | dwarpal-base | 71,453 | 69,417 | 76,748 | 0.283 | 12.373 | 0 |
| 64 | dwarpal | 74,151 | 68,087 | 79,044 | 0.309 | 12.346 | 0 |
| 256 | baseline | 89,708 | 88,510 | 101,915 | 0.776 | 14.057 | 0 |
| 256 | dwarpal-base | 80,768 | 79,030 | 84,201 | 1.988 | 15.648 | 0 |
| 256 | dwarpal | 81,684 | 77,454 | 83,542 | 2.288 | 14.846 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | -2.2% |
| 64 | +3.8% |
| 256 | +1.1% |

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
