| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 61,163 | 0.076 | 8.296 | 0 | n/a | n/a |
| 16 | dwarpal | 72,838 | 0.197 | 0.545 | 0 | 22.1 | 15.8 |
| 16 | nginx | 74,070 | 0.178 | 0.922 | 0 | 22.0 | 20.5 |
| 16 | kong | 35,270 | 0.397 | 1.342 | 0 | 310.9 | 185.3 |
| 64 | baseline | 90,157 | 0.194 | 12.310 | 0 | n/a | n/a |
| 64 | dwarpal | 86,315 | 0.314 | 12.277 | 0 | 22.1 | 15.8 |
| 64 | nginx | 79,827 | 0.281 | 12.321 | 0 | 22.5 | 20.5 |
| 64 | kong | 38,190 | 1.574 | 3.810 | 0 | 310.5 | 185.3 |
| 256 | baseline | 97,343 | 0.739 | 14.262 | 0 | n/a | n/a |
| 256 | dwarpal | 92,509 | 2.223 | 13.721 | 0 | 31.6 | 15.8 |
| 256 | nginx | 96,879 | 1.046 | 16.292 | 0 | 25.7 | 20.5 |
| 256 | kong | 37,001 | 6.632 | 14.702 | 0 | 314.1 | 185.3 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T20:44:51Z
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
