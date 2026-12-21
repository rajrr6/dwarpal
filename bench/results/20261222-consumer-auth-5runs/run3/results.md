| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 50,895 | 0.082 | 12.126 | 0 | n/a | n/a |
| 16 | dwarpal-base | 65,128 | 0.211 | 0.667 | 0 | 21.6 | 15.8 |
| 16 | dwarpal | 67,551 | 0.199 | 0.807 | 0 | 20.6 | 15.9 |
| 64 | baseline | 79,057 | 0.241 | 12.342 | 0 | n/a | n/a |
| 64 | dwarpal-base | 69,417 | 0.266 | 12.405 | 0 | 21.6 | 15.8 |
| 64 | dwarpal | 74,945 | 0.330 | 12.346 | 0 | 20.6 | 15.9 |
| 256 | baseline | 90,266 | 0.750 | 16.527 | 0 | n/a | n/a |
| 256 | dwarpal-base | 79,030 | 1.053 | 14.351 | 0 | 31.3 | 15.8 |
| 256 | dwarpal | 83,228 | 2.398 | 13.615 | 0 | 29.6 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T22:10:10Z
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
