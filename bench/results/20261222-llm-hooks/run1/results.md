| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,780 | 0.056 | 6.948 | 0 | n/a | n/a |
| 16 | dwarpal-base | 85,998 | 0.165 | 0.502 | 0 | 21.6 | 15.9 |
| 16 | dwarpal | 81,188 | 0.170 | 0.580 | 0 | 23.6 | 17.9 |
| 64 | baseline | 98,478 | 0.168 | 12.251 | 0 | n/a | n/a |
| 64 | dwarpal-base | 92,863 | 0.207 | 12.143 | 0 | 21.6 | 15.9 |
| 64 | dwarpal | 86,204 | 0.210 | 12.276 | 0 | 23.6 | 17.9 |
| 256 | baseline | 119,423 | 0.552 | 13.509 | 0 | n/a | n/a |
| 256 | dwarpal-base | 101,918 | 0.619 | 16.671 | 0 | 31.1 | 15.9 |
| 256 | dwarpal | 86,921 | 2.213 | 16.292 | 0 | 32.9 | 17.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T19:01:56Z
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
