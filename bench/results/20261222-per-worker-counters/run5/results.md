| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,497 | 0.072 | 6.473 | 0 | n/a | n/a |
| 16 | dwarpal-base-keyed | 68,895 | 0.209 | 0.539 | 0 | 15.9 | 11.6 |
| 16 | dwarpal-keyed | 71,852 | 0.195 | 0.596 | 0 | 17.7 | 11.7 |
| 64 | baseline | 83,171 | 0.242 | 12.335 | 0 | n/a | n/a |
| 64 | dwarpal-base-keyed | 77,921 | 0.571 | 12.261 | 0 | 27.1 | 11.6 |
| 64 | dwarpal-keyed | 77,293 | 0.439 | 12.281 | 0 | 17.7 | 11.7 |
| 256 | baseline | 92,459 | 0.705 | 16.491 | 0 | n/a | n/a |
| 256 | dwarpal-base-keyed | 81,333 | 0.985 | 16.458 | 0 | 27.1 | 11.6 |
| 256 | dwarpal-keyed | 83,465 | 0.991 | 14.312 | 0 | 26.9 | 11.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T22:48:21Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: d43686e
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base-keyed: dwarpal:base sha256:eb9f61eb7a628c62aaae9d834444aef2d0e3f3aa9de8afbc15a30190fee4535c
image_dwarpal-keyed: dwarpal:bench sha256:721e65fd0a235f725b651232270d0b4c04f377e17d4551c5208f3dac29fb741b
```
