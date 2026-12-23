| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 58,959 | 0.079 | 9.652 | 0 | n/a | n/a |
| 16 | dwarpal-base | 65,789 | 0.197 | 1.117 | 0 | 20.6 | 15.8 |
| 16 | dwarpal | 68,260 | 0.195 | 0.938 | 0 | 18.2 | 13.8 |
| 64 | baseline | 86,772 | 0.188 | 12.319 | 0 | n/a | n/a |
| 64 | dwarpal-base | 75,349 | 0.445 | 12.303 | 0 | 20.6 | 15.8 |
| 64 | dwarpal | 78,377 | 0.293 | 12.355 | 0 | 18.2 | 13.8 |
| 256 | baseline | 80,853 | 0.827 | 16.689 | 0 | n/a | n/a |
| 256 | dwarpal-base | 76,056 | 2.617 | 16.239 | 0 | 29.6 | 15.8 |
| 256 | dwarpal | 70,139 | 2.909 | 14.906 | 0 | 29.1 | 13.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T05:31:48Z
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
