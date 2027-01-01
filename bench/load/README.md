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
- Not covered yet: the Pingora engine, HTTP/2 and gRPC upstreams, TLS to
  clients, and many distinct API keys.

## Each module on its own, against Kong and NGINX

[modules.py](modules.py) starts each gateway with one module on at a
time, on one route, with the same settings on each as far as it has the
module (Kong's plugins, NGINX's directives), and loads it with `oha` on 64
connections. It prints a table and writes it to
`results/<timestamp>-modules/`.

```sh
bench/load/modules.py                    # Dwarpal, Kong 3.9.5 and NGINX 1.29.8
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
