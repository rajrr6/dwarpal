#!/usr/bin/env bash
# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
#
# Load tests for Dwarpal: how it holds up with its features on, at its
# limit, under a sudden spike, over a long run, while its config reloads and
# while an upstream target goes away. Each test passes or fails against a
# stated threshold; see README.md in this folder.
#
#   bench/load/run.sh                       # every test, soak for SOAK (default 10m)
#   bench/load/run.sh features capacity     # some of them
#   SOAK=1h SOAK_RATE=30000 bench/load/run.sh soak
#
# Tests: features capacity spike limit reload failover soak
#
# Needs: docker, oha (cargo install oha), python3, taskset, curl, and a
# Dwarpal binary (cargo build --release, or DWARPAL_BIN=...).
# Settings (environment): DWARPAL_BIN, GATEWAY_CPUS (default 0,1),
# UPSTREAM_CPUS (2), LOADGEN_CPUS (3), DURATION (20s, for features, limit,
# reload and failover), RATES (the capacity steps, requests a second),
# STEP (10s per capacity step), NO_BASELINE (set: skip the capacity steps
# straight to the upstream), P99_MS (50, the latency a step must stay
# under), SPIKE_CONNECTIONS (2048), SOAK (10m), SOAK_PIECE (10m), SOAK_RATE (20000),
# ACCESS_LOG (where the access log goes, default /dev/null), ENGINE (core,
# the default, or pingora: run every test on the Pingora engine), OUT.
set -euo pipefail
cd "$(dirname "$0")"

TESTS=${*:-features capacity spike limit reload failover soak}
DWARPAL_BIN=${DWARPAL_BIN:-../../target/release/dwarpal}
GATEWAY_CPUS=${GATEWAY_CPUS:-0,1}
UPSTREAM_CPUS=${UPSTREAM_CPUS:-2}
LOADGEN_CPUS=${LOADGEN_CPUS:-3}
DURATION=${DURATION:-20s}
RATES=${RATES:-10000 20000 40000 60000 80000 100000 120000}
STEP=${STEP:-10s}
P99_MS=${P99_MS:-50}
SPIKE_CONNECTIONS=${SPIKE_CONNECTIONS:-2048}
SOAK=${SOAK:-10m}
SOAK_RATE=${SOAK_RATE:-20000}
SOAK_PIECE=${SOAK_PIECE:-10m}
ACCESS_LOG=${ACCESS_LOG:-/dev/null}
ENGINE=${ENGINE:-core}
OUT=${OUT:-results/$(date -u +%Y%m%dT%H%M%SZ)}
UPSTREAM_IMAGE=nginx:1.29.8-alpine

GW=http://127.0.0.1:8091
ADMIN=http://127.0.0.1:9901
KEY=(-H "x-api-key: loadtest-key-not-a-secret")
BROWSER=(-H "origin: https://app.example.com" -H "accept-encoding: gzip, br")

for tool in docker oha python3 taskset curl; do
    command -v "$tool" >/dev/null || { echo "missing: $tool" >&2; exit 1; }
done
[ -x "$DWARPAL_BIN" ] || { echo "no Dwarpal binary at $DWARPAL_BIN (cargo build --release)" >&2; exit 1; }
ulimit -n 65536 2>/dev/null || ulimit -n "$(ulimit -Hn)"
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
WORK=$(mktemp -d)
GW_PID=""
# The same config, on the engine asked for.
sed "s/^threads = 2$/threads = 2\nengine = \"$ENGINE\"/" gateway.toml > "$WORK/gateway.toml"

# Background subshells (the reloader, the failover timer) can run the EXIT
# trap when they are stopped; only the script itself may clean up.
cleanup() {
    [ "$BASHPID" = "$$" ] || return 0
    [ -n "$GW_PID" ] && kill "$GW_PID" 2>/dev/null || true
    docker rm -f dwarpal-load-up1 dwarpal-load-up2 >/dev/null 2>&1 || true
    rm -rf "$WORK"
}
trap cleanup EXIT

# --- upstreams: one NGINX per target, so failover can stop one ----------
# About 8 KiB of JSON, like an API answer.
python3 -c 'import json; print(json.dumps([{"id": i, "name": f"item number {i}", "tags": ["alpha", "beta"], "price": i * 37 % 1000 + 0.99, "in_stock": i % 3 > 0} for i in range(80)]))' > "$WORK/big.json"
start_upstream() {
    local n=$1 port=$2
    sed "s/PORT/$port/" upstream.conf > "$WORK/up$n.conf"
    docker rm -f "dwarpal-load-up$n" >/dev/null 2>&1 || true
    docker run -d --name "dwarpal-load-up$n" --network host --cpuset-cpus "$UPSTREAM_CPUS" \
        -v "$WORK/up$n.conf:/etc/nginx/nginx.conf:ro" -v "$WORK/big.json:/srv/big.json:ro" \
        "$UPSTREAM_IMAGE" >/dev/null
}

wait_for() {
    local url=$1; shift
    for _ in $(seq 1 120); do
        if [ "$(curl -s -o /dev/null -w '%{http_code}' "$@" "$url")" = 200 ]; then return 0; fi
        sleep 0.5
    done
    echo "$url never answered 200" >&2
    return 1
}

# --- the gateway: a host process, pinned, so /proc shows its memory -----
start_gateway() {
    taskset -c "$GATEWAY_CPUS" "$DWARPAL_BIN" run --config "$WORK/gateway.toml" > "$ACCESS_LOG" 2> "$OUT/gateway.stderr" &
    GW_PID=$!
    wait_for "$GW/api/" "${KEY[@]}"
    wait_for "$GW/bare/"
}

stop_gateway() {
    [ -n "$GW_PID" ] && { kill "$GW_PID" 2>/dev/null; wait "$GW_PID" 2>/dev/null || true; }
    GW_PID=""
}

# One line a second: seconds since start, resident memory in KiB, open
# files, threads. Runs until killed.
sample() {
    local file=$1 t0
    t0=$(date +%s)
    echo "t,rss_kib,fds,threads" > "$file"
    while kill -0 "$GW_PID" 2>/dev/null; do
        echo "$(( $(date +%s) - t0 )),$(awk '/VmRSS/ {print $2}' "/proc/$GW_PID/status"),$(ls "/proc/$GW_PID/fd" | wc -l),$(awk '/Threads/ {print $2}' "/proc/$GW_PID/status")" >> "$file"
        sleep "${SAMPLE_EVERY:-1}"
    done
}

# oha, pinned to its CPU, JSON out. Latency is corrected for the requests
# a fixed rate should have sent while the gateway was slow (-q with
# --latency-correction), so a stall can't hide in the numbers.
# 90s, 10m, 2h or a bare number of seconds, in seconds.
secs() {
    case $1 in
    *h) echo $(( ${1%h} * 3600 )) ;;
    *m) echo $(( ${1%m} * 60 )) ;;
    *s) echo "${1%s}" ;;
    *) echo "$1" ;;
    esac
}
load() {
    local out=$1; shift
    taskset -c "$LOADGEN_CPUS" oha --no-tui --output-format json "$@" > "$out"
}
warm() { taskset -c "$LOADGEN_CPUS" oha --no-tui --output-format quiet -z 3s -c 64 "$@" || true; }

{
    echo "date_utc: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "cpu: $(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2- | xargs)"
    echo "cpus: $(nproc)"
    echo "memory: $(free -h | awk '/Mem:/ {print $2}')"
    echo "kernel: $(uname -r)"
    echo "oha: $(oha --version)"
    echo "dwarpal_commit: $(git -C ../.. rev-parse --short HEAD 2>/dev/null || echo unknown)$(git -C ../.. diff --quiet HEAD -- src 2>/dev/null || echo ' (with uncommitted changes in src/)')"
    echo "gateway_cpus: $GATEWAY_CPUS"
    echo "upstream_cpus: $UPSTREAM_CPUS"
    echo "loadgen_cpus: $LOADGEN_CPUS"
    echo "tests: $TESTS"
    echo "duration: $DURATION"
    echo "p99_ms: $P99_MS"
    echo "spike_connections: $SPIKE_CONNECTIONS"
    echo "access_log: $ACCESS_LOG"
    echo "engine: $ENGINE"
} > "$OUT/env.txt"

start_upstream 1 9100
start_upstream 2 9101
wait_for http://127.0.0.1:9100/
wait_for http://127.0.0.1:9101/
start_gateway

for t in $TESTS; do
    echo "== $t"
    sample "$OUT/$t.proc.csv" & sampler=$!
    case "$t" in
    # What the features cost: the same load on the bare route, the full
    # route (key, limits, CORS, headers, access log), the full route with
    # an 8 KiB JSON answer compressed with gzip and with brotli, and a cached
    # route.
    features)
        warm "${KEY[@]}" "$GW/api/"
        load "$OUT/features-bare.json" -z "$DURATION" -c 64 "$GW/bare/"
        load "$OUT/features-full.json" -z "$DURATION" -c 64 "${KEY[@]}" "${BROWSER[@]}" "$GW/api/"
        load "$OUT/features-gzip.json" -z "$DURATION" -c 64 "${KEY[@]}" -H "origin: https://app.example.com" -H "accept-encoding: gzip" "$GW/api/big"
        load "$OUT/features-br.json" -z "$DURATION" -c 64 "${KEY[@]}" -H "origin: https://app.example.com" -H "accept-encoding: br" "$GW/api/big"
        load "$OUT/features-cached.json" -z "$DURATION" -c 64 "$GW/cached/"
        ;;
    # Fixed request rates, one step after another, on the full route. The
    # highest step that is met, with p99 under P99_MS and no errors, is the
    # capacity.
    capacity)
        warm "${KEY[@]}" "$GW/api/"
        for r in $RATES; do
            echo "  $r requests a second"
            load "$OUT/capacity-$r.json" -z "$STEP" -c 512 -q "$r" --latency-correction "${KEY[@]}" "${BROWSER[@]}" "$GW/api/"
        done
        # The same steps straight to one upstream target, with no gateway:
        # where this misses too, the load generator is the limit.
        if [ -z "${NO_BASELINE:-}" ]; then
            for r in $RATES; do
                echo "  baseline, $r requests a second"
                load "$OUT/capacity-baseline-$r.json" -z "$STEP" -c 512 -q "$r" --latency-correction http://127.0.0.1:9100/
            done
        fi
        ;;
    # Calm, then SPIKE_CONNECTIONS new connections at once, then calm
    # again: no errors, and latency back to normal afterwards.
    spike)
        load "$OUT/spike-1-before.json" -z 10s -c 64 -q 10000 --latency-correction "${KEY[@]}" "$GW/api/"
        load "$OUT/spike-2-during.json" -z 10s -c "$SPIKE_CONNECTIONS" "${KEY[@]}" "$GW/api/"
        load "$OUT/spike-3-after.json" -z 10s -c 64 -q 10000 --latency-correction "${KEY[@]}" "$GW/api/"
        ;;
    # A route-wide limit of 2,000 a second under far more: the number let
    # through must match the limit.
    limit)
        load "$OUT/limit.json" -z "$DURATION" -c 64 "$GW/limited/"
        ;;
    # Reload the config from disk twice a second under load: no request
    # may fail.
    reload)
        (
            n=0
            while true; do
                code=$(curl -s -o /dev/null -w '%{http_code}' -X POST -H "authorization: Bearer loadtest-admin-not-a-secret" "$ADMIN/api/reload")
                n=$((n + 1)); echo "$n $code" > "$OUT/reload.count"
                sleep 0.5
            done
        ) & reloader=$!
        load "$OUT/reload.json" -z "$DURATION" -c 64 -q 20000 --latency-correction "${KEY[@]}" "$GW/api/"
        kill "$reloader" 2>/dev/null || true; wait "$reloader" 2>/dev/null || true
        ;;
    # Stop one of the two targets a third of the way in and start it
    # again two thirds in. Retries and the circuit breaker should hide it.
    failover)
        secs=${DURATION%s}
        (
            sleep $((secs / 3)); docker stop -t 0 dwarpal-load-up2 >/dev/null; echo "stopped $(date +%s.%N)" > "$OUT/failover.events"
            sleep $((secs / 3)); docker start dwarpal-load-up2 >/dev/null; echo "started $(date +%s.%N)" >> "$OUT/failover.events"
        ) & chaos=$!
        load "$OUT/failover.json" -z "$DURATION" -c 64 -q 10000 --latency-correction "$GW/bare/"
        wait "$chaos" 2>/dev/null || true
        wait_for http://127.0.0.1:9101/
        ;;
    # A long run at a steady rate: memory, open files and latency must not
    # creep up.
    soak)
        kill "$sampler" 2>/dev/null || true; wait "$sampler" 2>/dev/null || true
        SAMPLE_EVERY=5 sample "$OUT/soak.proc.csv" & sampler=$!
        # oha keeps every request's latency in memory (about 100 bytes
        # each: 13 GiB after an hour at 20,000/s), so a long soak runs as
        # back-to-back pieces of SOAK_PIECE, one file each; report.py adds
        # them up.
        left=$(secs "$SOAK"); piece=$(secs "$SOAK_PIECE"); n=0
        while [ "$left" -gt 0 ]; do
            n=$((n + 1)); this=$((left < piece ? left : piece))
            load "$OUT/soak-$(printf %03d $n).json" -z "${this}s" -c 256 -q "$SOAK_RATE" --latency-correction "${KEY[@]}" "${BROWSER[@]}" "$GW/api/"
            left=$((left - this))
        done
        ;;
    *) echo "unknown test: $t" >&2; exit 1 ;;
    esac
    kill "$sampler" 2>/dev/null || true; wait "$sampler" 2>/dev/null || true
done

curl -s "http://127.0.0.1:9465/metrics" > "$OUT/metrics.txt" || true
for what in health errors stats; do
    curl -s -H "authorization: Bearer loadtest-admin-not-a-secret" "$ADMIN/api/$what" > "$OUT/admin-$what.json" || true
done
for n in 1 2; do
    docker logs "dwarpal-load-up$n" > "$OUT/upstream$n.log" 2>&1 || true
    docker inspect --format 'up'"$n"' state={{.State.Status}} exit={{.State.ExitCode}} oom={{.State.OOMKilled}} restarts={{.RestartCount}}' "dwarpal-load-up$n" >> "$OUT/upstream-state.txt" 2>&1 || true
done
stop_gateway
python3 report.py "$OUT" | tee "$OUT/results.md"
