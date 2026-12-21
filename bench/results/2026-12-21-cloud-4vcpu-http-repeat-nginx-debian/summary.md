3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 66,419 | 55,735 | 68,189 | 0.059 | 7.086 | 0 |
| 16 | dwarpal | 67,298 | 65,361 | 77,138 | 0.195 | 0.765 | 0 |
| 16 | nginx | 73,477 | 73,012 | 74,671 | 0.183 | 0.714 | 0 |
| 64 | baseline | 92,878 | 88,341 | 94,496 | 0.173 | 12.291 | 0 |
| 64 | dwarpal | 81,782 | 81,080 | 89,194 | 0.264 | 12.242 | 0 |
| 64 | nginx | 85,774 | 83,083 | 87,450 | 0.325 | 11.178 | 0 |
| 256 | baseline | 106,304 | 106,236 | 106,840 | 0.603 | 16.629 | 0 |
| 256 | dwarpal | 94,141 | 94,058 | 98,186 | 0.744 | 16.830 | 0 |
| 256 | nginx | 88,390 | 80,395 | 95,969 | 1.203 | 16.807 | 0 |

| Connections | Dwarpal vs NGINX (medians) | Runs Dwarpal was ahead |
|---:|---:|---:|
| 16 | -8.4% | 1 of 3 |
| 64 | -4.7% | 1 of 3 |
| 256 | +6.5% | 2 of 3 |

```
date_utc: 2026-12-21T13:57:23Z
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
