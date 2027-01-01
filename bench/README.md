# Benchmarks: Dwarpal against NGINX, Kong, Envoy, Traefik and APISIX

A repeatable test of Dwarpal against NGINX, Kong, Envoy, Traefik and Apache
APISIX (all open source, stock images), each in front of the same upstream
on the same machine.

For how Dwarpal holds up with its features on, at its limit, under a
spike, during reloads and failover and over a long run, see the
[load tests](load/README.md).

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
| Dwarpal | built from this repository, core engine | [configs/dwarpal.toml](configs/dwarpal.toml) ([Pingora engine](configs/dwarpal-pingora.toml)) |
| NGINX | `nginx:1.29.8` (stock, the Debian build; see [below](#nginx-image) for Alpine) | [configs/nginx.conf](configs/nginx.conf) |
| Kong | `kong/kong:3.9.5` (stock, Apache-2.0, DB-less; 3.9 is Kong's last open-source line) | [configs/kong.yml](configs/kong.yml) and the environment in [docker-compose.yml](docker-compose.yml) |
| Envoy | `envoyproxy/envoy:v1.40.2` (stock, `--concurrency 2`) | [configs/envoy.yaml](configs/envoy.yaml) |
| Traefik | `traefik:v3.8.3` (stock, `GOMAXPROCS=2`, file provider) | [configs/traefik.yml](configs/traefik.yml), [configs/traefik-dynamic.yml](configs/traefik-dynamic.yml) |
| APISIX | `apache/apisix:3.21.0-debian` (stock, standalone YAML, no etcd) | [configs/apisix-config.yaml](configs/apisix-config.yaml), [configs/apisix.yaml](configs/apisix.yaml) |
| Upstream | `nginx:1.29.8-alpine` (stock) | [configs/upstream.conf](configs/upstream.conf) |

## Run it

Needs Docker with Compose, `oha` (`cargo install oha`), Python 3 and
`taskset`, on a machine with at least 4 CPUs.

```sh
bench/run.sh                          # all six
bench/run.sh dwarpal envoy traefik apisix   # some of them
bench/run.sh dwarpal nginx            # some of them
bench/run.sh dwarpal-pingora          # Dwarpal on the Pingora engine
bench/run.sh dwarpal-nows             # Pingora engine, work stealing off
DWARPAL_IMAGE=my-build bench/run.sh dwarpal   # another Dwarpal image
DURATION=60s CONCURRENCY="64 512" bench/run.sh
SCHEME=https bench/run.sh dwarpal nginx   # over HTTPS (TLS 1.3, test certificate)
SCHEME=h2 bench/run.sh dwarpal nginx      # over HTTP/2 (H2_PARALLEL streams per connection, default 1)
SCHEME=h3 bench/run.sh dwarpal nginx      # over HTTP/3, with bench/h3load (needs cargo)
NGINX_IMAGE=nginx:1.29.8-alpine bench/run.sh nginx   # another NGINX image
bench/run.sh dwarpal-base dwarpal     # this build against an older one (DWARPAL_BASE_IMAGE, default dwarpal:base)
bench/run.sh dwarpal-tracing          # tracing on, every request sampled, into a sink
```

Before a change is merged, `RUNS=3 bench/repeat.sh dwarpal-base dwarpal`
with main's build as `dwarpal:base` checks it for slowdowns.

With `SCHEME=https`, the load generator talks HTTPS to Dwarpal on port 8443
and NGINX on 8444, both with the ECDSA test certificate in
[tests/data](../tests/data/); both forward plain HTTP to the upstream.

To repeat the whole benchmark and get the median and spread, so one noisy
run can't decide the result (the gateway order flips each run):

```sh
bench/repeat.sh                       # Dwarpal and NGINX, 5 runs
RUNS=9 bench/repeat.sh dwarpal nginx kong
```

It writes each run and a `summary.md` to `bench/results/<timestamp>-repeat/`.

### On another machine

For numbers fairer than a shared cloud container, run it on a machine whose
CPUs nobody else uses: a Linux server or a cloud VM with dedicated vCPUs
(at least 4), with Docker, `oha`, Python 3 and `taskset`. Then:

```sh
git clone https://github.com/rajrr6/dwarpal && cd dwarpal
docker build -t dwarpal:bench .
bench/repeat.sh
```

A laptop works too, plugged in and with nothing else running, though its
CPU speed can drop as it heats up. On more than 4 CPUs, give each part more
cores, for example `GATEWAY_CPUS=0-3 UPSTREAM_CPUS=4,5 LOADGEN_CPUS=6,7`,
and set `threads` in [configs/dwarpal.toml](configs/dwarpal.toml) and
`worker_processes` in [configs/nginx.conf](configs/nginx.conf) to the number
of gateway CPUs, and `worker_processes` in
[configs/upstream.conf](configs/upstream.conf) to the number of upstream CPUs.

### On GitHub Actions

The **Benchmark** workflow runs `repeat.sh` on a GitHub-hosted runner when
started by hand: Actions tab, **Benchmark**, **Run workflow**. The summary
shows on the run's page and the raw results are attached to it. Those
runners are shared virtual machines too, so treat the result as a second
opinion. The workflow appears once this file is on the default branch.

Results land in `bench/results/<timestamp>/`: raw oha JSON per run, memory
samples, `env.txt` (hardware, versions, image digests, commit) and
`results.md`.

If Docker can't reach Debian's package mirror, build the Dwarpal binary on an
Ubuntu 24.04 host and pack it with
`docker build -f bench/Dockerfile.prebuilt -t dwarpal:bench .` first.

## Latest results: six gateways, 2027-01-01, cloud container, 4 vCPU

Five runs of `RUNS=5 DURATION=15s bench/repeat.sh dwarpal nginx kong envoy
traefik apisix` over plain HTTP, the gateway order reversed every other
run, Dwarpal at commit `0e10e1e` (main, with gRPC, reliability targets,
the response cache, OpenAPI checks, the hash-chained audit log and secrets
from Vault and KMS). Each gateway had the same 2 CPUs, one route, no
plugins and no access log. Median requests per second (lowest to highest):

| Connections | Baseline | Dwarpal | NGINX | Kong | Envoy | Traefik | APISIX |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 16 | 101,118 | 99,991 | 93,629 | 42,612 | 33,931 | 24,782 | 61,179 |
| 64 | 130,202 | 121,323 | 118,846 | 46,387 | 41,672 | 26,622 | 68,399 |
| 256 | 148,871 | 122,901 | 123,943 | 41,991 | 35,572 | 24,575 | 60,869 |

| Connections | Dwarpal vs NGINX | vs Kong | vs Envoy | vs Traefik | vs APISIX |
|---:|---:|---:|---:|---:|---:|
| 16 | +6.8% (ahead 2 of 5) | +135% (5 of 5) | +195% (5 of 5) | +304% (5 of 5) | +63% (5 of 5) |
| 64 | +2.1% (4 of 5) | +162% (5 of 5) | +191% (5 of 5) | +356% (5 of 5) | +77% (5 of 5) |
| 256 | -0.8% (3 of 5) | +193% (5 of 5) | +246% (5 of 5) | +400% (5 of 5) | +102% (5 of 5) |

p99 latency at 256 connections (medians, ms): Dwarpal 13.2, NGINX 13.2,
Kong 14.0, Envoy 10.1, Traefik 24.8, APISIX 8.0. Memory (medians, MiB,
idle / peak at 256 connections): Dwarpal 26 / 44, NGINX 17 / 22, Kong 174 /
304, Envoy 15 / 30, Traefik 17 / 109, APISIX 69 / 96. No gateway returned
a non-200 response or an error.

What this does and does not show:

- **Dwarpal and NGINX are tied, at the machine's ceiling.** Both reach the
  baseline (the load generator straight to the upstream) at 16 and 64
  connections, so `oha` on its one CPU is the limit, not the gateway. This
  setup cannot rank the two; the earlier runs below found them within noise
  too.
- **Dwarpal is well ahead of Kong, Envoy, Traefik and APISIX** on this
  minimal route: ahead in all 15 pairings (5 runs, 3 levels) with each.
  To rule out a setup mistake for the two furthest behind, Envoy and
  Traefik were rechecked under load: each used both its CPUs fully
  (`docker stats`) while the upstream sat at about 30%, and each held 64
  kept-alive connections to the upstream at 64 client connections. They
  were CPU-bound, not misconfigured.
- Envoy and APISIX have lower p99 latency at 256 connections than Dwarpal
  and NGINX, because they serve fewer requests per second: at that rate the
  load generator's own queueing sets the tail. Compare latency at equal
  load, not here.
- It measures a bare proxy. With auth, rate limits or plugins turned on,
  each gateway pays a different price; Dwarpal's API-key cost is measured
  with the `dwarpal-keyed` targets.
- A shared cloud container, five runs. Single runs swung by up to 20% for
  Dwarpal and NGINX. The gaps to the other four are far larger than that,
  but dedicated hardware is still the test that counts; see
  [On another machine](#on-another-machine).

Raw data: [results/2027-01-01-cloud-4vcpu-six-gateways-repeat](results/2027-01-01-cloud-4vcpu-six-gateways-repeat/).

### Has main become slower than v0.17.0?

No. Five runs of `RUNS=5 DURATION=15s bench/repeat.sh dwarpal-base
dwarpal`, v0.17.0 and main (`0e10e1e`) built the same way on this machine
(`cargo build --release`, packed with `Dockerfile.prebuilt`):

| Connections | v0.17.0 median | main median | main vs v0.17.0 |
|---:|---:|---:|---:|
| 16 | 105,732 | 107,622 | +1.8% |
| 64 | 134,251 | 134,576 | +0.2% |
| 256 | 134,666 | 139,789 | +3.8% |

All within run-to-run noise. The new features are off in this config, so
this checks that they cost nothing when unused; turning one on (the cache,
OpenAPI checks) adds its own cost on the routes that use it. Raw data:
[results/2027-01-01-cloud-4vcpu-main-vs-v0.17.0-repeat](results/2027-01-01-cloud-4vcpu-main-vs-v0.17.0-repeat/).

## HTTP/3, 2026-12-21, cloud container, 4 vCPU

Three runs of `SCHEME=h3 bench/repeat.sh dwarpal nginx`, 15 seconds each,
one request at a time per connection, NGINX on its Debian image with
`listen ... quic`. Both send the request on to the upstream over HTTP/1.1.

| Connections | Dwarpal median (lowest to highest) | NGINX median (lowest to highest) | Dwarpal vs NGINX | Runs Dwarpal was ahead |
|---:|---:|---:|---:|---:|
| 16 | 45,647 (43,947 to 54,181) | 45,131 (40,519 to 45,413) | +1.1% | 2 of 3 |
| 64 | 49,670 (47,672 to 56,216) | 44,066 (39,832 to 47,216) | +12.7% | 3 of 3 |
| 256 | 46,829 (43,037 to 47,401) | 37,411 (35,455 to 38,856) | +25.2% | 3 of 3 |

Raw data: [results/2026-12-21-cloud-4vcpu-h3-repeat](results/2026-12-21-cloud-4vcpu-h3-repeat/).

The load generator here is [h3load](h3load/src/main.rs), a small client in
this repository, not `oha`. `oha` sends a GREASE frame (a reserved frame
type that RFC 9114 allows) on every request stream, and NGINX 1.29.8 reset
every proxied GET that carried one in our tests, so `oha` could not measure
NGINX at all. `h3load` sends none. It runs on one CPU like `oha`, and over
HTTP/3 it is likely the limit at 16 connections, where both gateways score
about the same. Dwarpal served `oha` without errors.

## HTTP/2, 2026-12-21, cloud container, 4 vCPU

Three runs of `SCHEME=h2 bench/repeat.sh dwarpal nginx`, 15 seconds each,
one stream at a time per connection, NGINX on its Debian image with
`http2 on`. Both send the request on to the upstream over HTTP/1.1.

| Connections | Dwarpal median (lowest to highest) | NGINX median (lowest to highest) | Dwarpal vs NGINX | Runs Dwarpal was ahead |
|---:|---:|---:|---:|---:|
| 16 | 51,509 (47,766 to 53,964) | 45,748 (44,328 to 50,203) | +12.6% | 3 of 3 |
| 64 | 61,018 (54,057 to 62,418) | 52,335 (51,854 to 55,144) | +16.6% | 3 of 3 |
| 256 | 59,573 (49,247 to 61,417) | 53,258 (53,027 to 55,545) | +11.9% | 2 of 3 |

Raw data: [results/2026-12-21-cloud-4vcpu-h2-repeat](results/2026-12-21-cloud-4vcpu-h2-repeat/).
The load generator itself works harder over HTTP/2, so both gateways score
lower than over HTTPS with HTTP/1.1. Three runs on a shared machine are a
first sign, not proof.

## HTTPS and HTTP, 2026-12-21, cloud container, 4 vCPU

Three runs each of `bench/repeat.sh dwarpal nginx` with 15 second runs,
NGINX on its Debian image, the order flipped each run. Both gateways
negotiated TLS 1.3 with `TLS_AES_256_GCM_SHA384`.

| Connections | HTTPS: Dwarpal | HTTPS: NGINX | Dwarpal vs NGINX | HTTP: Dwarpal | HTTP: NGINX | Dwarpal vs NGINX |
|---:|---:|---:|---:|---:|---:|---:|
| 16 | 62,015 | 57,182 | +8.5% | 67,298 | 73,477 | -8.4% |
| 64 | 68,695 | 71,333 | -3.7% | 81,782 | 85,774 | -4.7% |
| 256 | 77,004 | 66,412 | +15.9% | 94,141 | 88,390 | +6.5% |

Medians in requests per second. Raw data, spread and latency:
[HTTPS](results/2026-12-21-cloud-4vcpu-https-repeat/),
[HTTP](results/2026-12-21-cloud-4vcpu-http-repeat-nginx-debian/).

Three runs on a shared machine is not enough to call either one faster: in
every row Dwarpal was ahead in one or two runs of three, and single runs
swing by 10 to 25%. What it does show is that Dwarpal's HTTPS costs about
the same as NGINX's. Dedicated hardware is still the test that counts; see
[On another machine](#on-another-machine).

### NGINX image

The runs before this one used NGINX's Alpine image. On this machine the
Debian image is much faster: over HTTPS about 46,000 requests per second
at 256 connections on Alpine against 86,000 on Debian in single runs, and
over plain HTTP about 58,000 against 73,000 at 16 connections (medians).
Alpine builds with musl, and its memory allocator is a likely reason. The
benchmark now uses the Debian image by default, so NGINX is measured at its
best. The older results below were against Alpine, and their lead for
Dwarpal at 16 connections does not hold against the Debian image.

## Repeated runs: 2026-12-21, cloud container, 4 vCPU, NGINX on Alpine

Five runs of `bench/repeat.sh dwarpal nginx` (Dwarpal with the core engine,
upstream TLS and WebSocket support included), the order flipped each run:

| Connections | Dwarpal median (lowest to highest) | NGINX median (lowest to highest) | Dwarpal vs NGINX | Runs Dwarpal was ahead |
|---:|---:|---:|---:|---:|
| 16 | 69,400 (61,458 to 72,309) | 57,667 (48,828 to 69,260) | +20.3% | 5 of 5 |
| 64 | 81,986 (72,599 to 89,461) | 83,355 (79,928 to 95,103) | -1.6% | 0 of 5 |
| 256 | 86,719 (79,675 to 94,538) | 90,004 (81,949 to 103,719) | -3.6% | 1 of 5 |

Raw data and the full summary: [results/2026-12-21-cloud-4vcpu-repeat](results/2026-12-21-cloud-4vcpu-repeat/).

On this machine Dwarpal is clearly ahead at 16 connections and a little
behind at 64 and 256, where each run swings by 10 to 20% and both sit near
the single-CPU upstream's ceiling. Dedicated hardware is still the test that
counts; see [On another machine](#on-another-machine).

## Round 5, the core engine, 2026-12-21, cloud container, 4 vCPU

Round 5 moved Dwarpal's request path off Pingora onto its own core (the
`core` engine, now the default; see [docs/DESIGN.md](../docs/DESIGN.md)).
Same machine and method as round 4, one run each:

| Connections | Target | Requests/s | p50 ms | p99 ms | Errors | Peak memory MiB | Idle memory MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 16 | baseline | 69,777 | 0.056 | 7.558 | 0 | | |
| 16 | Dwarpal (core) | 76,233 | 0.175 | 0.787 | 0 | 15.2 | 11.4 |
| 16 | NGINX | 68,782 | 0.205 | 0.720 | 0 | 17.5 | 16.4 |
| 16 | Kong | 34,932 | 0.402 | 1.425 | 0 | 316.1 | 189.4 |
| 16 | Dwarpal (Pingora engine) | 33,366 | 0.450 | 1.151 | 0 | 22.8 | 11.4 |
| 64 | baseline | 97,437 | 0.167 | 12.253 | 0 | | |
| 64 | Dwarpal (core) | 88,073 | 0.200 | 12.168 | 0 | 15.2 | 11.4 |
| 64 | NGINX | 93,429 | 0.592 | 2.357 | 0 | 19.8 | 16.4 |
| 64 | Kong | 40,429 | 1.458 | 3.906 | 0 | 316.1 | 189.4 |
| 64 | Dwarpal (Pingora engine) | 33,549 | 1.829 | 3.926 | 0 | 28.1 | 11.4 |
| 256 | baseline | 109,502 | 0.591 | 16.640 | 0 | | |
| 256 | Dwarpal (core) | 93,531 | 0.794 | 16.871 | 0 | 25.4 | 11.4 |
| 256 | NGINX | 97,358 | 2.258 | 10.260 | 0 | 20.7 | 16.4 |
| 256 | Kong | 40,030 | 6.031 | 13.577 | 0 | 318.1 | 189.4 |
| 256 | Dwarpal (Pingora engine) | 34,497 | 7.129 | 15.369 | 0 | 64.3 | 11.4 |

Raw data: [results/2026-12-21-cloud-4vcpu-core](results/2026-12-21-cloud-4vcpu-core/).
An earlier test build of the core, before it carried Dwarpal's features:
[results/2026-12-21-cloud-4vcpu-core-test](results/2026-12-21-cloud-4vcpu-core-test/).

### What round 5 says

- **Dwarpal and NGINX are close:** Dwarpal was 11% ahead at 16 connections
  and 4 to 6% behind at 64 and 256. Runs on this machine move by 5 to 10%,
  and both are near the upstream's own ceiling (the baseline row), so this
  machine can't settle which is faster.
- **The core is 2.3 to 2.7 times the Pingora engine**, with the same features
  and tests, and more than twice Kong.
- **Median latency** is lower than NGINX's at every level (0.20 against
  0.59 ms at 64 connections).
- **The p99 at 64 and 256 connections** matches the baseline row: the load
  generator itself, on one CPU, adds that tail when the server is this fast.
  At a fixed 50,000 requests a second (`oha -q 50000`), p99 was 1.71 ms for
  Dwarpal and 1.65 ms for NGINX; at 70,000 it was 2.31 against 1.79 ms.
- **Memory** stays below NGINX's until 256 connections (25 against 21 MiB).

A fair claim of beating NGINX needs dedicated hardware with more cores, a
faster upstream than one NGINX worker, and several runs. That is the next
benchmark step on the [roadmap](../ROADMAP.md).

## Round 4 results: 2026-12-21, cloud container, 4 vCPU

Dwarpal on the Pingora engine, before the core engine existed.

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
