| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 98,515 | 0.042 | 1.975 | 0 | n/a | n/a |
| 16 | dwarpal | 101,389 | 0.137 | 0.385 | 0 | 30.8 | 26.3 |
| 16 | nginx | 88,640 | 0.153 | 0.518 | 0 | 18.3 | 16.8 |
| 16 | kong | 41,354 | 0.367 | 1.081 | 0 | 301.7 | 173.8 |
| 16 | envoy | 35,425 | 0.431 | 0.784 | 0 | 18.9 | 15.0 |
| 16 | traefik | 24,568 | 0.520 | 4.552 | 0 | 46.2 | 17.0 |
| 16 | apisix | 58,895 | 0.241 | 0.626 | 0 | 90.8 | 70.5 |
| 64 | baseline | 131,820 | 0.125 | 12.178 | 0 | n/a | n/a |
| 64 | dwarpal | 121,323 | 0.191 | 10.205 | 0 | 44.0 | 26.3 |
| 64 | nginx | 122,179 | 0.172 | 10.605 | 0 | 20.8 | 16.8 |
| 64 | kong | 41,773 | 1.446 | 3.365 | 0 | 304.2 | 173.8 |
| 64 | envoy | 45,943 | 1.361 | 2.134 | 0 | 28.6 | 15.0 |
| 64 | traefik | 28,607 | 1.941 | 8.120 | 0 | 91.8 | 17.0 |
| 64 | apisix | 66,700 | 0.901 | 2.094 | 0 | 94.0 | 70.5 |
| 256 | baseline | 148,871 | 0.432 | 12.709 | 0 | n/a | n/a |
| 256 | dwarpal | 126,139 | 0.576 | 13.197 | 0 | 44.0 | 26.3 |
| 256 | nginx | 120,107 | 0.911 | 13.189 | 0 | 21.8 | 16.8 |
| 256 | kong | 41,938 | 5.587 | 14.010 | 0 | 304.0 | 173.8 |
| 256 | envoy | 34,338 | 7.023 | 12.281 | 0 | 29.6 | 15.0 |
| 256 | traefik | 25,571 | 9.065 | 23.642 | 0 | 109.1 | 17.0 |
| 256 | apisix | 60,869 | 4.037 | 7.610 | 0 | 96.5 | 70.5 |

Baseline is the load generator calling the upstream directly: the ceiling for this machine.

```
date_utc: 2027-01-01T08:53:32Z
cpu: Intel(R) Xeon(R) Processor @ 2.30GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v5796
docker: 29.10.2
oha: oha 1.17.0
dwarpal_commit: 0e10e1e
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
duration: 15s
concurrency: 16 64 256
scheme: http
image_dwarpal: dwarpal:bench sha256:4a4582fa59a6c3eb0db7b7988692f12b4484978716b28afd8c07399023433360
image_nginx: nginx:1.29.8 sha256:1881968aff6f7cdcc4b888c00a11f4ce241ad7ec957e0cb4a9e19e93a3ff87ea
image_kong: kong/kong:3.9.5 sha256:4bbd3148c708da48a8495bc75d86b4863e62ca056b9f22d6ff52e982a2446da1
image_envoy: envoyproxy/envoy:v1.40.2 sha256:8de97e654644827d62afdbf7e1d3dc9fee01a8690d410dd1c63a30dc6b6cecbb
image_traefik: traefik:v3.8.3 sha256:1b619d8d1a5b81c0669c88bb131d09e8fbf578f5105e6d4bc516121ef7db0a09
image_apisix: apache/apisix:3.21.0-debian sha256:1741a8e1186e5c39ea10e6b4fb3e682534d1705efb8328195de5b41ad0657380
```
