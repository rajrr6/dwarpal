| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 71,121 | 0.055 | 8.059 | 0 | n/a | n/a |
| 16 | dwarpal-base | 75,289 | 0.193 | 0.520 | 0 | 22.4 | 17.7 |
| 16 | dwarpal | 82,324 | 0.169 | 0.544 | 0 | 21.6 | 15.6 |
| 64 | baseline | 100,340 | 0.166 | 12.227 | 0 | n/a | n/a |
| 64 | dwarpal-base | 93,711 | 0.198 | 12.186 | 0 | 22.4 | 17.7 |
| 64 | dwarpal | 90,238 | 0.193 | 12.218 | 0 | 21.6 | 15.6 |
| 256 | baseline | 116,658 | 0.562 | 14.429 | 0 | n/a | n/a |
| 256 | dwarpal-base | 98,615 | 0.722 | 16.684 | 0 | 31.4 | 17.7 |
| 256 | dwarpal | 94,613 | 0.812 | 16.686 | 0 | 31.1 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T18:50:59Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: c39d63c
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal: dwarpal:bench sha256:bd2da5d7ba92e1cdba5a56d44d1875b2aae795fabf6a66a72187e9e23f46e12d
image_dwarpal-base: dwarpal:base sha256:cf3cbdb8d4c93c70c01acc4033d9962aeea47c31d64dd9e2e9fc65e48c773d25
```
