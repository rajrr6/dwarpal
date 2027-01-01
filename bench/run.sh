#!/usr/bin/env bash
# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
#
# Repeatable gateway benchmark: Dwarpal, NGINX, Kong, Envoy, Traefik and
# APISIX in front of the same upstream, one at a time, on the same machine.
#
#   bench/run.sh                    # all gateways
#   bench/run.sh dwarpal nginx      # some of them
#   bench/run.sh dwarpal-nows       # Pingora engine, work stealing off
#   bench/run.sh dwarpal-pingora    # Dwarpal on the Pingora engine
#   bench/run.sh dwarpal-base dwarpal   # this build against an older one
#   bench/run.sh dwarpal-tracing    # tracing on, every request sampled
#   KEY_HEADER="x-api-key: bench-key-not-a-secret" \
#     bench/run.sh dwarpal-base-keyed dwarpal-keyed   # behind an API key
#
# Needs: docker with compose, oha (cargo install oha), python3, taskset.
# Settings (environment): CONCURRENCY, DURATION, WARMUP, GATEWAY_CPUS,
# UPSTREAM_CPUS, LOADGEN_CPUS, OUT, DWARPAL_IMAGE (default dwarpal:bench),
# DWARPAL_BASE_IMAGE (default dwarpal:base, for dwarpal-base),
# NGINX_IMAGE (default nginx:1.29.8, the Debian build), SCHEME (http, https,
# h2 or h3; all but http cover dwarpal and nginx, with the test certificate
# from tests/data; h3 uses bench/h3load, built on first use), H2_PARALLEL
# (streams per connection with SCHEME=h2, default 1), KEY_HEADER (a header
# sent with every request, for the keyed gateways).
set -euo pipefail
cd "$(dirname "$0")"

GATEWAYS=${*:-dwarpal nginx kong envoy traefik apisix}
CONCURRENCY=${CONCURRENCY:-16 64 256}
DURATION=${DURATION:-20s}
WARMUP=${WARMUP:-5s}
export GATEWAY_CPUS=${GATEWAY_CPUS:-0,1}
export UPSTREAM_CPUS=${UPSTREAM_CPUS:-2}
LOADGEN_CPUS=${LOADGEN_CPUS:-3}
OUT=${OUT:-results/$(date -u +%Y%m%dT%H%M%SZ)}

SCHEME=${SCHEME:-http}
H3LOAD=h3load/target/release/h3load
if [ "$SCHEME" = h3 ] && [ ! -x "$H3LOAD" ]; then
    (cd h3load && cargo build --release --quiet)
fi
declare -A TLS_PORT=([dwarpal]=8443 [nginx]=8444 [dwarpal-base]=8443)
declare -A PORT=([baseline]=9000 [dwarpal]=8081 [nginx]=8082 [kong]=8083 [dwarpal-nows]=8084 [dwarpal-pingora]=8085 [dwarpal-base]=8081 [dwarpal-tracing]=8086 [dwarpal-keyed]=8087 [dwarpal-base-keyed]=8087 [envoy]=8088 [traefik]=8089 [apisix]=8090)

for tool in docker oha python3 taskset curl; do
    command -v "$tool" >/dev/null || { echo "missing: $tool" >&2; exit 1; }
done
mkdir -p "$OUT"
# KEY_HEADER ("name: value") is sent with every request, for gateways that
# need an API key. The upstream and the others ignore it.
key=()
if [ -n "${KEY_HEADER:-}" ]; then key=(-H "$KEY_HEADER"); fi

wait_for() {
    for _ in $(seq 1 120); do
        if [ "$(curl -s -o /dev/null -w '%{http_code}' "${key[@]}" "http://127.0.0.1:$1/api/")" = 200 ]; then return 0; fi
        sleep 0.5
    done
    echo "port $1 never answered 200" >&2
    return 1
}

# Peak memory of one container while a run is going: sampled once a second.
sample_mem() {
    local id=$1 file=$2
    while true; do
        docker stats --no-stream --format '{{.MemUsage}}' "$id" 2>/dev/null | cut -d/ -f1 >> "$file" || true
        sleep 1
    done
}

run_load() {
    local name=$1 port=$2 container=${3:-}
    local url="http://127.0.0.1:$port/api/" tls=()
    if [ "$SCHEME" != http ] && [ "$name" != baseline ]; then
        [ -n "${TLS_PORT[$name]:-}" ] || { echo "$name has no HTTPS setup here" >&2; exit 1; }
        # The test certificate is for localhost; oha checks nothing with --insecure.
        url="https://localhost:${TLS_PORT[$name]}/api/" tls=(--insecure)
        case "$SCHEME" in
            h2) tls+=(--http2 -p "${H2_PARALLEL:-1}") ;;
        esac
    fi
    # HTTP/3 uses its own small client; see h3load/src/main.rs for why.
    local h3=""
    if [ "$SCHEME" = h3 ] && [ "$name" != baseline ]; then h3=1; fi
    if [ -n "$h3" ]; then
        taskset -c "$LOADGEN_CPUS" "$H3LOAD" "$url" 64 "$WARMUP" ../tests/data/ca.pem > /dev/null || true
    else
        taskset -c "$LOADGEN_CPUS" oha -z "$WARMUP" -c 64 "${tls[@]}" "${key[@]}" --no-tui --output-format quiet "$url" || true
    fi
    for c in $CONCURRENCY; do
        local mem="$OUT/$name-c$c.mem" sampler=""
        if [ -n "$container" ]; then
            sample_mem "$container" "$mem" & sampler=$!
        fi
        echo "  $name, $c connections, $DURATION"
        if [ -n "$h3" ]; then
            taskset -c "$LOADGEN_CPUS" "$H3LOAD" "$url" "$c" "$DURATION" ../tests/data/ca.pem \
                > "$OUT/$name-c$c.json"
        else
            taskset -c "$LOADGEN_CPUS" oha -z "$DURATION" -c "$c" "${tls[@]}" "${key[@]}" --no-tui --output-format json \
                "$url" > "$OUT/$name-c$c.json"
        fi
        if [ -n "$sampler" ]; then kill "$sampler" 2>/dev/null; wait "$sampler" 2>/dev/null || true; fi
    done
}

# Record the environment, so anyone can compare like with like.
{
    echo "date_utc: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "cpu: $(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2- | xargs)"
    echo "cpus: $(nproc)"
    echo "memory: $(free -h | awk '/Mem:/ {print $2}')"
    echo "kernel: $(uname -r)"
    echo "docker: $(docker version --format '{{.Server.Version}}')"
    echo "oha: $(oha --version)"
    echo "dwarpal_commit: $(git -C .. rev-parse --short HEAD 2>/dev/null || echo unknown)"
    echo "gateway_cpus: $GATEWAY_CPUS"
    echo "upstream_cpus: $UPSTREAM_CPUS"
    echo "loadgen_cpus: $LOADGEN_CPUS"
    echo "duration: $DURATION"
    echo "concurrency: $CONCURRENCY"
    echo "scheme: $SCHEME"
    if [ "$SCHEME" = h2 ]; then echo "h2_parallel: ${H2_PARALLEL:-1}"; fi
    if [ "$SCHEME" = h3 ]; then echo "h3_client: bench/h3load (no GREASE frames)"; fi
} > "$OUT/env.txt"

docker compose down --remove-orphans >/dev/null 2>&1 || true
docker compose up -d upstream
wait_for 9000
echo "baseline (load generator straight to the upstream)"
run_load baseline 9000

for gw in $GATEWAYS; do
    echo "$gw"
    docker compose --profile "$gw" up -d "$gw"
    wait_for "${PORT[$gw]}"
    id=$(docker compose --profile "$gw" ps -q "$gw")
    echo "image_$gw: $(docker inspect --format '{{.Config.Image}} {{.Image}}' "$id")" >> "$OUT/env.txt"
    sleep 2
    docker stats --no-stream --format '{{.MemUsage}}' "$id" | cut -d/ -f1 > "$OUT/$gw-idle.mem"
    run_load "$gw" "${PORT[$gw]}" "$id"
    docker compose --profile "$gw" rm -sf "$gw" >/dev/null
done

docker compose down --remove-orphans >/dev/null
python3 report.py "$OUT" | tee "$OUT/results.md"
