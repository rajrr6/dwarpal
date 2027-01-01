#!/usr/bin/env python3
# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
"""More load tests: scale, and slow or hostile clients.

    bench/load/extra.py scale       # many keys, many routes, many idle connections
    bench/load/extra.py hostile     # slowloris, large uploads, SSE and WebSockets
    bench/load/extra.py features    # Redis-shared limits, JWT, plugin, tracing, HTTP/2, gRPC, AI gateway
    bench/load/extra.py fleet       # shared config, rate limit and cache; standby takeover under load
    bench/load/extra.py scale hostile

Each part prints its results and writes them to OUT (default
results/<timestamp>-extra/) as extra.md and extra.json. Needs what
modules.py needs, plus Python's `websockets` package for the WebSocket
test. Settings: DURATION (10s), IDLE_CONNECTIONS (15000; every process
here may hold at most `ulimit -n` files), SLOW_CLIENTS (2000).
"""

import asyncio
import hashlib
import json
import os
import resource
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import modules as M  # noqa: E402

DURATION = os.environ.get("DURATION", "10s")
IDLE = int(os.environ.get("IDLE_CONNECTIONS", "15000"))
SLOW = int(os.environ.get("SLOW_CLIENTS", "2000"))
PORT = M.PORT
report, data = [], {}


def say(line=""):
    print(line, flush=True)
    report.append(line)


def raise_nofile():
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    resource.setrlimit(resource.RLIMIT_NOFILE, (hard, hard))
    return hard


class Gateway:
    """Dwarpal as a host process, pinned to CPUs 0 and 1."""

    def __init__(self, work, toml):
        self.cfg = work / "gw.toml"
        self.cfg.write_text(toml)
        self.p = subprocess.Popen(
            ["taskset", "-c", "0,1", M.BIN, "run", "--config", str(self.cfg)],
            stdout=subprocess.DEVNULL, stderr=open(work / "gw.err", "w"),
            preexec_fn=raise_nofile,
        )

    def rss_mib(self):
        for line in open(f"/proc/{self.p.pid}/status"):
            if line.startswith("VmRSS"):
                return int(line.split()[1]) / 1024
        return 0

    def fds(self):
        return len(os.listdir(f"/proc/{self.p.pid}/fd"))

    def stop(self):
        self.p.terminate()
        self.p.wait()


def server(extra_routes="", extra="", route_extra=""):
    return f"""[server]
listen = "127.0.0.1:{PORT}"
threads = 2
access_log = false
health_path = "/__health"

[[upstream]]
name = "backend"
targets = ["127.0.0.1:9100"]
health_check_interval_secs = 0

[[route]]
name = "api"
path_prefix = "/api"
upstream = "backend"
{route_extra}
{extra_routes}
{extra}
"""


def oha(path, headers=(), rate=None, duration=DURATION, conns="64", extra=()):
    args = ["taskset", "-c", "3", "oha", "--no-tui", "--output-format", "json", "-z", duration, "-c", conns, "--disable-compression"]
    if rate:
        args += ["-q", str(rate), "--latency-correction"]
    for h in headers:
        args += ["-H", h]
    args += list(extra)
    url = path if path.startswith("http") else f"http://127.0.0.1:{PORT}{path}"
    d = json.loads(M.sh(*args, url))
    codes = d.get("statusCodeDistribution", {})
    errs = {k: v for k, v in d.get("errorDistribution", {}).items() if "deadline" not in k}
    bad = sum(v for k, v in codes.items() if k != "200") + sum(errs.values())
    return {"rps": d["summary"]["requestsPerSec"], "p99": d["latencyPercentiles"]["p99"] * 1000,
            "bad": bad, "codes": codes, "errors": errs}


def fmt(r):
    s = f"{r['rps']:,.0f}/s, p99 {r['p99']:.1f} ms"
    if r["bad"]:
        s += f", {r['bad']} failed ({r['codes']} {r['errors']})"
    return s


def wait_up(path="/api/", headers=()):
    if not M.ready(path, list(headers)):
        raise RuntimeError(f"gateway never answered on {path}")


# --- 4. Scale ----------------------------------------------------------------

def scale(work):
    say("## Scale")
    say()
    key = M.KEY
    # Many API keys: 5,000 in the config, 16 of them in use, each with a
    # per-key limit, so every request looks up its key and its bucket.
    keys = [f"key-{i:05d}-not-a-secret" for i in range(5000)]
    key_toml = "\n".join(f'[[api_key]]\nname = "c{i}"\nkey_sha256 = "{hashlib.sha256(k.encode()).hexdigest()}"' for i, k in enumerate(keys))
    limited = 'auth = "api_key"\nrate_limit = { requests_per_second = 1000000, burst = 1000000 }'
    one = f'[[api_key]]\nname = "c0"\nkey_sha256 = "{hashlib.sha256(keys[0].encode()).hexdigest()}"'
    rows = []
    for label, toml in (("1 key", one), ("5,000 keys", key_toml)):
        g = Gateway(work, server(route_extra=limited, extra=toml))
        try:
            wait_up("/api/", [f"x-api-key: {keys[0]}"])
            oha("/api/", [f"x-api-key: {keys[0]}"], duration="3s")
            # 16 keys at once: 16 oha runs would fight for CPU 3, so take
            # turns quickly over the keys within one run's time instead.
            results = [oha("/api/", [f"x-api-key: {keys[i * 300]}"], duration="2s") for i in range(16 if label != "1 key" else 1)]
            r = oha("/api/", [f"x-api-key: {keys[4999 if label != '1 key' else 0]}"])
            bad = sum(x["bad"] for x in results)
            rows.append((label, r, g.rss_mib(), bad))
        finally:
            g.stop()
    say("| API keys in the config | Requests/s with a per-key limit | Memory | Other keys tried |")
    say("|---|---:|---:|---:|")
    for label, r, mem, bad in rows:
        say(f"| {label} | {fmt(r)} | {mem:.0f} MiB | {'16, ' + str(bad) + ' failed' if label != '1 key' else 'n/a'} |")
    data["keys"] = [(l, r, m) for l, r, m, _ in rows]
    say()

    # Many routes: 2,000 path prefixes, requests spread over all of them.
    routes = "\n".join(f'[[route]]\nname = "r{i}"\npath_prefix = "/r{i}/"\nupstream = "backend"' for i in range(2000))
    rows = []
    for label, toml, url in (
        ("1 route", "", f"http://127.0.0.1:{PORT}/api/"),
        ("2,000 routes, spread over all", routes, f"http://127.0.0.1:{PORT}/r(0|[1-9][0-9]{{0,2}})/x"),
    ):
        g = Gateway(work, server(toml))
        try:
            wait_up()
            extra = ["--rand-regex-url"] if "[" in url else []
            oha(url, duration="3s", extra=extra)
            r = oha(url, extra=extra)
            rows.append((label, r, g.rss_mib()))
        finally:
            g.stop()
    say("| Routes | Requests/s | Memory |")
    say("|---|---:|---:|")
    for label, r, mem in rows:
        say(f"| {label} | {fmt(r)} | {mem:.0f} MiB |")
    data["routes"] = rows
    say()

    # Many open connections: IDLE keep-alive connections, each having sent
    # one request, held open while normal traffic runs.
    g = Gateway(work, server())
    try:
        wait_up()
        base = g.rss_mib()
        calm = oha("/api/", rate=10000)
        held, opened = hold_idle(IDLE)
        time.sleep(2)
        mem = g.rss_mib()
        during = oha("/api/", rate=10000)
        alive = sum(1 for s in held if alive_sock(s))
        for s in held:
            s.close()
        say(f"Open connections: {opened:,} of {IDLE:,} opened and answered, {alive:,} still open after the load "
            f"(the gateway closes connections idle for 60 s). Memory {base:.0f} MiB before, {mem:.0f} MiB with them open "
            f"({(mem - base) * 1024 / max(opened, 1):.1f} KiB each). 10,000/s alongside: {fmt(during)} (without them: {fmt(calm)}).")
        data["idle"] = {"opened": opened, "alive": alive, "mem_before": base, "mem_with": mem, "calm": calm, "during": during}
    finally:
        g.stop()
    say()


def hold_idle(n):
    held, ok, why = [], 0, {}
    req = b"GET /api/ HTTP/1.1\r\nHost: a\r\n\r\n"
    for _ in range(n):
        try:
            s = socket.create_connection(("127.0.0.1", PORT), timeout=10)
            s.sendall(req)
            held.append(s)
        except OSError as e:
            print(f"  stopped opening after {len(held):,}: {e}", flush=True)
            break
    for s in held:
        try:
            got = s.recv(4096)
            if got.startswith(b"HTTP/1.1 200"):
                ok += 1
            else:
                why[repr(got[:20])] = why.get(repr(got[:20]), 0) + 1
        except OSError as e:
            why[type(e).__name__] = why.get(type(e).__name__, 0) + 1
    if why:
        print(f"  {len(held):,} opened, not answered with 200: {why}", flush=True)
    return held, ok


def alive_sock(s):
    try:
        s.setblocking(False)
        return s.recv(1) != b""
    except BlockingIOError:
        return True
    except OSError:
        return False


# --- 5. Hostile and long-lived clients ----------------------------------------

def slowloris(n, stop):
    """n connections that send a request head one byte every 5 s."""
    socks = []
    for _ in range(n):
        try:
            s = socket.create_connection(("127.0.0.1", PORT), timeout=5)
            s.sendall(b"GET /api/ HTTP/1.1\r\nHost: a\r\n")
            socks.append(s)
        except OSError:
            break
    stats = {"opened": len(socks), "closed_by_gateway": 0}
    while not stop.is_set():
        for s in list(socks):
            try:
                s.sendall(b"X")
            except OSError:
                socks.remove(s)
                stats["closed_by_gateway"] += 1
        stop.wait(5)
    stats["still_open"] = len(socks)
    for s in socks:
        s.close()
    return stats


def hostile(work):
    say("## Slow and hostile clients")
    say()
    # Slowloris: SLOW connections dribble a request head forever.
    g = Gateway(work, server())
    try:
        wait_up()
        calm = oha("/api/", rate=10000)
        stop = threading.Event()
        out = {}
        t = threading.Thread(target=lambda: out.update(slowloris(SLOW, stop)))
        t.start()
        time.sleep(3)
        during = oha("/api/", rate=10000)
        time.sleep(75)  # past the gateway's 60 s idle timeout
        late = oha("/api/", rate=10000, duration="5s")
        stop.set()
        t.join()
        fds = g.fds()
        say(f"Slowloris: {out['opened']:,} connections sending one byte of a request head every 5 s. "
            f"After 80 s the gateway had closed {out['closed_by_gateway']:,} of them; {out['still_open']:,} were still open. "
            f"Normal traffic at 10,000/s: {fmt(calm)} before, {fmt(during)} during, {fmt(late)} after 80 s.")
        data["slowloris"] = {**out, "calm": calm, "during": during, "late": late, "fds": fds}
    finally:
        g.stop()
    say()

    # Large uploads: 10 MiB POST bodies, 32 at a time, streamed through.
    body = work / "10m.bin"
    body.write_bytes(os.urandom(10 * 1024 * 1024))
    g = Gateway(work, server(extra_routes='[[route]]\nname = "small"\npath_prefix = "/small"\nupstream = "backend"\nmax_body_bytes = 1048576'))
    try:
        wait_up()
        peak = [0.0]
        stop = threading.Event()

        def watch():
            while not stop.is_set():
                peak[0] = max(peak[0], g.rss_mib())
                time.sleep(0.2)
        w = threading.Thread(target=watch)
        w.start()
        r = oha("/api/upload", conns="32", extra=["-m", "POST", "-D", str(body)])
        big = oha("/small/upload", conns="32", duration="5s", extra=["-m", "POST", "-D", str(body)])
        stop.set()
        w.join()
        mbps = r["rps"] * 10
        say(f"Large uploads: 10 MiB bodies, 32 at a time: {r['rps']:,.1f} uploads/s ({mbps:,.0f} MiB/s), "
            f"p99 {r['p99']:.0f} ms, {r['bad']} failed; gateway memory peaked at {peak[0]:.0f} MiB (bodies are streamed, not held). "
            f"On a route with a 1 MiB limit: {big['codes']} in {big['rps']:,.0f}/s.")
        data["uploads"] = {"upload": r, "limited": big, "peak_mib": peak[0]}
    finally:
        g.stop()
    say()

    # Server-sent events and WebSockets: long-lived streams through the
    # gateway to a small Python upstream.
    up = subprocess.Popen([sys.executable, "-I", str(Path(__file__).resolve().parent / "stream_upstream.py"), "9200", "9201"],
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(1)
    g = Gateway(work, server(extra_routes='[[upstream]]\nname = "sse"\ntargets = ["127.0.0.1:9200"]\nhealth_check_interval_secs = 0\nread_timeout_secs = 120\n'
                               '[[upstream]]\nname = "ws"\ntargets = ["127.0.0.1:9201"]\nhealth_check_interval_secs = 0\nread_timeout_secs = 120\n'
                               '[[route]]\nname = "sse"\npath_prefix = "/sse"\nupstream = "sse"\n'
                               '[[route]]\nname = "ws"\npath_prefix = "/ws"\nupstream = "ws"'))
    try:
        wait_up()
        base = g.rss_mib()
        res = asyncio.run(streams(g))
        say(f"Server-sent events: {res['sse_ok']:,} of {res['sse']:,} streams got all {res['events']} events "
            f"(one a second); {res['sse_bad']} broke. WebSockets: {res['ws_ok']:,} of {res['ws']:,} connections echoed "
            f"{res['msgs']} messages each, p99 round trip {res['ws_p99']:.1f} ms; {res['ws_bad']} broke. "
            f"Gateway memory {base:.0f} MiB before, {res['mem']:.0f} MiB with all streams open.")
        data["streams"] = res
    finally:
        g.stop()
        up.terminate()
    say()


async def streams(g, sse_n=2000, ws_n=2000, events=20, msgs=20):
    import websockets

    async def sse():
        r, w = await asyncio.open_connection("127.0.0.1", PORT)
        w.write(f"GET /sse/stream?n={events} HTTP/1.1\r\nHost: a\r\nAccept: text/event-stream\r\n\r\n".encode())
        await w.drain()
        got = 0
        try:
            async with asyncio.timeout(events + 30):
                while got < events:
                    line = await r.readline()
                    if not line:
                        break
                    if line.startswith(b"data:"):
                        got += 1
        except TimeoutError:
            pass
        w.close()
        return got == events

    lat = []

    async def ws():
        try:
            async with websockets.connect(f"ws://127.0.0.1:{PORT}/ws/echo", open_timeout=30, max_size=None) as c:
                await asyncio.sleep(1)
                for i in range(msgs):
                    t = time.perf_counter()
                    await c.send(f"m{i}")
                    if await c.recv() != f"m{i}":
                        return False
                    lat.append((time.perf_counter() - t) * 1000)
                    await asyncio.sleep(1)
            return True
        except Exception:
            return False

    tasks = [asyncio.create_task(sse()) for _ in range(sse_n)] + [asyncio.create_task(ws()) for _ in range(ws_n)]
    await asyncio.sleep(10)
    mem = g.rss_mib()
    done = await asyncio.gather(*tasks)
    s, w = done[:sse_n], done[sse_n:]
    lat.sort()
    return {"sse": sse_n, "sse_ok": sum(s), "sse_bad": sse_n - sum(s), "events": events,
            "ws": ws_n, "ws_ok": sum(w), "ws_bad": ws_n - sum(w), "msgs": msgs,
            "ws_p99": lat[int(len(lat) * 0.99)] if lat else 0, "mem": mem}


# --- 6. Features not loaded yet -----------------------------------------------

SIDE_CONF = r"""worker_processes 1;
events { worker_connections 16384; }
http {
    access_log off;
    keepalive_requests 1000000;
    client_max_body_size 64m;
    # h2c: HTTP/2 upstream and gRPC (a unary call answered with an empty
    # message and grpc-status 0).
    server {
        listen 127.0.0.1:9102;
        http2 on;
        # The static module refuses POST with 405; error_page serves the
        # file anyway, as a 200 with the trailers.
        location = /grpc.Echo/Say {
            default_type application/grpc;
            add_trailer grpc-status 0;
            add_trailer grpc-message "";
            alias /srv/empty.grpc;
            error_page 405 =200 $uri;
        }
        location / { return 200 'ok'; }
    }
    # A stand-in LLM provider: one chat completion with its token counts.
    server {
        listen 127.0.0.1:9103;
        location / {
            default_type application/json;
            return 200 '{"id":"c1","object":"chat.completion","model":"gpt-5","choices":[{"index":0,"message":{"role":"assistant","content":"hi"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}';
        }
    }
    # An OpenTelemetry collector that takes every batch.
    server {
        listen 127.0.0.1:4318;
        location / { return 200 '{}'; }
    }
}
"""

LLM_TOML = """[[route]]
name = "chat"
path_prefix = "/v1"
upstream = "llm"

[llm]

[[llm.price]]
model = "gpt-*"
input = 1.0
output = 2.0

[[llm.route]]
route = "chat"
guard = { injection = true }
"""


def jwt_hs256(secret, claims):
    import base64
    import hmac

    def b64(b):
        return base64.urlsafe_b64encode(b).rstrip(b"=").decode()
    head = b64(json.dumps({"alg": "HS256", "typ": "JWT"}).encode())
    body = b64(json.dumps(claims).encode())
    sig = hmac.new(secret, f"{head}.{body}".encode(), hashlib.sha256).digest()
    return f"{head}.{body}.{b64(sig)}"


def side_upstream(name, port, more=""):
    return f'[[upstream]]\nname = "{name}"\ntargets = ["127.0.0.1:{port}"]\nhealth_check_interval_secs = 0\n{more}\n'


def start_side(work):
    (work / "empty.grpc").write_bytes(b"\0\0\0\0\0")
    (work / "side.conf").write_text(SIDE_CONF)
    subprocess.run(["docker", "rm", "-f", "extra-side", "extra-redis"], capture_output=True)
    M.sh("docker", "run", "-d", "--name", "extra-side", "--network", "host", "--cpuset-cpus", "2",
         "-v", f"{work / 'side.conf'}:/etc/nginx/nginx.conf:ro", "-v", f"{work / 'empty.grpc'}:/srv/empty.grpc:ro", M.UPSTREAM_IMAGE)
    M.sh("docker", "run", "-d", "--name", "extra-redis", "--network", "host", "--cpuset-cpus", "2", "redis:7-alpine",
         "redis-server", "--port", "6379", "--save", "", "--appendonly", "no")
    time.sleep(2)


def stop_side():
    subprocess.run(["docker", "rm", "-f", "extra-side", "extra-redis"], capture_output=True)


KEY = "loadtest-key-not-a-secret"
KEY_TOML = f'[[api_key]]\nname = "load"\nkey_sha256 = "{hashlib.sha256(KEY.encode()).hexdigest()}"\n'


def features(work):
    say("## Features under load")
    say()
    say("Each one on its own, at the most this machine can send (64 connections, "
        f"{DURATION}), next to the same gateway with nothing on.")
    say()
    start_side(work)
    secret = b"loadtest-jwt-secret-not-a-secret-0123456789"
    (work / "jwt.secret").write_bytes(secret)
    token = jwt_hs256(secret, {"iss": "load", "sub": "load-user", "exp": int(time.time()) + 86400})
    wasm = work / "security-headers.wasm"
    try:
        import wasmtime
        wasm.write_bytes(wasmtime.wat2wasm((M.HERE.parent.parent / "examples/plugins/security-headers.wat").read_text()))
    except ImportError:
        wasm = None
    chat = work / "chat.json"
    chat.write_text('{"model":"gpt-5","messages":[{"role":"user","content":"hello"}]}')
    grpc_body = work / "call.grpc"
    grpc_body.write_bytes(b"\0\0\0\0\0")

    auth = [f"x-api-key: {KEY}"]
    jwt_toml = f'[[jwt_issuer]]\nname = "load"\nissuer = "load"\nhmac_secret_file = "{work / "jwt.secret"}"\n'
    cases = [
        ("Nothing on (HTTP/1.1 upstream)", "", "", "/api/", [], []),
        ("API key, per-key limit, counts shared through Redis",
         KEY_TOML + '[rate_limit_store]\nredis = "127.0.0.1:6379"\n',
         'auth = "api_key"\nrate_limit = { requests_per_second = 1000000, burst = 1000000 }', "/api/", auth, []),
        ("JWT (HS256)", jwt_toml, 'auth = "jwt"', "/api/", [f"authorization: Bearer {token}"], []),
        ("Tracing, every request sampled", '[tracing]\nendpoint = "http://127.0.0.1:4318/v1/traces"\nsample_ratio = 1.0\n',
         "", "/api/", [], []),
        ("HTTP/2 upstream (h2c)", side_upstream("h2", 9102, "http2 = true")
         + '[[route]]\nname = "h2"\npath_prefix = "/h2"\nupstream = "h2"\n', "", "/h2/", [], []),
        ("gRPC, unary calls, HTTP/2 both ways", side_upstream("grpc", 9102, "http2 = true")
         + '[[route]]\nname = "grpc"\npath_prefix = "/grpc.Echo"\nupstream = "grpc"\n',
         "", "/grpc.Echo/Say", ["content-type: application/grpc", "te: trailers"],
         ["--http2", "-m", "POST", "-D", str(grpc_body)]),
        ("AI gateway: token counts, spend, prompt check", side_upstream("llm", 9103) + LLM_TOML,
         "", "/v1/chat/completions", ["content-type: application/json"], ["-m", "POST", "-D", str(chat)]),
    ]
    if wasm:
        cases.insert(3, ("WebAssembly plugin (security-headers)",
                         f'[[plugin]]\nname = "sec"\nfile = "{wasm}"\n', "", "/api/", [], []))
    rows = {}
    say("| Feature | Requests/s | vs nothing on | Memory |")
    say("|---|---:|---:|---:|")
    base = None
    try:
        for name, extra, route_extra, path, headers, more in cases:
            toml = server(extra=extra, route_extra=route_extra)
            if "--http2" in more:
                toml = toml.replace('health_path = "/__health"', 'health_path = "/__health"\nh2c = true')
            g = Gateway(work, toml)
            try:
                wait_up("/__health")
                probe = oha(path, headers, duration="1s", extra=more)
                if probe["bad"] > probe["rps"] / 10:
                    raise RuntimeError(f"{probe['codes']} {probe['errors']}; {(work / 'gw.err').read_text()[-600:]}")
                r = oha(path, headers, extra=more)
                base = base or r["rps"]
                say(f"| {name} | {fmt(r)} | {r['rps'] / base:.0%} | {g.rss_mib():.0f} MiB |")
                rows[name] = {**r, "mem": g.rss_mib()}
            except RuntimeError as e:
                say(f"| {name} | did not run: {str(e)[:300]} | | |")
            finally:
                g.stop()
        if shutil.which("h2load"):
            grpc_vs_nginx(work, grpc_body)
    finally:
        stop_side()
    data["features"] = rows
    say()


def grpc_vs_nginx(work, body):
    """gRPC through the gateway next to NGINX alone, with h2load: oha's
    HTTP/2 client tops out near 45k/s on one CPU, below what either can do."""
    say()
    say("gRPC with h2load (64 connections, 1 or 10 calls at once on each), "
        "through the gateway and straight to the NGINX upstream:")
    say()
    say("| Calls at once per connection | NGINX alone | Through the gateway | Share |")
    say("|---:|---:|---:|---:|")
    toml = server(extra=side_upstream("grpc", 9102, "http2 = true")
                  + '[[route]]\nname = "grpc"\npath_prefix = "/grpc.Echo"\nupstream = "grpc"\n')
    toml = toml.replace('health_path = "/__health"', 'health_path = "/__health"\nh2c = true')
    g = Gateway(work, toml)
    try:
        wait_up("/__health")

        def h2load(port, m):
            out = M.sh("taskset", "-c", "3", "h2load", "-c", "64", "-m", str(m), "-t", "1",
                       "-D", DURATION.rstrip("s"), "-d", str(body), "-H", "content-type: application/grpc",
                       "-H", "te: trailers", f"http://127.0.0.1:{port}/grpc.Echo/Say")
            rps = float(out.split(" req/s")[0].rsplit(" ", 1)[1])
            ok = int(out.split("status codes: ")[1].split(" 2xx")[0])
            return rps, ok
        rows = {}
        for m in (1, 10):
            (direct, _), (via, ok) = h2load(9102, m), h2load(PORT, m)
            say(f"| {m} | {direct:,.0f}/s | {via:,.0f}/s ({ok:,} answered 200) | {via / direct:.0%} |")
            rows[m] = {"nginx": direct, "gateway": via}
        data["grpc_h2load"] = rows
    finally:
        g.stop()


# --- 7. Several gateways ------------------------------------------------------

ADMIN_TOKEN = "loadtest-admin-not-a-secret"


def fleet_toml(name, port, admin, site, store, peer, role, extra=""):
    return f"""[server]
listen = "127.0.0.1:{port}"
threads = 1
access_log = false
health_path = "/__health"

[admin]
listen = "127.0.0.1:{admin}"
token_sha256 = "{hashlib.sha256(ADMIN_TOKEN.encode()).hexdigest()}"

[[upstream]]
name = "backend"
targets = ["127.0.0.1:9100"]
health_check_interval_secs = 0

[[route]]
name = "api"
path_prefix = "/api"
upstream = "backend"

[[route]]
name = "cached"
path_prefix = "/cached"
upstream = "backend"
cache = {{ ttl_secs = 300 }}

[[route]]
name = "limited"
path_prefix = "/limited"
upstream = "backend"
auth = "api_key"
rate_limit = {{ requests_per_second = 1000, burst = 100 }}

{KEY_TOML}
[rate_limit_store]
redis = "127.0.0.1:{store}"

[cluster]
node = "{name}"
site = "{site}"
store = "127.0.0.1:{store}"
peer_store = "127.0.0.1:{peer}"
role = "{role}"
secret_env = "DWARPAL_FLEET_SECRET"
sync_secs = 1
admin_url = "http://127.0.0.1:{admin}/"
{extra}
"""


class FleetGateway(Gateway):
    def __init__(self, work, name, toml):
        self.cfg = work / f"{name}.toml"
        self.cfg.write_text(toml)
        self.p = subprocess.Popen(
            ["taskset", "-c", "0,1", M.BIN, "run", "--config", str(self.cfg)],
            stdout=subprocess.DEVNULL, stderr=open(work / f"{name}.err", "w"),
            preexec_fn=raise_nofile,
        )


def admin(port, method, path, body=None):
    import urllib.request
    req = urllib.request.Request(f"http://127.0.0.1:{port}/api/{path}", method=method,
                                 data=json.dumps(body).encode() if body is not None else None,
                                 headers={"authorization": f"Bearer {ADMIN_TOKEN}", "content-type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=5) as r:
            return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()
    except OSError as e:
        return 0, str(e)


def get(port, path, headers=None):
    import urllib.request
    req = urllib.request.Request(f"http://127.0.0.1:{port}{path}", headers=headers or {})
    try:
        with urllib.request.urlopen(req, timeout=5) as r:
            return r.status, dict(r.headers)
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers)
    except OSError:
        return 0, {}


def until(check, secs=30):
    t = time.time()
    while time.time() - t < secs:
        if check():
            return time.time() - t
        time.sleep(0.05)
    return None


def oha_bg(url, rate, duration, headers=()):
    args = ["taskset", "-c", "3", "oha", "--no-tui", "--output-format", "json", "-z", duration, "-c", "32",
            "--disable-compression", "-q", str(rate), "--latency-correction"]
    for h in headers:
        args += ["-H", h]
    return subprocess.Popen(args + [url], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)


def oha_result(p):
    d = json.loads(p.communicate()[0])
    codes = d.get("statusCodeDistribution", {})
    errs = {k: v for k, v in d.get("errorDistribution", {}).items() if "deadline" not in k}
    total = sum(codes.values()) + sum(errs.values())
    return {"rps": d["summary"]["requestsPerSec"], "p99": d["latencyPercentiles"]["p99"] * 1000,
            "codes": codes, "errors": errs, "total": total,
            "bad": sum(v for k, v in codes.items() if k != "200") + sum(errs.values())}


def fleet(work):
    say("## Several gateways: one site of two, and a standby site")
    say()
    say("Site main: gateways main1 and main2 with store A. Site dr: gateway dr1 with store B, the standby. "
        "All three gateways share CPUs 0 and 1 (one thread each), so the numbers are what one small machine "
        "gives, not a fleet's.")
    say()
    os.environ["DWARPAL_FLEET_SECRET"] = os.urandom(32).hex()
    stores = {}

    def redis(name, port):
        d = work / f"redis-{name}"
        d.mkdir(exist_ok=True)
        stores[name] = subprocess.Popen(["taskset", "-c", "2", "redis-server", "--port", str(port), "--bind", "127.0.0.1",
                                         "--dir", str(d), "--appendonly", "yes", "--save", ""],
                                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        until(lambda: subprocess.run(["redis-cli", "-p", str(port), "ping"], capture_output=True).returncode == 0, 10)

    redis("a", 16391)
    redis("b", 16392)
    gws = {}

    def start(name, port, admin_port, site, store, peer, role):
        gws[name] = FleetGateway(work, name, fleet_toml(name, port, admin_port, site, store, peer, role))
        if until(lambda: get(port, "/__health")[0] == 200, 20) is None:
            raise RuntimeError(f"{name} did not start: {(work / f'{name}.err').read_text()[-500:]}")

    try:
        start("main1", 18101, 19101, "main", 16391, 16392, "primary")
        start("main2", 18102, 19102, "main", 16391, 16392, "primary")
        start("dr1", 18201, 19201, "dr", 16392, 16391, "standby")

        # a) Config changes made on main1 while all three carry traffic.
        loads = [oha_bg(f"http://127.0.0.1:{p}/api/", 8000, "30s") for p in (18101, 18102, 18201)]
        time.sleep(3)
        lag_main2, lag_dr = [], []
        for i in range(10):
            code, body = admin(19101, "PUT", f"routes/r{i}", {"name": f"r{i}", "path_prefix": f"/r{i}", "upstream": "backend"})
            if code != 200:
                say(f"Change {i} on main1 answered {code}: {body[:200]}")
                continue
            lag_main2.append(until(lambda: get(18102, f"/r{i}/")[0] == 200, 20))
            lag_dr.append(until(lambda: get(18201, f"/r{i}/")[0] == 200, 20))
            time.sleep(1)
        res = [oha_result(p) for p in loads]
        ok2 = [x for x in lag_main2 if x is not None]
        okd = [x for x in lag_dr if x is not None]
        say(f"Config changes: 10 route changes on main1 while each gateway took 8,000 requests/s. "
            f"main2 served each new route {max(ok2, default=0):.1f} s after the change at most ({len(ok2)} of 10), "
            f"dr1 {max(okd, default=0):.1f} s at most ({len(okd)} of 10). Traffic meanwhile: "
            + "; ".join(f"{n} {fmt(r)}" for n, r in zip(("main1", "main2", "dr1"), res)) + ".")
        data["fleet_changes"] = {"lag_main2": lag_main2, "lag_dr": lag_dr, "traffic": res}
        say()

        # b) One rate limit across main1 and main2: 1,000/s for the key,
        # each gateway offered 3,000/s.
        h = [f"x-api-key: {KEY}"]
        loads = [oha_bg(f"http://127.0.0.1:{p}/limited/", 3000, "20s", h) for p in (18101, 18102)]
        res = [oha_result(p) for p in loads]
        allowed = sum(r["codes"].get("200", 0) for r in res) / 20
        say(f"Shared rate limit: one key limited to 1,000 requests/s, offered 3,000/s on each of main1 and main2. "
            f"Together they let through {allowed:,.0f}/s (one gateway alone would have let 1,000/s through on each, "
            f"2,000/s in all); the rest got 429. "
            + "; ".join(f"{n}: {r['codes']}" for n, r in zip(("main1", "main2"), res)) + ".")
        data["fleet_rate_limit"] = {"allowed_per_s": allowed, "traffic": res}
        say()

        # c) Shared cache: 2,000 pages fetched once through main1, then
        # read through main2.
        host = {"host": "shop.example"}
        for i in range(2000):
            get(18101, f"/cached/p{i}", host)
        took = until(lambda: json.loads(admin(19102, "GET", "cache")[1]).get("routes", [{}]) and
                     sum(r.get("from_fleet", 0) for r in json.loads(admin(19102, "GET", "cache")[1])["routes"]) >= 2000, 30)
        hits = sum(1 for i in range(2000) if get(18102, f"/cached/p{i}", host)[1].get("x-cache") == "HIT")
        copied = (f"main2 had copies of all of them {took:.1f} s after the last fetch" if took is not None
                  else "main2 did not get all 2,000 copies within 30 s")
        say(f"Shared cache: 2,000 pages fetched once through main1; {copied}, "
            f"and answered {hits:,} of the 2,000 from its cache without asking the upstream.")
        r = oha(f"http://127.0.0.1:18102/cached/p(1?[0-9]{{1,3}})", ["host: shop.example"], extra=["--rand-regex-url"])
        say(f"Reading those pages through main2 at full speed: {fmt(r)}.")
        data["fleet_cache"] = {"copied_after_s": took, "hits": hits, "read": r}
        say()

        # d) Site main is lost while traffic runs; dr1 is promoted and takes
        # a change.
        load = oha_bg("http://127.0.0.1:18201/api/", 10000, "30s")
        main_load = oha_bg("http://127.0.0.1:18101/api/", 5000, "30s")
        time.sleep(5)
        t0 = time.time()
        for n in ("main1", "main2"):
            gws.pop(n).stop()
        stores["a"].kill()
        stores["a"].wait()
        out = subprocess.run([M.BIN, "cluster", "promote", "--config", str(work / "dr1.toml"), "--site", "dr"],
                             capture_output=True, text=True)
        promoted = time.time() - t0
        took = until(lambda: admin(19201, "PUT", "routes/after", {"name": "after", "path_prefix": "/after", "upstream": "backend"})[0] == 200, 30)
        serves = until(lambda: get(18201, "/after/")[0] == 200, 10)
        r = oha_result(load)
        lost = oha_result(main_load)
        say(f"Failover: while dr1 took 10,000 requests/s, site main (both gateways and store A) was stopped and dr1 "
            f"promoted with `dwarpal cluster promote` ({promoted:.1f} s after the loss; exit {out.returncode}). dr1 took a change "
            + (f"{promoted + took:.1f} s after the loss" if took is not None else "never (30 s)")
            + (f" and served it {serves:.1f} s later" if serves is not None else "")
            + f". dr1's traffic through it all: {fmt(r)}. (Traffic sent to main1 failed once it was gone, as expected: "
            f"{lost['bad']:,} of {lost['total']:,}.)")
        data["fleet_failover"] = {"promote_s": promoted, "change_s": took, "dr1": r, "main1": lost,
                                  "promote_out": out.stdout[-500:] + out.stderr[-500:]}
        say()
    finally:
        for g in gws.values():
            g.stop()
        for s in stores.values():
            s.kill()
            s.wait()


def main():
    parts = sys.argv[1:] or ["scale", "hostile"]
    raise_nofile()
    out = Path(os.environ.get("OUT", M.HERE / "results" / time.strftime("%Y%m%dT%H%M%SZ-extra", time.gmtime())))
    out.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp())
    (work / "up.conf").write_text((M.HERE / "upstream.conf").read_text().replace("PORT", "9100")
                                  .replace("keepalive_requests 1000000;", "keepalive_requests 1000000;\n    client_max_body_size 0;"))
    (work / "big.json").write_text("[]\n")
    subprocess.run(["docker", "rm", "-f", "modules-up"], capture_output=True)
    M.sh("docker", "run", "-d", "--name", "modules-up", "--network", "host", "--cpuset-cpus", "2",
         "-v", f"{work / 'up.conf'}:/etc/nginx/nginx.conf:ro", "-v", f"{work / 'big.json'}:/srv/big.json:ro", M.UPSTREAM_IMAGE)
    time.sleep(1)
    try:
        for p in parts:
            {"scale": scale, "hostile": hostile, "features": features, "fleet": fleet}[p](work)
    finally:
        subprocess.run(["docker", "rm", "-f", "modules-up"], capture_output=True)
        (out / "extra.md").write_text("\n".join(report) + "\n")
        (out / "extra.json").write_text(json.dumps(data, indent=1, default=str))


if __name__ == "__main__":
    main()
