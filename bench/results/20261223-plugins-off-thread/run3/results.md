| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 58,408 | 0.070 | 5.549 | 0 | n/a | n/a |
| 16 | dwarpal-base | 67,798 | 0.206 | 0.610 | 0 | 21.7 | 15.7 |
| 16 | dwarpal | 70,563 | 0.196 | 0.615 | 0 | 20.5 | 16.0 |
| 64 | baseline | 87,823 | 0.179 | 12.341 | 0 | n/a | n/a |
| 64 | dwarpal-base | 80,245 | 0.293 | 12.362 | 0 | 21.7 | 15.7 |
| 64 | dwarpal | 85,368 | 0.436 | 9.823 | 0 | 20.5 | 16.0 |
| 256 | baseline | 84,763 | 0.723 | 16.596 | 0 | n/a | n/a |
| 256 | dwarpal-base | 77,816 | 0.812 | 16.933 | 0 | 31.2 | 15.7 |
| 256 | dwarpal | 78,002 | 0.830 | 17.011 | 0 | 31.5 | 16.0 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-23T07:42:51Z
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
