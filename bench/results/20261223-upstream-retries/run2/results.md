| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 62,458 | 0.068 | 8.410 | 0 | n/a | n/a |
| 16 | dwarpal-base | 66,412 | 0.203 | 0.906 | 0 | 20.3 | 15.8 |
| 16 | dwarpal | 68,997 | 0.190 | 1.002 | 0 | 21.8 | 15.8 |
| 64 | baseline | 82,283 | 0.203 | 12.337 | 0 | n/a | n/a |
| 64 | dwarpal-base | 81,207 | 0.334 | 12.251 | 0 | 20.3 | 15.8 |
| 64 | dwarpal | 80,428 | 0.326 | 12.278 | 0 | 21.8 | 15.8 |
| 256 | baseline | 94,695 | 0.726 | 14.697 | 0 | n/a | n/a |
| 256 | dwarpal-base | 76,466 | 2.573 | 14.848 | 0 | 29.3 | 15.8 |
| 256 | dwarpal | 77,137 | 2.960 | 13.679 | 0 | 31.1 | 15.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T04:20:47Z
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
