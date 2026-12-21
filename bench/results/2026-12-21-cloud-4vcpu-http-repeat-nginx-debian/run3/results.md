| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 68,189 | 0.059 | 6.300 | 0 | n/a | n/a |
| 16 | dwarpal | 77,138 | 0.177 | 0.765 | 0 | 15.9 | 11.4 |
| 16 | nginx | 73,477 | 0.180 | 0.859 | 0 | 18.0 | 16.7 |
| 64 | baseline | 94,496 | 0.171 | 12.291 | 0 | n/a | n/a |
| 64 | dwarpal | 89,194 | 0.184 | 12.226 | 0 | 26.9 | 11.4 |
| 64 | nginx | 87,450 | 0.224 | 12.176 | 0 | 21.1 | 16.7 |
| 256 | baseline | 106,236 | 0.603 | 16.643 | 0 | n/a | n/a |
| 256 | dwarpal | 98,186 | 0.685 | 16.757 | 0 | 26.9 | 11.4 |
| 256 | nginx | 88,390 | 1.146 | 16.807 | 0 | 21.5 | 16.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T14:02:52Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: a9a83c7
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 15s
concurrency: 16 64 256
scheme: http
image_dwarpal: dwarpal:bench sha256:62e34ba05984f86bae72633f031b20dd1b7a3317115093f530cf489a41caa51c
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
```
