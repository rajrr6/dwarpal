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
DURATION=60s CONCURRENCY="64 512" bench/run.sh
```

Results land in `bench/results/<timestamp>/`: raw oha JSON per run, memory
samples, `env.txt` (hardware, versions, image digests, commit) and
`results.md`.

If Docker can't reach Debian's package mirror, build the Dwarpal binary on an
Ubuntu 24.04 host and pack it with
`docker build -f bench/Dockerfile.prebuilt -t dwarpal:bench .` first.

## Results: 2026-12-21, cloud container, 4 vCPU

**Caveat:** this ran inside a shared cloud container, not a tuned server.
Absolute numbers will differ on real hardware, and noisy neighbours can move
them. The upstream (one NGINX worker) tops out around 90,000 requests per
second here, so NGINX's results are capped by the upstream, not by NGINX.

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

### What it says

- **NGINX is far ahead on raw proxying:** about 2.8 times Dwarpal's
  throughput, with lower latency at every level.
- **Dwarpal is close to Kong:** about 13% fewer requests per second, with
  similar or better p99 latency at 64 and 256 connections.
- **Memory:** Dwarpal uses the least at idle (12 MiB against 16 for NGINX and
  189 for Kong) but grows under load, to 67 MiB at 256 connections, where
  NGINX stays near 21 MiB.
- No gateway returned errors.

### Where Dwarpal's time goes

Profiling (callgrind) showed two things:

1. **Allocation.** With glibc's allocator, Dwarpal reached about 17,000
   requests per second at 64 connections. Switching to mimalloc, in this
   round, took it to about 34,000.
2. **Pingora's per-request overhead.** A bare Pingora proxy with no Dwarpal
   logic measured about 30,500 requests per second on the same setup (glibc
   allocator), so most of the gap to NGINX sits in the framework's request
   path, which copies large request futures and builds header maps per
   request. Dwarpal's own work (routing, request ids, header rewrites, stats)
   is a smaller share.

Next steps to close the gap are in [ROADMAP.md](../ROADMAP.md): tune worker
and pool settings, cut per-request allocations in Dwarpal's filters, measure
upstream connection reuse across threads (Pingora's main advantage at
scale), then re-run on dedicated hardware with more cores, where shared
connection pools matter more.

NGINX is a trademark of F5, Inc. Kong is a trademark of Kong Inc. Both are
used here only to name the software measured.
