| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 71,007 | 0.055 | 6.731 | 0 | n/a | n/a |
| 16 | dwarpal-base | 74,162 | 0.182 | 0.747 | 0 | 19.6 | 13.8 |
| 16 | dwarpal | 79,598 | 0.173 | 0.618 | 0 | 20.4 | 15.6 |
| 64 | baseline | 100,202 | 0.167 | 12.237 | 0 | n/a | n/a |
| 64 | dwarpal-base | 89,713 | 0.233 | 12.249 | 0 | 19.6 | 13.8 |
| 64 | dwarpal | 85,563 | 0.258 | 12.289 | 0 | 20.4 | 15.6 |
| 256 | baseline | 105,984 | 0.606 | 16.502 | 0 | n/a | n/a |
| 256 | dwarpal-base | 98,264 | 0.679 | 16.691 | 0 | 31.1 | 13.8 |
| 256 | dwarpal | 89,667 | 0.862 | 16.716 | 0 | 29.4 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T18:54:29Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: a147c1b
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:base sha256:cf3cbdb8d4c93c70c01acc4033d9962aeea47c31d64dd9e2e9fc65e48c773d25
image_dwarpal: dwarpal:bench sha256:bd2da5d7ba92e1cdba5a56d44d1875b2aae795fabf6a66a72187e9e23f46e12d
```
