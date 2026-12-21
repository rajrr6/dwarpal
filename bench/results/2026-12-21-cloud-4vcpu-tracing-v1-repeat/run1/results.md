| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 73,941 | 0.070 | 5.264 | 0 | n/a | n/a |
| 16 | dwarpal-base | 69,681 | 0.200 | 0.669 | 0 | 19.9 | 15.7 |
| 16 | dwarpal | 72,732 | 0.186 | 0.789 | 0 | 21.5 | 15.7 |
| 16 | dwarpal-tracing | 40,914 | 0.237 | 4.381 | 0 | 66.3 | 13.6 |
| 64 | baseline | 83,865 | 0.217 | 12.310 | 0 | n/a | n/a |
| 64 | dwarpal-base | 87,335 | 0.302 | 12.254 | 0 | 31.2 | 15.7 |
| 64 | dwarpal | 81,521 | 0.507 | 12.283 | 0 | 21.5 | 15.7 |
| 64 | dwarpal-tracing | 47,664 | 0.842 | 6.083 | 0 | 66.5 | 13.6 |
| 256 | baseline | 84,788 | 0.749 | 14.073 | 0 | n/a | n/a |
| 256 | dwarpal-base | 78,207 | 1.082 | 16.424 | 0 | 31.2 | 15.7 |
| 256 | dwarpal | 83,113 | 1.054 | 16.750 | 0 | 31.0 | 15.7 |
| 256 | dwarpal-tracing | 58,532 | 3.402 | 12.010 | 0 | 85.8 | 13.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T16:23:56Z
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
