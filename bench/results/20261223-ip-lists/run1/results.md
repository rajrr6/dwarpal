| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 62,855 | 0.079 | 6.839 | 0 | n/a | n/a |
| 16 | dwarpal-base | 68,511 | 0.201 | 0.722 | 0 | 20.3 | 15.6 |
| 16 | dwarpal | 62,016 | 0.219 | 0.782 | 0 | 19.9 | 15.9 |
| 64 | baseline | 75,902 | 0.227 | 12.358 | 0 | n/a | n/a |
| 64 | dwarpal-base | 73,562 | 0.306 | 12.363 | 0 | 20.3 | 15.6 |
| 64 | dwarpal | 73,916 | 0.382 | 12.365 | 0 | 29.3 | 15.9 |
| 256 | baseline | 85,182 | 0.811 | 13.712 | 0 | n/a | n/a |
| 256 | dwarpal-base | 73,341 | 2.696 | 16.510 | 0 | 31.3 | 15.6 |
| 256 | dwarpal | 71,700 | 3.118 | 14.095 | 0 | 29.3 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T04:42:04Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v5705
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 8793f56
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:base sha256:53c1d059492e38a510eb443eb2e7179a52acd12d249fb81f9cc232ebdd0d53de
image_dwarpal: dwarpal:iplists sha256:2335328a42e0e4f64eb6e8b08c58fea480a0ca5b653f9aa5f2f252873ca37362
```
