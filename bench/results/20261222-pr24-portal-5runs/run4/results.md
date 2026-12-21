| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,786 | 0.055 | 8.023 | 0 | n/a | n/a |
| 16 | dwarpal-base | 83,418 | 0.165 | 0.569 | 0 | 22.1 | 17.6 |
| 16 | dwarpal | 74,184 | 0.184 | 0.807 | 0 | 18.1 | 13.9 |
| 64 | baseline | 99,055 | 0.165 | 12.253 | 0 | n/a | n/a |
| 64 | dwarpal-base | 88,279 | 0.215 | 12.232 | 0 | 22.1 | 17.6 |
| 64 | dwarpal | 89,399 | 0.177 | 12.269 | 0 | 18.1 | 13.9 |
| 256 | baseline | 108,141 | 0.593 | 16.556 | 0 | n/a | n/a |
| 256 | dwarpal-base | 91,905 | 1.045 | 16.689 | 0 | 31.4 | 17.6 |
| 256 | dwarpal | 102,178 | 0.623 | 16.683 | 0 | 27.1 | 13.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T19:52:10Z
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
