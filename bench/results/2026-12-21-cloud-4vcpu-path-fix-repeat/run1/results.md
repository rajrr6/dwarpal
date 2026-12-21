| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,539 | 0.055 | 8.059 | 0 | n/a | n/a |
| 16 | dwarpal-base | 71,142 | 0.183 | 1.001 | 0 | 19.2 | 13.7 |
| 16 | dwarpal | 80,192 | 0.174 | 0.632 | 0 | 22.4 | 17.6 |
| 64 | baseline | 99,111 | 0.165 | 12.236 | 0 | n/a | n/a |
| 64 | dwarpal-base | 82,802 | 0.257 | 12.297 | 0 | 19.2 | 13.7 |
| 64 | dwarpal | 93,437 | 0.175 | 12.231 | 0 | 22.4 | 17.6 |
| 256 | baseline | 116,065 | 0.567 | 16.425 | 0 | n/a | n/a |
| 256 | dwarpal-base | 103,018 | 0.644 | 16.669 | 0 | 31.2 | 13.7 |
| 256 | dwarpal | 107,412 | 0.588 | 16.608 | 0 | 31.3 | 17.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T17:51:30Z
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
