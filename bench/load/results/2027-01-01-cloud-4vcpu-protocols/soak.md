# Protocols: 2027-01-01, 4 CPUs, commit 5defa29

## Soak: HTTPS, HTTP/2 and HTTP/3 at once

5,000 requests/s each over HTTP/1.1 over TLS (64 connections), HTTP/2 (16 x 4) and, on the core engine, HTTP/3 (16 x 4), for 5m; plus 50 new TLS connections a second. Memory and open files are sampled every 5 s; over the second half memory may grow by at most 5% (or 2 MiB) and open files by at most 64.

- core, https: 5,000/s, p99 2.0 ms (1,499,999 answered)
- core, h2: 5,000/s, p99 2.4 ms (1,499,992 answered)
- core, new_tls: 50/s, p99 4.3 ms (15,000 answered)
- core, h3: 5,000/s, p99 2.6 ms (1,499,986 answered)
- core: memory 56 -> 58 MiB over the second half (peak 59), open files 269 -> 249
**PASS** soak (core): 0 failed, memory +1.2 MiB, open files -20

- pingora, https: 5,000/s, p99 1.6 ms (1,499,995 answered)
- pingora, h2: 5,000/s, p99 1.8 ms (1,499,995 answered)
- pingora, new_tls: 50/s, p99 3.2 ms (15,000 answered)
- pingora: memory 53 -> 52 MiB over the second half (peak 54), open files 197 -> 121
**PASS** soak (pingora): 0 failed, memory +-0.5 MiB, open files -76

2 of 2 passed
