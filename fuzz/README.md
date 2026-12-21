# Fuzzing

Fuzz targets for the core engine's HTTP handling, routing, config loading
and the admin API, run with [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) on nightly Rust.

| Target | What it checks |
|---|---|
| `request_head` | Any bytes as a request head: parsing and body framing never panic. |
| `chunked` | Any bytes as a chunked body: the decoder never panics, never takes more bytes than it was given, and gives the same result whether the body arrives at once or in two pieces. |
| `upstream_head` | Any bytes as a client request: when Dwarpal forwards it, the head it writes for the upstream is one well-formed HTTP/1.x message with at most one framing header, exactly one `host`, `x-request-id`, `x-forwarded-for` and `x-forwarded-proto`, and no client API key. |
| `router` | Any path against a few route prefixes: the router never panics, a path it accepts splits into the same segments after an upstream percent-decodes it (no hidden `/`, `\\`, `.` or `..`), the route it picks is the longest prefix that matches whatever the case, and stripping that prefix leaves a path it would also accept. |
| `config` | Any text as a config file: loading never panics, and a config that loads saves and loads back the same. |
| `admin` | Any admin API call with a valid token: the API never panics, and the live config stays valid and saves and loads back the same. Upstream targets that are not IP addresses are skipped, to keep DNS out. |

```sh
cargo install cargo-fuzz
cd fuzz
cargo +nightly fuzz run -O upstream_head corpus/upstream_head seeds/upstream_head -- -max_total_time=300
```

`seeds/` holds starting inputs, including every input that found a bug.
GitHub Actions runs each target for two minutes on changes to the parser,
weekly, and by hand ([workflow](../.github/workflows/fuzz.yml)).

## Found so far

- **Repeated `Content-Length`** (December 2026): a request with the same
  length written twice, as `0` and `0000`, passed the checks and both copies
  went to the upstream. Two servers that read them differently could
  disagree on where the request ends. Both engines now refuse a repeated
  `Content-Length` with 400, as NGINX does, and the core engine sends the
  upstream one canonical value.
