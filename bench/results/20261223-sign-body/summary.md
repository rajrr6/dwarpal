5 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 63,695 | 56,738 | 65,731 | 0.061 | 9.303 | 0 |
| 16 | dwarpal-base | 70,706 | 64,020 | 76,336 | 0.189 | 0.689 | 0 |
| 16 | dwarpal | 70,554 | 56,116 | 70,916 | 0.192 | 0.890 | 0 |
| 64 | baseline | 85,180 | 84,288 | 95,380 | 0.188 | 12.323 | 0 |
| 64 | dwarpal-base | 80,876 | 70,079 | 91,565 | 0.494 | 12.257 | 0 |
| 64 | dwarpal | 74,870 | 67,042 | 81,761 | 0.380 | 12.301 | 0 |
| 256 | baseline | 97,706 | 83,863 | 104,588 | 0.670 | 13.500 | 0 |
| 256 | dwarpal-base | 76,346 | 70,470 | 86,689 | 2.827 | 14.239 | 0 |
| 256 | dwarpal | 77,968 | 74,670 | 82,033 | 2.728 | 14.776 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | -0.2% |
| 64 | -7.4% |
| 256 | +2.1% |

```
date_utc: 2026-12-23T05:44:54Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v5705
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 037d410
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:base sha256:01962f77c491270203aa269fac1b88dd2f688ee6136084dc5179122cd60cc82c
image_dwarpal: dwarpal:signbody sha256:c52a778d486ae88f288d9bb722e59967678ee00bc7390518b3ca7adb2e78f963
```
