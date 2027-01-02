# Getting started

This guide puts Dwarpal in front of a service on your machine, then adds an
API key, a rate limit and the admin dashboard. It takes about ten minutes.
For a ready-made setup with Prometheus and Jaeger, see the
[Docker Compose quick start](quickstart.md) instead.

## 1. Get Dwarpal

Download the binary for your machine from the
[releases page](https://github.com/rajrr6/dwarpal/releases) and unpack it:

```sh
tar xzf dwarpal-v0.20.0-x86_64-unknown-linux-gnu.tar.gz
cd dwarpal-v0.20.0-x86_64-unknown-linux-gnu
./dwarpal --help
```

Each archive has a `.sha256` file beside it; `sha256sum -c` checks it. You
can also [build from source](building.md) or use the
[container image](install.md).

## 2. Start a service to put behind it

Any HTTP service will do. This one serves the current directory on port
3000:

```sh
python3 -m http.server 3000 --bind 127.0.0.1
```

## 3. Write a config

Save this as `gateway.toml`:

```toml
[server]
listen = "127.0.0.1:8080"

[[upstream]]
name = "hello"
targets = ["127.0.0.1:3000"]

[[route]]
name = "hello"
path_prefix = "/hello"
upstream = "hello"
strip_prefix = true          # /hello/x reaches the service as /x
```

Check it, then start the gateway in a second terminal:

```sh
./dwarpal validate --config gateway.toml
./dwarpal run --config gateway.toml
```

## 4. Send a request

```sh
curl -i http://127.0.0.1:8080/hello/
```

You get the service's directory listing, with an `X-Request-Id` header the
gateway added. A path no route matches gets 404. Each request is logged as
one JSON line, and the gateway checks the service's health every 5 seconds:
if it stops, requests get 503 until it is back.

## 5. Protect a route with an API key

Make a key. Give the `key` line to the caller and put only the `sha256`
line in the config; the key itself is not stored anywhere:

```sh
./dwarpal new-key
```

Add a route that needs a key, with a rate limit, and the key's hash:

```toml
[[route]]
name = "private"
path_prefix = "/private"
upstream = "hello"
strip_prefix = true
auth = "api_key"
rate_limit = { requests_per_second = 2, burst = 3 }

[[api_key]]
name = "my-app"
key_sha256 = "<the sha256 line>"
```

Restart the gateway (or reload it from the dashboard in the next step) and
try it:

```sh
curl -i http://127.0.0.1:8080/private/                        # 401, no key
curl -i -H 'x-api-key: <the key>' http://127.0.0.1:8080/private/  # 200
for i in $(seq 6); do
  curl -s -o /dev/null -w '%{http_code} ' -H 'x-api-key: <the key>' http://127.0.0.1:8080/private/
done; echo                                                    # 200 200 200 429 ...
```

The service never sees the key. It gets `X-Consumer-Name: my-app` instead,
and the 429 answers carry `Retry-After`.

## 6. Open the admin dashboard

Make a second key for the admin token and add its hash:

```toml
[admin]
listen = "127.0.0.1:9901"
token_sha256 = "<the sha256 line of the admin token>"
```

Restart, open <http://127.0.0.1:9901/> and sign in with the token. You see
live traffic and upstream health, and can add or change routes, upstreams
and keys. Changes go live at once and are saved back to `gateway.toml`.

## Next steps

- [Configuration](configuration.md) lists every section and setting.
- Turn on HTTPS, HTTP/2 and HTTP/3, with certificates from files or ACME.
- Use [JWT or mutual TLS](configuration.md) instead of API keys.
- Put [token limits on LLM routes](llm.md) and redact personal data from
  prompts.
- Run it on [Kubernetes](kubernetes.md) with the Helm chart.
