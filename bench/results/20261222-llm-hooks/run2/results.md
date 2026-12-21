| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,155 | 0.056 | 7.362 | 0 | n/a | n/a |
| 16 | dwarpal-base | 80,047 | 0.176 | 0.618 | 0 | 23.6 | 17.6 |
| 16 | dwarpal | 85,831 | 0.163 | 0.518 | 0 | 20.3 | 15.8 |
| 64 | baseline | 100,188 | 0.165 | 12.241 | 0 | n/a | n/a |
| 64 | dwarpal-base | 94,022 | 0.175 | 12.229 | 0 | 23.6 | 17.6 |
| 64 | dwarpal | 93,983 | 0.174 | 12.247 | 0 | 20.3 | 15.8 |
| 256 | baseline | 115,972 | 0.561 | 16.397 | 0 | n/a | n/a |
| 256 | dwarpal-base | 104,316 | 0.612 | 16.695 | 0 | 32.8 | 17.6 |
| 256 | dwarpal | 105,484 | 0.600 | 16.698 | 0 | 29.6 | 15.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T19:05:27Z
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
image_dwarpal: dwarpal:bench sha256:5c6937c3411ed47e9d7ce4f48c78dbb7cd207905fd4f53c3334519f4116e5044
image_dwarpal-base: dwarpal:base sha256:cf3cbdb8d4c93c70c01acc4033d9962aeea47c31d64dd9e2e9fc65e48c773d25
```
