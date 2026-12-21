| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,704 | 0.057 | 6.346 | 0 | n/a | n/a |
| 16 | dwarpal-nows | 36,555 | 0.429 | 1.239 | 0 | 18.4 | 11.6 |
| 64 | baseline | 94,876 | 0.171 | 12.265 | 0 | n/a | n/a |
| 64 | dwarpal-nows | 45,210 | 1.298 | 4.120 | 0 | 24.8 | 11.6 |
| 256 | baseline | 107,301 | 0.596 | 16.628 | 0 | n/a | n/a |
| 256 | dwarpal-nows | 45,723 | 5.543 | 12.326 | 0 | 53.1 | 11.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T10:51:06Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 107fe87
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
image_dwarpal-nows: dwarpal:bench sha256:6317beb2e5219ac592c1d1a0bf5a166a052ae9fbdc8f4de1f1f9edc559f24b24
```
