| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 64,760 | 0.079 | 6.993 | 0 | n/a | n/a |
| 16 | dwarpal | 45,647 | 0.320 | 0.843 | 0 | 30.2 | 17.6 |
| 16 | nginx | 40,519 | 0.394 | 0.688 | 0 | 26.2 | 16.7 |
| 64 | baseline | 95,525 | 0.169 | 12.303 | 0 | n/a | n/a |
| 64 | dwarpal | 49,670 | 1.246 | 2.519 | 0 | 48.9 | 17.6 |
| 64 | nginx | 44,066 | 1.438 | 2.415 | 0 | 44.8 | 16.7 |
| 256 | baseline | 96,905 | 0.693 | 15.790 | 0 | n/a | n/a |
| 256 | dwarpal | 47,401 | 5.248 | 8.279 | 0 | 63.0 | 17.6 |
| 256 | nginx | 37,411 | 6.892 | 9.560 | 0 | 46.5 | 16.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T14:53:04Z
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
