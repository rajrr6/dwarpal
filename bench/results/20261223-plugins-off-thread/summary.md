5 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 58,408 | 39,913 | 60,854 | 0.070 | 5.549 | 0 |
| 16 | dwarpal-base | 54,819 | 54,250 | 67,798 | 0.249 | 0.866 | 0 |
| 16 | dwarpal | 58,688 | 57,247 | 70,563 | 0.235 | 0.810 | 0 |
| 64 | baseline | 71,697 | 58,779 | 87,823 | 0.252 | 12.477 | 0 |
| 64 | dwarpal-base | 73,333 | 61,587 | 80,245 | 0.366 | 12.404 | 0 |
| 64 | dwarpal | 71,774 | 61,306 | 85,368 | 0.436 | 12.491 | 0 |
| 256 | baseline | 75,554 | 61,781 | 84,763 | 0.871 | 16.728 | 0 |
| 256 | dwarpal-base | 64,056 | 59,449 | 77,816 | 1.762 | 17.098 | 0 |
| 256 | dwarpal | 70,358 | 61,315 | 78,002 | 2.313 | 17.070 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | +7.1% |
| 64 | -2.1% |
| 256 | +9.8% |

```
date_utc: 2026-12-23T07:35:48Z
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
