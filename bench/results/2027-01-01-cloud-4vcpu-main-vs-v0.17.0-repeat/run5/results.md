| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 103,221 | 0.042 | 2.051 | 0 | n/a | n/a |
| 16 | dwarpal-base | 107,359 | 0.127 | 0.394 | 0 | 26.4 | 23.9 |
| 16 | dwarpal | 103,285 | 0.132 | 0.391 | 0 | 30.7 | 26.4 |
| 64 | baseline | 135,302 | 0.119 | 12.163 | 0 | n/a | n/a |
| 64 | dwarpal-base | 127,831 | 0.149 | 10.750 | 0 | 37.6 | 23.9 |
| 64 | dwarpal | 138,985 | 0.130 | 9.151 | 0 | 43.6 | 26.4 |
| 256 | baseline | 154,388 | 0.423 | 12.657 | 0 | n/a | n/a |
| 256 | dwarpal-base | 124,284 | 1.561 | 12.749 | 0 | 37.6 | 23.9 |
| 256 | dwarpal | 147,923 | 0.415 | 12.691 | 0 | 43.9 | 26.4 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2027-01-01T08:25:00Z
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
