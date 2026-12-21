5 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,102 | 61,368 | 74,455 | 0.071 | 7.097 | 0 |
| 16 | dwarpal-base | 71,939 | 69,815 | 72,817 | 0.186 | 0.840 | 0 |
| 16 | dwarpal | 67,404 | 62,384 | 77,277 | 0.209 | 0.674 | 0 |
| 64 | baseline | 98,239 | 86,476 | 99,341 | 0.168 | 12.249 | 0 |
| 64 | dwarpal-base | 75,263 | 71,893 | 93,106 | 0.283 | 12.304 | 0 |
| 64 | dwarpal | 79,284 | 72,647 | 89,315 | 0.272 | 12.333 | 0 |
| 256 | baseline | 106,659 | 90,364 | 115,123 | 0.605 | 16.527 | 0 |
| 256 | dwarpal-base | 81,542 | 77,557 | 99,990 | 2.033 | 16.671 | 0 |
| 256 | dwarpal | 89,039 | 79,381 | 97,233 | 1.008 | 16.524 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | -6.3% |
| 64 | +5.3% |
| 256 | +9.2% |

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
