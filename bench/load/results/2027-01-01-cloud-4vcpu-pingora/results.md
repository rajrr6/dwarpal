# Dwarpal load test

| Test | Result | Why |
|---|---|---|
| features | pass | 0 non-200 or errors over all 5 runs |
| capacity | pass | held up to 10,000/s |
| spike | pass | 0 failed during the spike, 0 after; p99 after 4.06 ms vs 1.99 before |
| limit | pass | let through -0.0% of the limit, 0 other answers or errors |
| reload | pass | 0 failed requests over 39 reloads |
| failover | pass | 0 of 199,989 failed (0.000%, limit 0.1%) |
| soak | **FAIL** | 0 failed, memory +50.4 MiB over the second half (79 MiB after 1 min, 128 at the end), open files 429 to 174, p99 79.45 ms |

Peak gateway memory: features 65 MiB, capacity 107 MiB, spike 280 MiB, limit 60 MiB, reload 61 MiB, failover 60 MiB, soak 129 MiB.

## Features on: what they cost

64 connections, as fast as the gateway answers.

| Run | Requests/s | p50 ms | p99 ms | Slowest ms | Non-200 or errors |
|---|---:|---:|---:|---:|---|
| Bare route (no features) | 33,975 | 1.85 | 3.36 | 14.5 | none |
| API key, rate limits, CORS, headers, access log | 28,402 | 2.21 | 3.96 | 8.9 | none |
| The same, 8 KiB answer compressed with gzip | 15,556 | 4.12 | 6.52 | 11.2 | none |
| The same, 8 KiB answer compressed with brotli | 26,475 | 2.37 | 4.20 | 11.9 | none |
| Response cache hit | 104,943 | 0.48 | 4.85 | 29.4 | none |

The full route serves 16.4% fewer requests a second than the bare one.

## Capacity: the highest rate held

Fixed rates on the full route, 512 connections, latency corrected for requests the rate should have sent. A step is held when it reaches 95% of its rate, p99 stays under 50 ms and nothing fails.

| Target/s | Achieved/s | p50 ms | p99 ms | Non-200 or errors | Held | No gateway: achieved/s | No gateway: p99 ms |
|---:|---:|---:|---:|---|---|---:|---:|
| 10,000 | 9,993 | 0.64 | 3.81 | none | yes | 9,991 | 0.80 |
| 20,000 | 19,984 | 1.60 | 120.58 | none | no | 19,980 | 2.91 |
| 40,000 | 24,269 | 2044.96 | 3899.59 | none | no | 39,965 | 4.94 |
| 60,000 | 24,026 | 2748.35 | 5930.66 | none | no | 59,913 | 32.82 |
| 80,000 | 25,742 | 3414.79 | 6725.67 | none | no | 79,926 | 363.50 |
| 100,000 | 25,696 | 3587.90 | 7358.69 | none | no | 89,359 | 956.22 |
| 120,000 | 24,601 | 3763.89 | 7871.62 | none | no | 101,271 | 1226.50 |

Capacity: **10,000 requests a second** held; the most reached in any step was 25,742.

The last two columns are the load generator calling one upstream target directly at the same rate: where it misses the rate or its p99 climbs too, the load generator is the limit, not the gateway.

## Spike: thousands of new connections at once

| Run | Requests/s | p50 ms | p99 ms | Slowest ms | Non-200 or errors |
|---|---:|---:|---:|---:|---|
| Before: 10,000/s on 64 connections | 9,997 | 0.63 | 1.99 | 7.6 | none |
| Spike: as fast as possible on 2,048 connections | 18,726 | 37.65 | 357.50 | 552.2 | none |
| After: 10,000/s on 64 connections | 9,998 | 0.55 | 4.06 | 59.9 | none |

## Rate limit under load

Route limit 2,000/s (burst 200), offered 100,040/s for 20.0 s.

| Let through | Expected | Off by | Refused (429) | Anything else |
|---:|---:|---:|---:|---|
| 40,204 | 40,206 | -0.0% | 1,960,820 | none |

## Config reloads under load

39 reloads (twice a second) while serving 20,000/s; last reload answered 200.

| Run | Requests/s | p50 ms | p99 ms | Slowest ms | Non-200 or errors |
|---|---:|---:|---:|---:|---|
| During reloads | 19,998 | 1.19 | 32.20 | 52.3 | none |

## One upstream target stopped under load

10,000/s on the bare route; one of two targets stopped a third of the way in and started again two thirds in.

| Run | Requests/s | p50 ms | p99 ms | Slowest ms | Non-200 or errors |
|---|---:|---:|---:|---:|---|
| Failover | 9,999 | 0.51 | 2.26 | 12.6 | none |

0.000% of requests failed.

## Soak: a long run at a steady rate

| Run | Requests/s | p50 ms | p99 ms | Slowest ms | Non-200 or errors |
|---|---:|---:|---:|---:|---|
| 10 minutes | 20,000 | 1.17 | 79.45 | 203.5 | none |

| Memory after 1 min | Halfway | At the end | Second half | Peak | Open files halfway | At the end |
|---:|---:|---:|---:|---:|---:|---:|
| 78.7 MiB | 78.0 MiB | 128.4 MiB | +50.4 MiB | 128.7 MiB | 429 | 174 |

```
date_utc: 2027-01-01T21:38:16Z
cpu: Intel(R) Xeon(R) Processor @ 2.30GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v5796
oha: oha 1.17.0
dwarpal_commit: 5defa29 (with uncommitted changes in src/)
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
tests: features capacity spike limit reload failover soak
duration: 20s
p99_ms: 50
spike_connections: 2048
access_log: /dev/null
engine: pingora
```
