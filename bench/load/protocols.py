#!/usr/bin/env python3
# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
"""Load tests for encrypted traffic and newer protocols from clients:
HTTPS with HTTP/1.1, HTTP/2 (over TLS and cleartext h2c) and HTTP/3 over
QUIC, on each engine, with NGINX as the reference.

    bench/load/protocols.py                 # every part, both engines and NGINX
    bench/load/protocols.py speed           # requests/s per protocol
    bench/load/protocols.py handshakes      # new TLS connections a second, CPU per handshake
    bench/load/protocols.py download        # 1 MiB answers: throughput per protocol
    bench/load/protocols.py spike hostile   # a rush of TLS clients; clients that never finish a handshake
    bench/load/protocols.py soak            # HTTPS, HTTP/2 and HTTP/3 at once for SOAK
    ENGINES="pingora" bench/load/protocols.py speed

Each part passes or fails (see README.md). Results go to OUT (default
results/<timestamp>-protocols/) as protocols.md and protocols.json.

Needs what modules.py needs, oha built with HTTP/3 (`cargo install oha
--locked --version 1.17.0 --features http3`) and openssl (for the test
certificate). Gateway on CPUs 0 and 1, upstream on CPU 2, oha on CPU 3.
Settings: ENGINES (core pingora), DURATION (10s), SOAK (5m), SOAK_RATE
(per protocol, 5000), SPIKE_CONNECTIONS (2048), STALLED (2000), NO_NGINX.
"""

import json
import os
import resource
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
SOAK = os.environ.get("SOAK", "5m")
SOAK_RATE = int(os.environ.get("SOAK_RATE", "5000"))
SPIKE = int(os.environ.get("SPIKE_CONNECTIONS", "2048"))
STALLED = int(os.environ.get("STALLED", "2000"))
ENGINES = os.environ.get("ENGINES", "core pingora").split()
# Each engine on its own ports, so all can be up at once; only one is
# loaded at a time, and an idle one costs nothing.
PORTS = {"core": (8091, 8443), "pingora": (8092, 8445), "nginx": (None, 8444)}
report, data, verdicts = [], {}, []


def say(line=""):
    print(line, flush=True)
    report.append(line)


def verdict(name, ok, why):
    verdicts.append((name, ok, why))
    say(f"**{'PASS' if ok else 'FAIL'}** {name}: {why}")
    say()


def raise_nofile():
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    resource.setrlimit(resource.RLIMIT_NOFILE, (hard, hard))


UPSTREAM = """worker_processes 1;
error_log /dev/stderr warn;
events { worker_connections 16384; }
http {
    access_log off;
    keepalive_requests 1000000;
    server {
        listen 127.0.0.1:9100 reuseport;
        location = /health { return 200 "ok\\n"; }
        location /api/big { root /srv; default_type application/json; try_files /big.json =404; }
        location /api/mib { root /srv; default_type application/octet-stream; try_files /mib.bin =404; }
        location / { default_type text/plain; return 200 "ok\\n"; }
    }
}
"""

# NGINX as a TLS gateway in front of the same upstream, as the reference
# for HTTPS and HTTP/2: 2 workers on the gateway's 2 CPUs.
NGINX = """worker_processes 2;
error_log /dev/stderr warn;
events { worker_connections 16384; }
http {
    access_log off;
    keepalive_requests 1000000;
    upstream b { server 127.0.0.1:9100; keepalive 64; }
    server {
        listen 127.0.0.1:8444 ssl reuseport;
        http2 on;
        ssl_certificate /c/cert.pem;
        ssl_certificate_key /c/key.pem;
        location / { proxy_pass http://b; proxy_http_version 1.1; proxy_set_header Connection ""; }
    }
}
"""


def gateway_toml(work, engine):
    http, https = PORTS[engine]
    return f"""[server]
listen = "127.0.0.1:{http}"
threads = 2
access_log = false
engine = "{engine}"
h2c = true

[server.tls]
listen = "127.0.0.1:{https}"
cert_file = "{work}/cert.pem"
key_file = "{work}/key.pem"
http3 = {"true" if engine == "core" else "false"}

[[upstream]]
name = "backend"
targets = ["127.0.0.1:9100"]
health_check_interval_secs = 0

[[route]]
name = "api"
path_prefix = "/api"
upstream = "backend"
"""


class Gateway:
    def __init__(self, work, engine):
        self.engine = engine
        cfg = work / f"gw-{engine}.toml"
        cfg.write_text(gateway_toml(work, engine))
        self.p = subprocess.Popen(
            ["taskset", "-c", "0,1", M.BIN, "run", "--config", str(cfg)],
            stdout=subprocess.DEVNULL, stderr=open(work / f"gw-{engine}.err", "w"),
            preexec_fn=raise_nofile,
        )
        for _ in range(60):
            if curl(f"https://127.0.0.1:{PORTS[engine][1]}/api/") == "200":
                return
            time.sleep(0.5)
        raise RuntimeError(f"{engine} gateway never answered over HTTPS")

    def cpu_secs(self):
        f = open(f"/proc/{self.p.pid}/stat").read().rsplit(")", 1)[1].split()
        return (int(f[11]) + int(f[12])) / os.sysconf("SC_CLK_TCK")

    def rss_mib(self):
        for line in open(f"/proc/{self.p.pid}/status"):
            if line.startswith("VmRSS"):
                return int(line.split()[1]) / 1024
        return 0

    def fds(self):
        return len(os.listdir(f"/proc/{self.p.pid}/fd"))

    def alive(self):
        return self.p.poll() is None

    def stop(self):
        self.p.terminate()
        self.p.wait()


class Nginx:
    engine = "nginx"

    def __init__(self, work):
        subprocess.run(["docker", "rm", "-f", "protocols-nginx"], capture_output=True)
        M.sh("docker", "run", "-d", "--name", "protocols-nginx", "--network", "host", "--cpuset-cpus", "0,1",
             "-v", f"{work / 'nginx.conf'}:/etc/nginx/nginx.conf:ro", "-v", f"{work}:/c:ro", M.NGINX_IMAGE)
        for _ in range(60):
            if curl(f"https://127.0.0.1:{PORTS['nginx'][1]}/api/") == "200":
                break
            time.sleep(0.5)
        pids = M.sh("docker", "top", "protocols-nginx", "-eo", "pid,args").splitlines()
        self.pids = [line.split()[0] for line in pids if "worker process" in line]

    def cpu_secs(self):
        t = 0
        for pid in self.pids:
            f = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
            t += int(f[11]) + int(f[12])
        return t / os.sysconf("SC_CLK_TCK")

    def stop(self):
        subprocess.run(["docker", "rm", "-f", "protocols-nginx"], capture_output=True)


def curl(url, *extra):
    r = subprocess.run(["curl", "-sk", "-o", "/dev/null", "-w", "%{http_code}", "--max-time", "2", *extra, url],
                       capture_output=True, text=True)
    return r.stdout


def oha_args(url, proto, conns, streams, rate=None, duration=DURATION, keepalive=True):
    args = ["taskset", "-c", "3", "oha", "--no-tui", "--output-format", "json", "--insecure",
            "--disable-compression", "-z", duration, "-c", str(conns)]
    if proto == "h2":
        args += ["--http2", "-p", str(streams)]
    elif proto == "h3":
        args += ["--http-version", "3", "-p", str(streams)]
    if not keepalive:
        args.append("--disable-keepalive")
    if rate:
        args += ["-q", str(rate), "--latency-correction"]
    return args + [url]


def summarize(d):
    codes = d.get("statusCodeDistribution", {})
    errs = {k: v for k, v in d.get("errorDistribution", {}).items() if "deadline" not in k}
    bad = sum(v for k, v in codes.items() if k != "200") + sum(errs.values())
    lp = d.get("latencyPercentiles", {})
    return {"rps": d["summary"]["requestsPerSec"] or 0, "p99": (lp.get("p99") or 0) * 1000,
            "ok": codes.get("200", 0), "bad": bad, "codes": codes, "errors": errs,
            "bytes_per_sec": d["summary"].get("sizePerSec") or 0}


def oha(*a, **kw):
    return summarize(json.loads(M.sh(*oha_args(*a, **kw))))


def fmt(r):
    s = f"{r['rps']:,.0f}/s, p99 {r['p99']:.1f} ms"
    if r["bad"]:
        s += f", **{r['bad']} failed** ({r['codes']} {r['errors']})"
    return s


# name: (label, scheme, proto, connections, streams per connection)
SPEED = {
    "h1": ("HTTP/1.1, cleartext", "http", "h1", 64, 1),
    "h1s": ("HTTP/1.1 over TLS", "https", "h1", 64, 1),
    "h2c": ("HTTP/2 cleartext (h2c), 16 connections x 8 streams", "http", "h2", 16, 8),
    "h2": ("HTTP/2 over TLS, 16 connections x 8 streams", "https", "h2", 16, 8),
    "h2_1": ("HTTP/2 over TLS, 1 connection x 128 streams", "https", "h2", 1, 128),
    "h3": ("HTTP/3 over QUIC, 16 connections x 8 streams", "https", "h3", 16, 8),
    "h3_1": ("HTTP/3 over QUIC, 1 connection x 128 streams", "https", "h3", 1, 128),
}


def supports(gw, proto, scheme):
    if gw.engine == "nginx":
        return scheme == "https" and proto != "h3"
    if gw.engine == "pingora":
        return proto != "h3"
    return True


def url_for(gw, scheme, path="/api/"):
    http, https = PORTS[gw.engine]
    return f"{scheme}://127.0.0.1:{http if scheme == 'http' else https}{path}"


def speed(gws):
    say("## Requests a second, per protocol")
    say()
    say("Small answers (3 bytes), flat out for " + DURATION + ".")
    say()
    say("| Protocol | " + " | ".join(g.engine for g in gws) + " |")
    say("|---|" + "---:|" * len(gws))
    bad = 0
    for name, (label, scheme, proto, conns, streams) in SPEED.items():
        cells = []
        for g in gws:
            if not supports(g, proto, scheme):
                cells.append("n/a")
                continue
            r = oha(url_for(g, scheme), proto, conns, streams)
            data.setdefault("speed", {}).setdefault(g.engine, {})[name] = r
            bad += r["bad"] if g.engine != "nginx" else 0
            cells.append(fmt(r))
        say(f"| {label} | " + " | ".join(cells) + " |")
    say()
    verdict("speed", bad == 0, f"{bad} requests failed through Dwarpal")


def handshakes(gws):
    say("## New TLS connections")
    say()
    say("Each request on a new connection (full TLS 1.3 handshake, no "
        "resumption), 64 at a time. CPU is the gateway's, over the run; oha "
        "on its one CPU does the client half of every handshake, so the rate "
        "can be its limit: CPU per handshake is the number to compare.")
    say()
    say("| | New connections/s | p99 | Gateway CPU | CPU per connection |")
    say("|---|---:|---:|---:|---:|")
    results = {}
    for g in gws:
        secs = float(DURATION.rstrip("s"))
        c0 = g.cpu_secs()
        r = oha(url_for(g, "https"), "h1", 64, 1, keepalive=False)
        cpu = g.cpu_secs() - c0
        per = cpu / max(r["ok"], 1) * 1e6
        results[g.engine] = dict(r, cpu_pct=cpu / secs * 100, us_per_conn=per)
        say(f"| {g.engine} | {r['rps']:,.0f}/s | {r['p99']:.1f} ms | {cpu / secs * 100:.0f}% | {per:.0f} us |"
            + (f" **{r['bad']} failed**" if r["bad"] else ""))
    data["handshakes"] = results
    say()
    dw = {k: v for k, v in results.items() if k != "nginx"}
    failed = sum(v["bad"] for v in dw.values())
    ref = results.get("nginx", {}).get("us_per_conn")
    worst = max(v["us_per_conn"] for v in dw.values())
    ok = failed == 0 and (ref is None or worst <= 1.5 * ref)
    verdict("handshakes", ok, f"{failed} failed; most CPU per new connection {worst:.0f} us"
            + (f" against NGINX's {ref:.0f} us (at most 1.5x passes)" if ref else ""))


def download(gws):
    say("## 1 MiB answers")
    say()
    say("Throughput with large answers, where HTTP/2 and HTTP/3 flow control "
        "windows matter. 16 requests at a time (HTTP/2 and HTTP/3: 4 connections "
        "x 4 streams).")
    say()
    say("| Protocol | " + " | ".join(g.engine for g in gws) + " |")
    say("|---|" + "---:|" * len(gws))
    bad = 0
    rows = [("HTTP/1.1, cleartext", "http", "h1", 16, 1), ("HTTP/1.1 over TLS", "https", "h1", 16, 1),
            ("HTTP/2 over TLS", "https", "h2", 4, 4), ("HTTP/2 over TLS, 1 connection x 16", "https", "h2", 1, 16),
            ("HTTP/3", "https", "h3", 4, 4)]
    for label, scheme, proto, conns, streams in rows:
        cells = []
        for g in gws:
            if not supports(g, proto, scheme):
                cells.append("n/a")
                continue
            r = oha(url_for(g, scheme, "/api/mib"), proto, conns, streams)
            data.setdefault("download", {}).setdefault(g.engine, {})[label] = r
            bad += r["bad"] if g.engine != "nginx" else 0
            cells.append(f"{r['bytes_per_sec'] / 2**20:,.0f} MiB/s ({r['rps']:,.0f}/s)"
                         + (f", **{r['bad']} failed**" if r["bad"] else ""))
        say(f"| {label} | " + " | ".join(cells) + " |")
    say()
    verdict("download", bad == 0, f"{bad} downloads failed through Dwarpal")


def oha_bg(*a, **kw):
    return subprocess.Popen(oha_args(*a, **kw), stdout=subprocess.PIPE, text=True)


def result(p):
    out, _ = p.communicate()
    return summarize(json.loads(out))


def spike(gws):
    say("## A rush of TLS clients")
    say()
    say(f"5,000 requests/s over HTTPS on 64 connections, while {SPIKE:,} new "
        "TLS clients connect at once and go flat out for 10 s.")
    say()
    for g in gws:
        if g.engine == "nginx":
            continue
        calm = oha_bg(url_for(g, "https"), "h1", 64, 1, rate=5000, duration="20s")
        time.sleep(5)
        rush = oha(url_for(g, "https"), "h1", SPIKE, 1, duration="10s")
        calm = result(calm)
        data.setdefault("spike", {})[g.engine] = {"calm": calm, "rush": rush}
        say(f"- {g.engine}: rush {fmt(rush)}; steady clients beside it {fmt(calm)}")
        verdict(f"spike ({g.engine})", rush["bad"] == 0 and calm["bad"] == 0 and g.alive(),
                f"{rush['bad'] + calm['bad']} failed")


def stall(port, n, hold):
    """n TCP connections to the HTTPS port that never send a ClientHello.
    Returns how many the gateway closed within `hold` seconds."""
    socks = []
    for _ in range(n):
        s = socket.socket()
        s.setblocking(True)
        try:
            s.connect(("127.0.0.1", port))
            socks.append(s)
        except OSError:
            s.close()
    deadline = time.time() + hold
    closed = set()
    while time.time() < deadline and len(closed) < len(socks):
        for i, s in enumerate(socks):
            if i in closed:
                continue
            s.settimeout(0.001)
            try:
                if s.recv(1) == b"":
                    closed.add(i)
            except (TimeoutError, BlockingIOError):
                pass
            except OSError:
                closed.add(i)
        time.sleep(0.5)
    for s in socks:
        s.close()
    return len(socks), len(closed)


# How long each engine gives a client to finish its TLS handshake: the
# core engine's own limit, and Pingora's, fixed in its listener.
HANDSHAKE_LIMIT = {"core": 10, "pingora": 60}


def hostile(gws):
    say("## Clients that never finish a handshake")
    say()
    say(f"{STALLED:,} TCP connections to the HTTPS port that send nothing "
        "(a TLS slowloris), while 5,000 requests/s go over HTTPS beside them. "
        "The gateway should close them once its handshake limit is up (core "
        "engine 10 s, Pingora 60 s, fixed in Pingora) and keep serving.")
    say()
    for g in gws:
        if g.engine == "nginx":
            continue
        hold = HANDSHAKE_LIMIT[g.engine] + 10
        calm = oha_bg(url_for(g, "https"), "h1", 64, 1, rate=5000, duration=f"{hold + 5}s")
        time.sleep(2)
        opened, closed = stall(PORTS[g.engine][1], STALLED, hold)
        calm = result(calm)
        data.setdefault("hostile", {})[g.engine] = {"opened": opened, "closed": closed, "calm": calm}
        say(f"- {g.engine}: {closed:,} of {opened:,} closed by the gateway within {hold} s; "
            f"steady clients beside them {fmt(calm)}")
        verdict(f"stalled handshakes ({g.engine})", closed == opened and calm["bad"] == 0,
                f"{opened - closed} left open, {calm['bad']} failed")


def soak(gws):
    say("## Soak: HTTPS, HTTP/2 and HTTP/3 at once")
    say()
    say(f"{SOAK_RATE:,} requests/s each over HTTP/1.1 over TLS (64 "
        f"connections), HTTP/2 (16 x 4) and, on the core engine, HTTP/3 "
        f"(16 x 4), for {SOAK}; plus 50 new TLS connections a second. Memory and "
        "open files are sampled every 5 s; over the second half memory may "
        "grow by at most 5% (or 2 MiB) and open files by at most 64.")
    say()
    for g in gws:
        if g.engine == "nginx":
            continue
        runs = [oha_bg(url_for(g, "https"), "h1", 64, 1, rate=SOAK_RATE, duration=SOAK),
                oha_bg(url_for(g, "https"), "h2", 16, 4, rate=SOAK_RATE, duration=SOAK),
                oha_bg(url_for(g, "https"), "h1", 8, 1, rate=50, duration=SOAK, keepalive=False)]
        if g.engine == "core":
            runs.append(oha_bg(url_for(g, "https"), "h3", 16, 4, rate=SOAK_RATE, duration=SOAK))
        samples = []
        while any(p.poll() is None for p in runs):
            samples.append((time.time(), g.rss_mib(), g.fds()))
            time.sleep(5)
        rs = [result(p) for p in runs]
        names = ["https", "h2", "new_tls", "h3"][:len(rs)]
        half = samples[len(samples) // 2:] or samples
        grow = half[-1][1] - half[0][1]
        fd_grow = half[-1][2] - half[0][2]
        data.setdefault("soak", {})[g.engine] = {"runs": dict(zip(names, rs)), "samples": samples}
        for n, r in zip(names, rs):
            say(f"- {g.engine}, {n}: {fmt(r)} ({r['ok']:,} answered)")
        say(f"- {g.engine}: memory {half[0][1]:.0f} -> {half[-1][1]:.0f} MiB over the second half "
            f"(peak {max(s[1] for s in samples):.0f}), open files {half[0][2]} -> {half[-1][2]}")
        failed = sum(r["bad"] for r in rs)
        ok = failed == 0 and grow <= max(2, 0.05 * half[0][1]) and fd_grow <= 64 and g.alive()
        verdict(f"soak ({g.engine})", ok, f"{failed} failed, memory +{grow:.1f} MiB, open files {fd_grow:+d}")


PARTS = {"speed": speed, "handshakes": handshakes, "download": download,
         "spike": spike, "hostile": hostile, "soak": soak}


def main():
    parts = sys.argv[1:] or list(PARTS)
    raise_nofile()
    # A relative OUT is under this folder, as with run.sh.
    out = M.HERE / os.environ.get("OUT", "results/" + time.strftime("%Y%m%dT%H%M%SZ-protocols", time.gmtime()))
    out.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp())
    M.sh("openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes",
         "-keyout", str(work / "key.pem"), "-out", str(work / "cert.pem"), "-days", "7",
         "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost,IP:127.0.0.1")
    os.chmod(work, 0o755)
    os.chmod(work / "key.pem", 0o644)  # NGINX's container reads it
    (work / "up.conf").write_text(UPSTREAM)
    (work / "nginx.conf").write_text(NGINX)
    (work / "big.json").write_text("[]\n")
    (work / "mib.bin").write_bytes(os.urandom(1 << 20))
    subprocess.run(["docker", "rm", "-f", "protocols-up"], capture_output=True)
    M.sh("docker", "run", "-d", "--name", "protocols-up", "--network", "host", "--cpuset-cpus", "2",
         "-v", f"{work / 'up.conf'}:/etc/nginx/nginx.conf:ro", "-v", f"{work / 'big.json'}:/srv/big.json:ro",
         "-v", f"{work / 'mib.bin'}:/srv/mib.bin:ro", M.UPSTREAM_IMAGE)
    time.sleep(1)
    commit = M.sh("git", "-C", str(M.ROOT), "rev-parse", "--short", "HEAD").strip()
    say(f"# Protocols: {time.strftime('%Y-%m-%d', time.gmtime())}, {os.cpu_count()} CPUs, commit {commit}")
    say()
    gws = []
    try:
        gws = [Gateway(work, e) for e in ENGINES]
        if not os.environ.get("NO_NGINX"):
            gws.append(Nginx(work))
        for part in parts:
            PARTS[part](gws)
    finally:
        for g in gws:
            g.stop()
        subprocess.run(["docker", "rm", "-f", "protocols-up", "protocols-nginx"], capture_output=True)
        failed = [n for n, ok, _ in verdicts if not ok]
        say(f"{len(verdicts) - len(failed)} of {len(verdicts)} passed" + (f"; failed: {', '.join(failed)}" if failed else ""))
        (out / "protocols.md").write_text("\n".join(report) + "\n")
        (out / "protocols.json").write_text(json.dumps(data, indent=1, default=str))
        for e in ENGINES:
            err = work / f"gw-{e}.err"
            if err.exists():
                (out / f"gateway-{e}.stderr").write_text(err.read_text())
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
