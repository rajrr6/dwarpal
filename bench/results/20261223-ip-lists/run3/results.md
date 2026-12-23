| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 54,537 | 0.081 | 10.000 | 0 | n/a | n/a |
| 16 | dwarpal-base | 60,313 | 0.221 | 0.994 | 0 | 22.1 | 17.6 |
| 16 | dwarpal | 67,493 | 0.204 | 0.758 | 0 | 21.6 | 15.9 |
| 64 | baseline | 78,669 | 0.214 | 12.373 | 0 | n/a | n/a |
| 64 | dwarpal-base | 72,292 | 0.534 | 12.361 | 0 | 22.1 | 17.6 |
| 64 | dwarpal | 75,955 | 0.369 | 12.338 | 0 | 21.6 | 15.9 |
| 256 | baseline | 80,080 | 0.767 | 16.680 | 0 | n/a | n/a |
| 256 | dwarpal-base | 69,562 | 2.992 | 14.931 | 0 | 32.9 | 17.6 |
| 256 | dwarpal | 73,560 | 3.080 | 14.245 | 0 | 33.1 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T04:49:06Z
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
