| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 66,925 | 0.071 | 6.643 | 0 | n/a | n/a |
| 16 | dwarpal-base | 76,347 | 0.179 | 0.659 | 0 | 21.6 | 15.8 |
| 16 | dwarpal | 66,214 | 0.193 | 0.936 | 0 | 18.1 | 13.6 |
| 64 | baseline | 92,599 | 0.177 | 12.325 | 0 | n/a | n/a |
| 64 | dwarpal-base | 90,935 | 0.289 | 12.229 | 0 | 21.6 | 15.8 |
| 64 | dwarpal | 79,836 | 0.454 | 12.323 | 0 | 27.4 | 13.6 |
| 256 | baseline | 98,197 | 0.685 | 16.114 | 0 | n/a | n/a |
| 256 | dwarpal-base | 101,140 | 0.659 | 16.619 | 0 | 31.1 | 15.8 |
| 256 | dwarpal | 85,301 | 2.318 | 14.177 | 0 | 27.4 | 13.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T19:45:09Z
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
image_dwarpal: dwarpal:portal sha256:74db940bfb852ba805cdd5443a6b9e81d29d993f87442aa32a76164bfdea054f
image_dwarpal-base: dwarpal:base sha256:a26a0aaee478bae5c2bec3c531cdb377652c7cf691f2340ce867125ba81a1007
```
