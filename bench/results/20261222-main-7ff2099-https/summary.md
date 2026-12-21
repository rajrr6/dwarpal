3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 62,382 | 60,123 | 69,686 | 0.073 | 9.292 | 0 |
| 16 | dwarpal | 59,463 | 55,973 | 63,112 | 0.237 | 0.870 | 0 |
| 16 | nginx | 56,738 | 53,531 | 64,248 | 0.247 | 0.706 | 0 |
| 64 | baseline | 84,651 | 82,028 | 89,007 | 0.205 | 12.318 | 0 |
| 64 | dwarpal | 67,746 | 62,206 | 73,352 | 0.285 | 12.406 | 0 |
| 64 | nginx | 65,236 | 60,259 | 68,927 | 0.704 | 10.299 | 0 |
| 256 | baseline | 93,546 | 86,602 | 104,693 | 0.771 | 13.643 | 0 |
| 256 | dwarpal | 67,913 | 61,914 | 71,615 | 1.147 | 17.033 | 0 |
| 256 | nginx | 72,657 | 63,422 | 73,910 | 2.166 | 17.007 | 0 |

| Connections | Dwarpal vs NGINX (medians) | Runs Dwarpal was ahead |
|---:|---:|---:|
| 16 | +4.8% | 2 of 3 |
| 64 | +3.8% | 2 of 3 |
| 256 | -6.5% | 0 of 3 |

```
date_utc: 2026-12-21T20:59:04Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 7ff2099
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: https
image_dwarpal: dwarpal:bench sha256:e9b7a649bd287db8426dae60ee538b60bbde34b82bbbae02eb44cf60fb02e4f3
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
```
