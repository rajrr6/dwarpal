| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 70,265 | 0.057 | 6.269 | 0 | n/a | n/a |
| 16 | dwarpal-base | 81,217 | 0.174 | 0.567 | 0 | 20.0 | 15.8 |
| 16 | dwarpal | 83,549 | 0.168 | 0.578 | 0 | 21.6 | 15.9 |
| 64 | baseline | 98,754 | 0.167 | 12.239 | 0 | n/a | n/a |
| 64 | dwarpal-base | 93,062 | 0.181 | 12.194 | 0 | 20.0 | 15.8 |
| 64 | dwarpal | 98,171 | 0.171 | 12.204 | 0 | 21.6 | 15.9 |
| 256 | baseline | 112,775 | 0.587 | 16.389 | 0 | n/a | n/a |
| 256 | dwarpal-base | 104,890 | 0.606 | 16.650 | 0 | 29.3 | 15.8 |
| 256 | dwarpal | 106,176 | 0.598 | 16.651 | 0 | 33.1 | 15.9 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2026-12-21T18:47:28Z
cpu: Intel(R) Xeon(R) Processor @ 2.10GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v3140
docker: 29.10.1
oha: oha 1.17.0
dwarpal_commit: c39d63c
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 20s
concurrency: 16 64 256
scheme: http
image_dwarpal-base: dwarpal:base sha256:cf3cbdb8d4c93c70c01acc4033d9962aeea47c31d64dd9e2e9fc65e48c773d25
image_dwarpal: dwarpal:bench sha256:bd2da5d7ba92e1cdba5a56d44d1875b2aae795fabf6a66a72187e9e23f46e12d
```
