# Dwarpal load test

| Test | Result | Why |
|---|---|---|
| soak | **FAIL** | 0 failed, memory +2.8 MiB over the second half (73 MiB after 1 min, 75 at the end), open files 176 to 179, p99 230.69 ms |

Peak gateway memory: soak 78 MiB.

## Soak: a long run at a steady rate

| Run | Requests/s | p50 ms | p99 ms | Slowest ms | Non-200 or errors |
|---|---:|---:|---:|---:|---|
| 20 minutes | 20,000 | 1.19 | 230.69 | 524.5 | none |

| Memory after 1 min | Halfway | At the end | Second half | Peak | Open files halfway | At the end |
|---:|---:|---:|---:|---:|---:|---:|
| 72.5 MiB | 72.2 MiB | 75.0 MiB | +2.8 MiB | 78.3 MiB | 176 | 179 |

```
date_utc: 2027-01-01T22:14:29Z
cpu: Intel(R) Xeon(R) Processor @ 2.30GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v5796
oha: oha 1.17.0
dwarpal_commit: 5defa29 (with uncommitted changes in src/)
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
tests: soak
duration: 20s
p99_ms: 50
spike_connections: 2048
access_log: /dev/null
engine: pingora
```
