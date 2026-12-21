| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 61,749 | 0.076 | 8.146 | 0 | n/a | n/a |
| 16 | dwarpal | 43,947 | 0.332 | 0.803 | 0 | 28.9 | 13.6 |
| 16 | nginx | 45,131 | 0.333 | 0.790 | 0 | 27.1 | 16.7 |
| 64 | baseline | 92,663 | 0.173 | 12.305 | 0 | n/a | n/a |
| 64 | dwarpal | 47,672 | 1.279 | 2.887 | 0 | 49.6 | 13.6 |
| 64 | nginx | 39,832 | 1.580 | 3.010 | 0 | 44.4 | 16.7 |
| 256 | baseline | 111,910 | 0.586 | 16.557 | 0 | n/a | n/a |
| 256 | dwarpal | 43,037 | 5.561 | 11.129 | 0 | 63.4 | 13.6 |
| 256 | nginx | 35,455 | 7.186 | 9.934 | 0 | 48.8 | 16.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T14:50:14Z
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
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
image_dwarpal: dwarpal:bench sha256:8a61317ca61b8df38a8f66cd5c9248c2976a2a06f1669797224283a3c15679d4
```
