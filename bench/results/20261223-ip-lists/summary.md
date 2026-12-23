5 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 54,537 | 47,599 | 62,855 | 0.081 | 10.286 | 0 |
| 16 | dwarpal-base | 60,479 | 57,711 | 68,511 | 0.218 | 0.994 | 0 |
| 16 | dwarpal | 62,016 | 60,796 | 74,662 | 0.211 | 0.758 | 0 |
| 64 | baseline | 75,902 | 69,019 | 79,903 | 0.227 | 12.373 | 0 |
| 64 | dwarpal-base | 71,312 | 63,831 | 73,562 | 0.350 | 12.375 | 0 |
| 64 | dwarpal | 73,916 | 65,782 | 79,519 | 0.372 | 12.365 | 0 |
| 256 | baseline | 81,637 | 78,795 | 98,057 | 0.799 | 16.673 | 0 |
| 256 | dwarpal-base | 69,562 | 60,750 | 74,671 | 2.986 | 16.510 | 0 |
| 256 | dwarpal | 71,700 | 51,467 | 76,545 | 3.080 | 14.245 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | +2.5% |
| 64 | +3.7% |
| 256 | +3.1% |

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
