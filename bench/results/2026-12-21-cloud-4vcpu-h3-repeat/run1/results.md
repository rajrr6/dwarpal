| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,166 | 0.056 | 6.599 | 0 | n/a | n/a |
| 16 | dwarpal | 54,181 | 0.267 | 0.744 | 0 | 30.8 | 15.7 |
| 16 | nginx | 45,413 | 0.320 | 0.850 | 0 | 26.9 | 16.8 |
| 64 | baseline | 97,470 | 0.167 | 12.272 | 0 | n/a | n/a |
| 64 | dwarpal | 56,216 | 1.072 | 2.761 | 0 | 47.4 | 15.7 |
| 64 | nginx | 47,216 | 1.250 | 3.163 | 0 | 46.1 | 16.8 |
| 256 | baseline | 111,212 | 0.587 | 16.564 | 0 | n/a | n/a |
| 256 | dwarpal | 46,829 | 5.261 | 10.336 | 0 | 66.2 | 15.7 |
| 256 | nginx | 38,856 | 5.977 | 13.435 | 0 | 47.6 | 16.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T14:47:23Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 81069a9
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 15s
concurrency: 16 64 256
scheme: h3
h3_client: bench/h3load (no GREASE frames)
image_dwarpal: dwarpal:bench sha256:8a61317ca61b8df38a8f66cd5c9248c2976a2a06f1669797224283a3c15679d4
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
```
