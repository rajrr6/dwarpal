| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 64,022 | 0.059 | 9.574 | 0 | n/a | n/a |
| 16 | dwarpal-base | 76,231 | 0.183 | 0.579 | 0 | 21.6 | 15.8 |
| 16 | dwarpal | 70,591 | 0.186 | 0.890 | 0 | 20.6 | 15.9 |
| 64 | baseline | 95,380 | 0.181 | 12.243 | 0 | n/a | n/a |
| 64 | dwarpal-base | 85,294 | 0.284 | 12.257 | 0 | 21.6 | 15.8 |
| 64 | dwarpal | 80,607 | 0.289 | 12.289 | 0 | 20.6 | 15.9 |
| 256 | baseline | 104,588 | 0.639 | 13.276 | 0 | n/a | n/a |
| 256 | dwarpal-base | 75,658 | 2.901 | 14.489 | 0 | 31.6 | 15.8 |
| 256 | dwarpal | 78,379 | 2.728 | 14.471 | 0 | 29.4 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T05:59:00Z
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
