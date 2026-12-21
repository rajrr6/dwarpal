| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,855 | 0.068 | 5.393 | 0 | n/a | n/a |
| 16 | dwarpal | 32,158 | 0.475 | 1.003 | 0 | 20.6 | 11.6 |
| 64 | baseline | 97,090 | 0.174 | 12.276 | 0 | n/a | n/a |
| 64 | dwarpal | 34,367 | 1.812 | 3.499 | 0 | 28.0 | 11.6 |
| 256 | baseline | 100,105 | 0.637 | 16.678 | 0 | n/a | n/a |
| 256 | dwarpal | 30,836 | 8.051 | 16.913 | 0 | 62.8 | 11.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T10:48:42Z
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
image_dwarpal: dwarpal:bench-round3 sha256:4087163ad5b7da4839ab26c9b7c18aa271e1bf3e18199796af37299450d494d4
```
