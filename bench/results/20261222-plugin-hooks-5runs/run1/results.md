| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 74,455 | 0.071 | 4.556 | 0 | n/a | n/a |
| 16 | dwarpal-base | 71,939 | 0.200 | 0.602 | 0 | 20.1 | 15.6 |
| 16 | dwarpal | 67,404 | 0.209 | 0.674 | 0 | 20.3 | 15.8 |
| 64 | baseline | 97,291 | 0.168 | 12.249 | 0 | n/a | n/a |
| 64 | dwarpal-base | 75,263 | 0.335 | 12.304 | 0 | 20.1 | 15.6 |
| 64 | dwarpal | 81,853 | 0.528 | 12.264 | 0 | 20.3 | 15.8 |
| 256 | baseline | 109,812 | 0.588 | 16.527 | 0 | n/a | n/a |
| 256 | dwarpal-base | 77,557 | 2.168 | 16.768 | 0 | 29.4 | 15.6 |
| 256 | dwarpal | 97,233 | 0.824 | 16.419 | 0 | 29.5 | 15.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T19:59:30Z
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
