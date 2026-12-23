| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 59,775 | 0.081 | 8.138 | 0 | n/a | n/a |
| 16 | dwarpal-base | 76,336 | 0.181 | 0.618 | 0 | 21.8 | 15.8 |
| 16 | dwarpal | 70,916 | 0.187 | 0.868 | 0 | 21.6 | 15.9 |
| 64 | baseline | 85,180 | 0.205 | 12.323 | 0 | n/a | n/a |
| 64 | dwarpal-base | 80,876 | 0.494 | 12.192 | 0 | 21.8 | 15.8 |
| 64 | dwarpal | 81,761 | 0.563 | 9.203 | 0 | 21.6 | 15.9 |
| 256 | baseline | 98,484 | 0.670 | 13.500 | 0 | n/a | n/a |
| 256 | dwarpal-base | 70,470 | 3.099 | 13.909 | 0 | 32.4 | 15.8 |
| 256 | dwarpal | 82,033 | 1.684 | 14.754 | 0 | 31.1 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T05:51:58Z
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
