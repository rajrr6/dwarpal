3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 67,084 | 57,681 | 71,264 | 0.074 | 7.262 | 0 |
| 16 | dwarpal-base-keyed | 65,222 | 60,437 | 72,163 | 0.208 | 0.833 | 0 |
| 16 | dwarpal-keyed | 63,295 | 60,123 | 75,030 | 0.214 | 0.909 | 0 |
| 64 | baseline | 87,024 | 81,390 | 92,982 | 0.188 | 12.318 | 0 |
| 64 | dwarpal-base-keyed | 73,398 | 70,479 | 85,928 | 0.281 | 12.356 | 0 |
| 64 | dwarpal-keyed | 74,982 | 72,384 | 78,350 | 0.533 | 12.317 | 0 |
| 256 | baseline | 91,779 | 86,873 | 106,037 | 0.826 | 16.556 | 0 |
| 256 | dwarpal-base-keyed | 85,498 | 79,696 | 91,564 | 2.409 | 16.504 | 0 |
| 256 | dwarpal-keyed | 79,456 | 72,517 | 87,661 | 2.297 | 16.453 | 0 |

| Connections | Behind an API key: this build vs the older build (medians) |
|---:|---:|
| 16 | -3.0% |
| 64 | +2.2% |
| 256 | -7.1% |

```
date_utc: 2026-12-21T21:52:34Z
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
image_dwarpal-base-keyed: dwarpal:prekey sha256:729e0d835ae4287f6aec2af9a6085ae3c3cc284ccf9727db46a90826f5bf5058
image_dwarpal-keyed: dwarpal:main sha256:e9c5372023bf523b847948b7f73054a3513ce5355824c7e9754a66bbfab7030f
```
