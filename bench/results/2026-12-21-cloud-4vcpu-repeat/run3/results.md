| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 66,976 | 0.062 | 7.088 | 0 | n/a | n/a |
| 16 | dwarpal | 61,458 | 0.214 | 1.112 | 0 | 13.9 | 11.4 |
| 16 | nginx | 57,667 | 0.259 | 0.604 | 0 | 17.1 | 16.3 |
| 64 | baseline | 85,623 | 0.182 | 12.335 | 0 | n/a | n/a |
| 64 | dwarpal | 72,599 | 0.280 | 12.347 | 0 | 26.9 | 11.4 |
| 64 | nginx | 80,004 | 0.746 | 2.522 | 0 | 18.4 | 16.3 |
| 256 | baseline | 99,937 | 0.627 | 16.612 | 0 | n/a | n/a |
| 256 | dwarpal | 80,458 | 1.208 | 16.879 | 0 | 26.9 | 11.4 |
| 256 | nginx | 81,949 | 2.944 | 7.823 | 0 | 20.4 | 16.3 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T13:20:24Z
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
