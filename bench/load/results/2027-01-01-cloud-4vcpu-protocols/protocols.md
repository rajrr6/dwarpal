# Protocols: 2027-01-01, 4 CPUs, commit 5defa29

## Requests a second, per protocol

Small answers (3 bytes), flat out for 10s.

| Protocol | core | pingora | nginx |
|---|---:|---:|---:|
| HTTP/1.1, cleartext | 105,161/s, p99 11.5 ms | 39,278/s, p99 2.8 ms | n/a |
| HTTP/1.1 over TLS | 109,137/s, p99 11.7 ms | 37,076/s, p99 2.9 ms | 99,828/s, p99 11.2 ms |
| HTTP/2 cleartext (h2c), 16 connections x 8 streams | 114,714/s, p99 2.6 ms | 46,529/s, p99 4.8 ms | n/a |
| HTTP/2 over TLS, 16 connections x 8 streams | 114,730/s, p99 2.7 ms | 41,765/s, p99 5.3 ms | 127,354/s, p99 6.6 ms |
| HTTP/2 over TLS, 1 connection x 128 streams | 64,582/s, p99 3.2 ms | 46,864/s, p99 4.5 ms | 46,051/s, p99 6.4 ms |
| HTTP/3 over QUIC, 16 connections x 8 streams | 82,849/s, p99 3.5 ms | n/a | n/a |
| HTTP/3 over QUIC, 1 connection x 128 streams | 45,716/s, p99 4.9 ms | n/a | n/a |

**PASS** speed: 0 requests failed through Dwarpal

## New TLS connections

Each request on a new connection (full TLS 1.3 handshake, no resumption), 64 at a time. CPU is the gateway's, over the run; oha on its one CPU does the client half of every handshake, so the rate can be its limit: CPU per handshake is the number to compare.

| | New connections/s | p99 | Gateway CPU | CPU per connection |
|---|---:|---:|---:|---:|
| core | 5,357/s | 28.3 ms | 101% | 189 us |
| pingora | 4,663/s | 30.0 ms | 129% | 276 us |
| nginx | 3,893/s | 43.9 ms | 182% | 469 us |

**PASS** handshakes: 0 failed; most CPU per new connection 276 us against NGINX's 469 us (at most 1.5x passes)

## 1 MiB answers

Throughput with large answers, where HTTP/2 and HTTP/3 flow control windows matter. 16 requests at a time (HTTP/2 and HTTP/3: 4 connections x 4 streams).

| Protocol | core | pingora | nginx |
|---|---:|---:|---:|
| HTTP/1.1, cleartext | 3,195 MiB/s (3,197/s) | 2,952 MiB/s (2,954/s) | n/a |
| HTTP/1.1 over TLS | 2,107 MiB/s (2,109/s) | 2,230 MiB/s (2,232/s) | 2,310 MiB/s (2,312/s) |
| HTTP/2 over TLS | 1,389 MiB/s (1,390/s) | 1,531 MiB/s (1,533/s) | 1,249 MiB/s (1,250/s) |
| HTTP/2 over TLS, 1 connection x 16 | 1,290 MiB/s (1,292/s) | 1,143 MiB/s (1,144/s) | 731 MiB/s (732/s) |
| HTTP/3 | 910 MiB/s (911/s) | n/a | n/a |

**PASS** download: 0 downloads failed through Dwarpal

## A rush of TLS clients

5,000 requests/s over HTTPS on 64 connections, while 2,048 new TLS clients connect at once and go flat out for 10 s.

- core: rush 54,577/s, p99 69.6 ms; steady clients beside it 4,999/s, p99 432.5 ms
**PASS** spike (core): 0 failed

- pingora: rush 24,349/s, p99 424.1 ms; steady clients beside it 4,999/s, p99 8365.9 ms
**PASS** spike (pingora): 0 failed

## Clients that never finish a handshake

2,000 TCP connections to the HTTPS port that send nothing (a TLS slowloris), held 20 s, while 5,000 requests/s go over HTTPS beside them. The gateway should close them (Dwarpal's TLS handshake limit is 10 s) and keep serving.

- core: 2,000 of 2,000 closed by the gateway within 20 s; steady clients beside them 4,999/s, p99 0.9 ms
**PASS** stalled handshakes (core): 0 left open, 0 failed

- pingora: 0 of 2,000 closed by the gateway within 20 s; steady clients beside them 4,999/s, p99 1.3 ms
**FAIL** stalled handshakes (pingora): 2000 left open, 0 failed

6 of 7 passed; failed: stalled handshakes (pingora)

_Note: this run held stalled connections for 20 s, less than Pingora's fixed 60 s handshake limit, hence its one failure. The rerun with a hold past each engine's limit passed: [hostile-pingora-60s.md](hostile-pingora-60s.md)._
