| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 74,600 | 0.056 | 5.903 | 0 | n/a | n/a |
| 16 | dwarpal-base | 77,814 | 0.180 | 0.524 | 0 | 19.6 | 13.6 |
| 16 | dwarpal | 72,202 | 0.198 | 0.564 | 0 | 20.0 | 15.7 |
| 64 | baseline | 98,209 | 0.171 | 12.265 | 0 | n/a | n/a |
| 64 | dwarpal-base | 77,348 | 0.284 | 12.338 | 0 | 19.6 | 13.6 |
| 64 | dwarpal | 92,508 | 0.377 | 12.175 | 0 | 20.0 | 15.7 |
| 256 | baseline | 104,530 | 0.602 | 14.001 | 0 | n/a | n/a |
| 256 | dwarpal-base | 87,485 | 0.906 | 14.846 | 0 | 28.9 | 13.6 |
| 256 | dwarpal | 98,067 | 0.675 | 14.938 | 0 | 31.2 | 15.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T19:32:40Z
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
image_dwarpal: dwarpal:bench sha256:f224fa2472af1ad572d67f18029decbee28025e07a4ef23d3a50335b02d8ba66
image_dwarpal-base: dwarpal:base sha256:a26a0aaee478bae5c2bec3c531cdb377652c7cf691f2340ce867125ba81a1007
```
