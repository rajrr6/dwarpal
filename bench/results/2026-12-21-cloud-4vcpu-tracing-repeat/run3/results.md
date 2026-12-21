| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 71,546 | 0.082 | 4.804 | 0 | n/a | n/a |
| 16 | dwarpal | 66,710 | 0.210 | 0.681 | 0 | 20.1 | 15.9 |
| 16 | dwarpal-tracing | 50,995 | 0.253 | 1.182 | 0 | 24.1 | 13.7 |
| 64 | baseline | 89,116 | 0.209 | 12.308 | 0 | n/a | n/a |
| 64 | dwarpal | 84,890 | 0.595 | 7.727 | 0 | 20.1 | 15.9 |
| 64 | dwarpal-tracing | 73,894 | 0.715 | 3.699 | 0 | 25.5 | 13.7 |
| 256 | baseline | 85,741 | 0.734 | 13.674 | 0 | n/a | n/a |
| 256 | dwarpal | 83,448 | 2.597 | 13.826 | 0 | 31.1 | 15.9 |
| 256 | dwarpal-tracing | 81,231 | 2.755 | 11.588 | 0 | 37.6 | 13.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T16:48:19Z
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
