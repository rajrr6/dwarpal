| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 105,097 | 0.042 | 1.771 | 0 | n/a | n/a |
| 16 | dwarpal-base | 106,427 | 0.129 | 0.362 | 0 | 28.3 | 26.1 |
| 16 | dwarpal | 103,363 | 0.136 | 0.376 | 0 | 32.5 | 28.2 |
| 64 | baseline | 136,091 | 0.118 | 12.162 | 0 | n/a | n/a |
| 64 | dwarpal-base | 134,397 | 0.124 | 11.320 | 0 | 39.3 | 26.1 |
| 64 | dwarpal | 132,865 | 0.127 | 11.723 | 0 | 45.8 | 28.2 |
| 256 | baseline | 158,859 | 0.422 | 12.591 | 0 | n/a | n/a |
| 256 | dwarpal-base | 128,615 | 0.479 | 13.258 | 0 | 39.3 | 26.1 |
| 256 | dwarpal | 140,656 | 0.443 | 12.792 | 0 | 45.8 | 28.2 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2027-01-01T08:19:34Z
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
