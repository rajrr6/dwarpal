5 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,497 | 67,956 | 73,500 | 0.071 | 6.120 | 0 |
| 16 | dwarpal-base-keyed | 68,895 | 60,371 | 69,605 | 0.209 | 0.594 | 0 |
| 16 | dwarpal-keyed | 70,222 | 55,572 | 71,958 | 0.197 | 0.596 | 0 |
| 64 | baseline | 89,482 | 83,171 | 91,429 | 0.190 | 12.308 | 0 |
| 64 | dwarpal-base-keyed | 78,902 | 74,170 | 80,520 | 0.571 | 12.249 | 0 |
| 64 | dwarpal-keyed | 77,293 | 67,042 | 83,652 | 0.334 | 12.309 | 0 |
| 256 | baseline | 102,636 | 92,459 | 104,780 | 0.658 | 16.326 | 0 |
| 256 | dwarpal-base-keyed | 81,333 | 66,713 | 81,934 | 2.270 | 14.047 | 0 |
| 256 | dwarpal-keyed | 82,822 | 79,259 | 87,389 | 2.315 | 14.312 | 0 |

| Connections | Behind an API key: this build vs the older build (medians) |
|---:|---:|
| 16 | +1.9% |
| 64 | -2.0% |
| 256 | +1.8% |

```
date_utc: 2026-12-21T22:34:19Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: d43686e
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base-keyed: dwarpal:base sha256:eb9f61eb7a628c62aaae9d834444aef2d0e3f3aa9de8afbc15a30190fee4535c
image_dwarpal-keyed: dwarpal:bench sha256:721e65fd0a235f725b651232270d0b4c04f377e17d4551c5208f3dac29fb741b
```
