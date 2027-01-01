#!/usr/bin/env python3
# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
"""What each module costs, on Dwarpal, Kong and NGINX.

For each module (API key, rate limits, CORS, header changes, rewrite,
access log, OpenAPI checks, response cache, compression), each gateway is
started with only that module on, on one route, and loaded with oha. The
same settings are used on each gateway as far as it has the module; a
module a gateway lacks in its open-source build is marked n/a.

    bench/load/modules.py                      # all three, every module
    bench/load/modules.py dwarpal kong         # some gateways
    MODULES="bare api_key gzip" bench/load/modules.py

Needs docker, oha, taskset and a Dwarpal binary (cargo build --release, or
DWARPAL_BIN). Gateways on CPUs 0 and 1, the upstream on CPU 2, oha on
CPU 3, as in bench/run.sh. Settings: RUNS (2), DURATION (8s),
CONNECTIONS (64), OUT.
"""

import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
BIN = os.environ.get("DWARPAL_BIN", str(ROOT / "target/release/dwarpal"))
RUNS = int(os.environ.get("RUNS", "2"))
DURATION = os.environ.get("DURATION", "8s")
CONNS = os.environ.get("CONNECTIONS", "64")
KONG_IMAGE = "kong/kong:3.9.5"
NGINX_IMAGE = "nginx:1.29.8"
UPSTREAM_IMAGE = "nginx:1.29.8-alpine"
PORT = 8091
KEY = "loadtest-key-not-a-secret"
KEY_SHA = "731b74765307bca52eae53728ee760af4088b52c033d5e8341c77977eb6c6b1f"
HUGE = 1000000  # a limit that is checked on every request but never reached

# name: (label, path, oha headers)
MODULES = {
    "bare": ("No modules", "/api/", []),
    "api_key": ("API key", "/api/", [f"x-api-key: {KEY}"]),
    "key_limit": ("API key + per-key rate limit", "/api/", [f"x-api-key: {KEY}"]),
    "ip_limit": ("Per-IP rate limit", "/api/", []),
    "route_limit": ("Route-wide rate limit", "/api/", []),
    "allow_ips": ("IP allow list", "/api/", []),
    "cors": ("CORS", "/api/", ["origin: https://app.example.com"]),
    "req_headers": ("Request header changes", "/api/", []),
    "resp_headers": ("Response header changes", "/api/", []),
    "rewrite": ("Path rewrite", "/api/v1/", []),
    "access_log": ("Access log", "/api/", []),
    "openapi": ("OpenAPI request checks", "/api/items/7?limit=5", []),
    "cache": ("Response cache (hits)", "/api/", []),
    "big": ("8 KiB JSON, not compressed", "/api/big", []),
    "gzip": ("8 KiB JSON, gzip", "/api/big", ["accept-encoding: gzip"]),
    "br": ("8 KiB JSON, brotli", "/api/big", ["accept-encoding: br"]),
    "cache_gzip": ("8 KiB JSON, cached, gzip", "/api/big", ["accept-encoding: gzip"]),
    "cache_br": ("8 KiB JSON, cached, brotli", "/api/big", ["accept-encoding: br"]),
}

OPENAPI = """openapi: 3.0.3
info: {title: items, version: "1"}
paths:
  /api/items/{id}:
    get:
      parameters:
        - {name: id, in: path, required: true, schema: {type: integer}}
        - {name: limit, in: query, required: false, schema: {type: integer, maximum: 100}}
      responses: {"200": {description: ok}}
"""


def sh(*args, **kw):
    return subprocess.run(args, check=True, capture_output=True, text=True, **kw).stdout


# --- Dwarpal ---------------------------------------------------------------

DWARPAL_ROUTE = {
    "api_key": 'auth = "api_key"',
    "key_limit": f'auth = "api_key"\nrate_limit = {{ requests_per_second = {HUGE}, burst = {HUGE} }}',
    "ip_limit": f"ip_rate_limit = {{ requests_per_second = {HUGE}, burst = {HUGE} }}",
    "route_limit": f"total_rate_limit = {{ requests_per_second = {HUGE}, burst = {HUGE} }}",
    "allow_ips": 'allow_ips = ["127.0.0.0/8", "10.0.0.0/8"]',
    "cors": 'cors = { allow_origins = ["https://app.example.com"] }',
    "req_headers": 'request_headers = { set = { "x-env" = "prod" }, remove = ["cookie"] }',
    "resp_headers": 'response_headers = { set = { "x-served-by" = "gateway" }, remove = ["server"] }',
    "rewrite": 'rewrite = { from = "/api/v1/", to = "/api/" }',
    "openapi": 'openapi = { spec = "items" }',
    "cache": "cache = { ttl_secs = 60 }",
    "big": "compress = { min_bytes = 512 }",
    "gzip": "compress = { min_bytes = 512 }",
    "br": "compress = { min_bytes = 512 }",
    "cache_gzip": "compress = { min_bytes = 512 }\ncache = { ttl_secs = 60 }",
    "cache_br": "compress = { min_bytes = 512 }\ncache = { ttl_secs = 60 }",
}


def dwarpal(module, work):
    (work / "spec.yaml").write_text(OPENAPI)
    cfg = f"""[server]
listen = "127.0.0.1:{PORT}"
threads = 2
access_log = {"true" if module == "access_log" else "false"}

[cache]

[[upstream]]
name = "backend"
targets = ["127.0.0.1:9100"]
health_check_interval_secs = 0

[[route]]
name = "api"
path_prefix = "/api"
upstream = "backend"
{DWARPAL_ROUTE.get(module, "")}

[[api_key]]
name = "loadtest"
key_sha256 = "{KEY_SHA}"

[[openapi]]
name = "items"
file = "{work / 'spec.yaml'}"
"""
    (work / "dwarpal.toml").write_text(cfg)
    p = subprocess.Popen(
        ["taskset", "-c", "0,1", BIN, "run", "--config", str(work / "dwarpal.toml")],
        stdout=subprocess.DEVNULL, stderr=open(work / "dwarpal.err", "w"),
    )
    return lambda: (p.terminate(), p.wait())


# --- Kong (open source, DB-less) ---------------------------------------------

def kong_plugins(module):
    p = {
        "api_key": [{"name": "key-auth", "config": {"key_names": ["x-api-key"]}}],
        "key_limit": [
            {"name": "key-auth", "config": {"key_names": ["x-api-key"]}},
            {"name": "rate-limiting", "config": {"second": HUGE, "limit_by": "consumer", "policy": "local"}},
        ],
        "ip_limit": [{"name": "rate-limiting", "config": {"second": HUGE, "limit_by": "ip", "policy": "local"}}],
        "route_limit": [{"name": "rate-limiting", "config": {"second": HUGE, "limit_by": "service", "policy": "local"}}],
        "allow_ips": [{"name": "ip-restriction", "config": {"allow": ["127.0.0.0/8", "10.0.0.0/8"]}}],
        "cors": [{"name": "cors", "config": {"origins": ["https://app.example.com"]}}],
        "req_headers": [{"name": "request-transformer", "config": {"add": {"headers": ["x-env:prod"]}, "remove": {"headers": ["cookie"]}}}],
        "resp_headers": [{"name": "response-transformer", "config": {"add": {"headers": ["x-served-by:gateway"]}, "remove": {"headers": ["server"]}}}],
        "cache": [{"name": "proxy-cache", "config": {"strategy": "memory", "cache_ttl": 60, "content_type": ["text/plain"], "response_code": [200]}}],
        "cache_gzip": [{"name": "proxy-cache", "config": {"strategy": "memory", "cache_ttl": 60, "content_type": ["application/json"], "response_code": [200]}}],
    }
    return p.get(module, [])


def kong(module, work):
    if module in ("openapi", "br", "cache_br"):
        return None  # open-source Kong has no OpenAPI checks and no brotli
    route = {"name": "api", "paths": ["/api"], "strip_path": False, "plugins": kong_plugins(module)}
    service = {"name": "backend", "url": "http://127.0.0.1:9100", "routes": [route]}
    if module == "rewrite":
        route.update(paths=["/api/v1/"], strip_path=True)
        service["url"] = "http://127.0.0.1:9100/api/"
    doc = {"_format_version": "3.0", "services": [service],
           "consumers": [{"username": "loadtest", "keyauth_credentials": [{"key": KEY}]}]}
    (work / "kong.yml").write_text(json.dumps(doc))
    env = {
        "KONG_DATABASE": "off", "KONG_DECLARATIVE_CONFIG": "/kong/kong.yml",
        "KONG_PROXY_LISTEN": f"0.0.0.0:{PORT} reuseport", "KONG_ADMIN_LISTEN": "off",
        "KONG_STATUS_LISTEN": "off", "KONG_NGINX_WORKER_PROCESSES": "2",
        "KONG_PROXY_ACCESS_LOG": "/dev/null" if module == "access_log" else "off",
        "KONG_PROXY_ERROR_LOG": "/dev/stderr", "KONG_LOG_LEVEL": "warn",
    }
    if module in ("gzip", "big", "cache_gzip"):
        env.update(KONG_NGINX_PROXY_GZIP="on", KONG_NGINX_PROXY_GZIP_TYPES="application/json",
                   KONG_NGINX_PROXY_GZIP_COMP_LEVEL="6", KONG_NGINX_PROXY_GZIP_MIN_LENGTH="512")
    args = ["docker", "run", "-d", "--name", "modules-gw", "--network", "host", "--cpuset-cpus", "0,1",
            "-v", f"{work / 'kong.yml'}:/kong/kong.yml:ro"]
    for k, v in env.items():
        args += ["-e", f"{k}={v}"]
    sh(*args, KONG_IMAGE)
    return lambda: sh("docker", "rm", "-f", "modules-gw")


# --- NGINX (open source) -----------------------------------------------------

def nginx(module, work):
    if module in ("openapi", "br", "cache_br"):
        return None  # stock NGINX has no OpenAPI checks and no brotli
    http, loc = [], []
    key_check = ['if ($key_ok = 0) { return 401; }']
    if module in ("api_key", "key_limit"):
        http.append(f'map $http_x_api_key $key_ok {{ default 0; "{KEY}" 1; }}')
        loc += key_check
    if module == "key_limit":
        http.append(f"limit_req_zone $http_x_api_key zone=k:10m rate={HUGE}r/s;")
        loc.append(f"limit_req zone=k burst={HUGE} nodelay;")
    if module == "ip_limit":
        http.append(f"limit_req_zone $binary_remote_addr zone=k:10m rate={HUGE}r/s;")
        loc.append(f"limit_req zone=k burst={HUGE} nodelay;")
    if module == "route_limit":
        http.append(f"limit_req_zone $server_name zone=k:10m rate={HUGE}r/s;")
        loc.append(f"limit_req zone=k burst={HUGE} nodelay;")
    if module == "allow_ips":
        loc += ["allow 127.0.0.0/8;", "allow 10.0.0.0/8;", "deny all;"]
    if module == "cors":
        http.append('map $http_origin $cors { default ""; "https://app.example.com" $http_origin; }')
        loc += ["add_header Access-Control-Allow-Origin $cors always;", "add_header Vary Origin always;"]
    if module == "req_headers":
        loc += ["proxy_set_header x-env prod;", 'proxy_set_header Cookie "";']
    if module == "resp_headers":
        loc += ["add_header x-served-by gateway;", "proxy_hide_header Server;"]
    if module in ("cache", "cache_gzip"):
        http.append("proxy_cache_path /tmp/cache keys_zone=c:10m max_size=16m;")
        loc += ["proxy_cache c;", "proxy_cache_valid 200 60s;"]
    if module in ("gzip", "big", "cache_gzip"):
        http += ["gzip on;", "gzip_types application/json;", "gzip_comp_level 6;", "gzip_min_length 512;", "gzip_proxied any;"]
    target = "http://backend"
    prefix = "/api"
    if module == "rewrite":
        prefix, target = "/api/v1/", "http://backend/api/"
    conf = f"""worker_processes 2;
error_log /dev/stderr warn;
events {{ worker_connections 16384; }}
http {{
    access_log {"/dev/null" if module == "access_log" else "off"};
    keepalive_requests 1000000;
    upstream backend {{ server 127.0.0.1:9100; keepalive 256; }}
    {chr(10).join(http)}
    server {{
        listen 127.0.0.1:{PORT} reuseport;
        location {prefix} {{
            {chr(10).join(loc)}
            proxy_pass {target};
            proxy_http_version 1.1;
            proxy_set_header Connection "";
        }}
    }}
}}
"""
    (work / "nginx.conf").write_text(conf)
    sh("docker", "run", "-d", "--name", "modules-gw", "--network", "host", "--cpuset-cpus", "0,1",
       "-v", f"{work / 'nginx.conf'}:/etc/nginx/nginx.conf:ro", NGINX_IMAGE)
    return lambda: sh("docker", "rm", "-f", "modules-gw")


GATEWAYS = {"dwarpal": dwarpal, "kong": kong, "nginx": nginx}


def ready(path, headers):
    req = urllib.request.Request(f"http://127.0.0.1:{PORT}{path}", headers=dict(h.split(": ", 1) for h in headers))
    for _ in range(120):
        try:
            with urllib.request.urlopen(req, timeout=1) as r:
                if r.status == 200:
                    return True
        except Exception:
            pass
        time.sleep(0.5)
    return False


def load(path, headers, duration=None, port=PORT):
    args = ["taskset", "-c", "3", "oha", "--no-tui", "--output-format", "json", "-z", duration or DURATION, "-c", CONNS]
    if not any(h.lower().startswith("accept-encoding") for h in headers):
        args.append("--disable-compression")
    for h in headers:
        args += ["-H", h]
    d = json.loads(sh(*args, f"http://127.0.0.1:{port}{path}"))
    codes = d.get("statusCodeDistribution", {})
    bad = sum(v for k, v in codes.items() if k != "200")
    bad += sum(v for k, v in d.get("errorDistribution", {}).items() if "deadline" not in k)
    return d["summary"]["requestsPerSec"], d["latencyPercentiles"]["p99"] * 1000, bad


def main():
    gateways = sys.argv[1:] or list(GATEWAYS)
    modules = os.environ.get("MODULES", " ".join(MODULES)).split()
    out = Path(os.environ.get("OUT", HERE / "results" / time.strftime("%Y%m%dT%H%M%SZ-modules", time.gmtime())))
    out.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp())
    body = json.dumps([{"id": i, "name": f"item number {i}", "tags": ["alpha", "beta"],
                        "price": i * 37 % 1000 + 0.99, "in_stock": i % 3 > 0} for i in range(80)])
    (work / "big.json").write_text(body + "\n")
    up = (HERE / "upstream.conf").read_text().replace("PORT", "9100")
    (work / "up.conf").write_text(up)
    subprocess.run(["docker", "rm", "-f", "modules-up", "modules-gw"], capture_output=True)
    sh("docker", "run", "-d", "--name", "modules-up", "--network", "host", "--cpuset-cpus", "2",
       "-v", f"{work / 'up.conf'}:/etc/nginx/nginx.conf:ro", "-v", f"{work / 'big.json'}:/srv/big.json:ro", UPSTREAM_IMAGE)
    time.sleep(1)
    results = {}
    # The load generator straight to the upstream: the most this machine
    # can measure. A gateway near it is held back by oha, not itself.
    ceiling = [load("/api/", [], port=9100) for _ in range(RUNS)]
    print(f"ceiling (oha straight to the upstream): " + "  ".join(f"{r:,.0f}/s p99 {p:.2f}" for r, p, _ in ceiling), flush=True)
    try:
        for m in modules:
            label, path, headers = MODULES[m]
            for g in gateways:
                stop = GATEWAYS[g](m, work)
                if stop is None:
                    results[(m, g)] = None
                    print(f"{m:14} {g:8} n/a", flush=True)
                    continue
                try:
                    if not ready(path, headers):
                        raise RuntimeError(f"{g} never answered 200 on {path} for {m}")
                    load(path, headers, "3s")  # warm-up
                    runs = [load(path, headers) for _ in range(RUNS)]
                finally:
                    stop()
                results[(m, g)] = runs
                print(f"{m:14} {g:8} " + "  ".join(f"{r:,.0f}/s p99 {p:.2f} bad {b}" for r, p, b in runs), flush=True)
    finally:
        subprocess.run(["docker", "rm", "-f", "modules-up", "modules-gw"], capture_output=True)
    (out / "modules.json").write_text(json.dumps({f"{m}|{g}": v for (m, g), v in results.items()}, indent=1))
    lines = ["| Module | " + " | ".join(gateways) + " |", "|---|" + "---:|" * len(gateways)]
    for m in modules:
        cells = []
        for g in gateways:
            runs = results.get((m, g))
            if not runs:
                cells.append("n/a")
                continue
            rps = sorted(r for r, _, _ in runs)[len(runs) // 2]
            p99 = sorted(p for _, p, _ in runs)[len(runs) // 2]
            bad = sum(b for _, _, b in runs)
            cells.append(f"{rps:,.0f}/s, p99 {p99:.1f} ms" + (f", {bad} failed" if bad else ""))
        lines.append(f"| {MODULES[m][0]} | " + " | ".join(cells) + " |")
    c = sorted(r for r, _, _ in ceiling)[len(ceiling) // 2]
    lines += ["", f"Ceiling of this machine (oha straight to the upstream, no gateway): {c:,.0f}/s. "
              "Gateways close to it are limited by the load generator, not by themselves."]
    (out / "modules.md").write_text("\n".join(lines) + "\n")
    print("\n".join(lines))


if __name__ == "__main__":
    main()
