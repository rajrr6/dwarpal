| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 62,331 | 0.066 | 8.629 | 0 | n/a | n/a |
| 16 | dwarpal-base | 64,333 | 0.207 | 0.856 | 0 | 20.4 | 15.6 |
| 16 | dwarpal | 61,791 | 0.215 | 1.075 | 0 | 20.4 | 15.9 |
| 64 | baseline | 76,692 | 0.208 | 12.389 | 0 | n/a | n/a |
| 64 | dwarpal-base | 73,779 | 0.333 | 12.375 | 0 | 20.4 | 15.6 |
| 64 | dwarpal | 73,906 | 0.335 | 12.354 | 0 | 20.4 | 15.9 |
| 256 | baseline | 89,354 | 0.745 | 16.448 | 0 | n/a | n/a |
| 256 | dwarpal-base | 72,372 | 2.908 | 15.491 | 0 | 29.4 | 15.6 |
| 256 | dwarpal | 71,411 | 2.845 | 14.012 | 0 | 29.4 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T05:35:19Z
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
