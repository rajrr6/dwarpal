| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 56,747 | 0.055 | 8.494 | 0 | n/a | n/a |
| 16 | dwarpal-base | 76,365 | 0.178 | 0.715 | 0 | 20.4 | 15.9 |
| 16 | dwarpal | 72,563 | 0.188 | 0.691 | 0 | 22.4 | 17.9 |
| 64 | baseline | 98,031 | 0.166 | 12.269 | 0 | n/a | n/a |
| 64 | dwarpal-base | 79,851 | 0.241 | 12.318 | 0 | 20.4 | 15.9 |
| 64 | dwarpal | 84,027 | 0.286 | 12.309 | 0 | 22.4 | 17.9 |
| 256 | baseline | 112,780 | 0.578 | 15.564 | 0 | n/a | n/a |
| 256 | dwarpal-base | 89,767 | 2.102 | 13.861 | 0 | 29.4 | 15.9 |
| 256 | dwarpal | 90,668 | 2.122 | 14.330 | 0 | 33.4 | 17.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T19:41:38Z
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
