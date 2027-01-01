5 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 103,221 | 100,059 | 105,097 | 0.042 | 2.051 | 0 |
| 16 | dwarpal-base | 105,732 | 102,140 | 107,359 | 0.129 | 0.368 | 0 |
| 16 | dwarpal | 107,622 | 103,285 | 112,648 | 0.131 | 0.341 | 0 |
| 64 | baseline | 135,302 | 129,113 | 137,019 | 0.119 | 12.162 | 0 |
| 64 | dwarpal-base | 134,251 | 124,860 | 137,928 | 0.124 | 11.689 | 0 |
| 64 | dwarpal | 134,576 | 132,484 | 138,985 | 0.130 | 9.992 | 0 |
| 256 | baseline | 156,454 | 150,156 | 163,744 | 0.422 | 12.636 | 0 |
| 256 | dwarpal-base | 134,666 | 124,284 | 145,104 | 0.470 | 12.749 | 0 |
| 256 | dwarpal | 139,789 | 109,905 | 147,923 | 0.433 | 12.925 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | +1.8% |
| 64 | +0.2% |
| 256 | +3.8% |

```
date_utc: 2027-01-01T08:14:07Z
cpu: Intel(R) Xeon(R) Processor @ 2.30GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v5796
docker: 29.10.2
oha: oha 1.17.0
dwarpal_commit: 0e10e1e
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 15s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:base sha256:7d5a950ca54b362143b2eb4b76ebe82cd9e9604d955b72819aba1801c857df58
image_dwarpal: dwarpal:bench sha256:4a4582fa59a6c3eb0db7b7988692f12b4484978716b28afd8c07399023433360
```
