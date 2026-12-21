| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 66,419 | 0.057 | 7.086 | 0 | n/a | n/a |
| 16 | dwarpal | 65,361 | 0.217 | 0.704 | 0 | 16.6 | 11.4 |
| 16 | nginx | 73,012 | 0.186 | 0.714 | 0 | 18.1 | 16.7 |
| 64 | baseline | 92,878 | 0.173 | 12.275 | 0 | n/a | n/a |
| 64 | dwarpal | 81,080 | 0.264 | 12.242 | 0 | 26.6 | 11.4 |
| 64 | nginx | 83,083 | 0.417 | 9.979 | 0 | 21.2 | 16.7 |
| 256 | baseline | 106,840 | 0.603 | 16.629 | 0 | n/a | n/a |
| 256 | dwarpal | 94,058 | 0.821 | 16.830 | 0 | 26.6 | 11.4 |
| 256 | nginx | 80,395 | 1.292 | 16.979 | 0 | 21.7 | 16.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T14:00:07Z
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
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
image_dwarpal: dwarpal:bench sha256:62e34ba05984f86bae72633f031b20dd1b7a3317115093f530cf489a41caa51c
```
