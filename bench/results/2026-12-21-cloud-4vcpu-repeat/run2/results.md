| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 71,850 | 0.058 | 5.390 | 0 | n/a | n/a |
| 16 | dwarpal | 72,106 | 0.192 | 0.655 | 0 | 13.9 | 11.4 |
| 16 | nginx | 69,260 | 0.207 | 0.622 | 0 | 17.9 | 16.4 |
| 64 | baseline | 94,472 | 0.170 | 12.281 | 0 | n/a | n/a |
| 64 | dwarpal | 89,461 | 0.203 | 12.204 | 0 | 26.9 | 11.4 |
| 64 | nginx | 92,322 | 0.627 | 2.133 | 0 | 18.3 | 16.4 |
| 256 | baseline | 110,768 | 0.588 | 16.600 | 0 | n/a | n/a |
| 256 | dwarpal | 94,490 | 0.923 | 16.743 | 0 | 26.9 | 11.4 |
| 256 | nginx | 103,719 | 2.238 | 7.133 | 0 | 21.9 | 16.4 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T13:16:53Z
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
image_nginx: nginx:1.29.8-alpine sha256:5616878291a2eed594aee8db4dade5878cf7edcb475e59193904b198d9b830de
image_dwarpal: dwarpal:bench sha256:dc683d58f5800ef836969cb4c2c5eb6b54a4794c8a62908950090faebe94a2d6
```
