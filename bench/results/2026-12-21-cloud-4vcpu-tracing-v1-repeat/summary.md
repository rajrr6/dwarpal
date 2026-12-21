3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 66,001 | 60,804 | 73,941 | 0.076 | 7.728 | 0 |
| 16 | dwarpal-base | 69,681 | 62,838 | 70,406 | 0.203 | 0.669 | 0 |
| 16 | dwarpal | 72,732 | 72,115 | 74,380 | 0.190 | 0.599 | 0 |
| 16 | dwarpal-tracing | 42,000 | 40,914 | 42,496 | 0.228 | 4.371 | 0 |
| 64 | baseline | 89,009 | 83,865 | 94,406 | 0.214 | 12.308 | 0 |
| 64 | dwarpal-base | 80,453 | 72,728 | 87,335 | 0.300 | 12.326 | 0 |
| 64 | dwarpal | 81,521 | 68,677 | 84,110 | 0.507 | 12.283 | 0 |
| 64 | dwarpal-tracing | 47,664 | 46,690 | 49,610 | 0.842 | 6.042 | 0 |
| 256 | baseline | 91,073 | 84,788 | 97,232 | 0.714 | 14.073 | 0 |
| 256 | dwarpal-base | 78,507 | 78,207 | 81,187 | 1.082 | 16.424 | 0 |
| 256 | dwarpal | 83,113 | 79,099 | 84,485 | 1.453 | 16.422 | 0 |
| 256 | dwarpal-tracing | 55,748 | 54,216 | 58,532 | 3.576 | 12.307 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | +4.4% |
| 64 | +1.3% |
| 256 | +5.9% |

| Connections | Tracing on (every request) vs off (medians) |
|---:|---:|
| 16 | -42.3% |
| 64 | -41.5% |
| 256 | -32.9% |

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
