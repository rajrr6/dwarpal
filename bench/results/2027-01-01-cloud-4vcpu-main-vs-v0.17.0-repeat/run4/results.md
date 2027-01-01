| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 100,227 | 0.042 | 2.359 | 0 | n/a | n/a |
| 16 | dwarpal-base | 102,140 | 0.135 | 0.389 | 0 | 26.2 | 24.2 |
| 16 | dwarpal | 112,648 | 0.122 | 0.319 | 0 | 30.4 | 26.4 |
| 64 | baseline | 135,260 | 0.119 | 12.161 | 0 | n/a | n/a |
| 64 | dwarpal-base | 137,928 | 0.119 | 11.725 | 0 | 37.5 | 24.2 |
| 64 | dwarpal | 137,962 | 0.131 | 9.992 | 0 | 44.2 | 26.4 |
| 256 | baseline | 163,744 | 0.419 | 12.538 | 0 | n/a | n/a |
| 256 | dwarpal-base | 134,666 | 0.470 | 12.740 | 0 | 37.5 | 24.2 |
| 256 | dwarpal | 109,905 | 0.708 | 13.621 | 0 | 43.9 | 26.4 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2027-01-01T08:22:17Z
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
