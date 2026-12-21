3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 71,546 | 51,501 | 73,499 | 0.079 | 4.804 | 0 |
| 16 | dwarpal | 66,710 | 65,524 | 69,291 | 0.196 | 1.084 | 0 |
| 16 | dwarpal-tracing | 55,334 | 50,995 | 56,312 | 0.239 | 0.934 | 0 |
| 64 | baseline | 89,116 | 83,171 | 93,056 | 0.211 | 12.308 | 0 |
| 64 | dwarpal | 73,564 | 73,152 | 84,890 | 0.526 | 12.297 | 0 |
| 64 | dwarpal-tracing | 73,177 | 69,720 | 73,894 | 0.733 | 3.075 | 0 |
| 256 | baseline | 85,741 | 82,469 | 104,045 | 0.734 | 13.674 | 0 |
| 256 | dwarpal | 83,448 | 82,881 | 84,914 | 2.451 | 13.872 | 0 |
| 256 | dwarpal-tracing | 76,723 | 72,078 | 81,231 | 2.969 | 11.588 | 0 |

| Connections | Tracing on (every request) vs off (medians) |
|---:|---:|
| 16 | -17.1% |
| 64 | -0.5% |
| 256 | -8.1% |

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
