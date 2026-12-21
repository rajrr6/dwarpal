#!/usr/bin/env bash
# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
#
# Sends spans to a real Jaeger (OTLP/HTTP on 4318) and reads them back from
# its query API, to check that Jaeger accepts Dwarpal's OTLP JSON.
#
#   cargo build && tests/otel/jaeger.sh
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
bin=${DWARPAL_BIN:-$root/target/debug/dwarpal}
image=${JAEGER_IMAGE:-jaegertracing/jaeger:2.11.0}
work=$(mktemp -d)
name=dwarpal-jaeger-$$
trap 'docker rm -f "$name" >/dev/null 2>&1 || true; kill "${gw:-}" "${up:-}" 2>/dev/null || true; rm -rf "$work"' EXIT

docker run -d --rm --name "$name" -p 127.0.0.1:14318:4318 -p 127.0.0.1:16686:16686 "$image" >/dev/null
for _ in $(seq 100); do
  curl -sf http://127.0.0.1:16686/api/services >/dev/null && break
  sleep 0.2
done

# A tiny upstream that answers 200.
python3 -c '
import http.server
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200); self.send_header("content-length", "2"); self.end_headers(); self.wfile.write(b"ok")
    def log_message(self, *a): pass
http.server.ThreadingHTTPServer(("127.0.0.1", 18091), H).serve_forever()
' &
up=$!
for _ in $(seq 100); do
  curl -sf http://127.0.0.1:18091/ >/dev/null && break
  sleep 0.1
done

cat > "$work/gw.toml" <<TOML
[server]
listen = "127.0.0.1:18090"
threads = 1

[tracing]
endpoint = "http://127.0.0.1:14318/v1/traces"
service_name = "dwarpal-jaeger-check"

[[upstream]]
name = "app"
targets = ["127.0.0.1:18091"]

[[route]]
name = "app"
path_prefix = "/app"
upstream = "app"
TOML
"$bin" run --config "$work/gw.toml" >/dev/null 2>"$work/gw.log" &
gw=$!
for _ in $(seq 100); do
  curl -sf http://127.0.0.1:18090/__dwarpal/health >/dev/null && break
  sleep 0.1
done

trace=4bf92f3577b34da6a3ce929d0e0e4736
# The first health check may still be running.
for _ in $(seq 50); do
  curl -sf -H "traceparent: 00-$trace-00f067aa0ba902b7-01" http://127.0.0.1:18090/app/x >/dev/null && break
  sleep 0.2
done
curl -s http://127.0.0.1:18090/nowhere >/dev/null || true

for _ in $(seq 50); do
  got=$(curl -sf "http://127.0.0.1:16686/api/traces/$trace" || true)
  if echo "$got" | grep -q '"operationName":"GET /app"'; then
    echo "$got" | python3 -c '
import json, sys
d = json.load(sys.stdin)["data"][0]
span = d["spans"][0]
tags = {t["key"]: t["value"] for t in span["tags"]}
procs = d["processes"][span["processID"]]
assert procs["serviceName"] == "dwarpal-jaeger-check", procs
assert span["references"][0]["spanID"] == "00f067aa0ba902b7", span["references"]
assert tags["http.response.status_code"] == 200, tags
assert tags["dwarpal.route"] == "app", tags
assert tags["span.kind"] == "server", tags
print("jaeger has the span:", span["operationName"], tags["http.response.status_code"])
'
    exit 0
  fi
  sleep 0.2
done
echo "Jaeger never showed the trace" >&2
cat "$work/gw.log" >&2
exit 1
