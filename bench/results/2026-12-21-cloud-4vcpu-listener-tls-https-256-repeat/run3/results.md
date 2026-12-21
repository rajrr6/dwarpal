| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 256 | baseline | 112,956 | 0.583 | 16.353 | 0 | n/a | n/a |
| 256 | dwarpal-base | 68,301 | 1.140 | 16.963 | 0 | 33.4 | 15.9 |
| 256 | dwarpal | 74,115 | 1.112 | 17.064 | 0 | 33.8 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T17:13:35Z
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
