| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 56,738 | 0.083 | 9.303 | 0 | n/a | n/a |
| 16 | dwarpal-base | 64,020 | 0.211 | 0.874 | 0 | 22.1 | 17.9 |
| 16 | dwarpal | 56,116 | 0.237 | 1.170 | 0 | 20.1 | 15.8 |
| 64 | baseline | 84,625 | 0.197 | 12.346 | 0 | n/a | n/a |
| 64 | dwarpal-base | 73,639 | 0.504 | 12.303 | 0 | 22.1 | 17.9 |
| 64 | dwarpal | 67,042 | 0.376 | 12.393 | 0 | 31.4 | 15.8 |
| 256 | baseline | 86,794 | 0.733 | 16.741 | 0 | n/a | n/a |
| 256 | dwarpal-base | 76,346 | 2.827 | 14.239 | 0 | 31.4 | 17.9 |
| 256 | dwarpal | 76,845 | 2.568 | 16.996 | 0 | 31.4 | 15.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T05:48:26Z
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
