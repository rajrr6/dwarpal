3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 68,827 | 66,690 | 70,089 | 0.057 | 7.393 | 0 |
| 16 | dwarpal-base | 71,214 | 70,984 | 71,794 | 0.192 | 0.691 | 0 |
| 16 | dwarpal | 68,157 | 4,883 | 70,666 | 0.201 | 0.787 | 0 |
| 64 | baseline | 88,449 | 81,702 | 91,764 | 0.178 | 12.314 | 0 |
| 64 | dwarpal-base | 80,428 | 71,138 | 81,010 | 0.330 | 12.326 | 0 |
| 64 | dwarpal | 80,384 | 51,287 | 81,739 | 0.330 | 12.266 | 0 |
| 256 | baseline | 101,057 | 92,691 | 114,726 | 0.622 | 14.493 | 0 |
| 256 | dwarpal-base | 78,408 | 78,128 | 86,724 | 1.533 | 16.421 | 0 |
| 256 | dwarpal | 80,129 | 58,487 | 95,329 | 1.124 | 16.761 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | -4.3% |
| 64 | -0.1% |
| 256 | +2.2% |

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
