3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,555 | 69,155 | 70,780 | 0.056 | 7.115 | 0 |
| 16 | dwarpal-base | 80,047 | 77,100 | 85,998 | 0.176 | 0.618 | 0 |
| 16 | dwarpal | 85,064 | 81,188 | 85,831 | 0.163 | 0.549 | 0 |
| 64 | baseline | 100,188 | 98,478 | 100,215 | 0.165 | 12.241 | 0 |
| 64 | dwarpal-base | 92,863 | 84,737 | 94,022 | 0.207 | 12.223 | 0 |
| 64 | dwarpal | 93,632 | 86,204 | 93,983 | 0.189 | 12.247 | 0 |
| 256 | baseline | 115,972 | 113,827 | 119,423 | 0.561 | 16.397 | 0 |
| 256 | dwarpal-base | 101,918 | 86,032 | 104,316 | 0.619 | 16.671 | 0 |
| 256 | dwarpal | 100,121 | 86,921 | 105,484 | 0.644 | 16.698 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | +6.3% |
| 64 | +0.8% |
| 256 | -1.8% |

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
