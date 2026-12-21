| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 58,308 | 0.075 | 12.090 | 0 | n/a | n/a |
| 16 | dwarpal-base | 65,074 | 0.227 | 0.617 | 0 | 19.4 | 14.1 |
| 16 | dwarpal | 75,506 | 0.196 | 0.503 | 0 | 20.1 | 15.8 |
| 64 | baseline | 81,235 | 0.218 | 12.343 | 0 | n/a | n/a |
| 64 | dwarpal-base | 74,447 | 0.327 | 12.346 | 0 | 19.4 | 14.1 |
| 64 | dwarpal | 91,677 | 0.416 | 12.001 | 0 | 20.1 | 15.8 |
| 256 | baseline | 101,809 | 0.684 | 16.204 | 0 | n/a | n/a |
| 256 | dwarpal-base | 86,358 | 2.216 | 13.453 | 0 | 31.4 | 14.1 |
| 256 | dwarpal | 95,502 | 0.828 | 16.327 | 0 | 29.3 | 15.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T19:29:08Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 0f02f9c
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:base sha256:a26a0aaee478bae5c2bec3c531cdb377652c7cf691f2340ce867125ba81a1007
image_dwarpal: dwarpal:bench sha256:f224fa2472af1ad572d67f18029decbee28025e07a4ef23d3a50335b02d8ba66
```
