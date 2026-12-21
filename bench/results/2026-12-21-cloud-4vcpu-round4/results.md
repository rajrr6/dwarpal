| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,206 | 0.057 | 6.027 | 0 | n/a | n/a |
| 16 | dwarpal | 35,817 | 0.430 | 0.897 | 0 | 21.3 | 11.9 |
| 16 | nginx | 73,060 | 0.199 | 0.571 | 0 | 17.2 | 16.4 |
| 16 | kong | 37,782 | 0.379 | 1.237 | 0 | 318.9 | 194.0 |
| 64 | baseline | 96,539 | 0.168 | 12.259 | 0 | n/a | n/a |
| 64 | dwarpal | 37,464 | 1.674 | 3.207 | 0 | 27.4 | 11.9 |
| 64 | nginx | 100,834 | 0.561 | 2.005 | 0 | 17.9 | 16.4 |
| 64 | kong | 39,042 | 1.481 | 3.939 | 0 | 318.9 | 194.0 |
| 256 | baseline | 111,954 | 0.582 | 16.563 | 0 | n/a | n/a |
| 256 | dwarpal | 40,035 | 6.362 | 11.658 | 0 | 65.5 | 11.9 |
| 256 | nginx | 99,014 | 2.256 | 9.565 | 0 | 20.1 | 16.4 |
| 256 | kong | 40,873 | 5.994 | 13.023 | 0 | 321.7 | 194.0 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T10:41:24Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 107fe87
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
image_dwarpal: dwarpal:bench sha256:6317beb2e5219ac592c1d1a0bf5a166a052ae9fbdc8f4de1f1f9edc559f24b24
image_nginx: nginx:1.29.8-alpine sha256:5616878291a2eed594aee8db4dade5878cf7edcb475e59193904b198d9b830de
image_kong: kong/kong:3.9.1 sha256:6addf50e6bd8d578314cb9ce4f2d2d1e3781d2edecef59f707e00c6e05d384f5
```
