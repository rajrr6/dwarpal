| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 65,731 | 0.059 | 9.396 | 0 | n/a | n/a |
| 16 | dwarpal-base | 70,706 | 0.189 | 0.850 | 0 | 18.4 | 13.9 |
| 16 | dwarpal | 70,554 | 0.195 | 0.691 | 0 | 21.4 | 15.9 |
| 64 | baseline | 89,088 | 0.181 | 12.287 | 0 | n/a | n/a |
| 64 | dwarpal-base | 91,565 | 0.176 | 12.252 | 0 | 18.4 | 13.9 |
| 64 | dwarpal | 74,870 | 0.380 | 12.301 | 0 | 21.4 | 15.9 |
| 256 | baseline | 97,706 | 0.659 | 13.427 | 0 | n/a | n/a |
| 256 | dwarpal-base | 86,689 | 1.009 | 16.632 | 0 | 27.4 | 13.9 |
| 256 | dwarpal | 77,968 | 2.981 | 14.776 | 0 | 31.4 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T05:55:29Z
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
image_dwarpal: dwarpal:signbody sha256:c52a778d486ae88f288d9bb722e59967678ee00bc7390518b3ca7adb2e78f963
image_dwarpal-base: dwarpal:base sha256:01962f77c491270203aa269fac1b88dd2f688ee6136084dc5179122cd60cc82c
```
