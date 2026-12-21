| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 66,584 | 0.059 | 8.094 | 0 | n/a | n/a |
| 16 | dwarpal-base | 67,342 | 0.201 | 0.784 | 0 | 22.3 | 15.6 |
| 16 | dwarpal | 66,727 | 0.197 | 0.931 | 0 | 20.1 | 13.6 |
| 64 | baseline | 99,394 | 0.173 | 12.247 | 0 | n/a | n/a |
| 64 | dwarpal-base | 80,245 | 0.232 | 12.327 | 0 | 34.0 | 15.6 |
| 64 | dwarpal | 80,182 | 0.259 | 12.340 | 0 | 31.8 | 13.6 |
| 256 | baseline | 110,086 | 0.593 | 15.876 | 0 | n/a | n/a |
| 256 | dwarpal-base | 89,121 | 0.873 | 16.761 | 0 | 34.0 | 15.6 |
| 256 | dwarpal | 86,965 | 0.767 | 16.821 | 0 | 31.8 | 13.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T17:06:24Z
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
