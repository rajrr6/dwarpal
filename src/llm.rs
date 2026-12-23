// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Token limits and provider routing for routes that front LLM APIs.
//!
//! Both engines call it the same way:
//!
//! 1. Before forwarding, after auth and rate limits, with the whole request
//!    body (at most `max_body_bytes()`): [`Llm::check`]. It refuses a key
//!    that is out of tokens, picks the provider for the request's model,
//!    and hands back the headers that sign in to it.
//! 2. After the upstream's head: [`Llm::observe`], once.
//! 3. For each body chunk as it streams: [`Llm::feed`]. It does no I/O and
//!    keeps at most a bounded tail of the body, to find the token counts
//!    the provider reports (JSON or server-sent events).
//! 4. At the end: [`Llm::finish`], which charges the tokens really used.
//!
//! Limits are token buckets per route and key (or client IP on an open
//! route), refilled each minute's worth per minute. A request reserves its
//! estimate when it starts: the prompt, guessed as a quarter of the body's
//! bytes, plus the output it asks for. When it ends the reservation is
//! replaced by what the provider reported, or by the estimate when it
//! reported nothing. A failed upstream answer gives the reservation back.
//! A bucket can go below zero when a request uses more than it reserved;
//! the next requests then wait until it refills.

use crate::config::{LlmConfig, LlmProviderConfig, LlmRouteConfig};
use dashmap::DashMap;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Most buckets kept before idle ones are dropped.
const MAX_BUCKETS: usize = 100_000;

/// How much of a non-streaming JSON answer is kept to read its usage.
const MAX_JSON_BODY: usize = 1024 * 1024;

/// Largest single server-sent event looked at.
const MAX_EVENT: usize = 64 * 1024;

/// What the engine passes to [`Llm::check`].
pub struct LlmRequest<'a> {
    pub route: &'a str,
    /// The key's name, or `None` on an open route.
    pub consumer: Option<&'a str>,
    pub client_ip: &'a str,
    pub method: &'a str,
    pub path: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: &'a [u8],
    /// Whether an `[[upstream]]` has a healthy target now. A provider whose
    /// upstream has none is skipped for the next one that serves the model.
    pub available: &'a dyn Fn(&str) -> bool,
}

/// What [`Llm::check`] decided.
#[derive(Debug)]
pub enum Decision {
    Allow {
        /// The `[[upstream]]` to use instead of the route's, if a provider
        /// was picked by model.
        upstream: Option<String>,
        /// Headers to set on the upstream request, such as the provider's
        /// key. They replace any the client sent.
        set_headers: Vec<(String, String)>,
        /// The body to send instead of the client's, when the route
        /// redacts and something was redacted.
        body: Option<Vec<u8>>,
        ticket: Ticket,
    },
    Refuse {
        status: u16,
        error: &'static str,
        message: String,
        retry_after: Option<u64>,
    },
}

/// One request's token accounting, from `check` to `finish`.
#[derive(Debug)]
pub struct Ticket {
    bucket: String,
    route: String,
    consumer: Option<String>,
    /// Tokens taken from the bucket when the request started.
    reserved: u64,
    /// Used when the provider reports nothing.
    estimate: u64,
    ok: bool,
    streaming: bool,
    /// Non-streaming: the body so far (bounded). Streaming: the unfinished
    /// last line.
    buf: Vec<u8>,
    overflowed: bool,
    usage: Usage,
}

/// Token counts a provider reported. Each field keeps the largest value
/// seen, which suits both one final total and running totals in a stream.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Usage {
    input: Option<u64>,
    output: Option<u64>,
    total: Option<u64>,
}

impl Usage {
    fn merge(&mut self, v: &Value) {
        let field = |names: &[&str]| names.iter().find_map(|n| v.get(*n)?.as_u64());
        // `None` sorts below any `Some`, so this keeps the larger count.
        let max = |a: Option<u64>, b: Option<u64>| a.max(b);
        // OpenAI-style: prompt/completion; Messages-API-style and the
        // Responses API: input/output.
        self.input = max(self.input, field(&["prompt_tokens", "input_tokens"]));
        self.output = max(self.output, field(&["completion_tokens", "output_tokens"]));
        self.total = max(self.total, field(&["total_tokens"]));
    }

    fn tokens(&self) -> Option<u64> {
        match (self.input, self.output, self.total) {
            (Some(i), Some(o), _) => Some(i + o),
            (_, _, Some(t)) => Some(t),
            (Some(i), None, None) => Some(i),
            (None, Some(o), None) => Some(o),
            (None, None, None) => None,
        }
    }

    /// Finds `usage` objects anywhere in `v` (OpenAI-style answers put it at
    /// the top, Messages-API-style streams under `message` or at the top,
    /// the Responses API under `response`).
    fn scan(&mut self, v: &Value) {
        match v {
            Value::Object(map) => {
                if let Some(u) = map.get("usage") {
                    self.merge(u);
                }
                for (k, child) in map {
                    if k != "usage" {
                        self.scan(child);
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|i| self.scan(i)),
            _ => {}
        }
    }
}

/// Tokens used, per route and key, since the gateway started.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct TokenUsage {
    pub requests: u64,
    pub tokens: u64,
    /// Requests whose answer reported no token counts, charged by estimate.
    pub estimated: u64,
    pub refused: u64,
}

#[derive(Debug)]
struct Bucket {
    /// Tokens left; below zero after a request used more than it reserved.
    tokens: f64,
    updated: Instant,
}

/// State kept across config reloads.
#[derive(Debug, Default)]
struct State {
    buckets: DashMap<String, Mutex<Bucket>>,
    usage: DashMap<(String, String), Mutex<TokenUsage>>,
    /// Bytes held for LLM request bodies now, counted as `max_body_bytes`
    /// per request.
    buffered: AtomicUsize,
}

/// Room for one request body, given back when dropped.
#[derive(Debug)]
pub struct BodyPermit {
    state: Arc<State>,
    bytes: usize,
}

impl Drop for BodyPermit {
    fn drop(&mut self) {
        self.state.buffered.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

struct Provider {
    upstream: String,
    models: Vec<String>,
    /// The header to set, or `None` when no key is configured.
    header: Option<(String, String)>,
    /// Set when `key_env` names a variable that is not set.
    missing_key: Option<String>,
}

struct Route {
    tokens_per_minute: u64,
    max_tokens_per_request: Option<u64>,
    providers: Vec<Provider>,
    redactor: Option<crate::redact::Redactor>,
}

/// The LLM limits for one config. Rebuilt on reload with
/// [`Llm::rebuild`], keeping buckets and counts.
pub struct Llm {
    max_body_bytes: usize,
    max_buffered_bytes: usize,
    routes: HashMap<String, Route>,
    state: Arc<State>,
}

impl std::fmt::Debug for Llm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Llm")
            .field("max_body_bytes", &self.max_body_bytes)
            .field("routes", &self.routes.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

fn provider(p: &LlmProviderConfig, env: &dyn Fn(&str) -> Option<String>) -> Provider {
    let header_name = if p.key_header.is_empty() {
        "authorization".to_string()
    } else {
        p.key_header.to_ascii_lowercase()
    };
    let prefix = p.key_prefix.clone().unwrap_or_else(|| {
        if header_name == "authorization" {
            "Bearer ".into()
        } else {
            String::new()
        }
    });
    let (header, missing_key) = if p.key_env.is_empty() {
        (None, None)
    } else {
        // A value that is not a valid header value (a line break, say) is
        // treated as missing: it must never be written into a request head.
        match env(&p.key_env)
            .map(|k| format!("{prefix}{}", k.trim()))
            .filter(|v| v.len() > prefix.len() && http::HeaderValue::from_str(v).is_ok())
        {
            Some(value) => (Some((header_name, value)), None),
            None => (None, Some(p.key_env.clone())),
        }
    };
    Provider {
        upstream: p.upstream.clone(),
        models: p.models.clone(),
        header,
        missing_key,
    }
}

fn route(r: &LlmRouteConfig, env: &dyn Fn(&str) -> Option<String>) -> Route {
    Route {
        tokens_per_minute: r.tokens_per_minute,
        max_tokens_per_request: r.max_tokens_per_request,
        providers: r.providers.iter().map(|p| provider(p, env)).collect(),
        // The patterns were checked when the config loaded.
        redactor: crate::redact::Redactor::new(&r.redact, &r.redact_patterns)
            .ok()
            .flatten(),
    }
}

/// `*` matches any text, including none; everything else matches itself.
fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(i) => rest = &rest[i + part.len()..],
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

/// Output tokens the request asks for, under any provider's field name.
fn asked_output(body: &Value) -> Option<u64> {
    ["max_tokens", "max_completion_tokens", "max_output_tokens"]
        .iter()
        .find_map(|f| body.get(*f)?.as_u64())
}

impl Llm {
    /// Builds from config, reading provider keys from the environment.
    pub fn new(cfg: &LlmConfig) -> Llm {
        Llm::with_env(cfg, Arc::default(), &|name| std::env::var(name).ok())
    }

    /// Builds for a new config, keeping this one's buckets and counts.
    pub fn rebuild(&self, cfg: &LlmConfig) -> Llm {
        Llm::with_env(cfg, Arc::clone(&self.state), &|name| {
            std::env::var(name).ok()
        })
    }

    fn with_env(cfg: &LlmConfig, state: Arc<State>, env: &dyn Fn(&str) -> Option<String>) -> Llm {
        Llm {
            max_body_bytes: cfg.max_body_bytes,
            max_buffered_bytes: cfg.max_buffered_bytes,
            routes: cfg
                .routes
                .iter()
                .map(|r| (r.route.clone(), route(r, env)))
                .collect(),
            state,
        }
    }

    /// True when `route` has LLM limits, so its request body must be read
    /// whole (up to `max_body_bytes`) and passed to `check`.
    pub fn applies_to(&self, route: &str) -> bool {
        self.routes.contains_key(route)
    }

    /// Largest request body to read on an LLM route.
    pub fn max_body_bytes(&self) -> usize {
        self.max_body_bytes
    }

    /// Room to read one request body, or `None` when the requests in
    /// progress already hold `max_buffered_bytes`. Take it before reading,
    /// and keep it until the request ends.
    pub fn reserve_body(&self) -> Option<BodyPermit> {
        let bytes = self.max_body_bytes;
        let cap = self.max_buffered_bytes;
        let mut held = self.state.buffered.load(Ordering::Relaxed);
        loop {
            if held + bytes > cap {
                return None;
            }
            match self.state.buffered.compare_exchange_weak(
                held,
                held + bytes,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(now) => held = now,
            }
        }
        Some(BodyPermit {
            state: Arc::clone(&self.state),
            bytes,
        })
    }

    /// Decides whether a request may go on, and where.
    pub fn check(&self, req: &LlmRequest<'_>) -> Decision {
        let Some(route) = self.routes.get(req.route) else {
            return Decision::Allow {
                upstream: None,
                set_headers: Vec::new(),
                body: None,
                ticket: self.ticket(req, String::new(), 0, 0),
            };
        };
        let mut json: Option<Value> = serde_json::from_slice(req.body).ok();
        // Personal data out before anything else reads the body, so it
        // never reaches a provider.
        let body = route
            .redactor
            .as_ref()
            .and_then(|r| r.redact_body(req.body, json.as_mut()));
        let output = json.as_ref().and_then(asked_output);
        if let (Some(max), Some(asked)) = (route.max_tokens_per_request, output)
            && asked > max
        {
            return self.refuse(
                req,
                400,
                "too_many_tokens",
                format!("this request asks for {asked} output tokens; the most allowed is {max}"),
                None,
            );
        }

        // Provider by model.
        let model = json
            .as_ref()
            .and_then(|v| v.get("model"))
            .and_then(Value::as_str);
        let (upstream, set_headers) = if route.providers.is_empty() {
            (None, Vec::new())
        } else {
            // Every provider that serves the model, in config order; the
            // first one that is set up and has a healthy target wins.
            let mut serving = route
                .providers
                .iter()
                .filter(|p| {
                    p.models.is_empty()
                        || model.is_some_and(|m| p.models.iter().any(|g| glob(g, m)))
                })
                .peekable();
            if serving.peek().is_none() {
                let message = match model {
                    Some(m) => format!("no provider on this route serves model '{m}'"),
                    None => "the request names no model, and this route needs one".into(),
                };
                return self.refuse(req, 400, "unknown_model", message, None);
            }
            let chosen = serving.find(|p| {
                if let Some(var) = &p.missing_key {
                    eprintln!(
                        "dwarpal: llm provider '{}' key variable {var} is not set",
                        p.upstream
                    );
                    return false;
                }
                (req.available)(&p.upstream)
            });
            let Some(p) = chosen else {
                return self.refuse(
                    req,
                    503,
                    "provider_unavailable",
                    "no provider for this model is set up and reachable".into(),
                    None,
                );
            };
            (Some(p.upstream.clone()), p.header.iter().cloned().collect())
        };

        // Budget: reserve the estimate, or say when it will fit.
        let estimate = (req.body.len() as u64).div_ceil(4) + output.unwrap_or(0);
        let who = match req.consumer {
            Some(c) => format!("key:{c}"),
            None => format!("ip:{}", req.client_ip),
        };
        let bucket = format!("{}|{who}", req.route);
        let per_minute = route.tokens_per_minute as f64;
        // A request larger than a whole minute's budget can never fit; it
        // may still go when the bucket is full, so it can be served at all.
        let need = (estimate as f64).min(per_minute);
        if let Err(wait) = self.take(&bucket, per_minute, need, estimate as f64) {
            return self.refuse(
                req,
                429,
                "token_limit",
                format!(
                    "this key is out of tokens on this route ({} per minute); try again in {wait} s",
                    route.tokens_per_minute
                ),
                Some(wait),
            );
        }
        Decision::Allow {
            upstream,
            set_headers,
            body,
            ticket: self.ticket(req, bucket, estimate, estimate),
        }
    }

    /// Takes `charge` tokens if `need` are there, refilling first. On a
    /// refusal, returns the seconds until `need` will be.
    fn take(&self, bucket: &str, per_minute: f64, need: f64, charge: f64) -> Result<(), u64> {
        if self.state.buckets.len() > MAX_BUCKETS {
            let cutoff = Instant::now() - std::time::Duration::from_secs(120);
            self.state
                .buckets
                .retain(|_, b| b.get_mut().map(|b| b.updated > cutoff).unwrap_or(false));
        }
        let entry = self
            .state
            .buckets
            .entry(bucket.to_string())
            .or_insert_with(|| {
                Mutex::new(Bucket {
                    tokens: per_minute,
                    updated: Instant::now(),
                })
            });
        let mut b = entry.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let secs = now.duration_since(b.updated).as_secs_f64();
        b.tokens = (b.tokens + secs * per_minute / 60.0).min(per_minute);
        b.updated = now;
        if b.tokens >= need {
            b.tokens -= charge;
            Ok(())
        } else {
            let wait = ((need - b.tokens) * 60.0 / per_minute).ceil().max(1.0);
            Err(wait as u64)
        }
    }

    /// Gives back `tokens` (negative: takes more).
    fn give_back(&self, bucket: &str, tokens: f64) {
        if let Some(entry) = self.state.buckets.get(bucket) {
            let mut b = entry.lock().unwrap_or_else(|e| e.into_inner());
            b.tokens += tokens;
        }
    }

    fn ticket(&self, req: &LlmRequest<'_>, bucket: String, reserved: u64, estimate: u64) -> Ticket {
        Ticket {
            bucket,
            route: req.route.to_string(),
            consumer: req.consumer.map(str::to_string),
            reserved,
            estimate,
            ok: false,
            streaming: false,
            buf: Vec::new(),
            overflowed: false,
            usage: Usage::default(),
        }
    }

    fn refuse(
        &self,
        req: &LlmRequest<'_>,
        status: u16,
        error: &'static str,
        message: String,
        retry_after: Option<u64>,
    ) -> Decision {
        self.count(req.route, req.consumer, |u| u.refused += 1);
        Decision::Refuse {
            status,
            error,
            message,
            retry_after,
        }
    }

    fn count(&self, route: &str, consumer: Option<&str>, f: impl FnOnce(&mut TokenUsage)) {
        let key = (route.to_string(), consumer.unwrap_or("").to_string());
        let entry = self.state.usage.entry(key).or_default();
        f(&mut entry.lock().unwrap_or_else(|e| e.into_inner()));
    }

    /// The upstream's status and headers, once, before any body.
    pub fn observe(&self, t: &mut Ticket, status: u16, headers: &[(&str, &str)]) {
        t.ok = (200..300).contains(&status);
        t.streaming = headers.iter().any(|(n, v)| {
            n.eq_ignore_ascii_case("content-type")
                && v.trim_start()
                    .to_ascii_lowercase()
                    .starts_with("text/event-stream")
        });
    }

    /// One chunk of the response body. No I/O, bounded memory.
    pub fn feed(&self, t: &mut Ticket, chunk: &[u8]) {
        if !t.ok || t.bucket.is_empty() {
            return;
        }
        if !t.streaming {
            if t.buf.len() + chunk.len() > MAX_JSON_BODY {
                t.overflowed = true;
                t.buf = Vec::new();
            } else if !t.overflowed {
                t.buf.extend_from_slice(chunk);
            }
            return;
        }
        // Server-sent events: look at each complete `data:` line that
        // mentions usage. The unfinished last line waits for the next chunk.
        t.buf.extend_from_slice(chunk);
        let mut start = 0;
        while let Some(nl) = t.buf[start..].iter().position(|&b| b == b'\n') {
            let line = &t.buf[start..start + nl];
            start += nl + 1;
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if let Some(data) = line.strip_prefix(b"data:")
                && data.windows(7).any(|w| w == b"\"usage\"")
                && let Ok(v) = serde_json::from_slice::<Value>(data.trim_ascii())
            {
                t.usage.scan(&v);
            }
        }
        t.buf.drain(..start);
        if t.buf.len() > MAX_EVENT {
            // An event this long is not one we can read; skip it.
            t.buf.clear();
        }
    }

    /// Ends the request: charges what was used and counts it.
    pub fn finish(&self, mut t: Ticket) {
        if t.bucket.is_empty() {
            return;
        }
        if t.ok
            && !t.streaming
            && !t.overflowed
            && let Ok(v) = serde_json::from_slice::<Value>(&t.buf)
        {
            t.usage.scan(&v);
        }
        let used = if t.ok { t.usage.tokens() } else { Some(0) };
        let charged = used.unwrap_or(t.estimate);
        self.give_back(&t.bucket, t.reserved as f64 - charged as f64);
        self.count(&t.route, t.consumer.as_deref(), |u| {
            u.requests += 1;
            u.tokens += charged;
            if used.is_none() {
                u.estimated += 1;
            }
        });
    }

    /// Tokens used on `route` by `consumer` (`None`: open-route traffic).
    pub fn usage(&self, route: &str, consumer: Option<&str>) -> TokenUsage {
        let key = (route.to_string(), consumer.unwrap_or("").to_string());
        self.state
            .usage
            .get(&key)
            .map(|u| u.lock().unwrap_or_else(|e| e.into_inner()).clone())
            .unwrap_or_default()
    }

    /// Every route and consumer with use counted, sorted by route then
    /// consumer. The consumer is empty for open-route traffic.
    pub fn all_usage(&self) -> Vec<(String, String, TokenUsage)> {
        let mut out: Vec<(String, String, TokenUsage)> = self
            .state
            .usage
            .iter()
            .map(|e| {
                let (route, consumer) = e.key().clone();
                let u = e.value().lock().unwrap_or_else(|p| p.into_inner()).clone();
                (route, consumer, u)
            })
            .collect();
        out.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        out
    }

    /// Tokens one consumer used, over all routes.
    pub fn consumer_tokens(&self, consumer: &str) -> u64 {
        self.state
            .usage
            .iter()
            .filter(|e| e.key().1 == consumer)
            .map(|e| e.value().lock().map(|u| u.tokens).unwrap_or(0))
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn cfg(llm: &str) -> LlmConfig {
        Config::from_toml(&format!(
            r#"
[server]
listen = "127.0.0.1:8080"

[[upstream]]
name = "openai"
targets = ["127.0.0.1:3001"]

[[upstream]]
name = "provider-b"
targets = ["127.0.0.1:3002"]

[[upstream]]
name = "primary"
targets = ["127.0.0.1:3003"]

[[upstream]]
name = "backup"
targets = ["127.0.0.1:3004"]

[[upstream]]
name = "last"
targets = ["127.0.0.1:3005"]

[[route]]
name = "chat"
path_prefix = "/chat"
upstream = "openai"

[[route]]
name = "plain"
path_prefix = "/plain"
upstream = "openai"

{llm}
"#
        ))
        .unwrap()
        .llm
        .unwrap()
    }

    const TWO_PROVIDERS: &str = r#"
[llm]
max_body_bytes = 4096

[[llm.route]]
route = "chat"
tokens_per_minute = 1000
max_tokens_per_request = 500

[[llm.route.provider]]
upstream = "openai"
models = ["gpt-*", "o?"]
key_env = "OPENAI_KEY"

[[llm.route.provider]]
upstream = "provider-b"
models = ["model-b-*"]
key_env = "PROVIDER_B_KEY"
key_header = "x-api-key"
"#;

    fn llm(text: &str) -> Llm {
        Llm::with_env(&cfg(text), Arc::default(), &|name| match name {
            "OPENAI_KEY" => Some("sk-openai".into()),
            "PROVIDER_B_KEY" => Some("sk-b".into()),
            _ => None,
        })
    }

    fn req<'a>(body: &'a str, consumer: Option<&'a str>) -> LlmRequest<'a> {
        LlmRequest {
            route: "chat",
            consumer,
            client_ip: "10.0.0.1",
            method: "POST",
            path: "/chat/completions",
            headers: &[],
            body: body.as_bytes(),
            available: &|_| true,
        }
    }

    fn allow(d: Decision) -> (Option<String>, Vec<(String, String)>, Ticket) {
        match d {
            Decision::Allow {
                upstream,
                set_headers,
                ticket,
                ..
            } => (upstream, set_headers, ticket),
            Decision::Refuse { message, .. } => panic!("refused: {message}"),
        }
    }

    fn refusal(d: Decision) -> (u16, &'static str, Option<u64>) {
        match d {
            Decision::Refuse {
                status,
                error,
                retry_after,
                ..
            } => (status, error, retry_after),
            Decision::Allow { .. } => panic!("allowed"),
        }
    }

    #[test]
    fn routes_by_model_and_signs_in() {
        let l = llm(TWO_PROVIDERS);
        assert!(l.applies_to("chat") && !l.applies_to("plain"));
        assert_eq!(l.max_body_bytes(), 4096);

        let (up, headers, _) =
            allow(l.check(&req(r#"{"model":"gpt-5","max_tokens":10}"#, Some("a"))));
        assert_eq!(up.as_deref(), Some("openai"));
        assert_eq!(
            headers,
            [("authorization".into(), "Bearer sk-openai".into())]
        );

        let (up, headers, _) = allow(l.check(&req(r#"{"model":"model-b-x"}"#, Some("a"))));
        assert_eq!(up.as_deref(), Some("provider-b"));
        assert_eq!(headers, [("x-api-key".into(), "sk-b".into())]);

        assert_eq!(
            refusal(l.check(&req(r#"{"model":"llama"}"#, Some("a")))),
            (400, "unknown_model", None)
        );
        assert_eq!(
            refusal(l.check(&req("not json", Some("a")))),
            (400, "unknown_model", None)
        );
        assert_eq!(
            refusal(l.check(&req(r#"{"model":"gpt-5","max_tokens":501}"#, Some("a")))),
            (400, "too_many_tokens", None)
        );
        assert_eq!(l.usage("chat", Some("a")).refused, 3);

        // A route without limits passes untouched.
        let other = LlmRequest {
            route: "plain",
            ..req("{}", Some("a"))
        };
        let (up, headers, t) = allow(l.check(&other));
        assert!(up.is_none() && headers.is_empty());
        l.finish(t);
        assert_eq!(l.usage("plain", Some("a")), TokenUsage::default());
    }

    #[test]
    fn a_missing_provider_key_fails_closed() {
        let l = Llm::with_env(&cfg(TWO_PROVIDERS), Arc::default(), &|_| None);
        assert_eq!(
            refusal(l.check(&req(r#"{"model":"gpt-5"}"#, Some("a")))),
            (503, "provider_unavailable", None)
        );
        // A key with a line break would split the request head: it counts
        // as missing.
        let l = Llm::with_env(&cfg(TWO_PROVIDERS), Arc::default(), &|_| {
            Some("sk-x\r\nx-evil: 1".into())
        });
        assert_eq!(
            refusal(l.check(&req(r#"{"model":"gpt-5"}"#, Some("a")))),
            (503, "provider_unavailable", None)
        );
    }

    const FALLBACK: &str = r#"
[llm]

[[llm.route]]
route = "chat"
tokens_per_minute = 1000
redact = ["email"]

[[llm.route.provider]]
upstream = "primary"
models = ["gpt-*"]
key_env = "OPENAI_KEY"

[[llm.route.provider]]
upstream = "backup"
models = ["gpt-*"]
key_env = "UNSET_KEY"

[[llm.route.provider]]
upstream = "last"
models = ["gpt-*"]
"#;

    #[test]
    fn falls_back_to_the_next_provider_that_can_serve() {
        let l = llm(FALLBACK);
        let body = r#"{"model":"gpt-5"}"#;
        let (up, headers, _) = allow(l.check(&req(body, Some("a"))));
        assert_eq!(up.as_deref(), Some("primary"));
        assert_eq!(headers[0].1, "Bearer sk-openai");
        // The primary has no healthy target; the backup has no key: the
        // last one gets it, with no key of the others.
        let down = |name: &str| name != "primary";
        let r = LlmRequest {
            available: &down,
            ..req(body, Some("a"))
        };
        let (up, headers, _) = allow(l.check(&r));
        assert_eq!(up.as_deref(), Some("last"));
        assert!(headers.is_empty());
        // None can: 503, and the model is still known.
        let none = |_: &str| false;
        let r = LlmRequest {
            available: &none,
            ..req(body, Some("a"))
        };
        assert_eq!(refusal(l.check(&r)), (503, "provider_unavailable", None));
        assert_eq!(
            refusal(l.check(&req(r#"{"model":"other"}"#, Some("a")))),
            (400, "unknown_model", None)
        );
    }

    #[test]
    fn buffered_bodies_have_a_ceiling() {
        let l = llm(&FALLBACK.replace(
            "[llm]\n",
            "[llm]\nmax_body_bytes = 100\nmax_buffered_bytes = 250\n",
        ));
        let a = l.reserve_body().unwrap();
        let b = l.reserve_body().unwrap();
        assert!(l.reserve_body().is_none());
        drop(a);
        let c = l.reserve_body().unwrap();
        drop((b, c));
        assert!(l.reserve_body().is_some());
    }

    #[test]
    fn redacts_the_body_before_it_goes_out() {
        let l = llm(FALLBACK);
        let d = l.check(&req(
            r#"{"model":"gpt-5","messages":[{"role":"user","content":"write to me@x.io"}]}"#,
            Some("a"),
        ));
        let Decision::Allow { body: Some(b), .. } = d else {
            panic!("no redacted body");
        };
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(v["messages"][0]["content"], "write to [email]");
        let d = l.check(&req(r#"{"model":"gpt-5","messages":[]}"#, Some("a")));
        assert!(matches!(d, Decision::Allow { body: None, .. }));
    }

    #[test]
    fn charges_what_the_provider_reports() {
        let l = llm(TWO_PROVIDERS);
        // 400 bytes of prompt -> 100 tokens, plus 100 asked: 200 reserved.
        let body = format!(
            r#"{{"model":"gpt-5","max_tokens":100,"x":"{}"}}"#,
            "a".repeat(359)
        );
        assert_eq!(body.len(), 400);
        let (_, _, mut t) = allow(l.check(&req(&body, Some("a"))));
        l.observe(&mut t, 200, &[("content-type", "application/json")]);
        let answer = r#"{"choices":[],"usage":{"prompt_tokens":90,"completion_tokens":610,"total_tokens":700}}"#;
        l.feed(&mut t, &answer.as_bytes()[..20]);
        l.feed(&mut t, &answer.as_bytes()[20..]);
        l.finish(t);
        let u = l.usage("chat", Some("a"));
        assert_eq!((u.requests, u.tokens, u.estimated), (1, 700, 0));
        assert_eq!(l.consumer_tokens("a"), 700);
        // 1000 - 700 = 300 left: a 200-token request fits, the next not.
        allow(l.check(&req(&body, Some("a"))));
        let (status, error, wait) = refusal(l.check(&req(&body, Some("a"))));
        assert_eq!((status, error), (429, "token_limit"));
        assert!(wait.is_some_and(|w| (1..=60).contains(&w)), "{wait:?}");
        // Another key has its own budget.
        allow(l.check(&req(&body, Some("b"))));
    }

    #[test]
    fn reads_streamed_usage() {
        let l = llm(TWO_PROVIDERS);
        // Messages-API-style: input in message_start, output totals in message_delta.
        let (_, _, mut t) = allow(l.check(&req(r#"{"model":"model-b-x"}"#, Some("a"))));
        l.observe(
            &mut t,
            200,
            &[("Content-Type", "text/event-stream; charset=utf-8")],
        );
        let stream = concat!(
            "event: message_start\r\n",
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":25,\"output_tokens\":1}}}\r\n\r\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"delta\":{\"text\":\"hi\"}}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":15}}\n\n",
        );
        // Split mid-line, the way chunks arrive.
        for piece in stream.as_bytes().chunks(17) {
            l.feed(&mut t, piece);
        }
        l.finish(t);
        assert_eq!(l.usage("chat", Some("a")).tokens, 40);

        // OpenAI: a last chunk with usage, then [DONE].
        let (_, _, mut t) = allow(l.check(&req(r#"{"model":"gpt-5"}"#, Some("b"))));
        l.observe(&mut t, 200, &[("content-type", "text/event-stream")]);
        l.feed(&mut t, b"data: {\"choices\":[{\"delta\":{}}]}\n\n");
        l.feed(&mut t, b"data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3,\"total_tokens\":10}}\n\ndata: [DONE]\n\n");
        l.finish(t);
        assert_eq!(l.usage("chat", Some("b")).tokens, 10);
    }

    #[test]
    fn estimates_when_nothing_is_reported_and_refunds_failures() {
        let l = llm(TWO_PROVIDERS);
        let body = r#"{"model":"gpt-5","max_tokens":20}"#;
        let estimate = (body.len() as u64).div_ceil(4) + 20;
        let (_, _, mut t) = allow(l.check(&req(body, Some("a"))));
        l.observe(&mut t, 200, &[("content-type", "application/json")]);
        l.feed(&mut t, b"{\"no\":\"usage\"}");
        l.finish(t);
        let u = l.usage("chat", Some("a"));
        assert_eq!((u.tokens, u.estimated), (estimate, 1));

        let (_, _, mut t) = allow(l.check(&req(body, Some("a"))));
        l.observe(&mut t, 502, &[]);
        l.feed(&mut t, b"bad gateway");
        l.finish(t);
        assert_eq!(
            l.usage("chat", Some("a")).tokens,
            estimate,
            "failures cost nothing"
        );

        // An answer too big to keep is charged by estimate, not misread.
        let (_, _, mut t) = allow(l.check(&req(body, Some("a"))));
        l.observe(&mut t, 200, &[]);
        l.feed(&mut t, &vec![b' '; MAX_JSON_BODY]);
        l.feed(&mut t, br#"{"usage":{"total_tokens":1}}"#);
        l.finish(t);
        assert_eq!(l.usage("chat", Some("a")).tokens, 2 * estimate);
    }

    #[test]
    fn open_routes_limit_by_ip_and_buckets_survive_reload() {
        let l = llm(TWO_PROVIDERS);
        let big = format!(
            r#"{{"model":"gpt-5","max_tokens":500,"p":"{}"}}"#,
            "a".repeat(1800)
        );
        // About 960 tokens reserved of 1000, and charged by estimate.
        let (_, _, mut t) = allow(l.check(&req(&big, None)));
        l.observe(&mut t, 200, &[]);
        l.finish(t);
        assert_eq!(refusal(l.check(&req(&big, None))).0, 429);
        let other_ip = LlmRequest {
            client_ip: "10.0.0.2",
            ..req(&big, None)
        };
        allow(l.check(&other_ip));
        // A reload keeps the empty bucket.
        let reloaded = Llm::with_env(&cfg(TWO_PROVIDERS), Arc::clone(&l.state), &|_| {
            Some("k".into())
        });
        assert_eq!(refusal(reloaded.check(&req(&big, None))).0, 429);
    }

    #[test]
    fn globs() {
        for (p, t, want) in [
            ("gpt-*", "gpt-5", true),
            ("gpt-*", "gpt-", true),
            ("gpt-*", "xgpt-5", false),
            ("*-mini", "gpt-5-mini", true),
            ("o?", "o?", true),
            ("o?", "o1", false),
            ("a*b*c", "aXbYc", true),
            ("a*b*c", "aXcYb", false),
            ("exact", "exact", true),
            ("exact", "exactly", false),
            ("*", "", true),
        ] {
            assert_eq!(glob(p, t), want, "{p} {t}");
        }
    }

    #[test]
    fn config_is_checked() {
        let base = |llm: &str| {
            Config::from_toml(&format!(
                "[server]\nlisten = \"127.0.0.1:8080\"\n[[upstream]]\nname = \"u\"\ntargets = [\"127.0.0.1:1\"]\n[[route]]\nname = \"chat\"\npath_prefix = \"/chat\"\nupstream = \"u\"\n{llm}"
            ))
        };
        let ok = "[llm]\n[[llm.route]]\nroute = \"chat\"\ntokens_per_minute = 10\n";
        let c = base(ok).unwrap();
        assert_eq!(c.llm.as_ref().unwrap().max_body_bytes, 1024 * 1024);
        assert_eq!(Config::from_toml(&c.to_toml().unwrap()).unwrap(), c);
        for (bad, want) in [
            ("[llm]\nmax_body_bytes = 0\n", "max_body_bytes"),
            (
                "[llm]\n[[llm.route]]\nroute = \"nope\"\ntokens_per_minute = 10\n",
                "not a [[route]]",
            ),
            (
                "[llm]\n[[llm.route]]\nroute = \"chat\"\ntokens_per_minute = 0\n",
                "at least 1",
            ),
            (
                &format!("{ok}[[llm.route]]\nroute = \"chat\"\ntokens_per_minute = 5\n"),
                "set twice",
            ),
            (
                &format!("{ok}[[llm.route.provider]]\nupstream = \"x\"\n"),
                "unknown upstream",
            ),
            (
                &format!("{ok}[[llm.route.provider]]\nupstream = \"u\"\nkey_env = \"A-B\"\n"),
                "environment variable",
            ),
            (
                &format!("{ok}[[llm.route.provider]]\nupstream = \"u\"\nkey_header = \"x_key\"\n"),
                "header name",
            ),
        ] {
            let e = base(bad).unwrap_err();
            assert!(e.0.contains(want), "{bad}: {e}");
        }
    }

    #[test]
    fn the_runtime_keeps_buckets_across_a_reload() {
        use crate::runtime::Runtime;
        let text = |tpm: u64| {
            format!(
                "[server]\nlisten = \"127.0.0.1:8080\"\n[[upstream]]\nname = \"u\"\ntargets = [\"127.0.0.1:1\"]\nhealth_check_interval_secs = 0\n[[route]]\nname = \"chat\"\npath_prefix = \"/chat\"\nupstream = \"u\"\n[llm]\n[[llm.route]]\nroute = \"chat\"\ntokens_per_minute = {tpm}\n"
            )
        };
        let first = Runtime::build(Config::from_toml(&text(100)).unwrap()).unwrap();
        let l = first.llm.as_ref().unwrap();
        let body = "x".repeat(380); // 95 tokens
        let (_, _, mut t) = allow(l.check(&req(&body, Some("a"))));
        l.observe(&mut t, 200, &[]);
        l.finish(t);
        let (second, _) =
            Runtime::build_reusing(Config::from_toml(&text(100)).unwrap(), Some(&first)).unwrap();
        let l2 = second.llm.as_ref().unwrap();
        assert_eq!(l2.usage("chat", Some("a")).tokens, 95);
        assert_eq!(refusal(l2.check(&req(&body, Some("a")))).0, 429);
    }

    #[test]
    fn types_cross_threads() {
        fn send_sync<T: Send + Sync>() {}
        send_sync::<Llm>();
        send_sync::<Ticket>();
        send_sync::<Decision>();
    }
}
