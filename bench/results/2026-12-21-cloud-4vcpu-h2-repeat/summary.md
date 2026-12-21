3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,336 | 64,995 | 70,545 | 0.056 | 6.493 | 0 |
| 16 | dwarpal | 51,509 | 47,766 | 53,964 | 0.261 | 1.125 | 0 |
| 16 | nginx | 45,748 | 44,328 | 50,203 | 0.282 | 1.415 | 0 |
| 64 | baseline | 96,255 | 96,029 | 97,903 | 0.169 | 12.268 | 0 |
| 64 | dwarpal | 61,018 | 54,057 | 62,418 | 0.374 | 12.483 | 0 |
| 64 | nginx | 52,335 | 51,854 | 55,144 | 0.315 | 13.270 | 0 |
| 256 | baseline | 110,479 | 109,440 | 110,817 | 0.590 | 16.626 | 0 |
| 256 | dwarpal | 59,573 | 49,247 | 61,417 | 1.168 | 18.866 | 0 |
| 256 | nginx | 53,258 | 53,027 | 55,545 | 1.277 | 19.132 | 0 |

| Connections | Dwarpal vs NGINX (medians) | Runs Dwarpal was ahead |
|---:|---:|---:|
| 16 | +12.6% | 3 of 3 |
| 64 | +16.6% | 3 of 3 |
| 256 | +11.9% | 2 of 3 |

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
