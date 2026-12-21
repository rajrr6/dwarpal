| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 72,598 | 0.056 | 6.191 | 0 | n/a | n/a |
| 16 | dwarpal-base | 79,118 | 0.175 | 0.586 | 0 | 20.1 | 15.9 |
| 16 | dwarpal | 73,345 | 0.175 | 1.004 | 0 | 20.3 | 15.8 |
| 64 | baseline | 94,992 | 0.171 | 12.279 | 0 | n/a | n/a |
| 64 | dwarpal-base | 89,263 | 0.214 | 12.278 | 0 | 20.1 | 15.9 |
| 64 | dwarpal | 86,317 | 0.411 | 12.286 | 0 | 20.3 | 15.8 |
| 256 | baseline | 110,820 | 0.596 | 14.306 | 0 | n/a | n/a |
| 256 | dwarpal-base | 92,155 | 1.255 | 16.607 | 0 | 29.4 | 15.9 |
| 256 | dwarpal | 96,571 | 0.842 | 16.652 | 0 | 29.6 | 15.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T19:36:10Z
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
