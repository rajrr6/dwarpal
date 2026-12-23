5 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 60,555 | 55,943 | 63,487 | 0.067 | 9.427 | 0 |
| 16 | dwarpal-base | 64,333 | 62,601 | 71,318 | 0.207 | 0.925 | 0 |
| 16 | dwarpal | 61,791 | 59,438 | 68,260 | 0.213 | 0.946 | 0 |
| 64 | baseline | 84,132 | 76,236 | 86,772 | 0.189 | 12.369 | 0 |
| 64 | dwarpal-base | 75,349 | 71,433 | 80,017 | 0.386 | 12.323 | 0 |
| 64 | dwarpal | 73,906 | 72,151 | 78,377 | 0.353 | 12.354 | 0 |
| 256 | baseline | 87,536 | 78,700 | 93,822 | 0.745 | 16.448 | 0 |
| 256 | dwarpal-base | 76,056 | 69,920 | 77,398 | 2.776 | 15.491 | 0 |
| 256 | dwarpal | 71,411 | 68,641 | 75,622 | 2.855 | 14.906 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | -3.9% |
| 64 | -1.9% |
| 256 | -6.1% |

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
