| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 55,943 | 0.070 | 12.082 | 0 | n/a | n/a |
| 16 | dwarpal-base | 62,601 | 0.212 | 1.031 | 0 | 21.3 | 15.8 |
| 16 | dwarpal | 59,438 | 0.229 | 0.946 | 0 | 21.6 | 15.9 |
| 64 | baseline | 84,132 | 0.189 | 12.369 | 0 | n/a | n/a |
| 64 | dwarpal-base | 71,433 | 0.485 | 12.323 | 0 | 21.3 | 15.8 |
| 64 | dwarpal | 72,831 | 0.526 | 12.287 | 0 | 21.6 | 15.9 |
| 256 | baseline | 87,536 | 0.742 | 13.524 | 0 | n/a | n/a |
| 256 | dwarpal-base | 69,920 | 2.747 | 16.601 | 0 | 33.1 | 15.8 |
| 256 | dwarpal | 72,923 | 2.483 | 16.988 | 0 | 31.1 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T05:21:14Z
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
