| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,215 | 0.056 | 6.384 | 0 | n/a | n/a |
| 16 | dwarpal | 31,323 | 0.485 | 1.074 | 0 | 20.6 | 11.4 |
| 16 | nginx | 67,083 | 0.210 | 0.694 | 0 | 17.7 | 16.6 |
| 16 | kong | 35,650 | 0.388 | 1.439 | 0 | 315.2 | 189.8 |
| 16 | dwarpal-core | 68,498 | 0.194 | 0.955 | 0 | 13.2 | 9.2 |
| 64 | baseline | 95,505 | 0.169 | 12.287 | 0 | n/a | n/a |
| 64 | dwarpal | 34,469 | 1.804 | 3.426 | 0 | 25.8 | 11.4 |
| 64 | nginx | 85,787 | 0.686 | 2.305 | 0 | 18.4 | 16.6 |
| 64 | kong | 38,029 | 1.544 | 3.813 | 0 | 315.4 | 189.8 |
| 64 | dwarpal-core | 85,251 | 0.203 | 12.298 | 0 | 13.2 | 9.2 |
| 256 | baseline | 112,237 | 0.580 | 16.570 | 0 | n/a | n/a |
| 256 | dwarpal | 39,301 | 6.361 | 12.705 | 0 | 62.6 | 11.4 |
| 256 | nginx | 88,180 | 2.506 | 12.918 | 0 | 21.9 | 16.6 |
| 256 | kong | 31,714 | 7.674 | 17.500 | 0 | 317.0 | 189.8 |
| 256 | dwarpal-core | 90,888 | 0.879 | 16.757 | 0 | 22.6 | 9.2 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T12:05:23Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 43328fa
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
image_dwarpal-core: dwarpal:bench sha256:fb842128e9f57ff68b757f9e10a9903b8a0bdc9e11b19d0363e448dcee46d99f
image_nginx: nginx:1.29.8-alpine sha256:5616878291a2eed594aee8db4dade5878cf7edcb475e59193904b198d9b830de
image_dwarpal: dwarpal:bench sha256:fb842128e9f57ff68b757f9e10a9903b8a0bdc9e11b19d0363e448dcee46d99f
image_kong: kong/kong:3.9.1 sha256:6addf50e6bd8d578314cb9ce4f2d2d1e3781d2edecef59f707e00c6e05d384f5
```
