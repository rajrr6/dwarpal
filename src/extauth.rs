// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! External authorization: routes with `auth = "ext"` ask a service of
//! your own (an auth service, OPA, an LDAP or OAuth bridge) about each
//! request before it goes upstream, as Traefik's ForwardAuth and Envoy's
//! `ext_authz` (HTTP mode) do.
//!
//! The gateway sends the service the request's method and path (the
//! service URL's path in front), the chosen headers and its own
//! `x-forwarded-*` headers, never the body. A 2xx answer lets the request
//! through, with some of the answer's headers copied onto the upstream
//! request and, optionally, one naming the consumer. Any other answer goes
//! back to the client as it is (status, body up to 64 KiB, and its
//! `www-authenticate`, `location`, `set-cookie` and `content-type`), so a
//! login redirect works. When the service can't be reached, times out or
//! sends an answer the gateway can't read, `failure_mode` decides: 503
//! (`deny`, the default) or through without a consumer (`allow`). When
//! [`authcall::MAX_IN_FLIGHT`] calls to the service are already under way
//! the request gets 503 either way. That bounds the load on the service;
//! with `allow`, calls within the cap that fail under load still let their
//! requests through, so prefer `deny` and an `ip_rate_limit`.
//!
//! The wire side is [`crate::fastcore::authcall`], shared by both engines.

use crate::config::{ExtAuthConfig, ExtAuthFailure, ServerConfig, valid_name};
use crate::fastcore::authcall::{self, Reply, Target};
use crate::plugins::RequestAction;
use crate::stats::LATENCY_BOUNDS;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Largest answer body read from an auth service. A larger one is an
/// error, as a body passed on to the client must be whole.
pub const MAX_BODY: usize = 64 * 1024;
/// Most answers one service's cache holds.
pub const CACHE_MAX: usize = 10_000;
/// Headers of a refusal passed on to the client.
const PASSED_BACK: [&str; 4] = ["www-authenticate", "location", "set-cookie", "content-type"];
/// Headers the gateway writes to the auth service itself.
const GATEWAY_WRITES: [&str; 6] = [
    "x-forwarded-method",
    "x-forwarded-proto",
    "x-forwarded-host",
    "x-forwarded-uri",
    "x-forwarded-for",
    "x-request-id",
];
/// Headers that describe a connection or a body, not the request.
pub(crate) const FRAMING: [&str; 11] = [
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "te",
    "trailer",
    "upgrade",
    "proxy-connection",
    "proxy-authenticate",
    "expect",
];

pub(crate) fn header_name(n: &str) -> bool {
    http::HeaderName::from_bytes(n.as_bytes()).is_ok()
}

pub(crate) fn in_list(list: &[&str], n: &str) -> bool {
    list.iter().any(|h| h.eq_ignore_ascii_case(n))
}

/// Checks one `[[ext_auth]]`.
pub fn check_config(e: &ExtAuthConfig, server: &ServerConfig) -> Result<(), String> {
    let at = format!("ext_auth '{}'", e.name);
    if !valid_name(&e.name) {
        return Err(format!(
            "ext_auth name '{}' may use only letters, digits, - _ .",
            e.name
        ));
    }
    let url = crate::http_client::Url::parse(&e.url).map_err(|m| format!("{at} url: {m}"))?;
    if url.path.contains('?') || e.url.contains('#') {
        return Err(format!("{at} url must not have a query or fragment"));
    }
    if !(1..=60_000).contains(&e.timeout_ms) {
        return Err(format!("{at} timeout_ms must be 1 to 60000"));
    }
    if e.cache_secs > 3600 {
        return Err(format!("{at} cache_secs must be at most 3600"));
    }
    if e.forward_headers.len() > 64 || e.response_headers.len() > 64 || e.header_files.len() > 16 {
        return Err(format!(
            "{at} has too many headers (at most 64 forwarded, 64 copied and 16 from files)"
        ));
    }
    let reserved = |n: &str| in_list(&FRAMING, n) || in_list(&GATEWAY_WRITES, n);
    for (i, h) in e.forward_headers.iter().enumerate() {
        if !header_name(h) || reserved(h) {
            return Err(format!(
                "{at} forward_headers: '{h}' is not a header that can be forwarded"
            ));
        }
        if e.forward_headers[..i]
            .iter()
            .any(|o| o.eq_ignore_ascii_case(h))
        {
            return Err(format!("{at} forward_headers lists '{h}' twice"));
        }
    }
    for h in &e.response_headers {
        if !header_name(h)
            || reserved(h)
            || crate::fastcore::gateway_sets(h, &server.api_key_header, &server.consumer_header)
        {
            return Err(format!(
                "{at} response_headers: '{h}' is written by the gateway and can't be copied"
            ));
        }
    }
    if !e.consumer_header.is_empty() && !header_name(&e.consumer_header) {
        return Err(format!(
            "{at} consumer_header '{}' is not a header name",
            e.consumer_header
        ));
    }
    for (h, path) in &e.header_files {
        if !header_name(h) || reserved(h) {
            return Err(format!(
                "{at} header_files: '{h}' is not a header that can be sent"
            ));
        }
        if in_list(
            &e.forward_headers
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            h,
        ) {
            return Err(format!(
                "{at} header_files: '{h}' is also in forward_headers"
            ));
        }
        if path.is_empty() {
            return Err(format!("{at} header_files.{h} needs a file"));
        }
    }
    Ok(())
}

/// What a route's request tells its auth service. Headers are already
/// picked with [`Service::forwards`].
pub struct Request<'a> {
    pub method: &'a str,
    /// The path and query, as the client sent them.
    pub target: &'a str,
    pub host: &'a str,
    pub https: bool,
    /// The `x-forwarded-for` the upstream would get: the client's chain
    /// and the peer.
    pub forwarded_for: &'a str,
    /// The client's address as the gateway trusts it: the peer, or read
    /// past `server.trusted_proxies`. The cache keys on it, not on the
    /// chain the client can write.
    pub client: &'a str,
    pub request_id: &'a str,
    pub headers: Vec<(&'a [u8], &'a [u8])>,
}

/// A 2xx answer: what it adds to the request.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Allowed {
    pub consumer: Option<String>,
    /// `response_headers` found in the answer, several values of one name
    /// joined with `, `.
    pub set_headers: Vec<(String, String)>,
}

/// Any other answer, as the client gets it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denied {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Denied {
    /// The access log outcome: what the gateway's own refusals say for
    /// 401 and 403, so they count as failed sign-ins.
    pub fn outcome(&self) -> &'static str {
        match self.status {
            401 => "unauthorized",
            403 => "forbidden",
            _ => "ext_auth_denied",
        }
    }
}

/// What to do with a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allow(Arc<Allowed>),
    Deny(Arc<Denied>),
    /// The service failed and `failure_mode` is `deny`: answer 503.
    Unavailable,
}

/// Counts for the metrics, kept across reloads by service name.
#[derive(Default)]
pub struct Counters {
    pub allowed: AtomicU64,
    pub denied: AtomicU64,
    pub errors: AtomicU64,
    pub cache_hits: AtomicU64,
    /// Calls per `LATENCY_BOUNDS` bucket, not cumulative; the last is for
    /// calls slower than every bound.
    pub latency: [AtomicU64; LATENCY_BOUNDS.len() + 1],
    pub latency_micros: AtomicU64,
    pub calls: AtomicU64,
    /// When the last failure was logged, in Unix milliseconds.
    last_warn: AtomicU64,
}

impl Counters {
    fn observe(&self, took: Duration) {
        let secs = took.as_secs_f64();
        let i = LATENCY_BOUNDS
            .iter()
            .position(|b| secs <= *b)
            .unwrap_or(LATENCY_BOUNDS.len());
        self.latency[i].fetch_add(1, Ordering::Relaxed);
        self.latency_micros
            .fetch_add(took.as_micros() as u64, Ordering::Relaxed);
        self.calls.fetch_add(1, Ordering::Relaxed);
    }
}

/// Answers kept by a hash of the request sent to the service.
struct Cache {
    ttl: Duration,
    map: Mutex<HashMap<[u8; 32], (Instant, Verdict)>>,
}

impl Cache {
    fn get(&self, key: &[u8; 32], now: Instant) -> Option<Verdict> {
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        match m.get(key) {
            Some((until, v)) if *until > now => Some(v.clone()),
            Some(_) => {
                m.remove(key);
                None
            }
            None => None,
        }
    }

    fn put(&self, key: [u8; 32], v: Verdict, now: Instant) {
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() >= CACHE_MAX && !m.contains_key(&key) {
            m.retain(|_, (until, _)| *until > now);
            if m.len() >= CACHE_MAX {
                // All still fresh: drop a tenth (whichever the map yields
                // first) rather than track use. Someone sending many
                // different requests only pushes some answers out, and
                // each of theirs was asked of the service anyway.
                let drop: Vec<[u8; 32]> = m.keys().take(CACHE_MAX / 10).copied().collect();
                for k in drop {
                    m.remove(&k);
                }
            }
        }
        m.insert(key, (now + self.ttl, v));
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.lock().unwrap().len()
    }
}

/// One `[[ext_auth]]`, ready for requests.
pub struct Service {
    pub cfg: ExtAuthConfig,
    target: Target,
    /// The host header sent, and the URL's path without its last `/`.
    authority: String,
    base_path: String,
    forward: Vec<String>,
    response: Vec<String>,
    consumer_header: Option<String>,
    /// Headers of the client's the upstream must never get from the
    /// client: `response_headers` and `consumer_header`.
    strip: Vec<String>,
    /// `header_files`, read.
    extra: Vec<(String, String)>,
    timeout: Duration,
    cache: Option<Arc<Cache>>,
    /// Let through on failure: the same empty answer each time.
    open: Option<Arc<Allowed>>,
    pub counters: Arc<Counters>,
}

impl std::fmt::Debug for Service {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Service")
            .field("name", &self.cfg.name)
            .finish_non_exhaustive()
    }
}

impl Service {
    /// Builds a service, reading its header files. Its counters carry over
    /// from `previous` (the same name), and so does its cache when the
    /// config is the same.
    pub fn build(cfg: &ExtAuthConfig, previous: Option<&Service>) -> std::io::Result<Service> {
        let url = crate::http_client::Url::parse(&cfg.url).map_err(std::io::Error::other)?;
        let mut extra = Vec::new();
        for (name, path) in &cfg.header_files {
            let raw = crate::secrets::read_file(path).map_err(|e| {
                std::io::Error::other(format!(
                    "ext_auth '{}' header_files.{name}: cannot read {path}: {e}",
                    cfg.name
                ))
            })?;
            let value = String::from_utf8(raw.trim_ascii().to_vec())
                .ok()
                .filter(|v| http::HeaderValue::from_str(v).is_ok() && !v.is_empty())
                .ok_or_else(|| {
                    std::io::Error::other(format!(
                        "ext_auth '{}' header_files.{name}: {path} does not hold a header value",
                        cfg.name
                    ))
                })?;
            extra.push((name.to_ascii_lowercase(), value));
        }
        let lower = |v: &[String]| v.iter().map(|h| h.to_ascii_lowercase()).collect::<Vec<_>>();
        let response = lower(&cfg.response_headers);
        let consumer_header =
            (!cfg.consumer_header.is_empty()).then(|| cfg.consumer_header.to_ascii_lowercase());
        let mut strip = response.clone();
        if let Some(c) = &consumer_header
            && !strip.contains(c)
        {
            strip.push(c.clone());
        }
        let cache = match previous {
            Some(p) if p.cfg == *cfg => p.cache.clone(),
            _ => (cfg.cache_secs > 0).then(|| {
                Arc::new(Cache {
                    ttl: Duration::from_secs(cfg.cache_secs),
                    map: Mutex::new(HashMap::new()),
                })
            }),
        };
        Ok(Service {
            target: Target::new(&url),
            authority: url.authority.clone(),
            base_path: url.path.trim_end_matches('/').to_string(),
            forward: lower(&cfg.forward_headers),
            response,
            consumer_header,
            strip,
            extra,
            timeout: Duration::from_millis(cfg.timeout_ms),
            cache,
            open: (cfg.failure_mode == ExtAuthFailure::Allow).then(|| Arc::new(Allowed::default())),
            counters: previous
                .map(|p| Arc::clone(&p.counters))
                .unwrap_or_default(),
            cfg: cfg.clone(),
        })
    }

    pub fn name(&self) -> &str {
        &self.cfg.name
    }

    /// Whether a request header goes to the service.
    pub fn forwards(&self, name: &[u8]) -> bool {
        self.forward
            .iter()
            .any(|f| f.as_bytes().eq_ignore_ascii_case(name))
    }

    /// The request head sent to the service, and how much of it names the
    /// request for the cache: all but `x-forwarded-for` (the cache takes
    /// the trusted client address instead) and the request id.
    pub fn head(&self, req: &Request<'_>) -> (Vec<u8>, usize) {
        let path = req.target.split('?').next().unwrap_or("/");
        let mut out = Vec::with_capacity(512);
        let _ = write!(
            out,
            "{} {}{path} HTTP/1.1\r\nhost: {}\r\nx-forwarded-method: {}\r\nx-forwarded-proto: {}\r\nx-forwarded-host: {}\r\nx-forwarded-uri: {}\r\n",
            req.method,
            self.base_path,
            self.authority,
            req.method,
            if req.https { "https" } else { "http" },
            req.host,
            req.target,
        );
        if !matches!(req.method, "GET" | "HEAD" | "OPTIONS" | "DELETE" | "TRACE") {
            out.extend_from_slice(b"content-length: 0\r\n");
        }
        // Each forwarded header in the config's order; cookies on one line,
        // as HTTP/1.1 servers expect.
        for f in &self.forward {
            let mut values = req
                .headers
                .iter()
                .filter(|(n, _)| f.as_bytes().eq_ignore_ascii_case(n))
                .map(|(_, v)| *v)
                .peekable();
            if values.peek().is_none() {
                continue;
            }
            if f == "cookie" {
                out.extend_from_slice(b"cookie: ");
                for (i, v) in values.enumerate() {
                    if i > 0 {
                        out.extend_from_slice(b"; ");
                    }
                    out.extend_from_slice(v);
                }
                out.extend_from_slice(b"\r\n");
            } else {
                for v in values {
                    out.extend_from_slice(f.as_bytes());
                    out.extend_from_slice(b": ");
                    out.extend_from_slice(v);
                    out.extend_from_slice(b"\r\n");
                }
            }
        }
        for (n, v) in &self.extra {
            let _ = write!(out, "{n}: {v}\r\n");
        }
        let key_len = out.len();
        let _ = write!(
            out,
            "x-forwarded-for: {}\r\nx-request-id: {}\r\n\r\n",
            req.forwarded_for, req.request_id
        );
        (out, key_len)
    }

    /// The cache key of a request: its head's key part and the trusted
    /// client address.
    fn cache_key(head: &[u8], key_len: usize, client: &str) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update((key_len as u64).to_be_bytes());
        h.update(&head[..key_len]);
        h.update(client.as_bytes());
        h.finalize().into()
    }

    /// What an answer means.
    pub fn decide(&self, reply: Reply) -> Result<Verdict, String> {
        fn values<'a>(r: &'a Reply, name: &'a str) -> impl Iterator<Item = &'a str> {
            r.headers
                .iter()
                .filter(move |(n, _)| n == name)
                .map(|(_, v)| v.as_str())
        }
        match reply.status {
            200..=299 => {
                let consumer = match &self.consumer_header {
                    None => None,
                    Some(h) => match values(&reply, h).next().map(str::trim) {
                        None | Some("") => None,
                        Some(c) if valid_consumer(c) => Some(c.to_string()),
                        Some(_) => {
                            return Err(format!("the answer's {h} cannot be passed on"));
                        }
                    },
                };
                let mut set_headers = Vec::new();
                for h in &self.response {
                    let v: Vec<&str> = values(&reply, h).collect();
                    if !v.is_empty() {
                        set_headers.push((h.clone(), v.join(", ")));
                    }
                }
                Ok(Verdict::Allow(Arc::new(Allowed {
                    consumer,
                    set_headers,
                })))
            }
            300..=599 => Ok(Verdict::Deny(Arc::new(Denied {
                status: reply.status,
                headers: reply
                    .headers
                    .into_iter()
                    .filter(|(n, _)| in_list(&PASSED_BACK, n))
                    .collect(),
                body: reply.body,
            }))),
            s => Err(format!("the service answered with status {s}")),
        }
    }

    /// The changes an allowed request gets on its way upstream: the
    /// client's own copies of the copied headers go, the answer's come in.
    pub fn action(&self, a: &Allowed) -> RequestAction {
        RequestAction {
            set_headers: a.set_headers.clone(),
            remove_headers: self.strip.clone(),
            path: None,
            respond: None,
        }
    }

    /// Asks the service about a request, or the cache. Returns the verdict
    /// and, when the service failed, why.
    pub async fn check(&self, req: &Request<'_>) -> (Verdict, Option<String>) {
        let start = Instant::now();
        let (head, key_len) = self.head(req);
        let key = self
            .cache
            .as_ref()
            .map(|_| Self::cache_key(&head, key_len, req.client));
        if let (Some(c), Some(k)) = (&self.cache, &key)
            && let Some(v) = c.get(k, start)
        {
            self.counters.cache_hits.fetch_add(1, Ordering::Relaxed);
            self.count(&v);
            return (v, None);
        }
        let called = tokio::time::timeout(
            self.timeout,
            authcall::call(
                &self.target,
                &head,
                req.method == "HEAD",
                MAX_BODY,
                self.timeout,
            ),
        )
        .await;
        // Too many calls under way is refused even with `failure_mode =
        // "allow"`: otherwise a flood of made-up credentials would let
        // every request through unchecked.
        let mut busy = false;
        if !matches!(&called, Ok(Err(e)) if authcall::is_busy(e)) {
            self.counters.observe(start.elapsed());
        }
        let decided = match called {
            Ok(Ok(reply)) => {
                let keep = cacheable(&reply);
                self.decide(reply).map(|v| (v, keep))
            }
            Ok(Err(e)) => {
                busy = authcall::is_busy(&e);
                Err(e.to_string())
            }
            Err(_) => Err(format!("no answer within {} ms", self.timeout.as_millis())),
        };
        match decided {
            Ok((v, keep)) => {
                if keep && let (Some(c), Some(k)) = (&self.cache, key) {
                    c.put(k, v.clone(), Instant::now());
                }
                self.count(&v);
                (v, None)
            }
            Err(why) => {
                self.counters.errors.fetch_add(1, Ordering::Relaxed);
                self.warn(&why);
                let v = match &self.open {
                    Some(a) if !busy => Verdict::Allow(Arc::clone(a)),
                    _ => Verdict::Unavailable,
                };
                (v, Some(format!("ext_auth '{}': {why}", self.cfg.name)))
            }
        }
    }

    fn count(&self, v: &Verdict) {
        match v {
            Verdict::Allow(_) => &self.counters.allowed,
            Verdict::Deny(_) => &self.counters.denied,
            Verdict::Unavailable => &self.counters.errors,
        }
        .fetch_add(1, Ordering::Relaxed);
    }

    /// Logs a failure, at most every 10 seconds per service.
    fn warn(&self, why: &str) {
        let now = crate::access_log::now_ms();
        let last = self.counters.last_warn.load(Ordering::Relaxed);
        if now.saturating_sub(last) >= 10_000
            && self
                .counters
                .last_warn
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            log::warn!("ext_auth '{}': {why}", self.cfg.name);
        }
    }
}

/// A consumer name must be safe in a header and a log line, as a token's
/// subject is.
pub(crate) fn valid_consumer(c: &str) -> bool {
    !c.is_empty() && c.len() <= 256 && c.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
}

/// Whether an answer may be kept: allowed and refused answers, but never
/// one that sets a cookie (it may be meant once) or a redirect.
fn cacheable(r: &Reply) -> bool {
    matches!(r.status, 200..=299 | 401 | 403) && !r.headers.iter().any(|(n, _)| n == "set-cookie")
}

/// Every service, and each route's by route index.
pub type Built = (Vec<Arc<Service>>, Vec<Option<Arc<Service>>>);

/// Builds the config's services, carrying counters (and unchanged caches)
/// over from `previous`.
pub fn build_all(cfg: &crate::config::Config, previous: &[Arc<Service>]) -> std::io::Result<Built> {
    let mut services = Vec::with_capacity(cfg.ext_auth.len());
    for e in &cfg.ext_auth {
        let old = previous.iter().find(|p| p.cfg.name == e.name);
        services.push(Arc::new(Service::build(e, old.map(|a| a.as_ref()))?));
    }
    let routes = cfg
        .routes
        .iter()
        .map(|r| {
            (r.auth == crate::config::AuthMode::Ext)
                .then(|| services.iter().find(|s| s.cfg.name == r.ext_auth).cloned())
                .flatten()
        })
        .collect();
    Ok((services, routes))
}

/// The `x-forwarded-for` an upstream gets: the client's own chain (the
/// one header the engine passes on upstream), then the peer. Each engine
/// passes the same header here as it extends for the upstream, so the auth
/// service and the upstream see one value.
pub fn forwarded_for(prior: Option<&[u8]>, peer: &str) -> String {
    match prior.map(|p| String::from_utf8_lossy(p.trim_ascii())) {
        Some(p) if !p.is_empty() => format!("{p}, {peer}"),
        _ => peer.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(extra: &str) -> ExtAuthConfig {
        toml::from_str(&format!(
            "name = \"idp\"\nurl = \"http://127.0.0.1:9/check/\"\n{extra}"
        ))
        .unwrap()
    }

    fn server() -> ServerConfig {
        let c: crate::config::Config =
            toml::from_str("[server]\nlisten = \"127.0.0.1:8080\"\n").unwrap();
        c.server
    }

    fn service(extra: &str) -> Service {
        Service::build(&cfg(extra), None).unwrap()
    }

    fn request<'a>(headers: Vec<(&'a [u8], &'a [u8])>) -> Request<'a> {
        Request {
            method: "GET",
            target: "/orders/7?full=1",
            host: "api.example.com",
            https: true,
            forwarded_for: "203.0.113.9, 192.0.2.1",
            client: "192.0.2.1",
            request_id: "req-1",
            headers,
        }
    }

    fn reply(status: u16, headers: &[(&str, &str)], body: &str) -> Reply {
        Reply {
            status,
            headers: headers
                .iter()
                .map(|(n, v)| (n.to_string(), v.to_string()))
                .collect(),
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn picks_headers_and_writes_the_gateways_own() {
        let s = service("forward_headers = [\"Authorization\", \"cookie\", \"x-tenant\"]");
        assert!(s.forwards(b"authorization"));
        assert!(s.forwards(b"X-Tenant"));
        assert!(!s.forwards(b"x-api-key"));
        assert!(!s.forwards(b"x-forwarded-uri"));
        let all: Vec<(&[u8], &[u8])> = vec![
            (b"Authorization", b"Bearer t"),
            (b"Cookie", b"a=1"),
            (b"x-forwarded-uri", b"/spoofed"),
            (b"cookie", b"b=2"),
            (b"x-other", b"no"),
        ];
        let picked = all.into_iter().filter(|(n, _)| s.forwards(n)).collect();
        let (head, key_len) = s.head(&request(picked));
        let text = String::from_utf8(head.clone()).unwrap();
        assert!(text.starts_with("GET /check/orders/7 HTTP/1.1\r\nhost: 127.0.0.1:9\r\n"));
        for line in [
            "x-forwarded-method: GET\r\n",
            "x-forwarded-proto: https\r\n",
            "x-forwarded-host: api.example.com\r\n",
            "x-forwarded-uri: /orders/7?full=1\r\n",
            "x-forwarded-for: 203.0.113.9, 192.0.2.1\r\n",
            "authorization: Bearer t\r\n",
            "cookie: a=1; b=2\r\n",
        ] {
            assert!(text.contains(line), "{line:?} missing from {text}");
        }
        assert!(!text.contains("spoofed"));
        assert!(!text.contains("x-other"));
        assert!(!text.contains("content-length"));
        assert!(text.ends_with("x-request-id: req-1\r\n\r\n"));
        // The request id is not part of what the cache keys on.
        assert!(!text[..key_len].contains("req-1"));
        assert!(!text[..key_len].contains("x-forwarded-for"));

        let mut post = request(Vec::new());
        post.method = "POST";
        let text = String::from_utf8(s.head(&post).0).unwrap();
        assert!(text.contains("content-length: 0\r\n"));
    }

    #[test]
    fn allows_with_headers_and_a_consumer() {
        let s = service(
            "response_headers = [\"X-User-Id\", \"x-groups\"]\nconsumer_header = \"X-User\"",
        );
        let v = s
            .decide(reply(
                200,
                &[
                    ("x-user-id", "42"),
                    ("x-groups", "a"),
                    ("x-groups", "b"),
                    ("x-user", " alice "),
                    ("set-cookie", "s=1"),
                ],
                "",
            ))
            .unwrap();
        let Verdict::Allow(a) = v else {
            panic!("not allowed: {v:?}")
        };
        assert_eq!(a.consumer.as_deref(), Some("alice"));
        assert_eq!(
            a.set_headers,
            vec![
                ("x-user-id".to_string(), "42".to_string()),
                ("x-groups".to_string(), "a, b".to_string())
            ]
        );
        let act = s.action(&a);
        // The client's own copies go, the consumer's name too.
        assert_eq!(act.remove_headers, vec!["x-user-id", "x-groups", "x-user"]);

        // No consumer in the answer: allowed, no consumer.
        let Verdict::Allow(a) = s.decide(reply(204, &[], "")).unwrap() else {
            panic!()
        };
        assert_eq!(a.consumer, None);
        assert!(a.set_headers.is_empty());
        // A consumer that can't go in a header is an error.
        assert!(s.decide(reply(200, &[("x-user", "a\u{7f}b")], "")).is_err());
    }

    #[test]
    fn passes_refusals_back() {
        let s = service("");
        let v = s
            .decide(reply(
                401,
                &[
                    ("www-authenticate", "Bearer realm=\"x\""),
                    ("content-type", "application/json"),
                    ("x-internal", "secret"),
                ],
                "{\"error\":\"login\"}",
            ))
            .unwrap();
        let Verdict::Deny(d) = v else { panic!() };
        assert_eq!(d.status, 401);
        assert_eq!(d.outcome(), "unauthorized");
        assert_eq!(d.body, b"{\"error\":\"login\"}");
        assert_eq!(
            d.headers,
            vec![
                (
                    "www-authenticate".to_string(),
                    "Bearer realm=\"x\"".to_string()
                ),
                ("content-type".to_string(), "application/json".to_string())
            ]
        );
        let Verdict::Deny(d) = s
            .decide(reply(
                302,
                &[
                    ("location", "https://login.example.com/"),
                    ("set-cookie", "st=1"),
                ],
                "",
            ))
            .unwrap()
        else {
            panic!()
        };
        assert_eq!((d.status, d.outcome()), (302, "ext_auth_denied"));
        assert_eq!(d.headers.len(), 2);
        assert!(s.decide(reply(101, &[], "")).is_err());
        assert!(s.decide(reply(600, &[], "")).is_err());
        assert!(cacheable(&reply(403, &[], "")));
        assert!(!cacheable(&reply(302, &[], "")));
        assert!(!cacheable(&reply(200, &[("set-cookie", "a=1")], "")));
        assert!(!cacheable(&reply(500, &[], "")));
    }

    #[test]
    fn cache_keeps_answers_for_their_time_and_stays_bounded() {
        let c = Cache {
            ttl: Duration::from_secs(10),
            map: Mutex::new(HashMap::new()),
        };
        let now = Instant::now();
        let v = Verdict::Allow(Arc::new(Allowed::default()));
        c.put([1; 32], v.clone(), now);
        assert_eq!(
            c.get(&[1; 32], now + Duration::from_secs(9)),
            Some(v.clone())
        );
        assert_eq!(c.get(&[1; 32], now + Duration::from_secs(11)), None);
        assert_eq!(c.len(), 0);
        for i in 0..CACHE_MAX + 5 {
            let mut k = [0u8; 32];
            k[..8].copy_from_slice(&(i as u64).to_be_bytes());
            c.put(k, v.clone(), now);
        }
        assert!(c.len() <= CACHE_MAX);
        // Full of fresh answers, a new one pushes out a tenth, not all.
        assert!(c.len() >= CACHE_MAX - CACHE_MAX / 10, "{}", c.len());
        // Expired ones go first when it is full.
        let c = Cache {
            ttl: Duration::from_secs(1),
            map: Mutex::new(HashMap::new()),
        };
        for i in 0..CACHE_MAX {
            let mut k = [0u8; 32];
            k[..8].copy_from_slice(&(i as u64).to_be_bytes());
            c.put(k, v.clone(), now);
        }
        c.put([9; 32], v.clone(), now + Duration::from_secs(5));
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn the_cache_key_covers_the_request_not_the_id() {
        let s = service("cache_secs = 5");
        let key = |r: &Request<'_>| {
            let (h, l) = s.head(r);
            Service::cache_key(&h, l, r.client)
        };
        let t = || request(vec![(b"authorization", b"Bearer t")]);
        let a = key(&t());
        let mut r = t();
        r.request_id = "req-2";
        assert_eq!(a, key(&r));
        // The chain the client writes doesn't make new entries; the
        // trusted address does.
        let mut r = t();
        r.forwarded_for = "198.51.100.1, 192.0.2.1";
        assert_eq!(a, key(&r));
        let mut r = t();
        r.client = "192.0.2.2";
        assert_ne!(a, key(&r));
        // Another path, method or credential is another entry.
        let mut r = t();
        r.target = "/admin";
        assert_ne!(a, key(&r));
        let mut r = t();
        r.method = "DELETE";
        assert_ne!(a, key(&r));
        assert_ne!(a, key(&request(vec![(b"authorization", b"Bearer u")])));
    }

    #[tokio::test]
    async fn too_many_calls_never_fail_open() {
        // Nothing listens on port 9: a failed call lets the request
        // through with failure_mode = "allow", but a full service doesn't.
        let s = service("failure_mode = \"allow\"\ntimeout_ms = 500");
        let (v, why) = s.check(&request(Vec::new())).await;
        assert!(matches!(v, Verdict::Allow(_)), "{v:?}");
        assert!(why.is_some());
        let _all = s.target.hold_all();
        let (v, why) = s.check(&request(Vec::new())).await;
        assert_eq!(v, Verdict::Unavailable);
        assert!(why.unwrap().contains("under way"));
    }

    #[test]
    fn checks_config() {
        let srv = server();
        assert!(check_config(&cfg(""), &srv).is_ok());
        let bad = [
            "timeout_ms = 0",
            "cache_secs = 7200",
            "forward_headers = [\"host\"]",
            "forward_headers = [\"x-forwarded-for\"]",
            "forward_headers = [\"a\", \"A\"]",
            "forward_headers = [\"bad header\"]",
            "response_headers = [\"x-consumer-name\"]",
            "response_headers = [\"x-request-id\"]",
            "response_headers = [\"content-length\"]",
            "consumer_header = \"no good\"",
            "header_files = { authorization = \"/k\" }",
            "header_files = { x-forwarded-uri = \"/k\" }",
        ];
        for b in bad {
            assert!(check_config(&cfg(b), &srv).is_err(), "{b} was accepted");
        }
        let mut c = cfg("");
        c.url = "ftp://x".into();
        assert!(check_config(&c, &srv).is_err());
        c.url = "https://auth.example.com/check?x=1".into();
        assert!(check_config(&c, &srv).is_err());
        c.url = "https://auth.example.com".into();
        assert!(check_config(&c, &srv).is_ok());
        c.name = "bad name".into();
        assert!(check_config(&c, &srv).is_err());
    }

    #[test]
    fn forwarded_for_joins_the_chain() {
        assert_eq!(forwarded_for(None, "192.0.2.1"), "192.0.2.1");
        assert_eq!(forwarded_for(Some(b" "), "192.0.2.1"), "192.0.2.1");
        assert_eq!(
            forwarded_for(Some(b"203.0.113.9 "), "192.0.2.1"),
            "203.0.113.9, 192.0.2.1"
        );
    }

    #[test]
    fn reads_header_files() {
        let dir = std::env::temp_dir().join(format!("dwarpal-extauth-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("token");
        std::fs::write(&f, "s3cret\n").unwrap();
        let s = service(&format!(
            "header_files = {{ X-Gateway-Token = \"{}\" }}",
            f.display()
        ));
        let text = String::from_utf8(s.head(&request(Vec::new())).0).unwrap();
        assert!(text.contains("x-gateway-token: s3cret\r\n"));
        std::fs::write(&f, "a\nb").unwrap();
        assert!(Service::build(&s.cfg, None).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
