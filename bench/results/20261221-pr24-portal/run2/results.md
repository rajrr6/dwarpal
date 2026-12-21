| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 71,035 | 0.055 | 8.068 | 0 | n/a | n/a |
| 16 | dwarpal-base | 73,144 | 0.184 | 0.772 | 0 | 18.1 | 13.6 |
| 16 | dwarpal | 81,349 | 0.174 | 0.593 | 0 | 20.1 | 15.6 |
| 64 | baseline | 99,962 | 0.166 | 12.223 | 0 | n/a | n/a |
| 64 | dwarpal-base | 89,591 | 0.261 | 12.223 | 0 | 18.1 | 13.6 |
| 64 | dwarpal | 91,019 | 0.181 | 12.244 | 0 | 20.1 | 15.6 |
| 256 | baseline | 118,189 | 0.556 | 14.231 | 0 | n/a | n/a |
| 256 | dwarpal-base | 100,016 | 0.659 | 16.693 | 0 | 27.1 | 13.6 |
| 256 | dwarpal | 97,814 | 0.854 | 16.639 | 0 | 29.4 | 15.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T18:33:24Z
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
image_dwarpal: dwarpal:portal sha256:d391117505ce8f26608a9e8fc2fc82b1fe194485c754eb177a94d47e65a925a4
image_dwarpal-base: dwarpal:base sha256:6e95e45314edef1610403e1a894bf98338adace59620dadf568015e375d287d5
```
