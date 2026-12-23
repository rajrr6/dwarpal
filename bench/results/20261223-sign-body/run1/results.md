| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 63,695 | 0.061 | 8.160 | 0 | n/a | n/a |
| 16 | dwarpal-base | 64,954 | 0.219 | 0.689 | 0 | 19.6 | 13.8 |
| 16 | dwarpal | 68,216 | 0.192 | 0.997 | 0 | 20.6 | 15.8 |
| 64 | baseline | 84,288 | 0.188 | 12.335 | 0 | n/a | n/a |
| 64 | dwarpal-base | 70,079 | 0.510 | 12.304 | 0 | 19.6 | 13.8 |
| 64 | dwarpal | 73,307 | 0.411 | 12.329 | 0 | 20.6 | 15.8 |
| 256 | baseline | 83,863 | 0.778 | 16.640 | 0 | n/a | n/a |
| 256 | dwarpal-base | 80,816 | 2.814 | 14.066 | 0 | 29.3 | 13.8 |
| 256 | dwarpal | 74,670 | 2.766 | 16.621 | 0 | 29.6 | 15.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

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
