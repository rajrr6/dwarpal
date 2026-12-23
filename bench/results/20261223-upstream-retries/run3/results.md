| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 61,715 | 0.062 | 9.445 | 0 | n/a | n/a |
| 16 | dwarpal-base | 68,512 | 0.184 | 1.279 | 0 | 23.4 | 17.6 |
| 16 | dwarpal | 71,966 | 0.194 | 0.661 | 0 | 20.3 | 15.8 |
| 64 | baseline | 88,243 | 0.194 | 12.308 | 0 | n/a | n/a |
| 64 | dwarpal-base | 85,065 | 0.303 | 12.251 | 0 | 23.4 | 17.6 |
| 64 | dwarpal | 85,559 | 0.229 | 12.299 | 0 | 20.3 | 15.8 |
| 256 | baseline | 105,265 | 0.633 | 15.129 | 0 | n/a | n/a |
| 256 | dwarpal-base | 84,145 | 2.618 | 13.897 | 0 | 35.4 | 17.6 |
| 256 | dwarpal | 81,403 | 2.514 | 13.788 | 0 | 29.3 | 15.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T04:24:17Z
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
