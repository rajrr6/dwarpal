| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 39,913 | 0.096 | 10.754 | 0 | n/a | n/a |
| 16 | dwarpal-base | 54,819 | 0.254 | 0.820 | 0 | 20.0 | 15.8 |
| 16 | dwarpal | 57,247 | 0.240 | 0.810 | 0 | 20.2 | 15.7 |
| 64 | baseline | 58,779 | 0.276 | 12.537 | 0 | n/a | n/a |
| 64 | dwarpal-base | 61,587 | 0.615 | 12.470 | 0 | 20.5 | 15.8 |
| 64 | dwarpal | 64,395 | 0.497 | 12.491 | 0 | 21.5 | 15.7 |
| 256 | baseline | 63,302 | 1.069 | 16.728 | 0 | n/a | n/a |
| 256 | dwarpal-base | 61,475 | 1.380 | 17.230 | 0 | 29.5 | 15.8 |
| 256 | dwarpal | 62,427 | 3.445 | 17.140 | 0 | 33.5 | 15.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T07:39:22Z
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
