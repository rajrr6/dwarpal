# Load tests

The [benchmark](../README.md) asks how fast Dwarpal is as a bare proxy next
to other gateways. These tests ask a different question: **does Dwarpal
hold up** with its features switched on, at its limit, under a sudden
rush of connections, while its config changes, while a backend dies, and
over a long run. Each test passes or fails against a stated threshold, so
the suite can gate a release.

## The tests

All load goes to [gateway.toml](gateway.toml): one upstream with two
targets (retries, a circuit breaker and 1-second health checks on), the
admin API, the metrics listener and the access log all on.

| Test | What it does | Passes when |
|---|---|---|
| `features` | 64 connections, flat out: the bare route; API key, per-key and per-IP rate limits, CORS, response headers and the access log; the same with an 8 KiB answer compressed with gzip, then with brotli; a response-cache hit | no request fails; reports what the features cost |
| `capacity` | Fixed rates (`RATES`, default 10k to 120k a second), `STEP` each (default 10 s), on 512 connections, on the full route | the highest rate held before the first miss is the capacity. A step is held when it reaches 95% of its rate, p99 stays under `P99_MS` (default 50 ms) and nothing fails |
| `spike` | 10,000 a second on 64 connections, then `SPIKE_CONNECTIONS` (default 2,048) new connections at once, flat out, then 10,000 a second again | nothing fails during or after, and p99 afterwards is back within 2x (or 5 ms) of before |
| `limit` | Far more than a route-wide limit of 2,000 a second (burst 200) | the number let through is within 5% of the limit, and the rest get 429, nothing else |
| `reload` | 20,000 a second while the config is reloaded from disk twice a second (admin API `POST /api/reload`) | no request fails and every reload succeeds |
| `failover` | 10,000 a second; one of the two targets is stopped a third of the way in and started again two thirds in | at most 0.1% of requests fail |
| `soak` | `SOAK_RATE` (default 20,000 a second) on 256 connections for `SOAK` (default 10 minutes) | nothing fails; over the second half of the run memory grows by at most 5% (or 2 MiB) and open files by at most 64 (a leak keeps growing; a pool settling steps up once and stays); p99 under `P99_MS` |

Latency at a fixed rate is corrected for coordinated omission (`oha -q
--latency-correction`): when the gateway stalls, the requests the rate
should have sent in the meantime count as slow, so a stall can't hide.

Memory, open files and threads of the gateway process are sampled from
`/proc` every second (every 5 s during the soak) into `<test>.proc.csv`.

## Run it

Needs Docker (for the two NGINX upstreams), `oha` (`cargo install oha
--locked --version 1.17.0`), Python 3, `taskset` and `curl`, on at least
4 CPUs. The gateway runs as a plain process from `target/release/dwarpal`,
pinned to CPUs 0 and 1; the upstreams share CPU 2; `oha` is on CPU 3.

```sh
cargo build --release
bench/load/run.sh                        # every test, 10-minute soak
bench/load/run.sh spike failover         # some of them
SOAK=1h SOAK_RATE=40000 bench/load/run.sh soak
RATES="50000 100000 150000" P99_MS=20 bench/load/run.sh capacity
DWARPAL_BIN=/path/to/dwarpal bench/load/run.sh   # another build
ACCESS_LOG=/tmp/access.log bench/load/run.sh      # keep the access log
```

It writes everything to `bench/load/results/<timestamp>/`: raw `oha` JSON
per run, the `/proc` samples, the gateway's metrics and admin health,
errors and stats at the end, and `results.md` with a pass or fail per
test. The script exits non-zero if any test fails.

On GitHub: Actions tab, **Load test**, **Run workflow**. The results show
on the run's page and are attached to it.

`ENGINE=pingora bench/load/run.sh` runs every test on the Pingora engine.

On a machine with more CPUs, give each part more with `GATEWAY_CPUS`,
`UPSTREAM_CPUS` and `LOADGEN_CPUS`, and set `threads` in
[gateway.toml](gateway.toml) to the number of gateway CPUs. `oha` on one
CPU tops out around 120,000 to 150,000 requests a second; past that, the
capacity test measures the load generator, not Dwarpal.

## Results: 2027-01-01, cloud container, 4 vCPU

`SOAK=30m bench/load/run.sh`, main at `8f21b70` (v0.18.0) plus the
upstream-pool fix below. **Every test passed.** Full report:
[results.md](results/2027-01-01-cloud-4vcpu/results.md), raw data beside
it.

| Test | Result |
|---|---|
| features | No failures. Full route (key, limits, CORS, headers, access log) 117,090/s against 131,796/s bare: the features cost 11% |
| capacity | 60,000/s held at p99 28 ms on 512 connections; 80,000/s was reached but p99 rose to 395 ms. Flat out, 114,603/s |
| spike | 2,048 new connections at once: 72,840/s, p99 50 ms, no failures; p99 back to 1 ms after |
| limit | Let through 40,225 against 40,224 expected (2,000/s for 20 s plus the burst of 200); the other 1.66 million got 429 |
| reload | 40 reloads in 20 s at 20,000/s: no failures |
| failover | One of two targets stopped for 6 s at 10,000/s: none of 199,988 requests failed (retries and the circuit breaker) |
| soak | 30 minutes at 20,000/s, 36 million requests: no failures, p99 1.1 ms. Memory settled at 67 MiB by minute 7 and stayed flat; open files flat |

What the numbers mean, and don't:

- **The soak found a real bug, fixed here.** On v0.18.0 as released, the
  same 30-minute soak gave 293 502s in 36 million requests (and an 8-minute
  one, 20). The core engine keeps idle upstream connections last in, first
  out. After a burst, the backend closes the ones that sat idle (NGINX's
  `keepalive_timeout`), and the next burst pops several closed ones in a
  row: the gateway gave up after two and answered 502. Now, after the first
  closed one, it opens a fresh connection. A targeted repeat (bursts of 512
  connections with a 2-second upstream keep-alive timeout) went from 540
  failures to none; `core_survives_a_pool_of_connections_the_upstream_closed`
  in [tests/gateway.rs](../../tests/gateway.rs) fails without the fix.
- **Capacity on this machine is partly the load generator's.** The
  no-gateway columns show `oha` itself missing 100,000/s with a p99 of
  2.7 s. At 80,000/s it kept p99 at 6 ms without a gateway against 395 ms
  through one, so about 60,000 to 80,000/s on 2 CPUs, at a fixed rate on
  512 connections, is Dwarpal's; dedicated hardware would pin it down.
- **Brotli was slow on small answers** (fixed since). An 8 KiB answer
  compressed with brotli served 8,872/s, with gzip 44,278/s. Brotli used a
  4 MiB window whatever the answer's size, and sets the whole window up at
  a stream's second piece: on a small answer that cost ten times the
  compressing itself. The window now fits the answer (64 KiB up to 4 MiB,
  256 KiB when the size isn't known). Since then the compressed answer in
  these tests is 8 KiB of JSON rather than repeated letters; on it, three
  runs each, brotli went from about 5,900/s (p99 20 ms) to 14,100/s
  (p99 6.6 ms), against about 25,000/s for gzip, whose answers are about
  twice as large.
- **A cache hit is slower than proxying** to this very fast local
  upstream: 74,746/s and p99 12 ms against 131,796/s bare. Against a real
  backend a hit still wins, but the hit path has room to improve; one hot
  key is one shard and one lock.
- **Reloads can stall a little.** No request failed, but p99 during
  reloads was 77 ms in this run and 1.9 ms in an earlier one; worth a look
  with more runs.
- Many keys and routes, hostile clients, HTTP/2 and gRPC, and several
  gateways are in
  [More tests](#more-tests-scale-hostile-clients-features-several-gateways);
  HTTPS, HTTP/2 and HTTP/3 from clients in
  [Encrypted traffic](#encrypted-traffic-https-http2-and-http3); the same
  tests on the Pingora engine in [The Pingora engine](#the-pingora-engine).

## Each module on its own, against other gateways

[modules.py](modules.py) starts each gateway with one module on at a
time, on one route, with the same settings on each as far as it has the
module (Kong's plugins, NGINX's directives), and loads it with `oha` on 64
connections. It prints a table and writes it to
`results/<timestamp>-modules/`.

```sh
bench/load/modules.py                    # Dwarpal, Kong, NGINX, Envoy, Traefik and APISIX
bench/load/modules.py dwarpal kong nginx
bench/load/modules.py dwarpal nginx
MODULES="bare api_key gzip" RUNS=3 bench/load/modules.py
```

2027-01-01, cloud container, 4 vCPU, main at `38db5c8`, median of 2 runs
of 8 s. n/a: the open-source build has no such module.

| Module | Dwarpal | Kong 3.9.5 | NGINX 1.29.8 |
|---|---:|---:|---:|
| No modules | 99,982/s | 40,404/s | 100,365/s |
| API key | 105,983/s | 29,788/s | 102,610/s |
| API key + per-key rate limit | 96,563/s | 10,820/s | 94,501/s |
| Per-IP rate limit | 98,191/s | 13,293/s | 90,959/s |
| Route-wide rate limit | 101,864/s | 10,923/s | 97,016/s |
| IP allow list | 99,124/s | 33,481/s | 99,693/s |
| CORS | 92,090/s | 34,624/s | 100,165/s |
| Request header changes | 102,920/s | 27,406/s | 100,427/s |
| Response header changes | 101,509/s | 33,084/s | 99,601/s |
| Path rewrite | 105,040/s | 37,453/s | 98,535/s |
| Access log | 96,251/s | 37,523/s | 104,583/s |
| OpenAPI request checks | 107,039/s | n/a | n/a |
| Response cache (hits) | 75,784/s | 39,339/s | 79,364/s |
| 8 KiB JSON, not compressed | 72,672/s | 34,503/s | 75,734/s |
| 8 KiB JSON, gzip | 22,429/s | 18,188/s | 28,065/s |
| 8 KiB JSON, brotli | 12,375/s | n/a | n/a |

No gateway failed a request. The load generator alone, straight to the
upstream, reached 114,724/s, so Dwarpal and NGINX are both near this
machine's ceiling on the small answers and within noise of each other
there (single runs swing by about 10%); this setup can't rank them. Kong
is 2.5 to 9 times behind, most on rate limits. The clear gaps for Dwarpal:
gzip (20% behind NGINX) and cache hits, which are slower than proxying to
this fast local upstream on NGINX too. p99 latencies are in
[modules.md](results/2027-01-01-cloud-4vcpu-modules/modules.md).

### All six gateways

The same table with Envoy 1.40.2, Traefik 3.8.3 and APISIX 3.21.0 added,
main with the fixes in this branch, single runs of 8 s (so about ±10%).
Each checks the key it is given (401 or 403 without it). n/a: no
open-source module for it (Envoy has no API-key filter, so its API key is
an RBAC rule on the header; APISIX's stock image doesn't load its brotli
plugin).

| Module | Dwarpal | NGINX 1.29.8 | APISIX 3.21.0 | Kong 3.9.5 | Envoy 1.40.2 | Traefik 3.8.3 |
|---|---:|---:|---:|---:|---:|---:|
| No modules | 99,837/s | 119,444/s | 42,891/s | 38,473/s | 32,947/s | 21,823/s |
| API key | 92,123/s | 81,244/s | 33,825/s | 26,538/s | 28,705/s | n/a |
| API key + per-key rate limit | 88,659/s | 106,252/s | 24,905/s | 9,835/s | n/a | n/a |
| Per-IP rate limit | 98,434/s | 97,144/s | 29,384/s | 10,240/s | 32,718/s | 20,865/s |
| Route-wide rate limit | 98,052/s | 107,163/s | 31,065/s | 11,379/s | 31,411/s | 21,884/s |
| IP allow list | 97,074/s | 99,893/s | 40,405/s | 35,001/s | 31,745/s | 20,188/s |
| CORS | 101,729/s | 81,947/s | 34,104/s | 33,929/s | 33,154/s | 21,068/s |
| Request header changes | 100,663/s | 98,605/s | 37,820/s | 26,012/s | 27,849/s | 20,472/s |
| Response header changes | 114,509/s | 105,188/s | 43,698/s | 32,129/s | 30,809/s | 21,149/s |
| Path rewrite | 105,602/s | 93,314/s | 39,301/s | 40,561/s | 35,329/s | 22,258/s |
| Access log | 107,164/s | 111,816/s | 40,792/s | 36,425/s | 30,834/s | 15,895/s |
| OpenAPI request checks | 113,487/s | n/a | n/a | n/a | n/a | n/a |
| Response cache (hits) | 75,564/s | 78,954/s | 63,297/s | 39,982/s | n/a | n/a |
| 8 KiB JSON, not compressed | 76,744/s | 74,725/s | 39,838/s | 36,096/s | 29,836/s | 21,247/s |
| 8 KiB JSON, gzip | 25,159/s | 27,644/s | 20,396/s | 20,611/s | 16,131/s | 15,817/s |
| 8 KiB JSON, brotli | 14,044/s | n/a | n/a | n/a | 12,229/s | 6,667/s |
| 8 KiB JSON, cached, gzip | 76,331/s | 27,457/s | 17,442/s | 16,244/s | n/a | n/a |
| 8 KiB JSON, cached, brotli | 68,816/s | n/a | n/a | n/a | n/a | n/a |

No gateway failed a request. The load generator alone reached 109,966/s.
Dwarpal and NGINX are both at this machine's ceiling, so the gap between
them here is noise; the others are 2.3 to 5 times behind on plain proxying
and further on rate limits (Kong). Full rows with p99 are in
[modules.md](results/2027-01-01-cloud-4vcpu-six-gateways/modules.md).

### Cached and compressed

The cache used to compress a kept answer again on every hit; now it keeps
a gzip and a brotli copy, made at the first hit that asks for each. NGINX
and Kong compress every hit. 8 KiB JSON, cached, `accept-encoding: gzip`
(or `br`), median of 3 runs of 8 s, same machine as above:

| | Dwarpal before | Dwarpal now | NGINX 1.29.8 | Kong 3.9.5 |
|---|---:|---:|---:|---:|
| Cached, gzip | 35,722/s | 80,855/s | 36,254/s | 16,758/s |
| Cached, brotli | 20,013/s | 73,453/s | n/a | n/a |

Dwarpal now serves cached gzip answers 2.2 times as fast as NGINX, and
near this machine's ceiling. Answers that aren't cached still cost about
the same on both, since both spend most of it in zlib at level 6.

## More tests: scale, hostile clients, features, several gateways

[extra.py](extra.py) runs four more parts, each on its own:

```sh
bench/load/extra.py scale       # 5,000 keys, 2,000 routes, 15,000 idle connections
bench/load/extra.py hostile     # slowloris, 10 MiB uploads, SSE and WebSockets
bench/load/extra.py features    # Redis-shared limits, JWT, plugin, tracing, HTTP/2, gRPC, AI gateway
bench/load/extra.py fleet       # two gateways and a standby: config, limits, cache, takeover
```

It needs what modules.py needs, plus `redis-server` (fleet), Python's
`websockets` (hostile) and `wasmtime` (features, to build the example
plugin). 2027-01-01, same 4 vCPU cloud container, single runs of 10 s.

### Scale

| | Before | After the fixes here |
|---|---:|---:|
| 1 API key, per-key limit | 91,457/s | 85,827/s |
| 5,000 API keys, per-key limit | 8,364/s | 103,971/s |
| 1 route | 107,192/s | 101,850/s |
| 2,000 routes, traffic spread over all | (first run hit missing routes) | 90,037/s |

- Each API key was compared in turn on every request, in constant time, so
  5,000 keys cost 11 times the work. Keys are now looked up by their
  SHA-256 in a hash map, which leaks nothing a guess could use.
- Routes were tried one by one. They are now grouped by the first path
  segment, so a request tries only the routes that could match it.
- 11,351 idle keep-alive connections stayed open at 37 KiB each (34 MiB
  before, 446 MiB with them), and 10,000 requests/s beside them kept p99
  at 2.4 ms. This machine allows 20,000 open files per process, and each
  client in the middle of a request also needs an upstream socket, so past
  about 11,000 at once the gateway ran out of sockets and 3,649 of 15,000
  got 502. 50,000 connections need a higher `ulimit -n` than this
  container has.

### Slow and hostile clients

- **Slowloris**: 2,000 connections sending a request head one byte every
  5 s were never closed, since each byte reset the 60 s idle timer. A
  request head must now arrive whole within 20 s (NGINX's
  `client_header_timeout` is the same idea); all 2,000 are now closed and
  10,000 requests/s beside them kept p99 under 3 ms.
- **Large uploads**: 10 MiB bodies, 32 at a time: 244 uploads/s
  (2.4 GB/s), none failed, gateway memory peaked at 37 MiB (bodies are
  streamed). A route with a 1 MiB limit answered every one with 413.
- **Long-lived streams**: 2,000 server-sent event streams (20 events, one a
  second) and 2,000 WebSockets (20 echoes each) at once: all complete, p99
  echo 45 ms, gateway memory 34 to 196 MiB.

### Features

| Feature, on its own | Requests/s | Share of nothing on |
|---|---:|---:|
| Nothing on (HTTP/1.1 upstream) | 95,581/s | 100% |
| API key, per-key limit, counts shared through Redis | 92,682/s | 97% |
| JWT (HS256) | 91,367/s | 96% |
| AI gateway: token counts, spend, prompt check | 80,362/s | 84% |
| HTTP/2 upstream (h2c) | 76,001/s | 80% |
| Tracing, every request sampled | 69,340/s | 73% |
| gRPC, unary calls, HTTP/2 both ways | 39,451/s | 41% |
| WebAssembly plugin (the example security-headers) | 35,367/s | 37% |

- Past 16 plugin calls at once, a call failed with 500 straight away: 2% of
  requests under this load. A call now waits for a free slot within its
  time limit; none failed after the change.
- Plugins cost the most: every call starts a fresh instance and runs on
  the blocking thread pool. Reusing instances is a follow-up.
- gRPC carries the cost of HTTP/2 on both sides and of framing each
  answer's trailers.

**Later the same day: plugins and gRPC.** Results in
`results/2027-01-01-cloud-4vcpu-plugins-grpc/`.

| | Before | After |
|---|---:|---:|
| WebAssembly plugin (security-headers) | 37,065/s, 42% of nothing on, 236 MiB | 91,927/s, 79%, 40 MiB |
| gRPC, h2load, 10 calls at once per connection | 63,600/s (3 runs) | 71,800/s (3 runs); NGINX alone: 72,130/s |

- **Plugins**: the plugin itself took 3 us a call, but handing the call to
  the blocking pool and back took 40 us. A call now starts on the serving
  thread with a slice of fuel (`plugins::INLINE_FUEL`, 100,000 for the
  route's plugins together, at most about 0.3 ms); only one that needs more
  runs again on the pool. The pool's threads were also most of the memory.
- **gRPC was not being measured**: the route's prefix `/grpc.` never
  matched `/grpc.Echo/Say` (prefixes match whole path segments), so the
  41% was the gateway answering "no route" (HTTP 200, `grpc-status: 12`),
  and the NGINX stand-in answered POST with 405. Both are fixed here.
- That showed a real bug: when an HTTP/2 upstream sent a gRPC answer with a
  `content-length` (NGINX serving a file does), the core engine framed it
  by length and dropped the trailers, so the client never got
  `grpc-status`. A gRPC answer is now always chunked. Test:
  `tests/grpc.rs` (`/test.Echo/Sized`).
- The oha row (about 45-50k/s) is oha's own HTTP/2 client limit on one
  CPU; h2load is the fair measure. Through the gateway, gRPC now runs level
  with NGINX answering the calls itself (the upstream, on one CPU, is the
  limit here). The gateway's CPU went to copying each call's large task
  state when it was spawned and finished (7% in perf); that state is now
  boxed: +13%.

### Several gateways

Site main: gateways main1 and main2 with one Redis; site dr: gateway dr1
with its own Redis, the standby. All on the same 2 CPUs, one thread each.

- **Config**: 10 route changes on main1, while each gateway served
  8,000 requests/s: main2 served each new route within 1.0 s and dr1
  within 0.1 s. No request failed.
- **Shared rate limit**: one key limited to 1,000/s, offered 3,000/s on
  each of main1 and main2: 1,012/s got through in all.
- **Shared cache**: 2,000 pages fetched once through main1 were all hits
  on main2 (104,104/s reading them there).
- **Standby takeover**: while dr1 served 10,000 requests/s, site main (both
  gateways and its Redis) was stopped and dr1 promoted with `dwarpal
  cluster promote`. dr1 took a config change 0.4 s after the loss, and
  none of its requests failed (p99 2.9 ms).

## Encrypted traffic: HTTPS, HTTP/2 and HTTP/3

[protocols.py](protocols.py) starts the core engine, the Pingora engine
and NGINX (as a TLS proxy, 2 workers) side by side, each with an HTTPS
listener and its own ports, and loads one at a time:

```sh
bench/load/protocols.py                 # every part
bench/load/protocols.py speed           # requests/s per protocol
bench/load/protocols.py handshakes      # new TLS connections a second, CPU per handshake
bench/load/protocols.py download        # 1 MiB answers per protocol
bench/load/protocols.py spike hostile   # a rush of TLS clients; clients that never finish a handshake
SOAK=30m bench/load/protocols.py soak   # HTTPS, HTTP/2 and HTTP/3 at once
ENGINES=core NO_NGINX=1 bench/load/protocols.py speed
```

It needs what modules.py needs, `openssl` (for a throwaway P-256
certificate), and `oha` built with HTTP/3: `cargo install oha --locked
--version 1.17.0 --features http3`.

| Test | Passes when |
|---|---|
| `speed` | no request fails through Dwarpal over HTTP/1.1, HTTPS, h2c, HTTP/2 over TLS and HTTP/3, on many connections and on one |
| `handshakes` | no new connection fails, and the CPU each costs the gateway is at most 1.5 times NGINX's |
| `download` | no 1 MiB answer fails, on any protocol |
| `spike` | 2,048 new TLS clients at once, beside 5,000 requests/s over HTTPS: nothing fails |
| `hostile` | 2,000 connections that never send a TLS hello are all closed once the handshake limit is up (core 10 s, Pingora 60 s), and 5,000 requests/s beside them don't fail |
| `soak` | 5,000 requests/s each over HTTPS, HTTP/2 and HTTP/3 (core only) plus 50 new TLS connections a second: nothing fails; memory over the second half grows at most 5% (or 2 MiB) and open files at most 64 |

### Results: 2027-01-01, cloud container, 4 vCPU

Every part passed after the fix below. Single runs of 10 s; raw tables in
[protocols.md](results/2027-01-01-cloud-4vcpu-protocols/protocols.md)
(its one failure is Pingora's stalled handshakes, held for 20 s against
Pingora's fixed 60 s limit; the rerun past the limit passed:
[hostile-pingora-60s.md](results/2027-01-01-cloud-4vcpu-protocols/hostile-pingora-60s.md)),
and the soak in [soak.md](results/2027-01-01-cloud-4vcpu-protocols/soak.md).

| Requests a second, small answers | Core | Pingora | NGINX 1.29.8 |
|---|---:|---:|---:|
| HTTP/1.1, cleartext | 105,161/s | 39,278/s | n/a |
| HTTP/1.1 over TLS | 109,137/s | 37,076/s | 99,828/s |
| HTTP/2 cleartext (h2c), 16 connections x 8 streams | 114,714/s | 46,529/s | n/a |
| HTTP/2 over TLS, 16 connections x 8 streams | 114,730/s | 41,765/s | 127,354/s |
| HTTP/2 over TLS, 1 connection x 128 streams | 64,582/s | 46,864/s | 46,051/s |
| HTTP/3, 16 connections x 8 streams | 82,849/s | n/a | n/a |
| HTTP/3, 1 connection x 128 streams | 45,716/s | n/a | n/a |
| **New TLS connection per request** | 5,357/s, 189 us CPU each | 4,663/s, 276 us | 3,893/s, 469 us |
| 1 MiB answers, HTTPS | 2,107 MiB/s | 2,230 MiB/s | 2,310 MiB/s |
| 1 MiB answers, HTTP/2 over TLS | 1,389 MiB/s | 1,531 MiB/s | 1,249 MiB/s |
| 1 MiB answers, HTTP/3 | 910 MiB/s | n/a | n/a |

No request failed through either engine. The load generator is at its
one-CPU ceiling around 110,000 to 130,000/s, so core and NGINX are within
noise of each other on small answers; on one HTTP/2 connection with many
streams the core engine is 40% ahead.

- **New HTTPS connections cost twice NGINX's CPU, fixed here.** Before,
  the core engine managed 1,905 new connections a second on 2 CPUs
  (about 1 ms of CPU each) against NGINX's 3,999 on one. A profile showed
  three quarters of the time in P-384 key exchange. rustls 0.23.49 ranks
  P-384 above X25519 whatever order the server lists them in, so every
  client that lists P-384 (browsers, curl, OpenSSL, oha all do) got it,
  and ring's P-384 is slow. The HTTPS listener now offers X25519 and P-256
  only, by default; `[server.tls] key_exchange` adds `"p384"` back for
  clients that need it. New connections went to 5,357/s at 189 us each,
  2.5 times less CPU than NGINX. `https_picks_x25519_not_p384` in
  [src/certs.rs](../../src/certs.rs) fails without the fix. Dwarpal's own
  TLS to upstreams now offers X25519 first as well (a rustls client sends
  a key share only for its first group).
- **Rush of TLS clients**: 2,048 new TLS clients at once, beside 5,000
  requests/s over HTTPS: nothing failed on either engine. The steady
  clients' p99 rose to 0.4 s on the core engine while the handshakes were
  done, and to 8 s on Pingora, which was past its capacity (the rush alone
  ran at 24,000/s).
- **Stalled handshakes**: 2,000 connections that send nothing were all
  closed after 10 s on the core engine and after 60 s on Pingora, whose
  handshake limit is fixed in Pingora itself (NGINX's
  `client_header_timeout` is 60 s by default too). Requests beside them
  kept p99 under 1.5 ms. On Pingora this is a documented exposure, not
  fixed: a slow-handshake flood holds each socket for a minute.
- **Soak**, 5 minutes per engine, 15,000 requests/s across HTTPS, HTTP/2
  and HTTP/3 plus 50 new TLS connections a second: 4.5 million requests
  on the core engine and 3 million on Pingora, none failed, p99 2.6 ms or
  less, memory flat (core 56 to 58 MiB, Pingora 53 to 52 MiB).

## The Pingora engine

`ENGINE=pingora bench/load/run.sh`, same machine, with the fix above.
Report: [results.md](results/2027-01-01-cloud-4vcpu-pingora/results.md).

| Test | Pingora | Core (above) |
|---|---|---|
| features | No failures. Bare 33,975/s, full route 28,402/s, cache hit 104,943/s | bare 131,796/s, full 117,090/s |
| capacity | 10,000/s held (p99 3.8 ms); 20,000/s reached with p99 121 ms; flat out about 25,000/s on 512 connections | 60,000/s held |
| spike | 2,048 new connections at once: 18,726/s, no failures; p99 back to 4 ms after | 72,840/s |
| limit | 40,204 let through against 40,206 expected | the same |
| reload | 39 reloads at 20,000/s, no failures, p99 32 ms | no failures |
| failover | none of 199,989 failed | none failed |
| soak | 20 minutes at 20,000/s, 24 million requests: none failed; memory flat (72 to 75 MiB); but p99 231 ms (fails the 50 ms bar) | p99 1.1 ms |

What this says about Pingora:

- **It holds up: nothing failed in any test.** Limits, reloads, failover
  and the upstream pool all work as on the core engine.
- **It can't keep latency low at 20,000/s** with the features on, on 2
  CPUs: that is 70% of its capacity, and p99 was 79 ms over 10 minutes and
  231 ms over 20 ([soak-20m.md](results/2027-01-01-cloud-4vcpu-pingora/soak-20m.md)).
  An earlier 10-minute soak grew 50 MiB between minutes 5 and 8, during
  such a slow patch, then stayed flat; the 20-minute one stayed within
  3 MiB, so it is a pool growing under queueing, not a leak.
- **It is about 2.5 to 3.5 times slower than the core engine** on the
  same 2 CPUs, on cleartext and TLS alike. A profile shows no single hot
  spot: the time is spread over Pingora's per-request framework and
  wake-ups between its threads. Turning `work_stealing` off gave 26% more
  (37,566 to 47,342/s) but leaves load uneven on the threads. The core
  engine stays the default; Pingora is for those who want its code base.
- Its gzip uses level 6 (15,556/s on the 8 KiB answer), and it doesn't
  compress with brotli (Pingora 0.9 ends a brotli stream without its last
  block), which is why its brotli row is faster than gzip.

