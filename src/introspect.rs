// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! OAuth 2.0 token introspection (RFC 7662): routes with `auth = "oauth"`
//! accept opaque bearer tokens from an authorization server (Keycloak,
//! Okta, Auth0, Ory Hydra and the like) by asking its introspection
//! endpoint about each one, as Kong's `oauth2-introspection` and APISIX's
//! `openid-connect` (introspection mode) do.
//!
//! The gateway POSTs `token=<token>&token_type_hint=access_token` to the
//! endpoint, signed in as a client with `client_secret_basic` (the
//! default) or `client_secret_post`. An answer with `active: true` lets
//! the request through when its `exp` and `nbf` are current, its `aud`
//! holds one of `audience` (when set) and its `scope` holds every one of
//! `required_scopes`. A claim names the consumer (`consumer_claim`, then
//! `client_id`, then `username`), and `forward_claims` become upstream
//! headers. Refusals follow RFC 6750: 401 with
//! `WWW-Authenticate: Bearer error="invalid_token"`, or 403 with
//! `error="insufficient_scope"` and the scopes needed. An endpoint that
//! fails, times out or answers something unreadable always gives 503:
//! there is no "let through on failure" here.
//!
//! Answers are cached by an HMAC of the token under a key made at start,
//! never the token itself, for `cache_secs` (never past the token's
//! `exp`; inactive answers at most [`INACTIVE_CACHE_SECS`]).
//!
//! The wire side is [`crate::fastcore::authcall`], shared with
//! [`crate::extauth`] and by both engines.

use crate::config::{IntrospectionAuthMethod, OAuthIntrospectionConfig, ServerConfig, valid_name};
use crate::extauth::{FRAMING, header_name, in_list, valid_consumer};
use crate::fastcore::authcall::{self, Reply, Target};
use crate::plugins::RequestAction;
use crate::stats::LATENCY_BOUNDS;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::hmac;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

/// Largest answer body read from an endpoint.
pub const MAX_BODY: usize = 64 * 1024;
/// Most answers one endpoint's cache holds.
pub const CACHE_MAX: usize = 10_000;
/// Longest time an inactive answer is kept, so a token just issued (or
/// one the server briefly refused) works again soon.
pub const INACTIVE_CACHE_SECS: u64 = 10;
/// Seconds of clock difference allowed on `exp` and `nbf`, as for JWTs.
pub const CLOCK_LEEWAY: u64 = 60;
/// Longest bearer token sent to the endpoint. Longer ones are refused
/// without a call.
pub const MAX_TOKEN: usize = 16 * 1024;
/// Longest claim value set as an upstream header; a longer one is left
/// out.
const MAX_CLAIM_HEADER: usize = 4096;

/// Checks one `[[oauth_introspection]]`.
pub fn check_config(o: &OAuthIntrospectionConfig, server: &ServerConfig) -> Result<(), String> {
    let at = format!("oauth_introspection '{}'", o.name);
    if !valid_name(&o.name) {
        return Err(format!(
            "oauth_introspection name '{}' may use only letters, digits, - _ .",
            o.name
        ));
    }
    let url = crate::http_client::Url::parse(&o.url).map_err(|m| format!("{at} url: {m}"))?;
    if url.path.contains('?') || o.url.contains('#') {
        return Err(format!("{at} url must not have a query or fragment"));
    }
    if o.client_id.trim().is_empty() {
        return Err(format!("{at} needs a client_id"));
    }
    if o.client_id.chars().any(char::is_control) {
        return Err(format!("{at} client_id must not hold control characters"));
    }
    if o.client_secret_file.is_empty() {
        return Err(format!(
            "{at} needs client_secret_file (a file or secret:NAME; the secret is never inline)"
        ));
    }
    if !(1..=60_000).contains(&o.timeout_ms) {
        return Err(format!("{at} timeout_ms must be 1 to 60000"));
    }
    if o.cache_secs > 3600 {
        return Err(format!("{at} cache_secs must be at most 3600"));
    }
    if o.audience.len() > 64 || o.required_scopes.len() > 64 || o.forward_claims.len() > 32 {
        return Err(format!(
            "{at} has too many entries (at most 64 audiences, 64 scopes and 32 forwarded claims)"
        ));
    }
    if o.audience.iter().any(|a| a.is_empty()) {
        return Err(format!("{at} audience must not hold an empty name"));
    }
    for s in &o.required_scopes {
        if s.is_empty()
            || !s
                .bytes()
                .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
        {
            return Err(format!(
                "{at} required_scopes: '{s}' is not a scope (printable, no spaces, quotes or backslashes)"
            ));
        }
    }
    if o.consumer_claim.is_empty() {
        return Err(format!("{at} consumer_claim must name a claim"));
    }
    if o.groups_claim
        .as_ref()
        .is_some_and(|c| c.is_empty() || c.len() > 64)
    {
        return Err(format!("{at} groups_claim must be 1 to 64 characters"));
    }
    let mut headers: Vec<&str> = Vec::new();
    for (claim, h) in &o.forward_claims {
        if claim.is_empty() {
            return Err(format!("{at} forward_claims: a claim name is empty"));
        }
        if !header_name(h)
            || in_list(&FRAMING, h)
            || crate::fastcore::gateway_sets(h, &server.api_key_header, &server.consumer_header)
        {
            return Err(format!(
                "{at} forward_claims.{claim}: '{h}' is written by the gateway or is not a header name"
            ));
        }
        if in_list(&headers, h) {
            return Err(format!(
                "{at} forward_claims: two claims go to header '{h}'"
            ));
        }
        headers.push(h);
    }
    Ok(())
}

/// Seconds since the Unix epoch.
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// An active token, as the checks and the upstream need it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// Who the token is for: `consumer_claim`, `client_id` or `username`.
    pub consumer: String,
    pub exp: Option<u64>,
    pub nbf: Option<u64>,
    /// `aud` holds one of `audience`, or no audience is asked for.
    pub audience_ok: bool,
    /// `scope` holds every one of `required_scopes`.
    pub scopes_ok: bool,
    /// The answer describes a plain bearer access token: not a refresh or
    /// ID token, and not one bound to a key or certificate (`cnf`) whose
    /// proof the gateway does not check.
    pub bearer_ok: bool,
    /// `forward_claims` found in the answer: header name and value.
    pub set_headers: Vec<(String, String)>,
    /// The groups in `groups_claim`, read as for a JWT.
    pub groups: Vec<String>,
}

/// What the endpoint said about a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Inactive,
    Active(Arc<Token>),
}

/// A refused request, as the client gets it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// 401 or 403.
    pub status: u16,
    /// The error and access log outcome: `unauthorized` or `forbidden`,
    /// so refusals count as failed sign-ins as for the other auth modes.
    pub error: &'static str,
    pub message: &'static str,
    /// The `WWW-Authenticate` value (RFC 6750 section 3).
    pub challenge: String,
    /// The token's consumer, for the log, when the endpoint named one.
    pub consumer: Option<String>,
}

/// What to do with a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Allow(Arc<Token>),
    Refuse(Refusal),
    /// The endpoint failed, timed out or answered something unreadable:
    /// 503. The string says why, for the log; it never holds the token.
    Unavailable(String),
}

/// Counts for the metrics, kept across reloads by endpoint name.
#[derive(Default)]
pub struct Counters {
    /// Requests let through: active tokens that passed every check.
    pub active: AtomicU64,
    /// Requests refused: inactive tokens, or active ones failing `exp`,
    /// `nbf`, `audience` or `required_scopes`.
    pub inactive: AtomicU64,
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

/// Answers kept by an HMAC of the token, under a key made when the cache
/// is, so the map never holds a token or anything a token can be checked
/// against offline.
struct Cache {
    max_ttl: u64,
    key: hmac::Key,
    map: Mutex<HashMap<[u8; 32], (Instant, Answer)>>,
    /// Tokens being asked about now, so requests arriving meanwhile with
    /// the same token wait for that answer instead of asking again. An
    /// entry's sender is held by the request asking; it goes (and the
    /// waiters wake) when that request is done or dropped.
    flights: Mutex<HashMap<[u8; 32], watch::Receiver<()>>>,
}

/// The request asking the endpoint about a token; removes its entry from
/// `flights` when dropped, and dropping the sender then wakes the waiters.
struct Lead<'a> {
    flights: &'a Mutex<HashMap<[u8; 32], watch::Receiver<()>>>,
    key: [u8; 32],
    _tx: watch::Sender<()>,
}

impl Drop for Lead<'_> {
    fn drop(&mut self) {
        self.flights
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

/// Whether this request asks the endpoint or waits for one that does.
enum Join<'a> {
    Lead(Lead<'a>),
    Wait(watch::Receiver<()>),
}

impl Cache {
    fn new(max_ttl: u64) -> std::io::Result<Cache> {
        let rng = ring::rand::SystemRandom::new();
        let key = hmac::Key::generate(hmac::HMAC_SHA256, &rng)
            .map_err(|_| std::io::Error::other("cannot make a cache key"))?;
        Ok(Cache {
            max_ttl,
            key,
            map: Mutex::new(HashMap::new()),
            flights: Mutex::new(HashMap::new()),
        })
    }

    /// Joins the call about `key` under way, or starts one.
    fn join(&self, key: &[u8; 32]) -> Join<'_> {
        let mut m = self.flights.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rx) = m.get(key) {
            return Join::Wait(rx.clone());
        }
        let (tx, rx) = watch::channel(());
        m.insert(*key, rx);
        Join::Lead(Lead {
            flights: &self.flights,
            key: *key,
            _tx: tx,
        })
    }

    fn key_of(&self, token: &str) -> [u8; 32] {
        let tag = hmac::sign(&self.key, token.as_bytes());
        let mut k = [0u8; 32];
        k.copy_from_slice(tag.as_ref());
        k
    }

    /// How long an answer may be kept, `now` being Unix seconds: at most
    /// `cache_secs`, never past the token's `exp`, and at most
    /// `INACTIVE_CACHE_SECS` for an inactive one. `None`: not kept.
    fn ttl(&self, a: &Answer, now: u64) -> Option<Duration> {
        let secs = match a {
            Answer::Inactive => self.max_ttl.min(INACTIVE_CACHE_SECS),
            Answer::Active(t) => match t.exp {
                Some(exp) => self.max_ttl.min(exp.saturating_sub(now)),
                None => self.max_ttl,
            },
        };
        (secs > 0).then(|| Duration::from_secs(secs))
    }

    fn get(&self, key: &[u8; 32], now: Instant) -> Option<Answer> {
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        match m.get(key) {
            Some((until, a)) if *until > now => Some(a.clone()),
            Some(_) => {
                m.remove(key);
                None
            }
            None => None,
        }
    }

    fn put(&self, key: [u8; 32], a: Answer, ttl: Duration, now: Instant) {
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() >= CACHE_MAX && !m.contains_key(&key) {
            m.retain(|_, (until, _)| *until > now);
            if m.len() >= CACHE_MAX {
                // All still fresh: drop a tenth rather than track use, as
                // the ext_auth cache does. Many different tokens only push
                // some answers out.
                let drop: Vec<[u8; 32]> = m.keys().take(CACHE_MAX / 10).copied().collect();
                for k in drop {
                    m.remove(&k);
                }
            }
        }
        m.insert(key, (now + ttl, a));
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.lock().unwrap().len()
    }
}

/// One `[[oauth_introspection]]`, ready for requests.
pub struct Service {
    pub cfg: OAuthIntrospectionConfig,
    target: Target,
    /// The request head up to its `content-length`, the client's Basic
    /// credentials included for `client_secret_basic`.
    head: Vec<u8>,
    /// What follows the token in the body: the client's credentials for
    /// `client_secret_post`, else nothing.
    body_tail: String,
    /// Claims tried for the consumer, in order.
    consumer_claims: Vec<String>,
    /// `forward_claims` as (claim, lower-case header).
    forward: Vec<(String, String)>,
    /// Headers of the client's the upstream must never get from the
    /// client: every `forward_claims` header.
    strip: Vec<String>,
    /// The challenge for missing scopes.
    scope_challenge: String,
    timeout: Duration,
    cache: Option<Arc<Cache>>,
    pub counters: Arc<Counters>,
}

impl std::fmt::Debug for Service {
    // Never the head or body tail: they hold the client secret.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Service")
            .field("name", &self.cfg.name)
            .finish_non_exhaustive()
    }
}

impl Service {
    /// Builds an endpoint, reading its client secret. Its counters carry
    /// over from `previous` (the same name), and so does its cache when
    /// the config is the same.
    pub fn build(
        cfg: &OAuthIntrospectionConfig,
        previous: Option<&Service>,
    ) -> std::io::Result<Service> {
        let url = crate::http_client::Url::parse(&cfg.url).map_err(std::io::Error::other)?;
        let cannot = |why: String| {
            std::io::Error::other(format!(
                "oauth_introspection '{}' client_secret_file: {why}",
                cfg.name
            ))
        };
        let raw = crate::secrets::read_file(&cfg.client_secret_file)
            .map_err(|e| cannot(format!("cannot read {}: {e}", cfg.client_secret_file)))?;
        let secret = std::str::from_utf8(raw.trim_ascii())
            .ok()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                cannot(format!(
                    "{} holds no secret (empty or not UTF-8)",
                    cfg.client_secret_file
                ))
            })?;
        let (head, body_tail) = request_parts(cfg, &url, secret);
        let mut consumer_claims = vec![cfg.consumer_claim.clone()];
        for c in ["client_id", "username"] {
            if !consumer_claims.iter().any(|x| x == c) {
                consumer_claims.push(c.to_string());
            }
        }
        let forward: Vec<(String, String)> = cfg
            .forward_claims
            .iter()
            .map(|(c, h)| (c.clone(), h.to_ascii_lowercase()))
            .collect();
        let cache = match previous {
            Some(p) if p.cfg == *cfg => p.cache.clone(),
            _ if cfg.cache_secs > 0 => Some(Arc::new(Cache::new(cfg.cache_secs)?)),
            _ => None,
        };
        Ok(Service {
            target: Target::new(&url),
            head,
            body_tail,
            consumer_claims,
            strip: forward.iter().map(|(_, h)| h.clone()).collect(),
            forward,
            scope_challenge: format!(
                "Bearer error=\"insufficient_scope\", scope=\"{}\"",
                cfg.required_scopes.join(" ")
            ),
            timeout: Duration::from_millis(cfg.timeout_ms),
            cache,
            counters: previous
                .map(|p| Arc::clone(&p.counters))
                .unwrap_or_default(),
            cfg: cfg.clone(),
        })
    }

    pub fn name(&self) -> &str {
        &self.cfg.name
    }

    /// The whole request (head and form body) asking about `token`.
    pub fn request(&self, token: &str) -> Vec<u8> {
        let body = format!(
            "token={}&token_type_hint=access_token{}",
            crate::sso::enc(token),
            self.body_tail
        );
        let mut out = Vec::with_capacity(self.head.len() + body.len() + 32);
        out.extend_from_slice(&self.head);
        out.extend_from_slice(format!("content-length: {}\r\n\r\n", body.len()).as_bytes());
        out.extend_from_slice(body.as_bytes());
        out
    }

    /// What an answer says. An error means the answer can't be used.
    pub fn parse(&self, reply: &Reply) -> Result<Answer, String> {
        if reply.status != 200 {
            return Err(format!(
                "the endpoint answered with status {}",
                reply.status
            ));
        }
        let v: Value = serde_json::from_slice(&reply.body)
            .map_err(|_| "the endpoint's answer is not JSON".to_string())?;
        let Some(obj) = v.as_object() else {
            return Err("the endpoint's answer is not a JSON object".into());
        };
        match obj.get("active").and_then(Value::as_bool) {
            Some(true) => {}
            Some(false) => return Ok(Answer::Inactive),
            None => return Err("the endpoint's answer has no boolean `active`".into()),
        }
        let time = |name: &str| -> Result<Option<u64>, String> {
            match obj.get(name) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::Number(n)) => match n.as_f64() {
                    Some(f) if f.is_finite() && f >= 0.0 => Ok(Some(f as u64)),
                    _ => Err(format!("the answer's `{name}` is not a time")),
                },
                Some(_) => Err(format!("the answer's `{name}` is not a number")),
            }
        };
        let exp = time("exp")?;
        let nbf = time("nbf")?;
        let audience_ok = self.cfg.audience.is_empty()
            || match obj.get("aud") {
                Some(Value::String(a)) => self.cfg.audience.iter().any(|w| w == a),
                Some(Value::Array(list)) => list
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|a| self.cfg.audience.iter().any(|w| w == a)),
                _ => false,
            };
        let scopes_ok = match obj.get("scope").and_then(Value::as_str) {
            Some(s) => self
                .cfg
                .required_scopes
                .iter()
                .all(|want| s.split_ascii_whitespace().any(|has| has == want)),
            None => self.cfg.required_scopes.is_empty(),
        };
        let bearer_ok = plain_bearer(obj);
        let mut consumer = None;
        for c in &self.consumer_claims {
            let Some(text) = obj.get(c).and_then(claim_text) else {
                continue;
            };
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            if !valid_consumer(text) {
                return Err(format!("the answer's `{c}` cannot name a consumer"));
            }
            consumer = Some(text.to_string());
            break;
        }
        let consumer = consumer.ok_or_else(|| {
            format!(
                "the answer names no consumer ({})",
                self.consumer_claims.join(", ")
            )
        })?;
        let set_headers = self
            .forward
            .iter()
            .filter_map(|(claim, header)| {
                let v = obj.get(claim).and_then(claim_text)?;
                (v.len() <= MAX_CLAIM_HEADER && http::HeaderValue::from_str(&v).is_ok())
                    .then(|| (header.clone(), v))
            })
            .collect();
        let mut groups = Vec::new();
        if let Some(claim) = &self.cfg.groups_claim
            && let Some(v) = obj.get(claim)
        {
            crate::jwt::claim_groups(v, &mut groups);
        }
        Ok(Answer::Active(Arc::new(Token {
            consumer,
            exp,
            nbf,
            audience_ok,
            scopes_ok,
            bearer_ok,
            set_headers,
            groups,
        })))
    }

    /// Whether an answer lets the request through, `now` being Unix
    /// seconds. Run on every request, cached answers included, so `nbf`
    /// and `exp` are checked against the time of the request.
    pub fn judge(&self, a: &Answer, now: u64) -> Outcome {
        let invalid = |message: &'static str, consumer: Option<&String>| {
            Outcome::Refuse(Refusal {
                status: 401,
                error: "unauthorized",
                message,
                challenge: "Bearer error=\"invalid_token\"".to_string(),
                consumer: consumer.cloned(),
            })
        };
        let t = match a {
            Answer::Inactive => return invalid("the token is not active", None),
            Answer::Active(t) => t,
        };
        let who = Some(&t.consumer);
        if t.exp
            .is_some_and(|exp| exp.saturating_add(CLOCK_LEEWAY) < now)
        {
            return invalid("the token has expired", who);
        }
        if t.nbf
            .is_some_and(|nbf| nbf > now.saturating_add(CLOCK_LEEWAY))
        {
            return invalid("the token is not valid yet", who);
        }
        if !t.bearer_ok {
            return invalid(
                "the token is not a bearer access token (a refresh, ID or key-bound token)",
                who,
            );
        }
        if !t.audience_ok {
            return invalid("the token is not meant for this API", who);
        }
        if !t.scopes_ok {
            return Outcome::Refuse(Refusal {
                status: 403,
                error: "forbidden",
                message: "the token lacks a scope this route needs",
                challenge: self.scope_challenge.clone(),
                consumer: Some(t.consumer.clone()),
            });
        }
        Outcome::Allow(Arc::clone(t))
    }

    /// The changes an allowed request gets on its way upstream: the
    /// client's own copies of the forwarded claim headers go, the token's
    /// claims come in.
    pub fn action(&self, t: &Token) -> RequestAction {
        RequestAction {
            set_headers: t.set_headers.clone(),
            remove_headers: self.strip.clone(),
            path: None,
            respond: None,
        }
    }

    /// Checks a bearer token (the `Authorization` header's, through
    /// [`crate::jwt::bearer`]), with the cache or the endpoint.
    pub async fn check(&self, token: &str) -> Outcome {
        if token.is_empty() {
            // No credentials: RFC 6750 section 3.1 gives no error code.
            return Outcome::Refuse(Refusal {
                status: 401,
                error: "unauthorized",
                message: "missing bearer token",
                challenge: "Bearer".to_string(),
                consumer: None,
            });
        }
        if token.len() > MAX_TOKEN {
            self.counters.inactive.fetch_add(1, Ordering::Relaxed);
            return self.judge(&Answer::Inactive, 0);
        }
        let start = Instant::now();
        let key = self.cache.as_ref().map(|c| c.key_of(token));
        if let (Some(c), Some(k)) = (&self.cache, &key)
            && let Some(a) = c.get(k, start)
        {
            self.counters.cache_hits.fetch_add(1, Ordering::Relaxed);
            return self.counted(self.judge(&a, unix_now()));
        }
        // A miss: ask, or wait for the request already asking about this
        // token. A waiter that finds no answer kept afterwards (the call
        // failed, was dropped, or its answer can't be kept) asks itself,
        // in what is left of its own timeout_ms.
        let mut budget = self.timeout;
        let mut _lead = None;
        if let (Some(c), Some(k)) = (&self.cache, &key) {
            match c.join(k) {
                Join::Lead(l) => _lead = Some(l),
                Join::Wait(mut rx) => {
                    let _ = tokio::time::timeout(self.timeout, rx.changed()).await;
                    if let Some(a) = c.get(k, Instant::now()) {
                        self.counters.cache_hits.fetch_add(1, Ordering::Relaxed);
                        return self.counted(self.judge(&a, unix_now()));
                    }
                    budget = self.timeout.saturating_sub(start.elapsed());
                }
            }
        }
        if budget.is_zero() {
            self.counters.errors.fetch_add(1, Ordering::Relaxed);
            return Outcome::Unavailable(format!(
                "oauth_introspection '{}': no answer within {} ms",
                self.cfg.name,
                self.timeout.as_millis()
            ));
        }
        let called = tokio::time::timeout(
            budget,
            authcall::call(&self.target, &self.request(token), false, MAX_BODY, budget),
        )
        .await;
        if !matches!(&called, Ok(Err(e)) if authcall::is_busy(e)) {
            self.counters.observe(start.elapsed());
        }
        let parsed = match called {
            Ok(Ok(reply)) => self.parse(&reply),
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err(format!("no answer within {} ms", self.timeout.as_millis())),
        };
        match parsed {
            Ok(a) => {
                let now = unix_now();
                if let (Some(c), Some(k)) = (&self.cache, key)
                    && let Some(ttl) = c.ttl(&a, now)
                {
                    c.put(k, a.clone(), ttl, Instant::now());
                }
                self.counted(self.judge(&a, now))
            }
            Err(why) => {
                self.counters.errors.fetch_add(1, Ordering::Relaxed);
                self.warn(&why);
                Outcome::Unavailable(format!("oauth_introspection '{}': {why}", self.cfg.name))
            }
        }
    }

    fn counted(&self, o: Outcome) -> Outcome {
        match &o {
            Outcome::Allow(_) => &self.counters.active,
            Outcome::Refuse(_) => &self.counters.inactive,
            Outcome::Unavailable(_) => &self.counters.errors,
        }
        .fetch_add(1, Ordering::Relaxed);
        o
    }

    /// Logs a failure, at most every 10 seconds per endpoint.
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
            log::warn!("oauth_introspection '{}': {why}", self.cfg.name);
        }
    }
}

/// The request head up to its `content-length`, and the body's tail after
/// the token, for an endpoint and its client credentials. RFC 6749
/// section 2.3.1: both credentials are form-encoded, for Basic too.
fn request_parts(
    cfg: &OAuthIntrospectionConfig,
    url: &crate::http_client::Url,
    secret: &str,
) -> (Vec<u8>, String) {
    let mut head = format!(
        "POST {} HTTP/1.1\r\nhost: {}\r\ncontent-type: application/x-www-form-urlencoded\r\naccept: application/json\r\n",
        url.path, url.authority
    );
    let id = crate::sso::enc(&cfg.client_id);
    let secret = crate::sso::enc(secret);
    let tail = match cfg.auth_method {
        IntrospectionAuthMethod::ClientSecretBasic => {
            head.push_str("authorization: Basic ");
            head.push_str(&STANDARD.encode(format!("{id}:{secret}")));
            head.push_str("\r\n");
            String::new()
        }
        IntrospectionAuthMethod::ClientSecretPost => {
            format!("&client_id={id}&client_secret={secret}")
        }
    };
    (head.into_bytes(), tail)
}

/// Whether an active answer describes a token that may be used as a plain
/// bearer access token. Many servers answer `active: true` for refresh
/// tokens too (Keycloak's `typ: Refresh`, Ory Hydra's `token_use:
/// refresh_token`), whatever `token_type_hint` said, and a token bound to
/// a DPoP key or a client certificate (`cnf`, RFC 9449 and RFC 8705) is
/// only good with a proof the gateway does not check: none of those may
/// pass as a bearer token.
fn plain_bearer(obj: &serde_json::Map<String, Value>) -> bool {
    let text = |name: &str| obj.get(name).and_then(Value::as_str).map(str::trim);
    if let Some(t) = text("token_type")
        && !t.eq_ignore_ascii_case("bearer")
        && !t.eq_ignore_ascii_case("access_token")
    {
        return false;
    }
    if text("token_use").is_some_and(|u| !u.eq_ignore_ascii_case("access_token")) {
        return false;
    }
    if text("typ").is_some_and(|t| {
        ["refresh", "offline", "id", "refresh_token", "id_token"]
            .iter()
            .any(|k| t.eq_ignore_ascii_case(k))
    }) {
        return false;
    }
    !obj.get("cnf").is_some_and(|c| !c.is_null())
}

/// A claim's value as header text: strings as they are, numbers and
/// booleans written out, lists of those joined with `, `. Objects and
/// nulls give nothing.
fn claim_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(_) | Value::Bool(_) => Some(v.to_string()),
        Value::Array(list) => {
            let parts: Vec<String> = list
                .iter()
                .map(|x| match x {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(_) | Value::Bool(_) => Some(x.to_string()),
                    _ => None,
                })
                .collect::<Option<_>>()?;
            Some(parts.join(", "))
        }
        _ => None,
    }
}

/// Every endpoint, and each route's by route index.
pub type Built = (Vec<Arc<Service>>, Vec<Option<Arc<Service>>>);

/// Builds the config's endpoints, carrying counters (and unchanged caches)
/// over from `previous`.
pub fn build_all(cfg: &crate::config::Config, previous: &[Arc<Service>]) -> std::io::Result<Built> {
    let mut services = Vec::with_capacity(cfg.oauth_introspection.len());
    for o in &cfg.oauth_introspection {
        let old = previous.iter().find(|p| p.cfg.name == o.name);
        services.push(Arc::new(Service::build(o, old.map(|a| a.as_ref()))?));
    }
    let routes = cfg
        .routes
        .iter()
        .map(|r| {
            (r.auth == crate::config::AuthMode::OAuth)
                .then(|| {
                    services
                        .iter()
                        .find(|s| s.cfg.name == r.oauth_introspection)
                        .cloned()
                })
                .flatten()
        })
        .collect();
    Ok((services, routes))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Secret(std::path::PathBuf);
    impl Drop for Secret {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// A secret file, removed when dropped.
    fn secret(content: &str) -> Secret {
        use std::sync::atomic::AtomicUsize;
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "dwarpal-introspect-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&p, content).unwrap();
        Secret(p)
    }

    fn cfg(file: &Secret, extra: &str) -> OAuthIntrospectionConfig {
        toml::from_str(&format!(
            "name = \"idp\"\nurl = \"https://auth.example.com/oauth2/introspect\"\nclient_id = \"gateway\"\nclient_secret_file = \"{}\"\n{extra}",
            file.0.display()
        ))
        .unwrap()
    }

    fn server() -> ServerConfig {
        let c: crate::config::Config =
            toml::from_str("[server]\nlisten = \"127.0.0.1:8080\"\n").unwrap();
        c.server
    }

    fn service(extra: &str) -> Service {
        let f = secret("s3cret\n");
        Service::build(&cfg(&f, extra), None).unwrap()
    }

    fn reply(status: u16, body: &str) -> Reply {
        Reply {
            status,
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        }
    }

    fn text(b: &[u8]) -> String {
        String::from_utf8(b.to_vec()).unwrap()
    }

    #[test]
    fn builds_a_basic_request_with_the_token_encoded() {
        let s = service("");
        let t = text(&s.request("a+b/c=d&e f%"));
        let (head, body) = t.split_once("\r\n\r\n").unwrap();
        assert!(
            head.starts_with(
                "POST /oauth2/introspect HTTP/1.1\r\nhost: auth.example.com\r\ncontent-type: application/x-www-form-urlencoded\r\naccept: application/json\r\n"
            ),
            "{head}"
        );
        let basic = STANDARD.encode("gateway:s3cret");
        assert!(
            head.contains(&format!("authorization: Basic {basic}\r\n")),
            "{head}"
        );
        assert_eq!(
            body,
            "token=a%2Bb%2Fc%3Dd%26e%20f%25&token_type_hint=access_token"
        );
        assert!(head.ends_with(&format!("content-length: {}", body.len())));
        assert!(!body.contains("s3cret"));
    }

    #[test]
    fn builds_a_post_request_with_credentials_in_the_body() {
        let f = secret("p@ss:word\n");
        let mut c = cfg(&f, "auth_method = \"client_secret_post\"");
        c.client_id = "my app".into();
        let s = Service::build(&c, None).unwrap();
        let t = text(&s.request("tok"));
        let (head, body) = t.split_once("\r\n\r\n").unwrap();
        assert!(!head.contains("authorization"), "{head}");
        assert_eq!(
            body,
            "token=tok&token_type_hint=access_token&client_id=my%20app&client_secret=p%40ss%3Aword"
        );
        // Basic form-encodes the credentials too (RFC 6749 2.3.1).
        c.auth_method = IntrospectionAuthMethod::ClientSecretBasic;
        let s = Service::build(&c, None).unwrap();
        let basic = STANDARD.encode("my%20app:p%40ss%3Aword");
        assert!(text(&s.request("tok")).contains(&basic));
        // The secret never shows in Debug output.
        assert!(!format!("{s:?}").contains("p@ss"));
    }

    #[test]
    fn reads_active_and_inactive_answers() {
        let s = service(
            "forward_claims = { sub = \"X-User-Id\", scope = \"x-scopes\", groups = \"x-groups\", extra = \"x-extra\" }",
        );
        assert_eq!(
            s.parse(&reply(200, r#"{"active":false}"#)).unwrap(),
            Answer::Inactive
        );
        let a = s
            .parse(&reply(
                200,
                r#"{"active":true,"sub":"alice","scope":"read write","exp":2000000000,"nbf":1,"groups":["a","b"],"extra":{"x":1}}"#,
            ))
            .unwrap();
        let Answer::Active(t) = a else { panic!() };
        assert_eq!(t.consumer, "alice");
        assert_eq!((t.exp, t.nbf), (Some(2_000_000_000), Some(1)));
        assert_eq!(
            t.set_headers,
            vec![
                ("x-groups".to_string(), "a, b".to_string()),
                ("x-scopes".to_string(), "read write".to_string()),
                ("x-user-id".to_string(), "alice".to_string()),
            ]
        );
        assert_eq!(
            s.action(&t).remove_headers,
            vec!["x-extra", "x-groups", "x-scopes", "x-user-id"]
        );
        // Unusable answers are errors, so the request gets a 503.
        for bad in [
            reply(500, r#"{"active":true,"sub":"a"}"#),
            reply(401, r#"{"error":"invalid_client"}"#),
            reply(200, "not json"),
            reply(200, "[1]"),
            reply(200, r#"{"sub":"a"}"#),
            reply(200, r#"{"active":"true","sub":"a"}"#),
            reply(200, r#"{"active":true,"sub":"a","exp":"soon"}"#),
            reply(200, r#"{"active":true,"sub":"a","nbf":-5}"#),
            reply(200, r#"{"active":true}"#),
            reply(200, r#"{"active":true,"sub":"a\u0001b"}"#),
        ] {
            assert!(s.parse(&bad).is_err(), "{:?}", text(&bad.body));
        }
        // A claim value that can't go in a header is left out.
        let Answer::Active(t) = s
            .parse(&reply(200, r#"{"active":true,"sub":"a","scope":"x\ny"}"#))
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            t.set_headers,
            vec![("x-user-id".to_string(), "a".to_string())]
        );
    }

    #[test]
    fn reads_groups_from_the_groups_claim() {
        let groups = |s: &Service, body: &str| match s.parse(&reply(200, body)).unwrap() {
            Answer::Active(t) => t.groups.clone(),
            Answer::Inactive => panic!(),
        };
        let s = service("groups_claim = \"roles\"");
        assert_eq!(
            groups(
                &s,
                r#"{"active":true,"sub":"a","roles":["admins",7,"ops"]}"#
            ),
            ["admins", "ops"]
        );
        assert_eq!(
            groups(&s, r#"{"active":true,"sub":"a","roles":"read  write"}"#),
            ["read", "write"]
        );
        assert!(groups(&s, r#"{"active":true,"sub":"a","roles":{"x":1}}"#).is_empty());
        assert!(groups(&s, r#"{"active":true,"sub":"a"}"#).is_empty());
        // Without groups_claim, none, whatever the answer holds.
        let s = service("");
        assert!(groups(&s, r#"{"active":true,"sub":"a","roles":["admins"]}"#).is_empty());
        let f = secret("s");
        assert!(check_config(&cfg(&f, "groups_claim = \"\""), &server()).is_err());
    }

    #[test]
    fn falls_back_to_client_id_and_username_for_the_consumer() {
        let s = service("");
        let who = |body: &str| match s.parse(&reply(200, body)).unwrap() {
            Answer::Active(t) => t.consumer.clone(),
            Answer::Inactive => panic!(),
        };
        assert_eq!(
            who(r#"{"active":true,"sub":"u1","client_id":"c","username":"n"}"#),
            "u1"
        );
        assert_eq!(
            who(r#"{"active":true,"client_id":"c","username":"n"}"#),
            "c"
        );
        assert_eq!(who(r#"{"active":true,"sub":"","username":"n"}"#), "n");
        assert_eq!(who(r#"{"active":true,"sub":42}"#), "42");
        let s = service("consumer_claim = \"email\"");
        let Answer::Active(t) = s
            .parse(&reply(
                200,
                r#"{"active":true,"sub":"u1","email":"a@example.com"}"#,
            ))
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(t.consumer, "a@example.com");
        let Answer::Active(t) = s
            .parse(&reply(
                200,
                r#"{"active":true,"sub":"u1","client_id":"svc"}"#,
            ))
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(t.consumer, "svc");
    }

    fn outcome_of(s: &Service, body: &str, now: u64) -> Outcome {
        s.judge(&s.parse(&reply(200, body)).unwrap(), now)
    }

    fn refusal(o: Outcome) -> Refusal {
        match o {
            Outcome::Refuse(r) => r,
            o => panic!("not refused: {o:?}"),
        }
    }

    #[test]
    fn checks_time_audience_and_scopes() {
        let now = 1_700_000_000;
        let s = service("");
        assert!(matches!(
            outcome_of(&s, r#"{"active":true,"sub":"a"}"#, now),
            Outcome::Allow(_)
        ));
        let r = refusal(outcome_of(&s, r#"{"active":false}"#, now));
        assert_eq!((r.status, r.error), (401, "unauthorized"));
        assert_eq!(r.challenge, "Bearer error=\"invalid_token\"");
        // Expired, with the leeway.
        let body = |exp: u64| format!(r#"{{"active":true,"sub":"a","exp":{exp}}}"#);
        let r = refusal(outcome_of(&s, &body(now - CLOCK_LEEWAY - 1), now));
        assert_eq!((r.status, r.message), (401, "the token has expired"));
        assert_eq!(r.consumer.as_deref(), Some("a"));
        assert!(matches!(
            outcome_of(&s, &body(now - 5), now),
            Outcome::Allow(_)
        ));
        // Not valid yet.
        let nbf = format!(
            r#"{{"active":true,"sub":"a","nbf":{}}}"#,
            now + CLOCK_LEEWAY + 10
        );
        let r = refusal(outcome_of(&s, &nbf, now));
        assert_eq!((r.status, r.message), (401, "the token is not valid yet"));
        assert!(matches!(outcome_of(&s, &nbf, now + 20), Outcome::Allow(_)));

        // Audience: a string or a list, one of them matching.
        let s = service("audience = \"orders-api\"");
        assert!(matches!(
            outcome_of(&s, r#"{"active":true,"sub":"a","aud":"orders-api"}"#, now),
            Outcome::Allow(_)
        ));
        assert!(matches!(
            outcome_of(
                &s,
                r#"{"active":true,"sub":"a","aud":["x","orders-api"]}"#,
                now
            ),
            Outcome::Allow(_)
        ));
        for wrong in [
            r#"{"active":true,"sub":"a","aud":"billing"}"#,
            r#"{"active":true,"sub":"a","aud":["x","y"]}"#,
            r#"{"active":true,"sub":"a"}"#,
        ] {
            let r = refusal(outcome_of(&s, wrong, now));
            assert_eq!(
                (r.status, r.message),
                (401, "the token is not meant for this API")
            );
        }
        let s = service("audience = [\"a1\", \"a2\"]");
        assert!(matches!(
            outcome_of(&s, r#"{"active":true,"sub":"a","aud":["a2"]}"#, now),
            Outcome::Allow(_)
        ));

        // Scopes: all needed, as whole words.
        let s = service("required_scopes = [\"orders:read\", \"profile\"]");
        assert!(matches!(
            outcome_of(
                &s,
                r#"{"active":true,"sub":"a","scope":"profile  orders:read email"}"#,
                now
            ),
            Outcome::Allow(_)
        ));
        for short in [
            r#"{"active":true,"sub":"a","scope":"orders:read"}"#,
            r#"{"active":true,"sub":"a","scope":"orders:reader profile"}"#,
            r#"{"active":true,"sub":"a"}"#,
        ] {
            let r = refusal(outcome_of(&s, short, now));
            assert_eq!((r.status, r.error), (403, "forbidden"));
            assert_eq!(
                r.challenge,
                "Bearer error=\"insufficient_scope\", scope=\"orders:read profile\""
            );
            assert_eq!(r.consumer.as_deref(), Some("a"));
        }
    }

    #[test]
    fn refresh_id_and_key_bound_tokens_are_not_bearer_tokens() {
        let now = 1_700_000_000;
        let s = service("");
        for ok in [
            r#"{"active":true,"sub":"a","token_type":"Bearer"}"#,
            r#"{"active":true,"sub":"a","token_type":"bearer","typ":"Bearer"}"#,
            r#"{"active":true,"sub":"a","token_use":"access_token"}"#,
            r#"{"active":true,"sub":"a","cnf":null}"#,
        ] {
            assert!(
                matches!(outcome_of(&s, ok, now), Outcome::Allow(_)),
                "{ok} was refused"
            );
        }
        for wrong in [
            // Keycloak's refresh, offline and ID tokens.
            r#"{"active":true,"sub":"a","typ":"Refresh"}"#,
            r#"{"active":true,"sub":"a","typ":"Offline"}"#,
            r#"{"active":true,"sub":"a","typ":"ID"}"#,
            // Ory Hydra's refresh tokens.
            r#"{"active":true,"sub":"a","token_type":"Bearer","token_use":"refresh_token"}"#,
            r#"{"active":true,"sub":"a","token_type":"refresh_token"}"#,
            // Bound to a DPoP key or a client certificate.
            r#"{"active":true,"sub":"a","token_type":"DPoP","cnf":{"jkt":"abc"}}"#,
            r#"{"active":true,"sub":"a","cnf":{"x5t#S256":"abc"}}"#,
        ] {
            let r = refusal(outcome_of(&s, wrong, now));
            assert_eq!((r.status, r.error), (401, "unauthorized"), "{wrong}");
            assert!(r.message.contains("not a bearer access token"), "{wrong}");
            assert_eq!(r.consumer.as_deref(), Some("a"));
        }
    }

    #[test]
    fn cache_ttl_is_capped_by_exp_and_inactive_answers_are_short() {
        let c = Cache::new(60).unwrap();
        let now = 1_700_000_000;
        let active = |exp: Option<u64>| {
            Answer::Active(Arc::new(Token {
                consumer: "a".into(),
                exp,
                nbf: None,
                audience_ok: true,
                bearer_ok: true,
                scopes_ok: true,
                set_headers: Vec::new(),
                groups: Vec::new(),
            }))
        };
        assert_eq!(c.ttl(&active(None), now), Some(Duration::from_secs(60)));
        assert_eq!(
            c.ttl(&active(Some(now + 15)), now),
            Some(Duration::from_secs(15))
        );
        assert_eq!(
            c.ttl(&active(Some(now + 3600)), now),
            Some(Duration::from_secs(60))
        );
        assert_eq!(c.ttl(&active(Some(now)), now), None);
        assert_eq!(c.ttl(&active(Some(now - 5)), now), None);
        assert_eq!(
            c.ttl(&Answer::Inactive, now),
            Some(Duration::from_secs(INACTIVE_CACHE_SECS))
        );
        let c = Cache::new(4).unwrap();
        assert_eq!(c.ttl(&Answer::Inactive, now), Some(Duration::from_secs(4)));
        // cache_secs = 0 builds no cache at all.
        assert!(service("cache_secs = 0").cache.is_none());
        assert!(service("").cache.is_some());
    }

    #[test]
    fn cache_keys_are_keyed_hashes_not_tokens() {
        let c = Cache::new(60).unwrap();
        let k = c.key_of("opaque-token-1");
        assert_eq!(k, c.key_of("opaque-token-1"));
        assert_ne!(k, c.key_of("opaque-token-2"));
        // Not the token, nor its plain SHA-256: another cache (another
        // key) gives another hash for the same token.
        use sha2::Digest;
        let plain: [u8; 32] = sha2::Sha256::digest(b"opaque-token-1").into();
        assert_ne!(k, plain);
        assert_ne!(k, Cache::new(60).unwrap().key_of("opaque-token-1"));
    }

    #[test]
    fn cache_keeps_answers_for_their_time_and_stays_bounded() {
        let c = Cache::new(60).unwrap();
        let now = Instant::now();
        let ttl = Duration::from_secs(10);
        c.put([1; 32], Answer::Inactive, ttl, now);
        assert_eq!(
            c.get(&[1; 32], now + Duration::from_secs(9)),
            Some(Answer::Inactive)
        );
        assert_eq!(c.get(&[1; 32], now + Duration::from_secs(11)), None);
        assert_eq!(c.len(), 0);
        for i in 0..CACHE_MAX + 5 {
            let mut k = [0u8; 32];
            k[..8].copy_from_slice(&(i as u64).to_be_bytes());
            c.put(k, Answer::Inactive, ttl, now);
        }
        assert!(c.len() <= CACHE_MAX);
        assert!(c.len() >= CACHE_MAX - CACHE_MAX / 10, "{}", c.len());
    }

    #[test]
    fn keeps_the_cache_and_counters_across_reloads() {
        let f = secret("s");
        let c = cfg(&f, "");
        let a = Service::build(&c, None).unwrap();
        a.counters.active.fetch_add(2, Ordering::Relaxed);
        let b = Service::build(&c, Some(&a)).unwrap();
        assert!(Arc::ptr_eq(
            a.cache.as_ref().unwrap(),
            b.cache.as_ref().unwrap()
        ));
        assert_eq!(b.counters.active.load(Ordering::Relaxed), 2);
        let mut changed = c.clone();
        changed.required_scopes = vec!["admin".into()];
        let d = Service::build(&changed, Some(&b)).unwrap();
        assert!(!Arc::ptr_eq(
            b.cache.as_ref().unwrap(),
            d.cache.as_ref().unwrap()
        ));
    }

    #[test]
    fn needs_a_readable_secret() {
        let f = secret("s");
        let mut c = cfg(&f, "");
        c.client_secret_file = "/nonexistent/dwarpal-secret".into();
        let e = Service::build(&c, None).unwrap_err().to_string();
        assert!(e.contains("client_secret_file"), "{e}");
        let empty = secret("  \n");
        let c = cfg(&empty, "");
        assert!(Service::build(&c, None).is_err());
    }

    #[test]
    fn checks_config() {
        let srv = server();
        let f = secret("s");
        assert!(check_config(&cfg(&f, ""), &srv).is_ok());
        let bad = [
            "timeout_ms = 0",
            "cache_secs = 7200",
            "required_scopes = [\"has space\"]",
            "required_scopes = [\"\"]",
            "audience = [\"\"]",
            "consumer_claim = \"\"",
            "forward_claims = { sub = \"bad header\" }",
            "forward_claims = { sub = \"x-consumer-name\" }",
            "forward_claims = { sub = \"x-request-id\" }",
            "forward_claims = { sub = \"content-length\" }",
            "forward_claims = { sub = \"x-a\", scope = \"X-A\" }",
            "auth_method = \"private_key_jwt\"",
        ];
        for b in bad {
            let parsed: Result<OAuthIntrospectionConfig, _> = toml::from_str(&format!(
                "name = \"idp\"\nurl = \"https://a.example.com/i\"\nclient_id = \"g\"\nclient_secret_file = \"/s\"\n{b}"
            ));
            assert!(
                parsed.map_or(true, |c| check_config(&c, &srv).is_err()),
                "{b} was accepted"
            );
        }
        let mut c = cfg(&f, "");
        c.url = "ftp://x".into();
        assert!(check_config(&c, &srv).is_err());
        c.url = "https://auth.example.com/i?x=1".into();
        assert!(check_config(&c, &srv).is_err());
        c.url = "http://127.0.0.1:9/introspect".into();
        assert!(check_config(&c, &srv).is_ok());
        c.client_id = " ".into();
        assert!(check_config(&c, &srv).is_err());
        c.client_id = "g".into();
        c.client_secret_file = String::new();
        assert!(check_config(&c, &srv).is_err());
        c.client_secret_file = "/s".into();
        c.name = "bad name".into();
        assert!(check_config(&c, &srv).is_err());
    }

    #[test]
    fn reads_claims_as_header_text() {
        assert_eq!(claim_text(&Value::from("x")), Some("x".into()));
        assert_eq!(claim_text(&Value::from(7)), Some("7".into()));
        assert_eq!(claim_text(&Value::from(true)), Some("true".into()));
        assert_eq!(
            claim_text(&serde_json::json!(["a", 1])),
            Some("a, 1".into())
        );
        assert_eq!(claim_text(&serde_json::json!([{"a": 1}])), None);
        assert_eq!(claim_text(&serde_json::json!({"a": 1})), None);
        assert_eq!(claim_text(&Value::Null), None);
    }

    /// An endpoint on a local port answering `body` to each request, and
    /// the requests it got.
    async fn endpoint(body: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let log = Arc::clone(&log);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        let n = s.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        let t = String::from_utf8_lossy(&buf).to_string();
                        let Some((head, rest)) = t.split_once("\r\n\r\n") else {
                            continue;
                        };
                        let len: usize = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length: "))
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0);
                        if rest.len() < len {
                            continue;
                        }
                        log.lock().unwrap().push(t.clone());
                        buf.clear();
                        let answer = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        if s.write_all(answer.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (format!("http://{addr}/introspect"), seen)
    }

    #[tokio::test]
    async fn asks_the_endpoint_once_per_token_while_cached() {
        let (url, seen) = endpoint(r#"{"active":true,"sub":"alice","scope":"read"}"#).await;
        let f = secret("s");
        let mut c = cfg(&f, "forward_claims = { scope = \"x-scopes\" }");
        c.url = url;
        let s = Service::build(&c, None).unwrap();
        for _ in 0..3 {
            let Outcome::Allow(t) = s.check("tok-1").await else {
                panic!()
            };
            assert_eq!(t.consumer, "alice");
        }
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert!(matches!(s.check("tok-2").await, Outcome::Allow(_)));
        let got = seen.lock().unwrap().clone();
        assert_eq!(got.len(), 2);
        assert!(got[1].ends_with("token=tok-2&token_type_hint=access_token"));
        assert_eq!(s.counters.cache_hits.load(Ordering::Relaxed), 2);
        assert_eq!(s.counters.active.load(Ordering::Relaxed), 4);
        assert_eq!(s.counters.calls.load(Ordering::Relaxed), 2);
        // No token: refused without a call.
        let r = refusal(s.check("").await);
        assert_eq!((r.status, r.challenge.as_str()), (401, "Bearer"));
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn requests_at_once_with_one_token_ask_once() {
        let (url, seen) = endpoint(r#"{"active":true,"sub":"alice"}"#).await;
        let f = secret("s");
        let mut c = cfg(&f, "");
        c.url = url;
        let s = Arc::new(Service::build(&c, None).unwrap());
        let mut set = tokio::task::JoinSet::new();
        for _ in 0..20 {
            let s = Arc::clone(&s);
            set.spawn(async move { s.check("same-token").await });
        }
        while let Some(o) = set.join_next().await {
            assert!(matches!(o.unwrap(), Outcome::Allow(_)));
        }
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert_eq!(s.counters.cache_hits.load(Ordering::Relaxed), 19);
        assert!(s.cache.as_ref().unwrap().flights.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn waiters_wake_when_the_asking_request_is_dropped() {
        let c = Cache::new(60).unwrap();
        let k = c.key_of("t");
        let Join::Lead(lead) = c.join(&k) else {
            panic!()
        };
        let Join::Wait(mut rx) = c.join(&k) else {
            panic!()
        };
        drop(lead);
        // Woken at once (the sender is gone), and the next request leads.
        assert!(
            tokio::time::timeout(Duration::from_secs(1), rx.changed())
                .await
                .unwrap()
                .is_err()
        );
        assert!(matches!(c.join(&k), Join::Lead(_)));
    }

    #[tokio::test]
    async fn a_dead_endpoint_is_unavailable() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let f = secret("s");
        let mut c = cfg(&f, "");
        c.url = format!("http://127.0.0.1:{port}/");
        let s = Service::build(&c, None).unwrap();
        let Outcome::Unavailable(why) = s.check("secret-token-value").await else {
            panic!()
        };
        assert!(why.starts_with("oauth_introspection 'idp': "), "{why}");
        assert!(!why.contains("secret-token-value"));
        assert_eq!(s.counters.errors.load(Ordering::Relaxed), 1);
    }
}
