5 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 61,715 | 60,785 | 65,244 | 0.068 | 9.024 | 0 |
| 16 | dwarpal-base | 68,512 | 66,412 | 70,998 | 0.195 | 0.855 | 0 |
| 16 | dwarpal | 67,627 | 67,307 | 71,966 | 0.192 | 1.002 | 0 |
| 64 | baseline | 82,283 | 78,525 | 88,243 | 0.197 | 12.325 | 0 |
| 64 | dwarpal-base | 81,207 | 67,470 | 85,065 | 0.319 | 12.251 | 0 |
| 64 | dwarpal | 80,428 | 74,228 | 87,687 | 0.326 | 12.299 | 0 |
| 256 | baseline | 95,553 | 85,564 | 105,265 | 0.712 | 14.697 | 0 |
| 256 | dwarpal-base | 77,162 | 74,200 | 84,145 | 2.573 | 15.157 | 0 |
| 256 | dwarpal | 77,137 | 72,710 | 81,403 | 2.717 | 14.240 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | -1.3% |
| 64 | -1.0% |
| 256 | -0.0% |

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
