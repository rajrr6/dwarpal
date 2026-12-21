| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 71,868 | 0.057 | 6.087 | 0 | n/a | n/a |
| 16 | dwarpal-base | 58,039 | 0.216 | 1.284 | 0 | 20.1 | 13.6 |
| 16 | dwarpal | 65,069 | 0.208 | 0.819 | 0 | 22.6 | 15.7 |
| 64 | baseline | 93,596 | 0.171 | 12.295 | 0 | n/a | n/a |
| 64 | dwarpal-base | 75,390 | 0.460 | 12.340 | 0 | 32.9 | 13.6 |
| 64 | dwarpal | 75,264 | 0.342 | 12.369 | 0 | 34.1 | 15.7 |
| 256 | baseline | 102,149 | 0.617 | 16.399 | 0 | n/a | n/a |
| 256 | dwarpal-base | 69,497 | 1.262 | 17.169 | 0 | 32.9 | 13.6 |
| 256 | dwarpal | 83,460 | 0.921 | 16.838 | 0 | 34.1 | 15.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T17:02:54Z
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
image_dwarpal: dwarpal:bench sha256:79174e6cbb91dad7c85ef59dbb510fef5cd31db997f830d7b04a2f20ac3a896d
image_dwarpal-base: dwarpal:base sha256:0b36f167b70d74cdd60770cd46c09265d1bdc6c714bd87a30a7832297bca6209
```
