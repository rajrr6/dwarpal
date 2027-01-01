# Protocols: 2027-01-01, 4 CPUs, commit 5defa29

## Clients that never finish a handshake

2,000 TCP connections to the HTTPS port that send nothing (a TLS slowloris), while 5,000 requests/s go over HTTPS beside them. The gateway should close them once its handshake limit is up (core engine 10 s, Pingora 60 s, fixed in Pingora) and keep serving.

- pingora: 2,000 of 2,000 closed by the gateway within 70 s; steady clients beside them 5,000/s, p99 1.1 ms
**PASS** stalled handshakes (pingora): 0 left open, 0 failed

1 of 1 passed
