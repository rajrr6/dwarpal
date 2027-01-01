#!/usr/bin/env bash
# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
#
# A disaster recovery drill with real Redis servers and real gateways:
#
#   site main: two gateways and a store, the primary
#   site dr:   one gateway and a store, the standby
#
# 1. A change made on one main gateway reaches the other and the dr site.
# 1b. An answer one main gateway caches is a hit on the other, and a
#     purge on one empties both.
# 2. The dr site refuses changes of its own.
# 3. Site main is lost (store and gateways stopped); dr is promoted with
#    `dwarpal cluster promote` and takes changes.
# 4. Main comes back with its old data: it steps down by itself and
#    follows dr, with the changes made while it was away.
# 5. A planned switch back from the dashboard API: main is primary again
#    and dr steps down at once.
# 6. With /etc/hosts writable: a backend's name moves to a new address and
#    the gateway follows it without a config change.
#
#   cargo build && tests/cluster/drill.sh
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
bin=${DWARPAL_BIN:-$root/target/debug/dwarpal}
work=$(mktemp -d)
pids=()
cleanup() {
  for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done
  wait 2>/dev/null || true
  if [ -n "${hosts_backup:-}" ]; then cp "$hosts_backup" /etc/hosts; fi
  rm -rf "$work"
}
trap cleanup EXIT

say() { printf '\n== %s\n' "$*"; }
fail() { echo "FAIL: $*" >&2; for f in "$work"/*.log; do echo "--- $f"; grep -v "\"kind\":\"admin_audit\"\|\"outcome\":" "$f" | tail -40; done; exit 1; }

# Waits up to 15 seconds for a command to succeed.
until_ok() {
  for _ in $(seq 75); do
    if eval "$1" >/dev/null 2>&1; then return 0; fi
    sleep 0.2
  done
  fail "$2"
}

export DWARPAL_FLEET_SECRET=$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')
token=drill-admin-token-$$
token_sha=$(printf %s "$token" | "$bin" hash-key)

redis() { # name port
  mkdir -p "$work/$1"
  redis-server --port "$2" --bind 127.0.0.1 --dir "$work/$1" --appendonly yes --save "" \
    >"$work/$1.log" 2>&1 &
  eval "redis_$1=$!"
  pids+=($!)
  until_ok "redis-cli -p $2 ping" "redis $1 did not start"
}

python3 -c '
import http.server, sys
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        b = (sys.argv[1] + " " + self.path).encode()
        self.send_response(200); self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def log_message(self, *a): pass
http.server.ThreadingHTTPServer((sys.argv[2], 18191), H).serve_forever()
' a 127.0.0.1 &
pids+=($!)
until_ok "curl -sf http://127.0.0.1:18191/" "upstream did not start"

gateway() { # name listen admin site store peer role
  cat >"$work/$1.toml" <<TOML
[server]
listen = "127.0.0.1:$2"

[admin]
listen = "127.0.0.1:$3"
token_sha256 = "$token_sha"

[[upstream]]
name = "app"
targets = ["127.0.0.1:18191"]
health_check_interval_secs = 0

[[route]]
name = "home"
path_prefix = "/home"
upstream = "app"

[cluster]
node = "$1"
site = "$4"
store = "127.0.0.1:$5"
peer_store = "127.0.0.1:$6"
role = "$7"
secret_env = "DWARPAL_FLEET_SECRET"
sync_secs = 1
admin_url = "http://127.0.0.1:$3/"
TOML
  "$bin" run --config "$work/$1.toml" >"$work/$1.log" 2>&1 &
  eval "gw_$1=$!"
  pids+=($!)
  until_ok "curl -sf http://127.0.0.1:$2/home" "gateway $1 did not start"
}

admin() { # port method path [body]
  curl -s -o "$work/out" -w '%{http_code}' -X "$2" -H "authorization: Bearer $token" \
    -H 'content-type: application/json' ${4:+--data "$4"} "http://127.0.0.1:$1/api/$3"
}
route() { # name prefix
  printf '{"name":"%s","path_prefix":"%s","upstream":"app"}' "$1" "$2"
}

say "start site main (stores on 16391, gateways 18101 and 18102) and site dr (16392, gateway 18201)"
redis main 16391
redis dr 16392
gateway main1 18101 19101 main 16391 16392 primary
gateway main2 18102 19102 main 16391 16392 primary
gateway dr1 18201 19201 dr 16392 16391 standby

say "1. a change on main1 reaches main2 and dr1"
code=$(admin 19101 PUT routes/orders "$(route orders /orders)")
[ "$code" = 200 ] || fail "PUT on main1 answered $code: $(cat "$work/out")"
until_ok "curl -sf http://127.0.0.1:18102/orders" "main2 did not pick up the change"
until_ok "curl -sf http://127.0.0.1:18201/orders" "dr1 did not pick up the change"
grep -q orders "$work/dr1.toml" || fail "dr1 did not save the change to its file"
admin 19201 GET cluster >/dev/null
python3 - "$work/out" <<'PY' || fail "dr1's fleet view is wrong: $(cat "$work/out")"
import json, sys
v = json.load(open(sys.argv[1]))
names = sorted(n["node"] for n in v["nodes"])
assert names == ["dr1", "main1", "main2"], names
assert v["role"] == "standby" and v["in_sync"], v
PY
echo "ok: all three gateways run version $(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$work/out")"

say "1b. the response cache is shared by main1 and main2"
code=$(admin 19101 PUT routes/cached '{"name":"cached","path_prefix":"/cached","upstream":"app","cache":{"ttl_secs":60}}')
[ "$code" = 200 ] || fail "PUT cached route answered $code: $(cat "$work/out")"
until_ok "curl -sf http://127.0.0.1:18102/cached/warm" "main2 did not pick up the cached route"
xcache() { curl -s -o /dev/null -D - -H 'host: shop.example' "http://127.0.0.1:$1$2" | tr -d '\r' | awk -F': ' 'tolower($1)=="x-cache"{print $2}'; }
[ "$(xcache 18101 /cached/page)" = MISS ] || fail "main1's first request was not a miss"
# Wait for the copy before asking main2, or main2 would fetch it itself.
# The same Host on both, as behind a load balancer: it is part of the key.
copied() {
  admin 19102 GET cache >/dev/null
  python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["shared"]; assert any(r["route"]=="cached" and r["from_fleet"]>=1 for r in d["routes"])' "$work/out"
}
until_ok copied "main2 did not get main1's cached answer: $(cat "$work/out")"
[ "$(xcache 18102 /cached/page)" = HIT ] || fail "main2 did not answer from main1's copy"
code=$(admin 19102 POST cache/purge '{"route":"cached"}')
[ "$code" = 200 ] || fail "purge on main2 answered $code"
until_ok "[ \"\$(xcache 18101 /cached/page)\" = MISS ]" "the purge on main2 did not reach main1"
echo "ok: a page fetched through main1 was a hit on main2, and main2's purge emptied main1"

say "2. the standby refuses changes"
code=$(admin 19201 PUT routes/nope "$(route nope /nope)")
[ "$code" = 409 ] || fail "PUT on dr1 answered $code"
grep -q standby_read_only "$work/out" || fail "dr1 refused for another reason: $(cat "$work/out")"
echo "ok: $(cat "$work/out")"

say "3. site main is lost; promote dr"
kill "$gw_main1" "$gw_main2" "$redis_main"
wait "$gw_main1" "$gw_main2" "$redis_main" 2>/dev/null || true
"$bin" cluster promote --config "$work/dr1.toml" && fail "promote without --site went through"
"$bin" cluster promote --config "$work/dr1.toml" --site dr | tee "$work/promote.json"
until_ok "admin 19201 PUT routes/users '$(route users /users)' | grep -q 200" "dr1 did not take changes after the promotion"
until_ok "curl -sf http://127.0.0.1:18201/users" "dr1 does not serve the new route"
echo "ok: dr is primary and took a change while main was down"

say "4. main comes back with its old data, steps down and catches up"
redis main 16391
redis-cli -p 16391 get dwarpal:cluster:tag | grep -q primary || fail "main's store lost its data"
gateway main1 18101 19101 main 16391 16392 primary
until_ok "curl -sf http://127.0.0.1:18101/users" "main1 did not catch up with dr"
code=$(admin 19101 PUT routes/late "$(route late /late)")
[ "$code" = 409 ] || fail "main1 took a change as a standby: $code"
redis-cli -p 16391 get dwarpal:cluster:tag | grep -q standby || fail "main's store is not marked standby"
echo "ok: main is standby and runs dr's config"

say "5. planned switch back to main from the dashboard API"
code=$(admin 19101 POST cluster/promote '{"site":"main"}')
[ "$code" = 200 ] || fail "promote main answered $code: $(cat "$work/out")"
grep -q '"old_primary_demoted":true' "$work/out" || fail "dr was not demoted: $(cat "$work/out")"
until_ok "admin 19201 PUT routes/x '$(route x /x)' | grep -q 409" "dr1 still takes changes"
until_ok "admin 19101 PUT routes/back '$(route back /back)' | grep -q 200" "main1 does not take changes"
until_ok "curl -sf http://127.0.0.1:18201/back" "dr1 does not follow main again"
echo "ok: main is primary again, dr follows"

if [ -w /etc/hosts ]; then
  say "6. a backend name moves to a new address"
  python3 -c '
import http.server
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200); self.send_header("content-length", "1"); self.end_headers(); self.wfile.write(b"b")
    def log_message(self, *a): pass
http.server.ThreadingHTTPServer(("127.0.0.2", 18191), H).serve_forever()
' &
  pids+=($!)
  hosts_backup="$work/hosts"
  cp /etc/hosts "$hosts_backup"
  echo "127.0.0.1 backend.dwarpal-drill.test" >>/etc/hosts
  up='{"name":"moving","targets":["backend.dwarpal-drill.test:18191"],"health_check_interval_secs":0,"dns_refresh_secs":1}'
  code=$(admin 19101 PUT upstreams/moving "$up")
  [ "$code" = 200 ] || fail "PUT upstream answered $code: $(cat "$work/out")"
  code=$(admin 19101 PUT routes/moving '{"name":"moving","path_prefix":"/moving","upstream":"moving"}')
  [ "$code" = 200 ] || fail "PUT route answered $code: $(cat "$work/out")"
  until_ok "curl -sf http://127.0.0.1:18101/moving | grep -q '^a'" "the moving route does not reach the first address"
  cp "$hosts_backup" /etc/hosts
  echo "127.0.0.2 backend.dwarpal-drill.test" >>/etc/hosts
  until_ok "curl -sf http://127.0.0.1:18101/moving | grep -qx b" "the gateway did not follow the name to its new address"
  grep -q upstream_dns "$work/main1.log" || fail "no upstream_dns line was logged"
  echo "ok: followed the name from 127.0.0.1 to 127.0.0.2"
fi

say "drill passed"
