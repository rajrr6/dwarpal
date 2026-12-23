| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 47,599 | 0.085 | 12.119 | 0 | n/a | n/a |
| 16 | dwarpal-base | 60,479 | 0.222 | 0.941 | 0 | 21.4 | 15.6 |
| 16 | dwarpal | 60,796 | 0.232 | 0.712 | 0 | 18.3 | 13.8 |
| 64 | baseline | 69,401 | 0.230 | 12.419 | 0 | n/a | n/a |
| 64 | dwarpal-base | 68,185 | 0.488 | 12.375 | 0 | 21.4 | 15.6 |
| 64 | dwarpal | 66,722 | 0.383 | 12.378 | 0 | 18.3 | 13.8 |
| 256 | baseline | 81,637 | 0.799 | 16.688 | 0 | n/a | n/a |
| 256 | dwarpal-base | 63,810 | 2.986 | 17.366 | 0 | 31.4 | 15.6 |
| 256 | dwarpal | 68,486 | 2.929 | 16.796 | 0 | 27.3 | 13.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T04:56:09Z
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
