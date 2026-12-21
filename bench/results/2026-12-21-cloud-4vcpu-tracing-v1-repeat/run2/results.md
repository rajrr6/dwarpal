| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 66,001 | 0.077 | 7.728 | 0 | n/a | n/a |
| 16 | dwarpal-base | 70,406 | 0.203 | 0.593 | 0 | 20.1 | 15.6 |
| 16 | dwarpal | 72,115 | 0.203 | 0.573 | 0 | 18.4 | 13.6 |
| 16 | dwarpal-tracing | 42,000 | 0.228 | 4.371 | 0 | 65.5 | 13.6 |
| 64 | baseline | 94,406 | 0.186 | 12.297 | 0 | n/a | n/a |
| 64 | dwarpal-base | 72,728 | 0.276 | 12.329 | 0 | 20.1 | 15.6 |
| 64 | dwarpal | 68,677 | 0.252 | 12.377 | 0 | 18.4 | 13.6 |
| 64 | dwarpal-tracing | 49,610 | 0.801 | 6.042 | 0 | 70.0 | 13.6 |
| 256 | baseline | 91,073 | 0.714 | 14.677 | 0 | n/a | n/a |
| 256 | dwarpal-base | 81,187 | 1.689 | 14.876 | 0 | 29.3 | 15.6 |
| 256 | dwarpal | 79,099 | 2.107 | 16.422 | 0 | 29.4 | 13.6 |
| 256 | dwarpal-tracing | 55,748 | 3.576 | 12.307 | 0 | 84.5 | 13.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T16:28:38Z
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
image_dwarpal-tracing: dwarpal:bench sha256:95087b5c1b7be1e9e145041f091ad3a0daf51de6c3b821919c03d6fa1ede3090
image_dwarpal: dwarpal:bench sha256:95087b5c1b7be1e9e145041f091ad3a0daf51de6c3b821919c03d6fa1ede3090
image_dwarpal-base: dwarpal:base sha256:40a6cd92bb1ce8d81c0f74b9d367854e79b9d730866be1c74770ae244ccf2a84
```
