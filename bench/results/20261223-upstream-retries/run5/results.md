| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 60,896 | 0.070 | 9.024 | 0 | n/a | n/a |
| 16 | dwarpal-base | 70,040 | 0.195 | 0.729 | 0 | 19.9 | 13.9 |
| 16 | dwarpal | 67,364 | 0.213 | 0.602 | 0 | 20.3 | 15.6 |
| 64 | baseline | 87,788 | 0.182 | 12.301 | 0 | n/a | n/a |
| 64 | dwarpal-base | 74,842 | 0.348 | 12.337 | 0 | 19.9 | 13.9 |
| 64 | dwarpal | 74,854 | 0.378 | 12.325 | 0 | 20.3 | 15.6 |
| 256 | baseline | 96,253 | 0.712 | 13.612 | 0 | n/a | n/a |
| 256 | dwarpal-base | 74,200 | 2.524 | 16.714 | 0 | 29.1 | 13.9 |
| 256 | dwarpal | 72,710 | 2.802 | 16.141 | 0 | 29.6 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T04:31:20Z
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
image_dwarpal-base: dwarpal:base sha256:f3c2347fd80eac8691413826c26e3be3edacb25c03c31e890e901c025398ba5d
image_dwarpal: dwarpal:retry sha256:a74cc0ce3fae0a5838ece9aaa6ae9459211f3b682f5f196bc281eae267215ec1
```
