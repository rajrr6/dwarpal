3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 72,598 | 58,308 | 74,600 | 0.056 | 6.191 | 0 |
| 16 | dwarpal-base | 77,814 | 65,074 | 79,118 | 0.180 | 0.586 | 0 |
| 16 | dwarpal | 73,345 | 72,202 | 75,506 | 0.196 | 0.564 | 0 |
| 64 | baseline | 94,992 | 81,235 | 98,209 | 0.171 | 12.279 | 0 |
| 64 | dwarpal-base | 77,348 | 74,447 | 89,263 | 0.284 | 12.338 | 0 |
| 64 | dwarpal | 91,677 | 86,317 | 92,508 | 0.411 | 12.175 | 0 |
| 256 | baseline | 104,530 | 101,809 | 110,820 | 0.602 | 14.306 | 0 |
| 256 | dwarpal-base | 87,485 | 86,358 | 92,155 | 1.255 | 14.846 | 0 |
| 256 | dwarpal | 96,571 | 95,502 | 98,067 | 0.828 | 16.327 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | -5.7% |
| 64 | +18.5% |
| 256 | +10.4% |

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
