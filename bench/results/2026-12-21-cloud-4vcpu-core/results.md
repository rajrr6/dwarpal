| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,777 | 0.056 | 7.558 | 0 | n/a | n/a |
| 16 | dwarpal | 76,233 | 0.175 | 0.787 | 0 | 15.2 | 11.4 |
| 16 | nginx | 68,782 | 0.205 | 0.720 | 0 | 17.5 | 16.4 |
| 16 | kong | 34,932 | 0.402 | 1.425 | 0 | 316.1 | 189.4 |
| 16 | dwarpal-pingora | 33,366 | 0.450 | 1.151 | 0 | 22.8 | 11.4 |
| 64 | baseline | 97,437 | 0.167 | 12.253 | 0 | n/a | n/a |
| 64 | dwarpal | 88,073 | 0.200 | 12.168 | 0 | 15.2 | 11.4 |
| 64 | nginx | 93,429 | 0.592 | 2.357 | 0 | 19.8 | 16.4 |
| 64 | kong | 40,429 | 1.458 | 3.906 | 0 | 316.1 | 189.4 |
| 64 | dwarpal-pingora | 33,549 | 1.829 | 3.926 | 0 | 28.1 | 11.4 |
| 256 | baseline | 109,502 | 0.591 | 16.640 | 0 | n/a | n/a |
| 256 | dwarpal | 93,531 | 0.794 | 16.871 | 0 | 25.4 | 11.4 |
| 256 | nginx | 97,358 | 2.258 | 10.260 | 0 | 20.7 | 16.4 |
| 256 | kong | 40,030 | 6.031 | 13.577 | 0 | 318.1 | 189.4 |
| 256 | dwarpal-pingora | 34,497 | 7.129 | 15.369 | 0 | 64.3 | 11.4 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T12:34:40Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: e90a629
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
image_dwarpal: dwarpal:bench sha256:15ef8af0c661cb98b21ca1990a3e6a8bcfb7c267c5b9d28a7a937fe068418951
image_nginx: nginx:1.29.8-alpine sha256:5616878291a2eed594aee8db4dade5878cf7edcb475e59193904b198d9b830de
image_dwarpal-pingora: dwarpal:bench sha256:15ef8af0c661cb98b21ca1990a3e6a8bcfb7c267c5b9d28a7a937fe068418951
image_kong: kong/kong:3.9.1 sha256:6addf50e6bd8d578314cb9ce4f2d2d1e3781d2edecef59f707e00c6e05d384f5
```
