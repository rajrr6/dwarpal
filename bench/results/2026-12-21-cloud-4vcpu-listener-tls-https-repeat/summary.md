3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,431 | 66,584 | 71,868 | 0.059 | 6.279 | 0 |
| 16 | dwarpal-base | 67,342 | 58,039 | 70,230 | 0.201 | 0.871 | 0 |
| 16 | dwarpal | 66,727 | 65,069 | 67,198 | 0.205 | 0.819 | 0 |
| 64 | baseline | 97,865 | 93,596 | 99,394 | 0.171 | 12.267 | 0 |
| 64 | dwarpal-base | 80,245 | 75,390 | 80,614 | 0.232 | 12.327 | 0 |
| 64 | dwarpal | 80,182 | 75,264 | 82,536 | 0.259 | 12.340 | 0 |
| 256 | baseline | 102,228 | 102,149 | 110,086 | 0.617 | 16.399 | 0 |
| 256 | dwarpal-base | 88,653 | 69,497 | 89,121 | 0.873 | 16.870 | 0 |
| 256 | dwarpal | 83,460 | 82,394 | 86,965 | 0.860 | 16.838 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | -0.9% |
| 64 | -0.1% |
| 256 | -5.9% |

```
date_utc: 2026-12-21T16:59:23Z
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
concurrency: 16 64 256
scheme: https
image_dwarpal-base: dwarpal:base sha256:0b36f167b70d74cdd60770cd46c09265d1bdc6c714bd87a30a7832297bca6209
image_dwarpal: dwarpal:bench sha256:79174e6cbb91dad7c85ef59dbb510fef5cd31db997f830d7b04a2f20ac3a896d
```
