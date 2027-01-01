# Dwarpal load test

| Test | Result | Why |
|---|---|---|
| soak | **FAIL** | 0 failed, memory +0.3 MiB over the second half (54 MiB after 1 min, 59 at the end), open files 833 to 847, p99 81.02 ms |

Peak gateway memory: soak 61 MiB.

## Soak: a long run at a steady rate

| Run | Requests/s | p50 ms | p99 ms | Slowest ms | Non-200 or errors |
|---|---:|---:|---:|---:|---|
| 120 minutes | 20,000 | 0.61 | 81.02 | 323.6 | none |

| Memory after 1 min | Halfway | At the end | Second half | Peak | Open files halfway | At the end |
|---:|---:|---:|---:|---:|---:|---:|
| 54.5 MiB | 58.2 MiB | 58.6 MiB | +0.3 MiB | 60.7 MiB | 833 | 847 |

```
date_utc: 2027-01-01T19:53:21Z
cpu: Intel(R) Xeon(R) Processor @ 2.30GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v5796
oha: oha 1.17.0
dwarpal_commit: 833e31b
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
tests: soak
duration: 20s
p99_ms: 50
spike_connections: 2048
access_log: /dev/null
```
