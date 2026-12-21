| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 72,472 | 0.058 | 5.774 | 0 | n/a | n/a |
| 16 | dwarpal | 69,400 | 0.210 | 0.578 | 0 | 15.1 | 11.4 |
| 16 | nginx | 64,842 | 0.224 | 0.608 | 0 | 18.1 | 16.4 |
| 64 | baseline | 97,159 | 0.168 | 12.253 | 0 | n/a | n/a |
| 64 | dwarpal | 87,834 | 0.246 | 12.206 | 0 | 15.1 | 11.4 |
| 64 | nginx | 95,103 | 0.605 | 2.135 | 0 | 18.3 | 16.4 |
| 256 | baseline | 110,786 | 0.593 | 16.509 | 0 | n/a | n/a |
| 256 | dwarpal | 94,538 | 1.338 | 16.528 | 0 | 26.6 | 11.4 |
| 256 | nginx | 99,576 | 2.226 | 11.254 | 0 | 21.1 | 16.4 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T13:27:25Z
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
