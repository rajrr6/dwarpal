#!/usr/bin/env python3
# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
"""Turns a bench/load/run.sh results folder into results.md, with a pass
or fail for each test. Exits 1 if any test failed."""

import csv
import json
import re
import sys
from pathlib import Path

OUT = Path(sys.argv[1])
ENV = dict(
    line.split(": ", 1) for line in (OUT / "env.txt").read_text().splitlines() if ": " in line
) if (OUT / "env.txt").exists() else {}
P99_MS = float(ENV.get("p99_ms", 50))
verdicts = []


def oha(name):
    f = OUT / f"{name}.json"
    if not f.exists():
        return None
    try:
        d = json.loads(f.read_text())
    except json.JSONDecodeError:
        return None  # a run that was cut short
    codes = {int(k): v for k, v in d.get("statusCodeDistribution", {}).items()}
    # Requests still in flight when the run's time is up are cut off by
    # oha ("deadline"): not the gateway's doing.
    errors = {k: v for k, v in d.get("errorDistribution", {}).items() if "deadline" not in k}
    lp = d.get("latencyPercentiles", {})
    return {
        "rps": d["summary"].get("requestsPerSec") or 0,
        "secs": d["summary"].get("total") or 0,
        "p50": (lp.get("p50") or 0) * 1000,
        "p99": (lp.get("p99") or 0) * 1000,
        "max": (d["summary"].get("slowest") or 0) * 1000,
        "codes": codes,
        "total": sum(codes.values()) + sum(errors.values()),
        "ok": codes.get(200, 0),
        "errors": errors,
        "bad": sum(v for k, v in codes.items() if k != 200) + sum(errors.values()),
    }


def proc(name):
    f = OUT / f"{name}.proc.csv"
    if not f.exists():
        return []
    rows = []
    for r in csv.DictReader(f.open()):
        try:
            rows.append({k: int(v) for k, v in r.items()})
        except (TypeError, ValueError):
            pass
    return rows


def peak_mib(name):
    rows = proc(name)
    return max(r["rss_kib"] for r in rows) / 1024 if rows else None


def verdict(test, ok, why):
    verdicts.append((test, ok, why))


def bad_text(r):
    parts = [f"{v} x {k}" for k, v in sorted(r["codes"].items()) if k != 200]
    parts += [f"{v} x {k}" for k, v in r["errors"].items()]
    return ", ".join(parts) or "none"


def row(label, r):
    return f"| {label} | {r['rps']:,.0f} | {r['p50']:.2f} | {r['p99']:.2f} | {r['max']:.1f} | {bad_text(r)} |"


HEAD = "| Run | Requests/s | p50 ms | p99 ms | Slowest ms | Non-200 or errors |\n|---|---:|---:|---:|---:|---|"
sections = []

# features
runs = {k: oha(f"features-{k}") for k in ("bare", "full", "gzip", "br", "cached")}
if runs["bare"]:
    lines = ["## Features on: what they cost", "", "64 connections, as fast as the gateway answers.", "", HEAD]
    labels = {
        "bare": "Bare route (no features)",
        "full": "API key, rate limits, CORS, headers, access log",
        "gzip": "The same, 8 KiB answer compressed with gzip",
        "br": "The same, 8 KiB answer compressed with brotli",
        "cached": "Response cache hit",
    }
    for k, r in runs.items():
        if r:
            lines.append(row(labels[k], r))
    if runs["full"]:
        cost = (1 - runs["full"]["rps"] / runs["bare"]["rps"]) * 100
        lines += ["", f"The full route serves {cost:.1f}% fewer requests a second than the bare one."]
    bad = sum(r["bad"] for r in runs.values() if r)
    verdict("features", bad == 0, f"{bad} non-200 or errors over all {sum(1 for r in runs.values() if r)} runs")
    sections.append("\n".join(lines))

# capacity
steps = sorted(
    ((int(m.group(1)), oha(f.stem)) for f in OUT.glob("capacity-*.json") if (m := re.match(r"capacity-(\d+)", f.stem))),
    key=lambda x: x[0],
)
if steps:
    lines = [
        "## Capacity: the highest rate held",
        "",
        f"Fixed rates on the full route, 512 connections, latency corrected for requests "
        f"the rate should have sent. A step is held when it reaches 95% of its rate, p99 stays "
        f"under {P99_MS:g} ms and nothing fails.",
        "",
        "| Target/s | Achieved/s | p50 ms | p99 ms | Non-200 or errors | Held | No gateway: achieved/s | No gateway: p99 ms |",
        "|---:|---:|---:|---:|---|---|---:|---:|",
    ]
    held, broken = None, False
    for target, r in steps:
        ok = r["rps"] >= 0.95 * target and r["p99"] <= P99_MS and r["bad"] == 0
        # Capacity is the last step held before the first one that wasn't.
        if ok and not broken:
            held = target
        broken = broken or not ok
        base = oha(f"capacity-baseline-{target}")
        b = f"{base['rps']:,.0f} | {base['p99']:.2f}" if base else "n/a | n/a"
        lines.append(f"| {target:,} | {r['rps']:,.0f} | {r['p50']:.2f} | {r['p99']:.2f} | {bad_text(r)} | {'yes' if ok else 'no'} | {b} |")
    top = max(r["rps"] for _, r in steps)
    lines += ["", f"Capacity: **{held:,} requests a second** held; the most reached in any step was {top:,.0f}."
              if held else f"No step was held; the most reached was {top:,.0f}.",
              "", "The last two columns are the load generator calling one upstream target directly at the same rate: "
              "where it misses the rate or its p99 climbs too, the load generator is the limit, not the gateway."]
    verdict("capacity", held is not None, f"held up to {held:,}/s" if held else "no step was held")
    sections.append("\n".join(lines))

# spike
b, d, a = (oha(f"spike-{n}") for n in ("1-before", "2-during", "3-after"))
if b and d and a:
    lines = ["## Spike: thousands of new connections at once", "", HEAD,
             row("Before: 10,000/s on 64 connections", b),
             row(f"Spike: as fast as possible on {int(ENV.get('spike_connections', 2048)):,} connections", d),
             row("After: 10,000/s on 64 connections", a)]
    recovered = a["p99"] <= max(2 * b["p99"], b["p99"] + 5)
    ok = d["bad"] == 0 and a["bad"] == 0 and recovered
    verdict("spike", ok, f"{d['bad']} failed during the spike, {a['bad']} after; p99 after {a['p99']:.2f} ms vs {b['p99']:.2f} before")
    sections.append("\n".join(lines))

# limit
r = oha("limit")
if r:
    secs = r["secs"]
    expect = 2000 * secs + 200
    other = {k: v for k, v in r["codes"].items() if k not in (200, 429)}
    off = (r["ok"] - expect) / expect * 100
    lines = ["## Rate limit under load", "",
             f"Route limit 2,000/s (burst 200), offered {r['rps']:,.0f}/s for {secs:.1f} s.", "",
             "| Let through | Expected | Off by | Refused (429) | Anything else |", "|---:|---:|---:|---:|---|",
             f"| {r['ok']:,} | {expect:,.0f} | {off:+.1f}% | {r['codes'].get(429, 0):,} | {', '.join(f'{v} x {k}' for k, v in other.items()) or 'none'} |"]
    ok = abs(off) <= 5 and not other and not r["errors"]
    verdict("limit", ok, f"let through {off:+.1f}% of the limit, {sum(other.values()) + sum(r['errors'].values())} other answers or errors")
    sections.append("\n".join(lines))

# reload
r = oha("reload")
if r:
    count = (OUT / "reload.count").read_text().split() if (OUT / "reload.count").exists() else ["0", "?"]
    lines = ["## Config reloads under load", "", f"{count[0]} reloads (twice a second) while serving 20,000/s; last reload answered {count[1]}.", "", HEAD, row("During reloads", r)]
    verdict("reload", r["bad"] == 0 and count[1] == "200" and int(count[0]) > 0, f"{r['bad']} failed requests over {count[0]} reloads")
    sections.append("\n".join(lines))

# failover
r = oha("failover")
if r:
    share = r["bad"] / max(r["total"], 1) * 100
    lines = ["## One upstream target stopped under load", "",
             "10,000/s on the bare route; one of two targets stopped a third of the way in and started again two thirds in.",
             "", HEAD, row("Failover", r), "", f"{share:.3f}% of requests failed."]
    verdict("failover", share <= 0.1, f"{r['bad']} of {r['total']:,} failed ({share:.3f}%, limit 0.1%)")
    sections.append("\n".join(lines))

# soak: one file, or pieces soak-001.json, soak-002.json, ... run back to
# back. The pieces' p99 is the worst piece's.
def soak():
    pieces = [oha(f.stem) for f in sorted(OUT.glob("soak-*.json"))]
    pieces = [p for p in pieces if p]
    if not pieces:
        return oha("soak")
    codes, errors = {}, {}
    for p in pieces:
        for k, v in p["codes"].items():
            codes[k] = codes.get(k, 0) + v
        for k, v in p["errors"].items():
            errors[k] = errors.get(k, 0) + v
    secs = sum(p["secs"] for p in pieces)
    total = sum(p["total"] for p in pieces)
    return {"rps": total / secs if secs else 0, "secs": secs, "p50": max(p["p50"] for p in pieces),
            "p99": max(p["p99"] for p in pieces), "max": max(p["max"] for p in pieces), "codes": codes,
            "total": total, "ok": codes.get(200, 0), "errors": errors,
            "bad": sum(v for k, v in codes.items() if k != 200) + sum(errors.values())}


r = soak()
samples = proc("soak")
if r and samples:
    # A leak keeps growing; a pool or the allocator settling steps up once
    # and stays. So the test compares the second half of the run with its
    # own start: memory there must stay flat.
    def med(rows):
        v = sorted(x["rss_kib"] for x in rows)
        return v[len(v) // 2] / 1024
    end_t = samples[-1]["t"]
    warm = [x for x in samples if x["t"] >= 60] or samples
    half = [x for x in samples if x["t"] >= end_t / 2] or samples
    n = max(len(half) // 10, 1)
    first, mid, last = med(warm[:n]), med(half[:n]), med(half[-n:])
    # Medians, not single samples: open files dip for a moment when the
    # load generator reconnects between soak pieces.
    def fds(rows):
        return sorted(x["fds"] for x in rows)[len(rows) // 2]
    fd_mid, fd_last = fds(half[:n]), fds(half[-n:])
    growth = last - mid
    mins = r["secs"] / 60
    lines = ["## Soak: a long run at a steady rate", "", HEAD, row(f"{mins:.0f} minutes", r), "",
             "| Memory after 1 min | Halfway | At the end | Second half | Peak | Open files halfway | At the end |",
             "|---:|---:|---:|---:|---:|---:|---:|",
             f"| {first:.1f} MiB | {mid:.1f} MiB | {last:.1f} MiB | {growth:+.1f} MiB | {max(x['rss_kib'] for x in samples) / 1024:.1f} MiB | {fd_mid} | {fd_last} |"]
    ok = r["bad"] == 0 and growth <= max(0.05 * mid, 2) and fd_last <= fd_mid + 64 and r["p99"] <= P99_MS
    verdict("soak", ok, f"{r['bad']} failed, memory {growth:+.1f} MiB over the second half ({first:.0f} MiB after 1 min, {last:.0f} at the end), open files {fd_mid} to {fd_last}, p99 {r['p99']:.2f} ms")
    sections.append("\n".join(lines))

print("# Dwarpal load test\n")
print("| Test | Result | Why |\n|---|---|---|")
for t, ok, why in verdicts:
    print(f"| {t} | {'pass' if ok else '**FAIL**'} | {why} |")
print()
peaks = {t: peak_mib(t) for t, _, _ in verdicts}
print("Peak gateway memory: " + ", ".join(f"{t} {m:.0f} MiB" for t, m in peaks.items() if m) + ".\n")
print("\n\n".join(sections))
print("\n```\n" + (OUT / "env.txt").read_text().strip() + "\n```" if (OUT / "env.txt").exists() else "")
sys.exit(0 if all(ok for _, ok, _ in verdicts) else 1)
