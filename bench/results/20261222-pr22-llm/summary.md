3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 71,007 | 70,265 | 71,121 | 0.055 | 6.731 | 0 |
| 16 | dwarpal-base | 75,289 | 74,162 | 81,217 | 0.182 | 0.567 | 0 |
| 16 | dwarpal | 82,324 | 79,598 | 83,549 | 0.169 | 0.578 | 0 |
| 64 | baseline | 100,202 | 98,754 | 100,340 | 0.167 | 12.237 | 0 |
| 64 | dwarpal-base | 93,062 | 89,713 | 93,711 | 0.198 | 12.194 | 0 |
| 64 | dwarpal | 90,238 | 85,563 | 98,171 | 0.193 | 12.218 | 0 |
| 256 | baseline | 112,775 | 105,984 | 116,658 | 0.587 | 16.389 | 0 |
| 256 | dwarpal-base | 98,615 | 98,264 | 104,890 | 0.679 | 16.684 | 0 |
| 256 | dwarpal | 94,613 | 89,667 | 106,176 | 0.812 | 16.686 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | +9.3% |
| 64 | -3.0% |
| 256 | -4.1% |

```
date_utc: 2026-12-21T18:47:28Z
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
image_dwarpal-base: dwarpal:base sha256:cf3cbdb8d4c93c70c01acc4033d9962aeea47c31d64dd9e2e9fc65e48c773d25
image_dwarpal: dwarpal:bench sha256:bd2da5d7ba92e1cdba5a56d44d1875b2aae795fabf6a66a72187e9e23f46e12d
```
