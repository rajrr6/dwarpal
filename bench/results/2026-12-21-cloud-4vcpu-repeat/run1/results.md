| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 67,657 | 0.058 | 6.099 | 0 | n/a | n/a |
| 16 | dwarpal | 72,309 | 0.180 | 0.930 | 0 | 15.4 | 11.6 |
| 16 | nginx | 54,970 | 0.258 | 0.895 | 0 | 17.6 | 16.2 |
| 64 | baseline | 92,574 | 0.174 | 12.289 | 0 | n/a | n/a |
| 64 | dwarpal | 74,524 | 0.265 | 12.301 | 0 | 15.4 | 11.6 |
| 64 | nginx | 79,928 | 0.734 | 2.406 | 0 | 18.2 | 16.2 |
| 256 | baseline | 103,274 | 0.611 | 16.790 | 0 | n/a | n/a |
| 256 | dwarpal | 79,675 | 2.043 | 16.921 | 0 | 27.7 | 11.6 |
| 256 | nginx | 90,004 | 2.497 | 12.016 | 0 | 20.3 | 16.2 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T13:13:22Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 9ddb979
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
image_dwarpal: dwarpal:bench sha256:dc683d58f5800ef836969cb4c2c5eb6b54a4794c8a62908950090faebe94a2d6
image_nginx: nginx:1.29.8-alpine sha256:5616878291a2eed594aee8db4dade5878cf7edcb475e59193904b198d9b830de
```
