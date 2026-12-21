3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 256 | baseline | 112,081 | 109,937 | 112,956 | 0.583 | 16.353 | 0 |
| 256 | dwarpal-base | 86,057 | 68,301 | 86,253 | 0.750 | 16.869 | 0 |
| 256 | dwarpal | 84,965 | 74,115 | 88,608 | 0.752 | 16.916 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 256 | -1.3% |

```
date_utc: 2026-12-21T17:10:43Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: e449f2c
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 256
scheme: https
image_dwarpal-base: dwarpal:base sha256:0b36f167b70d74cdd60770cd46c09265d1bdc6c714bd87a30a7832297bca6209
image_dwarpal: dwarpal:bench sha256:79174e6cbb91dad7c85ef59dbb510fef5cd31db997f830d7b04a2f20ac3a896d
```
