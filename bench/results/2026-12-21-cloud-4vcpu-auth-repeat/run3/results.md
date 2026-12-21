| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 68,498 | 0.057 | 7.451 | 0 | n/a | n/a |
| 16 | dwarpal-base | 75,842 | 0.188 | 0.540 | 0 | 21.4 | 15.6 |
| 16 | dwarpal | 73,149 | 0.196 | 0.560 | 0 | 21.7 | 15.7 |
| 64 | baseline | 95,739 | 0.170 | 12.277 | 0 | n/a | n/a |
| 64 | dwarpal-base | 77,909 | 0.315 | 12.321 | 0 | 21.4 | 15.6 |
| 64 | dwarpal | 81,639 | 0.456 | 12.306 | 0 | 21.7 | 15.7 |
| 256 | baseline | 106,838 | 0.598 | 13.638 | 0 | n/a | n/a |
| 256 | dwarpal-base | 88,511 | 2.115 | 13.820 | 0 | 31.9 | 15.6 |
| 256 | dwarpal | 101,978 | 0.658 | 16.586 | 0 | 33.0 | 15.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T18:16:16Z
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
