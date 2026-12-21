3 runs. Requests per second as median (lowest to highest); latency medians.

| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,817 | 68,498 | 70,129 | 0.056 | 7.451 | 0 |
| 16 | dwarpal-base | 75,842 | 73,511 | 82,179 | 0.182 | 0.581 | 0 |
| 16 | dwarpal | 77,986 | 73,149 | 83,803 | 0.181 | 0.560 | 0 |
| 64 | baseline | 97,769 | 95,739 | 102,125 | 0.169 | 12.242 | 0 |
| 64 | dwarpal-base | 86,047 | 77,909 | 96,893 | 0.225 | 12.267 | 0 |
| 64 | dwarpal | 90,775 | 81,639 | 93,672 | 0.194 | 12.231 | 0 |
| 256 | baseline | 108,286 | 106,838 | 119,376 | 0.598 | 13.638 | 0 |
| 256 | dwarpal-base | 100,190 | 88,511 | 109,649 | 0.646 | 16.591 | 0 |
| 256 | dwarpal | 101,978 | 87,391 | 102,182 | 0.666 | 16.660 | 0 |

| Connections | This build vs the older build (medians) |
|---:|---:|
| 16 | +2.8% |
| 64 | +5.5% |
| 256 | +1.8% |

```
date_utc: 2026-12-21T18:09:15Z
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
