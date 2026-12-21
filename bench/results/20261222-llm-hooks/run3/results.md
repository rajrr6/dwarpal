| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,555 | 0.055 | 7.115 | 0 | n/a | n/a |
| 16 | dwarpal-base | 77,100 | 0.176 | 0.784 | 0 | 21.6 | 15.6 |
| 16 | dwarpal | 85,064 | 0.163 | 0.549 | 0 | 20.4 | 15.6 |
| 64 | baseline | 100,215 | 0.165 | 12.238 | 0 | n/a | n/a |
| 64 | dwarpal-base | 84,737 | 0.325 | 12.223 | 0 | 21.6 | 15.6 |
| 64 | dwarpal | 93,632 | 0.189 | 12.183 | 0 | 20.4 | 15.6 |
| 256 | baseline | 113,827 | 0.572 | 16.584 | 0 | n/a | n/a |
| 256 | dwarpal-base | 86,032 | 2.000 | 16.644 | 0 | 31.1 | 15.6 |
| 256 | dwarpal | 100,121 | 0.644 | 16.726 | 0 | 29.4 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T19:08:58Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 1402a75
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:base sha256:cf3cbdb8d4c93c70c01acc4033d9962aeea47c31d64dd9e2e9fc65e48c773d25
image_dwarpal: dwarpal:bench sha256:5c6937c3411ed47e9d7ce4f48c78dbb7cd207905fd4f53c3334519f4116e5044
```
