| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,247 | 0.057 | 7.354 | 0 | n/a | n/a |
| 16 | dwarpal-base | 80,845 | 0.172 | 0.522 | 0 | 23.6 | 17.6 |
| 16 | dwarpal | 79,646 | 0.173 | 0.617 | 0 | 20.1 | 15.6 |
| 64 | baseline | 101,454 | 0.163 | 12.233 | 0 | n/a | n/a |
| 64 | dwarpal-base | 96,823 | 0.168 | 12.234 | 0 | 23.6 | 17.6 |
| 64 | dwarpal | 92,879 | 0.175 | 12.246 | 0 | 20.1 | 15.6 |
| 256 | baseline | 114,388 | 0.574 | 16.430 | 0 | n/a | n/a |
| 256 | dwarpal-base | 106,437 | 0.594 | 16.618 | 0 | 33.1 | 17.6 |
| 256 | dwarpal | 102,425 | 0.643 | 16.671 | 0 | 29.4 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T19:48:39Z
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
