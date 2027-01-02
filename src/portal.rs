// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Developer portal for API users, served on its own listener.
//!
//! Access is by invite only. An admin makes an invite through the admin API
//! (`POST /api/invites`) and sends its link. The invite token sits after `#`
//! in the link, so it never reaches a server log. Opening the link turns the
//! invite into an API key, shown once, in one config change: the invite is
//! removed and the key added, so an invite works once. After that the user
//! signs in with the key and sees the routes they may call, their docs,
//! their limits and their usage.
//!
//! Invites live in the config file as hashes, like keys, so they survive a
//! restart and need no database.

use crate::access_log;
use crate::auth;
use crate::config::{
    ApiKeyConfig, AuthMode, Config, InviteConfig, RateLimitConfig, RouteConfig, valid_name,
};
use crate::runtime::{ApplyError, Shared};
use async_trait::async_trait;
use http::Response;
use pingora::apps::http_app::ServeHttp;
use pingora::protocols::http::ServerSession;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;

const INDEX_HTML: &str = include_str!("portal/index.html");
const PORTAL_JS: &str = include_str!("portal/portal.js");
const PORTAL_CSS: &str = include_str!("portal/portal.css");

/// Largest request body the portal reads: an invite token and a little JSON.
const MAX_BODY: usize = 4 * 1024;

/// Failed sign-ins and invite uses allowed per client IP: a burst of 10,
/// then one every 6 seconds.
const LOGIN_LIMIT: RateLimitConfig = RateLimitConfig {
    requests_per_second: 1.0 / 6.0,
    burst: 10,
};

/// How long an invite lasts unless the admin says otherwise, and at most.
pub const DEFAULT_INVITE_HOURS: u64 = 72;
pub const MAX_INVITE_HOURS: u64 = 30 * 24;

/// Recent requests shown to a user.
const RECENT_SHOWN: usize = 20;

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
                   img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

pub struct PortalApp {
    shared: Arc<Shared>,
}

impl PortalApp {
    pub fn new(shared: Arc<Shared>) -> PortalApp {
        PortalApp { shared }
    }
}

/// A plain request, so the portal can be tested without a socket.
pub struct PortalRequest {
    pub method: String,
    pub path: String,
    pub authorization: Option<String>,
    pub client_ip: String,
    pub body: Vec<u8>,
}

pub struct PortalResponse {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

fn json_response(status: u16, v: Value) -> PortalResponse {
    PortalResponse {
        status,
        content_type: "application/json",
        body: v.to_string().into_bytes(),
    }
}

fn error_response(status: u16, error: &str, message: &str) -> PortalResponse {
    json_response(status, json!({ "error": error, "message": message }))
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn audit(client_ip: &str, action: &str, target: &str, ok: bool, detail: &str) {
    // Portal actions (redeeming an invite, rotating a key) go into the
    // same chained history as the dashboard's, with no signed-in user.
    let entry = json!({
        "ts": access_log::now_rfc3339(),
        "user": null,
        "client_ip": client_ip,
        "action": action,
        "target": target,
        "ok": ok,
        "detail": detail,
        "projects": [],
    });
    if let serde_json::Value::Object(m) = entry {
        crate::audit::record("portal_audit", m);
    }
}

/// What an admin asks for when making an invite.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewInvite {
    /// Name the new key gets.
    pub name: String,
    /// Routes the key may call; empty means every `api_key` route.
    #[serde(default)]
    pub routes: Vec<String>,
    #[serde(default)]
    pub rate_limit: Option<RateLimitConfig>,
    /// Hours until the invite stops working.
    #[serde(default)]
    pub expires_in_hours: Option<u64>,
}

/// A made invite: the config entry and the token, which is shown once.
pub struct MadeInvite {
    pub entry: InviteConfig,
    pub token: String,
}

/// Makes an invite for the admin API. The caller adds `entry` to the config.
pub fn make_invite(new: NewInvite) -> Result<MadeInvite, String> {
    if !valid_name(&new.name) {
        return Err("names may use only letters, digits, - _ .".into());
    }
    let hours = new.expires_in_hours.unwrap_or(DEFAULT_INVITE_HOURS);
    if hours == 0 || hours > MAX_INVITE_HOURS {
        return Err(format!(
            "expires_in_hours must be between 1 and {MAX_INVITE_HOURS}"
        ));
    }
    let token = auth::generate_key().map_err(|_| "no random source".to_string())?;
    Ok(MadeInvite {
        entry: InviteConfig {
            name: new.name,
            token_sha256: auth::hash_key_hex(&token),
            expires: now_secs() + hours * 3600,
            routes: new.routes,
            rate_limit: new.rate_limit,
        },
        token,
    })
}

/// The link an invite is opened with. The token goes after `#`, so browsers
/// never send it to a server and it stays out of access logs.
pub fn invite_link(cfg: &Config, token: &str) -> String {
    let base = cfg
        .portal
        .as_ref()
        .map(|p| p.public_url.trim_end_matches('/'))
        .unwrap_or("");
    format!("{base}/#invite={token}")
}

/// Open invites, without their hashes, for the admin API.
pub fn list_invites(cfg: &Config) -> Value {
    let now = now_secs();
    let invites = cfg.portal.as_ref().map_or(&[][..], |p| &p.invites[..]);
    json!(
        invites
            .iter()
            .map(|i| json!({
                "name": i.name,
                "routes": i.routes,
                "rate_limit": i.rate_limit,
                "expires": access_log::format_unix_millis((i.expires * 1000) as i64),
                "expired": i.expires <= now,
            }))
            .collect::<Vec<_>>()
    )
}

/// Index of the invite whose token hashes to `hash`, compared in constant
/// time against every invite.
fn find_invite(invites: &[InviteConfig], hash: &[u8; 32]) -> Option<usize> {
    let mut found = None;
    for (i, inv) in invites.iter().enumerate() {
        let Ok(want) = hex::decode(inv.token_sha256.to_ascii_lowercase()) else {
            continue;
        };
        if want.len() == 32 && bool::from(hash.ct_eq(want.as_slice())) {
            found = Some(i);
        }
    }
    found
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Redeem {
    invite: String,
}

/// Why redeeming an invite failed inside the config change.
const INVITE_GONE: &str = "this invite is not valid, has expired or was already used";

impl PortalApp {
    fn throttle_key(client_ip: &str) -> String {
        format!("portal-login|{client_ip}")
    }

    /// True while this IP may still try a key or an invite.
    fn may_try(&self, client_ip: &str) -> bool {
        self.shared
            .limiter
            .has_token(&Self::throttle_key(client_ip), &LOGIN_LIMIT)
    }

    fn failed(&self, client_ip: &str) {
        self.shared
            .limiter
            .check(&Self::throttle_key(client_ip), &LOGIN_LIMIT);
    }

    /// Serves one portal request. Public so tests can call it directly.
    pub async fn handle(&self, req: PortalRequest) -> PortalResponse {
        if let Some(page) = static_file(&req.method, &req.path) {
            return page;
        }
        if !self.may_try(&req.client_ip) {
            return error_response(
                429,
                "too_many_attempts",
                "too many failed attempts; wait and try again",
            );
        }
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/api/me") => self.me(&req),
            ("POST", "/api/redeem") => self.redeem(&req).await,
            _ => error_response(404, "not_found", "no such page"),
        }
    }

    /// The signed-in user's page data.
    fn me(&self, req: &PortalRequest) -> PortalResponse {
        let rt = self.shared.current();
        let presented = req
            .authorization
            .as_deref()
            .and_then(|h| h.strip_prefix("Bearer "))
            .map(str::trim)
            .unwrap_or("");
        let Some(consumer) = rt.keys.authenticate(presented) else {
            self.failed(&req.client_ip);
            return error_response(401, "unauthorized", "missing or invalid API key");
        };
        let cfg = &rt.cfg;
        let portal = cfg.portal.as_ref();
        let docs = |r: &RouteConfig| portal.and_then(|p| p.docs.get(&r.name)).cloned();
        let routes: Vec<Value> = cfg
            .routes
            .iter()
            .filter(|r| match r.auth {
                AuthMode::ApiKey => {
                    consumer.may_call(&r.name)
                        && crate::auth::group_refusal(
                            &consumer.groups,
                            &r.allow_groups,
                            &r.deny_groups,
                        )
                        .is_none()
                }
                // Open routes are listed only when the operator wrote docs
                // for them, so the portal shows no more of the gateway than
                // was meant for its users.
                AuthMode::None => docs(r).is_some(),
                // Portal users sign in with an API key, which these routes
                // do not take, so they are not listed.
                AuthMode::Jwt
                | AuthMode::Mtls
                | AuthMode::Basic
                | AuthMode::Ext
                | AuthMode::OAuth
                | AuthMode::Hmac => false,
            })
            .map(|r| {
                let limit = if r.auth == AuthMode::ApiKey {
                    consumer.rate_limit.or(r.rate_limit)
                } else {
                    r.rate_limit
                };
                json!({
                    "name": r.name,
                    "path_prefix": r.path_prefix,
                    "host": r.host,
                    "methods": r.methods,
                    "needs_key": r.auth == AuthMode::ApiKey,
                    "rate_limit": limit,
                    "docs": docs(r),
                })
            })
            .collect();
        let recent: Vec<Value> = self
            .shared
            .stats
            .recent_for(&consumer.name, RECENT_SHOWN)
            .into_iter()
            .map(|r| {
                json!({
                    "ts": access_log::format_unix_millis(r.ts_ms as i64),
                    "method": r.method,
                    "path": r.path,
                    "route": r.route,
                    "status": r.status,
                    "duration_ms": r.duration_ms,
                })
            })
            .collect();
        json_response(
            200,
            json!({
                "name": consumer.name,
                "title": page_title(cfg),
                "gateway_url": portal.map(|p| p.gateway_url.as_str()).unwrap_or(""),
                "api_key_header": cfg.server.api_key_header,
                "key_rate_limit": consumer.rate_limit,
                "routes": routes,
                "usage": self.shared.stats.consumer_usage(&consumer.name),
                "recent": recent,
            }),
        )
    }

    /// Turns an invite into an API key, shown once.
    async fn redeem(&self, req: &PortalRequest) -> PortalResponse {
        let ip = req.client_ip.as_str();
        let Ok(Redeem { invite }) = serde_json::from_slice::<Redeem>(&req.body) else {
            return error_response(400, "invalid_json", "send {\"invite\": \"<token>\"}");
        };
        let hash = auth::hash_key(invite.trim());
        let now = now_secs();
        let usable = |cfg: &Config| {
            let invites = cfg.portal.as_ref().map_or(&[][..], |p| &p.invites[..]);
            find_invite(invites, &hash).filter(|&i| invites[i].expires > now)
        };
        if usable(&self.shared.current().cfg).is_none() {
            self.failed(ip);
            audit(ip, "redeem", "", false, "unknown or expired invite");
            return error_response(401, "invalid_invite", INVITE_GONE);
        }
        let key = match auth::generate_key() {
            Ok(k) => k,
            Err(_) => return error_response(500, "rng_error", "no random source"),
        };
        let key_hash = auth::hash_key_hex(&key);
        let mut name = String::new();
        let r = self
            .shared
            .apply(|cfg| {
                // Checked again under the config lock: two people opening
                // the same link at once must not both get a key.
                let i = usable(cfg).ok_or_else(|| ApplyError::Invalid(INVITE_GONE.into()))?;
                let portal = cfg.portal.as_mut().expect("usable() found a portal");
                let inv = portal.invites.remove(i);
                name = inv.name.clone();
                cfg.api_keys.push(ApiKeyConfig {
                    name: inv.name,
                    key_sha256: key_hash,
                    rate_limit: inv.rate_limit,
                    routes: inv.routes,
                    groups: Vec::new(),
                });
                Ok(())
            })
            .await;
        match r {
            Ok(_) => {
                audit(ip, "redeem", &name, true, "");
                json_response(
                    200,
                    json!({
                        "name": name,
                        "title": page_title(&self.shared.current().cfg),
                        "key": key,
                        "note": "This is the only time the key is shown. Store it now.",
                    }),
                )
            }
            Err(ApplyError::Invalid(m)) if m == INVITE_GONE => {
                audit(ip, "redeem", "", false, "invite used meanwhile");
                error_response(401, "invalid_invite", INVITE_GONE)
            }
            Err(e) => {
                let detail = e.to_string();
                audit(ip, "redeem", &name, false, &detail);
                error_response(
                    503,
                    "try_later",
                    "the invite could not be used just now; ask the gateway's admin",
                )
            }
        }
    }
}

fn page_title(cfg: &Config) -> &str {
    cfg.portal
        .as_ref()
        .map(|p| p.title.as_str())
        .filter(|t| !t.is_empty())
        .unwrap_or("API portal")
}

/// The portal's own files, which need no key and hold no data.
fn static_file(method: &str, path: &str) -> Option<PortalResponse> {
    let (content_type, body) = match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => ("text/html; charset=utf-8", INDEX_HTML),
        ("GET", "/portal.js") => ("text/javascript; charset=utf-8", PORTAL_JS),
        ("GET", "/portal.css") => ("text/css; charset=utf-8", PORTAL_CSS),
        _ => return None,
    };
    Some(PortalResponse {
        status: 200,
        content_type,
        body: body.into(),
    })
}

/// Reads the whole request body, or `None` if it is over `MAX_BODY`.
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
impl ServeHttp for PortalApp {
    async fn response(&self, session: &mut ServerSession) -> Response<Vec<u8>> {
        let header = session.req_header();
        let method = header.method.as_str().to_string();
        let path = header.uri.path().to_string();
        let authorization = header
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let client_ip = session
            .client_addr()
            .and_then(|a| a.as_inet())
            .map(|a| a.ip().to_string())
            .unwrap_or_default();

        // Only the invite call has a body worth reading.
        let body = if method == "POST" {
            match read_body(session).await {
                Some(b) => b,
                None => {
                    session.set_keepalive(None);
                    let resp = error_response(413, "body_too_large", "request body is too large");
                    return build(resp);
                }
            }
        } else {
            Vec::new()
        };
        let resp = self
            .handle(PortalRequest {
                method,
                path,
                authorization,
                client_ip,
                body,
            })
            .await;
        build(resp)
    }
}

fn build(resp: PortalResponse) -> Response<Vec<u8>> {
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
    b.body(resp.body)
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Runtime;
    use crate::stats::Event;

    const ADMIN_HASH: &str = "2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae";

    fn shared(extra: &str) -> Arc<Shared> {
        let cfg = Config::from_toml(&format!(
            r#"
[server]
listen = "127.0.0.1:8080"

[portal]
listen = "127.0.0.1:9902"
title = "Acme APIs"
gateway_url = "https://api.example.com"

[portal.docs]
orders = "GET /orders/{{id}} returns one order."
status = "Open to everyone."

[[upstream]]
name = "app"
targets = ["127.0.0.1:3000"]

[[route]]
name = "orders"
path_prefix = "/orders"
upstream = "app"
auth = "api_key"
rate_limit = {{ requests_per_second = 5, burst = 10 }}

[[route]]
name = "billing"
path_prefix = "/billing"
upstream = "app"
auth = "api_key"

[[route]]
name = "status"
path_prefix = "/status"
upstream = "app"

[[route]]
name = "internal"
path_prefix = "/internal"
upstream = "app"

[[api_key]]
name = "ops"
key_sha256 = "{ADMIN_HASH}"
{extra}
"#
        ))
        .unwrap();
        Arc::new(Shared::new(Runtime::build(cfg).unwrap(), None))
    }

    fn get(path: &str, auth: Option<&str>) -> PortalRequest {
        PortalRequest {
            method: "GET".into(),
            path: path.into(),
            authorization: auth.map(|k| format!("Bearer {k}")),
            client_ip: "10.0.0.1".into(),
            body: Vec::new(),
        }
    }

    fn redeem(token: &str) -> PortalRequest {
        PortalRequest {
            method: "POST".into(),
            path: "/api/redeem".into(),
            authorization: None,
            client_ip: "10.0.0.1".into(),
            body: json!({ "invite": token }).to_string().into_bytes(),
        }
    }

    fn body(r: &PortalResponse) -> Value {
        serde_json::from_slice(&r.body).unwrap()
    }

    /// Adds an invite through the config, as the admin API does.
    async fn invite(shared: &Shared, new: NewInvite) -> String {
        let made = make_invite(new).unwrap();
        shared
            .apply(|c| {
                c.portal.as_mut().unwrap().invites.push(made.entry);
                Ok(())
            })
            .await
            .unwrap();
        made.token
    }

    fn new_invite(name: &str, routes: &[&str]) -> NewInvite {
        NewInvite {
            name: name.into(),
            routes: routes.iter().map(|r| r.to_string()).collect(),
            rate_limit: None,
            expires_in_hours: None,
        }
    }

    #[tokio::test]
    async fn an_invite_becomes_a_key_once() {
        let shared = shared("");
        let app = PortalApp::new(Arc::clone(&shared));
        let token = invite(&shared, new_invite("carol", &["orders"])).await;

        let r = app.handle(redeem(&token)).await;
        assert_eq!(r.status, 200, "{}", body(&r));
        assert_eq!(body(&r)["title"], "Acme APIs");
        let key = body(&r)["key"].as_str().unwrap().to_string();
        assert_eq!(body(&r)["name"], "carol");
        let cfg = &shared.current().cfg;
        assert!(cfg.portal.as_ref().unwrap().invites.is_empty());
        assert!(cfg.api_keys.iter().any(|k| k.name == "carol"));
        assert!(
            !cfg.to_toml().unwrap().contains(&key),
            "key stored in clear"
        );

        // The same link a second time gets nothing.
        let r = app.handle(redeem(&token)).await;
        assert_eq!(r.status, 401);

        // The key signs in and sees only what it may call.
        let r = app.handle(get("/api/me", Some(&key))).await;
        assert_eq!(r.status, 200);
        let me = body(&r);
        assert_eq!(me["name"], "carol");
        assert_eq!(me["title"], "Acme APIs");
        assert_eq!(me["api_key_header"], "x-api-key");
        let names: Vec<&str> = me["routes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect();
        // Not billing (out of scope), not internal (open but no docs).
        assert_eq!(names, ["orders", "status"]);
        assert_eq!(
            me["routes"][0]["docs"],
            "GET /orders/{id} returns one order."
        );
        assert_eq!(me["routes"][0]["rate_limit"]["burst"], 10);
        assert_eq!(me["routes"][1]["needs_key"], false);
    }

    #[tokio::test]
    async fn the_page_shows_the_users_own_usage() {
        let shared = shared("");
        let app = PortalApp::new(Arc::clone(&shared));
        let token = invite(&shared, new_invite("dave", &[])).await;
        let key = body(&app.handle(redeem(&token)).await)["key"]
            .as_str()
            .unwrap()
            .to_string();
        let event = |consumer, status| Event {
            ts_ms: 1_000_000,
            request_id: "r",
            method: "GET",
            path: "/orders/1",
            route: Some("orders"),
            consumer,
            by_key: true,
            status,
            duration_ms: 1.0,
            outcome: "proxied",
        };
        shared.stats.record(event(Some("dave"), 200));
        shared.stats.record(event(Some("dave"), 404));
        shared.stats.record(event(Some("ops"), 200));
        let me = body(&app.handle(get("/api/me", Some(&key))).await);
        assert_eq!(me["usage"]["requests"], 2);
        assert_eq!(me["usage"]["status_4xx"], 1);
        assert_eq!(me["recent"].as_array().unwrap().len(), 2, "only dave's");
        // An empty scope means every key route.
        assert_eq!(me["routes"].as_array().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn routes_without_api_keys_are_not_listed() {
        let dir = std::env::temp_dir().join(format!("dwarpal-portal-jwt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let secret = dir.join("secret");
        std::fs::write(&secret, "a-long-test-secret-of-32-bytes!!").unwrap();
        let shared = shared(&format!(
            "[[route]]\nname = \"partners\"\npath_prefix = \"/partners\"\nupstream = \"app\"\nauth = \"jwt\"\n\n[[jwt_issuer]]\nname = \"idp\"\nissuer = \"https://idp.example\"\nhmac_secret_file = \"{}\"\n\n\
             [[route]]\nname = \"intranet\"\npath_prefix = \"/intranet\"\nupstream = \"app\"\nauth = \"basic\"\n\n\
             [[route]]\nname = \"staff\"\npath_prefix = \"/staff\"\nupstream = \"app\"\nauth = \"api_key\"\nallow_groups = [\"staff\"]\n\n\
             [[route]]\nname = \"opaque\"\npath_prefix = \"/opaque\"\nupstream = \"app\"\nauth = \"oauth\"\noauth_introspection = \"kc\"\n\n\
             [[route]]\nname = \"signed\"\npath_prefix = \"/signed\"\nupstream = \"app\"\nauth = \"hmac\"\n\n\
             [[hmac_credential]]\nname = \"ci\"\nkey_id = \"ci\"\nsecret_file = \"{}\"\n\n\
             [[oauth_introspection]]\nname = \"kc\"\nurl = \"http://127.0.0.1:9/introspect\"\nclient_id = \"gw\"\nclient_secret_file = \"{}\"\n\n\
             [[basic_auth_user]]\nname = \"ann\"\npassword_hash = \"{}\"\n",
            secret.display(),
            secret.display(),
            secret.display(),
            crate::auth::hash_password_with("pw", b"0123456789abcdef", crate::auth::MIN_ITERATIONS)
        ));
        let app = PortalApp::new(Arc::clone(&shared));
        let token = invite(&shared, new_invite("erin", &[])).await;
        let key = body(&app.handle(redeem(&token)).await)["key"]
            .as_str()
            .unwrap()
            .to_string();
        let me = body(&app.handle(get("/api/me", Some(&key))).await);
        let names: Vec<&str> = me["routes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect();
        // A portal user's key cannot call a JWT, Basic, OAuth or HMAC route, nor
        // one whose groups it is not in, so they are not shown.
        assert_eq!(names, ["orders", "billing", "status"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn expired_and_unknown_invites_and_keys_are_refused() {
        let shared = shared("");
        let app = PortalApp::new(Arc::clone(&shared));
        let token = invite(&shared, new_invite("erin", &[])).await;
        shared
            .apply(|c| {
                c.portal.as_mut().unwrap().invites[0].expires = now_secs() - 1;
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(app.handle(redeem(&token)).await.status, 401);
        assert_eq!(app.handle(redeem("dwp_nope")).await.status, 401);
        assert_eq!(
            app.handle(get("/api/me", Some("dwp_nope"))).await.status,
            401
        );
        assert_eq!(app.handle(get("/api/me", None)).await.status, 401);
        assert_eq!(app.handle(get("/api/nothing", None)).await.status, 404);
        let bad_json = PortalRequest {
            body: b"{}".to_vec(),
            ..redeem("")
        };
        assert_eq!(app.handle(bad_json).await.status, 400);
    }

    #[tokio::test]
    async fn failed_attempts_are_throttled_per_ip() {
        let shared = shared("");
        let app = PortalApp::new(Arc::clone(&shared));
        let mut statuses = Vec::new();
        for _ in 0..12 {
            statuses.push(app.handle(get("/api/me", Some("dwp_guess"))).await.status);
        }
        assert_eq!(statuses[..10], [401; 10]);
        assert_eq!(statuses[10..], [429, 429]);
        // Another IP is not affected.
        let other = PortalRequest {
            client_ip: "10.0.0.2".into(),
            ..get("/api/me", Some("dwp_guess"))
        };
        assert_eq!(app.handle(other).await.status, 401);
        // The page itself still loads.
        assert_eq!(app.handle(get("/", None)).await.status, 200);
    }

    #[test]
    fn invites_are_checked() {
        assert!(make_invite(new_invite("bad name", &[])).is_err());
        let too_long = NewInvite {
            expires_in_hours: Some(MAX_INVITE_HOURS + 1),
            ..new_invite("x", &[])
        };
        assert!(make_invite(too_long).is_err());
        let made = make_invite(new_invite("frank", &[])).unwrap();
        assert!(made.token.starts_with("dwp_"));
        assert_eq!(made.entry.token_sha256, auth::hash_key_hex(&made.token));
    }

    #[test]
    fn the_config_checks_the_portal() {
        let base = |portal: &str| {
            format!(
                r#"
[server]
listen = "127.0.0.1:8080"
{portal}
[[upstream]]
name = "app"
targets = ["127.0.0.1:3000"]

[[route]]
name = "orders"
path_prefix = "/orders"
upstream = "app"
auth = "api_key"

[[api_key]]
name = "ops"
key_sha256 = "{ADMIN_HASH}"
"#
            )
        };
        let invite = |name: &str, hash: &str| {
            format!(
                "[[portal.invite]]\nname = \"{name}\"\ntoken_sha256 = \"{hash}\"\nexpires = 1\n"
            )
        };
        let other_hash = "a".repeat(64);
        let ok = format!(
            "[portal]\nlisten = \"127.0.0.1:9902\"\n{}",
            invite("new", &other_hash)
        );
        let cfg = Config::from_toml(&base(&ok)).unwrap();
        // Saved and read back the same.
        assert_eq!(Config::from_toml(&cfg.to_toml().unwrap()).unwrap(), cfg);

        for (portal, want) in [
            ("[portal]\nlisten = \"0.0.0.0:9902\"\n", "not a loopback"),
            ("[portal]\nlisten = \"127.0.0.1:8080\"\n", "must differ"),
            ("[portal]\nlisten = \"nope\"\n", "not ip:port"),
            (
                "[portal]\nlisten = \"127.0.0.1:9902\"\ngateway_url = \"api.example.com\"\n",
                "https://",
            ),
            (
                "[portal]\nlisten = \"127.0.0.1:9902\"\n[portal.docs]\nnope = \"x\"\n",
                "unknown route",
            ),
            (
                &format!(
                    "[portal]\nlisten = \"127.0.0.1:9902\"\n{}",
                    invite("ops", &other_hash)
                ),
                "existing api_key",
            ),
            (
                &format!(
                    "[portal]\nlisten = \"127.0.0.1:9902\"\n{}",
                    invite("new", ADMIN_HASH)
                ),
                "reuses another hash",
            ),
        ] {
            let e = Config::from_toml(&base(portal)).unwrap_err();
            assert!(e.0.contains(want), "{portal}: {e}");
        }
    }
}
