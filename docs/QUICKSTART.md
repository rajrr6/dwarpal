# Quick start

Run Dwarpal in front of a sample service, with the admin dashboard,
Prometheus and Jaeger, and send it some requests. You need Docker with
Compose v2 (`docker compose version`). The first build compiles Dwarpal and
takes a few minutes; after that it starts in seconds.

## 1. Start it

From the repository root:

```sh
docker compose -f examples/docker-compose.yml up -d --build
```

This starts:

| Service | What it is | Address |
|---|---|---|
| `dwarpal` | the gateway | <http://127.0.0.1:8080> |
| | admin dashboard | <http://127.0.0.1:9901> |
| `whoami` | sample service that echoes the request it got | only through the gateway |
| `prometheus` | scrapes Dwarpal's metrics | <http://127.0.0.1:9090> |
| `jaeger` | collects one trace span per request | <http://127.0.0.1:16686> |

Every port is published on 127.0.0.1 only. The config is
[`examples/quickstart/gateway.toml`](../examples/quickstart/gateway.toml).

## 2. Send requests

An open route. The service shows what the gateway sent it, including
`X-Request-Id`, `X-Forwarded-For` and the `Traceparent` header:

```sh
curl http://127.0.0.1:8080/public/
```

A route that needs an API key. Without one you get 401:

```sh
curl -i http://127.0.0.1:8080/private/
```

With the demo key. The key does not reach the service; it gets
`X-Consumer-Name: demo-app` instead:

```sh
curl -H 'x-api-key: demo-key' http://127.0.0.1:8080/private/hello
```

`/public` allows 5 requests a second per client, with bursts of 10. Go past
that and you get 429:

```sh
for i in $(seq 15); do curl -s -o /dev/null -w '%{http_code} ' http://127.0.0.1:8080/public/; done; echo
```

## 3. Use the dashboard

Open <http://127.0.0.1:9901> and sign in with the token `demo-admin-token`.
The Overview tab shows the requests you just sent. Under API keys, create a
key for the `private` route; it is shown once, so copy it, then call:

```sh
curl -H 'x-api-key: <your new key>' http://127.0.0.1:8080/private/
```

Changes made in the dashboard go live at once and are saved, so they
survive a restart. The same is available over the
[admin API](../README.md#admin-api):

```sh
curl -H 'Authorization: Bearer demo-admin-token' http://127.0.0.1:9901/api/stats
```

## 4. Look at metrics and traces

- Prometheus: open <http://127.0.0.1:9090> and query
  `sum by (route, code) (dwarpal_requests_total)`.
- Jaeger: open <http://127.0.0.1:16686>, pick the `dwarpal` service and
  press Find Traces. Each request is a span named after its method and
  route.

## 5. Change the config

The compose file copies `examples/quickstart/gateway.toml` into a volume the
first time it starts, so the dashboard can save its changes. To apply edits
to that file, start over:

```sh
docker compose -f examples/docker-compose.yml down -v
docker compose -f examples/docker-compose.yml up -d
```

## Before you use this for real

The admin token and the API key in the quick-start config are public demo
values. Make your own:

```sh
docker compose -f examples/docker-compose.yml run --rm --no-deps dwarpal new-key
```

Keep the `key` line somewhere safe and put the `sha256` line in the config
in place of the demo one, for `[admin]` and for each `[[api_key]]`. Then:

- Keep the admin port private. The quick start sets `allow_remote = true`
  only because the gateway runs in a container; for anything beyond your
  own machine, serve the dashboard over HTTPS with `[admin.tls]`.
- Turn on HTTPS for clients with `[server.tls]`, from files or with ACME.
- Lower `sample_ratio` in `[tracing]` for busy gateways.

Every setting is described in the [README](../README.md#configuration), and
[`examples/gateway.toml`](../examples/gateway.toml) is a commented example.

## Stop it

```sh
docker compose -f examples/docker-compose.yml down -v
```

`-v` also deletes the saved config; leave it out to keep dashboard changes.
