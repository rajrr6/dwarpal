# extra.py, 2027-01-01, cloud container, 4 vCPU

Raw output of each part. The plugin row in Features is from before the plugin fix (after it: 35,367/s, none failed).

## Scale

| API keys in the config | Requests/s with a per-key limit | Memory | Other keys tried |
|---|---:|---:|---:|
| 1 key | 85,827/s, p99 12.3 ms | 38 MiB | n/a |
| 5,000 keys | 103,971/s, p99 6.1 ms | 52 MiB | 16, 0 failed |

| Routes | Requests/s | Memory |
|---|---:|---:|
| 1 route | 101,850/s, p99 12.2 ms | 38 MiB |
| 2,000 routes, spread over all | 90,037/s, p99 12.3 ms | 55 MiB |

Open connections: 11,351 of 15,000 opened and answered, 11,351 still open after the load (the gateway closes connections idle for 60 s). Memory 34 MiB before, 446 MiB with them open (37.2 KiB each). 10,000/s alongside: 9,998/s, p99 2.4 ms (without them: 9,997/s, p99 2.0 ms).

### Before the request head deadline

## Slow and hostile clients

Slowloris: 2,000 connections sending one byte of a request head every 5 s. After 80 s the gateway had closed 0 of them; 2,000 were still open. Normal traffic at 10,000/s: 9,998/s, p99 3.7 ms before, 9,997/s, p99 1.1 ms during, 9,993/s, p99 2.3 ms after 80 s.

Large uploads: 10 MiB bodies, 32 at a time: 244.0 uploads/s (2,440 MiB/s), p99 823 ms, 0 failed; gateway memory peaked at 37 MiB (bodies are streamed, not held). On a route with a 1 MiB limit: {'413': 157} in 5,079/s.

Server-sent events: 2,000 of 2,000 streams got all 20 events (one a second); 0 broke. WebSockets: 2,000 of 2,000 connections echoed 20 messages each, p99 round trip 45.5 ms; 0 broke. Gateway memory 34 MiB before, 196 MiB with all streams open.

### After it

## Slow and hostile clients

Slowloris: 2,000 connections sending one byte of a request head every 5 s. After 80 s the gateway had closed 2,000 of them; 0 were still open. Normal traffic at 10,000/s: 9,996/s, p99 2.7 ms before, 9,997/s, p99 2.6 ms during, 9,992/s, p99 2.9 ms after 80 s.

Large uploads: 10 MiB bodies, 32 at a time: 223.8 uploads/s (2,238 MiB/s), p99 604 ms, 0 failed; gateway memory peaked at 38 MiB (bodies are streamed, not held). On a route with a 1 MiB limit: {'413': 83} in 5,370/s.

Server-sent events: 2,000 of 2,000 streams got all 20 events (one a second); 0 broke. WebSockets: 2,000 of 2,000 connections echoed 20 messages each, p99 round trip 57.5 ms; 0 broke. Gateway memory 34 MiB before, 194 MiB with all streams open.

## Features under load

Each one on its own, at the most this machine can send (64 connections, 10s), next to the same gateway with nothing on.

| Feature | Requests/s | vs nothing on | Memory |
|---|---:|---:|---:|
| Nothing on (HTTP/1.1 upstream) | 95,581/s, p99 10.3 ms | 100% | 36 MiB |
| API key, per-key limit, counts shared through Redis | 92,682/s, p99 8.3 ms | 97% | 36 MiB |
| JWT (HS256) | 91,367/s, p99 3.9 ms | 96% | 36 MiB |
| WebAssembly plugin (security-headers) | 31,082/s, p99 5.7 ms, 5954 failed ({'200': 304872, '500': 5954} {}) | 33% | 184 MiB |
| Tracing, every request sampled | 69,340/s, p99 3.4 ms | 73% | 43 MiB |
| HTTP/2 upstream (h2c) | 76,001/s, p99 2.6 ms | 80% | 40 MiB |
| gRPC, unary calls, HTTP/2 both ways | 39,451/s, p99 16.4 ms | 41% | 59 MiB |
| AI gateway: token counts, spend, prompt check | 80,362/s, p99 2.6 ms | 84% | 41 MiB |

## Several gateways: one site of two, and a standby site

Site main: gateways main1 and main2 with store A. Site dr: gateway dr1 with store B, the standby. All three gateways share CPUs 0 and 1 (one thread each), so the numbers are what one small machine gives, not a fleet's.

Config changes: 10 route changes on main1 while each gateway took 8,000 requests/s. main2 served each new route 1.0 s after the change at most (10 of 10), dr1 0.1 s at most (10 of 10). Traffic meanwhile: main1 7,999/s, p99 3.5 ms; main2 7,999/s, p99 3.4 ms; dr1 7,997/s, p99 3.3 ms.

Shared rate limit: one key limited to 1,000 requests/s, offered 3,000/s on each of main1 and main2. Together they let through 1,012/s (one gateway alone would have let 1,000/s through on each, 2,000/s in all); the rest got 429. main1: {'200': 11968, '429': 48029}; main2: {'200': 8266, '429': 51728}.

Shared cache: 2,000 pages fetched once through main1. main2 had copies of all of them 0.0 s later
and answered 2,000 of the 2,000 from its cache without asking the upstream.
Reading those pages through main2 at full speed: 104,104/s, p99 12.3 ms.

Failover: while dr1 took 10,000 requests/s, site main (both gateways and store A) was stopped and dr1 promoted with `dwarpal cluster promote` (0.1 s after the loss; exit 0). dr1 took a change 0.4 s after the loss and served it 0.0 s later. dr1's traffic through it all: 9,999/s, p99 2.9 ms. (Traffic sent to main1 failed once it was gone, as expected: 124,948 of 149,996.)

