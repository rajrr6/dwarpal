| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,129 | 0.056 | 7.326 | 0 | n/a | n/a |
| 16 | dwarpal-base | 73,511 | 0.182 | 0.858 | 0 | 20.4 | 15.6 |
| 16 | dwarpal | 77,986 | 0.181 | 0.553 | 0 | 18.3 | 13.8 |
| 64 | baseline | 97,769 | 0.169 | 12.242 | 0 | n/a | n/a |
| 64 | dwarpal-base | 86,047 | 0.225 | 12.267 | 0 | 20.4 | 15.6 |
| 64 | dwarpal | 90,775 | 0.194 | 12.203 | 0 | 18.3 | 13.8 |
| 256 | baseline | 108,286 | 0.603 | 16.526 | 0 | n/a | n/a |
| 256 | dwarpal-base | 100,190 | 0.646 | 16.682 | 0 | 29.3 | 15.6 |
| 256 | dwarpal | 102,182 | 0.666 | 16.660 | 0 | 27.6 | 13.8 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T18:12:46Z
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
image_dwarpal: dwarpal:bench sha256:6704e950c1c54ed7547919b4c85927deb0a5b256d256def53091eef50a76889c
image_dwarpal-base: dwarpal:base sha256:9151975351214bf5a083e1e2d1e0cd4ccd3625bc1b3018f5572f82e498d7cd0a
```
