| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 71,124 | 0.055 | 7.625 | 0 | n/a | n/a |
| 16 | dwarpal-base | 79,073 | 0.177 | 0.579 | 0 | 21.3 | 15.8 |
| 16 | dwarpal | 87,116 | 0.162 | 0.480 | 0 | 20.1 | 15.6 |
| 64 | baseline | 101,317 | 0.161 | 12.224 | 0 | n/a | n/a |
| 64 | dwarpal-base | 93,781 | 0.168 | 12.229 | 0 | 21.3 | 15.8 |
| 64 | dwarpal | 93,624 | 0.179 | 12.213 | 0 | 20.1 | 15.6 |
| 256 | baseline | 120,678 | 0.544 | 13.120 | 0 | n/a | n/a |
| 256 | dwarpal-base | 106,655 | 0.592 | 16.563 | 0 | 31.1 | 15.8 |
| 256 | dwarpal | 103,614 | 0.610 | 16.617 | 0 | 29.1 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T17:58:30Z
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
image_dwarpal-base: dwarpal:base sha256:626ba51e90ae154ace4d97098400a922b1e3e3b56bd0799d341a562b6ba0c45b
image_dwarpal: dwarpal:bench sha256:22939729e58596810270279709a7958133433744259c1b4bc6a8f43ea72c04c0
```
