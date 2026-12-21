| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 57,681 | 0.074 | 9.203 | 0 | n/a | n/a |
| 16 | dwarpal-base-keyed | 60,437 | 0.239 | 0.743 | 0 | 13.9 | 11.6 |
| 16 | dwarpal-keyed | 63,295 | 0.214 | 0.909 | 0 | 16.1 | 11.6 |
| 64 | baseline | 87,024 | 0.188 | 12.318 | 0 | n/a | n/a |
| 64 | dwarpal-base-keyed | 73,398 | 0.378 | 12.356 | 0 | 27.1 | 11.6 |
| 64 | dwarpal-keyed | 74,982 | 0.545 | 12.317 | 0 | 17.4 | 11.6 |
| 256 | baseline | 91,779 | 0.861 | 16.712 | 0 | n/a | n/a |
| 256 | dwarpal-base-keyed | 85,498 | 2.466 | 14.360 | 0 | 27.1 | 11.6 |
| 256 | dwarpal-keyed | 87,661 | 2.297 | 14.071 | 0 | 27.6 | 11.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T21:56:06Z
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
image_dwarpal-keyed: dwarpal:main sha256:e9c5372023bf523b847948b7f73054a3513ce5355824c7e9754a66bbfab7030f
image_dwarpal-base-keyed: dwarpal:prekey sha256:729e0d835ae4287f6aec2af9a6085ae3c3cc284ccf9727db46a90826f5bf5058
```
