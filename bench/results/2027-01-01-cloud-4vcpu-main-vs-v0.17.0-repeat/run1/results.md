| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 103,489 | 0.041 | 2.015 | 0 | n/a | n/a |
| 16 | dwarpal-base | 104,184 | 0.133 | 0.368 | 0 | 28.6 | 26.1 |
| 16 | dwarpal | 111,465 | 0.124 | 0.336 | 0 | 32.7 | 28.4 |
| 64 | baseline | 129,113 | 0.123 | 12.181 | 0 | n/a | n/a |
| 64 | dwarpal-base | 124,860 | 0.136 | 12.113 | 0 | 39.8 | 26.1 |
| 64 | dwarpal | 132,484 | 0.123 | 11.990 | 0 | 45.7 | 28.4 |
| 256 | baseline | 150,156 | 0.428 | 12.636 | 0 | n/a | n/a |
| 256 | dwarpal-base | 143,797 | 0.424 | 13.016 | 0 | 39.8 | 26.1 |
| 256 | dwarpal | 139,789 | 0.432 | 13.109 | 0 | 45.7 | 28.4 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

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
