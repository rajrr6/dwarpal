| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 60,854 | 0.069 | 4.760 | 0 | n/a | n/a |
| 16 | dwarpal-base | 55,710 | 0.246 | 0.890 | 0 | 20.4 | 15.9 |
| 16 | dwarpal | 59,610 | 0.237 | 0.708 | 0 | 19.9 | 15.9 |
| 64 | baseline | 71,697 | 0.254 | 12.484 | 0 | n/a | n/a |
| 64 | dwarpal-base | 75,890 | 0.612 | 8.731 | 0 | 21.9 | 15.9 |
| 64 | dwarpal | 61,306 | 0.399 | 12.529 | 0 | 20.1 | 15.9 |
| 256 | baseline | 79,440 | 0.812 | 16.778 | 0 | n/a | n/a |
| 256 | dwarpal-base | 64,378 | 2.689 | 17.098 | 0 | 31.1 | 15.9 |
| 256 | dwarpal | 61,315 | 2.935 | 17.147 | 0 | 31.1 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T07:35:48Z
cpu: Intel(R) Xeon(R) Processor @ 2.60GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v5705
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 8a4825c
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:base sha256:5f4072ae50ac4ee10af621c95d12655171776a7cfa5bb02fd8b7a7446002ed7c
image_dwarpal: dwarpal:offthread sha256:f8df117a20d6e177048d0eddeb266feb6e578d7ccb450fc645e2b8d79adc1fb5
```
