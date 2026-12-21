| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 67,084 | 0.059 | 7.262 | 0 | n/a | n/a |
| 16 | dwarpal-base-keyed | 72,163 | 0.182 | 0.844 | 0 | 17.6 | 11.8 |
| 16 | dwarpal-keyed | 75,030 | 0.183 | 0.666 | 0 | 17.2 | 11.7 |
| 64 | baseline | 92,982 | 0.177 | 12.260 | 0 | n/a | n/a |
| 64 | dwarpal-base-keyed | 85,928 | 0.254 | 12.176 | 0 | 17.6 | 11.8 |
| 64 | dwarpal-keyed | 78,350 | 0.533 | 12.317 | 0 | 17.2 | 11.7 |
| 256 | baseline | 106,037 | 0.619 | 16.556 | 0 | n/a | n/a |
| 256 | dwarpal-base-keyed | 91,564 | 1.019 | 16.694 | 0 | 27.1 | 11.8 |
| 256 | dwarpal-keyed | 72,517 | 1.247 | 16.828 | 0 | 27.1 | 11.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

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
