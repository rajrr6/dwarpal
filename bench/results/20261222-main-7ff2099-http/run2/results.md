| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 67,078 | 0.073 | 6.833 | 0 | n/a | n/a |
| 16 | dwarpal | 65,838 | 0.205 | 0.838 | 0 | 20.1 | 15.9 |
| 16 | nginx | 68,622 | 0.206 | 0.698 | 0 | 21.1 | 19.4 |
| 16 | kong | 34,664 | 0.422 | 1.208 | 0 | 302.1 | 176.8 |
| 64 | baseline | 90,479 | 0.183 | 12.312 | 0 | n/a | n/a |
| 64 | dwarpal | 75,458 | 0.260 | 12.341 | 0 | 31.1 | 15.9 |
| 64 | nginx | 80,251 | 0.338 | 12.271 | 0 | 21.4 | 19.4 |
| 64 | kong | 34,790 | 1.774 | 4.086 | 0 | 302.3 | 176.8 |
| 256 | baseline | 110,924 | 0.593 | 13.716 | 0 | n/a | n/a |
| 256 | dwarpal | 87,884 | 2.442 | 13.507 | 0 | 31.1 | 15.9 |
| 256 | nginx | 81,078 | 0.839 | 16.627 | 0 | 24.6 | 19.4 |
| 256 | kong | 39,602 | 6.028 | 13.666 | 0 | 304.0 | 176.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T20:49:35Z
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
image_kong: kong/kong:3.9.1 sha256:6addf50e6bd8d578314cb9ce4f2d2d1e3781d2edecef59f707e00c6e05d384f5
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
image_dwarpal: dwarpal:bench sha256:e9b7a649bd287db8426dae60ee538b60bbde34b82bbbae02eb44cf60fb02e4f3
```
