3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 71,124 | 70,539 | 71,305 | 0.055 | 8.059 | 0 |
| 16 | dwarpal-base | 79,073 | 71,142 | 82,959 | 0.177 | 0.579 | 0 |
| 16 | dwarpal | 82,792 | 80,192 | 87,116 | 0.167 | 0.579 | 0 |
| 64 | baseline | 100,909 | 99,111 | 101,317 | 0.163 | 12.224 | 0 |
| 64 | dwarpal-base | 93,781 | 82,802 | 96,824 | 0.168 | 12.229 | 0 |
| 64 | dwarpal | 93,624 | 93,437 | 97,198 | 0.175 | 12.213 | 0 |
| 256 | baseline | 118,345 | 116,065 | 120,678 | 0.551 | 13.123 | 0 |
| 256 | dwarpal-base | 106,655 | 103,018 | 107,671 | 0.592 | 16.592 | 0 |
| 256 | dwarpal | 104,366 | 103,614 | 107,412 | 0.610 | 16.617 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | +4.7% |
| 64 | -0.2% |
| 256 | -2.1% |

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
