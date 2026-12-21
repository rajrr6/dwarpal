| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,545 | 0.056 | 6.073 | 0 | n/a | n/a |
| 16 | dwarpal | 47,766 | 0.284 | 1.168 | 0 | 20.2 | 11.5 |
| 16 | nginx | 45,748 | 0.282 | 1.687 | 0 | 22.5 | 16.8 |
| 64 | baseline | 96,255 | 0.169 | 12.272 | 0 | n/a | n/a |
| 64 | dwarpal | 54,057 | 0.678 | 12.483 | 0 | 33.0 | 11.5 |
| 64 | nginx | 52,335 | 0.395 | 12.653 | 0 | 35.1 | 16.8 |
| 256 | baseline | 110,479 | 0.588 | 16.626 | 0 | n/a | n/a |
| 256 | dwarpal | 49,247 | 3.229 | 17.783 | 0 | 43.6 | 11.5 |
| 256 | nginx | 53,258 | 1.834 | 19.132 | 0 | 35.4 | 16.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T14:18:03Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 4fa9a6b
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 15s
concurrency: 16 64 256
scheme: h2
h2_parallel: 1
image_dwarpal: dwarpal:bench sha256:c5cf7c18f92a8266bf565ffa8ebb68892431133957927d11e9e906d08669310a
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
```
