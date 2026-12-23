| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 57,764 | 0.079 | 10.286 | 0 | n/a | n/a |
| 16 | dwarpal-base | 57,711 | 0.218 | 1.309 | 0 | 21.6 | 15.6 |
| 16 | dwarpal | 61,212 | 0.211 | 1.100 | 0 | 20.1 | 15.6 |
| 64 | baseline | 69,019 | 0.243 | 12.387 | 0 | n/a | n/a |
| 64 | dwarpal-base | 63,831 | 0.350 | 12.453 | 0 | 21.6 | 15.6 |
| 64 | dwarpal | 65,782 | 0.372 | 12.394 | 0 | 29.4 | 15.6 |
| 256 | baseline | 98,057 | 0.657 | 16.412 | 0 | n/a | n/a |
| 256 | dwarpal-base | 60,750 | 3.011 | 16.784 | 0 | 31.1 | 15.6 |
| 256 | dwarpal | 51,467 | 3.594 | 19.456 | 0 | 29.4 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T04:52:38Z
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
image_dwarpal: dwarpal:iplists sha256:2335328a42e0e4f64eb6e8b08c58fea480a0ca5b653f9aa5f2f252873ca37362
image_dwarpal-base: dwarpal:base sha256:53c1d059492e38a510eb443eb2e7179a52acd12d249fb81f9cc232ebdd0d53de
```
