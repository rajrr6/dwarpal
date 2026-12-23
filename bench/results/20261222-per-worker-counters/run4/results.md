| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,467 | 0.075 | 6.120 | 0 | n/a | n/a |
| 16 | dwarpal-base-keyed | 65,376 | 0.211 | 0.750 | 0 | 15.4 | 11.6 |
| 16 | dwarpal-keyed | 55,572 | 0.255 | 0.933 | 0 | 16.1 | 11.6 |
| 64 | baseline | 89,482 | 0.185 | 12.308 | 0 | n/a | n/a |
| 64 | dwarpal-base-keyed | 80,520 | 0.605 | 10.375 | 0 | 15.4 | 11.6 |
| 64 | dwarpal-keyed | 71,240 | 0.334 | 12.363 | 0 | 27.1 | 11.6 |
| 256 | baseline | 94,334 | 0.729 | 14.741 | 0 | n/a | n/a |
| 256 | dwarpal-base-keyed | 66,713 | 3.756 | 13.204 | 0 | 27.1 | 11.6 |
| 256 | dwarpal-keyed | 81,901 | 2.358 | 15.409 | 0 | 27.1 | 11.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T22:44:51Z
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
image_dwarpal-keyed: dwarpal:bench sha256:721e65fd0a235f725b651232270d0b4c04f377e17d4551c5208f3dac29fb741b
image_dwarpal-base-keyed: dwarpal:base sha256:eb9f61eb7a628c62aaae9d834444aef2d0e3f3aa9de8afbc15a30190fee4535c
```
