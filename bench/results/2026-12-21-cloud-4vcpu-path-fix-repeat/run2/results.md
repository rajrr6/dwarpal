| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 71,305 | 0.055 | 8.078 | 0 | n/a | n/a |
| 16 | dwarpal-base | 82,959 | 0.173 | 0.522 | 0 | 19.9 | 17.9 |
| 16 | dwarpal | 82,792 | 0.167 | 0.579 | 0 | 18.1 | 13.8 |
| 64 | baseline | 100,909 | 0.163 | 12.224 | 0 | n/a | n/a |
| 64 | dwarpal-base | 96,824 | 0.164 | 12.226 | 0 | 19.9 | 17.9 |
| 64 | dwarpal | 97,198 | 0.171 | 12.207 | 0 | 18.1 | 13.8 |
| 256 | baseline | 118,345 | 0.551 | 13.123 | 0 | n/a | n/a |
| 256 | dwarpal-base | 107,671 | 0.586 | 16.592 | 0 | 29.2 | 17.9 |
| 256 | dwarpal | 104,366 | 0.615 | 16.666 | 0 | 27.1 | 13.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T17:55:00Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 0640af2
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal: dwarpal:bench sha256:22939729e58596810270279709a7958133433744259c1b4bc6a8f43ea72c04c0
image_dwarpal-base: dwarpal:base sha256:626ba51e90ae154ace4d97098400a922b1e3e3b56bd0799d341a562b6ba0c45b
```
