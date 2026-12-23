| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 53,603 | 0.082 | 12.112 | 0 | n/a | n/a |
| 16 | dwarpal-base | 64,762 | 0.193 | 1.452 | 0 | 21.4 | 15.6 |
| 16 | dwarpal | 74,662 | 0.188 | 0.565 | 0 | 21.9 | 15.9 |
| 64 | baseline | 79,903 | 0.195 | 12.343 | 0 | n/a | n/a |
| 64 | dwarpal-base | 71,312 | 0.338 | 12.379 | 0 | 21.4 | 15.6 |
| 64 | dwarpal | 79,519 | 0.324 | 12.290 | 0 | 21.9 | 15.9 |
| 256 | baseline | 78,795 | 0.929 | 16.673 | 0 | n/a | n/a |
| 256 | dwarpal-base | 74,671 | 2.904 | 13.706 | 0 | 31.1 | 15.6 |
| 256 | dwarpal | 76,545 | 3.038 | 13.417 | 0 | 31.6 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T04:45:35Z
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
