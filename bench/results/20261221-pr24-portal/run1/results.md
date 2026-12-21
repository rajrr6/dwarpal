| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,729 | 0.055 | 7.340 | 0 | n/a | n/a |
| 16 | dwarpal-base | 80,218 | 0.174 | 0.626 | 0 | 23.2 | 17.7 |
| 16 | dwarpal | 88,227 | 0.161 | 0.451 | 0 | 20.7 | 15.7 |
| 64 | baseline | 101,168 | 0.162 | 12.226 | 0 | n/a | n/a |
| 64 | dwarpal-base | 94,280 | 0.174 | 12.206 | 0 | 23.2 | 17.7 |
| 64 | dwarpal | 97,400 | 0.166 | 12.209 | 0 | 20.7 | 15.7 |
| 256 | baseline | 112,806 | 0.572 | 15.128 | 0 | n/a | n/a |
| 256 | dwarpal-base | 108,526 | 0.590 | 16.628 | 0 | 33.2 | 17.7 |
| 256 | dwarpal | 111,451 | 0.576 | 16.576 | 0 | 29.4 | 15.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T18:29:53Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: d35d3ae
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:base sha256:6e95e45314edef1610403e1a894bf98338adace59620dadf568015e375d287d5
image_dwarpal: dwarpal:portal sha256:d391117505ce8f26608a9e8fc2fc82b1fe194485c754eb177a94d47e65a925a4
```
