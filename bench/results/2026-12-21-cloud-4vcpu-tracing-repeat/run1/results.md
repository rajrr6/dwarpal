| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 73,499 | 0.079 | 3.914 | 0 | n/a | n/a |
| 16 | dwarpal | 65,524 | 0.196 | 1.114 | 0 | 21.5 | 15.8 |
| 16 | dwarpal-tracing | 56,312 | 0.239 | 0.885 | 0 | 26.2 | 13.5 |
| 64 | baseline | 93,056 | 0.211 | 12.308 | 0 | n/a | n/a |
| 64 | dwarpal | 73,152 | 0.526 | 12.297 | 0 | 21.5 | 15.8 |
| 64 | dwarpal-tracing | 69,720 | 0.791 | 2.978 | 0 | 27.8 | 13.5 |
| 256 | baseline | 104,045 | 0.645 | 14.492 | 0 | n/a | n/a |
| 256 | dwarpal | 82,881 | 2.377 | 14.435 | 0 | 31.2 | 15.8 |
| 256 | dwarpal-tracing | 72,078 | 3.128 | 13.583 | 0 | 38.7 | 13.5 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T16:41:17Z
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
image_dwarpal: dwarpal:bench sha256:2f9d36a646597198184300d1ea32d1ac4e1b1149c9d2711c0ffa3067f61ebcfb
image_dwarpal-tracing: dwarpal:bench sha256:2f9d36a646597198184300d1ea32d1ac4e1b1149c9d2711c0ffa3067f61ebcfb
```
