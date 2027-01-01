#!/usr/bin/env python3
# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
"""Turns a bench/run.sh results folder into a Markdown table."""

import json
import re
import sys
from pathlib import Path

UNITS = {"B": 1 / 1024 / 1024, "KiB": 1 / 1024, "MiB": 1, "GiB": 1024, "kB": 1 / 1024, "MB": 1, "GB": 1024}


def mib(text):
    m = re.match(r"\s*([\d.]+)\s*([A-Za-z]+)", text)
    return float(m.group(1)) * UNITS.get(m.group(2), 1) if m else None


def peak(path):
    if not path.exists():
        return None
    vals = [v for v in (mib(line) for line in path.read_text().splitlines()) if v is not None]
    return max(vals) if vals else None


def main(folder):
    out = Path(folder)
    rows = []
    for f in sorted(out.glob("*-c*.json")):
        name, conc = re.match(r"(.+)-c(\d+)\.json", f.name).groups()
        d = json.loads(f.read_text())
        codes = d.get("statusCodeDistribution", {})
        total = sum(codes.values())
        non200 = total - codes.get("200", 0)
        errors = sum(v for k, v in d.get("errorDistribution", {}).items() if "deadline" not in k)
        rows.append({
            "name": name,
            "c": int(conc),
            "rps": d["summary"]["requestsPerSec"],
            "p50": d["latencyPercentiles"]["p50"] * 1000,
            "p99": d["latencyPercentiles"]["p99"] * 1000,
            "bad": non200 + errors,
            "mem": peak(out / f"{name}-c{conc}.mem"),
            "idle": peak(out / f"{name}-idle.mem"),
        })
    order = {"baseline": 0, "dwarpal-base": 1, "dwarpal": 2, "dwarpal-tracing": 3, "nginx": 4, "kong": 5, "envoy": 6, "traefik": 7, "apisix": 8}
    rows.sort(key=lambda r: (r["c"], order.get(r["name"], 99)))

    env = (out / "env.txt").read_text() if (out / "env.txt").exists() else ""
    print("| Connections | Target | Requests/s | p50 ms | p99 ms | Non-200 or errors | Peak memory MiB | Idle memory MiB |")
    print("|---:|---|---:|---:|---:|---:|---:|---:|")
    for r in rows:
        mem = f"{r['mem']:.1f}" if r["mem"] is not None else "n/a"
        idle = f"{r['idle']:.1f}" if r["idle"] is not None else "n/a"
        print(f"| {r['c']} | {r['name']} | {r['rps']:,.0f} | {r['p50']:.3f} | {r['p99']:.3f} | {r['bad']} | {mem} | {idle} |")
    print()
    print("Baseline is the load generator calling the upstream directly: the ceiling for this machine.")
    print()
    print("```")
    print(env.strip())
    print("```")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else ".")
