| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 72,101 | 0.055 | 6.654 | 0 | n/a | n/a |
| 16 | dwarpal-base | 72,817 | 0.181 | 0.840 | 0 | 20.3 | 15.8 |
| 16 | dwarpal | 72,650 | 0.188 | 0.700 | 0 | 20.4 | 15.6 |
| 64 | baseline | 99,341 | 0.166 | 12.243 | 0 | n/a | n/a |
| 64 | dwarpal-base | 93,106 | 0.183 | 12.214 | 0 | 20.3 | 15.8 |
| 64 | dwarpal | 79,284 | 0.253 | 12.333 | 0 | 20.4 | 15.6 |
| 256 | baseline | 115,123 | 0.573 | 16.470 | 0 | n/a | n/a |
| 256 | dwarpal-base | 99,990 | 0.671 | 16.671 | 0 | 29.6 | 15.8 |
| 256 | dwarpal | 89,039 | 1.294 | 16.509 | 0 | 29.4 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T20:03:00Z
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
