| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,817 | 0.055 | 8.136 | 0 | n/a | n/a |
| 16 | dwarpal-base | 82,179 | 0.171 | 0.581 | 0 | 20.4 | 15.7 |
| 16 | dwarpal | 83,803 | 0.166 | 0.574 | 0 | 22.2 | 17.9 |
| 64 | baseline | 102,125 | 0.159 | 12.218 | 0 | n/a | n/a |
| 64 | dwarpal-base | 96,893 | 0.166 | 12.229 | 0 | 20.4 | 15.7 |
| 64 | dwarpal | 93,672 | 0.175 | 12.231 | 0 | 22.2 | 17.9 |
| 256 | baseline | 119,376 | 0.548 | 13.007 | 0 | n/a | n/a |
| 256 | dwarpal-base | 109,649 | 0.578 | 16.591 | 0 | 29.4 | 15.7 |
| 256 | dwarpal | 87,391 | 0.947 | 16.823 | 0 | 31.1 | 17.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T18:09:15Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 278c07c
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:base sha256:9151975351214bf5a083e1e2d1e0cd4ccd3625bc1b3018f5572f82e498d7cd0a
image_dwarpal: dwarpal:bench sha256:6704e950c1c54ed7547919b4c85927deb0a5b256d256def53091eef50a76889c
```
