| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 71,264 | 0.080 | 4.405 | 0 | n/a | n/a |
| 16 | dwarpal-base-keyed | 65,222 | 0.208 | 0.833 | 0 | 15.4 | 11.7 |
| 16 | dwarpal-keyed | 60,123 | 0.223 | 0.945 | 0 | 13.9 | 11.4 |
| 64 | baseline | 81,390 | 0.239 | 12.362 | 0 | n/a | n/a |
| 64 | dwarpal-base-keyed | 70,479 | 0.281 | 12.385 | 0 | 15.4 | 11.7 |
| 64 | dwarpal-keyed | 72,384 | 0.384 | 12.354 | 0 | 27.1 | 11.4 |
| 256 | baseline | 86,873 | 0.826 | 14.799 | 0 | n/a | n/a |
| 256 | dwarpal-base-keyed | 79,696 | 2.409 | 16.504 | 0 | 27.2 | 11.7 |
| 256 | dwarpal-keyed | 79,456 | 2.553 | 16.453 | 0 | 26.9 | 11.4 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T21:59:37Z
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
