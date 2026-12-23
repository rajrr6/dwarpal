| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 60,555 | 0.067 | 9.427 | 0 | n/a | n/a |
| 16 | dwarpal-base | 71,318 | 0.194 | 0.652 | 0 | 20.1 | 15.6 |
| 16 | dwarpal | 67,365 | 0.203 | 0.716 | 0 | 21.6 | 15.9 |
| 64 | baseline | 76,236 | 0.204 | 12.407 | 0 | n/a | n/a |
| 64 | dwarpal-base | 75,579 | 0.386 | 12.273 | 0 | 20.1 | 15.6 |
| 64 | dwarpal | 73,958 | 0.353 | 12.367 | 0 | 21.6 | 15.9 |
| 256 | baseline | 78,700 | 0.833 | 16.579 | 0 | n/a | n/a |
| 256 | dwarpal-base | 76,397 | 2.996 | 14.671 | 0 | 31.1 | 15.6 |
| 256 | dwarpal | 75,622 | 2.855 | 14.221 | 0 | 31.1 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T05:24:45Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v5705
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 4cfb01d
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal: dwarpal:signbody sha256:c4b5213f3cb2937d54dca03b01e9272abd149e8185ca50356a621eb543f054e4
image_dwarpal-base: dwarpal:base sha256:112735a89c215259a97ac8865fd67c4d631bbd94544014475defabe3e954a6b3
```
