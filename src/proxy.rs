// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Wires routing, auth and rate limits into Pingora's request lifecycle.

use crate::access_log::{self, AccessLog};
use crate::auth::KeyStore;
use crate::config::{AuthMode, Config, RouteConfig};
use crate::ratelimit::{Decision, RateLimiter};
use crate::router::{self, RouteMatch, Router};
use async_trait::async_trait;
use bytes::Bytes;
use pingora::http::{RequestHeader, ResponseHeader};
use pingora::lb::LoadBalancer;
use pingora::lb::health_check::TcpHealthCheck;
use pingora::lb::selection::RoundRobin;
use pingora::prelude::*;
use pingora::proxy::{ProxyHttp, Session};
use pingora::services::background::GenBackgroundService;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Most distinct rate-limit buckets kept in memory before idle ones are dropped.
const MAX_BUCKETS: usize = 100_000;

pub struct Gateway {
    cfg: Arc<Config>,
    router: Router,
    keys: KeyStore,
    limiter: RateLimiter,
    balancers: HashMap<String, Arc<LoadBalancer<RoundRobin>>>,
}

/// Per-request state shared across the Pingora filters.
pub struct Ctx {
    start: Instant,
    request_id: String,
    route: Option<usize>,
    consumer: Option<String>,
    rate: Option<Decision>,
    /// Why the gateway answered itself, or "proxied".
    outcome: &'static str,
}

/// Builds the gateway and the health-check services that must run beside it.
pub fn build(
    cfg: Config,
) -> std::io::Result<(Gateway, Vec<GenBackgroundService<LoadBalancer<RoundRobin>>>)> {
    let mut balancers = HashMap::new();
    let mut services = Vec::new();
    for u in &cfg.upstreams {
        let mut lb =
            LoadBalancer::<RoundRobin>::try_from_iter(u.targets.iter().map(String::as_str))?;
        if u.health_check_interval_secs > 0 {
            lb.set_health_check(TcpHealthCheck::new());
            lb.health_check_frequency = Some(Duration::from_secs(u.health_check_interval_secs));
            let svc = background_service(&format!("health check {}", u.name), lb);
            balancers.insert(u.name.clone(), svc.task());
            services.push(svc);
        } else {
            balancers.insert(u.name.clone(), Arc::new(lb));
        }
    }
    let gw = Gateway {
        router: Router::new(&cfg.routes),
        keys: KeyStore::new(&cfg.api_keys),
        limiter: RateLimiter::new(MAX_BUCKETS),
        balancers,
        cfg: Arc::new(cfg),
    };
    Ok((gw, services))
}

/// Accepts a client's request id only if it is short and plain, so it is
/// safe to echo in headers and logs.
fn valid_request_id(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 128
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn request_host(req: &RequestHeader) -> String {
    req.headers
        .get("host")
        .and_then(|h| h.to_str().ok())
        .map(str::to_string)
        .or_else(|| req.uri.authority().map(|a| a.to_string()))
        .unwrap_or_default()
}

fn client_ip(session: &Session) -> Option<String> {
    session
        .client_addr()
        .and_then(|a| a.as_inet())
        .map(|a| a.ip().to_string())
}

impl Gateway {
    fn route(&self, ctx: &Ctx) -> Option<&RouteConfig> {
        ctx.route.map(|i| &self.cfg.routes[i])
    }

    async fn respond_json(
        &self,
        session: &mut Session,
        ctx: &mut Ctx,
        status: u16,
        outcome: &'static str,
        message: &str,
        extra: &[(&'static str, String)],
    ) -> Result<bool> {
        ctx.outcome = outcome;
        let body = Bytes::from(
            serde_json::json!({ "error": outcome, "message": message, "request_id": ctx.request_id })
                .to_string(),
        );
        let mut h = ResponseHeader::build(status, Some(4 + extra.len()))?;
        h.insert_header("content-type", "application/json")?;
        h.insert_header("content-length", body.len().to_string())?;
        h.insert_header("x-request-id", ctx.request_id.as_str())?;
        for (k, v) in extra {
            h.insert_header(*k, v.as_str())?;
        }
        session.write_response_header(Box::new(h), false).await?;
        session.write_response_body(Some(body), true).await?;
        Ok(true)
    }
}

#[async_trait]
impl ProxyHttp for Gateway {
    type CTX = Ctx;

    fn new_ctx(&self) -> Ctx {
        Ctx {
            start: Instant::now(),
            request_id: String::new(),
            route: None,
            consumer: None,
            rate: None,
            outcome: "proxied",
        }
    }

    /// Runs before any upstream work. Returning `Ok(true)` means the gateway
    /// already answered the client.
    async fn request_filter(&self, session: &mut Session, ctx: &mut Ctx) -> Result<bool> {
        let req = session.req_header();
        ctx.request_id = req
            .headers
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .filter(|v| valid_request_id(v))
            .map(str::to_string)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

        let path = req.uri.path().to_string();
        let method = req.method.as_str().to_string();
        let host = request_host(req);

        if path == self.cfg.server.health_path {
            ctx.outcome = "health";
            let body = Bytes::from_static(b"{\"status\":\"ok\"}");
            let mut h = ResponseHeader::build(200, Some(3))?;
            h.insert_header("content-type", "application/json")?;
            h.insert_header("content-length", body.len().to_string())?;
            h.insert_header("x-request-id", ctx.request_id.as_str())?;
            session.write_response_header(Box::new(h), false).await?;
            session.write_response_body(Some(body), true).await?;
            return Ok(true);
        }

        let index = match self.router.find(&host, &method, &path) {
            RouteMatch::Found(i) => i,
            RouteMatch::MethodNotAllowed => {
                return self
                    .respond_json(
                        session,
                        ctx,
                        405,
                        "method_not_allowed",
                        "method not allowed on this route",
                        &[],
                    )
                    .await;
            }
            RouteMatch::NotFound => {
                return self
                    .respond_json(
                        session,
                        ctx,
                        404,
                        "no_route",
                        "no route matches this request",
                        &[],
                    )
                    .await;
            }
        };
        ctx.route = Some(index);
        let route = &self.cfg.routes[index];

        let mut consumer_limit = None;
        if route.auth == AuthMode::ApiKey {
            let presented = session
                .req_header()
                .headers
                .get(self.cfg.server.api_key_header.as_str())
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            match self.keys.authenticate(presented) {
                None => {
                    return self
                        .respond_json(
                            session,
                            ctx,
                            401,
                            "unauthorized",
                            "missing or invalid API key",
                            &[],
                        )
                        .await;
                }
                Some(c) if !c.may_call(&route.name) => {
                    ctx.consumer = Some(c.name.clone());
                    return self
                        .respond_json(
                            session,
                            ctx,
                            403,
                            "forbidden",
                            "this key may not call this route",
                            &[],
                        )
                        .await;
                }
                Some(c) => {
                    ctx.consumer = Some(c.name.clone());
                    consumer_limit = c.rate_limit;
                }
            }
        }

        if let Some(limit) = consumer_limit.or(route.rate_limit) {
            let who = match &ctx.consumer {
                Some(c) => format!("key:{c}"),
                None => format!("ip:{}", client_ip(session).unwrap_or_default()),
            };
            let d = self.limiter.check(&format!("{}|{who}", route.name), &limit);
            ctx.rate = Some(d);
            if !d.allowed {
                let extra = [
                    ("retry-after", d.retry_after_secs.to_string()),
                    ("ratelimit-limit", d.limit.to_string()),
                    ("ratelimit-remaining", "0".to_string()),
                ];
                return self
                    .respond_json(
                        session,
                        ctx,
                        429,
                        "rate_limited",
                        "too many requests",
                        &extra,
                    )
                    .await;
            }
        }
        Ok(false)
    }

    async fn upstream_peer(&self, _session: &mut Session, ctx: &mut Ctx) -> Result<Box<HttpPeer>> {
        let route = self
            .route(ctx)
            .ok_or_else(|| Error::explain(InternalError, "no route in context"))?;
        let upstream = self
            .cfg
            .upstream(&route.upstream)
            .ok_or_else(|| Error::explain(InternalError, "route upstream missing"))?;
        let lb = &self.balancers[&upstream.name];
        let backend = lb.select(b"", 256).ok_or_else(|| {
            ctx.outcome = "no_healthy_upstream";
            Error::explain(HTTPStatus(503), "no healthy upstream target")
        })?;
        Ok(Box::new(HttpPeer::new(
            backend,
            upstream.tls,
            upstream.sni.clone(),
        )))
    }

    async fn upstream_request_filter(
        &self,
        session: &mut Session,
        upstream_request: &mut RequestHeader,
        ctx: &mut Ctx,
    ) -> Result<()> {
        if let Some(route) = self.route(ctx)
            && route.strip_prefix
        {
            let pq = upstream_request
                .uri
                .path_and_query()
                .map(|p| p.as_str().to_string())
                .unwrap_or_else(|| "/".to_string());
            let new = router::strip_path_prefix(&route.path_prefix, &pq);
            let uri = new
                .parse()
                .map_err(|_| Error::explain(InternalError, "rewritten path is not a valid URI"))?;
            upstream_request.set_uri(uri);
        }
        // Never pass the client's key on, and never trust a client-sent
        // consumer header: the gateway alone sets it.
        upstream_request.remove_header(self.cfg.server.api_key_header.as_str());
        upstream_request.remove_header(self.cfg.server.consumer_header.as_str());
        if let Some(c) = &ctx.consumer {
            upstream_request.insert_header(self.cfg.server.consumer_header.clone(), c.as_str())?;
        }
        upstream_request.insert_header("x-request-id", ctx.request_id.as_str())?;

        if let Some(ip) = client_ip(session) {
            let xff = match upstream_request
                .headers
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
            {
                Some(prev) if !prev.is_empty() => format!("{prev}, {ip}"),
                _ => ip,
            };
            upstream_request.insert_header("x-forwarded-for", xff)?;
        }
        upstream_request.insert_header("x-forwarded-proto", "http")?;
        Ok(())
    }

    async fn response_filter(
        &self,
        _session: &mut Session,
        upstream_response: &mut ResponseHeader,
        ctx: &mut Ctx,
    ) -> Result<()> {
        upstream_response.insert_header("x-request-id", ctx.request_id.as_str())?;
        if let Some(d) = ctx.rate {
            upstream_response.insert_header("ratelimit-limit", d.limit.to_string())?;
            upstream_response.insert_header("ratelimit-remaining", d.remaining.to_string())?;
        }
        Ok(())
    }

    async fn logging(&self, session: &mut Session, e: Option<&Error>, ctx: &mut Ctx) {
        let status = session
            .response_written()
            .map(|r| r.status.as_u16())
            .unwrap_or(0);
        let req = session.req_header();
        let route = self.route(ctx);
        let outcome = if e.is_some() && ctx.outcome == "proxied" {
            "upstream_error"
        } else {
            ctx.outcome
        };
        access_log::write(&AccessLog {
            ts: access_log::now_rfc3339(),
            request_id: &ctx.request_id,
            client_ip: client_ip(session),
            method: req.method.as_str(),
            path: req.uri.path(),
            route: route.map(|r| r.name.as_str()),
            upstream: route.map(|r| r.upstream.as_str()),
            consumer: ctx.consumer.as_deref(),
            status,
            duration_ms: ctx.start.elapsed().as_secs_f64() * 1000.0,
            outcome,
            error: e.map(|e| e.to_string()),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::valid_request_id;

    #[test]
    fn request_ids_must_be_plain() {
        assert!(valid_request_id("abc-123_x.y"));
        assert!(!valid_request_id(""));
        assert!(!valid_request_id("a b"));
        assert!(!valid_request_id("a\r\nx-evil: 1"));
        assert!(!valid_request_id(&"a".repeat(129)));
    }
}
