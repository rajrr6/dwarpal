| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 72,454 | 0.071 | 4.484 | 0 | n/a | n/a |
| 16 | dwarpal-base-keyed | 69,605 | 0.208 | 0.594 | 0 | 15.7 | 11.7 |
| 16 | dwarpal-keyed | 69,895 | 0.209 | 0.544 | 0 | 17.4 | 11.7 |
| 64 | baseline | 88,390 | 0.206 | 12.305 | 0 | n/a | n/a |
| 64 | dwarpal-base-keyed | 74,170 | 0.338 | 12.331 | 0 | 15.7 | 11.7 |
| 64 | dwarpal-keyed | 78,367 | 0.426 | 12.309 | 0 | 17.4 | 11.7 |
| 256 | baseline | 102,636 | 0.658 | 16.557 | 0 | n/a | n/a |
| 256 | dwarpal-base-keyed | 81,934 | 2.504 | 13.227 | 0 | 27.0 | 11.7 |
| 256 | dwarpal-keyed | 87,389 | 2.305 | 14.099 | 0 | 27.4 | 11.7 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T22:34:19Z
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
