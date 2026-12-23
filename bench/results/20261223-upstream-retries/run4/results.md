| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 60,785 | 0.083 | 10.210 | 0 | n/a | n/a |
| 16 | dwarpal-base | 70,998 | 0.195 | 0.735 | 0 | 21.6 | 15.6 |
| 16 | dwarpal | 67,307 | 0.192 | 1.161 | 0 | 21.6 | 15.8 |
| 64 | baseline | 78,545 | 0.197 | 12.325 | 0 | n/a | n/a |
| 64 | dwarpal-base | 82,851 | 0.319 | 12.222 | 0 | 21.6 | 15.6 |
| 64 | dwarpal | 87,687 | 0.248 | 12.228 | 0 | 21.6 | 15.8 |
| 256 | baseline | 95,553 | 0.708 | 13.366 | 0 | n/a | n/a |
| 256 | dwarpal-base | 79,241 | 2.659 | 15.157 | 0 | 31.1 | 15.6 |
| 256 | dwarpal | 78,840 | 2.717 | 14.240 | 0 | 33.1 | 15.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T04:27:49Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v5705
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 1432cd8
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal: dwarpal:retry sha256:a74cc0ce3fae0a5838ece9aaa6ae9459211f3b682f5f196bc281eae267215ec1
image_dwarpal-base: dwarpal:base sha256:f3c2347fd80eac8691413826c26e3be3edacb25c03c31e890e901c025398ba5d
```
