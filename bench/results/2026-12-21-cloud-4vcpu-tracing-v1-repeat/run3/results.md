| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 60,804 | 0.076 | 9.747 | 0 | n/a | n/a |
| 16 | dwarpal-base | 62,838 | 0.210 | 0.959 | 0 | 20.1 | 15.6 |
| 16 | dwarpal | 74,380 | 0.190 | 0.599 | 0 | 23.6 | 17.9 |
| 16 | dwarpal-tracing | 42,496 | 0.228 | 4.366 | 0 | 65.5 | 13.6 |
| 64 | baseline | 89,009 | 0.214 | 12.308 | 0 | n/a | n/a |
| 64 | dwarpal-base | 80,453 | 0.300 | 12.326 | 0 | 31.1 | 15.6 |
| 64 | dwarpal | 84,110 | 0.529 | 11.917 | 0 | 23.6 | 17.9 |
| 64 | dwarpal-tracing | 46,690 | 0.851 | 5.953 | 0 | 65.4 | 13.6 |
| 256 | baseline | 97,232 | 0.685 | 13.328 | 0 | n/a | n/a |
| 256 | dwarpal-base | 78,507 | 0.966 | 16.760 | 0 | 31.1 | 15.6 |
| 256 | dwarpal | 84,485 | 1.453 | 15.288 | 0 | 32.9 | 17.9 |
| 256 | dwarpal-tracing | 54,216 | 3.729 | 12.777 | 0 | 73.9 | 13.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T16:33:19Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: fb48803
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:base sha256:40a6cd92bb1ce8d81c0f74b9d367854e79b9d730866be1c74770ae244ccf2a84
image_dwarpal: dwarpal:bench sha256:95087b5c1b7be1e9e145041f091ad3a0daf51de6c3b821919c03d6fa1ede3090
image_dwarpal-tracing: dwarpal:bench sha256:95087b5c1b7be1e9e145041f091ad3a0daf51de6c3b821919c03d6fa1ede3090
```
