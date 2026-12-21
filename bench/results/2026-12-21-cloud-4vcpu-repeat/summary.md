5 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 67,657 | 63,357 | 72,472 | 0.058 | 6.099 | 0 |
| 16 | dwarpal | 69,400 | 61,458 | 72,309 | 0.210 | 0.782 | 0 |
| 16 | nginx | 57,667 | 48,828 | 69,260 | 0.258 | 0.622 | 0 |
| 64 | baseline | 92,696 | 85,623 | 97,159 | 0.174 | 12.289 | 0 |
| 64 | dwarpal | 81,986 | 72,599 | 89,461 | 0.265 | 12.289 | 0 |
| 64 | nginx | 83,355 | 79,928 | 95,103 | 0.704 | 2.406 | 0 |
| 256 | baseline | 103,274 | 97,752 | 110,786 | 0.611 | 16.600 | 0 |
| 256 | dwarpal | 86,719 | 79,675 | 94,538 | 1.249 | 16.743 | 0 |
| 256 | nginx | 90,004 | 81,949 | 103,719 | 2.497 | 11.254 | 0 |

| Connections | Dwarpal vs NGINX (medians) | Runs Dwarpal was ahead |
|---:|---:|---:|
| 16 | +20.3% | 5 of 5 |
| 64 | -1.6% | 0 of 5 |
| 256 | -3.6% | 1 of 5 |

```
date_utc: 2026-12-21T13:13:22Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 9ddb979
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
image_dwarpal: dwarpal:bench sha256:dc683d58f5800ef836969cb4c2c5eb6b54a4794c8a62908950090faebe94a2d6
image_nginx: nginx:1.29.8-alpine sha256:5616878291a2eed594aee8db4dade5878cf7edcb475e59193904b198d9b830de
```
