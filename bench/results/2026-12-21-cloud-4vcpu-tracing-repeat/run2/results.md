| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 51,501 | 0.075 | 11.984 | 0 | n/a | n/a |
| 16 | dwarpal | 69,291 | 0.181 | 1.084 | 0 | 22.1 | 17.6 |
| 16 | dwarpal-tracing | 55,334 | 0.235 | 0.934 | 0 | 25.5 | 13.6 |
| 64 | baseline | 83,171 | 0.211 | 12.309 | 0 | n/a | n/a |
| 64 | dwarpal | 73,564 | 0.448 | 12.338 | 0 | 22.1 | 17.6 |
| 64 | dwarpal-tracing | 73,177 | 0.733 | 3.075 | 0 | 28.6 | 13.6 |
| 256 | baseline | 82,469 | 0.766 | 13.289 | 0 | n/a | n/a |
| 256 | dwarpal | 84,914 | 2.451 | 13.872 | 0 | 31.4 | 17.6 |
| 256 | dwarpal-tracing | 76,723 | 2.969 | 11.335 | 0 | 37.4 | 13.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T16:44:48Z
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
image_dwarpal-tracing: dwarpal:bench sha256:2f9d36a646597198184300d1ea32d1ac4e1b1149c9d2711c0ffa3067f61ebcfb
image_dwarpal: dwarpal:bench sha256:2f9d36a646597198184300d1ea32d1ac4e1b1149c9d2711c0ffa3067f61ebcfb
```
