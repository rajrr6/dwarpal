| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 67,899 | 0.072 | 7.366 | 0 | n/a | n/a |
| 16 | dwarpal-base | 69,932 | 0.186 | 0.901 | 0 | 20.2 | 15.7 |
| 16 | dwarpal | 62,384 | 0.231 | 0.651 | 0 | 19.4 | 13.9 |
| 64 | baseline | 98,239 | 0.172 | 12.257 | 0 | n/a | n/a |
| 64 | dwarpal-base | 73,759 | 0.287 | 12.351 | 0 | 20.2 | 15.7 |
| 64 | dwarpal | 72,647 | 0.268 | 12.366 | 0 | 19.4 | 13.9 |
| 256 | baseline | 98,088 | 0.684 | 16.555 | 0 | n/a | n/a |
| 256 | dwarpal-base | 81,542 | 2.033 | 16.697 | 0 | 29.4 | 15.7 |
| 256 | dwarpal | 79,381 | 1.008 | 16.581 | 0 | 29.1 | 13.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T20:10:02Z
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
