| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 63,357 | 0.074 | 8.152 | 0 | n/a | n/a |
| 16 | dwarpal | 65,389 | 0.210 | 0.782 | 0 | 13.9 | 11.4 |
| 16 | nginx | 48,828 | 0.337 | 0.785 | 0 | 17.4 | 16.4 |
| 64 | baseline | 92,696 | 0.187 | 12.298 | 0 | n/a | n/a |
| 64 | dwarpal | 81,986 | 0.392 | 12.289 | 0 | 26.9 | 11.4 |
| 64 | nginx | 83,355 | 0.704 | 2.471 | 0 | 20.3 | 16.4 |
| 256 | baseline | 97,752 | 0.664 | 15.436 | 0 | n/a | n/a |
| 256 | dwarpal | 86,719 | 1.249 | 16.483 | 0 | 26.9 | 11.4 |
| 256 | nginx | 84,896 | 2.737 | 12.804 | 0 | 20.6 | 16.4 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T13:23:54Z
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
