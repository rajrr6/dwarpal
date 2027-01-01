#!/usr/bin/env python3
# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
"""Median and spread across the runs that bench/repeat.sh made."""

import json
import re
import statistics
import sys
from pathlib import Path


def main(base):
    base = Path(base)
    runs = sorted(p for p in base.glob("run*") if p.is_dir())
    data = {}
    for run in runs:
        for f in run.glob("*-c*.json"):
            name, conc = re.match(r"(.+)-c(\d+)\.json", f.name).groups()
            d = json.loads(f.read_text())
            codes = d.get("statusCodeDistribution", {})
            bad = sum(codes.values()) - codes.get("200", 0)
            row = data.setdefault((int(conc), name), {"rps": [], "p50": [], "p99": [], "bad": 0})
            row["rps"].append(d["summary"]["requestsPerSec"])
            row["p50"].append(d["latencyPercentiles"]["p50"] * 1000)
            row["p99"].append(d["latencyPercentiles"]["p99"] * 1000)
            row["bad"] += bad
    order = {
        "baseline": 0,
        "dwarpal-base": 1,
        "dwarpal": 2,
        "dwarpal-tracing": 3,
        "dwarpal-base-keyed": 4,
        "dwarpal-keyed": 5,
        "nginx": 6,
        "kong": 7,
        "envoy": 8,
        "traefik": 9,
        "apisix": 10,
    }
    print(f"{len(runs)} runs. Requests per second as median (lowest to highest); latency medians.")
    print()
    print("| Connections | Target | Requests/s median | Lowest | Highest | p50 ms | p99 ms | Non-200 |")
    print("|---:|---|---:|---:|---:|---:|---:|---:|")
    for (c, name) in sorted(data, key=lambda k: (k[0], order.get(k[1], 99), k[1])):
        r = data[(c, name)]
        print(
            f"| {c} | {name} | {statistics.median(r['rps']):,.0f} | {min(r['rps']):,.0f} | "
            f"{max(r['rps']):,.0f} | {statistics.median(r['p50']):.3f} | "
            f"{statistics.median(r['p99']):.3f} | {r['bad']} |"
        )
    concs = sorted({c for c, _ in data})
    others = [g for g in ("nginx", "kong", "envoy", "traefik", "apisix") if any((c, g) in data for c in concs)]
    if (concs and any((c, "dwarpal") in data for c in concs)) and others:
        print()
        print("Dwarpal's median against each other gateway's, and in how many runs Dwarpal was ahead.")
        print()
        print("| Connections | " + " | ".join(f"vs {g}" for g in others) + " |")
        print("|---:|" + "---:|" * len(others))
        for c in concs:
            if (c, "dwarpal") not in data:
                continue
            d = data[(c, "dwarpal")]["rps"]
            cells = []
            for g in others:
                if (c, g) not in data:
                    cells.append("n/a")
                    continue
                n = data[(c, g)]["rps"]
                pct = (statistics.median(d) / statistics.median(n) - 1) * 100
                # Runs pair up by order: run 1 with run 1, and so on.
                ahead = sum(1 for a, b in zip(d, n) if a > b)
                cells.append(f"{pct:+.1f}% ({ahead} of {min(len(d), len(n))})")
            print(f"| {c} | " + " | ".join(cells) + " |")
    compare(data, concs, "dwarpal", "dwarpal-base", "This build vs the older build")
    compare(data, concs, "dwarpal-tracing", "dwarpal", "Tracing on (every request) vs off")
    compare(data, concs, "dwarpal-keyed", "dwarpal-base-keyed", "Behind an API key: this build vs the older build")
    env = runs[0] / "env.txt" if runs else None
    if env and env.exists():
        print()
        print("```")
        print(env.read_text().strip())
        print("```")


def compare(data, concs, a, b, title):
    """A table of a's median against b's, when both ran."""
    if not any((c, a) in data and (c, b) in data for c in concs):
        return
    print()
    print(f"| Connections | {title} (medians) |")
    print("|---:|---:|")
    for c in concs:
        if (c, a) in data and (c, b) in data:
            x, y = statistics.median(data[(c, a)]["rps"]), statistics.median(data[(c, b)]["rps"])
            print(f"| {c} | {(x / y - 1) * 100:+.1f}% |")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else ".")
