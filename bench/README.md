# Benchmarks: Dwarpal, NGINX and Kong

A repeatable test of Dwarpal against NGINX open source and Kong open source,
each in front of the same upstream on the same machine.

## What is measured

- One route, `GET /api/`, proxied to one upstream that returns `ok`.
- No auth, no rate limits, no plugins, access logs off, keep-alive to the
  upstream on. Each gateway runs 2 worker processes or threads.
- For each gateway and each concurrency level (16, 64, 256 connections):
  5 s warm-up, then 20 s of load with [oha](https://github.com/hatoo/oha).
- Reported: requests per second, p50 and p99 latency, non-200 responses or
  errors, and peak and idle memory from `docker stats`.
- **Baseline:** the load generator calling the upstream directly. That is the
  ceiling of the machine: no gateway can go faster.

Every service uses host networking (no Docker proxy in the path) and is
pinned to its own CPUs: gateway on CPUs 0 and 1, upstream on CPU 2, load
generator on CPU 3. Only one gateway runs at a time.

| Gateway | Image | Config |
|---|---|---|
| Dwarpal | built from this repository | [configs/dwarpal.toml](configs/dwarpal.toml) |
| NGINX | `nginx:1.29.8-alpine` (stock) | [configs/nginx.conf](configs/nginx.conf) |
| Kong | `kong/kong:3.9.1` (stock, Apache-2.0, DB-less) | [configs/kong.yml](configs/kong.yml) and the environment in [docker-compose.yml](docker-compose.yml) |
| Upstream | `nginx:1.29.8-alpine` (stock) | [configs/upstream.conf](configs/upstream.conf) |

## Run it

Needs Docker with Compose, `oha` (`cargo install oha`), Python 3 and
`taskset`, on a machine with at least 4 CPUs.

```sh
bench/run.sh                          # all three
bench/run.sh dwarpal nginx            # some of them
bench/run.sh dwarpal-nows             # Dwarpal with work stealing off
DWARPAL_IMAGE=my-build bench/run.sh dwarpal   # another Dwarpal image
DURATION=60s CONCURRENCY="64 512" bench/run.sh
```

Results land in `bench/results/<timestamp>/`: raw oha JSON per run, memory
samples, `env.txt` (hardware, versions, image digests, commit) and
`results.md`.

If Docker can't reach Debian's package mirror, build the Dwarpal binary on an
Ubuntu 24.04 host and pack it with
`docker build -f bench/Dockerfile.prebuilt -t dwarpal:bench .` first.

## Latest results: round 4, 2026-12-21, cloud container, 4 vCPU

**Caveat:** this ran inside a shared cloud container, not a tuned server.
Absolute numbers will differ on real hardware, and noisy neighbours can move
them by about 5 to 10% between runs. The upstream (one NGINX worker) tops out
around 95,000 to 110,000 requests per second here, so NGINX's results are
capped by the upstream, not by NGINX.

| Connections | Target | Requests/s | p50 ms | p99 ms | Errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,206 | 0.057 | 6.027 | 0 | | |
| 16 | Dwarpal | 35,817 | 0.430 | 0.897 | 0 | 21.3 | 11.9 |
| 16 | NGINX | 73,060 | 0.199 | 0.571 | 0 | 17.2 | 16.4 |
| 16 | Kong | 37,782 | 0.379 | 1.237 | 0 | 318.9 | 194.0 |
| 64 | baseline | 96,539 | 0.168 | 12.259 | 0 | | |
| 64 | Dwarpal | 37,464 | 1.674 | 3.207 | 0 | 27.4 | 11.9 |
| 64 | NGINX | 100,834 | 0.561 | 2.005 | 0 | 17.9 | 16.4 |
| 64 | Kong | 39,042 | 1.481 | 3.939 | 0 | 318.9 | 194.0 |
| 256 | baseline | 111,954 | 0.582 | 16.563 | 0 | | |
| 256 | Dwarpal | 40,035 | 6.362 | 11.658 | 0 | 65.5 | 11.9 |
| 256 | NGINX | 99,014 | 2.256 | 9.565 | 0 | 20.1 | 16.4 |
| 256 | Kong | 40,873 | 5.994 | 13.023 | 0 | 321.7 | 194.0 |

Raw data: [results/2026-12-21-cloud-4vcpu-round4](results/2026-12-21-cloud-4vcpu-round4/).

This container ran on a slower CPU (2.1 GHz) than the round 3 run (2.3 GHz),
so round 3's numbers below don't compare directly. To compare like with like,
the round 3 build was run again on the same machine, with the same method
(`DWARPAL_IMAGE=dwarpal:bench-round3 bench/run.sh dwarpal`), and each build
was run twice:

| Connections | Round 3 build, req/s | Round 4 build, req/s | Change |
|---:|---:|---:|---:|
| 16 | 32,158 and 32,445 | 35,817 and 37,035 | +11 to +14% |
| 64 | 34,367 and 34,054 | 37,464 and 36,572 | +7 to +9% |
| 256 | 30,836 and 35,876 | 40,035 and 39,893 | +11 to +30% |

p99 latency also fell, from 3.5 to 3.2 ms at 64 connections and from 16.9 to
11.7 ms at 256. Raw data for the first round 3 re-run:
[results/2026-12-21-cloud-4vcpu-round3-rerun](results/2026-12-21-cloud-4vcpu-round3-rerun/).

### With work stealing off

`server.work_stealing = false` stops Pingora's idle threads from taking
queued tasks from busy ones (`bench/run.sh dwarpal-nows`, config
[configs/dwarpal-nows.toml](configs/dwarpal-nows.toml)):

| Connections | Requests/s | p50 ms | p99 ms | Peak memory MiB |
|---:|---:|---:|---:|---:|
| 16 | 36,555 | 0.429 | 1.239 | 18.4 |
| 64 | 45,210 | 1.298 | 4.120 | 24.8 |
| 256 | 45,723 | 5.543 | 12.326 | 53.1 |

Raw data: [results/2026-12-21-cloud-4vcpu-round4-nows](results/2026-12-21-cloud-4vcpu-round4-nows/).

That is about 20% more throughput than the default at 64 and 256
connections, and ahead of Kong there. The cost is uneven load: each
connection stays on the thread that accepted it, so p99 at 64 connections is
higher (4.1 against 3.2 ms), and in shorter test runs throughput swung
between 34,000 and 49,000 requests per second. It stays off by default until
it has been measured on dedicated hardware and real traffic.

### Test core without Pingora (experimental, branch round-7)

`dwarpal core-run` starts an experimental proxy core that does not use
Pingora: one worker per CPU core, each with its own listening socket
(`SO_REUSEPORT`), its own single-threaded runtime and its own upstream
pool. Same machine, same method, one run (`bench/run.sh dwarpal-core nginx
dwarpal kong`):

| Connections | Test core | NGINX | Dwarpal on Pingora | Kong |
|---:|---:|---:|---:|---:|
| 16 | 68,498 | 67,083 | 31,323 | 35,650 |
| 64 | 85,251 | 85,787 | 34,469 | 38,029 |
| 256 | 90,888 | 88,180 | 39,301 | 31,714 |

Raw data: [results/2026-12-21-cloud-4vcpu-core-test](results/2026-12-21-cloud-4vcpu-core-test/).

The test core is level with NGINX here and uses the least memory (9 MiB
idle, 23 MiB peak). Its median latency is lower than NGINX's, but its p99
at 64 connections is much higher (12.3 ms against 2.3 ms): connections are
not yet spread evenly enough across workers. Both are near this machine's
upstream ceiling, so this run can't show either one ahead. It has no TLS,
HTTP/2, upgrades, health checks, admin API, stats or access logs yet.

### What it says

- **NGINX is still far ahead on raw proxying:** about 2.7 times Dwarpal's
  throughput at 64 connections, with lower latency at every level.
- **Dwarpal is now level with Kong:** within 6% at every level, with lower
  p99 latency at 16, 64 and 256 connections. With work stealing off it is
  ahead of Kong at 64 and 256 connections.
- **Memory:** Dwarpal uses the least at idle (12 MiB against 16 for NGINX and
  194 for Kong) but grows under load, to 66 MiB at 256 connections, where
  NGINX stays near 20 MiB.
- No gateway returned errors.

### What changed in round 4

1. **Request ids** come from a per-process random prefix and a counter
   instead of a random UUID per request. They stay unique across restarts,
   without a random-number call per request. They are not secret, and
   weren't before: clients see them in the `x-request-id` header.
2. **Routing** reads the host and path in place instead of copying them, and
   skips host matching when no route sets a host.
3. **The client address** is parsed once per request and reused for rate
   limits, `x-forwarded-for` and the access log.
4. **Dashboard stats** store a number for the time instead of a formatted
   string, look routes up without allocating, and add at most 500 requests a
   second to the recent-requests list, which holds the last 200. The
   per-route counters still count every request.
5. **`server.work_stealing`**, a new option, described above.

Tried and dropped: full link-time optimisation (no gain) and more accept
tasks per listening socket (no gain).

### Where the rest of the gap is

Profiling the round 4 build (callgrind) shows Dwarpal's own filters are now
a small share of each request. Most of the cost is in Pingora's request
path: copying large request futures (memcpy alone is about 19% of
instructions), reading and building header maps, and taking and returning
connections. A bare Pingora proxy with no Dwarpal logic measured about
30,500 requests per second on the round 3 machine (glibc allocator). Closing
more of the gap to NGINX means work inside or around Pingora, or more cores,
where its shared connection pool matters more. See [ROADMAP.md](../ROADMAP.md).

## Round 3 results: 2026-12-21, cloud container, 4 vCPU, 2.3 GHz

The first run, before the round 4 changes, on a different machine from the
results above.

| Connections | Target | Requests/s | p50 ms | p99 ms | Errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 66,629 | 0.060 | 6.849 | 0 | | |
| 16 | Dwarpal | 27,680 | 0.536 | 1.292 | 0 | 20.8 | 11.6 |
| 16 | NGINX | 64,763 | 0.220 | 0.670 | 0 | 17.5 | 16.4 |
| 16 | Kong | 31,657 | 0.418 | 1.902 | 0 | 314.1 | 189.1 |
| 64 | baseline | 91,671 | 0.178 | 12.360 | 0 | | |
| 64 | Dwarpal | 34,385 | 1.792 | 3.966 | 0 | 29.4 | 11.6 |
| 64 | NGINX | 96,613 | 0.574 | 2.368 | 0 | 17.7 | 16.4 |
| 64 | Kong | 39,592 | 1.450 | 4.497 | 0 | 314.0 | 189.1 |
| 256 | baseline | 88,071 | 0.734 | 16.764 | 0 | | |
| 256 | Dwarpal | 30,556 | 7.931 | 17.807 | 0 | 66.7 | 11.6 |
| 256 | NGINX | 93,555 | 2.403 | 12.927 | 0 | 21.0 | 16.4 |
| 256 | Kong | 34,986 | 6.451 | 20.027 | 0 | 316.1 | 189.1 |

Raw data: [results/2026-12-21-cloud-4vcpu](results/2026-12-21-cloud-4vcpu/).
In round 3, switching from glibc's allocator to mimalloc took Dwarpal from
about 17,000 to about 34,000 requests per second at 64 connections.

NGINX is a trademark of F5, Inc. Kong is a trademark of Kong Inc. Both are
used here only to name the software measured.
