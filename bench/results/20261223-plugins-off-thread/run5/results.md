| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 60,437 | 0.070 | 5.545 | 0 | n/a | n/a |
| 16 | dwarpal-base | 54,250 | 0.254 | 0.866 | 0 | 20.2 | 15.7 |
| 16 | dwarpal | 58,688 | 0.233 | 0.871 | 0 | 22.5 | 18.0 |
| 64 | baseline | 70,711 | 0.252 | 12.477 | 0 | n/a | n/a |
| 64 | dwarpal-base | 73,333 | 0.343 | 12.404 | 0 | 20.2 | 15.7 |
| 64 | dwarpal | 73,549 | 0.634 | 10.499 | 0 | 22.5 | 18.0 |
| 256 | baseline | 61,781 | 1.126 | 16.550 | 0 | n/a | n/a |
| 256 | dwarpal-base | 64,056 | 1.762 | 17.209 | 0 | 29.4 | 15.7 |
| 256 | dwarpal | 70,358 | 1.017 | 17.070 | 0 | 33.2 | 18.0 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T07:49:50Z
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
image_dwarpal-base: dwarpal:base sha256:5f4072ae50ac4ee10af621c95d12655171776a7cfa5bb02fd8b7a7446002ed7c
image_dwarpal: dwarpal:offthread sha256:f8df117a20d6e177048d0eddeb266feb6e578d7ccb450fc645e2b8d79adc1fb5
```
