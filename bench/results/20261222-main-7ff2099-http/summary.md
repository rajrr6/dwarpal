3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 64,836 | 61,163 | 67,078 | 0.075 | 8.071 | 0 |
| 16 | dwarpal | 72,838 | 65,838 | 73,659 | 0.197 | 0.724 | 0 |
| 16 | nginx | 68,622 | 63,717 | 74,070 | 0.204 | 0.922 | 0 |
| 16 | kong | 34,664 | 27,596 | 35,270 | 0.422 | 1.342 | 0 |
| 64 | baseline | 90,479 | 90,157 | 91,795 | 0.183 | 12.310 | 0 |
| 64 | dwarpal | 80,553 | 75,458 | 86,315 | 0.314 | 12.313 | 0 |
| 64 | nginx | 79,827 | 78,470 | 80,251 | 0.330 | 12.292 | 0 |
| 64 | kong | 34,790 | 33,899 | 38,190 | 1.678 | 4.086 | 0 |
| 256 | baseline | 110,924 | 97,343 | 111,722 | 0.594 | 14.262 | 0 |
| 256 | dwarpal | 87,884 | 86,012 | 92,509 | 2.223 | 13.721 | 0 |
| 256 | nginx | 81,078 | 79,704 | 96,879 | 1.046 | 16.627 | 0 |
| 256 | kong | 37,001 | 34,901 | 39,602 | 6.632 | 14.702 | 0 |

| Connections | Dwarpal vs NGINX (medians) | Runs Dwarpal was ahead |
|---:|---:|---:|
| 16 | +6.1% | 1 of 3 |
| 64 | +0.9% | 2 of 3 |
| 256 | +8.4% | 2 of 3 |

```
date_utc: 2026-12-21T20:44:51Z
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
scheme: http
image_dwarpal: dwarpal:bench sha256:e9b7a649bd287db8426dae60ee538b60bbde34b82bbbae02eb44cf60fb02e4f3
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
image_kong: kong/kong:3.9.1 sha256:6addf50e6bd8d578314cb9ce4f2d2d1e3781d2edecef59f707e00c6e05d384f5
```
