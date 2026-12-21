| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 62,910 | 0.078 | 8.087 | 0 | n/a | n/a |
| 16 | dwarpal | 38,704 | 0.353 | 1.472 | 0 | 24.3 | 15.9 |
| 16 | nginx | 36,092 | 0.399 | 1.770 | 0 | 21.7 | 16.7 |
| 64 | baseline | 74,793 | 0.202 | 12.412 | 0 | n/a | n/a |
| 64 | dwarpal | 44,533 | 1.137 | 9.312 | 0 | 25.8 | 15.9 |
| 64 | nginx | 37,111 | 0.524 | 14.006 | 0 | 22.4 | 16.7 |
| 256 | baseline | 88,766 | 0.694 | 14.868 | 0 | n/a | n/a |
| 256 | dwarpal | 39,222 | 4.563 | 20.922 | 0 | 49.9 | 15.9 |
| 256 | nginx | 39,432 | 3.606 | 21.246 | 0 | 33.6 | 16.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T21:13:07Z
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
scheme: h2
h2_parallel: 1
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
image_dwarpal: dwarpal:bench sha256:e9b7a649bd287db8426dae60ee538b60bbde34b82bbbae02eb44cf60fb02e4f3
```
