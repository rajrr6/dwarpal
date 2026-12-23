| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 67,956 | 0.069 | 6.309 | 0 | n/a | n/a |
| 16 | dwarpal-base-keyed | 60,371 | 0.220 | 1.124 | 0 | 13.9 | 11.4 |
| 16 | dwarpal-keyed | 70,222 | 0.195 | 0.726 | 0 | 15.9 | 11.6 |
| 64 | baseline | 91,429 | 0.178 | 12.280 | 0 | n/a | n/a |
| 64 | dwarpal-base-keyed | 80,295 | 0.576 | 10.139 | 0 | 26.9 | 11.4 |
| 64 | dwarpal-keyed | 83,652 | 0.257 | 12.207 | 0 | 27.1 | 11.6 |
| 256 | baseline | 104,714 | 0.644 | 13.192 | 0 | n/a | n/a |
| 256 | dwarpal-base-keyed | 81,741 | 2.270 | 14.047 | 0 | 27.2 | 11.4 |
| 256 | dwarpal-keyed | 82,822 | 2.315 | 14.677 | 0 | 27.1 | 11.6 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T22:37:50Z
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
