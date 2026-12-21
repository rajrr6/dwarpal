| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,102 | 0.056 | 7.097 | 0 | n/a | n/a |
| 16 | dwarpal-base | 69,815 | 0.201 | 0.680 | 0 | 22.2 | 17.9 |
| 16 | dwarpal | 77,277 | 0.182 | 0.609 | 0 | 20.3 | 15.8 |
| 64 | baseline | 98,403 | 0.168 | 12.241 | 0 | n/a | n/a |
| 64 | dwarpal-base | 83,386 | 0.249 | 12.213 | 0 | 22.2 | 17.9 |
| 64 | dwarpal | 89,315 | 0.278 | 11.450 | 0 | 20.3 | 15.8 |
| 256 | baseline | 106,659 | 0.605 | 16.609 | 0 | n/a | n/a |
| 256 | dwarpal-base | 89,046 | 2.156 | 14.045 | 0 | 33.3 | 17.9 |
| 256 | dwarpal | 91,322 | 1.209 | 16.524 | 0 | 31.6 | 15.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T20:06:31Z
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
image_dwarpal: dwarpal:bench sha256:f224fa2472af1ad572d67f18029decbee28025e07a4ef23d3a50335b02d8ba66
```
