| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,336 | 0.056 | 6.493 | 0 | n/a | n/a |
| 16 | dwarpal | 51,509 | 0.261 | 1.125 | 0 | 20.2 | 11.6 |
| 16 | nginx | 50,203 | 0.272 | 1.352 | 0 | 21.9 | 16.8 |
| 64 | baseline | 97,903 | 0.166 | 12.255 | 0 | n/a | n/a |
| 64 | dwarpal | 62,418 | 0.374 | 12.286 | 0 | 21.8 | 11.6 |
| 64 | nginx | 55,144 | 0.290 | 13.270 | 0 | 22.9 | 16.8 |
| 256 | baseline | 110,817 | 0.590 | 16.600 | 0 | n/a | n/a |
| 256 | dwarpal | 61,417 | 1.148 | 18.866 | 0 | 42.2 | 11.6 |
| 256 | nginx | 55,545 | 1.277 | 19.436 | 0 | 35.3 | 16.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T14:23:30Z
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
