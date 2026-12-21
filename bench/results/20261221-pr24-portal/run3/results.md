| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,530 | 0.055 | 7.281 | 0 | n/a | n/a |
| 16 | dwarpal-base | 88,506 | 0.159 | 0.455 | 0 | 20.1 | 15.6 |
| 16 | dwarpal | 82,941 | 0.171 | 0.548 | 0 | 22.4 | 17.6 |
| 64 | baseline | 100,606 | 0.165 | 12.227 | 0 | n/a | n/a |
| 64 | dwarpal-base | 95,266 | 0.170 | 12.228 | 0 | 20.1 | 15.6 |
| 64 | dwarpal | 92,707 | 0.183 | 12.207 | 0 | 22.4 | 17.6 |
| 256 | baseline | 119,310 | 0.547 | 13.488 | 0 | n/a | n/a |
| 256 | dwarpal-base | 105,360 | 0.604 | 16.688 | 0 | 29.4 | 15.6 |
| 256 | dwarpal | 101,091 | 0.658 | 16.663 | 0 | 31.4 | 17.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T18:36:54Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: e03948e
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:base sha256:6e95e45314edef1610403e1a894bf98338adace59620dadf568015e375d287d5
image_dwarpal: dwarpal:portal sha256:d391117505ce8f26608a9e8fc2fc82b1fe194485c754eb177a94d47e65a925a4
```
