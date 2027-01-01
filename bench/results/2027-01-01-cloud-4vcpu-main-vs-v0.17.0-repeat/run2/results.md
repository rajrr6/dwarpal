| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 100,059 | 0.043 | 2.348 | 0 | n/a | n/a |
| 16 | dwarpal-base | 105,732 | 0.129 | 0.368 | 0 | 28.5 | 26.2 |
| 16 | dwarpal | 107,622 | 0.131 | 0.341 | 0 | 28.7 | 24.2 |
| 64 | baseline | 137,019 | 0.118 | 12.158 | 0 | n/a | n/a |
| 64 | dwarpal-base | 134,251 | 0.124 | 11.689 | 0 | 39.5 | 26.2 |
| 64 | dwarpal | 134,576 | 0.134 | 9.978 | 0 | 41.7 | 24.2 |
| 256 | baseline | 156,454 | 0.422 | 12.648 | 0 | n/a | n/a |
| 256 | dwarpal-base | 145,104 | 0.427 | 12.654 | 0 | 39.5 | 26.2 |
| 256 | dwarpal | 136,064 | 0.433 | 12.925 | 0 | 41.7 | 24.2 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2027-01-01T08:16:51Z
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
image_dwarpal: dwarpal:bench sha256:4a4582fa59a6c3eb0db7b7988692f12b4484978716b28afd8c07399023433360
image_dwarpal-base: dwarpal:base sha256:7d5a950ca54b362143b2eb4b76ebe82cd9e9604d955b72819aba1801c857df58
```
