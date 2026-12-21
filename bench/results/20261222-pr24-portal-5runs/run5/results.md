| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,555 | 0.056 | 7.035 | 0 | n/a | n/a |
| 16 | dwarpal-base | 70,059 | 0.192 | 0.817 | 0 | 19.9 | 15.9 |
| 16 | dwarpal | 68,919 | 0.194 | 0.832 | 0 | 19.9 | 15.9 |
| 64 | baseline | 98,752 | 0.165 | 12.254 | 0 | n/a | n/a |
| 64 | dwarpal-base | 83,989 | 0.265 | 12.295 | 0 | 31.1 | 15.9 |
| 64 | dwarpal | 77,605 | 0.291 | 12.319 | 0 | 29.4 | 15.9 |
| 256 | baseline | 111,396 | 0.578 | 16.525 | 0 | n/a | n/a |
| 256 | dwarpal-base | 88,651 | 1.891 | 15.556 | 0 | 31.1 | 15.9 |
| 256 | dwarpal | 83,916 | 2.149 | 15.913 | 0 | 29.4 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T19:55:41Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 0cae636
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:base sha256:a26a0aaee478bae5c2bec3c531cdb377652c7cf691f2340ce867125ba81a1007
image_dwarpal: dwarpal:portal sha256:74db940bfb852ba805cdd5443a6b9e81d29d993f87442aa32a76164bfdea054f
```
