| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 63,487 | 0.062 | 8.711 | 0 | n/a | n/a |
| 16 | dwarpal-base | 62,720 | 0.215 | 0.925 | 0 | 20.1 | 15.6 |
| 16 | dwarpal | 61,353 | 0.213 | 1.114 | 0 | 18.1 | 13.6 |
| 64 | baseline | 85,954 | 0.187 | 12.348 | 0 | n/a | n/a |
| 64 | dwarpal-base | 80,017 | 0.262 | 12.335 | 0 | 29.4 | 15.6 |
| 64 | dwarpal | 72,151 | 0.450 | 12.340 | 0 | 27.4 | 13.6 |
| 256 | baseline | 93,822 | 0.691 | 13.508 | 0 | n/a | n/a |
| 256 | dwarpal-base | 77,398 | 2.776 | 15.472 | 0 | 29.4 | 15.6 |
| 256 | dwarpal | 68,641 | 3.149 | 15.567 | 0 | 27.4 | 13.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T05:28:16Z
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
image_dwarpal-base: dwarpal:base sha256:112735a89c215259a97ac8865fd67c4d631bbd94544014475defabe3e954a6b3
image_dwarpal: dwarpal:signbody sha256:c4b5213f3cb2937d54dca03b01e9272abd149e8185ca50356a621eb543f054e4
```
