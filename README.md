# Dwarpal

**Dwarpal** (द्वारपाल, "gatekeeper") is a config-driven API gateway written in
Rust. Requests go through its own proxy core by default, built the way NGINX
is (one worker per CPU core), with [Pingora](https://github.com/cloudflare/pingora),
the open-source proxy framework from Cloudflare, as a second engine.

It sits in front of your services and decides, for every request: which
service it goes to, whether the caller is allowed in, and whether the caller
is over its limit. The long-term aim is a gateway with AI-aware traffic
controls and payments-grade security built in rather than bolted on.

Documentation: <https://rajrr6.github.io/dwarpal/>, with a
[getting-started guide](https://rajrr6.github.io/dwarpal/getting-started.html).

> Status: **v0.20.0.** The core request path works and is tested. It is not
> production-hardened yet. See the [roadmap](#roadmap).

## What works today

- **Routing** by path prefix (whole segments), host (exact or `*.wildcard`) and
  method. Longest, most specific match wins. Optional prefix stripping.
  Prefixes match whatever the letter case, and a path an upstream could read
  differently (`..`, `//`, `;`, `%2F`, needless `%` escapes) is refused with
  400, so a route's key check can't be stepped around. Two routes whose
  prefixes differ only by case (`/Api` and `/api`) are refused in config.
- **Kubernetes Gateway API and service discovery.** Dwarpal can be the
  controller of a GatewayClass: HTTPRoutes and GRPCRoutes attached to its
  Gateways become routes, with their status written back. Upstreams can follow the ready
  pods of a Kubernetes Service, the healthy instances of a Consul service,
  or DNS SRV records. See [docs/KUBERNETES.md](docs/KUBERNETES.md).
- **Secrets from Vault and cloud key services.** Any setting that names an
  environment variable or a secret file can take its value from HashiCorp
  Vault, AWS Secrets Manager or KMS, Google Secret Manager or Cloud KMS, or
  Azure Key Vault, fetched again as it rotates and applied without a
  restart. See [docs/SECRETS.md](docs/SECRETS.md).
- **Request shaping per route:** CORS with preflights answered before
  sign-in, headers set, removed or renamed both ways, regex path rewrites,
  redirects (including HTTP to HTTPS), a request body size limit and
  brotli or gzip compression of answers.
- **Query and JSON body transforms per route**, like Kong's request and
  response transformers: query parameters and JSON fields set, added,
  removed or renamed on the way up, and JSON fields on the way back. See
  [Body and query transforms](#body-and-query-transforms).
- **OpenAPI import and request validation:** turn an OpenAPI 3.0 or 3.1
  spec (JSON or YAML) into routes, and check each request's path, method,
  parameters and JSON body against it before it reaches the upstream,
  refusing what does not fit or only reporting it. See [OpenAPI](#openapi).
- **Headers the gateway sets can't be forged.** A client's copy of the key,
  consumer, request id and forwarding headers is dropped, under the
  underscore spelling too (`x_consumer_name`), which many upstreams read as
  the same header. Chunked request trailers are not passed on, and a chunked
  body on HTTP/1.0 is refused.
- **Load balancing** across targets by weighted round robin, least
  connections, or a consistent hash of the client address, a header, a
  cookie, the path or the consumer (sticky sessions), with **TCP or HTTP
  health checks**, a **circuit breaker** that takes a failing target out
  at once, connect and read timeouts, and retries on another target for
  safe methods.
- **Idempotency keys** per route: a retried POST with the same
  `Idempotency-Key` is answered from the first request's answer, so a
  payment is never charged twice; the same key for a different request,
  or while the first is still running, is refused.
- **Response caching** per route: repeated GET requests are answered
  from the gateway's memory, following the upstream's `Cache-Control` and
  `Vary`, kept apart per consumer, with `x-cache: HIT/MISS/STALE`, an
  expired answer sent while the upstream is down, and a purge button and
  hit rates in the dashboard.
- **Canary releases and request mirroring** per route: send a share of the
  traffic to a new release, optionally keeping each client on one side or
  letting a header choose, and copy a share of requests to a shadow
  upstream whose answers are dropped.
- **HTTPS, HTTP/2 and HTTP/3 for clients** on a second listener, with your
  certificate and key (`[server.tls]`). HTTP/2 works on both engines,
  HTTP/3 (QUIC, over UDP on the same port) on the core engine. Upstreams
  are spoken to over HTTP/1.1, or HTTP/2 with `http2 = true`. Benchmarks
  for each against NGINX are in [bench/](bench/README.md).
- **gRPC**, on both engines: HTTP/2 to upstreams (cleartext h2c or TLS),
  trailers passed through, streams both ways at once, cleartext HTTP/2
  from clients (`h2c = true`), gRPC health checks, and the gateway's own
  refusals sent as gRPC status codes. Browsers call gRPC services through
  it with gRPC-Web, and REST/JSON clients through JSON transcoding from a
  descriptor set, `google.api.http` rules included. See [gRPC](#grpc).
- **Automatic certificates** over ACME (Let's Encrypt or any ACME
  certificate authority), issued and renewed by themselves, and
  certificate files reloaded when they change, both with no restart, on
  both engines. HTTP-01, TLS-ALPN-01 and DNS-01 challenges; DNS-01 also
  gets wildcard certificates, through Cloudflare or a script of your own
  for any other DNS service.
- **HTTPS for the admin and metrics listeners** (`[admin.tls]`,
  `[metrics.tls]`), with their own certificate files or the proxy's own
  certificate, ACME included.
- **TLS to upstreams**, checked against the system's trusted certificates
  (or `SSL_CERT_FILE`), and **WebSocket** and other upgrades passed through.
- **API key auth.** Keys are stored only as SHA-256 hashes and compared in
  constant time. Keys can be limited to some routes. The client's key is
  removed before the request reaches your service, which gets the consumer's
  name in a header instead (a client-sent copy of that header is dropped).
- **JWT bearer tokens** (`auth = "jwt"`): checked against your identity
  provider's keys (a JWKS URL refreshed in the background, a JWKS file, or
  a shared secret). RS, PS, ES, EdDSA and HS algorithms; the key decides
  the algorithm, never the token. `exp`, `nbf`, `iss` and `aud` are
  checked, and `sub` becomes the consumer.
- **Mutual TLS** (`auth = "mtls"`): clients present a certificate from your
  CA, and each known client is pinned by its certificate's SHA-256, with
  its own routes and limits. Both engines, over HTTP/1.1, HTTP/2 and
  HTTP/3.
- **HTTP Basic** (`auth = "basic"`): users and salted PBKDF2-SHA256
  password hashes (never passwords) in `[[basic_auth_user]]`, made with
  `dwarpal hash-password`. The password is kept from the upstream unless
  the route says otherwise. See [HTTP Basic](#http-basic-auth).
- **Consumer groups** (`groups`, and a route's `allow_groups` and
  `deny_groups`): API keys, Basic users, HMAC credentials, client
  certificates and token issuers (or a claim in the token or the
  introspection answer) put consumers in groups, and a route
  lets in or keeps out whole groups with `403`. See
  [Consumer groups](#consumer-groups).
- **External authorization** (`auth = "ext"`): your own auth service, OPA,
  or an LDAP or OAuth bridge decides each request, as with Traefik's
  ForwardAuth or Envoy's `ext_authz`. A 2xx answer lets it through with
  headers of your choice and a consumer; any other answer, a login
  redirect included, goes back to the client. Answers can be cached. Both
  engines. See [External authorization](#external-authorization).
- **OAuth 2.0 token introspection** (`auth = "oauth"`): opaque access
  tokens from Keycloak, Okta, Auth0, Ory Hydra or any RFC 7662 server,
  checked with its introspection endpoint, as Kong's
  `oauth2-introspection` does. `active`, `exp`, `nbf`, the audience and
  required scopes are checked; a claim names the consumer and others
  become upstream headers. Answers are cached by a keyed hash of the
  token. Both engines. See
  [OAuth token introspection](#oauth-token-introspection).
- **HMAC request signing** (`auth = "hmac"`): clients sign each request
  with a shared secret in the draft-cavage HTTP Signatures form Kong's
  `hmac-auth` accepts (`hmac-sha256` or `hmac-sha512`). The date must be
  fresh, a signature is good once, and the body can be checked against a
  signed digest. Both engines. See
  [HMAC request signing](#hmac-request-signing).
- **Maintenance mode** (`[route.terminate]`, `[maintenance]`): a route, or
  the whole gateway at the flip of one switch in the dashboard or admin
  API, answers `503` (or your own status and body) without calling the
  upstream, while the ops team's addresses and testers with a secret
  header still get through, as Kong's `request-termination` does. See
  [Maintenance mode](#maintenance-mode).
- **Bot blocking** (`[route.bots]`): refuse user agents by regex, a
  built-in list of scanners and abusive crawlers, or no user agent at
  all, before sign-in, as Kong's `bot-detection` does. Refusals feed
  attack detection. See [Bot blocking](#bot-blocking).
- **Signed upstream requests** (`sign_secret_file`): every request to that
  upstream carries `x-dwarpal-signature`, an HMAC over the request line,
  host, request id and consumer, so the service can refuse anything that
  did not come through the gateway. See [Signed requests](#signed-requests).
- **Rate limiting** with token buckets, per route and per consumer (or per
  client IP on public routes). Standard `RateLimit-Limit`,
  `RateLimit-Remaining` and `Retry-After` headers.
- **Prometheus metrics** on their own listener (`[metrics]`): requests by
  route and status class, a latency histogram per route, rate-limit, auth
  and upstream failures, Basic and HMAC sign-ins by result,
  consumer-group and bot refusals, terminated requests, requests in
  flight, and each upstream target's health.
- **OpenTelemetry tracing** (`[tracing]`): one span per request, sent to
  any OTLP/HTTP collector (OpenTelemetry Collector, Jaeger, Grafana Tempo
  and hosted services). A caller's W3C `traceparent` is continued and the
  upstream gets the gateway's span as its parent, so a request shows as one
  trace from client to service.
- **Alerts by email** (`[alerts]`): rules on error rate, latency, traffic,
  refused requests and upstream health, sent over SMTP when they fire and
  when they resolve. See [Alerts](#alerts).
- **Reliability targets (SLOs)** (`[slo]`): "99.9% of requests on this
  route in under 300 ms, over 30 days", per route, per project or for all
  routes. The dashboard shows how much of each error budget is left and how
  fast it burns, and fast- and slow-burn warnings are emailed using the
  multi-window checks of the Google SRE workbook. See
  [Reliability targets](#reliability-targets).
- **Structured access logs**, one JSON line per request, with a request id that
  is passed to the upstream and returned to the client. Query strings, keys and
  bodies are never logged. Gateway errors, including failed upstreams, are
  JSON with the request id. A target going down or recovering is logged as one
  `upstream_health` JSON line.
- **Log shipping** (`[[log_sink]]`): the same access log entries also go
  to an HTTP collector in batches (NDJSON or a JSON array), to syslog
  (RFC 5424 over UDP or TCP), or to any TCP or UDP listener, per route and
  sampled, from a bounded queue that never slows a request. See
  [Log shipping](#log-shipping).
- **Config validation** that fails fast at startup with a clear message.
- **Admin dashboard and API** on a separate listener, behind an admin token:
  live traffic and per-route counts, upstream health, and adding or editing
  routes, upstreams and API keys, every setting included. It also shows portal
  invites, LLM token use, plugin counts, certificates, metrics, tracing and
  the shared rate-limit store. Changes go live at once without a restart,
  are saved to the config file, and are written to an audit log.
- **Developer portal**, invite only, on its own listener: API users see the
  routes they may call, their docs, limits and usage. See
  [Developer portal](#developer-portal).
- **Hot reload:** edit the config file and reload it from the dashboard or the
  API, with no dropped connections.

## Install

- **Binaries** for Linux x86_64 and arm64 are on the
  [releases page](https://github.com/rajrr6/dwarpal/releases), each with a
  SHA-256 file.
- **Container image** for amd64 and arm64:

  ```sh
  docker run --rm -p 8080:8080 \
    -v "$PWD/examples/gateway.toml:/etc/dwarpal/gateway.toml:ro" \
    ghcr.io/rajrr6/dwarpal:0.20.0
  ```

- **Kubernetes**, with the Helm chart in [deploy/helm/dwarpal](deploy/helm/dwarpal/README.md):

  ```sh
  helm install gw oci://ghcr.io/rajrr6/charts/dwarpal --version 0.20.0 -f my-values.yaml
  ```

  Pods run as a non-root user with a read-only root filesystem. CI installs
  the chart on a kind cluster and sends requests through it.

## Quick start

To try it with Docker in a few minutes, with the dashboard, Prometheus and
Jaeger, see [docs/QUICKSTART.md](docs/QUICKSTART.md). To build it yourself:

```sh
cargo build --release
./target/release/dwarpal validate --config examples/gateway.toml
./target/release/dwarpal run --config examples/gateway.toml
```

Make a random key and its hash for the config:

```sh
./target/release/dwarpal new-key
```

Or hash a key you already have (it is read from stdin, so it stays out of your
shell history):

```sh
printf '%s' 'your-long-random-key' | ./target/release/dwarpal hash-key
```

Call a protected route:

```sh
curl -H 'Host: api.example.com' -H 'x-api-key: your-long-random-key' \
     http://127.0.0.1:8080/api/payments/42
```

## Admin dashboard

Make a token with `dwarpal new-key`, add an `[admin]` section to the config
with its `sha256` line (see the commented-out section in the example), and open
`http://127.0.0.1:9901/` in a browser. Sign in with the token.

| Tab | What it does |
|---|---|
| Overview | request totals, requests per second, 5xx rate, rate-limit and auth failures, per-route table, upstream health, live list of recent requests |
| Projects | add, edit and delete projects (modules), choose the routes in each, and see each one's requests per second, error rate and recent failures. The project picker in the header makes every tab show one project or all of them |
| Routes | list, add, edit and delete routes, with auth (`api_key`, `jwt` and its issuers, `mtls`, `basic` with its realm), allowed or refused addresses and consumer groups |
| Upstreams | list, add, edit and delete upstreams (in-use upstreams are protected), with timeouts, retries, HTTP health checks and request signing |
| API keys | create keys (shown once, stored as a hash), scope them to routes, delete them |
| Portal | invite API users (the link is shown once), list open invites, revoke them |
| AI | each LLM route's token limits, spend budget, prompt cache, prompt checks, providers (and whether each key variable is set) and redaction; model prices; spend today and this month against each budget; tokens, cost, cache hits and money saved per route and key; each MCP route's tool rules and calls per tool |
| Plugins | each plugin's routes, hooks, fuel and timeout, with calls, failures and timeouts |
| Observability | live charts of failed requests by cause (click a bar or a cause to list its requests), error rate, requests per second and latency (p50, p95, p99), for all routes or one, over the last 1, 5 or 15 minutes; failing endpoints grouped by path with ids folded, and a searchable list of failed requests with their request ids |
| Alerts | email settings with a test button, add, edit and delete alert rules, each rule's value and state now, and the last 100 alerts with how their email went |
| Reliability | each reliability target's error budget left, share of good requests, burn rates over 5 min to 3 days, when the budget runs out at the last hour's rate and a chart of the budget over the window; add, edit and delete targets; the last 100 warnings with how their email went |
| Settings | version, config file path, reload from file, metrics, tracing, the rate-limit store and every certificate with its names and dates |
| Users | who may use the dashboard, with a role on all projects or per project; add, change and remove people |
| History | who changed what, including sign-ins and refused changes, filterable by person; a check that the history is intact (hash chain), its latest hash and a download |

### Users, roles and sign-in

List the people who may use the dashboard and admin API under `[admin]`.
Each gets a role on all projects (`role`), roles on single projects
(`projects`), or both; a project role adds to the role on all projects.

| Role | Can |
|---|---|
| `owner` | everything, including users, sign-in and gateway-wide settings (reload, create or delete projects). Only on all projects |
| `admin` | everything in their projects: routes, upstreams, alerts, policies, API keys, invites and who has access |
| `security` | policies, attack detection and blocked addresses, and the history; not routes or upstreams |
| `editor` | routes, upstreams and alerts; not policies, keys or users |
| `auditor` | sees what a viewer sees plus the history of who changed what; changes nothing |
| `viewer` | sees dashboards, errors and alerts; changes nothing |

```toml
[[admin.user]]
email = "olga@example.com"
role = "owner"

[[admin.user]]
email = "priya@example.com"
role = "viewer"
projects = { payments = "admin" }   # Admin on payments, Viewer elsewhere

[[admin.user]]
email = "ci@example.com"
projects = { payments = "editor" }
token_sha256 = "..."   # a personal token for scripts, from `dwarpal new-key`
```

Routes in no project, attack detection, blocked addresses, the global policy
and templates are gateway-wide: only a role on all projects reaches them.
Someone with roles on single projects sees only those projects' routes,
upstreams, keys, traffic, errors and history. An upstream belongs to every
project whose routes send to it, as their upstream, canary or mirror: changing
it, or pointing another route at it, needs a role on all of them. Upstreams of
LLM providers get the provider's API key, so only an Owner may change them.
A project Admin can give and
take away roles on their own projects, never a role on all projects; only an
Owner can make Owners, and the last Owner can't be removed. The admin token
always acts as an Owner, so there is a way in when sign-in is down.

To sign in with Google (or Microsoft Entra ID, Okta, Auth0, Keycloak or any
other OpenID Connect provider), add `[admin.sso]`:

```toml
[admin.sso]
label = "Google"
issuer = "https://accounts.google.com"
client_id = "1234-abc.apps.googleusercontent.com"
client_secret_file = "/etc/dwarpal/google-client-secret"
redirect_url = "https://admin.example.com/auth/callback"
allowed_domains = ["example.com"]   # optional
```

The ID token must say the email is verified (`email_verified`). Some
providers, such as Microsoft Entra ID, leave that claim out and let people
set their own email; for those, set `allowed_domains` and
`trust_unverified_email = true` only if you trust every account there.

For Google: in Google Cloud console, APIs & Services, Credentials, create an
OAuth client ID of type "Web application", add the `redirect_url` above as an
authorized redirect URI, and put the client secret in the file. The dashboard
then shows "Sign in with Google". Sign-in uses the authorization code flow
with PKCE; the ID token's signature, issuer, audience, expiry and nonce are
checked, and only an email listed in `[[admin.user]]` gets a session (8 hours
by default, `session_hours` to change). The provider proves who someone is;
their role always comes from the config, and a change to it applies at once.

Security notes:

- Every `/api` call needs `Authorization: Bearer <token>`: the admin token,
  a user's personal token or a sign-in session. Tokens are stored only as
  SHA-256 hashes, and each call is checked against the caller's role. After 10 failed logins from one IP, further
  attempts wait (one every 6 seconds).
- The dashboard is plain JavaScript with no third-party code, served with a
  strict Content-Security-Policy, and never renders data as HTML.
- API key hashes are never returned by the API, and neither are secrets:
  JWT keys, tracing collector headers, the Redis password or its variable's
  name, and LLM provider keys (only whether each is set).
- Each change is checked in full before it goes live; a bad change is refused
  and nothing changes. Listen addresses need a restart.
- Deleting a route that some key is limited to alone is refused, since an
  empty route list would let that key call every `api_key` route. Change or
  delete the key first.
- If the config file was edited by hand since the gateway last loaded it,
  admin changes are refused until you reload it, so those edits are never
  overwritten.
- Saving rewrites the config file and drops its comments. The file keeps its
  permissions (a new one is owner-only) and a symlinked config is written
  through to its target.
- Over plain HTTP the admin listener must be loopback (`127.0.0.1` or
  `::1`). Add `[admin.tls]` to serve it over HTTPS on any address, or set
  `allow_remote = true` in `[admin]` to accept plain HTTP behind a trusted
  private network or a TLS proxy.

### Tamper-evident history

Every entry in the change history (a change, a sign-in, a refused change,
a portal invite redeemed, a gateway start) is numbered and carries the
hash of the entry before it and its own hash. Changing, deleting,
reordering or inserting a line anywhere breaks the chain from there on,
and the History tab, `GET /api/audit/verify` and `dwarpal audit verify`
say which entry.

```toml
[admin]
audit_file = "/var/lib/dwarpal/audit.jsonl"   # keep it across restarts
audit_key_env = "DWARPAL_AUDIT_KEY"           # 32+ byte secret: HMAC instead of plain SHA-256
```

- **Plain SHA-256** catches edits by anyone who doesn't bother to
  recompute the hashes. **With `audit_key_env`** each hash is an
  HMAC-SHA256 with a secret the gateway holds, so someone who can write
  the file still can't make a changed history check out. Keep the secret
  in a secret store, not on the same disk.
- **Lines cut off the end, or the file swapped whole**, are caught while
  the gateway runs: it remembers the last entry it wrote and compares.
  After a restart, compare with a hash you wrote down (the History tab
  shows the latest and copies it) using `--head`, or with the copy of
  every entry that goes to standard output: each `admin_audit` and
  `portal_audit` line there carries the same `seq` and `hash`, and a log
  collector keeps it off the machine.
- Only people with the Auditor role or higher **on all projects** can
  check or download the whole chain, since it holds every project's
  entries; project users still see their projects' history.
- Lines from before this feature are counted as unchained and aren't
  protected; the chain starts after them. To rotate the file, move it
  away and restart: the new file starts a new chain. When you change the
  key, rotate the file too and keep the old one with its old key.

Check a copy offline (exit 0 intact, 1 broken, 3 signed with a key it
wasn't given):

```sh
DWARPAL_AUDIT_KEY=... dwarpal audit verify --config gateway.toml
dwarpal audit verify --file audit.jsonl --key-env DWARPAL_AUDIT_KEY --head 1fc6775a...
```

An entry's hash is SHA-256 (or HMAC-SHA256) of the line's JSON object
without its `hash` field, keys in sorted order, as the gateway wrote it,
so any language can check it.

### Admin API

| Method and path | Does |
|---|---|
| `GET /api/status` | version, config file, counts |
| `GET /api/config` | current config (without key hashes or other secrets) |
| `GET /api/stats` | counters and latency buckets per route, and the last 200 requests |
| `GET /api/health` | health of every upstream target |
| `GET /api/llm/usage` | tokens, requests, cost (`cost_usd`), cache hits and money they saved (`saved_usd`), guard refusals (`blocked`) and all refusals per LLM route and consumer |
| `GET /api/llm/spend` | each budget's spend this UTC day and month next to its limits (per key, and `*` for the whole route), and the size of each route's prompt cache |
| `GET /api/mcp/usage` | calls, rule refusals (`denied`) and limit refusals (`limited`) per MCP route and tool |
| `GET /api/plugins` | each plugin with its calls and failures, and the total of plugin timeouts |
| `PUT /api/projects/{name}` / `DELETE` | create or replace a project: `{"name", "description"?}` / remove one that has no routes left |
| `GET /api/policies` | the global and project policies, as written and in effect (with where each setting comes from), and every template |
| `PUT /api/policies/global` | replace the global policy, with the fields of `[policy]` |
| `PUT /api/policies/projects/{name}` | replace a project's policy; `{}` clears it |
| `PUT /api/policies/templates/{name}` / `DELETE` | create or replace a template: `{"name", "description"?, "policy"}` / remove one no policy uses |
| `GET /api/errors` / `GET /api/errors/{since_ms}` | the last 2000 failed requests (status 400 or above, at most 200 a second), newest first; with a time in Unix milliseconds, only those after it |
| `GET /api/certificates` | every certificate in use: listener, names, `not_before`, `not_after` (Unix seconds) and whether it renews soon |
| `PUT /api/routes/{name}` / `DELETE` | create or replace / remove a route |
| `PUT /api/upstreams/{name}` / `DELETE` | create or replace / remove an upstream |
| `POST /api/keys` | create a key: `{"name", "routes"?, "rate_limit"?, "groups"?}`; returns the key once |
| `PUT /api/keys/{name}` / `DELETE` | replace a key's routes and limit: `{"routes", "rate_limit"?, "groups"?}`, `routes` required (`[]` means every `api_key` route); without `groups` the key keeps its groups / remove it |
| `POST /api/invites` | invite an API user to the portal: `{"name", "routes"?, "rate_limit"?, "expires_in_hours"?}` (default 72, at most 720); returns the link once |
| `GET /api/invites` / `DELETE /api/invites/{name}` | list open invites / cancel one |
| `GET /api/alerts` | alert rules with their state and value, recent alerts, and the email settings (only whether the password is set) |
| `PUT /api/alerts/rules/{name}` / `DELETE` | create or replace / remove an alert rule, with the fields of `[[alerts.rule]]` |
| `POST /api/alerts/test` | send a test email and wait for the SMTP server's answer |
| `GET /api/cache` | the response cache: answers and bytes kept, and per route hits, misses, skipped requests, stale answers sent and answers kept |
| `POST /api/cache/purge` | empty the response cache: `{}` for every route (Owner), `{"route": "catalog"}` for one, `{"route": "catalog", "path_prefix": "/catalog/shoes"}` for one path and below (the path the client sent); answers `{"purged": n}` |
| `GET /api/slos` | reliability targets with their budget left, burn rates, warnings firing and budget chart, and recent warnings |
| `PUT /api/slos/targets/{name}` / `DELETE` | create or replace / remove a reliability target, with the fields of `[[slo.target]]` |
| `GET /api/openapi` / `GET /api/openapi/{name}` | every OpenAPI spec with the routes that check against it, what it let through, refused and reported, and its last 50 misfits / one spec with its operations |
| `POST /api/openapi/preview` | what saving a spec would do: `{"name", "spec", "base_path"?, "import"?}`; changes nothing |
| `PUT /api/openapi/{name}` / `DELETE` | save a spec in the config (`{"spec"?, "base_path"?, "max_body_bytes"?, "reject_unknown_query"?, "import"?: {"upstream", "layout"?, "project"?, "validate"?, "responses"?, "auth"?}}`), with `import` making its routes and replacing an earlier import's / remove one no route checks against |
| `GET /api/maintenance` | `[maintenance]` as it stands: `enabled`, `routes`, `status`, `body`, `retry_after_secs`, `allow_ips`, and the bypass header's name with `value_set` (never its file) |
| `POST /api/maintenance` | turn maintenance mode on or off: `{"enabled", "routes"?, "status"?, "body"?, "content_type"?, "retry_after_secs"?, "allow_ips"?}`; fields left out stay, `""` or `0` clears one. Saved to the config file and written to the history as `maintenance_on` or `maintenance_off`. Owner and Admin on all projects. The bypass header is set in the config file only |
| `GET /api/attacks` / `PUT` / `DELETE` | attack detection: its settings, what it found and who is blocked / turn it on with new settings (`{"signatures"?, "brute_force"?, "scan"?, "flood"?, "window_secs"?, "ignore_ips"?, "email_every_secs"?, "repeat_minutes"?}`) / turn it off everywhere (changes: Owner, Admin or Security on all projects) |
| `POST /api/attacks/blocks` / `DELETE /api/attacks/blocks/{ip}` | block an address by hand: `{"ip", "minutes"?, "reason"?}` (default 60 minutes) / lift a block (Owner, Admin or Security on all projects) |
| `GET /api/cluster` / `POST /api/cluster/promote` | this gateway's fleet: site, role, stores and the other gateways / make this site the primary, with `{"site"}` naming this site (Owner; see [docs/DISASTER-RECOVERY.md](docs/DISASTER-RECOVERY.md)) |
| `POST /api/reload` | re-read the config file |
| `GET /api/secrets` / `POST /api/secrets/refresh` | where each `[secrets.env]` entry comes from, its version, last fetch and error (never values) / fetch them all now and apply any change (Owner) |
| `GET /api/me` | who you are, your roles and what you may do, overall and per project |
| `GET /api/users` / `PUT /api/users/{email}` / `DELETE` | list / add or change (`{"name"?, "role"?, "projects"?}`) / remove dashboard users |
| `GET /api/audit` | who changed what, newest first (Auditor, Security, Admin and Owner). Kept in memory (the last 2,000) and printed to stdout; set `[admin] audit_file = "/var/lib/dwarpal/audit.jsonl"` to also append each entry to a file (owner-only) that is read back at start, so history outlives a restart. Each entry has `seq`, `prev` and `hash` (see Tamper-evident history) |
| `GET /api/audit/verify` | checks the whole hash chain now: `report.status` is `intact`, `broken` or `unverified`, with the entry and line of the first problem, plus the latest `seq` and `head` hash and how the history is kept (Auditor or higher on all projects) |
| `GET /api/audit/export` | the whole history as written, one JSON object per line, for `dwarpal audit verify` (Auditor or higher on all projects) |
| `POST /api/logout` | end a sign-in session |

A call the caller's role doesn't allow gets `403` with the permission it
needs, and is written to the history.

```sh
curl -H "Authorization: Bearer $ADMIN_TOKEN" http://127.0.0.1:9901/api/stats
```

## Log shipping

Each `[[log_sink]]` gets every access log entry, the same JSON line the
stdout access log writes, whether `server.access_log` is on or off. It is
the gateway's answer to Kong's http-log, syslog, tcp-log and udp-log
plugins, on both engines. Query strings, keys and bodies are never in an
entry, so they never leave the gateway this way either.

```toml
# Batches POSTed to a collector (Vector, Fluent Bit, Logstash, Loki's
# push gateway, a hosted service).
[[log_sink]]
name = "collector"
kind = "http"
url = "https://logs.example.com/ingest"
header_files = { authorization = "secret:LOGS_TOKEN" }  # or a file path
headers = { x-tenant = "shop" }   # not for secrets
format = "ndjson"                 # default; or "json_array"
batch_max = 100                   # default: entries per request
flush_ms = 1000                   # default: longest an entry waits

# RFC 5424 syslog; octet-counted messages over TCP, one datagram over UDP.
[[log_sink]]
name = "syslog"
kind = "syslog"
address = "syslog.internal:514"
transport = "udp"                 # default; or "tcp"
facility = "local0"               # default

# One JSON line per entry, to a TCP or UDP listener.
[[log_sink]]
name = "orders-audit"
kind = "tcp"                      # or "udp"
address = "10.0.0.7:5170"
routes = ["orders"]               # default: every route, and no route
sample = 0.1                      # default 1: share of entries sent
```

- **Never in the way.** A request only puts its entry in the sink's queue
  (`queue_max`, default 10,000), without waiting; one background thread
  per sink sends from it. When the queue is full the entry is dropped and
  counted. A sink that is down, slow or refuses entries costs a request
  nothing.
- **Retries.** A failed send (no connection, a timeout, a 5xx, 408 or 429
  answer) is tried 3 more times, after 0.2, 0.4 and 0.8 s, then its
  entries are dropped and counted. Another 4xx answer drops them at once.
  Each try waits at most 5 s. A retried batch can arrive twice if the sink
  took it but its answer was lost.
- **HTTP.** `format = "ndjson"` sends one entry per line
  (`application/x-ndjson`); `"json_array"` sends one array
  (`application/json`). A batch goes when it has `batch_max` entries or
  its first entry has waited `flush_ms`. Each request is a new
  connection, over TLS for `https://`, checked against the system's
  trusted certificates.
- **Secrets stay out of the config.** `header_files` reads each header's
  value from a file, or from [`[secrets.env]`](docs/SECRETS.md) with
  `secret:NAME`, and reads it again when the config is reloaded or the
  secret rotates. `headers` are for values that are not secret.
- **Syslog.** Each message is `<PRI>1 TIMESTAMP HOST dwarpal PID access -
  ENTRY`: severity informational, the entry's own time, the host name,
  APP-NAME `dwarpal`, MSGID `access`, no structured data. Over TCP each
  message is octet-counted (RFC 6587); over UDP it is one datagram.
- **TCP and UDP.** One JSON line (ending in a newline) per entry; over TCP
  on one connection kept open and made again when it breaks.
- **Metrics.** With `[metrics]`, each sink has
  `dwarpal_log_sink_entries_sent_total`,
  `dwarpal_log_sink_entries_dropped_total` and
  `dwarpal_log_sink_send_errors_total` (every failed try), labelled
  `sink`. Failures are also logged, one warning a minute per sink at most.
- **Reload.** A reload keeps the queue and thread of every sink whose
  settings did not change (a new `routes` or `sample` included). A sink
  that changed or went away sends what it has queued once more, without
  retries, and its thread ends.
- **Checked at start.** An unknown `kind`, a bad `url` or `address`, a
  setting that belongs to another kind, a `sample` outside 0 to 1, a route
  that does not exist or a name used twice stops the gateway with a
  message that names the sink. At most 16 sinks. A route a sink's `routes`
  names can't be deleted until the sink stops naming it.
- **Config file only.** Sinks are set in the config file (and shared
  through a fleet like the rest of it); the admin API and dashboard neither
  show nor change them, so no dashboard role can send logs, or a header
  from `[secrets.env]`, somewhere new.

## Alerts

Alert rules watch the gateway's own counters and upstream health. Each rule
sends one email when it starts firing and one when it resolves.

```toml
[alerts.email]
smtp_host = "smtp.example.com"     # port 587 with STARTTLS by default
username = "alerts@example.com"
password_env = "SMTP_PASSWORD"     # the password itself stays out of this file
from = "Dwarpal <alerts@example.com>"
to = ["oncall@example.com"]

[[alerts.rule]]
name = "high-errors"
metric = "error_rate"              # percent of requests answered 5xx
above = 5
window_secs = 300

[[alerts.rule]]
name = "target-down"
metric = "unhealthy_targets"
above = 0
repeat_minutes = 60                # send again every hour while it lasts
```

| Metric | Value |
|---|---|
| `error_rate`, `client_error_rate` | percent of requests answered 5xx, or 4xx |
| `latency_p95_ms`, `latency_p99_ms` | latency percentile in milliseconds, estimated from buckets that end at 10 s |
| `requests_per_second` | average over the window; use `below` to catch traffic stopping |
| `rate_limited`, `auth_failed`, `upstream_errors` | number of such requests in the window |
| `unhealthy_targets` | upstream targets the health checks mark down now |

- Rules can be added and changed on the dashboard's Alerts tab. Email settings
  are read from the config file; reload it after a change, then use **Send a
  test email**. Changing the password variable itself needs a restart.
- Every alert is also a JSON line on stdout (`"kind":"alert"`) and, with
  `[metrics]`, the `dwarpal_alert_firing` gauge. Without `[alerts.email]`
  that is all that happens.
- An email that cannot be sent is tried 3 times over about a minute; the
  Alerts tab shows the server's error.
- A rate or latency rule with fewer than `min_requests` in its window has no
  data: it does not fire, and one that was firing resolves. Pair it with
  `unhealthy_targets` or `requests_per_second` to catch a full outage.
- Each gateway instance checks and sends for its own traffic. State is in
  memory: after a restart, a problem that is still there alerts again.

## Reliability targets

A reliability target (an SLO) says how good a route, a project or the
whole gateway must be: for example 99.9% of requests answered without a
5xx in under 300 ms, over the last 30 days. The 0.1% that may go wrong is
the **error budget**. The Reliability tab shows how much of it is left,
and the gateway emails you when it is being used up too fast, long before
it is gone.

```toml
[slo]
state_file = "/var/lib/dwarpal/slo.json"   # keeps budgets across restarts

[[slo.target]]
name = "checkout"
route = "orders"          # or project = "shop"; neither means every route
objective = 99.9          # percent of requests that must be good
latency_ms = 300          # slower than this is bad too; leave out for 5xx only
window_days = 30          # 7 to 90
```

A request is bad when it is answered 5xx or, with `latency_ms`, takes
longer than that (4xx answers are the client's doing and count as good).
Latency is counted exactly for each threshold, not read from histogram
buckets.

The **burn rate** is how fast the budget goes: at 1 it lasts exactly the
window, at 14.4 a 30-day budget is gone in about two days. Warnings follow
the multi-window, multi-burn-rate alerts of the
[Google SRE workbook](https://sre.google/workbook/alerting-on-slos/): each
needs a long and a short window both above the same rate, so it starts
within minutes and stops soon after the problem does.

| Warning | Fires when | Means |
|---|---|---|
| `fast_burn` | the last hour and 5 minutes both burn above 14.4, or the last 6 hours and 30 minutes above 6 | 2% (or 5%) of the budget gone that fast: look now |
| `slow_burn` | the last 3 days and 6 hours both burn above 1 | the budget won't last the window |
| `budget_exhausted` | less than nothing is left | the objective is missed over the window |

The rates are for a 30-day window; others are scaled so each still means
the same share of the budget. Each warning sends one email when it starts
and one when it ends, with the `[alerts.email]` settings (`email = false`
on a target only shows and logs it).

- Targets can be added and changed on the dashboard's Reliability tab.
  Editors can set targets on their own projects' routes.
- With `[metrics]`: `dwarpal_slo_objective_ratio`,
  `dwarpal_slo_error_budget_remaining_ratio`, `dwarpal_slo_burn_rate` (by
  `window`: 5m, 30m, 1h, 6h, 3d) and `dwarpal_slo_warning` (by `warning`).
  Every warning is also a JSON line on stdout (`"kind":"slo"`).
- `min_requests` (default 20) is the fewest requests the longer window
  needs before a warning fires, so a quiet route can't set one off with a
  single failure.
- Counts are kept per minute for the last 6 hours and per hour for the
  window, about 100 KB a target. Without `state_file` they are in memory
  and a restart starts every budget over; with it they are written every 5
  minutes and at shutdown. Until a whole window has been counted, the
  budget is the share of what has been seen so far.
- With `[cluster]`, the gateways of a site count together: after each
  check a gateway sends the site's store what it counted and reads back
  everyone's (one short Lua script per target, in the background, never on
  a request), so every gateway shows the same budget for the whole site
  and only the first gateway to see a warning emails it. When the store
  can't be reached each gateway goes on with what it last read plus its own
  traffic, keeps its counts (in `state_file` too) and sends them when the
  store is back; the Reliability tab says so. Without `[cluster]` each
  gateway counts its own traffic.
- A gRPC error an upstream sends as HTTP 200 with a `grpc-status` trailer
  counts as good. A gateway refusal counts by the HTTP status it stands
  for, as in the access log (an upstream failure is a 502 or 503: bad).

## Policies

Settings that apply to many routes at once. The global policy, `[policy]`,
applies to every route; each project can have its own, `[project.policy]`,
for its routes. Either can start from a template and change a few fields.

```toml
[policy]                          # every route
template = "standard"
deny_ips = ["198.51.100.0/24"]
[policy.attacks]
block_minutes = 45
ignore_ips = ["192.0.2.10"]       # your own scanner; global policy only

[[project]]
name = "billing"
[project.policy]                  # this project's routes
template = "strict"
[project.policy.attacks]
block = ["sql_injection", "brute_force"]

[[policy_template]]               # templates of your own
name = "partner"
description = "Partner integrations"
[policy_template.policy]
allow_ips = ["203.0.113.0/24"]
rate_limit = { requests_per_second = 50, burst = 100 }
```

A policy can set `rate_limit` (for routes without their own), `allow_ips`
(for routes without their own; `[]` allows any client), `deny_ips`, and under
`attacks`: `enabled`, `signatures`, `brute_force`, `scan`, `flood`,
`window_secs`, `block` (`off`, `high`, `medium` for medium and high, `all`,
or a list of kinds) and `block_minutes`.

| Built-in template | Sets |
|---|---|
| `open` | detection on, blocks nothing |
| `standard` | detection on, blocks high-severity attacks for 30 min, 100 requests a second per client |
| `strict` | blocks medium and high for 2 h, lower brute force, scan and flood thresholds, 20 requests a second |
| `internal` | allows only private and loopback addresses, detection on |

Each setting comes from the most specific place that sets it: the route,
then its project's policy and that policy's template, then the global policy
and its template, then the built-in default. Denied addresses add up, so a
project can refuse more clients but never fewer.

To make a global setting hold everywhere, list it in the global policy's
`enforce`: projects and routes then keep the global value whatever they
set. For example, on an internal gateway, so no route can be opened to the
internet:

```toml
[policy]
template = "internal"
enforce = ["allow_ips", "attacks.block"]
```

The names are `rate_limit`, `allow_ips`, `attacks.enabled`,
`attacks.signatures`, `attacks.brute_force`, `attacks.scan`,
`attacks.flood`, `attacks.window_secs`, `attacks.block` and
`attacks.block_minutes`. The dashboard's Policies
tab shows every setting in effect and where it came from, edits each policy
and applies or manages templates.

## Attack detection

When a policy turns `attacks` on, the gateway looks at every request on its
routes for signs of an attack and emails what it finds through
`[alerts.email]`. What is detected is set in the policies above;
`[alerts.attacks]` sets how often it emails.

```toml
[policy.attacks]                  # every setting below is optional
enabled = true
brute_force = 20                  # auth failures (401/403) from one client per window
scan = 50                         # 404s from one client per window
flood = 3000                      # requests from one client per window
window_secs = 60

[alerts.attacks]
email_every_secs = 300            # the first email goes at once, later ones are batched
repeat_minutes = 60               # report an attack that goes on again after an hour
```

An older config that put the detection settings in `[alerts.attacks]` still
loads: they move to the global policy, and detection stays on.

| Attack | Spotted by |
|---|---|
| SQL injection, command injection, path traversal, cross-site scripting | patterns in the decoded path and query (decoded twice, SQL comments and HTML entities undone) |
| Log4Shell | `${jndi:` and its disguises, also in `user-agent` and `referer` |
| Server-side request forgery | cloud metadata addresses and `file://`, `gopher://` and similar in the query |
| Probe for secret files | `.env`, `.git/`, keys, backups and dumps; admin pages such as `wp-login.php` when no route serves them |
| Attack tool | the `user-agent` of sqlmap, Nikto, Nuclei, masscan and about 30 more |
| Brute force, scanning, flood | per client counts over the window (an IPv6 client by its /64) |

- One email covers every new attack since the last: kind, client, routes, an
  example request, what the upstream answered and what to do. A request
  carrying an attack that the upstream answered with 2xx is flagged.
- Without `block`, detection only watches: requests are handled as they
  would be without it. Each new client and attack is also a JSON line on stdout
  (`"kind":"attack"`) and, with `[metrics]`, counted in
  `dwarpal_attack_requests_total`.
- The dashboard's Security tab lists the attacks of the last day and turns
  detection on, off or changes the global policy's settings.
- It catches the common attacks that show in a request's line and headers.
  It does not read bodies, and an attack that looks like normal traffic
  passes. Clients are told apart by the address that connects to the
  gateway, or the one read past `server.trusted_proxies`: list your load
  balancers there, or every client counts as the balancer.

### Blocking attackers

A policy can also block the client that made an attack, for a while:

```toml
[policy.attacks]
enabled = true
block = "high"                    # off (default), high, medium, all, or ["sql_injection", "brute_force"]
block_minutes = 60
```

- A blocked client gets `403` with `{"error":"blocked"}` and `retry-after`,
  on both engines, until the block runs out. The health check and ACME
  challenges still answer.
- Attack patterns (SQL injection and the like) block a client once it has
  sent 3 in a window, so one odd search or a mistyped link does not.
  Brute force, scanning and flood block when their thresholds are passed.
- A request a browser marks `sec-fetch-site: cross-site` was made by
  another site's page (an `<img>` or form), not by its user, so it is
  reported but never counted toward a block: otherwise any page could get
  its visitors blocked by linking to an attack. A tool can send that
  header too, so such a client is still reported, rate limited and can be
  blocked by hand.
- A project with its own policy blocks only on its own routes, so its
  thresholds never lock a client out of other projects. Attacks on a
  project that follows the global policy, on routes in no project, and
  blocks set by hand cover every route. Counts are per client and project,
  against that project's thresholds.
- Loopback, `server.trusted_proxies` and `ignore_ips` are never blocked, so
  a load balancer is never cut off. An IPv6 client is blocked by its /64.
- The Security tab lists blocked addresses, how many requests each had
  refused, and lifts a block or adds one by hand (`POST /api/attacks/blocks`
  with `{"ip", "minutes", "reason"}`, `DELETE /api/attacks/blocks/{ip}`).
  Each block is a `"kind":"attack_block"` line on stdout, the email says so,
  and `dwarpal_attack_blocked_clients` counts them.
- Blocks are kept in memory by each instance and end on restart.

## Many gateways, one config

With a `[cluster]` section, any number of gateways share one config through
a Redis (or Valkey) server per site. A change made on any of them is
checked, written to the store, and picked up by the others within
`sync_secs`; each keeps its own listen addresses and TLS files. The
**Gateways** tab of every dashboard shows the whole fleet, with the config
version each runs and its traffic. Idempotency keys are shared too.

A second site can follow as a **standby**: it copies every change, serves
traffic, refuses changes of its own, and is promoted to primary in one step
when the first site is lost (`dwarpal cluster promote`, or the Gateways
tab). An epoch number fences the old primary: when it comes back it steps
down by itself and follows. Configs in a store are signed with the fleet's
secret, so write access to Redis alone can't change the gateways. The full
guide, with a failover runbook, is
[docs/DISASTER-RECOVERY.md](docs/DISASTER-RECOVERY.md);
`tests/cluster/drill.sh` runs that runbook end to end.

## Kubernetes and service discovery

An upstream can take its targets from a registry instead of listing them:

```toml
[[upstream]]
name = "orders"
targets = []
[upstream.discovery]
kind = "kubernetes"      # or "consul", or "dns_srv"
service = "orders"
namespace = "shop"
port = "80"              # the Service port, by number or name
```

They are looked up again every `refresh_secs` (default 10); a lookup that
fails or finds nothing keeps the last good answer. With `[kubernetes]
gateway_class = "dwarpal"` the gateway also serves the **Gateway API**:
HTTPRoutes and GRPCRoutes attached to Gateways of that class become routes, made again
from the cluster on every change and never written to the config file. The
Helm chart sets it all up with `kubernetes.enabled=true` and
`kubernetes.gatewayClass=dwarpal`. The guide, with what maps to what, is
[docs/KUBERNETES.md](docs/KUBERNETES.md); `tests/kubernetes/gateway-api.sh`
runs it on a kind cluster in CI.

## Developer portal

A page where API users see the routes they may call, their docs, their
limits and their own usage. Access is by invite only: there is no sign-up
and no database.

1. Add a `[portal]` section, with docs per route under `[portal.docs]`:

   ```toml
   [portal]
   listen = "127.0.0.1:9902"
   public_url = "https://developers.example.com"
   gateway_url = "https://api.example.com"

   [portal.docs]
   orders = """
   GET /orders/{id} returns one order as JSON.
   """
   ```

2. Invite a user through the admin API, and send them the link:

   ```sh
   curl -H "Authorization: Bearer $ADMIN_TOKEN" -d '{"name":"carol","routes":["orders"]}' \
        http://127.0.0.1:9901/api/invites
   ```

3. The user opens the link. The portal turns the invite into an API key and
   shows it once; the invite then stops working. From then on the user signs
   in with the key.

How it stays safe:

- The invite token sits after `#` in the link, so browsers never send it to
  a server and it never shows in access logs. The config file holds only
  its SHA-256 hash, with an expiry, like keys.
- Using an invite removes it and adds the key in one config change, saved to
  the config file, so it works once and survives a restart.
- A user sees only the routes their key may call, plus open routes that have
  docs. Failed sign-ins and invite uses are throttled per client IP.
- Over plain HTTP the portal must be loopback, as for `[admin]`; add
  `[portal.tls]` to serve it on any address.
- Usage counts start again when the gateway restarts.

## LLM token limits

For routes in front of LLM APIs, `[llm]` limits tokens instead of requests
and picks the provider by the model a request names. Both engines apply it,
over HTTP/1.1, HTTP/2 and (core engine) HTTP/3.

```toml
[llm]
max_body_bytes = 1048576          # request bodies on LLM routes are read whole, up to this
max_buffered_bytes = 268435456    # memory all LLM requests in progress may hold for bodies (503 past it)

[[llm.route]]
route = "chat"                    # a [[route]] name
tokens_per_minute = 100000        # per key, or per client IP on an open route
max_tokens_per_request = 4000     # refuse requests asking for more output

[[llm.route.provider]]
upstream = "openai"               # an [[upstream]] name
models = ["gpt-*", "o*"]          # `*` matches any text; empty means any model
key_env = "OPENAI_API_KEY"        # the provider key comes from the environment

[[llm.route.provider]]
upstream = "provider-b"
models = ["model-b-*"]
key_env = "PROVIDER_B_API_KEY"
key_header = "x-api-key"          # default `authorization`, with `Bearer `
```

- A request reserves its estimate first: a quarter of the body's bytes for
  the prompt, plus the output it asks for (`max_tokens`,
  `max_completion_tokens` or `max_output_tokens`). Over budget, the answer is
  429 with `Retry-After`.
- When the answer ends, the reservation is replaced by the token counts the
  provider reported, read from the JSON body or the server-sent event
  stream (OpenAI-style and Messages-API-style formats). With no counts, the estimate
  stands. Failed answers cost nothing.
- A model no provider takes gets 400. When several providers take a
  model, the first one whose key variable is set and whose upstream has a
  healthy target gets the request, so a provider that is down falls back
  to the next; when none can, the answer is 503. Provider keys are never
  written in the config file.
- `redact = ["email", "card", "phone", "ipv4"]` takes personal data out of
  request bodies before they go to the provider: each match becomes
  `[email]`, `[card]`, `[phone]` or `[ip]`, in JSON string values only (keys
  and structure stay). Cards must pass the Luhn check. `redact_patterns`
  adds regular expressions of your own, replaced with `[redacted]`. This is
  a safety net, not a guarantee: data in an unusual shape can pass.
- Budgets live in memory per instance and survive config reloads.
- The request body is read whole and checked before anything goes
  upstream, then sent on with a `content-length`. A larger body gets 413.
  The Pingora engine reads at most 64 KiB here, whatever `max_body_bytes`
  says; the core engine reads up to `max_body_bytes`.
- The gateway drops the client's `accept-encoding` on these routes, so the
  answer comes back unencoded and its token counts can be read.
- A provider on another upstream gets its TLS name as the `host` header,
  its own key in place of the client's, and its own request signature
  when it has `sign_secret_file`.

### Spend budgets, prompt cache and prompt checks

```toml
[[llm.price]]                     # US dollars per million tokens; first match wins
model = "gpt-5*"
input = 1.25
output = 10.0
cached_input = 0.125              # prompt tokens the provider served from its own cache

[[llm.route]]
route = "chat"
budget = { key_per_day = 5, key_per_month = 50, route_per_month = 2000 }
cache = { ttl_secs = 300, max_entries = 1000, max_bytes = 67108864, shared = false }
guard = { deny = ["(?i)internal use only"], block = ["card"], injection = true }
```

- `tokens_per_minute` may be left out (no token limit) when a route limits
  money instead.
- **Budgets** are in US dollars per UTC calendar day and month, for each
  key (`key_per_day`, `key_per_month`; each client IP on an open route) and
  for the whole route (`route_per_day`, `route_per_month`). A request
  reserves its estimate's cost at the model's `[[llm.price]]`, and the real
  cost, from the token counts the provider reports, replaces it at the end.
  A request that would go past a budget gets 429 `budget_exceeded` with
  `Retry-After` set to when the day or month starts again. On a route with a
  budget, a model with no price gets 400 `unpriced_model`, so nothing is
  spent uncounted. Cached prompt tokens are charged at `cached_input`
  (OpenAI's `cached_tokens`, the Messages API's `cache_read_input_tokens`);
  cache writes at `input`. Spend lives in each gateway's memory: it survives
  config reloads but not a restart, and gateways don't share it yet.
- **The prompt cache** answers a request whose method, path and body (after
  redaction) are the same as an earlier one's, with that earlier answer and
  `x-dwarpal-cache: hit`, without going to the provider and without using
  tokens or budget. Only whole, unencoded 200 JSON answers are kept; streams
  (`"stream": true`) and errors never are. Answers are per key unless
  `shared = true`. A request with `cache-control: no-cache` skips the
  lookup; with `no-store` it is not kept either. The cache is in memory,
  per gateway, bounded by `max_entries` and `max_bytes`, oldest out first.
- **Prompt checks** (`guard`) run first, before redaction, on the text a
  person sent: chat messages other than `system` and `developer` ones,
  `prompt` and `input`, or the whole body when it isn't a chat request. A
  prompt is refused with 400 `prompt_blocked` when it matches a `deny`
  pattern, holds personal data of a `block` kind (`email`, `card`, `phone`,
  `ipv4`; refused instead of redacted), looks like a prompt injection
  (`injection = true`: "ignore previous instructions", "reveal your system
  prompt", "developer mode" and similar), or, when `allow` is set, matches
  none of its patterns. The refusal names the rule, never the text. These
  checks stop plain mistakes and the commonest attacks; they are not proof
  against a determined attacker.

## MCP gateway

`[mcp]` puts rules in front of MCP (Model Context Protocol) servers that use
the Streamable HTTP transport. Every JSON-RPC message or batch posted to an
MCP route is read whole (up to `llm.max_body_bytes`, 1 MiB by default; 64
KiB on the Pingora engine) and each `tools/call` in it is checked before
anything goes on. Auth, rate limits, IP rules and the rest of the route's
settings apply as on any route.

```toml
[[route]]
name = "tools"
path_prefix = "/mcp"
upstream = "mcp-server"
auth = "api_key"

[mcp]
[[mcp.route]]
route = "tools"
allow_tools = ["search_*", "read_*"]   # empty: every tool
deny_tools = ["*_delete", "run_shell"] # wins over everything else
keys = { reporting = ["search_*"] }    # a key's own, narrower list
calls_per_minute = 60                  # tool calls per key (per client IP on an open route)
```

- A refused call gets 403 with a JSON-RPC error (code -32003) for its id,
  so an MCP client shows the agent a clear error. A batch with any refused
  call is refused whole, with an error for each request in it.
- Past `calls_per_minute` the answer is 429 `tool_call_limit` with
  `Retry-After`.
- `initialize`, `tools/list`, notifications, answers to the server's own
  requests, and the `GET` event stream pass untouched. `tools/list` is not
  filtered, so a client may still see a tool it can't call.
- A body that isn't JSON-RPC gets 400. A route can't be both an LLM and an
  MCP route.

## WebAssembly plugins

`[[plugin]]` loads a `.wasm` module that can look at each request and
response head and change it: set or remove headers, rewrite the path, or
answer the request itself (a body of up to 64 KiB). Both engines run them,
over HTTP/1.1, HTTP/2 and (core engine) HTTP/3, after routing, auth and rate
limits.

```toml
[[plugin]]
name = "security-headers"
file = "plugins/security-headers.wasm"
routes = ["orders"]     # default: every route
fail_open = false       # default: a failing plugin answers 500
fuel = 10000000         # work allowed per call (at most 1000000000)
max_memory_mb = 16      # memory allowed per call
timeout_ms = 1000       # longest wait for one call; past it the call has failed
```

- Plugins import nothing, so they cannot reach files, the network or the
  clock. Each call runs in a fresh instance, so no state carries over
  between requests.
- A call that traps, runs out of fuel or memory, takes longer than
  `timeout_ms`, or returns an action that is not valid fails closed with 500
  unless `fail_open = true`.
- A call starts on the thread serving the connection, with a small slice
  of fuel (100,000 for all the route's plugins together, well under a
  millisecond). Most plugins end within it. One that needs more runs again
  from the start on the blocking thread pool, so a slow plugin holds
  only the request it is working on. Since a plugin sees nothing but its
  input, the second run gives the same answer.
- Plugins may not touch framing or connection headers (`content-length`,
  `transfer-encoding`, `host`, …), and a path they set must be a plain,
  canonical path.
- On a request, plugins run in config order and one that answers stops the
  rest; on a response they run in reverse order.
- A path a plugin sets replaces the request's path before the route's
  `strip_prefix`; the query stays.
- Plugins never see the gateway's API key header, and the headers the
  gateway writes itself (`x-consumer-name`, `x-consumer-auth`, `x-request-id`,
  `x-forwarded-*`, trace and signature headers, and on responses
  `ratelimit-*` and `alt-svc`) keep the gateway's values.
- Routes without plugins skip all of this.
- The ABI is described at the top of `src/plugins.rs`;
  [`examples/plugins/security-headers.wat`](examples/plugins/security-headers.wat)
  is a complete plugin.

## Body and query transforms

A route can change the query string and JSON body of each request on its
way to the upstream, and the JSON body of each answer on its way back,
without a plugin:

```toml
[[route]]
name = "orders"
path_prefix = "/api/orders"
upstream = "orders"
auth = "api_key"

[route.request_transform]
max_bytes = 262144                          # default 1 MiB, never more than max_body_bytes
query = { set = { "source" = "gateway" }, add = { "tag" = "$consumer" }, remove = ["debug"], rename = { "q" = "search" } }

[route.request_transform.json]
set = { "meta.caller" = "$consumer", "meta.tenant" = "$header.x-tenant" }
add = { "currency" = "EUR", "lang" = "$query.lang" }
remove = ["card.cvv", "items[0].secret"]
rename = { "old.path" = "new.path", '["a.b"]' = "ab" }

[route.response_transform]
max_bytes = 1048576                         # default 1 MiB, never more than max_body_bytes
json = { remove = ["internal", "owner.email"], rename = { "id" = "order_id" }, set = { "api" = { version = 2 } } }
```

- **Rules** run in the order remove, rename, set, add. `query.set`
  replaces every parameter of that name with one (or appends it);
  `query.add` appends even when one is there; `query.remove` drops every
  parameter of the name; `query.rename` keeps the value. Names are
  compared after percent-decoding, and values the gateway writes are
  percent-encoded. `json.set` replaces a field and makes missing objects
  on the way; `json.add` only fills a field that is absent; `json.remove`
  drops it (later array items move up); `json.rename` moves it, replacing
  what is at the new path. A path through a value that isn't an object
  or array (`"a.b"` when `a` is a string) is left alone, as is an array
  index past the end (one right at the end appends). Config refuses a
  rename into itself or its parent, two renames to one path, and chained
  renames; a rename onto a path that `set`, `add` or the body itself
  already has is allowed, and replaces that value.
- **Paths** use dots and simple array indexes: `a.b.c`, `items[0].secret`,
  `[2]` for the body's own array. A key with a dot, bracket or quote goes
  in brackets and quotes: `["a.b"]`, `x["y[0]"].z` (`\"` and `\\` inside).
  Values are any TOML (or JSON, through the admin API) value: a string,
  number, boolean, array or table.
- **Variables** in string values (inside arrays and tables too) are the
  ones `request_headers` takes, `$consumer`, `$client_ip`,
  `$request_id` and `$route`, plus `$header.<name>` and `$query.<name>`
  from the client's request; a missing one is empty. Response values can
  use them too. Only the header and query names the rules use are kept
  for each request.
- **Which bodies**: only a `content-type` of `application/json` or any
  `+json` type (case-insensitive, parameters allowed). Other bodies go as
  they are, and a route with no transform blocks never holds a body. A
  JSON request body is read whole, up to `max_bytes` (at most the route's
  `max_body_bytes`; on the Pingora engine also at most 64 KiB, which it
  can replay to the upstream), then sent with its new `content-length`
  and no chunking. Past the cap it gets 413; if it is not valid JSON, 400
  with `"error": "invalid_json"` and where it went wrong. A key repeated
  in one object counts as not valid: readers disagree about which copy
  counts, so a rule could otherwise strip or set the copy the upstream
  ignores. An answer is held only when it is JSON and uncompressed (no
  `content-encoding` other than `identity`), up to `max_bytes` (at most
  `max_body_bytes` too); one past it, or not valid JSON, goes on
  unchanged, never broken. Whether an answer is transformed depends only
  on the answer, never on load. A request body's parsed form (up to
  about 48 times the text, for an array of small numbers) counts against
  the gateway-wide 256 MiB budget that `sign_body` and idempotency bodies
  share; when it is full the request gets 503 with `retry-after: 1`. An
  answer is always transformed: its memory is bounded by `max_bytes`
  instead. On routes with a `response_transform` the
  gateway asks the upstream for an uncompressed answer (it drops
  `accept-encoding`); add `compress` to the route to compress for
  clients. A rewritten answer's strong ETag turns weak. The core engine
  sends it with its new `content-length`; Pingora sends it chunked to
  HTTP/1.1 clients.
- **Order with other features**: the request transform runs after
  sign-in, rate limits, the OpenAPI check, plugins and header rules, so
  what the OpenAPI spec checks is the client's body, and what the
  upstream gets (and `sign_body` signs) is the rewritten one. An
  idempotency key is matched on the client's own body and target, before
  the transform, so a rule that puts in `$request_id` doesn't make every
  retry look like a different request. The query transform runs after `rewrite`. The response
  transform runs before the response cache keeps an answer (it keeps the
  rewritten one), before the OpenAPI check of answers and before
  compression.
- **Not with** `grpc_web`, `grpc_json` or `redirect` routes, LLM or MCP
  routes, or (on the Pingora engine) a `response_transform` to an
  `http2` upstream; config validation says so. Keys are kept in their
  order and numbers exactly as written; the rewritten JSON is compact.
- **Metrics**, per route: `dwarpal_transform_applied_total{direction}`,
  `dwarpal_transform_skipped_total{direction,reason}` with `not_json`,
  `compressed` and `too_big` (answers passed on), and
  `dwarpal_transform_errors_total{direction,reason}` with `invalid_json`
  and, for requests refused, `too_big` (413) and `busy` (503).
- In the dashboard, the route form's **Query and JSON body transforms**
  fields take each block as JSON, the way `PUT /api/routes/<name>`
  does.

## OpenAPI

Give the gateway your API's OpenAPI spec and it can make the routes for
it and check every request against it, so a malformed request is refused
at the edge with a clear reason instead of reaching your service.

```toml
[[openapi]]
name = "petstore"
file = "specs/petstore.yaml"   # JSON or YAML, OpenAPI 3.0 or 3.1
# base_path = "/v1"            # default: the path of the spec's first servers URL
# max_body_bytes = 1048576     # largest body checked against a schema
# reject_unknown_query = true  # refuse query parameters the spec does not list

[[route]]
name = "petstore"
path_prefix = "/v1/pets"
upstream = "pets"
openapi = { spec = "petstore", mode = "enforce" }   # or "report"
# openapi = { spec = "petstore", mode = "enforce", responses = "report" }  # check answers too
```

- **Import.** `dwarpal openapi import petstore.yaml --upstream pets`
  prints the `[[openapi]]` entry and routes to paste into the config:
  one route for the whole API (`--layout single`, the default) or one
  per path (`--layout per-path`: exact for a fixed path, a prefix for a
  templated one, each taking only that path's methods). In the
  dashboard's **APIs** tab, choose the spec file, preview the routes and
  save: the spec is kept inside the config, so every gateway of a fleet
  has it, and importing it again replaces the routes the last import made.
- **What is checked.** The path and method must be an operation of the
  spec (404 `not_in_spec`, or 405 `method_not_in_spec` with `allow`), its
  path, query, header and cookie parameters must fit their schemas, and a
  JSON body must fit the request body schema (400 `invalid_request`, with
  up to five problems such as `body.name: must be at least 1 characters`).
  A body of another content type than the spec lists is 415. A fixed path
  wins over a templated one (`/pets/mine` over `/pets/{id}`).
- **Report mode** lets every request through and counts and keeps what
  did not fit, so a spec can be tried on real traffic before it is
  enforced. The APIs tab shows, per spec, what passed, was refused and was
  reported, with the latest requests that did not fit.
- **Answers.** With `responses = "report"` or `"enforce"` on the route's
  `openapi`, the upstream's answers are checked too: the status must be
  one the operation lists (exactly, as a range like `4XX`, or through
  `default`), required response headers must be there and fit their
  schemas, the content type must be one the spec lists, and a JSON body
  must fit its schema (a `writeOnly` property need not come back). In
  `enforce` mode an answer whose status, headers or content type do not
  fit is replaced by a 502 `response_not_in_spec` before anything reaches
  the client, and no other target is tried; the details go to the log and
  the APIs tab, not to the client. A body that does not fit is always
  only reported, because it streams to the client as it arrives. Bodies
  past `max_body_bytes` and compressed bodies are not read; an operation
  that lists no responses takes any. `dwarpal openapi import
  --responses report|enforce` and the import form's **Upstream answers**
  choice set it on imported routes. This catches a service drifting from
  its contract, such as a renamed field or an undocumented error status.
- The check runs after sign-in and rate limits, before plugins and
  shaping rewrites: it describes the API as clients call it. A body is
  read whole only when the operation has a JSON schema for it (at most
  `max_body_bytes`, and 64 KiB on the Pingora engine); `skip_body = true`
  on the route's `openapi` checks only the path, method and parameters.
- Schemas support `type` (3.0 `nullable`, 3.1 type lists), `enum`,
  `const`, number and length bounds, `pattern`, `format` (date-time,
  date, time, uuid, email, ipv4, ipv6, int32, int64), array and object
  keywords, `additionalProperties`, `patternProperties`, `allOf`,
  `anyOf`, `oneOf`, `not` and `$ref`s inside the spec. A spec whose
  `$ref`s point at other files must be bundled into one first (for
  example with `redocly bundle`); Swagger 2.0 must be converted to
  OpenAPI 3.

## gRPC

gRPC runs over HTTP/2 and puts its status in trailers, so the gateway needs
three things, all on both engines:

```toml
[server]
listen = "0.0.0.0:8080"
h2c = true            # gRPC clients without TLS (the HTTPS listener speaks HTTP/2 already)

[[upstream]]
name = "greeter"
targets = ["10.0.0.5:50051"]
http2 = true                       # h2c, or HTTP/2 by ALPN with tls = true
health_check_grpc_service = ""     # grpc.health.v1.Health/Check; "" = the whole server
read_timeout_secs = 300            # longest quiet gap on a stream

[[route]]
name = "greeter"
path_prefix = "/helloworld.Greeter/"   # or "/helloworld.Greeter/SayHello", one method
upstream = "greeter"
auth = "api_key"
rate_limit = { requests_per_second = 50, burst = 100 }
```

- Each worker keeps one HTTP/2 connection per target and sends calls on
  it as streams. Request bodies go up while answers come down, so
  bidirectional streaming works, and trailers (`grpc-status`,
  `grpc-message`, your own metadata) reach the client. `te: trailers` is
  sent to the upstream.
- Routing, keys (sent as metadata: `x-api-key`, `authorization`), JWT,
  mTLS, rate limits, IP rules, policies and attack detection work as for
  any request, by the method's path.
- When the gateway refuses a call itself it answers as gRPC does,
  "trailers-only": HTTP 200, `content-type: application/grpc`, and
  `grpc-status` with `grpc-message` in the head. 401 is `UNAUTHENTICATED`
  (16), 403 `PERMISSION_DENIED` (7), 404 and 405 `UNIMPLEMENTED` (12), 429
  and 413 `RESOURCE_EXHAUSTED` (8), 502 and 503 `UNAVAILABLE` (14), 504
  `DEADLINE_EXCEEDED` (4). The access log keeps the HTTP status the
  refusal stands for, and has `grpc_status` for every gRPC answer.
- `health_check_grpc_service` makes the health check the standard gRPC
  one; a target passes when it answers `SERVING`.
- An HTTP/1.1 client can still reach an `http2` upstream (the answer comes
  chunked, trailers included), but gRPC clients speak HTTP/2.
- Kubernetes `GRPCRoute`s become routes like HTTPRoutes do; see
  [docs/KUBERNETES.md](docs/KUBERNETES.md).

### gRPC-Web (browsers)

Browsers can't read HTTP/2 trailers, so they call gRPC services with
gRPC-Web (grpc-web, Connect's and Improbable's clients): the same
messages, over HTTP/1.1 or HTTP/2, with the trailers sent as one last
message in the body. `grpc_web = true` on a route turns such calls into
plain gRPC for its `http2` upstream and the answers back, so the service
needs no proxy of its own:

```toml
[[route]]
name = "greeter"
path_prefix = "/helloworld.Greeter/"
upstream = "greeter"
grpc_web = true
cors = { allow_origins = ["https://app.example.com"],
         allow_headers = ["content-type", "x-grpc-web", "x-user-agent", "grpc-timeout"],
         expose_headers = ["grpc-status", "grpc-message"] }
```

- Both flavours: `application/grpc-web` (binary) and
  `application/grpc-web-text` (base64 both ways, the request in one or
  several padded pieces), with `+proto` or any other message format. The
  answer comes back in the client's flavour.
- The route still takes plain gRPC calls, which pass as they are.
- The gateway's own refusals (a missing key, a rate limit) are
  trailers-only answers a gRPC-Web client reads, in its flavour.
- Server streaming works: messages go to the browser as they come.
- For a page on another origin, list gRPC-Web's headers in the route's
  `cors` as above.

### JSON to gRPC

`grpc_json` lets REST and JSON clients call gRPC methods. The gateway
reads the services from a descriptor set, turns the JSON request into the
method's message, makes the call over HTTP/2, and answers with the reply
as JSON. Build the descriptor set with `protoc` (or `buf build -o`),
imports included:

```sh
protoc -I. --include_imports --descriptor_set_out=greeter.pb greeter.proto
```

```toml
[[route]]
name = "greeter-json"
path_prefix = "/v1/"
upstream = "greeter"                 # http2 = true
grpc_json = { descriptors = "greeter.pb" }
```

```proto
service Greeter {
  rpc SayHello(HelloRequest) returns (HelloReply) {
    option (google.api.http) = {
      get: "/v1/hello/{name}"
      additional_bindings { post: "/v1/hello" body: "*" }
    };
  }
}
```

```sh
curl https://api.example.com/v1/hello/ana?lang=pt    # {"message":"Olá ana"}
```

- Every method answers at `POST /package.Service/Method` with its message
  as the JSON body, and at the paths its `google.api.http` options name:
  `get`, `put`, `post`, `delete`, `patch` and `custom` rules, path
  variables (`{name}`, `{name=shelves/*}`, `{path=**}`, nested fields as
  `{book.id}`), `:verb` suffixes, `body` (`"*"`, one field, or none),
  `response_body` and `additional_bindings`. The most specific template
  is tried first, against the path as the client sent it (`strip_prefix`
  and `rewrite` don't apply). Path variables, then query parameters (`?tags=a&tags=b`,
  `?note.stars=3`, for fields the body does not hold), fill the message.
- JSON follows proto3's JSON mapping: field names in lowerCamelCase (the
  proto names are taken too), 64-bit integers as strings, enums by name.
  `emit_defaults = true` also writes fields at their defaults;
  `proto_names = true` writes `display_name` instead of `displayName`.
- A server-streaming method's replies come back as one JSON array, once
  the stream ends. Client-streaming methods can't be called with JSON
  (501).
- A gRPC error becomes its HTTP status (`NOT_FOUND` 404, `INVALID_ARGUMENT`
  400, `PERMISSION_DENIED` 403, `UNAUTHENTICATED` 401, `RESOURCE_EXHAUSTED`
  429, `UNAVAILABLE` 503, `DEADLINE_EXCEEDED` 504, ...) with
  `{"code": 5, "message": "..."}`. A path no method answers is 404, another
  method on a known path 405 with `allow`, a body that doesn't fit the
  message 400.
- The client's headers go to the service as metadata, with what the
  gateway adds to every request (`x-request-id`, the consumer header,
  `x-forwarded-for`, trace context); the service's response metadata comes
  back as headers, its trailers as `grpc-trailer-<name>`. Gzip-compressed
  answers are read.
- The gateway makes the call itself and answers once the whole reply is
  in, so the HTTP status always matches the gRPC status. Sign-in, rate
  limits, IP rules, policies, OpenAPI checks and CORS apply as on any
  route; plugins' response hooks, the response cache, idempotency keys and
  mirroring don't (the last three are refused in config). The whole call
  must finish within the upstream's `read_timeout_secs`.
- `descriptors_base64` holds the descriptor set in the config itself, so
  every gateway of a fleet has it. `services = ["pkg.Greeter"]` limits the
  route to some of the set's services.

## Configuration

Config is TOML. A full example is in [`examples/gateway.toml`](examples/gateway.toml).

| Section | Key | Meaning |
|---|---|---|
| `[server]` | `listen` | `ip:port` to listen on |
| | `threads` | proxy worker threads (optional) |
| | `health_path` | path the gateway answers itself (default `/__dwarpal/health`) |
| | `api_key_header` | header that carries the key (default `x-api-key`) |
| | `consumer_header` | header set for the upstream (default `x-consumer-name`). Beside it the gateway sets `x-consumer-auth` to `api_key`, `jwt:<issuer>`, `mtls`, `basic`, `hmac`, `oauth:<endpoint>` or `ext:<service>`, because an API key, a token's subject, a client certificate, a Basic user, an HMAC credential and an ext_auth consumer can share a name: an upstream that authorizes by consumer should check both |
| | `trusted_proxies` | load balancers or proxies in front of the gateway, as addresses or CIDR blocks. For a connection from one of them, the client's address (for rate limits, `ip_rate_limit` and `allow_ips`/`deny_ips`) is the rightmost `X-Forwarded-For` entry that is not itself listed. Empty (default): the connection's peer |
| | `grace_period_secs` | after SIGTERM, seconds to keep accepting connections while a load balancer drains (default `0`) |
| | `shutdown_timeout_secs` | then, seconds in-flight requests get to finish (default `5`) |
| | `access_log` | one JSON log line per request on stdout (default `true`) |
| | `engine` | `"core"` (default) or `"pingora"` |
| | `work_stealing` | let idle threads take queued work from busy ones (default `true`); see [bench](bench/README.md) before turning it off |
| | `h2c` | also accept cleartext HTTP/2 (prior knowledge) on `listen`, as gRPC clients without TLS speak it (default `false`; read at start) |
| `[server.tls]` | `listen`, `cert_file`, `key_file` | HTTPS listener (optional): `ip:port`, and PEM files for the certificate chain and private key, reloaded when they change; the plain `listen` keeps serving HTTP |
| | `http2` | offer HTTP/2 on the HTTPS listener as well as HTTP/1.1 (default `true`) |
| | `http3` | also serve HTTP/3 over QUIC on the same address, over UDP, and announce it with `alt-svc` (default `false`; core engine only) |
| | `key_exchange` | TLS key exchanges offered to clients, from `"x25519"`, `"p256"` and `"p384"` (default `["x25519", "p256"]`, which every current browser and HTTP library speaks). With `"p384"` listed, the TLS library picks it for any client that lists it too, at about five times the CPU per new connection: add it only for clients that need it. The admin, portal and metrics HTTPS listeners use the same list, and on the Pingora engine so does TLS to upstreams |
| `[server.tls.acme]` | `domains`, `cache_dir`, `terms_agreed` | get the certificate over ACME instead of from files: the names on it, a private folder for the keys, and `true` once you accept the certificate authority's terms |
| | `contact`, `directory`, `ca_file` | email addresses for the account, the ACME directory URL (default Let's Encrypt), and extra roots to trust for a private certificate authority |
| | `challenge` | `"http-01"` (default: the plain listener on port 80), `"tls-alpn-01"` (the HTTPS listener on port 443; core engine) or `"dns-01"` (a TXT record; the only one that gets `*.example.com` wildcards) |
| `[server.tls.acme.dns]` | `provider` | for `dns-01`: `"cloudflare"`, `"route53"`, `"digitalocean"` or `"command"` |
| | `api_token_file` | `cloudflare` and `digitalocean`: a file holding an API token with DNS edit rights on the zone |
| | `hosted_zone_id` | `route53`: the hosted zone to use (default: the public zone that holds the name). Credentials come from `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and, for temporary ones, `AWS_SESSION_TOKEN`; they need `route53:ListHostedZonesByName`, `route53:ListResourceRecordSets`, `route53:ChangeResourceRecordSets` and `route53:GetChange` |
| | `command` | `command`: a program and its arguments, run with `add` or `remove`, the record name and its value; it must exit 0 |
| | `propagation_secs` | seconds to wait after adding the records before the certificate authority looks (default `30`) |
| `[admin]` | `listen`, `token_sha256` | admin API and dashboard (optional); `listen` must be loopback unless `[admin.tls]` is set |
| | `allow_remote` | allow a non-loopback admin address over plain HTTP (default `false`) |
| | `audit_file` | append the change history to this file (owner-only), read back at start |
| | `audit_key_env` | environment variable with a secret of 32 bytes or more; the history's hashes become HMACs with it (see Tamper-evident history) |
| `[[admin.user]]` | `email`, `name`, `role`, `projects`, `token_sha256` | people who may use the dashboard, with a role on all projects and/or per project (see Users, roles and sign-in) |
| `[admin.sso]` | `label`, `issuer`, `client_id`, `client_secret_file`, `redirect_url`, `allowed_domains`, `trust_unverified_email` | sign-in through an OpenID Connect provider such as Google |
| `[admin.tls]` | `cert_file`, `key_file` | serve the admin API and dashboard over HTTPS with these PEM files, reloaded when they change |
| | `server_certificate` | `true` to use `[server.tls]`'s certificate (files or ACME) instead |
| `[llm]` | `max_body_bytes` | LLM limits (optional): the largest request body read on an LLM route (default 1 MiB) |
| `[[llm.route]]` | `route`, `tokens_per_minute`, `max_tokens_per_request` | token budget per key (or client IP) on one route (left out: none), and the most output tokens one request may ask for |
| `[[llm.route.provider]]` | `upstream`, `models`, `key_env`, `key_header`, `key_prefix` | send matching models to this upstream, signed in with the key from this environment variable |
| `[[llm.route]]` | `budget`, `cache`, `guard` | spend limits in dollars per day and month, the prompt cache, and prompt checks (see [Spend budgets, prompt cache and prompt checks](#spend-budgets-prompt-cache-and-prompt-checks)) |
| `[[llm.price]]` | `model`, `input`, `output`, `cached_input` | what a model costs, in US dollars per million tokens |
| `[[mcp.route]]` | `route`, `allow_tools`, `deny_tools`, `keys`, `calls_per_minute` | tool rules and call limits for a route in front of an MCP server |
| `[[plugin]]` | `name`, `file`, `routes` | a WebAssembly plugin, run on these routes (default: all) |
| | `fail_open`, `fuel`, `max_memory_mb`, `timeout_ms` | what to do when it fails (default: answer 500), and its work, memory and time limits per call (default 10,000,000, 16 MiB and 1000 ms). A call starts on the serving thread with a small slice of fuel; one that needs more runs again on the blocking thread pool, so a slow plugin holds only its own request (see [WebAssembly plugins](#webassembly-plugins)) |
| `[portal]` | `listen` | developer portal (optional); `listen` must be loopback unless `[portal.tls]` is set |
| | `public_url`, `gateway_url`, `title` | the portal's own address (for invite links), the gateway's address (for examples), the page title |
| | `allow_remote` | allow a non-loopback portal address over plain HTTP (default `false`) |
| `[portal.tls]` | `cert_file`, `key_file`, `server_certificate` | serve the portal over HTTPS, as for `[admin.tls]` |
| `[portal.docs]` | route name = text | docs shown to users for each route, as plain text |
| `[[portal.invite]]` | `name`, `token_sha256`, `expires`, `routes`, `rate_limit` | open invites, written by the admin API; each becomes an `[[api_key]]` when used |
| `[metrics]` | `listen` | address for `GET /metrics` in Prometheus's text format (optional, no token); must be loopback |
| | `allow_remote` | allow a non-loopback metrics address, for a private network (default `false`) |
| `[metrics.tls]` | `cert_file`, `key_file`, `server_certificate` | serve metrics over HTTPS, as for `[admin.tls]`; it adds no token, so a non-loopback address still needs `allow_remote` |
| `[rate_limit_store]` | `redis` | `host:port` of a Redis (or Valkey) server: gateway instances add up what each spent, so a rate limit holds across all of them. Decisions stay local; counts are exchanged every `sync_ms` (default `100`), so a burst can reach about one `burst` per instance. Plain TCP: keep it on a private network. Changing it needs a restart |
| | `password_env`, `key_prefix` | environment variable with the server's password, sent with AUTH (optional), and the start of every key written (default `dwarpal:rl:`) |
| `[cluster]` | `site`, `store`, `secret_env` | run this gateway as one of a fleet: the site's name, `host:port` of its Redis or Valkey server, and the environment variable holding the fleet's secret (32 bytes or more, the same on every gateway). See [docs/DISASTER-RECOVERY.md](docs/DISASTER-RECOVERY.md) |
| | `peer_store`, `role` | the other site's store, and `"primary"` (default) or `"standby"`, which counts only while the site's store is empty |
| | `node`, `admin_url`, `sync_secs` | this gateway's name (default: host name), its dashboard's address for the fleet view, and seconds between syncs, 1 to 60 (default `2`) |
| | `password_env`, `peer_password_env`, `key_prefix` | the stores' passwords, sent with AUTH (optional), and the start of every key written (default `dwarpal:cluster:`) |
| `[kubernetes]` | `gateway_class`, `controller_name`, `sync_secs` | serve the Gateway API for this GatewayClass (empty: off), whose `controllerName` must be `controller_name` (default `dwarpal.dev/gateway-controller`), reading the cluster every `sync_secs`, 1 to 300 (default `5`). See [docs/KUBERNETES.md](docs/KUBERNETES.md) |
| | `api_url`, `token_file`, `ca_file`, `namespace`, `write_status` | where the API is and how to sign in (default: the pod's service account), the namespace discovery looks in when an upstream names none (default: the pod's own), and whether to write `status` on Gateway API objects (default `true`) |
| `[alerts]` | `check_interval_secs` | seconds between checks of the alert rules, 5 to 300 (default `15`) |
| `[alerts.email]` | `smtp_host`, `smtp_port`, `security` | the SMTP server, its port (default `587`), and `"starttls"` (default), `"tls"` (usually port 465) or `"none"` (loopback only) |
| | `username`, `password_env` | sign in with this name and the password in this environment variable (optional) |
| | `from`, `to` | the sender, and a list of 1 to 50 addresses that get every alert |
| | `subject_prefix`, `timeout_secs` | start of every subject (default `[dwarpal]`), and longest wait for the server at each step (default `10`) |
| `[[alerts.rule]]` | `name`, `metric`, `above` or `below` | what to watch and when it fires; see [Alerts](#alerts) for the metrics |
| | `route`, `upstream` | only this route (or, for `unhealthy_targets`, this upstream); empty means all |
| | `window_secs`, `min_requests` | span the value is taken over, 30 to 3600 (default `300`), and for rates and latency the fewest requests to judge (default `20`) |
| | `repeat_minutes` | send again this often while it fires (default `0`, never) |
| `[tracing]` | `endpoint` | OTLP/HTTP traces URL of a collector, for example `http://127.0.0.1:4318/v1/traces` (optional) |
| | `service_name`, `sample_ratio` | `service.name` on every span (default `dwarpal`), and the share of new traces to record, 0 to 1 (default `1`; a caller's `traceparent` decides for its own trace) |
| | `headers` | extra headers to the collector, such as an API key |
| `[[log_sink]]` | `name`, `kind` | a place every access log entry is also sent to: `"http"`, `"syslog"`, `"tcp"` or `"udp"` (see [Log shipping](#log-shipping)) |
| | `url`, `headers`, `header_files` | `http`: where batches are POSTed, extra headers, and headers whose value comes from a file or `secret:NAME` |
| | `format`, `batch_max`, `flush_ms` | `http`: `"ndjson"` (default) or `"json_array"`, entries per request (default `100`), and longest an entry waits, in ms (default `1000`) |
| | `address`, `transport`, `facility` | `syslog`, `tcp`, `udp`: `host:port`; `syslog` only: `"udp"` (default) or `"tcp"`, and the facility (default `local0`) |
| | `routes`, `sample`, `queue_max` | routes shipped (empty = all), share of entries sent, 0 to 1 (default `1`), and entries queued at most before new ones are dropped (default `10000`) |
| `[server.tls.client_auth]` | `ca_file`, `required` | ask HTTPS clients for a certificate signed by these CAs; `required = true` refuses the handshake without one (default `false`: only `mtls` routes need one) |
| `[[upstream]]` | `name`, `targets` | a pool of `host:port` targets |
| | `weights` | each target's share of the traffic, in the order of `targets`, 1 to 1000 (default: all the same) |
| | `balance` | how a target is picked: `"round_robin"` (default, by weight), `"least_connections"` (fewest requests in flight for the weight) or `"hash"` (the same key always reaches the same target while it is healthy) |
| | `circuit_breaker` | `{ failures = 5, open_secs = 30, failure_statuses = [502, 503, 504], max_open_percent = 50 }` (these are the defaults of each field): after `failures` failed requests in a row (connection errors, timeouts, those statuses) a target gets no requests for `open_secs`. Back, one more failure takes it out again, for longer each time (up to 10 × `open_secs`); a success clears it. At most `max_open_percent` of the targets are out at once, and an open target is still used when no other is left. Off when absent |
| | `hash_on` | for `balance = "hash"`: `"client_ip"` (default, read past `trusted_proxies`), `"path"`, `"consumer"`, `"header:<name>"` or `"cookie:<name>"`; a request without the header or cookie goes round robin |
| | `sign_secret_file` | sign every request to this upstream with the secret in this file (32 bytes or more) |
| | `sign_body`, `sign_body_max_bytes` | also sign the body: each request body is read whole (up to `sign_body_max_bytes`, default 1 MiB, 413 past it), sent with `content-digest`, and signed as `v2` alongside `v1` |
| | `tls`, `sni` | connect to targets over TLS |
| | `http2` | speak HTTP/2 to the targets: by ALPN over TLS, cleartext (h2c) otherwise, with calls sharing connections as streams and trailers passed on; gRPC services need it (default `false`) |
| | `health_check_interval_secs` | seconds between health checks, `0` turns them off (default `5`); a check opens a TCP connection unless `health_check_path` is set |
| | `dns_refresh_secs` | seconds between new lookups of target host names, so a backend that moves address is followed (default `30`, `0` looks up only when the upstream changes); IP targets are never looked up |
| `[upstream.discovery]` | `kind`, `service` | more targets from a registry, with `targets` allowed empty: `"kubernetes"` (the ready endpoints of a Service), `"consul"` (instances passing their checks) or `"dns_srv"` (SRV records, lowest priority, by weight); `service` is the Service, the Consul service or the SRV name |
| | `namespace`, `port` | `kubernetes`: the Service's namespace (default `[kubernetes] namespace`), and its port by number or name (default: its only port) |
| | `address`, `tag`, `datacenter`, `token_env` | `consul`: the agent (default `http://127.0.0.1:8500`), a tag the instances must have, the datacenter, and the environment variable holding an ACL token |
| | `refresh_secs` | seconds between lookups, 1 to 3600 (default `10`); a failed or empty lookup keeps the last good answer |
| | `health_check_path`, `health_check_host` | make the check an HTTP GET to this path (over TLS with `tls`), passing on any 2xx or 3xx; the Host header defaults to `sni` or the first target's host |
| | `health_check_grpc_service` | with `http2`: make the check a call to `grpc.health.v1.Health/Check` for this service (`""`: the whole server), passing on `SERVING`; not with `health_check_path` |
| | `health_check_timeout_ms`, `health_check_failures`, `health_check_successes` | longest wait for one check (default `1000`), and checks in a row that must fail to take a target out and pass to put it back (default `1` each, at most `10`) |
| | `connect_timeout_ms`, `read_timeout_secs` | longest wait to connect to a target (default `5000`), and for the response head and between reads of the body (default `60`); a timeout answers `504` |
| | `retries` | other targets to try when one fails (default `1`, at most `5`): always when a target can't be connected to, and for GET, HEAD and OPTIONS with no body when a target fails before answering |
| `[[route]]` | `name`, `path_prefix`, `upstream` | what to match and where it goes |
| | `host`, `methods` | optional extra match rules |
| | `path_exact` | match the path exactly instead of as a prefix (default `false`) |
| | `strip_prefix` | remove `path_prefix` before forwarding |
| | `auth` | `"none"` (default), `"api_key"`, `"jwt"`, `"mtls"`, `"basic"`, `"ext"`, `"oauth"` or `"hmac"`. On `jwt`, `basic`, `oauth` and `hmac` routes a request with more than one `Authorization` header gets `400`: the gateway checks one, and an upstream reading the other would act on a credential nobody checked |
| | `allow_groups`, `deny_groups` | consumer groups let in or kept out with `403`, after sign-in: a consumer in any `deny_groups` group is refused first, and a non-empty `allow_groups` admits only consumers in one of its groups. Not with `auth = "none"` or `"ext"` (an ext_auth service names no groups), nor with `"oauth"` unless the endpoint has a `groups_claim`. See [Consumer groups](#consumer-groups) |
| | `realm` | with `auth = "basic"` or `"hmac"`: the realm of the `WWW-Authenticate` challenge (default: the route's name) |
| | `forward_credentials` | with `auth = "basic"` or `"hmac"`: pass the client's `Authorization` header on to the upstream and plugins (default `false`: removed, so the upstream never sees the password or signature) |
| | `hmac_validate_body` | with `auth = "hmac"`: the signature must cover `digest: SHA-256=<base64>` and the body (read whole, up to `max_body_bytes`, default 1 MiB; 64 KiB on Pingora) must match it (default `false`). Not on LLM or MCP routes |
| | `clock_skew_secs` | with `auth = "hmac"`: seconds a signed `date` may be off, either way, 1 to 3600 (default `[hmac_auth]`'s, or `300`) |
| | `terminate` | `{ status = 503, body = "...", content_type = "text/plain", retry_after_secs = 60, allow_ips = ["10.0.0.0/8"], allow_header = { name = "x-maintenance-bypass", value_file = "secret:BYPASS" } }` (all optional): answer every request without calling the upstream, except clients in `allow_ips` and requests whose `allow_header` holds the secret from `value_file` (32 bytes or more; never inline). See [Maintenance mode](#maintenance-mode) |
| | `bots` | `{ deny = ["(?i)badbot"], allow = ["^PartnerBot/"], block_known = false, deny_empty = false }`: refuse user agents with `403` before sign-in; `allow` is checked first. See [Bot blocking](#bot-blocking) |
| | `canary` | `{ upstream = "api-v2", percent = 10, header = "x-canary", sticky_on = "cookie:sid" }`: `percent` of requests (0 to 100, exactly that many of each hundred) go to `upstream` instead of the route's. `header` (optional) lets a request choose: `1`, `true`, `yes`, `always` for the canary, `0`, `false`, `no`, `never` for the main upstream. `sticky_on` (optional, the same keys as `hash_on`) keeps each client on one side. A canary with no healthy target gets nothing. Not on LLM routes |
| | `idempotency` | `{ header = "idempotency-key", methods = ["POST", "PATCH"], ttl_secs = 86400, required = false, max_body_bytes = 1048576 }` (these are the defaults): a request of these methods with the header is kept by its key, per route and consumer (or client address without sign-in), for `ttl_secs`. A retry of the same request (method, path, query and body) gets the first answer with `idempotent-replayed: true` and never reaches the upstream; the same key for another request gets 422; while the first is still running, 409. A first request that reached the upstream and then failed leaves its outcome unknown: retries get 409, since sending it again could carry it out twice; one that never reached a target frees the key. `required = true` refuses requests without a key (400). Bodies past `max_body_bytes` get 413; answers past it are passed on but not kept. `max_keys_per_caller` (default 10,000) caps the keys one consumer (or client address) holds on the route at once: past it a new key gets 429, so one caller can't fill the store. A key is never dropped before `ttl_secs`: when the gateway holds its most (1,000,000 keys, 256 MiB of answers) new keys get 503 until old ones expire, and an answer with no room left is not kept (its key's outcome is unknown). An upstream 429 or 503 frees the key, as the request was not carried out. Keys live in each gateway's memory, and with `[cluster]` also in the site's store, so every gateway of the site sees them and the per-caller quota counts across all of them. Not on LLM or MCP routes |
| | `cache` | `{ ttl_secs = 60, statuses = [200, 203, 204, 300, 301, 308, 404, 410], key_headers = [], ignore_query = false, shared = false, respect_cache_control = true, max_body_bytes = 1048576, stale_if_error_secs = 0 }` (these are the defaults): `GET` answers with a listed status are kept in the gateway's memory and sent again with `x-cache: HIT` and `age`; the upstream's answer goes out with `x-cache: MISS`. The key is route, host, path and query (path alone with `ignore_query`), the `key_headers` values, and the signed-in consumer (unless `shared`). An answer is kept for its `s-maxage` or `max-age` less `Age`, or `ttl_secs` when it gives neither; one with `no-store`, `private`, `no-cache`, `Set-Cookie` or `Vary: *` is not kept (`respect_cache_control = false` keeps any listed status for `ttl_secs`, still never one with `Set-Cookie`). `Vary` keeps one answer per set of values; an answer the upstream compressed always varies by `accept-encoding`. A request with a cookie or an `Authorization` header the gateway didn't check goes upstream, unless that header is in `key_headers`. On an `auth = "ext"` route whose service named no consumer, every request goes upstream (unless `shared`); `auth = "oauth"` routes always have a consumer. A client's own `Cache-Control: no-cache` is not obeyed, so no client can send every request through; empty the cache with `POST /api/cache/purge`. With `stale_if_error_secs`, an expired answer is kept that much longer and sent with `x-cache: STALE` when the upstream can't be reached, has no healthy target or answers 5xx. Answers larger than `max_body_bytes` are passed on, not kept. On a route that compresses, kept answers are compressed for each client. Each gateway keeps its cache in its own memory, `[cache] max_bytes` in all (default 256 MiB), least recently used dropped first. With `[cluster]` the gateways of a site share it: an answer one gateway keeps (body up to 1 MiB) is copied, in the background and signed with the fleet's secret, through the site's store to the others, so it is a hit on every gateway within about a second, and a purge on one empties all. A request never waits for the store; when it is down each gateway caches on its own. `[cache] fleet = false` turns sharing off. Not on LLM or redirect routes |
| | `mirror` | `{ upstream = "shadow", percent = 100 }`: a copy of `percent` of requests (1 to 100) goes to `upstream` on its own connection, with `x-dwarpal-mirror: 1`, and its answer is dropped. Copies never delay the real request; past 256 copies in flight, requests are not copied. Only GET, HEAD and OPTIONS without a body are copied, so a write is never carried out twice; the copy has no `x-dwarpal-signature`, and a TLS mirror gets its own name as `host`. Not on LLM routes |
| | `jwt_issuers` | with `auth = "jwt"`, the issuers accepted (empty = all) |
| | `ext_auth` | with `auth = "ext"`, the `[[ext_auth]]` service that decides (required) |
| | `oauth_introspection` | with `auth = "oauth"`, the `[[oauth_introspection]]` endpoint that checks the bearer token (required) |
| | `rate_limit` | `{ requests_per_second, burst }`, for each consumer, or each client address on a route without auth (IPv6 counted by /64) |
| | `ip_rate_limit` | a limit for each client address, checked before the API key, token, certificate or password, so failed sign-ins count too |
| | `total_rate_limit` | one limit for the whole route, shared by every caller, on top of each caller's own; a caller it refuses keeps its own token |
| | `allow_ips`, `deny_ips` | client addresses or CIDR blocks (`10.0.0.0/8`, `2001:db8::/32`) let in or kept out with `403`; a client in `deny_ips` is refused first, and a non-empty `allow_ips` admits only its clients. The address is the connection's peer, or read past `server.trusted_proxies` |
| | `project` | the project (module) the route belongs to, one of the `[[project]]` names; empty means none |
| | `grpc_web` | turn gRPC-Web calls (browsers; binary and `-text`) into gRPC for the route's upstream, which must have `http2 = true`, and the answers back; plain gRPC calls pass as they are (default `false`). See [gRPC-Web](#grpc-web-browsers) |
| | `grpc_json` | `{ descriptors = "api.pb" }` or `{ descriptors_base64 = "..." }`, with `services = []` (all), `max_body_bytes = 1048576`, `max_response_bytes = 16777216`, `emit_defaults = false`, `proto_names = false`: answer JSON calls by calling the gRPC methods of a descriptor set, at `POST /pkg.Service/Method` and at the paths of their `google.api.http` rules. The upstream must have `http2 = true`; not with `cache`, `idempotency` or `mirror`. See [JSON to gRPC](#json-to-grpc) |
| | `cors` | browser cross-origin access: `allow_origins` (exact, `https://*.example.com`, or `"*"` without credentials), `allow_methods`, `allow_headers`, `expose_headers`, `allow_credentials`, `max_age_secs` (default `600`). Preflights are answered by the gateway before any sign-in, and the gateway's own errors (401, 429) carry the CORS headers so a browser's script can read them. The upstream's own `access-control-*` headers are replaced |
| | `request_headers`, `response_headers` | `set = { name = "value" }`, `remove = [..]`, `rename = { old = "new" }`. Request values may use `$consumer`, `$client_ip`, `$request_id` and `$route`. Headers the gateway writes itself (the key, consumer, request id, forwarding, framing and `host`) can't be changed. A plugin on the same route runs after and wins |
| | `rewrite` | `{ from = "regex", to = "/path/$1" }`: rewrites the path sent upstream (after `strip_prefix`); the query stays. A path that doesn't match goes as it is, and a result the router would refuse (such as `//`) gets 400 |
| | `redirect` | `{ to = "https://new.example.com$rest", status = 308 }`: answer every request with a redirect. `$host`, `$path` and `$rest` (the path after `path_prefix`) are filled in and the query is kept. Status 301, 302, 303, 307 or 308 (default) |
| | `https_only` | redirect plain HTTP requests to the same URL over HTTPS with 308, which keeps the method and body |
| | `compress` | `{ min_bytes = 1024, types = [] }`: compress answers for clients that accept it, brotli or gzip on the core engine (gzip on Pingora). Only uncompressed bodies of the listed types (default text, JSON, JavaScript, XML, SVG, `+json`, `+xml`) at least `min_bytes` long, never a `206`, a `no-transform` answer or an HTTP/1.0 client. The body goes chunked, `vary: accept-encoding` is added and a strong ETag turns weak. Each piece is flushed, so streamed answers still stream |
| | `max_body_bytes` | largest request body the route takes; past it, 413. A chunked body is counted before any of it goes upstream (the core engine reads it whole, up to the limit) |
| | `request_transform` | `{ query = { set, add, remove, rename }, json = { set, add, remove, rename }, max_bytes = 1048576 }`: query parameters and JSON body fields changed on the way to the upstream, in the order remove, rename, set, add. JSON paths like `a.b`, `items[0].id`, `["a.b"]`; string values take `$consumer`, `$client_ip`, `$request_id`, `$route`, `$header.<name>`, `$query.<name>`. Only `application/json` and `+json` bodies, held whole up to `max_bytes` (at most `max_body_bytes`; 64 KiB on Pingora): past it 413, invalid JSON (a repeated key included) 400. Idempotency keys match the client's body, before the transform. Not on gRPC, redirect, LLM or MCP routes. See [Body and query transforms](#body-and-query-transforms) |
| | `response_transform` | `{ json = { set, add, remove, rename }, max_bytes = 1048576 }`: JSON fields changed in answers, before the cache keeps them and before compression. Only uncompressed JSON answers up to `max_bytes` (at most `max_body_bytes`); others, and invalid JSON (a repeated key included), go as they are. The upstream is asked for an uncompressed answer. On Pingora, not with an `http2` upstream |
| `[secrets]` | `refresh_secs`, `vault`, `aws`, `gcp`, `azure`, `env` | where variables named by `*_env` settings come from, and `secret:NAME` for file settings: see [docs/SECRETS.md](docs/SECRETS.md). Belongs to each machine |
| `[[project]]` | `name`, `description` | a project, such as one module of a product: a group of routes the dashboard tracks and configures on its own or together with the others. A project that still has routes can't be deleted from the dashboard API |
| `[[api_key]]` | `name`, `key_sha256` | a consumer and its key hash |
| | `routes` | routes this key may call (empty = all) |
| | `rate_limit` | replaces the route's limit for this consumer |
| | `groups` | consumer groups, for routes' `allow_groups` and `deny_groups` |
| `[[jwt_issuer]]` | `name`, `issuer`, `audience` | an identity provider: the `iss` its tokens carry, and the `aud` values accepted (optional) |
| | `jwks_url`, `jwks_file`, `hmac_secret_file` | where its keys come from: exactly one |
| | `routes`, `rate_limit`, `leeway_secs` | routes its subjects may call (empty = all `jwt` routes), a limit per subject, and allowed clock difference (default `60`) |
| | `groups`, `groups_claim` | groups every subject is in, and a claim that adds more: a list of strings or one string of names separated by spaces, such as `roles` (at most 64 groups) |
| `[[client_cert]]` | `name`, `cert_sha256` | a client known by its certificate's SHA-256 (`openssl x509 -in client.pem -outform der \| sha256sum`) |
| | `routes`, `rate_limit`, `groups` | as for `[[api_key]]` |
| `[[basic_auth_user]]` | `name`, `password_hash` | a user for `auth = "basic"` routes, also the consumer name, and a salted PBKDF2-SHA256 hash of the password: `$pbkdf2-sha256$i=<iterations>$<salt>$<hash>` (base64), from `dwarpal hash-password`. Python passlib's `pbkdf2_sha256` hashes are read too. 10,000 to 10,000,000 iterations |
| | `routes`, `rate_limit`, `groups` | as for `[[api_key]]` (empty `routes` = all `basic` routes) |
| `[[hmac_credential]]` | `name`, `key_id`, `secret_file` | a key for `auth = "hmac"` routes: the consumer name (several credentials may share one), the `keyId` clients send (unique), and the file or `secret:NAME` holding the shared secret (32 bytes or more; never inline). Config file only |
| | `routes`, `rate_limit`, `groups` | as for `[[api_key]]` (empty `routes` = all `hmac` routes) |
| `[hmac_auth]` | `clock_skew_secs`, `replay_cache_entries` | for every `hmac` route: seconds a signed date may be off (default `300`), and most signatures remembered against replay (default `1000000`, 1000 to 50000000) |
| `[maintenance]` | `enabled`, `routes` | maintenance mode for the whole gateway: on or off (default `false`; `POST /api/maintenance` sets it), and the routes it covers (empty = all) |
| | `status`, `body`, `content_type`, `retry_after_secs`, `allow_ips`, `allow_header` | as for a route's `terminate`. A route's own `terminate` wins |
| `[[ext_auth]]` | `name`, `url` | an external authorization service for `auth = "ext"` routes, at an `http://` or `https://` URL (no query); the request's path goes after the URL's path. See [External authorization](#external-authorization) |
| | `timeout_ms` | longest wait for its answer, connecting included, 1 to 60000 (default `500`) |
| | `forward_headers` | request headers sent to it (default `["authorization", "cookie"]`); the gateway always adds `x-forwarded-method`, `-proto`, `-host`, `-uri` (path and query), `-for` and `x-request-id` |
| | `response_headers` | headers of a 2xx answer copied onto the upstream request; a client's own headers of these names are always removed |
| | `consumer_header` | a header of a 2xx answer naming the consumer, for logs, rate limits and metrics (optional) |
| | `failure_mode` | when it can't be reached, times out or answers something unreadable: `"deny"` (default, 503) or `"allow"` (through, with no consumer) |
| | `cache_secs` | keep allowed and refused answers this long for the same request (default `0`, off; at most `3600`) |
| | `header_files` | `{ header = "path" }`: headers sent to it with the value read from a file or `secret:NAME`, such as a token it checks |
| `[[oauth_introspection]]` | `name`, `url` | an OAuth 2.0 token introspection endpoint (RFC 7662) for `auth = "oauth"` routes, `http://` or `https://` (no query). See [OAuth token introspection](#oauth-token-introspection) |
| | `client_id`, `client_secret_file` | the gateway's client credentials at the authorization server; the secret comes from a file or `secret:NAME`, never inline (both required) |
| | `auth_method` | `"client_secret_basic"` (default, HTTP Basic) or `"client_secret_post"` (in the form body) |
| | `timeout_ms` | longest wait for its answer, connecting included, 1 to 60000 (default `500`); a failing or slow endpoint always gives `503` |
| | `audience` | a name or a list: the answer's `aud` must hold one of them (optional) |
| | `required_scopes` | scopes the answer's `scope` must all hold; a token short of one gets `403` `insufficient_scope` (optional) |
| | `consumer_claim` | the claim naming the consumer (default `"sub"`; then `client_id`, then `username`) |
| | `forward_claims` | `{ claim = "header" }`, such as `{ sub = "x-user-id", scope = "x-scopes" }`: claims set on the upstream request; a client's own headers of these names are always removed |
| | `cache_secs` | keep answers this long, never past the token's `exp` (default `60`, `0` = off, at most `3600`); inactive tokens at most 10 seconds |
| | `groups_claim` | a claim (a list of strings, or one string of space-separated names) giving the consumer's groups for routes' `allow_groups` and `deny_groups`, as for `[[jwt_issuer]]` (optional; without it, group lists are refused on the endpoint's routes) |

## HTTP Basic auth

A route with `auth = "basic"` asks for a user name and password (RFC
7617), as Kong's basic-auth plugin does. The config never holds a
password: each `[[basic_auth_user]]` has a salted PBKDF2-HMAC-SHA256 hash.

```sh
$ dwarpal hash-password            # type the password, then Enter and Ctrl-D
$pbkdf2-sha256$i=600000$<salt, base64>$<hash, base64>
```

```toml
[[route]]
name = "reports"
path_prefix = "/reports"
upstream = "app"
auth = "basic"
realm = "Reports"                 # default: the route's name
ip_rate_limit = { requests_per_second = 1, burst = 10 }   # limits guessing
# forward_credentials = true      # pass the Authorization header on

[[basic_auth_user]]
name = "ann"                      # the consumer name
password_hash = "$pbkdf2-sha256$i=600000$..."
routes = ["reports"]              # optional; empty = every basic route
groups = ["finance"]              # optional
```

- A missing, malformed or wrong password gets `401` with
  `WWW-Authenticate: Basic realm="Reports", charset="UTF-8"`, so a browser
  asks for one. A user whose `routes` leave the route out gets `403`.
- The user becomes the consumer, in logs, rate limits, metrics, the
  `x-consumer-name` header and `x-consumer-auth: basic`.
- The `Authorization` header is removed before the request reaches the
  upstream or a plugin, unless the route sets `forward_credentials = true`.
- The password is compared in constant time. An unknown user name is
  checked against a dummy hash with the iteration count most users have,
  so it takes as long as a wrong password. Hash every password with the
  same count (the `dwarpal hash-password` default does): a user whose hash
  has another count takes a different time, so that name could be told
  apart by timing.
- The hash is slow on purpose, a fraction of a second of one core with
  the default 600,000 iterations. So a password that checked out is
  remembered for 60 seconds (at most 10,000 of them, kept as an HMAC under
  a random key, never the password), and only those requests skip the
  hash. Wrong passwords are never remembered. The hash runs on a
  blocking thread, at most one per two cores at a time across the whole
  gateway; a request that waits 2 seconds for a turn gets `503 busy`.
- Failed sign-ins count as other auth modes' do: against the route's
  `ip_rate_limit` (checked before the password), in
  `dwarpal_auth_failed_total`, and for [attack detection](#attack-detection)'s
  brute-force threshold, which can block the address. Use both on a
  public Basic route.
- `dwarpal_basic_auth_total{result}` counts sign-ins: `cached`,
  `verified`, `wrong`, `missing`, `malformed` and `busy`.
- Remembered passwords survive config changes that leave every
  `[[basic_auth_user]]` as it was (DNS refreshes, key edits, certificate
  renewals, cluster sync). Any change to the users (a new hash, a removed
  user, other `routes` or `groups`) forgets them all, so it takes effect
  at once.

## Consumer groups

Consumers can be put in groups, and a route can let in or keep out whole
groups, as Kong's ACL plugin does:

```toml
[[api_key]]
name = "partner-a"
key_sha256 = "..."
groups = ["partners"]

[[jwt_issuer]]
name = "staff-idp"
issuer = "https://idp.example.com"
jwks_url = "https://idp.example.com/.well-known/jwks.json"
groups = ["employees"]            # every subject of this issuer
groups_claim = "roles"            # and the groups in the token's `roles`

[[route]]
name = "admin-api"
path_prefix = "/admin-api"
upstream = "app"
auth = "jwt"
allow_groups = ["admins"]         # only consumers in one of these
deny_groups = ["suspended"]       # checked first
```

`groups` works on `[[api_key]]`, `[[basic_auth_user]]`, `[[hmac_credential]]`,
`[[client_cert]]` and `[[jwt_issuer]]`; `groups_claim` on `[[jwt_issuer]]` and
`[[oauth_introspection]]`. After the consumer signs in, and after its `routes`
are checked, a consumer in any `deny_groups` group gets `403` ("this
consumer is in a group this route denies"), and with `allow_groups` set,
one in none of them gets `403` ("this consumer is in no group this route
allows"). A route with neither list works as before. Group lists need a
signed-in consumer, so they are refused on a route with `auth = "none"`.
They are refused on `auth = "ext"` routes too: an ext_auth service names a
consumer but no groups, so let the service itself decide who may call the
route. On `auth = "oauth"` routes the groups come only from the
introspection answer's `groups_claim`, so group lists are refused on a
route whose endpoint has none. `dwarpal_group_denied_total` counts the
refusals. The developer
portal lists an `api_key` route only for keys its groups let in.

## External authorization

A route with `auth = "ext"` asks a service of your own before each request
goes upstream: an auth service, [OPA](https://www.openpolicyagent.org/), or
a bridge to LDAP or an OAuth provider. It works as Traefik's ForwardAuth,
Envoy's `ext_authz` (HTTP mode) and APISIX's `forward-auth` do, on both
engines.

```toml
[[ext_auth]]
name = "sso"
url = "http://127.0.0.1:9000/auth"
response_headers = ["x-user-id"]
consumer_header = "x-user"

[[route]]
name = "account"
path_prefix = "/account"
upstream = "users"
auth = "ext"
ext_auth = "sso"
```

For `GET /account/orders?page=2` the service gets `GET
/auth/account/orders` with the `forward_headers` (by default
`authorization` and `cookie`), and the gateway's own `x-forwarded-method`,
`x-forwarded-proto`, `x-forwarded-host`, `x-forwarded-uri`
(`/account/orders?page=2`), `x-forwarded-for` and `x-request-id`. A client
can't send those itself, and the body never goes.

- **A 2xx answer** lets the request through. Its `response_headers` are
  copied onto the upstream request, and a client's own headers of those
  names are removed whether or not the answer has them, so none can be
  forged. The `consumer_header` value becomes the request's consumer, as
  an API key's name is: it is in the access log, counts for the route's
  `rate_limit` (each consumer gets its own bucket), and reaches the
  upstream in `x-consumer-name`, with `x-consumer-auth: ext:<service>`.
  Without one the request has no consumer and is limited by client
  address.
- **Any other answer** goes back to the client: its status, body (up to
  64 KiB) and its `www-authenticate`, `location`, `set-cookie` and
  `content-type` headers, so a `401` challenge or a `302` to a login page
  works. 401 and 403 count as failed sign-ins in the stats.
- **No answer** (connection refused, `timeout_ms` passed, a body over
  64 KiB, a consumer name that can't go in a header): `503` with
  `auth_unavailable`, or with `failure_mode = "allow"` the request goes
  through with no consumer and none of the `response_headers`. With 1,024
  calls to the service already under way the request gets `503` at once,
  whatever `failure_mode` says. That bounds the load a flood of made-up
  credentials puts on the service, but with `"allow"` the calls within
  the cap that time out under that load still let their requests through:
  prefer `"deny"`, with an `ip_rate_limit` on the route. Failures are
  logged at most every 10 seconds per service.

The client's address lists (`allow_ips`, `deny_ips`), blocks after an
attack and `ip_rate_limit` are checked first, so the service is never asked
about a request the gateway would refuse anyway. Plugins and
`request_headers` run after it; a plugin that sets one of the copied
headers wins.

With `cache_secs`, allowed and refused (401, 403) answers are kept for that
long, at most 10,000 per service, by a hash of what the service is sent
(method, host, path and query, the forwarded headers) and the client's
address as the gateway trusts it (the peer, or read past
`server.trusted_proxies`), not the `x-forwarded-for` chain a client can
write. So a cached answer is only ever used for the same request with the
same credentials from the same client. Redirects, other statuses and
answers that set a cookie are never kept. When it is full of fresh answers
a tenth of them are dropped, so a client sending many different requests
pushes some answers out but can't empty it.

On a route with a response `cache`, a request the service allowed without
naming a consumer is never answered from the cache or kept in it (unless
the cache is `shared`): the upstream's answer may be that user's own, and
nothing in the cache key says who they are. With a `consumer_header`
answers are kept per consumer, as for API keys.

`header_files` sends headers the service can check to know the call came
from the gateway, with values from files or `secret:NAME` (see
[docs/SECRETS.md](docs/SECRETS.md)); they are read when the config loads.
Connections to the service are kept alive and reused. A host name is looked
up again every 30 seconds. Use `https://` unless the service is on the same
host or a private network: the client's credentials travel on this
connection.

Metrics, per service: `dwarpal_ext_auth_allowed_total`,
`dwarpal_ext_auth_denied_total`, `dwarpal_ext_auth_errors_total`,
`dwarpal_ext_auth_cache_hits_total` and the histogram
`dwarpal_ext_auth_duration_seconds`. The dashboard's route editor offers
`ext` and the configured services. The developer portal leaves `ext`
routes out, as it does `jwt` ones, since portal users sign in with API
keys.

## OAuth token introspection

A route with `auth = "oauth"` takes opaque (non-JWT) access tokens from an
authorization server such as Keycloak, Okta, Auth0, Ory Hydra or any
server with an [RFC 7662](https://www.rfc-editor.org/rfc/rfc7662)
introspection endpoint, as Kong's `oauth2-introspection` and APISIX's
`openid-connect` (introspection mode) do, on both engines.

```toml
[[oauth_introspection]]
name = "keycloak"
url = "https://sso.example.com/realms/main/protocol/openid-connect/token/introspect"
client_id = "dwarpal"
client_secret_file = "secret:KEYCLOAK_CLIENT_SECRET"
audience = "orders-api"
required_scopes = ["orders:read"]
forward_claims = { sub = "x-user-id", scope = "x-scopes" }

[[route]]
name = "orders"
path_prefix = "/orders"
upstream = "orders"
auth = "oauth"
oauth_introspection = "keycloak"
```

The token comes from `Authorization: Bearer <token>`. The gateway POSTs
`token=<token>&token_type_hint=access_token` (form-encoded) to `url`,
signed in with `client_id` and the secret read from `client_secret_file`
(a file or `secret:NAME`, see [docs/SECRETS.md](docs/SECRETS.md); it is
read when the config loads, and never shown by the admin API). With
`auth_method = "client_secret_basic"` (the default) they go in an HTTP
Basic header, form-encoded first as RFC 6749 section 2.3.1 asks; with
`"client_secret_post"` they go in the body.

- **Allowed**: the answer says `"active": true`, its `exp` has not passed
  and its `nbf` has (both with 60 seconds' leeway), its `aud` (a string or
  a list) holds one of `audience` when that is set, and its
  space-separated `scope` holds every one of `required_scopes`. The claim
  `consumer_claim` (default `sub`, then `client_id`, then `username`)
  becomes the consumer: it is in the access log, counts for the route's
  `rate_limit` (each consumer in its own bucket) and reaches the upstream
  in `x-consumer-name`, with `x-consumer-auth: oauth:<name>`. Each
  `forward_claims` claim is set as its header (lists joined with `, `); a
  client's own headers of those names are always removed, under any
  spelling (`x_user_id` too, which many frameworks read as `x-user-id`),
  on both engines, so none can be forged. With `groups_claim`, that claim gives the consumer's groups, read
  as a JWT's are, and the route's `allow_groups` and `deny_groups` are
  checked right after (403 on refusal; see
  [Consumer groups](#consumer-groups)). The `Authorization` header goes
  upstream as it came (only `auth = "basic"` removes it).
- **Not a bearer access token**: many servers answer `"active": true` for
  refresh tokens too, whatever `token_type_hint` says. An answer with a
  `token_type` other than `Bearer`, a `token_use` other than
  `access_token` (Ory Hydra), a `typ` of `Refresh`, `Offline` or `ID`
  (Keycloak), or a `cnf` (a token bound to a DPoP key or client
  certificate, whose proof the gateway does not check) gets `401` and
  `Bearer error="invalid_token"`.
- **Refused**, with `WWW-Authenticate` as RFC 6750 says: no token gets
  `401` and `Bearer`; an inactive, expired or not-yet-valid token, or one
  for another audience, gets `401` and `Bearer error="invalid_token"`; a
  token short of a scope gets `403` and `Bearer
  error="insufficient_scope", scope="<required_scopes>"`. These count as
  failed sign-ins.
- **Endpoint failure** (connection refused, `timeout_ms` passed, a status
  other than 200, an answer that is not JSON or names no consumer, or
  1,024 calls to the endpoint already under way): always
  `503` with `auth_unavailable`. There is no setting to let requests
  through when the endpoint fails. Failures are logged at most every 10
  seconds per endpoint.

The client's address lists, blocks after an attack and `ip_rate_limit`
are checked first, so the endpoint is never asked about a request the
gateway would refuse anyway. Plugins and `request_headers` run after it.

Answers are kept for `cache_secs` (default 60; `0` turns the cache off),
never past the token's `exp`; answers that a token is inactive are kept at
most 10 seconds, so a new token works soon. The checks above run again on
every request, cached answers included. The cache key is an HMAC-SHA256 of
the token under a random key made when the gateway starts, so the cache
never holds a token or anything to test guesses against. It holds at most
10,000 answers per endpoint; when full of fresh ones a tenth are dropped.
A reload that leaves an endpoint's settings unchanged keeps its cache.
Requests that arrive together with the same uncached token make one call:
the others wait for its answer (within their own `timeout_ms`), and ask
themselves only if it could not be kept.

Every allowed request has a consumer, so a route's response `cache` keeps
answers per consumer, as for API keys and JWTs. Two tokens of the same
consumer share its cached answers, as two JWTs with one subject do: if the
upstream's answer depends on a forwarded claim that can differ between a
consumer's tokens (such as `x-scopes`), don't give that route a `cache`.

Connections to the endpoint are kept alive and reused, as for
`[[ext_auth]]`. Use `https://` unless it is on the same host or a private
network: tokens and the client secret travel on this connection.

Metrics, per endpoint: `dwarpal_oauth_introspection_active_total`
(requests let through), `dwarpal_oauth_introspection_inactive_total`
(refused: inactive, expired, wrong audience or short of a scope; a request
with no token asks no one and is not counted),
`dwarpal_oauth_introspection_errors_total`,
`dwarpal_oauth_introspection_cache_hits_total` and the histogram
`dwarpal_oauth_introspection_duration_seconds`. The dashboard's route
editor offers `oauth` and the configured endpoints. The developer portal
leaves `oauth` routes out, since portal users sign in with API keys.

## HMAC request signing

A route with `auth = "hmac"` takes requests signed with a secret the
client shares with the gateway, in the draft-cavage HTTP Signatures form
that Kong's hmac-auth plugin accepts:

```toml
[[route]]
name = "deploys"
path_prefix = "/deploys"
upstream = "ci"
auth = "hmac"
hmac_validate_body = true         # sign a digest of the body too
# clock_skew_secs = 300           # default: [hmac_auth]'s, or 300
# realm = "Deploys"               # default: the route's name
# forward_credentials = true      # pass the Authorization header on

[[hmac_credential]]
name = "ci-bot"                   # the consumer name
key_id = "ci-2027"                # what the client sends as keyId
secret_file = "secret:CI_HMAC"    # or a path; never inline
routes = ["deploys"]              # optional; empty = every hmac route
groups = ["deploy"]               # optional

# [hmac_auth]
# clock_skew_secs = 300
# replay_cache_entries = 1000000
```

The client sends:

```text
Date: Sat, 02 Jan 2027 10:00:00 GMT
Digest: SHA-256=<base64 of the body's SHA-256>
Authorization: Signature keyId="ci-2027",algorithm="hmac-sha256",
  headers="(request-target) host date digest",signature="<base64>"
```

`signature` is the HMAC, in base64, of one `name: value` line per header
in `headers`, in that order, joined by `\n`. `(request-target)` is the
method in lower case, a space, and the path with its query as sent:
`(request-target): post /deploys?env=prod`. `host` is the host the
request was routed by (HTTP/2's `:authority`). A header sent more than
once is signed as its values joined by `, `; a signed value that is not
UTF-8 is refused. For example, in a shell:

```sh
date=$(date -u '+%a, %d %b %Y %H:%M:%S GMT')
digest="SHA-256=$(printf '%s' "$body" | openssl dgst -sha256 -binary | base64)"
text=$(printf '(request-target): post /deploys\nhost: api.example.com\ndate: %s\ndigest: %s' "$date" "$digest")
sig=$(printf '%s' "$text" | openssl dgst -sha256 -hmac "$secret" -binary | base64)
```

What is checked, in order:

- The header parses: quoted values without escapes, `keyId`, `algorithm`,
  `headers` and `signature`; other parameters are ignored.
- `keyId` is a `[[hmac_credential]]`'s `key_id`.
- `algorithm` is `hmac-sha256` or `hmac-sha512`. `hmac-sha1` is refused.
- `(request-target)` and `date` (or `x-date`) are signed, and `digest`
  too on a route with `hmac_validate_body`.
- Every signed date is an HTTP date within `clock_skew_secs` of the
  gateway's clock, either way. Keep the clocks in sync with NTP.
- The signature matches, compared in constant time.
- The signature was not seen before: each one that checks out is
  remembered until its date falls out of the skew window, so a captured
  request can't be sent again. The cache keeps a keyed hash of each
  signature, not the signature, and outlives reloads. It holds at most
  `replay_cache_entries` (size it for your peak rate of signed requests
  times twice the skew); when it is full of live signatures, new signed
  requests get `503 busy` rather than pass unchecked. Each gateway keeps
  its own, so in a fleet a captured request could be replayed once to
  each other gateway within the window.
- With `hmac_validate_body`, the body is read whole (up to the route's
  `max_body_bytes`, 1 MiB without one; 64 KiB on the Pingora engine,
  which must be able to replay it, and `dwarpal validate` warns when a
  Pingora route's `max_body_bytes` is larger) and its SHA-256 must be the signed
  `digest`. An upgrade (WebSocket) with a body is refused, since its body
  is the tunnel. The signature and digest are checked on what the client
  sent: a route's `request_transform` rewrites the target and body only
  after.

Anything missing or wrong gets `401` with
`WWW-Authenticate: Signature realm="deploys",headers="(request-target) date digest"`
(`digest` only on routes that check bodies), and a message naming what
failed. A credential whose `routes` leave the route out gets `403`.

The credential's `name` is the consumer, in logs, per-consumer rate
limits (`hmac:<name>`), metrics, `x-consumer-name` and
`x-consumer-auth: hmac`, and its `groups` count for `allow_groups` and
`deny_groups`. The `Authorization` header is removed before the request
reaches the upstream or a plugin, unless the route sets
`forward_credentials = true`. Failures count in
`dwarpal_auth_failed_total` and toward attack detection's brute-force
threshold, as for the other modes, and
`dwarpal_hmac_auth_total{result}` counts `ok`, `missing`, `malformed`,
`unknown_key`, `bad_algorithm`, `stale`, `bad_signature`, `replayed`,
`bad_digest` and `busy`.

Credentials live in the config file only, like Basic users: the
dashboard lists them (name, key id, routes, groups, limit), never their
secrets or where they are kept. The route editor offers `hmac`,
`hmac_validate_body` and the clock skew. The developer portal leaves
`hmac` routes out, since portal users sign in with API keys. To rotate a
secret, add a second credential with the same `name` and a new `key_id`,
move clients over, then remove the old one.

## Maintenance mode

A route with `[route.terminate]` answers every request itself, without
calling its upstream, as Kong's request-termination plugin does:

```toml
[[route]]
name = "billing"
path_prefix = "/billing"
upstream = "billing"
[route.terminate]
status = 503                      # default
retry_after_secs = 600            # sent as retry-after
allow_ips = ["10.20.0.0/16"]      # the ops team still gets through
allow_header = { name = "x-maintenance-bypass", value_file = "secret:BYPASS" }
# body = "{\"message\":\"back at 14:00 UTC\"}"   # default: the gateway's JSON error
# content_type = "application/json; charset=utf-8"
```

- Without `body` the answer is the gateway's JSON error:
  `{"error":"terminated","message":"this service is down for maintenance; try again later","request_id":"..."}`.
- Clients in `allow_ips` (read past `server.trusted_proxies`) and requests
  whose `allow_header` holds the secret from `value_file` (a file or
  `secret:NAME`, 32 bytes or more, compared in constant time) pass as
  usual. The bypass header never reaches the upstream, whether or not the
  route is terminated at the time (so a tester who keeps sending it after
  maintenance ends doesn't hand its value to an upstream's logs). Every
  route's bypass header and `[maintenance]`'s are kept from every route's
  upstream. Plugins, gRPC services behind `grpc_json`, transform rules
  (`$header.<name>`), request shaping and mirrors don't get it either; an
  `ext_auth` service's `forward_headers` and a route's `request_headers`
  `set` or `rename` may not name it. It may
  not be a header the gateway or the upstream relies on, such as
  `authorization`, `cookie`, `user-agent`, `connection`,
  `x-forwarded-for` or the API key header.
- It runs after the route's `deny_ips`, `ip_rate_limit`, CORS preflights,
  redirects and body limit, and before bot rules and sign-in.
- Terminated requests are logged with outcome `terminated` and counted in
  `dwarpal_terminated_total`.

`[maintenance]` does the same for the whole gateway, or the routes it
lists, when `enabled = true`:

```toml
[maintenance]
enabled = false                   # POST /api/maintenance turns it on and off
routes = []                       # empty = every route
retry_after_secs = 300
allow_ips = ["10.20.0.0/16"]
allow_header = { name = "x-maintenance-bypass", value_file = "secret:BYPASS" }
```

An Owner or an Admin (on all projects) switches it on the dashboard's
Settings page, or with `POST /api/maintenance {"enabled": true}` (see the
[Admin API](#admin-api)); the change is saved to the config file, reaches
every gateway of a fleet, and is written to the history. A route with its
own `terminate` keeps it. The health path, ACME challenges, the admin API
and dashboard, the portal and metrics are never terminated. The bypass
header is set in the config file only.

## Bot blocking

A route with `[route.bots]` refuses requests by their `user-agent`, before
any sign-in, as Kong's bot-detection plugin does:

```toml
[[route]]
name = "catalog"
path_prefix = "/catalog"
upstream = "shop"
[route.bots]
deny = ["(?i)badbot", "^Scrapy/"]  # regexes of agents to refuse
allow = ["^PartnerBot/"]           # checked first: always let through
block_known = true                 # add the built-in list
deny_empty = true                  # refuse requests with no user-agent
```

- `allow` is checked first and overrides everything else, then a missing
  or empty agent (`deny_empty`), then `deny`, then the built-in list.
- `block_known` adds a case-insensitive match for attack and
  vulnerability scanners (sqlmap, Nikto, Nmap's scripting engine,
  masscan, ZGrab, ZMap, Nuclei, WPScan, DirBuster, Gobuster, dirsearch,
  feroxbuster, ffuf, wfuzz, Acunetix, Netsparker, Nessus, OpenVAS, Havij,
  w3af, Arachni, Commix, XSStrike, skipfish, WhatWeb, Jorgee, ZmEu,
  Morfeus, LeakIX) and two crawlers widely blocked for crawling far too
  fast (MJ12bot, Bytespider). Generic clients such as curl, wget,
  python-requests, Go, Java and okhttp are not on it: real integrations
  use them.
- A refused request gets `403` `bot_blocked`. It counts in
  `dwarpal_bot_blocked_total{reason}` (`deny`, `known` or `empty`), and a
  refused user agent is a signal for [attack detection](#attack-detection)
  like an attack tool's name, so a policy that blocks `scanner_tool`
  blocks a client that keeps coming back.
- Up to 32 regexes per list, each up to 512 bytes, compiled once per
  config into one set per list with a 1 MiB size limit (as
  `redact_patterns`), so a check is one pass over the header. Routes
  without `[route.bots]` pay nothing.
- A user agent is easy to fake: this keeps honest bots and lazy scanners
  out, not a determined attacker. Pair it with rate limits and attack
  detection.

## Signed requests

With `sign_secret_file` on an upstream, the gateway adds
`x-dwarpal-signature: t=<unix seconds>,n=<nonce>,v1=<hex>,v2=<hex>` to every
request it sends there (and drops any copy a client sent). `n` is 32 hex
digits the gateway makes at random for each request. Both tags are
HMAC-SHA256, keyed with the secret, over lines joined by `\n`:

- `v1`: `v1`, the time, the method, the request target as sent (path and
  query, after `strip_prefix`), the `host` header, `x-request-id`, and the
  consumer (empty when there is none). Older services that check `v1` keep
  working.
- `v2`: `v2`, the time, the nonce, then the same five lines as `v1`, then
  the `content-digest` value, or an empty line when the upstream doesn't
  sign bodies.

Check `v2`. A copy of a signed request still carries a valid tag within the
time window, so a service that must refuse repeats keeps the nonces it has
seen for that long and refuses one it has seen before. In Python:

```python
import base64, hashlib, hmac, time

def from_gateway(secret: bytes, sig: str, method, target, host, request_id,
                 consumer="", digest="", body=None, seen=None):
    fields = dict(part.split("=", 1) for part in sig.split(","))
    t, n = int(fields["t"]), fields["n"]
    if abs(time.time() - t) > 300:
        return False
    if body is not None:  # the upstream has sign_body = true
        want = "sha-256=:" + base64.b64encode(hashlib.sha256(body).digest()).decode() + ":"
        if not hmac.compare_digest(want, digest):
            return False
    msg = "\n".join(["v2", str(t), n, method, target, host, request_id, consumer, digest])
    tag = hmac.new(secret, msg.encode(), hashlib.sha256).hexdigest()
    if not hmac.compare_digest(tag, fields.get("v2", "")):
        return False
    if seen is not None:  # a set of nonces from the last 5 minutes
        if n in seen:
            return False
        seen.add(n)
    return True
```

With `sign_body = true`, the gateway reads each body whole (up to
`sign_body_max_bytes`) and sends it with
`content-digest: sha-256=:<base64 of the body's SHA-256>:`, which `v2`
covers. Without it, the body is not covered.

## Gateway responses

When the gateway answers a request itself it returns JSON with an `error`,
a `message` and the `request_id`:

| Status | `error` | When |
|---|---|---|
| 400 | `bad_request` | path not in plain form (`..`, `//`, `;`, `%2F`, …) |
| 404 | `no_route` | no route matches |
| 405 | `method_not_allowed` | path matches, method doesn't |
| 401 | `unauthorized` | key, token, client certificate, password or signature missing or wrong (for tokens, with `WWW-Authenticate: Bearer error="invalid_token"`; for Basic, with `WWW-Authenticate: Basic realm="<realm>", charset="UTF-8"`; for HMAC, with a `Signature` challenge) |
| 403 | `forbidden` | key, token, certificate or user valid but not allowed on this route, or in no group the route allows (or in one it denies) |
| 503 | `busy` | too many passwords or signatures being checked at once (`auth = "basic"` or `"hmac"`), or too many large bodies held whole at once (signing, transforms, LLM routes); see `Retry-After` |
| 429 | `rate_limited` | over the limit; see `Retry-After` and `RateLimit-Reset` (seconds until the bucket is full) |
| 413 | `body_too_large` | request body past the route's limit |
| 502 | `upstream_error` | the upstream failed or could not be reached |
| 503 | `no_healthy_upstream` | no healthy target |
| 504 | `upstream_error` | the upstream did not answer in time |

A gRPC request (`content-type: application/grpc`) gets the same refusals as
gRPC status codes instead; see [gRPC](#grpc).

## Benchmarks

Each change, in the order it was merged, against stock NGINX on the same
4-vCPU cloud machine, with 2 CPUs for each gateway. Figures are Dwarpal's
requests per second against NGINX's at 16, 64 and 256 connections: above
0% means Dwarpal was faster. These are shared cloud machines, so a few
percent either way is noise; a claim of beating NGINX waits for dedicated
hardware. Scripts, configs and raw results are in [bench/](bench/README.md).
Load tests (features on, capacity, spikes, reloads, failover, a long soak),
each with a pass or fail, are in [bench/load/](bench/load/README.md).

| Change | What was measured | 16 | 64 | 256 |
|---|---|---:|---:|---:|
| #5 first benchmark (Pingora engine) | HTTP, 1 run, NGINX on Alpine | −57% | −64% | −67% |
| #6 faster request path | HTTP, 1 run, NGINX on Alpine | −51% | −63% | −60% |
| #7 Dwarpal's own core becomes the default | HTTP, 1 run, NGINX on Alpine | +11% | −6% | −4% |
| #9 repeat benchmark | HTTP, median of 5, NGINX on Alpine | +20% | −2% | −4% |
| #10 HTTPS listeners | HTTP, median of 3, NGINX on Debian | −8% | −5% | +7% |
| #10 HTTPS listeners | HTTPS, median of 3 | +9% | −4% | +16% |
| #11 HTTP/2 for clients | HTTP/2, median of 3 | +13% | +17% | +12% |
| #12 HTTP/3 for clients | HTTP/3, median of 3 | +1% | +13% | +25% |
| #13 to #15 fuzzing, metrics, certificates | checked against the build before; no run kept | | | |

From here on, every change is also checked against main's build before it
is merged:

| Change | What was measured | 16 | 64 | 256 |
|---|---|---:|---:|---:|
| #16 OpenTelemetry tracing | this build against main, HTTP, median of 3 | +4% | +1% | +6% |
| #16 OpenTelemetry tracing | every request traced against tracing off | −17% | −1% | −8% |
| #17 HTTPS for admin and metrics, certificates on Pingora | this build against main, HTTPS, median of 3 (256 run again: the first had a noisy low) | −1% | 0% | −1% |
| #19 TLS-ALPN-01, DNS-01 and wildcard certificates | this build against main, HTTPS, median of 3, second run (the first read −15%, −9%, −8% with runs that disagreed; the HTTPS request path did not change) | +7% | −4% | +15% |
| #18 refuse non-canonical paths, underscore header spellings | this build against main, HTTP, median of 3 | +5% | 0% | −2% |
| #25 JWT, mutual TLS, signed upstream requests | this build against main, HTTP, median of 3 | +3% | +6% | +2% |
| #26, #27, #28 quick start, Route 53 and DigitalOcean DNS, fuzz build fix | not run: no request path change | | | |
| #22 LLM token limit module | this build against main, HTTP, median of 3 (the module is not on the request path yet; the spread is noise) | +9% | −3% | −4% |
| #29 LLM limits in both engines | this build against main, HTTP, median of 3, on routes without LLM limits | +6% | +1% | −2% |
| #23 WebAssembly plugin host | not run: the module is not on the request path yet | | | |
| #24 developer portal | this build against main, HTTP, median of 5 (a first run read +3%, −2%, −4%). The benchmark route has no API key, so the new per-consumer counters never run there; the spread matches the machine's noise that night. A run on a keyed route is still to do | −5% | −5% | −1% |
| #30 plugins in both engines | this build against main, HTTP, median of 5, no plugins configured (a first run read −6%, +19%, +10%). The only new work per request is a check of an empty plugin list; NGINX's own runs spread by up to 20% that night | −6% | +5% | +9% |
| #32 consumer source header, LLM budgets by sign-in mode, security review | this build against main, HTTP, median of 5 (a first run of 3 read −4%, 0%, +2%) | −2% | +4% | +1% |
| #33 full benchmark of main | not run: benchmark results and docs only | | | |
| #35 upstream timeouts and retries | this build against main, HTTP, median of 5. Retries run only when a target fails | −1% | −1% | 0% |
| #36 client address allow and deny lists | this build against main, HTTP, median of 5, on a route without lists | +3% | +4% | +3% |
| #37 HTTP health checks | not run: health checks run in the background, off the request path | | | |
| #38 LLM provider fallback, PII redaction, memory ceiling | not run: only routes with `[[llm.route]]` change | | | |
| #39 rate limits shared through Redis | not run: the benchmark route has no rate limit; on limited routes each allowed request adds one to a counter | | | |
| #40 signed request bodies, lower plugin fuel cap | this build against main, HTTP, median of 5, second run after looking up the route's upstream once (the first read −4%, −2%, −6%). The benchmark route doesn't sign; its only new work is one flag check | 0% | −7% | +2% |
| #41 plugins off the request threads, a nonce under the signature | this build against main, HTTP, median of 5, on a route without plugins or signing | +7% | −2% | +10% |
| #42 dashboard for every feature; no false plugin timeouts | not run: the dashboard and admin API are off the request path, and the plugin fix only skips work on plugin routes | | | |

### Main at 0e10e1e against six gateways (Jan 1)

Median of 5 runs over plain HTTP on the same shared 4-vCPU machine, each
gateway on 2 CPUs with one route, no plugins and no access log (details and
raw data in [bench/](bench/README.md#latest-results-six-gateways-2027-01-01-cloud-container-4-vcpu)):

| Connections | Dwarpal | NGINX 1.29.8 | Kong 3.9.5 | Envoy 1.40.2 | Traefik 3.8.3 | APISIX 3.21.0 |
|---:|---:|---:|---:|---:|---:|---:|
| 16 | 99,991 | 93,629 | 42,612 | 33,931 | 24,782 | 61,179 |
| 64 | 121,323 | 118,846 | 46,387 | 41,672 | 26,622 | 68,399 |
| 256 | 122,901 | 123,943 | 41,991 | 35,572 | 24,575 | 60,869 |

Dwarpal and NGINX are tied at the load generator's limit; Dwarpal served
1.6 to 4 times as many requests per second as the other four. Main is not
slower than v0.17.0 (+2%, 0%, +4%, within noise).

### Main at 7ff2099, every protocol (Dec 22)

The whole roadmap merged, against stock NGINX (`nginx:1.29.8`) and Kong
(`kong/kong:3.9.1`, DB-less), median of 3 runs on the same shared 4-vCPU
machine. Figures are Dwarpal's requests per second against NGINX's: above
0% means Dwarpal was faster. Kong was run over plain HTTP only.

| Protocol | 16 | 64 | 256 | Runs Dwarpal was ahead (16 / 64 / 256) |
|---|---:|---:|---:|---|
| HTTP/1.1 | +6% | +1% | +8% | 1 / 2 / 2 of 3 |
| HTTPS (HTTP/1.1 over TLS) | +5% | +4% | −7% | 2 / 2 / 0 of 3 |
| HTTP/2 | −2% | +18% | −1% | 2 / 2 / 1 of 3 |
| HTTP/3 | +9% | +29% | +16% | 3 / 3 / 3 of 3 |

Over plain HTTP, Kong served 34,664, 34,790 and 37,001 requests per second at
16, 64 and 256 connections, against Dwarpal's 72,838, 80,553 and 87,884.

Behind an API key, the build with the portal's per-consumer counters read
−3%, +2% and −7% against the build before it (median of 3, wide spread).
The counters add a map lookup and a few shared atomic adds per keyed
request, so part of that may be real; keeping them per worker thread is a
follow-up.

These runs are on a shared cloud machine, where a few percent either way is
noise. A claim of beating NGINX waits for dedicated hardware.

## Design

See [docs/DESIGN.md](docs/DESIGN.md) for the architecture and roadmap.

## Roadmap

See [ROADMAP.md](ROADMAP.md): where Dwarpal aims to beat NGINX and Kong, and
how each claim gets proved. Benchmark scripts and results are in
[bench/](bench/README.md).

## Development

Built and tested on stable Rust (1.97); CI uses the latest stable.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

`tests/gateway.rs` starts the real binary against a small echo backend and
checks routing, auth, header handling and rate limits end to end, and that
admin API changes and reloads take effect live. The core engine's HTTP
handling is also fuzzed; see [fuzz/](fuzz/README.md).

The docs site is built from this README and `docs/`, so they stay the one
source; `site/pages/` holds the pages that exist only on the site. Build it
with [mdBook](https://rust-lang.github.io/mdBook/) (0.4):

```sh
python3 site/build.py && mdbook serve site
```

To release, set the version in `Cargo.toml` and the chart's `appVersion`,
add `docs/releases/v<version>.md`, merge, and push the tag `v<version>`
(or publish a release on GitHub's site with a new tag `v<version>` on
`main`; the workflow fills in its notes and files).
The release workflow builds the binaries, the multi-arch image and the
chart, publishes the image and chart to the GitHub container registry, and
makes the GitHub release. It also runs as a dry run, publishing nothing, on
pull requests that change it.

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

Dwarpal is an independent project. It is not affiliated with or endorsed by
Cloudflare, F5 (NGINX) or Kong Inc. Pingora, NGINX and Kong are trademarks of
their respective owners.
