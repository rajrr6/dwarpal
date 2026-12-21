| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 64,995 | 0.065 | 7.806 | 0 | n/a | n/a |
| 16 | dwarpal | 53,964 | 0.249 | 1.041 | 0 | 21.6 | 11.6 |
| 16 | nginx | 44,328 | 0.304 | 1.415 | 0 | 21.6 | 16.7 |
| 64 | baseline | 96,029 | 0.169 | 12.268 | 0 | n/a | n/a |
| 64 | dwarpal | 61,018 | 0.283 | 12.544 | 0 | 23.2 | 11.6 |
| 64 | nginx | 51,854 | 0.315 | 13.525 | 0 | 34.8 | 16.7 |
| 256 | baseline | 109,440 | 0.591 | 16.686 | 0 | n/a | n/a |
| 256 | dwarpal | 59,573 | 1.168 | 19.049 | 0 | 43.0 | 11.6 |
| 256 | nginx | 53,027 | 1.239 | 17.993 | 0 | 35.2 | 16.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T14:20:46Z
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
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
image_dwarpal: dwarpal:bench sha256:c5cf7c18f92a8266bf565ffa8ebb68892431133957927d11e9e906d08669310a
```
