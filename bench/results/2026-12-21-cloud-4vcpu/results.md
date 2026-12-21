| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 66,629 | 0.060 | 6.849 | 0 | n/a | n/a |
| 16 | dwarpal | 27,680 | 0.536 | 1.292 | 0 | 20.8 | 11.6 |
| 16 | nginx | 64,763 | 0.220 | 0.670 | 0 | 17.5 | 16.4 |
| 16 | kong | 31,657 | 0.418 | 1.902 | 0 | 314.1 | 189.1 |
| 64 | baseline | 91,671 | 0.178 | 12.360 | 0 | n/a | n/a |
| 64 | dwarpal | 34,385 | 1.792 | 3.966 | 0 | 29.4 | 11.6 |
| 64 | nginx | 96,613 | 0.574 | 2.368 | 0 | 17.7 | 16.4 |
| 64 | kong | 39,592 | 1.450 | 4.497 | 0 | 314.0 | 189.1 |
| 256 | baseline | 88,071 | 0.734 | 16.764 | 0 | n/a | n/a |
| 256 | dwarpal | 30,556 | 7.931 | 17.807 | 0 | 66.7 | 11.6 |
| 256 | nginx | 93,555 | 2.403 | 12.927 | 0 | 21.0 | 16.4 |
| 256 | kong | 34,986 | 6.451 | 20.027 | 0 | 316.1 | 189.1 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T09:34:10Z
cpu: Intel(R) Xeon(R) Processor @ 2.30GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: d70a80a
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
image_dwarpal: dwarpal:bench sha256:296e2bc31781eff8f6ac0fda3447f134c91e8155003292e572c389941a97a31b
image_nginx: nginx:1.29.8-alpine sha256:5616878291a2eed594aee8db4dade5878cf7edcb475e59193904b198d9b830de
image_kong: kong/kong:3.9.1 sha256:6addf50e6bd8d578314cb9ce4f2d2d1e3781d2edecef59f707e00c6e05d384f5
```
