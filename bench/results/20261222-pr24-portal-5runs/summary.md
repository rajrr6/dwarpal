5 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,247 | 56,747 | 70,786 | 0.056 | 7.354 | 0 |
| 16 | dwarpal-base | 76,365 | 70,059 | 83,418 | 0.178 | 0.659 | 0 |
| 16 | dwarpal | 72,563 | 66,214 | 79,646 | 0.188 | 0.807 | 0 |
| 64 | baseline | 98,752 | 92,599 | 101,454 | 0.165 | 12.254 | 0 |
| 64 | dwarpal-base | 88,279 | 79,851 | 96,823 | 0.241 | 12.234 | 0 |
| 64 | dwarpal | 84,027 | 77,605 | 92,879 | 0.286 | 12.309 | 0 |
| 256 | baseline | 111,396 | 98,197 | 114,388 | 0.578 | 16.430 | 0 |
| 256 | dwarpal-base | 91,905 | 88,651 | 106,437 | 1.045 | 16.618 | 0 |
| 256 | dwarpal | 90,668 | 83,916 | 102,425 | 2.122 | 15.913 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | -5.0% |
| 64 | -4.8% |
| 256 | -1.3% |

```
date_utc: 2026-12-21T19:41:38Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: 0cae636
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:base sha256:a26a0aaee478bae5c2bec3c531cdb377652c7cf691f2340ce867125ba81a1007
image_dwarpal: dwarpal:portal sha256:74db940bfb852ba805cdd5443a6b9e81d29d993f87442aa32a76164bfdea054f
```
