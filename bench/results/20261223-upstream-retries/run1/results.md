| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 65,244 | 0.066 | 8.105 | 0 | n/a | n/a |
| 16 | dwarpal-base | 68,044 | 0.198 | 0.855 | 0 | 21.6 | 15.9 |
| 16 | dwarpal | 67,627 | 0.192 | 1.052 | 0 | 20.4 | 15.6 |
| 64 | baseline | 78,525 | 0.219 | 12.357 | 0 | n/a | n/a |
| 64 | dwarpal-base | 67,470 | 0.310 | 12.397 | 0 | 21.6 | 15.9 |
| 64 | dwarpal | 74,228 | 0.358 | 12.321 | 0 | 20.4 | 15.6 |
| 256 | baseline | 85,564 | 0.761 | 16.560 | 0 | n/a | n/a |
| 256 | dwarpal-base | 77,162 | 2.504 | 16.472 | 0 | 31.4 | 15.9 |
| 256 | dwarpal | 74,857 | 2.538 | 16.748 | 0 | 29.4 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T04:17:11Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v5705
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 41b2594
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:base sha256:f3c2347fd80eac8691413826c26e3be3edacb25c03c31e890e901c025398ba5d
image_dwarpal: dwarpal:retry sha256:a74cc0ce3fae0a5838ece9aaa6ae9459211f3b682f5f196bc281eae267215ec1
```
