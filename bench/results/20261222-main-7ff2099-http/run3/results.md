| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 64,836 | 0.075 | 8.071 | 0 | n/a | n/a |
| 16 | dwarpal | 73,659 | 0.184 | 0.724 | 0 | 22.0 | 15.7 |
| 16 | nginx | 63,717 | 0.204 | 1.110 | 0 | 18.2 | 16.7 |
| 16 | kong | 27,596 | 0.575 | 1.666 | 0 | 298.6 | 174.0 |
| 64 | baseline | 91,795 | 0.179 | 12.295 | 0 | n/a | n/a |
| 64 | dwarpal | 80,553 | 0.324 | 12.313 | 0 | 22.0 | 15.7 |
| 64 | nginx | 78,470 | 0.330 | 12.292 | 0 | 21.4 | 16.7 |
| 64 | kong | 33,899 | 1.678 | 5.046 | 0 | 298.9 | 174.0 |
| 256 | baseline | 111,722 | 0.594 | 14.499 | 0 | n/a | n/a |
| 256 | dwarpal | 86,012 | 1.978 | 16.650 | 0 | 31.4 | 15.7 |
| 256 | nginx | 79,704 | 1.174 | 16.961 | 0 | 21.6 | 16.7 |
| 256 | kong | 34,901 | 7.148 | 15.278 | 0 | 301.0 | 174.0 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T20:54:20Z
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
