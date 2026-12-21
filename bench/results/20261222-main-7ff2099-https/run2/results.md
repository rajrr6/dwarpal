| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 62,382 | 0.076 | 12.091 | 0 | n/a | n/a |
| 16 | dwarpal | 63,112 | 0.227 | 0.723 | 0 | 22.1 | 15.6 |
| 16 | nginx | 56,738 | 0.247 | 0.715 | 0 | 21.9 | 16.7 |
| 64 | baseline | 82,028 | 0.205 | 12.318 | 0 | n/a | n/a |
| 64 | dwarpal | 62,206 | 0.268 | 12.424 | 0 | 22.6 | 15.6 |
| 64 | nginx | 65,236 | 0.572 | 12.321 | 0 | 22.4 | 16.7 |
| 256 | baseline | 93,546 | 0.736 | 14.567 | 0 | n/a | n/a |
| 256 | dwarpal | 71,615 | 1.414 | 16.887 | 0 | 34.6 | 15.6 |
| 256 | nginx | 72,657 | 2.394 | 16.903 | 0 | 33.9 | 16.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T21:02:36Z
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
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
image_dwarpal: dwarpal:bench sha256:e9b7a649bd287db8426dae60ee538b60bbde34b82bbbae02eb44cf60fb02e4f3
```
