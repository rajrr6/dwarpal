3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,729 | 70,530 | 71,035 | 0.055 | 7.340 | 0 |
| 16 | dwarpal-base | 80,218 | 73,144 | 88,506 | 0.174 | 0.626 | 0 |
| 16 | dwarpal | 82,941 | 81,349 | 88,227 | 0.171 | 0.548 | 0 |
| 64 | baseline | 100,606 | 99,962 | 101,168 | 0.165 | 12.226 | 0 |
| 64 | dwarpal-base | 94,280 | 89,591 | 95,266 | 0.174 | 12.223 | 0 |
| 64 | dwarpal | 92,707 | 91,019 | 97,400 | 0.181 | 12.209 | 0 |
| 256 | baseline | 118,189 | 112,806 | 119,310 | 0.556 | 14.231 | 0 |
| 256 | dwarpal-base | 105,360 | 100,016 | 108,526 | 0.604 | 16.688 | 0 |
| 256 | dwarpal | 101,091 | 97,814 | 111,451 | 0.658 | 16.639 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | +3.4% |
| 64 | -1.7% |
| 256 | -4.1% |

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
