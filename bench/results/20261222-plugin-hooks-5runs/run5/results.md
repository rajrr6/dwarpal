| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 61,368 | 0.075 | 8.385 | 0 | n/a | n/a |
| 16 | dwarpal-base | 72,040 | 0.183 | 0.840 | 0 | 19.6 | 13.8 |
| 16 | dwarpal | 66,335 | 0.209 | 0.684 | 0 | 22.4 | 17.9 |
| 64 | baseline | 86,476 | 0.193 | 12.304 | 0 | n/a | n/a |
| 64 | dwarpal-base | 71,893 | 0.283 | 12.366 | 0 | 19.6 | 13.8 |
| 64 | dwarpal | 72,658 | 0.272 | 12.336 | 0 | 22.4 | 17.9 |
| 256 | baseline | 90,364 | 0.710 | 13.200 | 0 | n/a | n/a |
| 256 | dwarpal-base | 79,110 | 1.256 | 14.867 | 0 | 31.1 | 13.8 |
| 256 | dwarpal | 81,402 | 0.968 | 16.777 | 0 | 31.6 | 17.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T20:13:33Z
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
