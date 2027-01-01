# Dwarpal load test

| Test | Result | Why |
|---|---|---|
| features | pass | 0 non-200 or errors over all 5 runs |
| capacity | pass | held up to 60,000/s |
| spike | pass | 0 failed during the spike, 0 after; p99 after 1.02 ms vs 0.52 before |
| limit | pass | let through +0.0% of the limit, 0 other answers or errors |
| reload | pass | 0 failed requests over 40 reloads |
| failover | pass | 0 of 199,988 failed (0.000%, limit 0.1%) |
| soak | pass | 0 failed, memory +0.0 MiB over the second half (56 MiB after 1 min, 67 at the end), open files 1324 to 1068, p99 1.13 ms |

Peak gateway memory: features 116 MiB, capacity 73 MiB, spike 145 MiB, limit 44 MiB, reload 46 MiB, failover 46 MiB, soak 67 MiB.

## Features on: what they cost

64 connections, as fast as the gateway answers.

| Run | Requests/s | p50 ms | p99 ms | Slowest ms | Non-200 or errors |
|---|---:|---:|---:|---:|---|
| Bare route (no features) | 131,796 | 0.36 | 4.19 | 28.4 | none |
| API key, rate limits, CORS, headers, access log | 117,090 | 0.46 | 2.29 | 24.6 | none |
| The same, 8 KiB answer compressed with gzip | 44,278 | 1.45 | 2.98 | 18.2 | none |
| The same, 8 KiB answer compressed with brotli | 8,872 | 7.00 | 14.18 | 25.0 | none |
| Response cache hit | 74,746 | 0.20 | 12.40 | 31.8 | none |

The full route serves 11.2% fewer requests a second than the bare one.

## Capacity: the highest rate held

Fixed rates on the full route, 512 connections, latency corrected for requests the rate should have sent. A step is held when it reaches 95% of its rate, p99 stays under 50 ms and nothing fails.

| Target/s | Achieved/s | p50 ms | p99 ms | Non-200 or errors | Held | No gateway: achieved/s | No gateway: p99 ms |
|---:|---:|---:|---:|---|---|---:|---:|
| 10,000 | 9,992 | 0.21 | 0.62 | none | yes | 9,993 | 0.31 |
| 20,000 | 19,982 | 0.31 | 0.91 | none | yes | 19,985 | 0.43 |
| 40,000 | 39,968 | 0.51 | 2.93 | none | yes | 39,976 | 0.69 |
| 60,000 | 59,959 | 0.71 | 28.26 | none | yes | 59,963 | 11.19 |
| 80,000 | 79,938 | 31.14 | 395.33 | none | no | 79,956 | 6.07 |
| 100,000 | 95,239 | 65.04 | 535.82 | none | no | 72,239 | 2684.54 |
| 120,000 | 114,603 | 37.85 | 431.20 | none | no | 119,883 | 103.19 |

Capacity: **60,000 requests a second** held; the most reached in any step was 114,603.

The last two columns are the load generator calling one upstream target directly at the same rate: where it misses the rate or its p99 climbs too, the load generator is the limit, not the gateway.

## Spike: thousands of new connections at once

| Run | Requests/s | p50 ms | p99 ms | Slowest ms | Non-200 or errors |
|---|---:|---:|---:|---:|---|
| Before: 10,000/s on 64 connections | 9,997 | 0.20 | 0.52 | 5.1 | none |
| Spike: as fast as possible on 2,048 connections | 72,840 | 30.16 | 49.98 | 104.8 | none |
| After: 10,000/s on 64 connections | 9,998 | 0.24 | 1.02 | 6.4 | none |

## Rate limit under load

Route limit 2,000/s (burst 200), offered 84,939/s for 20.0 s.

| Let through | Expected | Off by | Refused (429) | Anything else |
|---:|---:|---:|---:|---|
| 40,225 | 40,224 | +0.0% | 1,659,526 | none |

## Config reloads under load

40 reloads (twice a second) while serving 20,000/s; last reload answered 200.

| Run | Requests/s | p50 ms | p99 ms | Slowest ms | Non-200 or errors |
|---|---:|---:|---:|---:|---|
| During reloads | 19,998 | 0.36 | 77.40 | 159.9 | none |

## One upstream target stopped under load

10,000/s on the bare route; one of two targets stopped a third of the way in and started again two thirds in.

| Run | Requests/s | p50 ms | p99 ms | Slowest ms | Non-200 or errors |
|---|---:|---:|---:|---:|---|
| Failover | 9,999 | 0.28 | 1.19 | 6.6 | none |

0.000% of requests failed.

## Soak: a long run at a steady rate

| Run | Requests/s | p50 ms | p99 ms | Slowest ms | Non-200 or errors |
|---|---:|---:|---:|---:|---|
| 30 minutes | 20,000 | 0.33 | 1.13 | 264.7 | none |

| Memory after 1 min | Halfway | At the end | Second half | Peak | Open files halfway | At the end |
|---:|---:|---:|---:|---:|---:|---:|
| 55.9 MiB | 67.3 MiB | 67.3 MiB | +0.0 MiB | 67.4 MiB | 1324 | 1068 |

```
date_utc: 2027-01-01T12:49:50Z
cpu: Intel(R) Xeon(R) Processor @ 2.30GHz
cpus: 4
memory: 15Gi
kernel: 6.18.44-fc-v5796
oha: oha 1.17.0
dwarpal: unknown
dwarpal_commit: 8f21b70
gateway_cpus: 0,1
upstream_cpus: 2
loadgen_cpus: 3
tests: features capacity spike limit reload failover soak
duration: 20s
p99_ms: 50
spike_connections: 2048
access_log: /dev/null
```
