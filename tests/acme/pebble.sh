#!/usr/bin/env bash
# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
#
# End-to-end check of automatic certificates against Pebble, Let's
# Encrypt's ACME test server: Dwarpal starts with no certificate, passes
# the HTTP-01 challenge, gets a certificate, serves it over HTTPS, and
# reuses it from its cache after a restart.
#
# Needs: Go (to install Pebble), openssl, curl, and the name dwarpal-acme.test
# pointing at 127.0.0.1 (for example a line "127.0.0.1 dwarpal-acme.test"
# in /etc/hosts).
#
#   tests/acme/pebble.sh [path to the dwarpal binary]
set -euo pipefail
cd "$(dirname "$0")/../.."

DWARPAL=${1:-target/debug/dwarpal}
DOMAIN=dwarpal-acme.test
PEBBLE_VERSION=v2.8.0
WORK=$(mktemp -d)
cleanup() {
    kill "${GW_PID:-}" "${PEBBLE_PID:-}" 2>/dev/null || true
    wait 2>/dev/null || true
    rm -rf "$WORK"
}
trap cleanup EXIT

getent hosts "$DOMAIN" | grep -q 127.0.0.1 || {
    echo "$DOMAIN must resolve to 127.0.0.1; add it to /etc/hosts" >&2
    exit 1
}

if ! command -v pebble >/dev/null; then
    GOBIN="$WORK/bin" go install "github.com/letsencrypt/pebble/v2/cmd/pebble@$PEBBLE_VERSION"
    PATH="$WORK/bin:$PATH"
fi
SRC=$(go env GOMODCACHE)/github.com/letsencrypt/pebble/v2@$PEBBLE_VERSION
[ -d "$SRC" ] || go mod download "github.com/letsencrypt/pebble/v2@$PEBBLE_VERSION"

# Pebble checks HTTP-01 on port 5002, so Dwarpal's plain listener goes there.
(cd "$SRC" && PEBBLE_VA_NOSLEEP=1 PEBBLE_WFE_NONCEREJECT=0 \
    exec pebble -config test/config/pebble-config.json > "$WORK/pebble.log" 2>&1) &
PEBBLE_PID=$!
for _ in $(seq 1 30); do
    curl -sk https://localhost:14000/dir > /dev/null && break
    sleep 0.5
done

cat > "$WORK/gateway.toml" <<CONF
[server]
listen = "127.0.0.1:5002"
threads = 1
engine = "${ENGINE:-core}"

[server.tls]
listen = "127.0.0.1:18443"

[server.tls.acme]
domains = ["$DOMAIN"]
contact = ["ops@example.com"]
directory = "https://localhost:14000/dir"
cache_dir = "$WORK/acme"
terms_agreed = true
ca_file = "$SRC/test/certs/pebble.minica.pem"

[[upstream]]
name = "none"
targets = ["127.0.0.1:9"]
health_check_interval_secs = 0

[[route]]
name = "all"
path_prefix = "/"
upstream = "none"
CONF

issuer() {
    echo | timeout 5 openssl s_client -connect 127.0.0.1:18443 -servername "$DOMAIN" 2>/dev/null \
        | openssl x509 -noout -issuer 2>/dev/null || true
}

wait_for_pebble_cert() {
    for _ in $(seq 1 60); do
        if issuer | grep -q "Pebble Intermediate"; then
            return 0
        fi
        sleep 1
    done
    return 1
}

start_gateway() {
    "$DWARPAL" run --config "$WORK/gateway.toml" >> "$WORK/gateway.log" 2>&1 &
    GW_PID=$!
}

start_gateway
if ! wait_for_pebble_cert; then
    echo "no certificate from Pebble; gateway log:" >&2
    cat "$WORK/gateway.log" >&2
    exit 1
fi
echo "ok: issued, served: $(issuer)"
for f in account.json cert.pem key.pem; do
    [ -s "$WORK/acme/$f" ] || { echo "missing $f in the cache" >&2; exit 1; }
done
[ "$(stat -c %a "$WORK/acme/key.pem")" = 600 ] || { echo "key.pem is not 0600" >&2; exit 1; }

# A restart serves the cached certificate at once.
first=$(openssl x509 -in "$WORK/acme/cert.pem" -noout -fingerprint)
kill "$GW_PID"; wait "$GW_PID" 2>/dev/null || true
start_gateway
sleep 2
now=$(echo | timeout 5 openssl s_client -connect 127.0.0.1:18443 -servername "$DOMAIN" 2>/dev/null \
    | openssl x509 -noout -fingerprint)
[ "$first" = "$now" ] || { echo "the restart did not reuse the cached certificate" >&2; exit 1; }
echo "ok: the restart reused the cached certificate"
