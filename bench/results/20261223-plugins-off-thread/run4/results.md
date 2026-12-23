| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 58,322 | 0.069 | 6.642 | 0 | n/a | n/a |
| 16 | dwarpal-base | 54,740 | 0.249 | 0.956 | 0 | 20.5 | 16.0 |
| 16 | dwarpal | 58,592 | 0.235 | 0.855 | 0 | 20.3 | 15.8 |
| 64 | baseline | 82,048 | 0.200 | 12.399 | 0 | n/a | n/a |
| 64 | dwarpal-base | 64,373 | 0.366 | 12.598 | 0 | 20.5 | 16.0 |
| 64 | dwarpal | 71,774 | 0.349 | 12.497 | 0 | 20.3 | 15.8 |
| 256 | baseline | 75,554 | 0.871 | 16.833 | 0 | n/a | n/a |
| 256 | dwarpal-base | 59,449 | 3.212 | 17.067 | 0 | 31.5 | 16.0 |
| 256 | dwarpal | 75,175 | 2.313 | 16.672 | 0 | 31.3 | 15.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T07:46:21Z
cpu: Intel(R) Xeon(R) Processor @ 2.60GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v5705
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 8a4825c
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal: dwarpal:offthread sha256:f8df117a20d6e177048d0eddeb266feb6e578d7ccb450fc645e2b8d79adc1fb5
image_dwarpal-base: dwarpal:base sha256:5f4072ae50ac4ee10af621c95d12655171776a7cfa5bb02fd8b7a7446002ed7c
```
