| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,431 | 0.059 | 6.279 | 0 | n/a | n/a |
| 16 | dwarpal-base | 70,230 | 0.191 | 0.871 | 0 | 21.8 | 13.9 |
| 16 | dwarpal | 67,198 | 0.205 | 0.769 | 0 | 22.5 | 15.6 |
| 64 | baseline | 97,865 | 0.167 | 12.267 | 0 | n/a | n/a |
| 64 | dwarpal-base | 80,614 | 0.207 | 12.298 | 0 | 21.8 | 13.9 |
| 64 | dwarpal | 82,536 | 0.209 | 12.284 | 0 | 22.5 | 15.6 |
| 256 | baseline | 102,228 | 0.626 | 16.611 | 0 | n/a | n/a |
| 256 | dwarpal-base | 88,653 | 0.735 | 16.870 | 0 | 34.1 | 13.9 |
| 256 | dwarpal | 82,394 | 0.860 | 16.901 | 0 | 34.3 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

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
