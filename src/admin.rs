// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Admin API and web dashboard, served on their own listener.
//!
//! Every `/api` call needs `Authorization: Bearer <token>`: the admin
//! token (an Owner), a user's personal token, or a session token from
//! signing in through `[admin.sso]`. Tokens are stored only as SHA-256
//! hashes. What each caller may do comes from their role; see `access`.
//! The dashboard's static files are public, but they hold no data: the
//! browser fetches everything through the API.
//!
//! Each change to routes, upstreams or keys is validated, applied without a
//! restart, saved to the config file and written to the audit log.

use crate::access::{self, Identity, Need};
use crate::access_log;
use crate::auth;
use crate::config::{
    AdminRole, AdminUserConfig, AlertRule, AlertsConfig, ApiKeyConfig, Config, RateLimitConfig,
    RouteConfig, UpstreamConfig, valid_name,
};
use crate::runtime::{ApplyError, Runtime, Shared};
use async_trait::async_trait;
use http::Response;
use pingora::apps::http_app::ServeHttp;
use pingora::protocols::http::ServerSession;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use subtle::ConstantTimeEq;

const INDEX_HTML: &str = include_str!("dashboard/index.html");
const APP_JS: &str = include_str!("dashboard/app.js");
const APP_CSS: &str = include_str!("dashboard/app.css");
const PAGES_JS: &str = include_str!("dashboard/pages.js");
const ALERTS_JS: &str = include_str!("dashboard/alerts.js");
const RELIABILITY_JS: &str = include_str!("dashboard/reliability.js");
const SECURITY_JS: &str = include_str!("dashboard/security.js");
const SHAPING_JS: &str = include_str!("dashboard/shaping.js");
const CACHE_JS: &str = include_str!("dashboard/cache.js");
const POLICIES_JS: &str = include_str!("dashboard/policies.js");
const ACCESS_JS: &str = include_str!("dashboard/access.js");
const GATEWAYS_JS: &str = include_str!("dashboard/gateways.js");
const OPENAPI_JS: &str = include_str!("dashboard/openapi.js");

/// Largest request body the admin API reads (an OpenAPI spec can be
/// large).
const MAX_BODY: usize = 4 * 1024 * 1024;

mod openapi_api;

/// Failed admin logins allowed per client IP: a burst of 10, then one
/// every 6 seconds.
const LOGIN_LIMIT: crate::config::RateLimitConfig = crate::config::RateLimitConfig {
    requests_per_second: 1.0 / 6.0,
    burst: 10,
};

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
                   img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

pub struct AdminApp {
    shared: Arc<Shared>,
    sso: crate::sso::Sso,
}

impl AdminApp {
    pub fn new(shared: Arc<Shared>) -> AdminApp {
        let admin = shared.current().cfg.admin.clone();
        let admin = admin.as_ref();
        crate::audit::init(
            admin.and_then(|a| a.audit_file.as_deref()),
            admin.and_then(|a| a.audit_key_env.as_deref()),
        );
        audit_as(None, "", "start", env!("CARGO_PKG_VERSION"), true, "");
        AdminApp {
            shared,
            sso: crate::sso::Sso::default(),
        }
    }
}

/// Who is making the current API call, and the projects it touches, for
/// `audit` to record without every handler passing them along.
#[derive(Clone)]
struct Actor {
    who: String,
    projects: Vec<String>,
    /// The config version the caller last read (`If-Match`): a change is
    /// refused with 412 if the config changed since, so two people
    /// editing at once never silently overwrite each other.
    if_match: Option<String>,
}

tokio::task_local! {
    static ACTOR: Actor;
}

/// A plain request, so routing can be unit tested without a socket.
pub struct AdminRequest {
    pub method: String,
    pub path: String,
    pub authorization: Option<String>,
    /// `If-Match`: the config version the caller last read.
    pub if_match: Option<String>,
    pub client_ip: String,
    pub body: Vec<u8>,
}

pub struct AdminResponse {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    /// For a redirect.
    pub location: Option<String>,
}

/// Micro-dollars as dollars, rounded to a millionth.
fn dollars(micros: u64) -> f64 {
    micros as f64 / 1_000_000.0
}

/// A short hash of the whole config, which GET /api/config returns as
/// `version` and changes take back as `If-Match`.
fn config_version(cfg: &Config) -> String {
    let text = cfg.to_toml().unwrap_or_default();
    hex::encode(&crate::runtime::sha256(text.as_bytes())[..8])
}

fn json_response(status: u16, v: Value) -> AdminResponse {
    AdminResponse {
        status,
        content_type: "application/json",
        body: v.to_string().into_bytes(),
        location: None,
    }
}

fn redirect(to: String) -> AdminResponse {
    AdminResponse {
        status: 302,
        content_type: "text/plain; charset=utf-8",
        body: Vec::new(),
        location: Some(to),
    }
}

fn error_response(status: u16, error: &str, message: impl Into<String>) -> AdminResponse {
    json_response(status, json!({ "error": error, "message": message.into() }))
}

fn apply_error(e: ApplyError) -> AdminResponse {
    match e {
        ApplyError::Invalid(m) => error_response(400, "invalid_config", m),
        ApplyError::NeedsRestart(m) => error_response(409, "needs_restart", m),
        ApplyError::Io(m) => error_response(500, "io_error", m),
        ApplyError::FileChanged(m) => error_response(409, "config_file_changed", m),
        ApplyError::Conflict(m) => error_response(412, "config_changed", m),
        ApplyError::Cluster(status, code, m) => error_response(status, code, m),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewKey {
    name: String,
    #[serde(default)]
    routes: Vec<String>,
    #[serde(default)]
    rate_limit: Option<RateLimitConfig>,
    /// Consumer groups, for routes' `allow_groups` and `deny_groups`.
    #[serde(default)]
    groups: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyUpdate {
    /// Required: an empty list means every `api_key` route, so leaving the
    /// field out must not widen a key's scope by accident.
    routes: Vec<String>,
    #[serde(default)]
    rate_limit: Option<RateLimitConfig>,
    /// Left out: the key keeps its groups. Dropping them silently could
    /// let it past a route's `deny_groups`.
    #[serde(default)]
    groups: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UserUpdate {
    #[serde(default)]
    name: String,
    #[serde(default)]
    role: Option<AdminRole>,
    #[serde(default)]
    projects: BTreeMap<String, AdminRole>,
}

/// Dashboard users, without their token hashes.
fn users_view(cfg: &Config) -> Value {
    let users = cfg.admin.as_ref().map_or(&[][..], |a| &a.users[..]);
    json!(
        users
            .iter()
            .map(|u| json!({
                "email": u.email,
                "name": u.name,
                "role": u.role.map(AdminRole::as_str),
                "projects": u.projects.iter().map(|(k, v)| (k.clone(), json!(v.as_str()))).collect::<serde_json::Map<_, _>>(),
                "has_token": u.token_sha256.is_some(),
            }))
            .collect::<Vec<_>>()
    )
}

fn owners(cfg: &Config) -> usize {
    cfg.admin.as_ref().map_or(0, |a| {
        a.users
            .iter()
            .filter(|u| u.role == Some(AdminRole::Owner))
            .count()
    })
}

/// A config view for the dashboard. Key hashes are left out: they are not
/// needed to manage keys, and there is no reason to hand them out.
/// The config as the dashboard sees it: no key hashes, passwords or
/// collector headers, which may hold keys.
fn public_config(cfg: &Config) -> Value {
    json!({
        "server": cfg.server,
        "admin": cfg.admin.as_ref().map(|a| json!({ "listen": a.listen })),
        "upstreams": cfg.upstreams,
        "routes": public_routes(&cfg.routes),
        "api_keys": cfg.api_keys.iter().map(|k| json!({
            "name": k.name,
            "routes": k.routes,
            "rate_limit": k.rate_limit,
            "groups": k.groups,
        })).collect::<Vec<_>>(),
        "jwt_issuers": cfg.jwt_issuers.iter().map(|j| json!({
            "name": j.name,
            "issuer": j.issuer,
            "audience": j.audience,
            "keys_from": if j.jwks_url.is_some() { "jwks_url" }
                else if j.jwks_file.is_some() { "jwks_file" } else { "hmac_secret_file" },
            "groups": j.groups,
            "groups_claim": j.groups_claim,
        })).collect::<Vec<_>>(),
        // Header files are named, not shown: they point at secrets.
        "ext_auth": cfg.ext_auth.iter().map(|e| json!({
            "name": e.name,
            "url": e.url,
            "timeout_ms": e.timeout_ms,
            "forward_headers": e.forward_headers,
            "response_headers": e.response_headers,
            "consumer_header": e.consumer_header,
            "failure_mode": e.failure_mode,
            "cache_secs": e.cache_secs,
            "header_files": e.header_files.keys().collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        // Never the client secret, nor where it is kept.
        "oauth_introspection": cfg.oauth_introspection.iter().map(|o| json!({
            "name": o.name,
            "url": o.url,
            "client_id": o.client_id,
            "auth_method": o.auth_method,
            "timeout_ms": o.timeout_ms,
            "audience": o.audience,
            "required_scopes": o.required_scopes,
            "consumer_claim": o.consumer_claim,
            "forward_claims": o.forward_claims,
            "groups_claim": o.groups_claim,
            "cache_secs": o.cache_secs,
        })).collect::<Vec<_>>(),
        "client_certs": cfg.client_certs.iter().map(|c| json!({
            "name": c.name,
            "routes": c.routes,
            "rate_limit": c.rate_limit,
            "groups": c.groups,
        })).collect::<Vec<_>>(),
        // Password hashes are left out, as key hashes are.
        "basic_auth_users": cfg.basic_auth_users.iter().map(|u| json!({
            "name": u.name,
            "routes": u.routes,
            "rate_limit": u.rate_limit,
            "groups": u.groups,
        })).collect::<Vec<_>>(),
        // Never the secret, nor where it is kept.
        "hmac_credentials": cfg.hmac_credentials.iter().map(|c| json!({
            "name": c.name,
            "key_id": c.key_id,
            "routes": c.routes,
            "rate_limit": c.rate_limit,
            "groups": c.groups,
        })).collect::<Vec<_>>(),
        "hmac_auth": cfg.hmac_auth,
        "maintenance": cfg.maintenance.as_ref().map(maintenance_view),
        "plugins": cfg.plugins,
        "projects": cfg.projects,
        "llm": cfg.llm.as_ref().map(|l| json!({
            "max_body_bytes": l.max_body_bytes,
            "max_buffered_bytes": l.max_buffered_bytes,
            "routes": l.routes.iter().map(|r| json!({
                "route": r.route,
                "tokens_per_minute": r.tokens_per_minute,
                "max_tokens_per_request": r.max_tokens_per_request,
                "redact": r.redact,
                "redact_patterns": r.redact_patterns.len(),
                "budget": r.budget,
                "cache": r.cache,
                "guard": r.guard.as_ref().map(|g| json!({
                    "deny": g.deny.len(),
                    "allow": g.allow.len(),
                    "block": g.block,
                    "injection": g.injection,
                })),
                "providers": r.providers.iter().map(|p| json!({
                    "upstream": p.upstream,
                    "models": p.models,
                    "key_env": p.key_env,
                    "key_set": !p.key_env.is_empty() && crate::secrets::is_set(&p.key_env),
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "prices": l.prices,
        })),
        "mcp": cfg.mcp.as_ref().map(|m| json!({
            "routes": m.routes.iter().map(|r| json!({
                "route": r.route,
                "allow_tools": r.allow_tools,
                "deny_tools": r.deny_tools,
                "keys": r.keys,
                "calls_per_minute": r.calls_per_minute,
            })).collect::<Vec<_>>(),
        })),
        "metrics": cfg.metrics.as_ref().map(|m| json!({
            "listen": m.listen,
            "https": m.tls.is_some(),
        })),
        "tracing": cfg.tracing.as_ref().map(|t| json!({
            "endpoint": t.endpoint,
            "service_name": t.service_name,
            "sample_ratio": t.sample_ratio,
        })),
        "portal": cfg.portal.as_ref().map(|p| json!({
            "listen": p.listen,
            "public_url": p.public_url,
            "invites": p.invites.len(),
        })),
        "rate_limit_store": cfg.rate_limit_store.as_ref().map(|s| json!({
            "redis": s.redis,
            "sync_ms": s.sync_ms,
            "key_prefix": s.key_prefix,
            "password": !s.password_env.is_empty(),
        })),
    })
}

/// The routes, with each terminate bypass header's `value_file` replaced
/// by `value_set`: where a secret is kept is not shown.
fn public_routes(routes: &[RouteConfig]) -> Value {
    let mut v = serde_json::to_value(routes).unwrap_or_default();
    for r in v.as_array_mut().into_iter().flatten() {
        hide_value_file(r.pointer_mut("/terminate/allow_header"));
    }
    v
}

fn hide_value_file(h: Option<&mut Value>) {
    if let Some(h) = h.and_then(Value::as_object_mut) {
        let set = h
            .remove("value_file")
            .is_some_and(|f| f.as_str().is_some_and(|f| !f.is_empty()));
        h.insert("value_set".into(), json!(set));
    }
}

/// `[maintenance]` as the admin API shows it: no `value_file`.
fn maintenance_view(m: &crate::terminate::MaintenanceConfig) -> Value {
    let mut v = serde_json::to_value(m).unwrap_or_default();
    v["enabled"] = json!(m.enabled);
    v["status"] = json!(m.status);
    hide_value_file(v.get_mut("allow_header"));
    v
}

/// A route saved through the admin API without its terminate bypass
/// header's `value_file` (which the API never shows) keeps the one it had
/// for the same header name.
fn keep_value_file(new: &mut RouteConfig, old: Option<&RouteConfig>) {
    let old = old
        .and_then(|o| o.terminate.as_ref())
        .and_then(|t| t.allow_header.as_ref());
    if let (Some(h), Some(o)) = (
        new.terminate.as_mut().and_then(|t| t.allow_header.as_mut()),
        old,
    ) && h.value_file.is_empty()
        && h.name.eq_ignore_ascii_case(&o.name)
    {
        h.value_file = o.value_file.clone();
    }
}

fn summary(rt: &Runtime) -> Value {
    json!({
        "upstreams": rt.cfg.upstreams.len(),
        "routes": rt.cfg.routes.len(),
        "api_keys": rt.cfg.api_keys.len(),
    })
}

fn parse<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, AdminResponse> {
    serde_json::from_slice(body).map_err(|e| error_response(400, "invalid_json", e.to_string()))
}

fn generate_key() -> Result<String, AdminResponse> {
    auth::generate_key().map_err(|_| error_response(500, "rng_error", "no random source"))
}

/// Writes one admin action to the log and the dashboard's history, with
/// the signed-in user making the call.
fn audit(client_ip: &str, action: &str, target: &str, ok: bool, detail: &str) {
    let actor = ACTOR.try_with(Actor::clone).ok();
    audit_as(actor.as_ref(), client_ip, action, target, ok, detail);
}

fn audit_as(
    actor: Option<&Actor>,
    client_ip: &str,
    action: &str,
    target: &str,
    ok: bool,
    detail: &str,
) {
    let entry = json!({
        "ts": access_log::now_rfc3339(),
        "user": actor.map(|a| a.who.as_str()),
        "client_ip": client_ip,
        "action": action,
        "target": target,
        "ok": ok,
        "detail": detail,
        "projects": actor.map(|a| a.projects.clone()).unwrap_or_default(),
    });
    if let Value::Object(m) = entry {
        crate::audit::record("admin_audit", m);
    }
}

/// A fresh check of the whole history, with where it ends and how it is
/// kept, for the History tab.
fn audit_status() -> Value {
    let chain = crate::audit::global().lock().unwrap();
    let report = chain.check();
    let (seq, head) = chain.head();
    json!({
        "report": report,
        "at_start": chain.at_start,
        "seq": seq,
        "head": head,
        "file": chain.stored_in_file(),
        "keyed": chain.key_id().is_some(),
        "key_id": chain.key_id(),
        "checked": access_log::now_rfc3339(),
    })
}

impl AdminApp {
    /// Who a bearer token belongs to: the admin token (an Owner), a live
    /// sign-in session, or a user's personal token. Roles are read from
    /// the running config each time, so a change applies at once.
    fn identify(&self, rt: &Runtime, header: Option<&str>) -> Option<Identity> {
        let admin = rt.cfg.admin.as_ref()?;
        let token = header.and_then(|h| h.strip_prefix("Bearer "))?.trim();
        if token.is_empty() {
            return None;
        }
        let got = auth::hash_key(token);
        let matches = |hex_hash: &str| {
            hex::decode(hex_hash.to_ascii_lowercase())
                .is_ok_and(|want| want.len() == 32 && bool::from(got.ct_eq(want.as_slice())))
        };
        if matches(&admin.token_sha256) {
            return Some(Identity::admin_token());
        }
        if token.starts_with(crate::sso::SESSION_PREFIX) {
            let email = self.sso.session(token)?;
            return admin
                .users
                .iter()
                .find(|u| u.email.eq_ignore_ascii_case(&email))
                .map(|u| Identity::from_user(u, "sso"));
        }
        admin
            .users
            .iter()
            .find(|u| u.token_sha256.as_deref().is_some_and(matches))
            .map(|u| Identity::from_user(u, "user_token"))
    }

    /// Routes one admin request. Public so tests can call it directly.
    pub async fn handle(&self, req: AdminRequest) -> AdminResponse {
        if let Some(page) = static_file(&req.method, &req.path) {
            return page;
        }
        if req.path.starts_with("/auth/") {
            return self.auth_page(&req.method, &req.path, &req.client_ip).await;
        }
        let id = match self.gate(&req.path, req.authorization.as_deref(), &req.client_ip) {
            Ok(id) => id,
            Err(refused) => return refused,
        };
        self.api(req, id).await
    }

    /// The sign-in pages, which need no token: `/auth/info` (what the
    /// sign-in screen offers), `/auth/login` and `/auth/callback`.
    /// `path` holds the query string.
    async fn auth_page(&self, method: &str, path: &str, ip: &str) -> AdminResponse {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let rt = self.shared.current();
        let sso = rt.cfg.admin.as_ref().and_then(|a| a.sso.clone());
        match (method, path) {
            ("GET", "/auth/info") => json_response(
                200,
                json!({ "sso": sso.as_ref().map(|s| json!({ "label": s.label })) }),
            ),
            ("GET", "/auth/login") => {
                let Some(sso) = sso else {
                    return error_response(404, "no_sso", "single sign-on is not set up");
                };
                let key = format!("admin-sso|{ip}");
                if !self.shared.limiter.check(&key, &LOGIN_LIMIT).allowed {
                    return signin_error("too many sign-in attempts; wait and try again");
                }
                match self.sso.start(&sso).await {
                    Ok(url) => redirect(url),
                    Err(m) => {
                        log::warn!("admin sign-in could not start: {m}");
                        signin_error(&m)
                    }
                }
            }
            ("GET", "/auth/callback") => {
                let Some(sso) = sso else {
                    return error_response(404, "no_sso", "single sign-on is not set up");
                };
                if let Some(e) = crate::sso::query_param(query, "error") {
                    return signin_error(&format!("the provider said: {e}"));
                }
                let (Some(code), Some(state)) = (
                    crate::sso::query_param(query, "code"),
                    crate::sso::query_param(query, "state"),
                ) else {
                    return signin_error("the provider's answer had no code");
                };
                let done = match self.sso.finish(&sso, &code, &state).await {
                    Ok(d) => d,
                    Err(m) => {
                        audit(ip, "login", "", false, &m);
                        return signin_error(&m);
                    }
                };
                let admin = rt.cfg.admin.as_ref();
                let Some(user) = admin.and_then(|a| {
                    a.users
                        .iter()
                        .find(|u| u.email.eq_ignore_ascii_case(&done.email))
                }) else {
                    audit(ip, "login", &done.email, false, "not a dashboard user");
                    return signin_error(&format!(
                        "{} has no access to this dashboard; ask an Owner to add you",
                        done.email
                    ));
                };
                let hours = admin.map_or(8, |a| a.session_hours);
                match self.sso.open(&user.email, hours) {
                    Ok(token) => {
                        let actor = Actor {
                            who: user.email.clone(),
                            projects: user.projects.keys().cloned().collect(),
                            if_match: None,
                        };
                        audit_as(Some(&actor), ip, "login", &user.email, true, "sso");
                        redirect(format!("/#session={token}"))
                    }
                    Err(m) => signin_error(&m),
                }
            }
            _ => error_response(404, "not_found", "no such page"),
        }
    }
}

/// Back to the sign-in screen with a reason to show.
fn signin_error(msg: &str) -> AdminResponse {
    redirect(format!("/#signin-error={}", crate::sso::enc(msg)))
}

/// The dashboard's own files, which need no token and hold no data.
fn static_file(method: &str, path: &str) -> Option<AdminResponse> {
    let (content_type, body) = match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => ("text/html; charset=utf-8", INDEX_HTML),
        ("GET", "/app.js") => ("text/javascript; charset=utf-8", APP_JS),
        ("GET", "/pages.js") => ("text/javascript; charset=utf-8", PAGES_JS),
        ("GET", "/alerts.js") => ("text/javascript; charset=utf-8", ALERTS_JS),
        ("GET", "/reliability.js") => ("text/javascript; charset=utf-8", RELIABILITY_JS),
        ("GET", "/security.js") => ("text/javascript; charset=utf-8", SECURITY_JS),
        ("GET", "/shaping.js") => ("text/javascript; charset=utf-8", SHAPING_JS),
        ("GET", "/cache.js") => ("text/javascript; charset=utf-8", CACHE_JS),
        ("GET", "/policies.js") => ("text/javascript; charset=utf-8", POLICIES_JS),
        ("GET", "/gateways.js") => ("text/javascript; charset=utf-8", GATEWAYS_JS),
        ("GET", "/openapi.js") => ("text/javascript; charset=utf-8", OPENAPI_JS),
        ("GET", "/access.js") => ("text/javascript; charset=utf-8", ACCESS_JS),
        ("GET", "/app.css") => ("text/css; charset=utf-8", APP_CSS),
        _ => return None,
    };
    Some(AdminResponse {
        status: 200,
        content_type,
        body: body.into(),
        location: None,
    })
}

impl AdminApp {
    /// Refuses a request that is not for the API or has no valid admin token,
    /// and throttles failed logins per client IP. Runs before the body is
    /// read, so an unauthenticated client cannot make the gateway buffer one.
    fn gate(
        &self,
        path: &str,
        authorization: Option<&str>,
        client_ip: &str,
    ) -> Result<Identity, AdminResponse> {
        if !path.starts_with("/api/") {
            return Err(error_response(404, "not_found", "no such page"));
        }
        let throttle_key = format!("admin-login|{client_ip}");
        if !self.shared.limiter.has_token(&throttle_key, &LOGIN_LIMIT) {
            return Err(error_response(
                429,
                "too_many_attempts",
                "too many failed logins; wait and try again",
            ));
        }
        match self.identify(&self.shared.current(), authorization) {
            Some(id) => Ok(id),
            None => {
                self.shared.limiter.check(&throttle_key, &LOGIN_LIMIT);
                audit(
                    client_ip,
                    "login",
                    "",
                    false,
                    "bad, expired or missing token",
                );
                Err(error_response(
                    401,
                    "unauthorized",
                    "missing, expired or invalid token; sign in again",
                ))
            }
        }
    }

    /// Serves an API call that already passed `gate`: checks the caller's
    /// role, runs the call as them, and trims the answer to what they may
    /// see.
    async fn api(&self, req: AdminRequest, id: Identity) -> AdminResponse {
        let rt = self.shared.current();
        let path = req.path.trim_start_matches("/api/").to_string();
        let segments: Vec<&str> = path.split('/').collect();
        let need = access::need(&rt.cfg, &req.method, &segments, &req.body);
        let projects = match &need {
            Need::Projects(_, ps) => ps.clone(),
            _ => Vec::new(),
        };
        let actor = Actor {
            who: id.who.clone(),
            projects,
            if_match: req.if_match.clone(),
        };
        if !access::allowed(&id, &need) {
            let why = access::refusal(&need);
            if req.method != "GET" {
                audit_as(Some(&actor), &req.client_ip, "denied", &path, false, &why);
            }
            return error_response(403, "forbidden", why);
        }
        let is_get = req.method == "GET";
        let mut resp = ACTOR.scope(actor, self.api_call(req, &id)).await;
        if is_get
            && resp.status == 200
            && !id.sees_all()
            && let Ok(mut v) = serde_json::from_slice::<Value>(&resp.body)
        {
            access::filter(&id, &rt.cfg, &segments, &mut v);
            resp.body = v.to_string().into_bytes();
        }
        resp
    }

    async fn api_call(&self, req: AdminRequest, id: &Identity) -> AdminResponse {
        let rt = self.shared.current();
        let segments: Vec<&str> = req.path.trim_start_matches("/api/").split('/').collect();
        let method = req.method.as_str();
        let ip = req.client_ip.as_str();
        match (method, segments.as_slice()) {
            ("GET", ["me"]) => json_response(200, id.view(&rt.cfg)),
            ("POST", ["logout"]) => {
                if let Some(t) = req
                    .authorization
                    .as_deref()
                    .and_then(|h| h.strip_prefix("Bearer "))
                {
                    self.sso.close(t.trim());
                }
                json_response(200, json!({ "ok": true }))
            }
            ("GET", ["audit"]) => {
                let log = crate::audit::global().lock().unwrap().recent();
                json_response(200, json!(log))
            }
            ("GET", ["audit", "verify"]) => json_response(200, audit_status()),
            ("GET", ["audit", "export"]) => AdminResponse {
                status: 200,
                content_type: "application/x-ndjson",
                body: crate::audit::global().lock().unwrap().export(),
                location: None,
            },
            ("GET", ["users"]) => json_response(200, users_view(&rt.cfg)),
            ("PUT", ["users", email]) => {
                let email = crate::sso::dec(email);
                let new: UserUpdate = match parse(&req.body) {
                    Ok(u) => u,
                    Err(e) => return e,
                };
                let old = rt.cfg.admin.as_ref().and_then(|a| {
                    a.users
                        .iter()
                        .find(|u| u.email.eq_ignore_ascii_case(&email))
                        .cloned()
                });
                let user = AdminUserConfig {
                    email: old.as_ref().map_or(email.clone(), |o| o.email.clone()),
                    name: new.name,
                    role: new.role,
                    projects: new.projects,
                    // The API never sets personal tokens: that stays in
                    // the config file, by an Owner.
                    token_sha256: old.as_ref().and_then(|o| o.token_sha256.clone()),
                };
                if let Err(m) = access::may_change_user(id, old.as_ref(), Some(&user)) {
                    return error_response(403, "forbidden", m);
                }
                if user.role != Some(AdminRole::Owner)
                    && old.as_ref().and_then(|o| o.role) == Some(AdminRole::Owner)
                    && owners(&rt.cfg) <= 1
                {
                    return error_response(
                        409,
                        "last_owner",
                        "keep at least one Owner user, or the admin token alone can manage access",
                    );
                }
                self.change(ip, "put_user", &user.email.clone(), move |c| {
                    let admin = c.admin.as_mut().ok_or_else(|| {
                        ApplyError::Invalid("the config has no [admin] section".into())
                    })?;
                    match admin
                        .users
                        .iter_mut()
                        .find(|u| u.email.eq_ignore_ascii_case(&user.email))
                    {
                        Some(u) => *u = user,
                        None => admin.users.push(user),
                    }
                    Ok(())
                })
                .await
            }
            ("DELETE", ["users", email]) => {
                let email = crate::sso::dec(email);
                let old = rt.cfg.admin.as_ref().and_then(|a| {
                    a.users
                        .iter()
                        .find(|u| u.email.eq_ignore_ascii_case(&email))
                        .cloned()
                });
                let Some(old) = old else {
                    return error_response(404, "not_found", format!("no user '{email}'"));
                };
                if let Err(m) = access::may_change_user(id, Some(&old), None) {
                    return error_response(403, "forbidden", m);
                }
                if old.role == Some(AdminRole::Owner) && owners(&rt.cfg) <= 1 {
                    return error_response(
                        409,
                        "last_owner",
                        "keep at least one Owner user, or the admin token alone can manage access",
                    );
                }
                let resp = self
                    .change(ip, "delete_user", &old.email.clone(), move |c| {
                        if let Some(a) = c.admin.as_mut() {
                            a.users
                                .retain(|u| !u.email.eq_ignore_ascii_case(&old.email));
                        }
                        Ok(())
                    })
                    .await;
                if resp.status == 200 {
                    self.sso.close_user(&email);
                }
                resp
            }
            ("GET", ["status"]) => json_response(
                200,
                json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "config_file": self.shared.config_path.as_ref().map(|p| p.display().to_string()),
                    "listen": rt.cfg.server.listen,
                    "counts": summary(&rt),
                }),
            ),
            ("GET", ["config"]) => {
                let mut v = public_config(&rt.cfg);
                v["version"] = json!(config_version(&rt.cfg));
                json_response(200, v)
            }
            ("GET", ["cluster"]) => match self.shared.cluster() {
                Some(c) => {
                    let mut v = json!(c.view());
                    v["enabled"] = json!(true);
                    v["sync_secs"] = json!(c.cfg.sync_secs);
                    json_response(200, v)
                }
                None => json_response(
                    200,
                    json!({ "enabled": false, "listen": rt.cfg.server.listen }),
                ),
            },
            ("POST", ["cluster", "promote"]) => {
                let Some(c) = self.shared.cluster().cloned() else {
                    return error_response(
                        409,
                        "no_cluster",
                        "this gateway has no [cluster] section",
                    );
                };
                #[derive(Deserialize)]
                struct Promote {
                    site: String,
                }
                let p: Promote = match parse(&req.body) {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                if p.site != c.cfg.site {
                    return error_response(
                        400,
                        "wrong_site",
                        format!("type this site's name, '{}', to promote it", c.cfg.site),
                    );
                }
                let r = c.promote().await;
                audit(
                    ip,
                    "promote_site",
                    &c.cfg.site,
                    r.is_ok(),
                    r.as_ref().err().map_or("", |e| e.as_str()),
                );
                if r.is_ok() {
                    c.sync(&self.shared).await;
                }
                match r {
                    Ok(v) => json_response(200, v),
                    Err(m) => error_response(409, "cannot_promote", m),
                }
            }
            ("GET", ["stats"]) => json_response(200, json!(self.shared.stats.snapshot())),
            ("GET", ["health"]) => json_response(200, json!(rt.health())),
            ("GET", ["errors"]) => json_response(200, json!(self.shared.stats.errors_since(0))),
            ("GET", ["errors", since]) => match since.parse::<u64>() {
                Ok(ms) => json_response(200, json!(self.shared.stats.errors_since(ms))),
                Err(_) => error_response(400, "bad_since", "give the time as Unix milliseconds"),
            },
            ("GET", ["certificates"]) => json_response(200, json!(crate::certs::summary())),
            ("GET", ["plugins"]) => {
                let (plugins, timeouts) = rt.plugins.summary();
                json_response(200, json!({ "plugins": plugins, "timeouts": timeouts }))
            }
            ("GET", ["llm", "usage"]) => {
                let usage = rt.llm.as_ref().map(|l| l.all_usage()).unwrap_or_default();
                json_response(
                    200,
                    json!(
                        usage
                            .into_iter()
                            .map(|(route, consumer, u)| json!({
                                "route": route,
                                "consumer": consumer,
                                "requests": u.requests,
                                "tokens": u.tokens,
                                "estimated": u.estimated,
                                "refused": u.refused,
                                "blocked": u.blocked,
                                "cost_usd": dollars(u.cost_micros),
                                "cache_hits": u.cache_hits,
                                "saved_usd": dollars(u.saved_micros),
                            }))
                            .collect::<Vec<_>>()
                    ),
                )
            }
            ("GET", ["llm", "spend"]) => {
                let spend = rt.llm.as_ref().map(|l| l.spend()).unwrap_or_default();
                let caches = rt.llm.as_ref().map(|l| l.cache_sizes()).unwrap_or_default();
                json_response(
                    200,
                    json!({
                        "budgets": spend.into_iter().map(|s| json!({
                            "route": s.route,
                            "who": s.who,
                            "today_usd": dollars(s.day_micros),
                            "month_usd": dollars(s.month_micros),
                            "day_limit_usd": s.day_limit_micros.map(dollars),
                            "month_limit_usd": s.month_limit_micros.map(dollars),
                        })).collect::<Vec<_>>(),
                        "caches": caches.into_iter().map(|(route, entries, bytes)| json!({
                            "route": route,
                            "entries": entries,
                            "bytes": bytes,
                        })).collect::<Vec<_>>(),
                    }),
                )
            }
            ("GET", ["mcp", "usage"]) => {
                let usage = rt.llm.as_ref().map(|l| l.tool_usage()).unwrap_or_default();
                json_response(
                    200,
                    json!(
                        usage
                            .into_iter()
                            .map(|(route, tool, u)| json!({
                                "route": route,
                                "tool": tool,
                                "calls": u.calls,
                                "denied": u.denied,
                                "limited": u.limited,
                            }))
                            .collect::<Vec<_>>()
                    ),
                )
            }
            ("GET", ["secrets"]) => json_response(200, crate::secrets::status_json()),
            ("POST", ["secrets", "refresh"]) => {
                if crate::secrets::loaded().is_none() {
                    return error_response(
                        409,
                        "no_secrets",
                        "the config has no [secrets] section; every variable comes from the environment",
                    );
                }
                let changed = tokio::task::spawn_blocking(crate::secrets::refresh)
                    .await
                    .unwrap_or_default();
                let rebuilt = if changed.is_empty() {
                    Ok(())
                } else {
                    crate::secrets::log_rotation(&changed);
                    self.shared.rebuild().await.map(|_| ())
                };
                audit(
                    ip,
                    "refresh_secrets",
                    &changed.join(","),
                    rebuilt.is_ok(),
                    &rebuilt
                        .as_ref()
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_default(),
                );
                match rebuilt {
                    Ok(()) => {
                        let mut v = crate::secrets::status_json();
                        v["changed"] = json!(changed);
                        json_response(200, v)
                    }
                    Err(e) => apply_error(e),
                }
            }
            ("GET", ["maintenance"]) => json_response(
                200,
                maintenance_view(&rt.cfg.maintenance.clone().unwrap_or_default()),
            ),
            ("POST", ["maintenance"]) => {
                // Fields left out keep their values; "" (or 0 seconds)
                // clears one. The bypass header is set in the config file
                // only: whoever names its value_file picks which of the
                // gateway's secrets is compared with requests.
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Switch {
                    enabled: bool,
                    #[serde(default)]
                    routes: Option<Vec<String>>,
                    #[serde(default)]
                    status: Option<u16>,
                    #[serde(default)]
                    body: Option<String>,
                    #[serde(default)]
                    content_type: Option<String>,
                    #[serde(default)]
                    retry_after_secs: Option<u64>,
                    #[serde(default)]
                    allow_ips: Option<Vec<String>>,
                }
                let w: Switch = match parse(&req.body) {
                    Ok(w) => w,
                    Err(e) => return e,
                };
                let action = if w.enabled {
                    "maintenance_on"
                } else {
                    "maintenance_off"
                };
                let target = match &w.routes {
                    Some(r) if !r.is_empty() => r.join(","),
                    _ => "all routes".to_string(),
                };
                self.change(ip, action, &target, move |c| {
                    let m = c.maintenance.get_or_insert_with(Default::default);
                    m.enabled = w.enabled;
                    if let Some(v) = w.routes {
                        m.routes = v;
                    }
                    if let Some(v) = w.status {
                        m.status = v;
                    }
                    if let Some(v) = w.body {
                        m.body = Some(v).filter(|v| !v.is_empty());
                    }
                    if let Some(v) = w.content_type {
                        m.content_type = Some(v).filter(|v| !v.is_empty());
                    }
                    if let Some(v) = w.retry_after_secs {
                        m.retry_after_secs = Some(v).filter(|v| *v > 0);
                    }
                    if let Some(v) = w.allow_ips {
                        m.allow_ips = v;
                    }
                    Ok(())
                })
                .await
            }
            ("POST", ["reload"]) => {
                let r = self.shared.reload_from_file().await;
                audit(
                    ip,
                    "reload",
                    "",
                    r.is_ok(),
                    &r.as_ref().err().map(|e| e.to_string()).unwrap_or_default(),
                );
                match r {
                    Ok(rt) => {
                        json_response(200, json!({ "reloaded": true, "counts": summary(&rt) }))
                    }
                    Err(e) => apply_error(e),
                }
            }

            ("GET", ["openapi"]) => self.openapi_list(&rt),
            ("GET", ["openapi", name]) => self.openapi_get(&rt, name),
            ("POST", ["openapi", "preview"]) => self.openapi_preview(&rt, &req.body),
            ("PUT", ["openapi", name]) => self.openapi_put(ip, &rt, name, &req.body).await,
            ("DELETE", ["openapi", name]) => self.openapi_delete(ip, name).await,

            ("PUT", ["routes", name]) => {
                let route: RouteConfig = match parse(&req.body) {
                    Ok(r) => r,
                    Err(e) => return e,
                };
                if route.name != *name {
                    return error_response(
                        400,
                        "name_mismatch",
                        "name in the body must match the URL",
                    );
                }
                let name = name.to_string();
                self.change(ip, "put_route", &name, move |c| {
                    let mut route = route;
                    let old = c.routes.iter().find(|r| r.name == route.name);
                    keep_value_file(&mut route, old);
                    match c.routes.iter_mut().find(|r| r.name == route.name) {
                        Some(r) => *r = route,
                        None => c.routes.push(route),
                    }
                    Ok(())
                })
                .await
            }
            ("DELETE", ["routes", name]) => {
                let name = name.to_string();
                self.change(ip, "delete_route", &name.clone(), move |c| {
                    let before = c.routes.len();
                    c.routes.retain(|r| r.name != name);
                    if c.routes.len() == before {
                        return Err(ApplyError::Invalid(format!("no route named '{name}'")));
                    }
                    // Keys scoped to this route lose the scope entry. A key
                    // scoped to this route alone is refused: an empty list
                    // would let it call every `api_key` route.
                    for k in &mut c.api_keys {
                        if k.routes.iter().any(|r| r == &name) {
                            k.routes.retain(|r| r != &name);
                            if k.routes.is_empty() {
                                return Err(ApplyError::Invalid(format!(
                                    "key '{}' may call only route '{name}'; \
                                     change or delete the key first",
                                    k.name
                                )));
                            }
                        }
                    }
                    Ok(())
                })
                .await
            }

            ("PUT", ["upstreams", name]) => {
                let up: UpstreamConfig = match parse(&req.body) {
                    Ok(u) => u,
                    Err(e) => return e,
                };
                if up.name != *name {
                    return error_response(
                        400,
                        "name_mismatch",
                        "name in the body must match the URL",
                    );
                }
                let name = name.to_string();
                self.change(ip, "put_upstream", &name, move |c| {
                    match c.upstreams.iter_mut().find(|u| u.name == up.name) {
                        Some(u) => *u = up,
                        None => c.upstreams.push(up),
                    }
                    Ok(())
                })
                .await
            }
            ("PUT", ["projects", name]) => {
                let project: crate::config::ProjectConfig = match parse(&req.body) {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                if project.name != *name {
                    return error_response(
                        400,
                        "name_mismatch",
                        "name in the body must match the URL",
                    );
                }
                let name = name.to_string();
                self.change(ip, "put_project", &name, move |c| {
                    match c.projects.iter_mut().find(|p| p.name == project.name) {
                        Some(p) => {
                            // The Projects tab sends no policy: keep the one set
                            // on the Policies tab.
                            let policy = project.policy.clone().or(p.policy.take());
                            *p = project;
                            p.policy = policy;
                        }
                        None => c.projects.push(project),
                    }
                    Ok(())
                })
                .await
            }
            ("DELETE", ["projects", name]) => {
                let name = name.to_string();
                self.change(ip, "delete_project", &name.clone(), move |c| {
                    let routes: Vec<&str> = c
                        .routes
                        .iter()
                        .filter(|r| r.project == name)
                        .map(|r| r.name.as_str())
                        .collect();
                    if !routes.is_empty() {
                        return Err(ApplyError::Invalid(format!(
                            "project '{name}' still has routes: {}. Move or delete them first",
                            routes.join(", ")
                        )));
                    }
                    let before = c.projects.len();
                    c.projects.retain(|p| p.name != name);
                    // Roles on the project go with it.
                    if let Some(a) = c.admin.as_mut() {
                        for u in &mut a.users {
                            u.projects.remove(&name);
                        }
                        a.users
                            .retain(|u| u.role.is_some() || !u.projects.is_empty());
                    }
                    if c.projects.len() == before {
                        return Err(ApplyError::Invalid(format!("no project named '{name}'")));
                    }
                    Ok(())
                })
                .await
            }
            ("GET", ["policies"]) => json_response(200, policies_view(&rt)),
            ("PUT", ["policies", "global"]) => {
                let policy: crate::policy::PolicyConfig = match parse(&req.body) {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                self.change(ip, "put_global_policy", "global", move |c| {
                    c.policy = (policy != Default::default()).then_some(policy);
                    Ok(())
                })
                .await
            }
            ("PUT", ["policies", "projects", name]) => {
                let policy: crate::policy::PolicyConfig = match parse(&req.body) {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                let name = name.to_string();
                self.change(ip, "put_project_policy", &name.clone(), move |c| {
                    let Some(p) = c.projects.iter_mut().find(|p| p.name == name) else {
                        return Err(ApplyError::Invalid(format!("no project named '{name}'")));
                    };
                    p.policy = (policy != Default::default()).then_some(policy);
                    Ok(())
                })
                .await
            }
            ("PUT", ["policies", "templates", name]) => {
                let t: crate::policy::PolicyTemplate = match parse(&req.body) {
                    Ok(t) => t,
                    Err(e) => return e,
                };
                if t.name != *name {
                    return error_response(
                        400,
                        "name_mismatch",
                        "name in the body must match the URL",
                    );
                }
                let name = name.to_string();
                self.change(ip, "put_policy_template", &name, move |c| {
                    match c.policy_templates.iter_mut().find(|x| x.name == t.name) {
                        Some(x) => *x = t,
                        None => c.policy_templates.push(t),
                    }
                    Ok(())
                })
                .await
            }
            ("DELETE", ["policies", "templates", name]) => {
                let name = name.to_string();
                self.change(ip, "delete_policy_template", &name.clone(), move |c| {
                    let uses = |p: &Option<crate::policy::PolicyConfig>| {
                        p.as_ref().and_then(|p| p.template.as_deref()) == Some(name.as_str())
                    };
                    let mut users: Vec<String> = c
                        .projects
                        .iter()
                        .filter(|p| uses(&p.policy))
                        .map(|p| format!("project '{}'", p.name))
                        .collect();
                    if uses(&c.policy) {
                        users.insert(0, "the global policy".into());
                    }
                    if !users.is_empty() {
                        return Err(ApplyError::Invalid(format!(
                            "template '{name}' is used by {}",
                            users.join(", ")
                        )));
                    }
                    let before = c.policy_templates.len();
                    c.policy_templates.retain(|t| t.name != name);
                    if c.policy_templates.len() == before {
                        return Err(ApplyError::Invalid(format!(
                            "no policy template named '{name}'"
                        )));
                    }
                    Ok(())
                })
                .await
            }
            ("DELETE", ["upstreams", name]) => {
                let name = name.to_string();
                self.change(ip, "delete_upstream", &name.clone(), move |c| {
                    if let Some(r) = c.routes.iter().find(|r| r.upstream == name) {
                        return Err(ApplyError::Invalid(format!(
                            "route '{}' still uses upstream '{name}'",
                            r.name
                        )));
                    }
                    let before = c.upstreams.len();
                    c.upstreams.retain(|u| u.name != name);
                    if c.upstreams.len() == before {
                        return Err(ApplyError::Invalid(format!("no upstream named '{name}'")));
                    }
                    Ok(())
                })
                .await
            }

            ("GET", ["alerts"]) => {
                json_response(200, self.shared.alerts.view(rt.cfg.alerts.as_ref()))
            }
            ("POST", ["alerts", "test"]) => self.test_alert(ip, &rt).await,
            ("GET", ["attacks"]) => {
                let alerts = rt.cfg.alerts.as_ref();
                let settings = rt.policy.global.detector_config(&rt.cfg);
                json_response(
                    200,
                    self.shared.attacks.view(
                        Some(&settings),
                        rt.attacks_anywhere(),
                        alerts.is_some_and(|a| a.email.is_some()),
                    ),
                )
            }
            ("PUT", ["attacks"]) => {
                let settings: crate::config::AttacksConfig = match parse(&req.body) {
                    Ok(r) => r,
                    Err(e) => return e,
                };
                if let Err(e) = crate::config::validate_attacks(&settings) {
                    return error_response(400, "invalid", &e.0);
                }
                self.change(ip, "put_attack_detection", "attacks", move |c| {
                    c.alerts.get_or_insert_with(AlertsConfig::default).attacks =
                        Some(crate::config::AttackEmailConfig::pacing_of(&settings));
                    let a = &mut c.policy.get_or_insert_with(Default::default).attacks;
                    a.enabled = Some(true);
                    a.signatures = Some(settings.signatures);
                    a.brute_force = Some(settings.brute_force);
                    a.scan = Some(settings.scan);
                    a.flood = Some(settings.flood);
                    a.window_secs = Some(settings.window_secs);
                    a.ignore_ips = settings.ignore_ips;
                    Ok(())
                })
                .await
            }
            ("POST", ["attacks", "blocks"]) => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct NewBlock {
                    ip: String,
                    #[serde(default = "an_hour")]
                    minutes: u64,
                    #[serde(default)]
                    reason: String,
                }
                fn an_hour() -> u64 {
                    60
                }
                let b: NewBlock = match parse(&req.body) {
                    Ok(b) => b,
                    Err(e) => return e,
                };
                let Ok(addr) = b.ip.trim().parse::<std::net::IpAddr>() else {
                    return error_response(400, "invalid_ip", "ip must be an IPv4 or IPv6 address");
                };
                if !(1..=30 * 24 * 60).contains(&b.minutes) {
                    return error_response(400, "invalid_minutes", "minutes must be 1 to 43200");
                }
                let reason = if b.reason.trim().is_empty() {
                    "blocked from the dashboard".to_string()
                } else {
                    b.reason
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(200)
                        .collect()
                };
                let until = self.shared.attacks.block(
                    addr,
                    access_log::now_ms(),
                    b.minutes,
                    None,
                    reason,
                    None,
                );
                audit(ip, "block_ip", &addr.to_string(), true, "");
                json_response(
                    200,
                    json!({ "ip": addr, "until": access_log::format_unix_millis(until as i64) }),
                )
            }
            ("DELETE", ["attacks", "blocks", addr]) => {
                let Ok(addr) = addr.parse::<std::net::IpAddr>() else {
                    return error_response(400, "invalid_ip", "not an IPv4 or IPv6 address");
                };
                let ok = self.shared.attacks.unblock(addr);
                audit(ip, "unblock_ip", &addr.to_string(), ok, "");
                if ok {
                    json_response(200, json!({ "ip": addr, "unblocked": true }))
                } else {
                    error_response(404, "not_blocked", "this address is not blocked")
                }
            }
            ("DELETE", ["attacks"]) => {
                self.change(ip, "delete_attack_detection", "attacks", move |c| {
                    c.policy
                        .get_or_insert_with(Default::default)
                        .attacks
                        .enabled = Some(false);
                    for p in &mut c.projects {
                        if let Some(pp) = p.policy.as_mut() {
                            pp.attacks.enabled = None;
                        }
                    }
                    Ok(())
                })
                .await
            }
            ("GET", ["cache"]) => {
                let (entries, bytes) = self.shared.cache.size();
                let cached: Vec<&str> = rt
                    .cfg
                    .routes
                    .iter()
                    .filter(|r| r.cache.is_some())
                    .map(|r| r.name.as_str())
                    .collect();
                json_response(
                    200,
                    json!({
                        "max_bytes": rt.cfg.cache.as_ref()
                            .map_or(crate::cache::DEFAULT_MAX_BYTES, |c| c.max_bytes),
                        "entries": entries,
                        "bytes": bytes,
                        "cached_routes": cached,
                        // Copied to and from the site's other gateways.
                        "shared": self.shared.cluster().is_some()
                            && rt.cfg.cache.as_ref().is_none_or(|c| c.fleet),
                        "routes": self.shared.cache.view(),
                    }),
                )
            }
            ("POST", ["cache", "purge"]) => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Purge {
                    #[serde(default)]
                    route: Option<String>,
                    #[serde(default)]
                    path_prefix: Option<String>,
                }
                let p: Purge = if req.body.iter().all(u8::is_ascii_whitespace) {
                    Purge {
                        route: None,
                        path_prefix: None,
                    }
                } else {
                    match parse(&req.body) {
                        Ok(p) => p,
                        Err(e) => return e,
                    }
                };
                let route = p.route.filter(|r| !r.is_empty());
                let prefix = p.path_prefix.filter(|p| !p.is_empty());
                if prefix.is_some() && route.is_none() {
                    return error_response(
                        400,
                        "bad_request",
                        "path_prefix needs a route: it is the path the client sent to that route",
                    );
                }
                if let Some(r) = &route
                    && !rt.cfg.routes.iter().any(|x| x.name == *r)
                {
                    return error_response(404, "not_found", format!("no route '{r}'"));
                }
                let n = self.shared.cache.purge(route.as_deref(), prefix.as_deref());
                let target = match (&route, &prefix) {
                    (Some(r), Some(p)) => format!("{r} {p}"),
                    (Some(r), None) => r.clone(),
                    _ => "all routes".to_string(),
                };
                audit(ip, "purge_cache", &target, true, &format!("{n} answers"));
                json_response(200, json!({ "purged": n }))
            }
            ("GET", ["slos"]) => json_response(200, self.shared.slo.view(&rt.cfg)),
            ("PUT", ["slos", "targets", name]) => {
                let target: crate::config::SloTarget = match parse(&req.body) {
                    Ok(t) => t,
                    Err(e) => return e,
                };
                if target.name != *name {
                    return error_response(
                        400,
                        "name_mismatch",
                        "name in the body must match the URL",
                    );
                }
                self.change(ip, "put_slo_target", name, move |c| {
                    let slo = c.slo.get_or_insert_with(Default::default);
                    match slo.targets.iter_mut().find(|t| t.name == target.name) {
                        Some(t) => *t = target,
                        None => slo.targets.push(target),
                    }
                    Ok(())
                })
                .await
            }
            ("DELETE", ["slos", "targets", name]) => {
                let name = name.to_string();
                self.change(ip, "delete_slo_target", &name.clone(), move |c| {
                    let targets = c.slo.as_mut().map(|s| &mut s.targets);
                    if let Some(targets) = targets {
                        let before = targets.len();
                        targets.retain(|t| t.name != name);
                        if targets.len() < before {
                            return Ok(());
                        }
                    }
                    Err(ApplyError::Invalid(format!(
                        "no reliability target named '{name}'"
                    )))
                })
                .await
            }
            ("PUT", ["alerts", "rules", name]) => {
                let rule: AlertRule = match parse(&req.body) {
                    Ok(r) => r,
                    Err(e) => return e,
                };
                if rule.name != *name {
                    return error_response(
                        400,
                        "name_mismatch",
                        "name in the body must match the URL",
                    );
                }
                self.change(ip, "put_alert_rule", name, move |c| {
                    let alerts = c.alerts.get_or_insert_with(AlertsConfig::default);
                    match alerts.rules.iter_mut().find(|r| r.name == rule.name) {
                        Some(r) => *r = rule,
                        None => alerts.rules.push(rule),
                    }
                    Ok(())
                })
                .await
            }
            ("DELETE", ["alerts", "rules", name]) => {
                let name = name.to_string();
                self.change(ip, "delete_alert_rule", &name.clone(), move |c| {
                    let rules = c.alerts.as_mut().map(|a| &mut a.rules);
                    let before = rules.as_ref().map_or(0, |r| r.len());
                    if let Some(rules) = rules {
                        rules.retain(|r| r.name != name);
                        if rules.len() < before {
                            return Ok(());
                        }
                    }
                    Err(ApplyError::Invalid(format!("no alert rule named '{name}'")))
                })
                .await
            }

            ("GET", ["invites"]) => json_response(200, crate::portal::list_invites(&rt.cfg)),
            ("POST", ["invites"]) => {
                if rt.cfg.portal.is_none() {
                    return error_response(
                        409,
                        "no_portal",
                        "add a [portal] section to the config to use invites",
                    );
                }
                let new: crate::portal::NewInvite = match parse(&req.body) {
                    Ok(n) => n,
                    Err(e) => return e,
                };
                let made = match crate::portal::make_invite(new) {
                    Ok(m) => m,
                    Err(m) => return error_response(400, "invalid_invite", m),
                };
                let name = made.entry.name.clone();
                let shown = name.clone();
                let entry = made.entry;
                let resp = self
                    .change(ip, "create_invite", &name.clone(), move |c| {
                        if c.api_keys.iter().any(|k| k.name == name) {
                            return Err(ApplyError::Invalid(format!(
                                "a key named '{name}' already exists"
                            )));
                        }
                        let portal = c.portal.as_mut().ok_or_else(|| {
                            ApplyError::Invalid("the config has no [portal] section".into())
                        })?;
                        if portal.invites.iter().any(|i| i.name == name) {
                            return Err(ApplyError::Invalid(format!(
                                "an invite named '{name}' already exists"
                            )));
                        }
                        portal.invites.push(entry);
                        Ok(())
                    })
                    .await;
                if resp.status != 200 {
                    return resp;
                }
                let rt = self.shared.current();
                json_response(
                    200,
                    json!({
                        "name": shown,
                        "link": crate::portal::invite_link(&rt.cfg, &made.token),
                        "note": "This is the only time the link is shown. It works once.",
                    }),
                )
            }
            ("DELETE", ["invites", name]) => {
                let name = name.to_string();
                self.change(ip, "delete_invite", &name.clone(), move |c| {
                    let invites = c.portal.as_mut().map(|p| &mut p.invites);
                    let Some(invites) = invites else {
                        return Err(ApplyError::Invalid(format!("no invite named '{name}'")));
                    };
                    let before = invites.len();
                    invites.retain(|i| i.name != name);
                    if invites.len() == before {
                        return Err(ApplyError::Invalid(format!("no invite named '{name}'")));
                    }
                    Ok(())
                })
                .await
            }

            ("POST", ["keys"]) => {
                let new: NewKey = match parse(&req.body) {
                    Ok(k) => k,
                    Err(e) => return e,
                };
                if !valid_name(&new.name) {
                    return error_response(
                        400,
                        "invalid_name",
                        "names may use only letters, digits, - _ .",
                    );
                }
                let key = match generate_key() {
                    Ok(k) => k,
                    Err(e) => return e,
                };
                let entry = ApiKeyConfig {
                    name: new.name.clone(),
                    key_sha256: auth::hash_key_hex(&key),
                    rate_limit: new.rate_limit,
                    routes: new.routes,
                    groups: new.groups,
                };
                let name = new.name.clone();
                let resp = self
                    .change(ip, "create_key", &name.clone(), move |c| {
                        if c.api_keys.iter().any(|k| k.name == name) {
                            return Err(ApplyError::Invalid(format!(
                                "a key named '{name}' already exists"
                            )));
                        }
                        c.api_keys.push(entry);
                        Ok(())
                    })
                    .await;
                if resp.status != 200 {
                    return resp;
                }
                json_response(
                    200,
                    json!({
                        "name": new.name,
                        "key": key,
                        "note": "This is the only time the key is shown. Store it now.",
                    }),
                )
            }
            ("PUT", ["keys", name]) => {
                let upd: KeyUpdate = match parse(&req.body) {
                    Ok(k) => k,
                    Err(e) => return e,
                };
                let name = name.to_string();
                self.change(ip, "update_key", &name.clone(), move |c| {
                    let k = c
                        .api_keys
                        .iter_mut()
                        .find(|k| k.name == name)
                        .ok_or_else(|| ApplyError::Invalid(format!("no key named '{name}'")))?;
                    k.routes = upd.routes;
                    k.rate_limit = upd.rate_limit;
                    if let Some(g) = upd.groups {
                        k.groups = g;
                    }
                    Ok(())
                })
                .await
            }
            ("DELETE", ["keys", name]) => {
                let name = name.to_string();
                self.change(ip, "delete_key", &name.clone(), move |c| {
                    let before = c.api_keys.len();
                    c.api_keys.retain(|k| k.name != name);
                    if c.api_keys.len() == before {
                        return Err(ApplyError::Invalid(format!("no key named '{name}'")));
                    }
                    Ok(())
                })
                .await
            }

            _ => error_response(404, "not_found", "no such API endpoint"),
        }
    }

    /// Sends a test email with the running `[alerts.email]` settings and
    /// waits for the SMTP server's answer.
    async fn test_alert(&self, ip: &str, rt: &Runtime) -> AdminResponse {
        let Some(email) = rt.cfg.alerts.as_ref().and_then(|a| a.email.clone()) else {
            return error_response(
                409,
                "no_email",
                "add an [alerts.email] section to the config to send email",
            );
        };
        let now = access_log::now_ms();
        let mut event = crate::alerts::test_event(now);
        let gateway = crate::alerts::gateway_name(&rt.cfg.server.listen);
        let msg = crate::alerts::email_for(&email, &event, &gateway);
        let to = email.to.join(", ");
        let sent = crate::alerts::deliver(email, msg).await;
        audit(
            ip,
            "test_alert",
            &to,
            sent.is_ok(),
            sent.as_ref().err().map_or("", String::as_str),
        );
        event.delivery = match &sent {
            Ok(done) => done.clone(),
            Err(m) => format!("failed: {m}"),
        };
        self.shared.alerts.push(event);
        match sent {
            Ok(done) => json_response(200, json!({ "ok": true, "to": to, "delivery": done })),
            Err(m) => error_response(502, "email_failed", m),
        }
    }

    async fn change<F>(&self, ip: &str, action: &str, target: &str, f: F) -> AdminResponse
    where
        F: FnOnce(&mut Config) -> Result<(), ApplyError>,
    {
        let expected = ACTOR.try_with(|a| a.if_match.clone()).ok().flatten();
        let r = self
            .shared
            .apply(move |c| {
                if let Some(v) = expected
                    && v != config_version(c)
                {
                    return Err(ApplyError::Conflict(
                        "the config was changed since you loaded it, maybe by someone else; \
                         reload to see the changes, then make yours again"
                            .into(),
                    ));
                }
                f(c)
            })
            .await;
        audit(
            ip,
            action,
            target,
            r.is_ok(),
            &r.as_ref().err().map(|e| e.to_string()).unwrap_or_default(),
        );
        match r {
            Ok(rt) => json_response(
                200,
                json!({ "ok": true, "counts": summary(&rt), "version": config_version(&rt.cfg) }),
            ),
            Err(e) => apply_error(e),
        }
    }
}

/// Everything the Policies tab shows: each policy as written and with its
/// layers applied, the templates, and the kinds of attack a block can name.
fn policies_view(rt: &Runtime) -> serde_json::Value {
    let cfg = &rt.cfg;
    let routes_of = |name: &str| -> Vec<&str> {
        cfg.routes
            .iter()
            .filter(|r| r.project == name)
            .map(|r| r.name.as_str())
            .collect()
    };
    let projects: Vec<serde_json::Value> = cfg
        .projects
        .iter()
        .enumerate()
        .map(|(i, p)| {
            json!({
                "name": p.name,
                "description": p.description,
                "policy": p.policy.clone().unwrap_or_default(),
                "effective": rt.policy.for_project(Some(i)),
                "routes": routes_of(&p.name),
            })
        })
        .collect();
    let mut templates: Vec<serde_json::Value> = crate::policy::builtin_templates()
        .into_iter()
        .map(|t| json!({ "name": t.name, "description": t.description, "builtin": true, "policy": t.policy }))
        .collect();
    templates.extend(cfg.policy_templates.iter().map(
        |t| json!({ "name": t.name, "description": t.description, "builtin": false, "policy": t.policy }),
    ));
    let kinds: Vec<serde_json::Value> = crate::attacks::ALL
        .iter()
        .map(|a| json!({ "attack": a, "name": a.name(), "severity": a.severity() }))
        .collect();
    json!({
        "global": {
            "policy": cfg.policy.clone().unwrap_or_default(),
            "effective": rt.policy.global,
            "routes": routes_of(""),
        },
        "projects": projects,
        "templates": templates,
        "kinds": kinds,
    })
}

/// Reads the whole request body, or `None` if it is over `MAX_BODY` or
/// cannot be read.
async fn read_body(session: &mut ServerSession) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        match session.read_request_body().await {
            Ok(Some(chunk)) => {
                if body.len() + chunk.len() > MAX_BODY {
                    return None;
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => return Some(body),
            Err(_) => return None,
        }
    }
}

#[async_trait]
impl ServeHttp for AdminApp {
    async fn response(&self, session: &mut ServerSession) -> Response<Vec<u8>> {
        let header = session.req_header();
        let method = header.method.as_str().to_string();
        let path = if header.uri.path().starts_with("/auth/") {
            header
                .uri
                .path_and_query()
                .map_or("/", |p| p.as_str())
                .to_string()
        } else {
            header.uri.path().to_string()
        };
        let authorization = header
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let if_match = header
            .headers
            .get("if-match")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.trim().trim_matches('"').to_string());
        let client_ip = session
            .client_addr()
            .and_then(|a| a.as_inet())
            .map(|a| a.ip().to_string())
            .unwrap_or_default();

        let resp = if let Some(page) = static_file(&method, &path) {
            page
        } else if path.starts_with("/auth/") {
            self.auth_page(&method, &path, &client_ip).await
        } else {
            match self.gate(&path, authorization.as_deref(), &client_ip) {
                // Refused before the body is read; drop the connection rather
                // than leave an unread body on it.
                Err(refused) => {
                    session.set_keepalive(None);
                    refused
                }
                Ok(id) => match read_body(session).await {
                    Some(body) => {
                        self.api(
                            AdminRequest {
                                method,
                                path,
                                authorization,
                                if_match,
                                client_ip,
                                body,
                            },
                            id,
                        )
                        .await
                    }
                    None => {
                        session.set_keepalive(None);
                        error_response(
                            413,
                            "body_too_large",
                            "request body is over 1 MiB or unreadable",
                        )
                    }
                },
            }
        };

        let mut b = Response::builder()
            .status(resp.status)
            .header("content-type", resp.content_type)
            .header("content-length", resp.body.len().to_string())
            .header("cache-control", "no-store")
            .header("x-content-type-options", "nosniff")
            .header("x-frame-options", "DENY")
            .header("referrer-policy", "no-referrer");
        if resp.content_type.starts_with("text/html") {
            b = b.header("content-security-policy", CSP);
        }
        if let Some(to) = &resp.location {
            b = b.header("location", to.as_str());
        }
        b.body(resp.body)
            .unwrap_or_else(|_| Response::new(Vec::new()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Runtime;

    const TOKEN: &str = "admin-token-for-tests";

    fn app() -> AdminApp {
        let cfg = Config::from_toml(&format!(
            r#"
[server]
listen = "127.0.0.1:1"
[admin]
listen = "127.0.0.1:2"
token_sha256 = "{}"
[[upstream]]
name = "u"
targets = ["127.0.0.1:9"]
health_check_interval_secs = 0
[[route]]
name = "r"
path_prefix = "/r"
upstream = "u"
auth = "api_key"
[[api_key]]
name = "k"
key_sha256 = "{}"
"#,
            auth::hash_key_hex(TOKEN),
            auth::hash_key_hex("k")
        ))
        .unwrap();
        AdminApp::new(Arc::new(Shared::new(Runtime::build(cfg).unwrap(), None)))
    }

    fn req(method: &str, path: &str, body: &str, token: Option<&str>, ip: &str) -> AdminRequest {
        AdminRequest {
            method: method.into(),
            path: path.into(),
            authorization: token.map(|t| format!("Bearer {t}")),
            if_match: None,
            client_ip: ip.into(),
            body: body.as_bytes().to_vec(),
        }
    }

    fn body(r: &AdminResponse) -> Value {
        serde_json::from_slice(&r.body).unwrap()
    }

    #[tokio::test]
    async fn the_dashboard_sees_every_feature_and_no_secrets() {
        let cfg = Config::from_toml(&format!(
            r#"
[server]
listen = "127.0.0.1:1"
[admin]
listen = "127.0.0.1:2"
token_sha256 = "{}"
[metrics]
listen = "127.0.0.1:3"
[tracing]
endpoint = "http://127.0.0.1:4318/v1/traces"
headers = {{ "x-collector-key" = "collector-secret" }}
[rate_limit_store]
redis = "10.0.0.5:6379"
password_env = "SOME_REDIS_PASSWORD"
[[upstream]]
name = "u"
targets = ["127.0.0.1:9"]
health_check_interval_secs = 0
[[route]]
name = "chat"
path_prefix = "/chat"
upstream = "u"
[llm]
[[llm.route]]
route = "chat"
tokens_per_minute = 1000
redact = ["email"]
[[llm.route.provider]]
upstream = "u"
key_env = "SURELY_NOT_SET_KEY"
"#,
            auth::hash_key_hex(TOKEN)
        ))
        .unwrap();
        let a = AdminApp::new(Arc::new(Shared::new(Runtime::build(cfg).unwrap(), None)));
        let page = a.handle(req("GET", "/pages.js", "", None, "1.1.1.1")).await;
        assert_eq!(page.status, 200);
        assert!(page.content_type.starts_with("text/javascript"));
        let r = a
            .handle(req("GET", "/api/config", "", Some(TOKEN), "1.1.1.1"))
            .await;
        let text = String::from_utf8_lossy(&r.body).to_string();
        let c = body(&r);
        assert_eq!(c["llm"]["routes"][0]["redact"][0], "email");
        assert_eq!(c["llm"]["routes"][0]["providers"][0]["key_set"], false);
        assert_eq!(c["rate_limit_store"]["redis"], "10.0.0.5:6379");
        assert_eq!(c["rate_limit_store"]["password"], true);
        assert_eq!(c["metrics"]["listen"], "127.0.0.1:3");
        assert_eq!(c["tracing"]["sample_ratio"], 1.0);
        assert!(!text.contains("collector-secret"), "{text}");
        assert!(!text.contains("SOME_REDIS_PASSWORD"), "{text}");
        assert!(!text.contains(&auth::hash_key_hex(TOKEN)), "{text}");

        for path in [
            "/api/plugins",
            "/api/llm/usage",
            "/api/certificates",
            "/api/errors",
            "/api/errors/0",
        ] {
            let r = a.handle(req("GET", path, "", Some(TOKEN), "1.1.1.1")).await;
            assert_eq!(r.status, 200, "{path}");
            let r = a.handle(req("GET", path, "", None, "9.9.9.9")).await;
            assert_eq!(r.status, 401, "{path} without a token");
        }
        let bad = a
            .handle(req("GET", "/api/errors/soon", "", Some(TOKEN), "1.1.1.1"))
            .await;
        assert_eq!(bad.status, 400);
        let p = body(
            &a.handle(req("GET", "/api/plugins", "", Some(TOKEN), "1.1.1.1"))
                .await,
        );
        assert_eq!(p["timeouts"], 0);
        assert!(p["plugins"].as_array().unwrap().is_empty());
        let u = body(
            &a.handle(req("GET", "/api/llm/usage", "", Some(TOKEN), "1.1.1.1"))
                .await,
        );
        assert!(u.as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn dashboard_is_public_api_is_not() {
        let a = app();
        assert_eq!(
            a.handle(req("GET", "/", "", None, "1.1.1.1")).await.status,
            200
        );
        assert_eq!(
            a.handle(req("GET", "/api/config", "", None, "1.1.1.1"))
                .await
                .status,
            401
        );
        assert_eq!(
            a.handle(req("GET", "/api/config", "", Some("nope"), "1.1.1.1"))
                .await
                .status,
            401
        );
        let ok = a
            .handle(req("GET", "/api/config", "", Some(TOKEN), "1.1.1.1"))
            .await;
        assert_eq!(ok.status, 200);
        assert!(
            !String::from_utf8_lossy(&ok.body).contains("key_sha256"),
            "hashes must not be served"
        );
    }

    #[tokio::test]
    async fn failed_logins_are_throttled_per_ip() {
        let a = app();
        for _ in 0..10 {
            assert_eq!(
                a.handle(req("GET", "/api/stats", "", Some("bad"), "2.2.2.2"))
                    .await
                    .status,
                401
            );
        }
        // Even the right token waits once the IP is over its limit.
        assert_eq!(
            a.handle(req("GET", "/api/stats", "", Some(TOKEN), "2.2.2.2"))
                .await
                .status,
            429
        );
        assert_eq!(
            a.handle(req("GET", "/api/stats", "", Some(TOKEN), "3.3.3.3"))
                .await
                .status,
            200
        );
    }

    #[tokio::test]
    async fn create_use_and_delete_a_key() {
        let a = app();
        let r = a
            .handle(req(
                "POST",
                "/api/keys",
                r#"{"name":"m","routes":["r"]}"#,
                Some(TOKEN),
                "1.1.1.1",
            ))
            .await;
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
        let key = body(&r)["key"].as_str().unwrap().to_string();
        assert!(key.starts_with("dwp_") && key.len() == 68);
        let rt = a.shared.current();
        assert_eq!(rt.keys.authenticate(&key).unwrap().name, "m");

        let dup = a
            .handle(req(
                "POST",
                "/api/keys",
                r#"{"name":"m"}"#,
                Some(TOKEN),
                "1.1.1.1",
            ))
            .await;
        assert_eq!(dup.status, 400);

        let d = a
            .handle(req("DELETE", "/api/keys/m", "", Some(TOKEN), "1.1.1.1"))
            .await;
        assert_eq!(d.status, 200);
        assert!(a.shared.current().keys.authenticate(&key).is_none());
    }

    #[tokio::test]
    async fn projects_crud_and_routes_in_them() {
        let a = app();
        let put = |path: &str, body: &str| req("PUT", path, body, Some(TOKEN), "1.1.1.1");
        let p = r#"{"name":"billing","description":"Invoices and payments"}"#;
        assert_eq!(a.handle(put("/api/projects/billing", p)).await.status, 200);
        let c = body(
            &a.handle(req("GET", "/api/config", "", Some(TOKEN), "1.1.1.1"))
                .await,
        );
        assert_eq!(c["projects"][0]["description"], "Invoices and payments");

        // A route can join a project that exists, and only one that exists.
        let route = r#"{"name":"inv","path_prefix":"/inv","upstream":"u","project":"billing"}"#;
        assert_eq!(a.handle(put("/api/routes/inv", route)).await.status, 200);
        let stray = r#"{"name":"x","path_prefix":"/x","upstream":"u","project":"nope"}"#;
        assert_eq!(a.handle(put("/api/routes/x", stray)).await.status, 400);
        let c = body(
            &a.handle(req("GET", "/api/config", "", Some(TOKEN), "1.1.1.1"))
                .await,
        );
        let inv = c["routes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == "inv")
            .unwrap();
        assert_eq!(inv["project"], "billing");

        // A project with routes can't be deleted until they move out.
        let del = || {
            req(
                "DELETE",
                "/api/projects/billing",
                "",
                Some(TOKEN),
                "1.1.1.1",
            )
        };
        let r = a.handle(del()).await;
        assert_eq!(r.status, 400);
        assert!(
            body(&r)["message"]
                .as_str()
                .unwrap()
                .contains("still has routes: inv")
        );
        let moved = r#"{"name":"inv","path_prefix":"/inv","upstream":"u"}"#;
        assert_eq!(a.handle(put("/api/routes/inv", moved)).await.status, 200);
        assert_eq!(a.handle(del()).await.status, 200);
        assert!(a.shared.current().cfg.projects.is_empty());

        // The name in the body must match the URL.
        let r = a.handle(put("/api/projects/a", r#"{"name":"b"}"#)).await;
        assert_eq!(r.status, 400);
    }

    #[tokio::test]
    async fn policies_and_templates() {
        let a = app();
        let call = |m: &str, path: &str, body: &str| req(m, path, body, Some(TOKEN), "1.1.1.1");
        let ok = |r: &AdminResponse| assert_eq!(r.status, 200, "{:?}", body(r));
        ok(&a
            .handle(call(
                "PUT",
                "/api/projects/billing",
                r#"{"name":"billing"}"#,
            ))
            .await);
        let route = r#"{"name":"inv","path_prefix":"/inv","upstream":"u","project":"billing"}"#;
        ok(&a.handle(call("PUT", "/api/routes/inv", route)).await);

        // Global from a built-in template, the project from one of ours.
        ok(&a
            .handle(call(
                "PUT",
                "/api/policies/global",
                r#"{"template":"standard","deny_ips":["192.0.2.1"]}"#,
            ))
            .await);
        let t = r#"{"name":"tight","description":"d","policy":{"rate_limit":{"requests_per_second":2,"burst":4},"attacks":{"block":["sql_injection"]}}}"#;
        ok(&a
            .handle(call("PUT", "/api/policies/templates/tight", t))
            .await);
        ok(&a
            .handle(call(
                "PUT",
                "/api/policies/projects/billing",
                r#"{"template":"tight","deny_ips":["192.0.2.2"]}"#,
            ))
            .await);
        let v = body(&a.handle(call("GET", "/api/policies", "")).await);
        assert_eq!(v["global"]["effective"]["attacks"]["block"], "high");
        let e = &v["projects"][0]["effective"];
        assert_eq!(e["rate_limit"]["burst"], 4);
        assert_eq!(e["attacks"]["block"][0], "sql_injection");
        assert_eq!(e["deny_ips"], json!(["192.0.2.1", "192.0.2.2"]));
        assert_eq!(e["sources"]["rate_limit"]["from"], "project_template");
        assert_eq!(v["templates"].as_array().unwrap().len(), 5);
        assert_eq!(v["projects"][0]["routes"][0], "inv");
        // The route runs with it.
        let rt = a.shared.current();
        assert_eq!(rt.route_limits.last().unwrap().unwrap().burst, 4);

        // Saving the project's description keeps its policy.
        ok(&a
            .handle(call(
                "PUT",
                "/api/projects/billing",
                r#"{"name":"billing","description":"x"}"#,
            ))
            .await);
        assert!(a.shared.current().cfg.projects[0].policy.is_some());

        // A template in use can't go; a bad policy is refused.
        let r = a
            .handle(call("DELETE", "/api/policies/templates/tight", ""))
            .await;
        assert_eq!(r.status, 400);
        assert!(
            body(&r)["message"]
                .as_str()
                .unwrap()
                .contains("project 'billing'")
        );
        let r = a
            .handle(call(
                "PUT",
                "/api/policies/projects/billing",
                r#"{"template":"nope"}"#,
            ))
            .await;
        assert_eq!(r.status, 400);
        let r = a
            .handle(call(
                "PUT",
                "/api/policies/projects/billing",
                r#"{"attacks":{"ignore_ips":["10.0.0.1"]}}"#,
            ))
            .await;
        assert_eq!(r.status, 400);
        // Clearing the project's policy frees the template.
        ok(&a
            .handle(call("PUT", "/api/policies/projects/billing", "{}"))
            .await);
        ok(&a
            .handle(call("DELETE", "/api/policies/templates/tight", ""))
            .await);
        assert!(a.shared.current().cfg.projects[0].policy.is_none());
    }

    #[tokio::test]
    async fn changes_on_an_old_config_are_refused() {
        let a = app();
        let v0 = body(
            &a.handle(req("GET", "/api/config", "", Some(TOKEN), "1.1.1.1"))
                .await,
        )["version"]
            .as_str()
            .unwrap()
            .to_string();
        let put = |name: &str, version: Option<&str>| {
            let mut r = req(
                "PUT",
                &format!("/api/upstreams/{name}"),
                &format!(
                    r#"{{"name":"{name}","targets":["127.0.0.1:10"],"health_check_interval_secs":0}}"#
                ),
                Some(TOKEN),
                "1.1.1.1",
            );
            r.if_match = version.map(str::to_string);
            r
        };
        // Saved on the version read: fine, and a new version comes back.
        let r = a.handle(put("a", Some(&v0))).await;
        assert_eq!(r.status, 200);
        let v1 = body(&r)["version"].as_str().unwrap().to_string();
        assert_ne!(v0, v1);
        // Someone else's tab still has v0: refused, nothing changes.
        let r = a.handle(put("b", Some(&v0))).await;
        assert_eq!(r.status, 412, "{}", String::from_utf8_lossy(&r.body));
        assert!(a.shared.current().cfg.upstream("b").is_none());
        assert_eq!(a.handle(put("b", Some(&v1))).await.status, 200);
        // Scripts that send no If-Match work as before.
        assert_eq!(a.handle(put("c", None)).await.status, 200);
    }

    #[tokio::test]
    async fn routes_and_upstreams_crud() {
        let a = app();
        let up = r#"{"name":"v","targets":["127.0.0.1:10"],"health_check_interval_secs":0}"#;
        assert_eq!(
            a.handle(req("PUT", "/api/upstreams/v", up, Some(TOKEN), "1.1.1.1"))
                .await
                .status,
            200
        );
        let route = r#"{"name":"s","path_prefix":"/s","upstream":"v"}"#;
        assert_eq!(
            a.handle(req("PUT", "/api/routes/s", route, Some(TOKEN), "1.1.1.1"))
                .await
                .status,
            200
        );
        assert_eq!(a.shared.current().cfg.routes.len(), 2);

        // An upstream in use can't be deleted.
        let r = a
            .handle(req(
                "DELETE",
                "/api/upstreams/v",
                "",
                Some(TOKEN),
                "1.1.1.1",
            ))
            .await;
        assert_eq!(r.status, 400);
        assert!(body(&r)["message"].as_str().unwrap().contains("still uses"));

        // A route to an unknown upstream is refused and changes nothing.
        let bad = r#"{"name":"t","path_prefix":"/t","upstream":"nope"}"#;
        assert_eq!(
            a.handle(req("PUT", "/api/routes/t", bad, Some(TOKEN), "1.1.1.1"))
                .await
                .status,
            400
        );
        assert_eq!(a.shared.current().cfg.routes.len(), 2);

        // Body and query transforms go in and come back like the other
        // route settings; bad ones are refused and change nothing.
        let tx = r#"{"name":"tx","path_prefix":"/tx","upstream":"v",
            "request_transform":{"query":{"set":{"a":"1"}},"json":{"remove":["card.cvv"]}},
            "response_transform":{"max_bytes":100,"json":{"rename":{"id":"order_id"},"set":{"n":[1,{"k":true}]}}}}"#;
        assert_eq!(
            a.handle(req("PUT", "/api/routes/tx", tx, Some(TOKEN), "1.1.1.1"))
                .await
                .status,
            200
        );
        let c = body(
            &a.handle(req("GET", "/api/config", "", Some(TOKEN), "1.1.1.1"))
                .await,
        );
        let got = c["routes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == "tx")
            .cloned()
            .unwrap();
        assert_eq!(got["request_transform"]["json"]["remove"][0], "card.cvv");
        assert_eq!(got["request_transform"]["query"]["set"]["a"], "1");
        assert_eq!(got["response_transform"]["max_bytes"], 100);
        assert_eq!(got["response_transform"]["json"]["set"]["n"][1]["k"], true);
        assert!(a.shared.current().transforms[2].is_some());
        let bad = r#"{"name":"tx","path_prefix":"/tx","upstream":"v","request_transform":{"json":{"remove":["a..b"]}}}"#;
        let r = a
            .handle(req("PUT", "/api/routes/tx", bad, Some(TOKEN), "1.1.1.1"))
            .await;
        assert_eq!(r.status, 400);
        assert!(body(&r)["message"].as_str().unwrap().contains("'a..b'"));
        assert_eq!(
            a.handle(req("DELETE", "/api/routes/tx", "", Some(TOKEN), "1.1.1.1"))
                .await
                .status,
            200
        );

        // Name in the URL and body must agree.
        assert_eq!(
            a.handle(req("PUT", "/api/routes/x", route, Some(TOKEN), "1.1.1.1"))
                .await
                .status,
            400
        );

        assert_eq!(
            a.handle(req("DELETE", "/api/routes/s", "", Some(TOKEN), "1.1.1.1"))
                .await
                .status,
            200
        );
        assert_eq!(
            a.handle(req(
                "DELETE",
                "/api/upstreams/v",
                "",
                Some(TOKEN),
                "1.1.1.1"
            ))
            .await
            .status,
            200
        );
    }

    fn scoped_app() -> AdminApp {
        let cfg = Config::from_toml(&format!(
            r#"
[server]
listen = "127.0.0.1:1"
[admin]
listen = "127.0.0.1:2"
token_sha256 = "{}"
[[upstream]]
name = "u"
targets = ["127.0.0.1:9"]
health_check_interval_secs = 0
[[route]]
name = "docs"
path_prefix = "/docs"
upstream = "u"
auth = "api_key"
[[route]]
name = "orders"
path_prefix = "/orders"
upstream = "u"
auth = "api_key"
[[route]]
name = "payments"
path_prefix = "/payments"
upstream = "u"
auth = "api_key"
[[api_key]]
name = "docs-only"
key_sha256 = "{}"
routes = ["docs"]
[[api_key]]
name = "docs-and-orders"
key_sha256 = "{}"
routes = ["docs", "orders"]
"#,
            auth::hash_key_hex(TOKEN),
            auth::hash_key_hex("a"),
            auth::hash_key_hex("b")
        ))
        .unwrap();
        AdminApp::new(Arc::new(Shared::new(Runtime::build(cfg).unwrap(), None)))
    }

    fn key_routes(a: &AdminApp, name: &str) -> Vec<String> {
        a.shared
            .current()
            .cfg
            .api_keys
            .iter()
            .find(|k| k.name == name)
            .unwrap()
            .routes
            .clone()
    }

    #[tokio::test]
    async fn deleting_a_route_never_widens_a_key() {
        let a = scoped_app();
        // `docs-only` would be left with no routes, which means all of them.
        let r = a
            .handle(req(
                "DELETE",
                "/api/routes/docs",
                "",
                Some(TOKEN),
                "1.1.1.1",
            ))
            .await;
        assert_eq!(r.status, 400);
        assert!(body(&r)["message"].as_str().unwrap().contains("docs-only"));
        assert_eq!(a.shared.current().cfg.routes.len(), 3, "nothing changed");
        assert_eq!(key_routes(&a, "docs-only"), ["docs"]);

        // Once that key is gone, the route can go; the other key keeps the
        // rest of its scope.
        let d = a
            .handle(req(
                "DELETE",
                "/api/keys/docs-only",
                "",
                Some(TOKEN),
                "1.1.1.1",
            ))
            .await;
        assert_eq!(d.status, 200);
        let r = a
            .handle(req(
                "DELETE",
                "/api/routes/docs",
                "",
                Some(TOKEN),
                "1.1.1.1",
            ))
            .await;
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
        assert_eq!(key_routes(&a, "docs-and-orders"), ["orders"]);
        let rt = a.shared.current();
        let k = rt.keys.authenticate("b").unwrap();
        assert!(!k.may_call("payments"));
    }

    #[tokio::test]
    async fn basic_routes_groups_and_users_without_their_hashes() {
        let hash = auth::hash_password_with("pw", b"0123456789abcdef", auth::MIN_ITERATIONS);
        let cfg = Config::from_toml(&format!(
            r#"
[server]
listen = "127.0.0.1:1"
[admin]
listen = "127.0.0.1:2"
token_sha256 = "{}"
[[upstream]]
name = "u"
targets = ["127.0.0.1:9"]
health_check_interval_secs = 0
[[route]]
name = "r"
path_prefix = "/r"
upstream = "u"
auth = "api_key"
[[api_key]]
name = "first"
key_sha256 = "{}"
[[basic_auth_user]]
name = "alice"
password_hash = "{hash}"
groups = ["staff"]
"#,
            auth::hash_key_hex(TOKEN),
            auth::hash_key_hex("first")
        ))
        .unwrap();
        let a = AdminApp::new(Arc::new(Shared::new(Runtime::build(cfg).unwrap(), None)));
        let call = |m: &'static str, p: &'static str, b: &'static str| {
            a.handle(req(m, p, b, Some(TOKEN), "1.1.1.1"))
        };
        // The route editor saves basic auth and group lists...
        let r = call(
            "PUT",
            "/api/routes/staff",
            r#"{"name":"staff","path_prefix":"/staff","upstream":"u","auth":"basic","realm":"Staff","allow_groups":["staff"],"deny_groups":["gone"]}"#,
        )
        .await;
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
        // ...and refuses what the config check refuses.
        let r = call(
            "PUT",
            "/api/routes/open",
            r#"{"name":"open","path_prefix":"/open","upstream":"u","allow_groups":["staff"]}"#,
        )
        .await;
        assert_eq!(r.status, 400, "{}", String::from_utf8_lossy(&r.body));
        // A key made with groups keeps them when updated without any.
        let r = call(
            "POST",
            "/api/keys",
            r#"{"name":"k","routes":["r"],"groups":["ops"]}"#,
        )
        .await;
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
        let r = call("PUT", "/api/keys/k", r#"{"routes":["r"]}"#).await;
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
        let r = call("GET", "/api/config", "").await;
        let text = String::from_utf8_lossy(&r.body).to_string();
        let c = body(&r);
        let route = c["routes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == "staff")
            .unwrap();
        assert_eq!(route["auth"], "basic");
        assert_eq!(route["realm"], "Staff");
        assert_eq!(route["allow_groups"], json!(["staff"]));
        assert_eq!(route["deny_groups"], json!(["gone"]));
        assert_eq!(c["api_keys"][1]["groups"], json!(["ops"]));
        assert_eq!(c["basic_auth_users"][0]["name"], "alice");
        assert_eq!(c["basic_auth_users"][0]["groups"], json!(["staff"]));
        assert!(!text.contains("pbkdf2"), "{text}");
        assert!(c["basic_auth_users"][0].get("password_hash").is_none());
    }

    #[tokio::test]
    async fn key_update_must_name_its_routes() {
        let a = scoped_app();
        let r = a
            .handle(req(
                "PUT",
                "/api/keys/docs-only",
                r#"{"rate_limit":{"requests_per_second":1,"burst":1}}"#,
                Some(TOKEN),
                "1.1.1.1",
            ))
            .await;
        assert_eq!(r.status, 400);
        assert_eq!(key_routes(&a, "docs-only"), ["docs"]);

        let r = a
            .handle(req(
                "PUT",
                "/api/keys/docs-only",
                r#"{"routes":["docs","orders"]}"#,
                Some(TOKEN),
                "1.1.1.1",
            ))
            .await;
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
        assert_eq!(key_routes(&a, "docs-only"), ["docs", "orders"]);
    }

    #[tokio::test]
    async fn reliability_targets_crud() {
        let a = app();
        let call = |m: &'static str, path: &'static str, b: &'static str| {
            a.handle(req(m, path, b, Some(TOKEN), "1.1.1.1"))
        };
        let v = body(&call("GET", "/api/slos", "").await);
        assert_eq!(v["enabled"], false);
        let t = r#"{"name":"r-fast","route":"r","objective":99.9,"latency_ms":300}"#;
        let r = call("PUT", "/api/slos/targets/r-fast", t).await;
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
        assert_eq!(call("PUT", "/api/slos/targets/other", t).await.status, 400);
        let bad = r#"{"name":"r-fast","route":"r","objective":100}"#;
        assert_eq!(
            call("PUT", "/api/slos/targets/r-fast", bad).await.status,
            400
        );
        let bad = r#"{"name":"r-fast","route":"nope","objective":99}"#;
        assert_eq!(
            call("PUT", "/api/slos/targets/r-fast", bad).await.status,
            400
        );
        let v = body(&call("GET", "/api/slos", "").await);
        assert_eq!(v["enabled"], true);
        assert_eq!(v["targets"][0]["name"], "r-fast");
        assert_eq!(v["targets"][0]["state"], "pending");
        assert_eq!(v["targets"][0]["window_days"], 30);
        assert_eq!(v["checks"].as_array().unwrap().len(), 3);
        let rt = a.shared.current();
        assert_eq!(
            rt.cfg.slo.as_ref().unwrap().targets[0].latency_ms,
            Some(300)
        );
        // The route can't go while a target covers it.
        assert_eq!(call("DELETE", "/api/routes/r", "").await.status, 400);
        assert_eq!(
            call("DELETE", "/api/slos/targets/r-fast", "").await.status,
            200
        );
        assert_eq!(
            call("DELETE", "/api/slos/targets/r-fast", "").await.status,
            400
        );
    }

    #[tokio::test]
    async fn alert_rules_crud() {
        let a = app();
        let call = |m: &'static str, path: &'static str, b: &'static str| {
            a.handle(req(m, path, b, Some(TOKEN), "1.1.1.1"))
        };
        let v = body(&call("GET", "/api/alerts", "").await);
        assert_eq!(v["enabled"], false);
        let rule = r#"{"name":"errs","metric":"error_rate","above":5}"#;
        assert_eq!(
            call("PUT", "/api/alerts/rules/errs", rule).await.status,
            200
        );
        assert_eq!(
            call("PUT", "/api/alerts/rules/other", rule).await.status,
            400
        );
        let bad = r#"{"name":"errs","metric":"error_rate","above":5,"route":"nope"}"#;
        assert_eq!(call("PUT", "/api/alerts/rules/errs", bad).await.status, 400);
        let v = body(&call("GET", "/api/alerts", "").await);
        assert_eq!(v["rules"][0]["name"], "errs");
        assert_eq!(v["rules"][0]["state"], "pending");
        assert_eq!(v["email"], Value::Null);
        assert_eq!(call("POST", "/api/alerts/test", "").await.status, 409);
        assert_eq!(
            call("DELETE", "/api/alerts/rules/errs", "").await.status,
            200
        );
        assert_eq!(
            call("DELETE", "/api/alerts/rules/errs", "").await.status,
            400
        );
        // No token, no answer.
        let r = a
            .handle(req("GET", "/api/alerts", "", None, "7.7.7.7"))
            .await;
        assert_eq!(r.status, 401);
    }

    #[tokio::test]
    async fn bad_json_and_unknown_endpoints() {
        let a = app();
        assert_eq!(
            a.handle(req("PUT", "/api/routes/r", "{", Some(TOKEN), "1.1.1.1"))
                .await
                .status,
            400
        );
        assert_eq!(
            a.handle(req("GET", "/api/nothing", "", Some(TOKEN), "1.1.1.1"))
                .await
                .status,
            404
        );
        assert_eq!(
            a.handle(req("GET", "/secret", "", None, "1.1.1.1"))
                .await
                .status,
            404
        );
        let r = a
            .handle(req("POST", "/api/reload", "", Some(TOKEN), "1.1.1.1"))
            .await;
        assert_eq!(r.status, 500, "no config file in this test");
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn shows_and_refreshes_secrets_without_their_values() {
        let _l = crate::secrets::tests::LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir =
            std::env::temp_dir().join(format!("dwarpal-admin-secrets-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sign");
        std::fs::write(&file, "first-signing-secret-0123456789abcdef").unwrap();
        let cfg = Config::from_toml(&format!(
            r#"
[server]
listen = "127.0.0.1:1"
[admin]
listen = "127.0.0.1:2"
token_sha256 = "{}"
[[upstream]]
name = "u"
targets = ["127.0.0.1:9"]
health_check_interval_secs = 0
sign_secret_file = "secret:SIGN"
[[route]]
name = "r"
path_prefix = "/"
upstream = "u"
[secrets]
refresh_secs = 0
[secrets.env]
SIGN = "file:{}"
"#,
            auth::hash_key_hex(TOKEN),
            file.display()
        ))
        .unwrap();
        let before = crate::secrets::load(cfg.secrets.as_ref()).unwrap();
        let shared = Arc::new(Shared::new(Runtime::build(cfg).unwrap(), None));
        assert_eq!(
            &**shared.current().signers["u"],
            b"first-signing-secret-0123456789abcdef"
        );
        let a = AdminApp::new(Arc::clone(&shared));
        let r = a
            .handle(req("GET", "/api/secrets", "", Some(TOKEN), "1.1.1.1"))
            .await;
        assert_eq!(r.status, 200);
        let v = body(&r);
        assert_eq!(v["secrets"][0]["name"], "SIGN");
        assert_eq!(v["secrets"][0]["kind"], "file");
        assert!(!v.to_string().contains("first-signing"), "{v}");

        std::fs::write(&file, "second-signing-secret-0123456789abcdef").unwrap();
        let r = a
            .handle(req(
                "POST",
                "/api/secrets/refresh",
                "",
                Some(TOKEN),
                "1.1.1.1",
            ))
            .await;
        assert_eq!(r.status, 200);
        let v = body(&r);
        assert_eq!(v["changed"], json!(["SIGN"]));
        assert!(!v.to_string().contains("second-signing"), "{v}");
        // The live config was built again with the new value.
        assert_eq!(
            &**shared.current().signers["u"],
            b"second-signing-secret-0123456789abcdef"
        );
        crate::secrets::restore(before);
        let _ = std::fs::remove_dir_all(&dir);
        let r = a
            .handle(req(
                "POST",
                "/api/secrets/refresh",
                "",
                Some(TOKEN),
                "1.1.1.1",
            ))
            .await;
        assert_eq!(r.status, 409);
    }
}
