// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Wires routing, auth and rate limits into Pingora's request lifecycle.

use crate::access_log::{self, AccessLog};
use crate::config::{AuthMode, RouteConfig};
use crate::otel;
use crate::ratelimit::Decision;
use crate::router::{self, RouteMatch};
use crate::runtime::{Runtime, Shared};
use crate::stats::Event;
use async_trait::async_trait;
use bytes::Bytes;
use pingora::http::{RequestHeader, ResponseHeader};
use pingora::prelude::*;
use pingora::proxy::{FailToProxy, ProxyHttp, Session};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

pub struct Gateway {
    shared: Arc<Shared>,
}

impl Gateway {
    pub fn new(shared: Arc<Shared>) -> Gateway {
        Gateway { shared }
    }
}

/// Per-request state shared across the Pingora filters.
pub struct Ctx {
    /// The config this request runs under, fixed when it starts.
    rt: Arc<Runtime>,
    start: Instant,
    request_id: String,
    route: Option<usize>,
    consumer: Option<String>,
    /// How the consumer proved who it is: `api_key`, `jwt:<issuer>`,
    /// `mtls` or `basic`.
    consumer_auth: Option<String>,
    rate: Option<Decision>,
    client_ip: Option<IpAddr>,
    /// Why the gateway answered itself, or "proxied".
    outcome: &'static str,
    /// The request's trace, when tracing is on.
    trace: Option<otel::TraceContext>,
    target: Option<SocketAddr>,
    /// An LLM route's token accounting, from the check to the end.
    llm: Option<crate::llm::Ticket>,
    /// The upstream the LLM check picked by model, and the provider's
    /// headers.
    llm_upstream: Option<String>,
    llm_headers: Vec<(String, String)>,
    /// The LLM request body's length: it goes upstream with a length,
    /// however the client framed it.
    llm_body_len: usize,
    /// The redacted body, sent in place of the client's.
    llm_body: Option<Bytes>,
    /// For an upstream with `sign_body`: the body's `content-digest`, and
    /// its length when the gateway read it for that alone.
    body_digest: Option<String>,
    signed_body_len: Option<usize>,
    /// The room this request's body holds, given back when the request
    /// ends.
    llm_permit: Option<crate::llm::BodyPermit>,
    /// The same for a body read whole for `sign_body`.
    sign_permit: Option<crate::signing::BodyPermit>,
    /// What the request plugins changed, applied to the upstream request.
    plugin: Option<crate::plugins::RequestAction>,
    /// The request's `origin`, when the route's CORS settings need it, and
    /// the CORS headers the gateway's own answers carry.
    origin: Option<String>,
    cors: Vec<(String, String)>,
    /// Request body bytes seen so far, against the route's
    /// `max_body_bytes`.
    body_seen: u64,
    /// Targets that failed for this request, and how many more the
    /// upstream lets it try (set when the first target is picked).
    tried: Vec<SocketAddr>,
    retries_left: Option<u8>,
    /// The client's address read past trusted proxies, for upstreams that
    /// hash on it.
    forwarded_ip: Option<IpAddr>,
    /// This request in flight to its target, for `least_connections`.
    in_flight: Option<crate::balance::InFlight>,
    /// The target's response head arrived.
    answered: bool,
    /// This request goes to the route's canary upstream.
    canary: bool,
    /// A copy of this request went to the route's mirror.
    mirrored: bool,
    /// The answer to keep for this request's idempotency key.
    idem: Option<crate::idempotency::Recorder>,
    /// The body, already read whole for the route's OpenAPI check; what
    /// reads it whole again starts from here.
    read_body: Option<Vec<u8>>,
    /// The SHA-256 an `auth = "hmac"` route's signature gives for the
    /// body, with `hmac_validate_body`.
    hmac_digest: Option<[u8; 32]>,
    /// The answer to check against the route's OpenAPI spec, and the copy
    /// of its body being kept for the check.
    openapi_resp: Option<Box<crate::openapi::ResponseCheck>>,
    openapi_tap: Option<Box<crate::openapi::ResponseTap>>,
    /// A request the response cache looked up and missed, and the upstream
    /// answer being kept for it.
    cache: Option<crate::cache::Fill>,
    cache_rec: Option<crate::cache::Recorder>,
    /// A gRPC request: the gateway's own refusals go out as gRPC status.
    grpc: bool,
    /// The `grpc-status` of the answer, from its head or trailers.
    grpc_status: Option<u32>,
    /// Why an ext_auth service or introspection endpoint failed, for the
    /// access log's `error` (the core engine logs the same).
    auth_error: Option<String>,
    /// The HTTP status a gRPC refusal stands for, logged in place of the
    /// 200 it went out with.
    logged_status: Option<u16>,
    /// A gRPC-Web request, and its `content-type`.
    web: Option<crate::grpc::Web>,
    web_content_type: String,
    /// The route turns this gRPC-Web call into gRPC: a `-text` body is
    /// decoded on its way up, and the answer's trailers become its last
    /// message.
    web_bridge: bool,
    web_text: Option<crate::grpc::TextDecoder>,
    web_answer: Option<crate::grpc::WebAnswer>,
    /// The variables of the route's transforms, set when it has any.
    xform_env: Option<crate::transform::Env>,
    /// The query string the route's transform sends upstream.
    xform_query: Option<String>,
    /// The request body the route's JSON transform made, sent in place of
    /// the client's.
    xform_body: Option<Bytes>,
    /// The client's body, before the route's JSON transform, when the
    /// route matches idempotency keys on it.
    xform_client_body: Option<Vec<u8>>,
    /// The answer being held whole for the route's JSON transform.
    xform_hold: Option<Vec<u8>>,
}

impl Ctx {
    /// The upstream this request goes to: the one an LLM check picked by
    /// model, or the route's.
    fn upstream_name(&self) -> Option<&str> {
        self.llm_upstream.as_deref().or_else(|| {
            let r = self.route()?;
            match &r.canary {
                Some(c) if self.canary => Some(c.upstream.as_str()),
                _ => Some(r.upstream.as_str()),
            }
        })
    }

    /// Tells the circuit breaker how the current target did: `None` for a
    /// failure before any answer, else the answer's status.
    fn record_target(&self, status: Option<u16>) {
        let (Some(addr), Some(lb)) = (
            self.target,
            self.upstream_name().and_then(|n| self.rt.balancers.get(n)),
        ) else {
            return;
        };
        lb.record(addr, status.is_some_and(|s| !lb.failed_status(s)));
    }

    /// Marks the current target failed and takes one retry, when the
    /// upstream has another healthy target not tried yet.
    fn take_retry(&mut self) -> bool {
        if self.retries_left.unwrap_or(0) == 0 {
            return false;
        }
        let Some(failed) = self.target else {
            return false;
        };
        let rt = Arc::clone(&self.rt);
        let Some(lb) = self.upstream_name().and_then(|n| rt.balancers.get(n)) else {
            return false;
        };
        let tried = [&self.tried[..], &[failed]].concat();
        let other = lb.pick_except(b"", &tried).is_some();
        if other {
            self.tried.push(failed);
            self.retries_left = self.retries_left.map(|n| n - 1);
        }
        other
    }
}

/// GET, HEAD or OPTIONS with no body: safe to send to another target.
/// Streams an HTTP/2 upstream connection carries before another is opened.
const H2_STREAMS_PER_CONNECTION: usize = 100;

fn safe_to_resend(req: &RequestHeader) -> bool {
    let method_ok = matches!(req.method.as_str(), "GET" | "HEAD" | "OPTIONS");
    let no_body = !req.headers.contains_key("transfer-encoding")
        && req
            .headers
            .get("content-length")
            .is_none_or(|v| v.as_bytes() == b"0");
    method_ok && no_body
}

/// Largest request body an LLM route takes on this engine: Pingora replays
/// a body it has read only from a buffer of this size.
const PINGORA_LLM_BODY: usize = 64 * 1024;
const _: () = assert!(crate::hmacauth::PINGORA_MAX_BODY == PINGORA_LLM_BODY);

/// The maintenance bypass header names kept from upstreams, plugins,
/// request shaping, transforms and gRPC metadata (see
/// `Runtime::bypass_headers`): one list for every route.
fn bypass_headers(ctx: &Ctx) -> &[String] {
    &ctx.rt.bypass_headers
}

/// Accepts a client's request id only if it is short and plain, so it is
/// safe to echo in headers and logs.
fn valid_request_id(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 128
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn request_host(req: &RequestHeader) -> &str {
    req.headers
        .get("host")
        .and_then(|h| h.to_str().ok())
        .or_else(|| req.uri.authority().map(|a| a.as_str()))
        .unwrap_or("")
}

/// What a `hash` upstream keys this request on; empty for other upstreams,
/// and when the request has no such header or cookie.
fn balance_key(on: Option<&crate::balance::HashOn>, req: &RequestHeader, ctx: &Ctx) -> Vec<u8> {
    use crate::balance::HashOn;
    match on {
        None => Vec::new(),
        Some(HashOn::ClientIp) => ctx
            .forwarded_ip
            .map(|a| a.to_string().into_bytes())
            .unwrap_or_default(),
        Some(HashOn::Path) => req.uri.path().as_bytes().to_vec(),
        Some(HashOn::Consumer) => ctx.consumer.as_deref().unwrap_or("").as_bytes().to_vec(),
        Some(HashOn::Header(n)) => req
            .headers
            .get(n.as_str())
            .map(|v| v.as_bytes().to_vec())
            .unwrap_or_default(),
        Some(HashOn::Cookie(n)) => req
            .headers
            .get_all("cookie")
            .iter()
            .find_map(|v| crate::balance::cookie(v.as_bytes(), n))
            .map(<[u8]>::to_vec)
            .unwrap_or_default(),
    }
}

fn client_ip(session: &Session) -> Option<IpAddr> {
    session
        .client_addr()
        .and_then(|a| a.as_inet())
        .map(|a| a.ip())
}

/// A request id unique to this process: a random prefix chosen at start
/// and a counter. Cheaper than a random UUID per request.
fn new_request_id() -> String {
    static PREFIX: OnceLock<String> = OnceLock::new();
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let prefix = PREFIX.get_or_init(|| {
        let mut b = [0u8; 6];
        let _ = getrandom::fill(&mut b);
        hex::encode(b)
    });
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{n:010x}")
}

impl Ctx {
    fn route(&self) -> Option<&RouteConfig> {
        self.route.map(|i| &self.rt.cfg.routes[i])
    }
}

impl Gateway {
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
        if ctx.grpc {
            // gRPC's "Trailers-Only" answer: HTTP 200 with the status in
            // the head and no body. The log keeps the HTTP status.
            ctx.grpc_status = Some(crate::grpc::status_for_http(status));
            let mut h = ResponseHeader::build(200, Some(6 + extra.len()))?;
            for (k, v) in crate::grpc::trailers_only(status, message, ctx.web) {
                h.insert_header(k, v)?;
            }
            h.insert_header("x-request-id", ctx.request_id.as_str())?;
            for (k, v) in extra {
                h.insert_header(*k, v.as_str())?;
            }
            for (k, v) in &ctx.cors {
                h.insert_header(k.clone(), v.as_str())?;
            }
            // Pingora's session drops the end-of-stream flag on an HTTP/2
            // head, so it goes to the HTTP/2 stream itself: the head must
            // end the stream for gRPC to read it as trailers-only.
            match session.as_downstream_mut() {
                pingora::protocols::http::ServerSession::H2(s) => {
                    s.write_response_header(Box::new(h), true)?;
                }
                _ => {
                    session.write_response_header(Box::new(h), false).await?;
                    session.write_response_body(None, true).await?;
                }
            }
            ctx.logged_status = Some(status);
            return Ok(true);
        }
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
        for (k, v) in &ctx.cors {
            h.insert_header(k.clone(), v.as_str())?;
        }
        session.write_response_header(Box::new(h), false).await?;
        session.write_response_body(Some(body), true).await?;
        Ok(true)
    }

    /// A JSON call to a gRPC method, which the gateway makes itself and
    /// answers; always `Ok(true)`.
    async fn grpc_json(
        &self,
        session: &mut Session,
        ctx: &mut Ctx,
        t: &crate::grpc_json::Transcoder,
    ) -> Result<bool> {
        let req = session.req_header();
        let call = match t.find(req.method.as_str(), req.uri.path()) {
            Ok(c) => c,
            Err(m) => {
                let (status, error, message, allow) = crate::grpc_json::refusal(&m);
                let extra: Vec<(&'static str, String)> =
                    allow.map(|a| ("allow", a)).into_iter().collect();
                return self
                    .respond_json(session, ctx, status, error, &message, &extra)
                    .await;
            }
        };
        let query = req.uri.query().map(str::to_string);
        let mut body = ctx.read_body.take().unwrap_or_default();
        while let Some(chunk) = session.read_request_body().await? {
            body.extend_from_slice(&chunk);
            if body.len() > t.max_body {
                let message = format!("the request body is larger than {} bytes", t.max_body);
                return self
                    .respond_json(session, ctx, 413, "body_too_large", &message, &[])
                    .await;
            }
        }
        let rt = Arc::clone(&ctx.rt);
        let Some(up) = ctx.upstream_name().and_then(|n| rt.cfg.upstream(n)) else {
            return self
                .respond_json(session, ctx, 502, "upstream_error", "no upstream", &[])
                .await;
        };
        let lb = rt.balancers.get(&up.name).map(|b| &**b);
        let key = lb
            .map(|b| balance_key(b.hash_on(), session.req_header(), ctx))
            .unwrap_or_default();
        let Some(first) = lb.and_then(|b| b.pick_except(&key, &[])) else {
            return self
                .respond_json(
                    session,
                    ctx,
                    503,
                    "no_healthy_upstream",
                    "no healthy upstream target",
                    &[],
                )
                .await;
        };
        let headers = self.grpc_metadata(session, ctx);
        let authority = request_host(session.req_header()).to_string();
        let to = crate::grpc_json::Target { up, lb, key, first };
        let (reply, target, error) =
            crate::grpc_json::run(t, &call, &to, &authority, &headers, &body, query.as_deref())
                .await;
        ctx.target = target;
        ctx.answered = target.is_some() && error.is_none();
        ctx.grpc_status = reply.grpc_status;
        if let Some(e) = error {
            log::warn!("grpc_json call to {} failed: {e}", up.name);
        }
        ctx.outcome = reply.outcome;
        let reply = reply.with_request_id(&ctx.request_id);
        let mut h = ResponseHeader::build(reply.status, Some(4 + reply.headers.len()))?;
        for (k, v) in &reply.headers {
            h.append_header(k.clone(), v.as_str())?;
        }
        h.insert_header("content-type", "application/json")?;
        h.insert_header("content-length", reply.body.len().to_string())?;
        h.insert_header("x-request-id", ctx.request_id.as_str())?;
        if let Some(d) = ctx.rate {
            h.insert_header("ratelimit-limit", d.limit.to_string())?;
            h.insert_header("ratelimit-remaining", d.remaining.to_string())?;
            h.insert_header("ratelimit-reset", d.reset_secs().to_string())?;
        }
        for (k, v) in &ctx.cors {
            h.insert_header(k.clone(), v.as_str())?;
        }
        session.write_response_header(Box::new(h), false).await?;
        session
            .write_response_body(Some(Bytes::from(reply.body)), true)
            .await?;
        Ok(true)
    }

    /// The metadata a JSON call to a gRPC method carries: the client's
    /// headers, less what the gateway never passes on, and what the
    /// gateway adds to every request.
    fn grpc_metadata(&self, session: &Session, ctx: &Ctx) -> Vec<(String, String)> {
        let server = &ctx.rt.cfg.server;
        let ours = [
            server.api_key_header.as_str(),
            server.consumer_header.as_str(),
            crate::fastcore::CONSUMER_AUTH_HEADER,
            "x-request-id",
            "x-forwarded-for",
            "x-forwarded-proto",
            "traceparent",
            "tracestate",
            crate::signing::HEADER,
        ];
        // Nor the maintenance bypass headers.
        let bypass = bypass_headers(ctx);
        let req = session.req_header();
        let strip_auth = ctx.route().is_some_and(RouteConfig::strips_authorization);
        let mut out: Vec<(String, String)> = req
            .headers
            .iter()
            .filter(|(n, _)| !(strip_auth && *n == http::header::AUTHORIZATION))
            .filter(|(n, _)| {
                let n = n.as_str().as_bytes();
                // `eq_hdr` takes `_` for `-`, so spoofed spellings go too.
                !ours.iter().any(|h| crate::fastcore::eq_hdr(n, h))
                    && !bypass.iter().any(|h| crate::fastcore::eq_hdr(n, h))
            })
            .filter_map(|(n, v)| Some((n.as_str().to_string(), v.to_str().ok()?.to_string())))
            .collect();
        let prev_xff = req
            .headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .filter(|v| !v.is_empty());
        if let Some(ip) = ctx.client_ip {
            out.push((
                "x-forwarded-for".into(),
                match prev_xff {
                    Some(p) => format!("{p}, {ip}"),
                    None => ip.to_string(),
                },
            ));
        }
        let https = session.digest().is_some_and(|d| d.ssl_digest.is_some());
        out.push((
            "x-forwarded-proto".into(),
            if https { "https" } else { "http" }.into(),
        ));
        out.push(("x-request-id".into(), ctx.request_id.clone()));
        if let Some(c) = &ctx.consumer {
            out.push((server.consumer_header.clone(), c.clone()));
            if let Some(a) = &ctx.consumer_auth {
                out.push((crate::fastcore::CONSUMER_AUTH_HEADER.into(), a.clone()));
            }
        }
        if let Some(t) = &ctx.trace {
            out.push(("traceparent".into(), t.traceparent()));
            if let Some(s) = &t.tracestate {
                out.push(("tracestate".into(), s.clone()));
            }
        }
        out
    }

    /// Reads an LLM route's body and checks it; `Ok(true)` when refused.
    /// The body stays in Pingora's replay buffer and goes upstream from it.
    /// Reads the body whole, with replay buffering on, so its digest can be
    /// signed; Pingora then sends it from that buffer.
    async fn read_for_signing(
        &self,
        session: &mut Session,
        ctx: &mut Ctx,
        max: usize,
    ) -> Result<bool> {
        let max = max.min(PINGORA_LLM_BODY);
        let Some(permit) = crate::signing::reserve_body(max) else {
            return self
                .respond_json(
                    session,
                    ctx,
                    503,
                    "busy",
                    "too many large requests are in progress; try again shortly",
                    &[("retry-after", "1".to_string())],
                )
                .await;
        };
        ctx.sign_permit = Some(permit);
        session.enable_retry_buffering();
        let mut body = ctx.read_body.take().unwrap_or_default();
        while let Some(chunk) = session.read_request_body().await? {
            body.extend_from_slice(&chunk);
            if body.len() > max {
                let message = format!("the request body is larger than {max} bytes");
                return self
                    .respond_json(session, ctx, 413, "body_too_large", &message, &[])
                    .await;
            }
        }
        ctx.body_digest = Some(crate::signing::content_digest(&body));
        ctx.signed_body_len = Some(body.len());
        Ok(false)
    }

    /// A terminated route's answer: its own body, or the gateway's JSON
    /// error. Always `true`: the request was answered.
    async fn terminated(
        &self,
        session: &mut Session,
        ctx: &mut Ctx,
        t: &crate::terminate::Terminator,
    ) -> Result<bool> {
        let Some((body, _)) = &t.body else {
            return self
                .respond_json(
                    session,
                    ctx,
                    t.status,
                    crate::terminate::OUTCOME,
                    crate::terminate::MESSAGE,
                    &t.extra(),
                )
                .await;
        };
        ctx.outcome = crate::terminate::OUTCOME;
        let headers = t.headers();
        let mut h = ResponseHeader::build(t.status, Some(headers.len() + ctx.cors.len() + 2))?;
        for (k, v) in headers {
            h.insert_header(k, v)?;
        }
        for (k, v) in &ctx.cors {
            h.insert_header(k.clone(), v.as_str())?;
        }
        h.insert_header("content-length", body.len().to_string())?;
        h.insert_header("x-request-id", ctx.request_id.as_str())?;
        // A HEAD answer has no body.
        let end = body.is_empty() || session.req_header().method == http::Method::HEAD;
        session.write_response_header(Box::new(h), end).await?;
        if !end {
            session
                .write_response_body(Some(Bytes::from(body.clone())), true)
                .await?;
        }
        Ok(true)
    }

    /// With `hmac_validate_body`: reads the body whole (up to the route's
    /// `max_body_bytes`, and what Pingora can replay) and compares it with
    /// the signed digest. `true`: it was refused. Later checks that read
    /// the body start from what was read here.
    async fn hmac_body_check(
        &self,
        session: &mut Session,
        ctx: &mut Ctx,
        want: [u8; 32],
    ) -> Result<bool> {
        let challenge = ctx
            .route()
            .map(RouteConfig::hmac_challenge)
            .unwrap_or_default();
        let refuse = |challenge: String| [("www-authenticate", challenge)];
        let bad = crate::hmacauth::Refusal::BadDigest;
        if session.is_upgrade_req() {
            // An upgrade's body is the tunnel, which can't be read whole.
            let req = session.req_header();
            let has_body = req.headers.contains_key("transfer-encoding")
                || req
                    .headers
                    .get("content-length")
                    .is_some_and(|v| v.as_bytes() != b"0");
            if has_body || want != crate::hmacauth::body_digest(b"") {
                crate::hmacauth::count_refusal(bad);
                return self
                    .respond_json(
                        session,
                        ctx,
                        401,
                        "unauthorized",
                        bad.message(),
                        &refuse(challenge),
                    )
                    .await;
            }
            return Ok(false);
        }
        let max = ctx
            .route()
            .and_then(|r| r.max_body_bytes)
            .map_or(crate::hmacauth::DEFAULT_MAX_BODY, |m| {
                usize::try_from(m).unwrap_or(usize::MAX)
            })
            .min(PINGORA_LLM_BODY);
        if ctx.sign_permit.is_none() {
            let Some(permit) = crate::signing::reserve_body(max) else {
                return self
                    .respond_json(
                        session,
                        ctx,
                        503,
                        "busy",
                        "too many large requests are in progress; try again shortly",
                        &[("retry-after", "1".to_string())],
                    )
                    .await;
            };
            ctx.sign_permit = Some(permit);
        }
        session.enable_retry_buffering();
        let mut body = ctx.read_body.take().unwrap_or_default();
        while let Some(chunk) = session.read_request_body().await? {
            body.extend_from_slice(&chunk);
            if body.len() > max {
                let message = format!("the request body is larger than {max} bytes");
                return self
                    .respond_json(session, ctx, 413, "body_too_large", &message, &[])
                    .await;
            }
        }
        if crate::hmacauth::body_digest(&body) != want {
            crate::hmacauth::count_refusal(bad);
            return self
                .respond_json(
                    session,
                    ctx,
                    401,
                    "unauthorized",
                    bad.message(),
                    &refuse(challenge),
                )
                .await;
        }
        ctx.read_body = Some(body);
        Ok(false)
    }

    /// Checks the request against the route's OpenAPI spec, reading a JSON
    /// body whole when the spec describes it. `true`: it was answered.
    async fn openapi_check(
        &self,
        session: &mut Session,
        ctx: &mut Ctx,
        v: &crate::openapi::Validator,
    ) -> Result<bool> {
        use crate::openapi::Verdict;
        let req = session.req_header();
        let headers = |n: &str| req.headers.get(n).and_then(|v| v.to_str().ok());
        let content_length = headers("content-length").and_then(|v| v.trim().parse::<u64>().ok());
        let chunked = req.headers.contains_key("transfer-encoding");
        let method = req.method.as_str().to_string();
        let path = req.uri.path().to_string();
        ctx.openapi_resp = v.response_check(&method, &path);
        let llm = ctx
            .rt
            .llm
            .as_ref()
            .is_some_and(|l| l.applies(&v.route, method.as_bytes()));
        let verdict = v.head(
            &crate::openapi::Head {
                method: &method,
                path: &path,
                query: req.uri.query(),
                headers: &headers,
                has_body: chunked || content_length.is_some_and(|n| n > 0),
            },
            if chunked {
                None
            } else {
                Some(content_length.unwrap_or(0))
            },
        );
        let content_type = headers("content-type").map(str::to_string);
        let (check, max) = match verdict {
            Verdict::Pass => return Ok(false),
            // An LLM route's body is read and checked by its own rules.
            Verdict::Body { .. } if llm || session.is_upgrade_req() => return Ok(false),
            Verdict::Body { check, max } => (check, max.min(PINGORA_LLM_BODY)),
            Verdict::Refuse(x) => {
                let extra: Vec<(&'static str, String)> =
                    x.allow.map(|a| ("allow", a)).into_iter().collect();
                return self
                    .respond_json(session, ctx, x.status, x.error, &x.message, &extra)
                    .await;
            }
        };
        session.enable_retry_buffering();
        let mut body = Vec::new();
        while let Some(chunk) = session.read_request_body().await? {
            body.extend_from_slice(&chunk);
            if body.len() > max {
                let message = format!("the request body is larger than {max} bytes");
                return self
                    .respond_json(session, ctx, 413, "body_too_large", &message, &[])
                    .await;
            }
        }
        if let Some(x) = v.body(&method, &path, &check, content_type.as_deref(), &body) {
            return self
                .respond_json(session, ctx, x.status, x.error, &x.message, &[])
                .await;
        }
        ctx.read_body = Some(body);
        Ok(false)
    }

    /// Works out the route's query transform, and reads a JSON body whole
    /// and rewrites it, for `request_body_filter` to send in place of the
    /// client's. `true`: it was answered (413 or 400).
    async fn transform_request(
        &self,
        session: &mut Session,
        ctx: &mut Ctx,
        t: &crate::transform::Transform,
    ) -> Result<bool> {
        // An HTTP/2 request may have a body without a length.
        let has_body = !session.is_body_empty();
        let req = session.req_header();
        let header = |n: &str| req.headers.get(n).and_then(|v| v.to_str().ok());
        let ip = ctx.client_ip.map(|i| i.to_string()).unwrap_or_default();
        let route = ctx.route().map_or("", |r| r.name.as_str());
        // A rule's `$header.<name>` never reads a maintenance bypass header,
        // which would put its value in what goes upstream.
        let bypass = bypass_headers(ctx);
        let rule_header = |n: &str| {
            if bypass
                .iter()
                .any(|b| crate::fastcore::eq_hdr(n.as_bytes(), b))
            {
                None
            } else {
                header(n)
            }
        };
        let env = t.env(
            &crate::shaping::Vars {
                consumer: ctx.consumer.as_deref(),
                client_ip: &ip,
                request_id: &ctx.request_id,
                route,
            },
            rule_header,
            req.uri.query(),
        );
        if t.has_query() {
            ctx.xform_query = Some(t.query(req.uri.query(), &env));
        }
        let content_length = header("content-length").and_then(|v| v.trim().parse::<u64>().ok());
        let wanted = has_body && t.request_wanted(header("content-type"));
        ctx.xform_env = Some(env);
        if !wanted {
            return Ok(false);
        }
        // Pingora sends a body read here from its replay buffer, which
        // holds at most this much.
        let max = t.request_max().min(PINGORA_LLM_BODY);
        let too_large = |ctx: &mut Ctx| {
            t.request_too_big();
            ctx.outcome = "body_too_large";
            format!("the request body is larger than {max} bytes")
        };
        if content_length.is_some_and(|n| n > max as u64) {
            let message = too_large(ctx);
            session.set_keepalive(None);
            return self
                .respond_json(session, ctx, 413, "body_too_large", &message, &[])
                .await;
        }
        session.enable_retry_buffering();
        let mut body = ctx.read_body.take().unwrap_or_default();
        while let Some(chunk) = session.read_request_body().await? {
            body.extend_from_slice(&chunk);
            if body.len() > max {
                let message = too_large(ctx);
                session.set_keepalive(None);
                return self
                    .respond_json(session, ctx, 413, "body_too_large", &message, &[])
                    .await;
            }
        }
        let env = ctx.xform_env.as_ref().expect("set above");
        match t.request_body(&body, env) {
            Ok(new) => {
                ctx.xform_body = Some(Bytes::from(new.clone()));
                // What reads the body whole next (signing, idempotency)
                // reads the rewritten one; an idempotency key is matched on
                // the client's own, as a rule may put in a value that
                // differs each time, such as `$request_id`.
                if ctx.route().is_some_and(|r| r.idempotency.is_some()) {
                    ctx.xform_client_body = Some(body);
                }
                ctx.read_body = Some(new);
                Ok(false)
            }
            Err(crate::transform::BodyError::Invalid(message)) => {
                self.respond_json(session, ctx, 400, "invalid_json", &message, &[])
                    .await
            }
            Err(crate::transform::BodyError::Busy) => {
                self.respond_json(
                    session,
                    ctx,
                    503,
                    "busy",
                    "too many large requests are in progress; try again shortly",
                    &[("retry-after", "1".to_string())],
                )
                .await
            }
        }
    }

    /// Looks a `GET` up in the response cache: `Ok(true)` when it was
    /// answered from it.
    async fn cache_lookup(
        &self,
        session: &mut Session,
        ctx: &mut Ctx,
        rule: &crate::cache::RouteCache,
    ) -> Result<bool> {
        let route = ctx.route().map_or(String::new(), |r| r.name.clone());
        let req = session.req_header();
        let headers = req
            .headers
            .iter()
            .filter_map(|(n, v)| Some((n.as_str().to_string(), v.to_str().ok()?.to_string())))
            .collect();
        let target = req.uri.path_and_query().map_or("/", |p| p.as_str());
        let caller = crate::cache::Caller {
            consumer: ctx.consumer.as_deref(),
            auth: ctx.consumer_auth.as_deref(),
            unnamed: ctx.route().is_some_and(|r| r.auth == AuthMode::Ext) && ctx.consumer.is_none(),
        };
        let Some(mut fill) =
            crate::cache::fill(rule, &route, request_host(req), target, &caller, headers)
        else {
            self.shared.cache.bypassed(&route);
            return Ok(false);
        };
        match self.shared.cache.lookup(&fill, Instant::now()) {
            crate::cache::Lookup::Hit(e) => {
                self.send_cached(session, ctx, &e, false).await?;
                Ok(true)
            }
            crate::cache::Lookup::Miss(stale) => {
                fill.stale = stale;
                ctx.cache = Some(fill);
                Ok(false)
            }
        }
    }

    /// Sends a kept answer: fresh, or expired because the upstream failed.
    async fn send_cached(
        &self,
        session: &mut Session,
        ctx: &mut Ctx,
        e: &crate::cache::Entry,
        stale: bool,
    ) -> Result<()> {
        ctx.outcome = if stale { "cache_stale" } else { "cache_hit" };
        let shape = ctx.route.and_then(|i| ctx.rt.shapes[i].as_ref());
        // Pingora's own module compresses, when the route asks.
        let (headers, body) =
            crate::cache::answer(e, if stale { "STALE" } else { "HIT" }, shape, None);
        let mut h = ResponseHeader::build(e.status, Some(headers.len() + 3))?;
        for (k, v) in headers {
            h.append_header(k, v)?;
        }
        for (k, v) in &ctx.cors {
            h.insert_header(k.clone(), v.as_str())?;
        }
        h.insert_header("content-length", body.len().to_string())?;
        h.insert_header("x-request-id", ctx.request_id.as_str())?;
        let end = body.is_empty();
        session.write_response_header(Box::new(h), end).await?;
        if !end {
            session
                .write_response_body(Some(Bytes::from(body)), true)
                .await?;
        }
        Ok(())
    }

    /// A request with an idempotency key: reads its body whole, then sends
    /// it on as a first request, answers it from the first one, or refuses
    /// it. Also does `read_for_signing`'s work, as the body is read once.
    async fn idempotency(
        &self,
        session: &mut Session,
        ctx: &mut Ctx,
        i: &crate::config::Idempotency,
        key: &str,
    ) -> Result<bool> {
        use crate::idempotency::Begin;
        let rt = Arc::clone(&ctx.rt);
        let sign = ctx
            .upstream_name()
            .and_then(|n| rt.cfg.upstream(n))
            .filter(|u| u.sign_body);
        let max = sign
            .map_or(i.max_body_bytes, |u| {
                u.sign_body_max_bytes.min(i.max_body_bytes)
            })
            .min(PINGORA_LLM_BODY);
        session.enable_retry_buffering();
        let mut body = ctx.read_body.take().unwrap_or_default();
        while let Some(chunk) = session.read_request_body().await? {
            body.extend_from_slice(&chunk);
            if body.len() > max {
                let message = format!("the request body is larger than {max} bytes");
                return self
                    .respond_json(session, ctx, 413, "body_too_large", &message, &[])
                    .await;
            }
        }
        if sign.is_some() {
            ctx.body_digest = Some(crate::signing::content_digest(&body));
            ctx.signed_body_len = Some(body.len());
        }
        let req = session.req_header();
        let target = req.uri.path_and_query().map_or("/", |p| p.as_str());
        // The client's body, before the route's transform.
        let client_body = ctx.xform_client_body.take();
        let fp = crate::idempotency::fingerprint(
            req.method.as_str(),
            target,
            client_body.as_deref().unwrap_or(&body),
        );
        let route = ctx.route().map_or("", |r| r.name.as_str());
        let scope = match (&ctx.consumer, &ctx.consumer_auth) {
            (Some(c), Some(how)) => format!("{route}|{how}:{c}"),
            (Some(c), None) => format!("{route}|{c}"),
            _ => format!(
                "{route}|ip:{}",
                ctx.forwarded_ip
                    .or(ctx.client_ip)
                    .map(|ip| ip.to_string())
                    .unwrap_or_default()
            ),
        };
        let ttl = std::time::Duration::from_secs(i.ttl_secs);
        let (status, error, message) = match self
            .shared
            .idempotency
            .begin_fleet(&scope, key, fp, ttl, i.max_keys_per_caller)
            .await
        {
            Begin::Go(t) => {
                ctx.idem = Some(crate::idempotency::Recorder::new(t, i.max_body_bytes));
                return Ok(false);
            }
            Begin::Replay(a) => {
                ctx.outcome = "idempotent_replay";
                let mut h = ResponseHeader::build(a.status, Some(a.headers.len() + 3))?;
                for (k, v) in &a.headers {
                    h.append_header(k.clone(), v.as_str())?;
                }
                h.insert_header(crate::idempotency::REPLAYED, "true")?;
                h.insert_header("content-length", a.body.len().to_string())?;
                h.insert_header("x-request-id", ctx.request_id.as_str())?;
                let end = a.body.is_empty();
                session.write_response_header(Box::new(h), end).await?;
                if !end {
                    session
                        .write_response_body(Some(Bytes::from(a.body.clone())), true)
                        .await?;
                }
                return Ok(true);
            }
            Begin::InProgress => (
                409,
                "idempotency_key_in_use",
                "a request with this idempotency key is still in progress; retry later",
            ),
            Begin::Unknown => (
                409,
                "idempotency_outcome_unknown",
                "a request with this idempotency key reached the upstream but its answer was lost, \
                 so it may have been carried out; check before retrying with a new key",
            ),
            Begin::Mismatch => (
                422,
                "idempotency_key_reused",
                "this idempotency key was used for a different request",
            ),
            Begin::CallerFull => (
                429,
                "idempotency_keys_exhausted",
                "you hold the most idempotency keys this route allows; retry once older ones expire",
            ),
            Begin::Full => (
                503,
                "idempotency_store_full",
                "the gateway holds the most idempotency keys it can; retry shortly",
            ),
        };
        let retry = [("retry-after", "60".to_string())];
        let extra: &[(&'static str, String)] = if matches!(status, 429 | 503) {
            &retry
        } else {
            &[]
        };
        self.respond_json(session, ctx, status, error, message, extra)
            .await
    }

    async fn llm_check(
        &self,
        session: &mut Session,
        ctx: &mut Ctx,
        llm: &crate::llm::Llm,
    ) -> Result<bool> {
        let Some(permit) = llm.reserve_body() else {
            return self
                .respond_json(
                    session,
                    ctx,
                    503,
                    "busy",
                    "too many large requests are in progress; try again shortly",
                    &[("retry-after", "1".to_string())],
                )
                .await;
        };
        ctx.llm_permit = Some(permit);
        let max = llm.max_body_bytes().min(PINGORA_LLM_BODY);
        session.enable_retry_buffering();
        let mut body = ctx.read_body.take().unwrap_or_default();
        while let Some(chunk) = session.read_request_body().await? {
            body.extend_from_slice(&chunk);
            if body.len() > max {
                let message = format!("the request body is larger than {max} bytes");
                return self
                    .respond_json(session, ctx, 413, "body_too_large", &message, &[])
                    .await;
            }
        }
        let req = session.req_header();
        let headers: Vec<(&str, &str)> = req
            .headers
            .iter()
            .filter_map(|(n, v)| Some((n.as_str(), v.to_str().ok()?)))
            .collect();
        let (route_name, route_upstream) = ctx
            .route()
            .map(|r| (r.name.clone(), r.upstream.clone()))
            .ok_or_else(|| Error::explain(InternalError, "no route in context"))?;
        let ip = ctx.client_ip.map(|i| i.to_string()).unwrap_or_default();
        // One budget name space per way of proving who you are, so a
        // token's subject never shares an API key's budget.
        let who = ctx
            .consumer
            .as_ref()
            .map(|name| match ctx.consumer_auth.as_deref() {
                Some("api_key") | None => name.clone(),
                Some(auth) => format!("{auth}:{name}"),
            });
        let rt = Arc::clone(&ctx.rt);
        let available = |name: &str| crate::fastcore::upstream_available(&rt, name);
        let decision = llm.check(&crate::llm::LlmRequest {
            route: &route_name,
            consumer: who.as_deref(),
            client_ip: &ip,
            method: req.method.as_str(),
            path: req.uri.path(),
            headers: &headers,
            body: &body,
            available: &available,
        });
        match decision {
            crate::llm::Decision::Refuse {
                status,
                error,
                message,
                retry_after,
            } => {
                let extra: Vec<(&'static str, String)> = retry_after
                    .map(|s| vec![("retry-after", s.to_string())])
                    .unwrap_or_default();
                self.respond_json(session, ctx, status, error, &message, &extra)
                    .await
            }
            crate::llm::Decision::Respond {
                status,
                headers,
                body,
                outcome,
            } => {
                ctx.outcome = outcome;
                let mut h = ResponseHeader::build(status, Some(headers.len() + 2))?;
                for (k, v) in headers {
                    h.insert_header(k, v)?;
                }
                h.insert_header("content-length", body.len().to_string())?;
                h.insert_header("x-request-id", ctx.request_id.as_str())?;
                session.write_response_header(Box::new(h), false).await?;
                session
                    .write_response_body(Some(Bytes::from(body)), true)
                    .await?;
                Ok(true)
            }
            crate::llm::Decision::Allow {
                upstream,
                set_headers,
                body: redacted,
                ticket,
            } => {
                ctx.llm = Some(ticket);
                ctx.llm_upstream = upstream.filter(|u| *u != route_upstream);
                ctx.llm_headers = set_headers;
                ctx.llm_body_len = redacted.as_ref().map_or(body.len(), Vec::len);
                let signs_body = ctx
                    .upstream_name()
                    .and_then(|n| rt.cfg.upstream(n))
                    .is_some_and(|u| u.sign_body);
                if signs_body {
                    let sent: &[u8] = redacted.as_deref().unwrap_or(&body);
                    ctx.body_digest = Some(crate::signing::content_digest(sent));
                }
                ctx.llm_body = redacted.map(Bytes::from);
                Ok(false)
            }
        }
    }
}

#[async_trait]
impl ProxyHttp for Gateway {
    type CTX = Ctx;

    fn new_ctx(&self) -> Ctx {
        Ctx {
            rt: self.shared.current(),
            start: Instant::now(),
            request_id: String::new(),
            route: None,
            consumer: None,
            consumer_auth: None,
            rate: None,
            client_ip: None,
            outcome: "proxied",
            trace: None,
            target: None,
            llm: None,
            llm_upstream: None,
            llm_headers: Vec::new(),
            llm_body_len: 0,
            llm_body: None,
            body_digest: None,
            signed_body_len: None,
            llm_permit: None,
            sign_permit: None,
            plugin: None,
            origin: None,
            cors: Vec::new(),
            body_seen: 0,
            tried: Vec::new(),
            retries_left: None,
            forwarded_ip: None,
            in_flight: None,
            answered: false,
            canary: false,
            mirrored: false,
            idem: None,
            read_body: None,
            hmac_digest: None,
            openapi_resp: None,
            openapi_tap: None,
            cache: None,
            cache_rec: None,
            grpc: false,
            grpc_status: None,
            auth_error: None,
            web: None,
            web_content_type: String::new(),
            web_bridge: false,
            web_text: None,
            web_answer: None,
            logged_status: None,
            xform_env: None,
            xform_query: None,
            xform_body: None,
            xform_hold: None,
            xform_client_body: None,
        }
    }

    /// Turns on Pingora's response compression for a route that compresses,
    /// before its compression module reads `accept-encoding`.
    async fn early_request_filter(&self, session: &mut Session, ctx: &mut Ctx) -> Result<()> {
        let req = session.req_header();
        if let RouteMatch::Found(i) =
            ctx.rt
                .router
                .find(request_host(req), req.method.as_str(), req.uri.path())
            && ctx.rt.shapes[i].as_ref().is_some_and(|s| s.has_compress())
            && let Some(c) = session
                .downstream_modules_ctx
                .get_mut::<pingora::modules::http::compression::ResponseCompression>()
        {
            // Gzip only: Pingora 0.9 ends a brotli stream without its last
            // block, which clients can't decode.
            c.adjust_algorithm_level(pingora::protocols::http::compression::Algorithm::Gzip, 6);
        }
        Ok(())
    }

    /// Runs before any upstream work. Returning `Ok(true)` means the gateway
    /// already answered the client.
    async fn request_filter(&self, session: &mut Session, ctx: &mut Ctx) -> Result<bool> {
        ctx.client_ip = client_ip(session);
        let rt = Arc::clone(&ctx.rt);
        let req = session.req_header();
        let content_type = req.headers.get(http::header::CONTENT_TYPE);
        ctx.grpc = content_type.is_some_and(|v| crate::grpc::is_grpc(v.as_bytes()));
        ctx.web = content_type.and_then(|v| crate::grpc::web_kind(v.as_bytes()));
        if ctx.web.is_some() {
            // Refusals go out as gRPC-Web reads them.
            ctx.grpc = true;
            ctx.web_content_type = content_type
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
        }
        ctx.request_id = req
            .headers
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .filter(|v| valid_request_id(v))
            .map(str::to_string)
            .unwrap_or_else(new_request_id);
        if let Some(t) = otel::tracer() {
            let mut incoming = otel::Incoming::default();
            for v in req.headers.get_all("traceparent") {
                incoming.traceparent(v.as_bytes());
            }
            for v in req.headers.get_all("tracestate") {
                incoming.tracestate(v.as_bytes());
            }
            ctx.trace = Some(t.start(incoming));
        }

        // The same framing checks as the core engine and NGINX, against
        // request smuggling. Pingora on its own accepts some of these.
        if let Some(problem) = framing_problem(req, !session.is_http2()) {
            session.set_keepalive(None);
            return self
                .respond_json(session, ctx, 400, "bad_request", problem, &[])
                .await;
        }

        let path = req.uri.path();
        // Route only on a path the upstream cannot read another way.
        if let Some(problem) = router::path_problem(path) {
            return self
                .respond_json(session, ctx, 400, "bad_request", problem, &[])
                .await;
        }
        let is_health = path == rt.cfg.server.health_path;
        let found = rt.router.find(request_host(req), req.method.as_str(), path);
        if is_health {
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
        if let Some(answer) = crate::certs::challenge_answer(path) {
            // The certificate authority checking that this gateway serves
            // the domain (ACME HTTP-01).
            ctx.outcome = "acme_challenge";
            let body = Bytes::from(answer);
            let mut h = ResponseHeader::build(200, Some(3))?;
            h.insert_header("content-type", "text/plain")?;
            h.insert_header("content-length", body.len().to_string())?;
            h.insert_header("x-request-id", ctx.request_id.as_str())?;
            session.write_response_header(Box::new(h), false).await?;
            session.write_response_body(Some(body), true).await?;
            return Ok(true);
        }
        let preflight_method = req
            .headers
            .get("access-control-request-method")
            .and_then(|v| v.to_str().ok())
            .filter(|_| req.method == http::Method::OPTIONS);
        let index = match found {
            RouteMatch::Found(i) => i,
            // A CORS preflight asks about another method: it belongs to the
            // route that method would reach.
            RouteMatch::MethodNotAllowed
                if let Some(m) = preflight_method
                    && let RouteMatch::Found(i) =
                        rt.router.find(request_host(req), m.trim(), path)
                    && rt.shapes[i].as_ref().is_some_and(|s| s.has_cors()) =>
            {
                i
            }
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
        let route = &rt.cfg.routes[index];
        // The client's address: the peer, or read past trusted proxies.
        let client = ctx.client_ip.map(|peer| {
            crate::iplist::client_ip(
                peer,
                session
                    .req_header()
                    .headers
                    .get_all("x-forwarded-for")
                    .iter()
                    .map(|v| v.as_bytes()),
                &rt.trusted_proxies,
            )
        });
        ctx.forwarded_ip = client;
        let limit_ip = client.map(crate::iplist::limit_ip).unwrap_or_default();
        // A client blocked after an attack, on this route's project or on
        // every route. Health checks and ACME still pass.
        if let Some(ip) = client
            && let Some(secs) =
                self.shared
                    .attacks
                    .blocked_for(ip, &route.project, access_log::now_ms())
        {
            return self
                .respond_json(
                    session,
                    ctx,
                    403,
                    "blocked",
                    "this address is blocked after an attack; try again later",
                    &[("retry-after", secs.to_string())],
                )
                .await;
        }
        if let Some(rules) = &rt.ip_rules[index]
            && !rules.admits(client)
        {
            return self
                .respond_json(
                    session,
                    ctx,
                    403,
                    "forbidden",
                    "this address may not use this route",
                    &[],
                )
                .await;
        }
        // A limit per address before any sign-in, so failed ones count too.
        if let Some(limit) = &route.ip_rate_limit {
            let d = self
                .shared
                .limiter
                .check(&format!("{}|pre-ip:{limit_ip}", route.name), limit);
            if !d.allowed {
                return self
                    .respond_json(
                        session,
                        ctx,
                        429,
                        "rate_limited",
                        "too many requests",
                        &d.refusal_headers(),
                    )
                    .await;
            }
        }

        // Request shaping that needs no sign-in: redirects, CORS preflights
        // and the body size limit.
        if let Some(s) = rt.shapes[index].as_ref() {
            let req = session.req_header();
            let header = |n: &str| req.headers.get(n).and_then(|v| v.to_str().ok());
            let origin = header("origin").filter(|_| s.has_cors());
            let https = session.digest().is_some_and(|d| d.ssl_digest.is_some());
            let early = s.early(&crate::shaping::Incoming {
                method: req.method.as_str(),
                path: req.uri.path(),
                query: req.uri.query(),
                host: request_host(req),
                https,
                origin,
                preflight_method: header("access-control-request-method"),
                preflight_headers: header("access-control-request-headers"),
            });
            let cors = origin.map(|o| s.cors_headers(o)).unwrap_or_default();
            ctx.origin = origin.map(str::to_string);
            let too_large = s.max_body().filter(|max| {
                header("content-length")
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .is_some_and(|n| n > *max)
            });
            if let Some(a) = early {
                ctx.outcome = if a.status == 204 || a.status == 403 {
                    "cors_preflight"
                } else {
                    "redirect"
                };
                let mut h = ResponseHeader::build(a.status, Some(a.headers.len() + 2))?;
                for (k, v) in &a.headers {
                    h.append_header(k.clone(), v.as_str())?;
                }
                h.insert_header("content-length", a.body.len().to_string())?;
                h.insert_header("x-request-id", ctx.request_id.as_str())?;
                let end = a.body.is_empty();
                session.write_response_header(Box::new(h), end).await?;
                if !end {
                    session
                        .write_response_body(Some(Bytes::from(a.body)), true)
                        .await?;
                }
                return Ok(true);
            }
            // From here on, the gateway's own answers to an allowed origin
            // carry CORS headers, so the browser's script can read them.
            ctx.cors = cors;
            if let Some(max) = too_large {
                session.set_keepalive(None);
                let message = format!("the request body is larger than {max} bytes");
                return self
                    .respond_json(session, ctx, 413, "body_too_large", &message, &[])
                    .await;
            }
        }

        // A terminated route (maintenance) answers here, without its
        // upstream, unless the client is one let through by address or
        // secret header.
        if let Some(t) = rt.terminate[index].as_deref() {
            let header = t
                .header_name()
                .and_then(|n| session.req_header().headers.get(n))
                .map(|v| v.as_bytes());
            if t.stops(client, header) {
                return self.terminated(session, ctx, t).await;
            }
        }
        // Bot rules, before any sign-in.
        if let Some(bots) = rt.bots[index].as_ref()
            && bots
                .refuses(
                    session
                        .req_header()
                        .headers
                        .get("user-agent")
                        .map(|v| v.as_bytes()),
                )
                .is_some()
        {
            return self
                .respond_json(
                    session,
                    ctx,
                    403,
                    crate::bots::ERROR,
                    crate::bots::MESSAGE,
                    &[],
                )
                .await;
        }

        let mut consumer_limit = None;
        // The signed-in consumer's groups, for the route's group lists.
        let mut consumer_groups: &[String] = &[];
        let mut jwt_groups = Vec::new();
        if route.auth.reads_authorization()
            && session
                .req_header()
                .headers
                .get_all("authorization")
                .iter()
                .nth(1)
                .is_some()
        {
            return self
                .respond_json(
                    session,
                    ctx,
                    400,
                    "bad_request",
                    crate::config::TWO_AUTHORIZATION,
                    &[],
                )
                .await;
        }
        if route.auth == AuthMode::ApiKey {
            let presented = session
                .req_header()
                .headers
                .get(rt.cfg.server.api_key_header.as_str())
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            match rt.keys.authenticate(presented) {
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
                    ctx.consumer_auth = Some("api_key".into());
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
                    ctx.consumer_auth = Some("api_key".into());
                    consumer_limit = c.rate_limit;
                    consumer_groups = &c.groups;
                }
            }
        }
        let mut rate_who: Option<String> = None;
        if route.auth == AuthMode::Jwt {
            let header = session
                .req_header()
                .headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            match rt
                .jwt
                .verify(crate::jwt::bearer(header), &route.jwt_issuers)
            {
                Err(why) => {
                    return self
                        .respond_json(
                            session,
                            ctx,
                            401,
                            "unauthorized",
                            why,
                            &[(
                                "www-authenticate",
                                "Bearer error=\"invalid_token\"".to_string(),
                            )],
                        )
                        .await;
                }
                Ok(s) if !s.may_call(&route.name) => {
                    ctx.consumer_auth = Some(format!("jwt:{}", s.issuer));
                    ctx.consumer = Some(s.name);
                    return self
                        .respond_json(
                            session,
                            ctx,
                            403,
                            "forbidden",
                            "this token's issuer may not call this route",
                            &[],
                        )
                        .await;
                }
                Ok(s) => {
                    rate_who = Some(format!("jwt:{}:{}", s.issuer, s.name));
                    ctx.consumer_auth = Some(format!("jwt:{}", s.issuer));
                    ctx.consumer = Some(s.name);
                    consumer_limit = s.rate_limit;
                    jwt_groups = s.groups;
                }
            }
        }

        if route.auth == AuthMode::Mtls {
            let print = session
                .digest()
                .and_then(|d| d.ssl_digest.as_ref())
                .map(|d| d.cert_digest.clone())
                .filter(|d| !d.is_empty());
            match rt.client_certs.find(print.as_deref()) {
                None => {
                    return self
                        .respond_json(
                            session,
                            ctx,
                            401,
                            "unauthorized",
                            "this route needs a known client certificate",
                            &[],
                        )
                        .await;
                }
                Some(k) if !k.may_call(&route.name) => {
                    ctx.consumer = Some(k.name.clone());
                    ctx.consumer_auth = Some("mtls".into());
                    return self
                        .respond_json(
                            session,
                            ctx,
                            403,
                            "forbidden",
                            "this client certificate may not call this route",
                            &[],
                        )
                        .await;
                }
                Some(k) => {
                    rate_who = Some(format!("cert:{}", k.name));
                    ctx.consumer = Some(k.name.clone());
                    ctx.consumer_auth = Some("mtls".into());
                    consumer_limit = k.rate_limit;
                    consumer_groups = &k.groups;
                }
            }
        }

        if route.auth == AuthMode::Basic {
            let header = session
                .req_header()
                .headers
                .get("authorization")
                .map(|v| v.as_bytes());
            match rt.basic.authenticate(header, &|| limit_ip.clone()).await {
                Err(crate::auth::BasicRefusal::Busy) => {
                    return self
                        .respond_json(
                            session,
                            ctx,
                            503,
                            "busy",
                            crate::auth::BasicRefusal::Busy.message(),
                            &[("retry-after", "1".to_string())],
                        )
                        .await;
                }
                Err(why) => {
                    return self
                        .respond_json(
                            session,
                            ctx,
                            401,
                            "unauthorized",
                            why.message(),
                            &[("www-authenticate", route.basic_challenge())],
                        )
                        .await;
                }
                Ok(k) if !k.may_call(&route.name) => {
                    ctx.consumer = Some(k.name.clone());
                    ctx.consumer_auth = Some("basic".into());
                    return self
                        .respond_json(
                            session,
                            ctx,
                            403,
                            "forbidden",
                            "this user may not call this route",
                            &[],
                        )
                        .await;
                }
                Ok(k) => {
                    rate_who = Some(format!("basic:{}", k.name));
                    ctx.consumer = Some(k.name.clone());
                    ctx.consumer_auth = Some("basic".into());
                    consumer_limit = k.rate_limit;
                    consumer_groups = &k.groups;
                }
            }
        }
        if route.auth == AuthMode::Hmac {
            let checked = {
                let req = session.req_header();
                // HTTP/2's `:authority` is the host here, as routing sees it.
                let host = request_host(req);
                let value_of = |n: &str| -> Option<String> {
                    if n == "host" {
                        return Some(host.to_string());
                    }
                    let mut out: Option<String> = None;
                    for v in req.headers.get_all(n) {
                        // Not UTF-8: not signed text (a lossy decode would
                        // let two different values sign the same).
                        let v = std::str::from_utf8(v.as_bytes()).ok()?;
                        match &mut out {
                            Some(o) => {
                                o.push_str(", ");
                                o.push_str(v.trim());
                            }
                            None => out = Some(v.trim().to_string()),
                        }
                    }
                    out
                };
                rt.hmac.verify(
                    &crate::hmacauth::Request {
                        authorization: req.headers.get("authorization").map(|v| v.as_bytes()),
                        method: req.method.as_str(),
                        target: req.uri.path_and_query().map_or("/", |p| p.as_str()),
                        value_of: &value_of,
                        clock_skew_secs: route.hmac_skew(rt.cfg.hmac_auth.as_ref()),
                        validate_body: route.hmac_validate_body,
                        now: crate::hmacauth::now_secs(),
                    },
                    &self.shared.hmac_replay,
                )
            };
            match checked {
                Err(crate::hmacauth::Refusal::Busy) => {
                    return self
                        .respond_json(
                            session,
                            ctx,
                            503,
                            "busy",
                            crate::hmacauth::Refusal::Busy.message(),
                            &[("retry-after", "1".to_string())],
                        )
                        .await;
                }
                Err(why) => {
                    return self
                        .respond_json(
                            session,
                            ctx,
                            401,
                            "unauthorized",
                            why.message(),
                            &[("www-authenticate", route.hmac_challenge())],
                        )
                        .await;
                }
                Ok(v) => {
                    ctx.consumer = Some(v.consumer.name.clone());
                    ctx.consumer_auth = Some("hmac".into());
                    if !v.consumer.may_call(&route.name) {
                        return self
                            .respond_json(
                                session,
                                ctx,
                                403,
                                "forbidden",
                                "this credential may not call this route",
                                &[],
                            )
                            .await;
                    }
                    rate_who = Some(format!("hmac:{}", v.consumer.name));
                    consumer_limit = v.consumer.rate_limit;
                    consumer_groups = &v.consumer.groups;
                    ctx.hmac_digest = v.digest;
                }
            }
        }
        if route.auth == AuthMode::Ext {
            let Some(svc) = rt.route_ext_auth[index].clone() else {
                return self
                    .respond_json(
                        session,
                        ctx,
                        500,
                        "internal_error",
                        "the route's ext_auth service is missing",
                        &[],
                    )
                    .await;
            };
            let https = session.digest().is_some_and(|d| d.ssl_digest.is_some());
            let req = session.req_header();
            let peer = ctx.client_ip.map(|i| i.to_string()).unwrap_or_default();
            // The first x-forwarded-for, as upstream_request_filter extends.
            let forwarded_for = crate::extauth::forwarded_for(
                req.headers
                    .get("x-forwarded-for")
                    .filter(|v| v.to_str().is_ok())
                    .map(|v| v.as_bytes()),
                &peer,
            );
            let client = ctx
                .forwarded_ip
                .map_or_else(|| peer.clone(), |a| a.to_string());
            let target = req.uri.path_and_query().map(|p| p.as_str()).unwrap_or("/");
            let check = crate::extauth::Request {
                method: req.method.as_str(),
                target,
                host: request_host(req),
                https,
                forwarded_for: &forwarded_for,
                client: &client,
                request_id: &ctx.request_id,
                headers: req
                    .headers
                    .iter()
                    .map(|(n, v)| (n.as_str().as_bytes(), v.as_bytes()))
                    .filter(|(n, _)| svc.forwards(n))
                    .collect(),
            };
            let (verdict, why) = svc.check(&check).await;
            if why.is_some() {
                ctx.auth_error = why;
            }
            match verdict {
                crate::extauth::Verdict::Allow(a) => {
                    if let Some(name) = &a.consumer {
                        rate_who = Some(format!("ext:{}:{name}", svc.name()));
                        ctx.consumer = Some(name.clone());
                        ctx.consumer_auth = Some(format!("ext:{}", svc.name()));
                    }
                    ctx.plugin = Some(svc.action(&a));
                }
                crate::extauth::Verdict::Deny(d) => {
                    ctx.outcome = d.outcome();
                    let mut h = ResponseHeader::build(d.status, Some(d.headers.len() + 3))?;
                    for (k, v) in d.headers.iter().chain(&ctx.cors) {
                        h.append_header(k.clone(), v.as_str())?;
                    }
                    // A HEAD answer has no body.
                    let body: &[u8] = if session.req_header().method == http::Method::HEAD {
                        &[]
                    } else {
                        &d.body
                    };
                    h.insert_header("content-length", body.len().to_string())?;
                    h.insert_header("x-request-id", ctx.request_id.as_str())?;
                    let end = body.is_empty();
                    session.write_response_header(Box::new(h), end).await?;
                    if !end {
                        session
                            .write_response_body(Some(Bytes::copy_from_slice(body)), true)
                            .await?;
                    }
                    return Ok(true);
                }
                crate::extauth::Verdict::Unavailable => {
                    return self
                        .respond_json(
                            session,
                            ctx,
                            503,
                            "auth_unavailable",
                            "the authorization service could not be reached",
                            &[],
                        )
                        .await;
                }
            }
        }

        if route.auth == AuthMode::OAuth {
            let Some(svc) = rt.route_oauth[index].clone() else {
                return self
                    .respond_json(
                        session,
                        ctx,
                        500,
                        "internal_error",
                        "the route's oauth_introspection endpoint is missing",
                        &[],
                    )
                    .await;
            };
            let header = session
                .req_header()
                .headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            match svc.check(crate::jwt::bearer(header)).await {
                crate::introspect::Outcome::Allow(t) => {
                    rate_who = Some(format!("oauth:{}:{}", svc.name(), t.consumer));
                    ctx.consumer = Some(t.consumer.clone());
                    ctx.consumer_auth = Some(format!("oauth:{}", svc.name()));
                    // Groups from the answer's groups_claim, as for a JWT.
                    jwt_groups = t.groups.clone();
                    ctx.plugin = Some(svc.action(&t));
                }
                crate::introspect::Outcome::Refuse(r) => {
                    if r.consumer.is_some() {
                        ctx.consumer = r.consumer;
                        ctx.consumer_auth = Some(format!("oauth:{}", svc.name()));
                    }
                    return self
                        .respond_json(
                            session,
                            ctx,
                            r.status,
                            r.error,
                            r.message,
                            &[("www-authenticate", r.challenge)],
                        )
                        .await;
                }
                crate::introspect::Outcome::Unavailable(why) => {
                    ctx.auth_error = Some(why);
                    return self
                        .respond_json(
                            session,
                            ctx,
                            503,
                            "auth_unavailable",
                            "the token introspection endpoint could not be reached",
                            &[],
                        )
                        .await;
                }
            }
        }
        // The route's consumer groups, once someone signed in: deny first.
        if !jwt_groups.is_empty() {
            consumer_groups = &jwt_groups;
        }
        if let Err(why) =
            crate::auth::check_groups(consumer_groups, &route.allow_groups, &route.deny_groups)
        {
            return self
                .respond_json(session, ctx, 403, "forbidden", why, &[])
                .await;
        }

        let caller_limit = consumer_limit.or(rt.route_limits[index]);
        if caller_limit.is_some() || route.total_rate_limit.is_some() {
            let key = caller_limit.map(|_| {
                let who = match (&rate_who, &ctx.consumer) {
                    (Some(w), _) => w.clone(),
                    (None, Some(c)) => format!("key:{c}"),
                    (None, None) => format!("ip:{limit_ip}"),
                };
                format!("{}|{who}", route.name)
            });
            match crate::ratelimit::check_route(
                &self.shared.limiter,
                key.as_deref().zip(caller_limit.as_ref()),
                &route.name,
                route.total_rate_limit.as_ref(),
            ) {
                Ok(d) => ctx.rate = d,
                Err(d) => {
                    return self
                        .respond_json(
                            session,
                            ctx,
                            429,
                            "rate_limited",
                            "too many requests",
                            &d.refusal_headers(),
                        )
                        .await;
                }
            }
        }
        if rt.plugins.applies_to(&route.name) {
            let key_header = rt.cfg.server.api_key_header.as_str();
            let strip_auth = route.strips_authorization();
            // Nor a maintenance bypass header, under either spelling.
            let bypass = bypass_headers(ctx);
            let req = session.req_header();
            let headers: Vec<(String, String)> = req
                .headers
                .iter()
                .filter(|(n, _)| !crate::fastcore::eq_hdr(n.as_str().as_bytes(), key_header))
                .filter(|(n, _)| {
                    !bypass
                        .iter()
                        .any(|h| crate::fastcore::eq_hdr(n.as_str().as_bytes(), h))
                })
                .filter(|(n, _)| !(strip_auth && *n == http::header::AUTHORIZATION))
                .filter_map(|(n, v)| Some((n.as_str().to_string(), v.to_str().ok()?.to_string())))
                .collect();
            let ip = ctx.client_ip.map(|i| i.to_string()).unwrap_or_default();
            let action = Arc::clone(&rt.plugins)
                .on_request_away(crate::plugins::OwnedRequest {
                    method: req.method.as_str().to_string(),
                    path: req.uri.path().to_string(),
                    query: req.uri.query().map(str::to_string),
                    headers,
                    route: route.name.clone(),
                    consumer: ctx.consumer.clone(),
                    client_ip: ip,
                })
                .await;
            if let Some(a) = action.respond {
                ctx.outcome = "plugin";
                let mut h = ResponseHeader::build(a.status, Some(a.headers.len() + 2))?;
                for (k, v) in &a.headers {
                    if k != "x-request-id" {
                        h.append_header(k.clone(), v.as_str())?;
                    }
                }
                h.insert_header("content-length", a.body.len().to_string())?;
                h.insert_header("x-request-id", ctx.request_id.as_str())?;
                let end = a.body.is_empty();
                session.write_response_header(Box::new(h), end).await?;
                if !end {
                    session
                        .write_response_body(Some(Bytes::from(a.body)), true)
                        .await?;
                }
                return Ok(true);
            }
            // The plugin ran after ext_auth: where both set a header, its
            // value goes.
            ctx.plugin = Some(match ctx.plugin.take() {
                Some(ext) => crate::shaping::merge_request(ext, Some(action)),
                None => action,
            });
        }
        if let Some(s) = rt.shapes[index].as_ref().filter(|s| s.has_request_rules()) {
            let req = session.req_header();
            let ip = ctx.client_ip.map(|i| i.to_string()).unwrap_or_default();
            // Shaping never sees a maintenance bypass header, so no rule
            // can copy its value to another name.
            let bypass = bypass_headers(ctx);
            let headers = req
                .headers
                .iter()
                .filter(|(n, _)| {
                    !bypass
                        .iter()
                        .any(|h| crate::fastcore::eq_hdr(n.as_str().as_bytes(), h))
                })
                .filter_map(|(n, v)| Some((n.as_str(), v.to_str().ok()?)))
                .collect::<Vec<_>>();
            let a = s.request(
                &headers,
                &crate::shaping::Vars {
                    consumer: ctx.consumer.as_deref(),
                    client_ip: &ip,
                    request_id: &ctx.request_id,
                    route: &route.name,
                },
            );
            ctx.plugin = Some(crate::shaping::merge_request(a, ctx.plugin.take()));
        }
        if let Some(v) = rt.openapi[index].as_ref()
            && self.openapi_check(session, ctx, v).await?
        {
            return Ok(true);
        }
        // An `hmac_validate_body` route checks the client's own body, before
        // any transform rewrites it; the body stays in `ctx.read_body` for
        // the readers after.
        if let Some(want) = ctx.hmac_digest.take()
            && self.hmac_body_check(session, ctx, want).await?
        {
            return Ok(true);
        }
        // The route's query and JSON body transforms, after sign-in, the
        // OpenAPI check and plugins. Routes without any skip this.
        if let Some(t) = rt.transforms[index].as_ref()
            && !session.is_upgrade_req()
            && self.transform_request(session, ctx, t).await?
        {
            return Ok(true);
        }
        if let Some(c) = &route.canary
            && crate::fastcore::upstream_available(&rt, &c.upstream)
        {
            let req = session.req_header();
            let header = (!c.header.is_empty())
                .then(|| req.headers.get(c.header.as_str()).map(|v| v.as_bytes()))
                .flatten();
            let sticky = (!c.sticky_on.is_empty())
                .then(|| crate::balance::HashOn::parse(&c.sticky_on).ok())
                .flatten();
            let key = balance_key(sticky.as_ref(), req, ctx);
            ctx.canary = crate::balance::to_canary(c, header, &key);
        }
        if ctx.web.is_some()
            && route.grpc_web
            && ctx
                .upstream_name()
                .and_then(|n| rt.cfg.upstream(n))
                .is_some_and(|u| u.http2)
        {
            ctx.web_bridge = true;
            if ctx.web == Some(crate::grpc::Web::Text) {
                ctx.web_text = Some(crate::grpc::TextDecoder::default());
            }
        }
        if let Some(t) = rt.grpc_json[index].as_ref()
            && !session.is_upgrade_req()
        {
            return self.grpc_json(session, ctx, t).await;
        }
        if let Some(i) = &route.idempotency
            && i.methods
                .iter()
                .any(|m| m == session.req_header().method.as_str())
            && !session.is_upgrade_req()
        {
            let sent = session
                .req_header()
                .headers
                .get(i.header.as_str())
                .map(|v| v.as_bytes().trim_ascii().to_vec());
            match sent {
                Some(k) if crate::idempotency::valid_key(&k) => {
                    let key = String::from_utf8_lossy(&k).into_owned();
                    return self.idempotency(session, ctx, i, &key).await;
                }
                Some(_) => {
                    let message = format!("{} must be 1 to 255 visible ASCII characters", i.header);
                    return self
                        .respond_json(session, ctx, 400, "bad_idempotency_key", &message, &[])
                        .await;
                }
                None if i.required => {
                    let message = format!("this route needs an {} header", i.header);
                    return self
                        .respond_json(session, ctx, 400, "idempotency_key_required", &message, &[])
                        .await;
                }
                None => {}
            }
        }
        if let Some(rule) = &route.cache
            && session.req_header().method == http::Method::GET
            && !session.is_upgrade_req()
            && self.cache_lookup(session, ctx, rule).await?
        {
            return Ok(true);
        }
        if let Some(llm) = &rt.llm
            && llm.applies(&route.name, session.req_header().method.as_str().as_bytes())
        {
            return self.llm_check(session, ctx, llm).await;
        }
        if let Some(u) = ctx.upstream_name().and_then(|n| rt.cfg.upstream(n))
            && u.sign_body
            && !session.is_upgrade_req()
        {
            return self
                .read_for_signing(session, ctx, u.sign_body_max_bytes)
                .await;
        }
        Ok(false)
    }

    async fn upstream_peer(&self, session: &mut Session, ctx: &mut Ctx) -> Result<Box<HttpPeer>> {
        let rt = Arc::clone(&ctx.rt);
        let route = ctx
            .route()
            .ok_or_else(|| Error::explain(InternalError, "no route in context"))?;
        let name = ctx.upstream_name().unwrap_or(&route.upstream);
        let upstream = rt
            .cfg
            .upstream(name)
            .ok_or_else(|| Error::explain(InternalError, "route upstream missing"))?;
        let lb = rt
            .balancers
            .get(&upstream.name)
            .ok_or_else(|| Error::explain(InternalError, "upstream balancer missing"))?;
        if ctx.retries_left.is_none() {
            ctx.retries_left = Some(upstream.retries);
        }
        let key = balance_key(lb.hash_on(), session.req_header(), ctx);
        let addr = lb.pick_except(&key, &ctx.tried).ok_or_else(|| {
            ctx.outcome = "no_healthy_upstream";
            Error::explain(HTTPStatus(503), "no healthy upstream target")
        })?;
        ctx.target = Some(addr);
        // A retry ends the count on the target before.
        ctx.in_flight = lb.start(addr);
        let mut peer = HttpPeer::new(addr, upstream.tls, upstream.sni.clone());
        peer.options.connection_timeout = Some(upstream.connect_timeout());
        peer.options.total_connection_timeout = Some(upstream.connect_timeout());
        peer.options.read_timeout = Some(upstream.read_timeout());
        if upstream.http2 {
            // HTTP/2 only: by ALPN over TLS, h2c with prior knowledge
            // otherwise. Requests share each connection as streams.
            peer.options.set_http_version(2, 2);
            peer.options.max_h2_streams = H2_STREAMS_PER_CONNECTION;
        }
        Ok(Box::new(peer))
    }

    fn fail_to_connect(
        &self,
        _session: &mut Session,
        _peer: &HttpPeer,
        ctx: &mut Ctx,
        mut e: Box<Error>,
    ) -> Box<Error> {
        ctx.record_target(None);
        // Nothing reached the target, so any request may go to another.
        if ctx.take_retry() {
            e.set_retry(true);
        }
        e
    }

    fn error_while_proxy(
        &self,
        peer: &HttpPeer,
        session: &mut Session,
        e: Box<Error>,
        ctx: &mut Ctx,
        client_reused: bool,
    ) -> Box<Error> {
        let mut e = e.more_context(format!("Peer: {peer}"));
        // The target answered, and its answer did not fit the spec: no
        // other target is asked.
        if ctx.outcome == "response_not_in_spec" {
            e.set_retry(false);
            return e;
        }
        if !session.req_header().method.is_idempotent() || session.as_ref().retry_buffer_truncated()
        {
            e.set_retry(false);
        } else {
            e.retry.decide_reuse(client_reused);
        }
        // A failure before any answer counts against the target, unless
        // Pingora is only replacing a pooled connection the target closed.
        if !e.retry() && !ctx.answered {
            ctx.record_target(None);
        }
        // A fresh connection that failed before any answer: another target,
        // for requests safe to send twice.
        if !e.retry()
            && session.as_ref().response_written().is_none()
            && safe_to_resend(session.req_header())
            && ctx.take_retry()
        {
            e.set_retry(true);
        }
        e
    }

    /// A redacted LLM body goes out in place of the client's, whole, at
    /// the end of the request body (each try, if a target is retried).
    async fn request_body_filter(
        &self,
        _session: &mut Session,
        body: &mut Option<Bytes>,
        end_of_stream: bool,
        ctx: &mut Ctx,
    ) -> Result<()> {
        if let Some(b) = body.as_ref()
            && let Some(max) = ctx
                .route
                .and_then(|i| ctx.rt.shapes[i].as_ref())
                .and_then(|s| s.max_body())
        {
            ctx.body_seen += b.len() as u64;
            if ctx.body_seen > max {
                ctx.outcome = "body_too_large";
                return Err(Error::explain(
                    HTTPStatus(413),
                    "the request body is larger than the route allows",
                ));
            }
        }
        if let Some(new) = &ctx.llm_body {
            *body = end_of_stream.then(|| new.clone());
        } else if let Some(new) = &ctx.xform_body {
            // An empty piece is not sent: `None` would end the body early.
            *body = Some(if end_of_stream {
                new.clone()
            } else {
                Bytes::new()
            });
        }
        if let Some(d) = &mut ctx.web_text {
            let decoded = match body.as_ref() {
                Some(b) => d.feed(b).map_err(|m| Error::explain(HTTPStatus(400), m))?,
                None => Vec::new(),
            };
            if end_of_stream && !d.finished() {
                return Err(Error::explain(
                    HTTPStatus(400),
                    "the gRPC-Web text body ends partway through a group",
                ));
            }
            if body.is_some() {
                *body = Some(Bytes::from(decoded));
            }
        }
        Ok(())
    }

    async fn upstream_request_filter(
        &self,
        session: &mut Session,
        upstream_request: &mut RequestHeader,
        ctx: &mut Ctx,
    ) -> Result<()> {
        // A plugin's path replaces the request's, before the route's own
        // prefix is stripped; the query stays.
        if let Some(p) = ctx.plugin.as_ref().and_then(|a| a.path.as_ref()) {
            let pq = match upstream_request.uri.query() {
                Some(q) => format!("{p}?{q}"),
                None => p.clone(),
            };
            let uri = pq
                .parse()
                .map_err(|_| Error::explain(InternalError, "plugin path is not a valid URI"))?;
            upstream_request.set_uri(uri);
        }
        if let Some(route) = ctx.route()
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
        if let Some(s) = ctx.route.and_then(|i| ctx.rt.shapes[i].as_ref())
            && let Some(new) = s.rewrite(upstream_request.uri.path())
        {
            let new = new.map_err(|m| Error::explain(HTTPStatus(400), m))?;
            let pq = match upstream_request.uri.query() {
                Some(q) => format!("{new}?{q}"),
                None => new,
            };
            let uri = pq.parse().map_err(|_| {
                Error::explain(HTTPStatus(400), "rewritten path is not a valid URI")
            })?;
            upstream_request.set_uri(uri);
        }
        if let Some(q) = &ctx.xform_query {
            let path = upstream_request.uri.path();
            let pq = if q.is_empty() {
                path.to_string()
            } else {
                format!("{path}?{q}")
            };
            let uri = pq.parse().map_err(|_| {
                Error::explain(HTTPStatus(400), "transformed query is not a valid URI")
            })?;
            upstream_request.set_uri(uri);
        }
        // Never pass the client's key on, and never trust a client-sent
        // consumer header: the gateway alone sets it.
        let server = &ctx.rt.cfg.server;
        upstream_request.remove_header(server.api_key_header.as_str());
        upstream_request.remove_header(server.consumer_header.as_str());
        upstream_request.remove_header(crate::fastcore::CONSUMER_AUTH_HEADER);
        // A Basic route's password stays here unless the route passes it on.
        if ctx.route().is_some_and(RouteConfig::strips_authorization) {
            upstream_request.remove_header("authorization");
        }
        // So do the maintenance bypass headers (every route's and
        // `[maintenance]`'s), whether or not a route is terminated now
        // (their `_` spellings go with the spoofs below).
        let bypass = bypass_headers(ctx);
        for n in bypass {
            upstream_request.remove_header(n.as_str());
        }
        // Many upstreams read `x_consumer_name` as `x-consumer-name`, so the
        // underscore spellings of the headers the gateway sets go too.
        let spoofs: Vec<_> = upstream_request
            .headers
            .keys()
            .filter(|n| {
                let n = n.as_str().as_bytes();
                n.contains(&b'_')
                    && ([
                        server.api_key_header.as_str(),
                        server.consumer_header.as_str(),
                        "x-request-id",
                        "x-forwarded-for",
                        "x-forwarded-proto",
                        "traceparent",
                        "tracestate",
                        crate::signing::HEADER,
                        crate::fastcore::CONSUMER_AUTH_HEADER,
                    ]
                    .iter()
                    .any(|h| crate::fastcore::eq_hdr(n, h))
                        || bypass.iter().any(|h| crate::fastcore::eq_hdr(n, h)))
            })
            .cloned()
            .collect();
        for name in spoofs {
            upstream_request.remove_header(&name);
        }
        if let Some(a) = ctx.plugin.take() {
            // Each name under any spelling, `_` for `-` and any case, as
            // the core engine removes them: a client's `x_user_id` must
            // not reach an upstream that reads it as the `x-user-id` an
            // ext_auth answer or an introspected claim sets.
            let gone: Vec<_> = upstream_request
                .headers
                .keys()
                .filter(|h| {
                    let h = h.as_str().as_bytes();
                    a.remove_headers
                        .iter()
                        .chain(a.set_headers.iter().map(|(n, _)| n))
                        .any(|n| crate::fastcore::eq_hdr(h, n))
                })
                .cloned()
                .collect();
            for name in gone {
                upstream_request.remove_header(&name);
            }
            for (n, v) in a.set_headers {
                if !crate::fastcore::gateway_sets(
                    &n,
                    &server.api_key_header,
                    &server.consumer_header,
                ) {
                    upstream_request.insert_header(n, v)?;
                }
            }
        }
        if let Some(c) = &ctx.consumer {
            upstream_request.insert_header(server.consumer_header.clone(), c.as_str())?;
            if let Some(auth) = &ctx.consumer_auth {
                upstream_request
                    .insert_header(crate::fastcore::CONSUMER_AUTH_HEADER, auth.as_str())?;
            }
        }
        upstream_request.insert_header("x-request-id", ctx.request_id.as_str())?;
        if let Some(t) = &ctx.trace {
            upstream_request.remove_header("tracestate");
            upstream_request.insert_header("traceparent", t.traceparent())?;
            if let Some(state) = &t.tracestate {
                upstream_request.insert_header("tracestate", state.as_str())?;
            }
        }
        // HTTP/2 clients may split cookies over several headers; HTTP/1.1
        // upstreams expect one (RFC 9113, section 8.2.3).
        if session.is_http2() && upstream_request.headers.get_all("cookie").iter().count() > 1 {
            let joined = upstream_request
                .headers
                .get_all("cookie")
                .iter()
                .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
                .collect::<Vec<_>>()
                .join("; ");
            upstream_request.insert_header("cookie", joined)?;
        }

        if let Some(ip) = ctx.client_ip {
            let xff = match upstream_request
                .headers
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
            {
                Some(prev) if !prev.is_empty() => format!("{prev}, {ip}"),
                _ => ip.to_string(),
            };
            upstream_request.insert_header("x-forwarded-for", xff)?;
        }
        let proto = if session.digest().is_some_and(|d| d.ssl_digest.is_some()) {
            "https"
        } else {
            "http"
        };
        upstream_request.insert_header("x-forwarded-proto", proto)?;
        upstream_request.remove_header(crate::signing::HEADER);
        if let Some(n) = ctx
            .xform_body
            .as_ref()
            .map(Bytes::len)
            .or(ctx.signed_body_len)
        {
            upstream_request.remove_header("transfer-encoding");
            upstream_request.insert_header("content-length", n.to_string())?;
        }
        // An answer the route's transform rewrites must come back unencoded.
        if ctx
            .route
            .and_then(|i| ctx.rt.transforms[i].as_ref())
            .is_some_and(|t| t.has_response_json())
        {
            upstream_request.remove_header("accept-encoding");
        }
        let mut host = request_host(session.req_header()).to_string();
        if ctx.llm.is_some() {
            // The answer is read for its token counts, so it must come back
            // unencoded.
            upstream_request.remove_header("accept-encoding");
            upstream_request.remove_header("transfer-encoding");
            upstream_request.insert_header("content-length", ctx.llm_body_len.to_string())?;
            for (n, v) in std::mem::take(&mut ctx.llm_headers) {
                upstream_request.insert_header(n, v)?;
            }
            if let Some(name) = &ctx.llm_upstream
                && let Some(u) = ctx.rt.cfg.upstream(name)
                && u.tls
            {
                upstream_request.insert_header("host", u.sni.as_str())?;
                host = u.sni.clone();
            }
        }
        let sign_with = ctx.upstream_name().map(str::to_string);
        if let Some(name) = sign_with
            && let Some(secret) = ctx.rt.signers.get(&name)
        {
            let target = upstream_request
                .uri
                .path_and_query()
                .map(|p| p.as_str())
                .unwrap_or("/")
                .to_string();
            let digest = ctx.body_digest.as_deref();
            if let Some(d) = digest {
                upstream_request.insert_header("content-digest", d)?;
            }
            let sig = crate::signing::sign_body(
                secret,
                upstream_request.method.as_str(),
                &target,
                &host,
                &ctx.request_id,
                ctx.consumer.as_deref().unwrap_or(""),
                digest,
            );
            upstream_request.insert_header(crate::signing::HEADER, sig)?;
        }
        // A request with no body is copied to the route's mirror, once
        // however many targets it tries.
        if !ctx.mirrored
            && let Some(i) = ctx.route
            && ctx.rt.cfg.routes[i].mirror.is_some()
            && safe_to_resend(session.req_header())
        {
            ctx.mirrored = true;
            let mut bytes = Vec::with_capacity(512);
            bytes.extend_from_slice(upstream_request.method.as_str().as_bytes());
            bytes.push(b' ');
            let pq = upstream_request
                .uri
                .path_and_query()
                .map_or("/", |p| p.as_str());
            bytes.extend_from_slice(pq.as_bytes());
            bytes.extend_from_slice(b" HTTP/1.1\r\n");
            if upstream_request.headers.get("host").is_none() {
                bytes.extend_from_slice(format!("host: {host}\r\n").as_bytes());
            }
            for (n, v) in upstream_request.headers.iter() {
                bytes.extend_from_slice(n.as_str().as_bytes());
                bytes.extend_from_slice(b": ");
                bytes.extend_from_slice(v.as_bytes());
                bytes.extend_from_slice(b"\r\n");
            }
            bytes.extend_from_slice(b"\r\n");
            crate::fastcore::mirror(&ctx.rt, i, &bytes);
        }
        // The one `te` HTTP/2 allows; gRPC servers look for it.
        if ctx.grpc
            && ctx
                .rt
                .cfg
                .upstream(ctx.upstream_name().unwrap_or(""))
                .is_some_and(|u| u.http2)
        {
            upstream_request.insert_header("te", "trailers")?;
        }
        if ctx.web_bridge {
            // A gRPC-Web call goes up as gRPC; a `-text` body shrinks once
            // decoded.
            upstream_request.insert_header(
                "content-type",
                crate::grpc::upstream_content_type(&ctx.web_content_type),
            )?;
            if ctx.web_text.is_some() {
                upstream_request.remove_header("content-length");
            }
        }
        Ok(())
    }

    async fn upstream_response_filter(
        &self,
        session: &mut Session,
        upstream_response: &mut ResponseHeader,
        ctx: &mut Ctx,
    ) -> Result<()> {
        ctx.answered = true;
        ctx.record_target(Some(upstream_response.status.as_u16()));
        // The route's JSON transform holds the answer whole: it goes out
        // without a length (chunked to HTTP/1.1), and before the cache, the
        // OpenAPI check and compression see it.
        if let Some(t) = ctx.route.and_then(|i| ctx.rt.transforms[i].as_ref())
            && ctx.xform_env.is_some()
            && !session.is_upgrade_req()
            && session.req_header().method != http::Method::HEAD
        {
            let h = &upstream_response.headers;
            let find = |n: &str| h.get(n).and_then(|v| v.to_str().ok());
            let length = find("content-length").and_then(|v| v.trim().parse::<u64>().ok());
            if t.response_wanted(
                upstream_response.status.as_u16(),
                find("content-type"),
                find("content-encoding"),
                length,
            ) {
                ctx.xform_hold = Some(Vec::new());
                let weak = find("etag").and_then(crate::transform::weak_etag);
                upstream_response.remove_header("content-length");
                if let Some(e) = weak {
                    upstream_response.insert_header("etag", e)?;
                }
            }
        }
        if let Some(v) = upstream_response.headers.get("grpc-status") {
            ctx.grpc_status = crate::grpc::parse_status(v.as_bytes());
        }
        if let Some(r) = &mut ctx.idem {
            r.head(
                upstream_response.status.as_u16(),
                upstream_response.headers.iter().filter_map(|(n, v)| {
                    Some((n.as_str().to_string(), v.to_str().ok()?.to_string()))
                }),
            );
        }
        if let Some(check) = ctx.openapi_resp.take() {
            let h = &upstream_response.headers;
            let find = |n: &str| h.get(n).and_then(|v| v.to_str().ok());
            let length = find("content-length").and_then(|v| v.trim().parse::<u64>().ok());
            let status = upstream_response.status.as_u16();
            let has_body = !matches!(status, 204 | 304 | 100..=199) && length != Some(0);
            match check.head(status, &find, has_body, length) {
                crate::openapi::RespVerdict::Pass => {}
                crate::openapi::RespVerdict::Body(t) => ctx.openapi_tap = Some(t),
                crate::openapi::RespVerdict::Refuse(v) => {
                    // `fail_to_proxy` answers 502 for it.
                    ctx.outcome = "response_not_in_spec";
                    return Err(Error::explain(
                        HTTPStatus(502),
                        format!("upstream answered {status}: {}", v.message),
                    ));
                }
            }
        }
        // A 5xx with an expired kept answer to stand in: fail, and
        // `fail_to_proxy` sends that answer instead.
        if upstream_response.status.as_u16() >= 500
            && ctx.cache.as_ref().is_some_and(|f| f.stale.is_some())
        {
            return Err(Error::explain(
                HTTPStatus(502),
                format!("upstream answered {}", upstream_response.status.as_u16()),
            ));
        }
        if let Some(fill) = ctx.cache.take() {
            ctx.cache_rec = fill.record(
                upstream_response.status.as_u16(),
                upstream_response
                    .headers
                    .iter()
                    .filter_map(|(n, v)| {
                        Some((n.as_str().to_string(), v.to_str().ok()?.to_string()))
                    })
                    .collect(),
            );
            upstream_response.insert_header(crate::cache::HEADER, "MISS")?;
        }
        Ok(())
    }

    async fn response_trailer_filter(
        &self,
        _session: &mut Session,
        upstream_trailers: &mut http::HeaderMap,
        ctx: &mut Ctx,
    ) -> Result<Option<Bytes>> {
        if let Some(v) = upstream_trailers.get("grpc-status") {
            ctx.grpc_status = crate::grpc::parse_status(v.as_bytes());
        }
        // gRPC-Web: the trailers become the body's last message.
        if let Some(a) = &mut ctx.web_answer {
            let last = a.end(Some(
                upstream_trailers
                    .iter()
                    .map(|(n, v)| (n.as_str(), v.as_bytes())),
            ));
            ctx.web_answer = None;
            return Ok(Some(last));
        }
        Ok(None)
    }

    fn upstream_response_body_filter(
        &self,
        _session: &mut Session,
        body: &mut Option<Bytes>,
        end_of_stream: bool,
        ctx: &mut Ctx,
    ) -> Result<Option<std::time::Duration>> {
        if let Some(held) = &mut ctx.xform_hold {
            if let Some(b) = body.take() {
                held.extend_from_slice(&b);
            }
            let t = ctx
                .route
                .and_then(|i| ctx.rt.transforms[i].as_ref())
                .expect("held for a route with a transform");
            if held.len() > t.response_max() {
                // Too large: what is held goes on as it is, and the rest
                // streams.
                t.response_too_big();
                *body = ctx.xform_hold.take().map(Bytes::from);
            } else if end_of_stream {
                let held = ctx.xform_hold.take().unwrap_or_default();
                let env = ctx.xform_env.as_ref().expect("set with the hold");
                *body = Some(Bytes::from(t.response_body(&held, env).unwrap_or(held)));
            }
        }
        if let (Some(r), Some(b)) = (&mut ctx.idem, body.as_ref()) {
            r.feed(b);
        }
        if let (Some(r), Some(b)) = (&mut ctx.cache_rec, body.as_ref()) {
            r.feed(b);
        }
        if let (Some(t), Some(b)) = (&mut ctx.openapi_tap, body.as_ref()) {
            t.feed(b);
        }
        Ok(None)
    }

    async fn response_filter(
        &self,
        session: &mut Session,
        upstream_response: &mut ResponseHeader,
        ctx: &mut Ctx,
    ) -> Result<()> {
        // The gateway speaks HTTP/1.1 to clients whatever an upstream speaks:
        // an HTTP/1.0 backend's version is not passed on. Body framing is
        // unchanged (a body without a length still ends at connection close).
        if upstream_response.version == pingora::http::Version::HTTP_10 {
            upstream_response.set_version(pingora::http::Version::HTTP_11);
        }
        if let Some(web) = ctx.web.filter(|_| ctx.web_bridge) {
            let drop: Vec<http::HeaderName> = upstream_response
                .headers
                .keys()
                .filter(|n| crate::grpc::web_drops(n.as_str()))
                .cloned()
                .collect();
            for n in drop {
                upstream_response.remove_header(&n);
            }
            upstream_response.insert_header(
                "content-type",
                crate::grpc::web_content_type(web, &ctx.web_content_type),
            )?;
            // A trailers-only answer has its status in the head already.
            if upstream_response.headers.get("grpc-status").is_none() {
                ctx.web_answer = Some(crate::grpc::WebAnswer::new(web));
            }
        }
        let rt = Arc::clone(&ctx.rt);
        let mut action = None;
        if let Some(route) = ctx.route.map(|i| &rt.cfg.routes[i])
            && rt.plugins.applies_to(&route.name)
        {
            let headers: Vec<(String, String)> = upstream_response
                .headers
                .iter()
                .filter_map(|(n, v)| Some((n.as_str().to_string(), v.to_str().ok()?.to_string())))
                .collect();
            let a = Arc::clone(&rt.plugins)
                .on_response_away(crate::plugins::OwnedResponse {
                    route: route.name.clone(),
                    consumer: ctx.consumer.clone(),
                    status: upstream_response.status.as_u16(),
                    headers,
                })
                .await;
            if a.fail {
                ctx.outcome = "plugin_failed";
                return Err(Error::explain(HTTPStatus(500), "a gateway plugin failed"));
            }
            action = Some(a);
        }
        if let Some(s) = ctx
            .route
            .and_then(|i| rt.shapes[i].as_ref())
            .filter(|s| s.has_response_rules())
        {
            let headers = upstream_response
                .headers
                .iter()
                .filter_map(|(n, v)| Some((n.as_str(), v.to_str().ok()?)))
                .collect::<Vec<_>>();
            let a = s.response(ctx.origin.as_deref(), &headers);
            action = Some(crate::shaping::merge_response(a, action));
        }
        // Pingora compresses (turned on in `early_request_filter`); turn it
        // off for an answer the route's rules leave as it is.
        if let Some(s) = ctx
            .route
            .and_then(|i| rt.shapes[i].as_ref())
            .filter(|s| s.has_compress())
        {
            let headers = upstream_response
                .headers
                .iter()
                .filter_map(|(n, v)| Some((n.as_str(), v.to_str().ok()?)))
                .collect::<Vec<_>>();
            let accept = session
                .req_header()
                .headers
                .get("accept-encoding")
                .and_then(|v| v.to_str().ok());
            if s.compression(accept, upstream_response.status.as_u16(), &headers)
                .is_none()
                && let Some(c) = session
                    .downstream_modules_ctx
                    .get_mut::<pingora::modules::http::compression::ResponseCompression>(
                )
            {
                c.adjust_level(0);
            }
        }
        if let Some(a) = action {
            for n in &a.remove_headers {
                upstream_response.remove_header(n.as_str());
            }
            for (n, v) in a.set_headers {
                if !crate::fastcore::gateway_sets_response(&n) {
                    upstream_response.insert_header(n, v)?;
                }
            }
        }
        upstream_response.insert_header("x-request-id", ctx.request_id.as_str())?;
        if let Some(d) = ctx.rate {
            upstream_response.insert_header("ratelimit-limit", d.limit.to_string())?;
            upstream_response.insert_header("ratelimit-remaining", d.remaining.to_string())?;
            upstream_response.insert_header("ratelimit-reset", d.reset_secs().to_string())?;
        }
        if let (Some(t), Some(llm)) = (ctx.llm.as_mut(), ctx.rt.llm.as_ref()) {
            let headers: Vec<(&str, &str)> = upstream_response
                .headers
                .iter()
                .filter_map(|(n, v)| Some((n.as_str(), v.to_str().ok()?)))
                .collect();
            llm.observe(t, upstream_response.status.as_u16(), &headers);
        }
        Ok(())
    }

    fn response_body_filter(
        &self,
        _session: &mut Session,
        body: &mut Option<Bytes>,
        end_of_stream: bool,
        ctx: &mut Ctx,
    ) -> Result<Option<std::time::Duration>> {
        if let Some(a) = &mut ctx.web_answer {
            let mut out = body.as_ref().map(|b| a.body(b)).unwrap_or_default();
            if end_of_stream {
                // Ended without trailers: what the text encoder holds.
                let mut all = out.to_vec();
                all.extend_from_slice(&a.end(None::<[(&str, &[u8]); 0]>));
                out = Bytes::from(all);
                ctx.web_answer = None;
            }
            *body = Some(out);
        }
        if let (Some(t), Some(b), Some(llm)) =
            (ctx.llm.as_mut(), body.as_ref(), ctx.rt.llm.as_ref())
        {
            llm.feed(t, b);
        }
        Ok(None)
    }

    /// Answers a failed proxy attempt with the same JSON error body as every
    /// other gateway error, instead of Pingora's empty default page.
    async fn fail_to_proxy(&self, session: &mut Session, e: &Error, ctx: &mut Ctx) -> FailToProxy {
        let code = match e.etype() {
            HTTPStatus(code) => *code,
            ReadTimedout | ConnectTimedout | WriteTimedout
                if *e.esource() == ErrorSource::Upstream =>
            {
                504
            }
            _ => match e.esource() {
                ErrorSource::Upstream => 502,
                ErrorSource::Downstream => match e.etype() {
                    // The client is gone; there is no one to answer.
                    WriteError | ReadError | ConnectionClosed => 0,
                    _ => 400,
                },
                ErrorSource::Internal | ErrorSource::Unset => 500,
            },
        };
        // An expired kept answer stands in for a failed upstream.
        if code >= 500
            && session.response_written().is_none()
            && let Some(fill) = ctx.cache.take()
            && let Some(e) = fill.stale.as_ref()
        {
            self.shared.cache.served_stale(&fill.route);
            match self.send_cached(session, ctx, e, true).await {
                Ok(()) => {
                    return FailToProxy {
                        error_code: e.status,
                        can_reuse_downstream: false,
                    };
                }
                Err(we) => log::warn!("could not send the kept answer: {we}"),
            }
        }
        // Once a response has started, it can only be cut off, not replaced.
        if code > 0 && session.response_written().is_none() {
            let (outcome, message) = match code {
                503 if ctx.outcome == "no_healthy_upstream" => {
                    ("no_healthy_upstream", "no healthy upstream target")
                }
                413 => (
                    "body_too_large",
                    "the request body is larger than the route allows",
                ),
                500 if ctx.outcome == "plugin_failed" => {
                    ("plugin_failed", "a gateway plugin failed")
                }
                502 if ctx.outcome == "response_not_in_spec" => {
                    ("response_not_in_spec", crate::openapi::RESPONSE_REFUSED)
                }
                504 => (
                    "upstream_error",
                    "the upstream service did not answer in time",
                ),
                400 => ("bad_request", "the request could not be read"),
                500 => ("internal_error", "the gateway failed to handle the request"),
                _ => ("upstream_error", "the upstream service failed to answer"),
            };
            if let Err(we) = self
                .respond_json(session, ctx, code, outcome, message, &[])
                .await
            {
                log::warn!("could not send the error response: {we}");
            }
        }
        FailToProxy {
            error_code: code,
            can_reuse_downstream: false,
        }
    }

    async fn logging(&self, session: &mut Session, e: Option<&Error>, ctx: &mut Ctx) {
        if let Some(t) = ctx.openapi_tap.take() {
            t.finish(e.is_none());
        }
        if let Some(r) = ctx.cache_rec.take()
            && e.is_none()
        {
            let max = ctx
                .rt
                .cfg
                .cache
                .as_ref()
                .map_or(crate::cache::DEFAULT_MAX_BYTES, |c| c.max_bytes);
            r.finish(&self.shared.cache, max);
        }
        if let Some(mut r) = ctx.idem.take() {
            match e {
                None if ctx.answered => r.finish(),
                // Nothing reached a target: the key is free again.
                Some(e)
                    if !ctx.answered
                        && matches!(
                            e.etype(),
                            pingora::ErrorType::ConnectRefused
                                | pingora::ErrorType::ConnectTimedout
                                | pingora::ErrorType::HTTPStatus(503)
                        ) =>
                {
                    if let Some(t) = r.ticket.take() {
                        t.release();
                    }
                }
                // Dropped: the outcome is unknown.
                _ => {}
            }
        }
        if let (Some(t), Some(llm)) = (ctx.llm.take(), ctx.rt.llm.as_ref()) {
            llm.finish(t);
        }
        let status = ctx.logged_status.unwrap_or_else(|| {
            session
                .response_written()
                .map(|r| r.status.as_u16())
                .unwrap_or(0)
        });
        let trace = ctx.trace.take();
        let req = session.req_header();
        let route = ctx.route();
        let outcome = if e.is_some() && ctx.outcome == "proxied" {
            "upstream_error"
        } else {
            ctx.outcome
        };
        if let Some(trace) = trace
            && let Some(tracer) = otel::tracer()
            && outcome != "health"
        {
            let protocol = if session.is_http2() {
                "2"
            } else if req.version == pingora::http::Version::HTTP_10 {
                "1.0"
            } else {
                "1.1"
            };
            let error = e.map(|e| e.to_string()).or_else(|| ctx.auth_error.clone());
            let client_ip = ctx.client_ip.map(|ip| ip.to_string()).unwrap_or_default();
            tracer.finish(
                trace,
                &otel::RequestSpan {
                    method: req.method.as_str(),
                    path: req.uri.path(),
                    https: session.digest().is_some_and(|d| d.ssl_digest.is_some()),
                    protocol,
                    host: request_host(req),
                    client_ip: &client_ip,
                    request_id: &ctx.request_id,
                    route: route.map(|r| r.name.as_str()),
                    route_prefix: route.map(|r| r.path_prefix.as_str()),
                    upstream: route.map(|r| r.upstream.as_str()),
                    target: ctx.target,
                    consumer: ctx.consumer.as_deref(),
                    status,
                    outcome,
                    error: error.as_deref(),
                    duration: ctx.start.elapsed(),
                },
            );
        }
        let ts_ms = access_log::now_ms();
        let duration_ms = ctx.start.elapsed().as_secs_f64() * 1000.0;
        access_log::emit(
            ctx.rt.cfg.server.access_log,
            &ctx.rt.log_sinks,
            ctx.route,
            || AccessLog {
                ts: access_log::format_unix_millis(ts_ms as i64),
                request_id: &ctx.request_id,
                client_ip: ctx.client_ip.map(|ip| ip.to_string()),
                method: req.method.as_str(),
                path: req.uri.path(),
                route: route.map(|r| r.name.as_str()),
                upstream: route.map(|r| r.upstream.as_str()),
                consumer: ctx.consumer.as_deref(),
                status,
                duration_ms,
                outcome,
                error: e.map(|e| e.to_string()).or_else(|| ctx.auth_error.clone()),
                grpc_status: ctx.grpc_status,
            },
        );
        if ctx.rt.attacks_for(ctx.route).is_some()
            && let Some(peer) = ctx.client_ip
            && !matches!(outcome, "health" | "acme_challenge")
        {
            let ip = crate::iplist::client_ip(
                peer,
                req.headers
                    .get_all("x-forwarded-for")
                    .iter()
                    .map(|v| v.as_bytes()),
                &ctx.rt.trusted_proxies,
            );
            let header = |n: &str| {
                req.headers
                    .get(n)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
            };
            let project = ctx.route.and_then(|i| ctx.rt.policy.project_of(i));
            self.shared.attacks.observe(
                &ctx.rt.policy.for_project(project).attacks,
                project,
                &ctx.rt.attack_ignore,
                &ctx.rt.trusted_proxies,
                &crate::attacks::Seen {
                    ts_ms,
                    ip,
                    method: req.method.as_str(),
                    path: req.uri.path(),
                    query: req.uri.query().unwrap_or(""),
                    user_agent: header("user-agent"),
                    referer: header("referer"),
                    route: route.map(|r| r.name.as_str()),
                    status,
                    outcome,
                    cross_site: header("sec-fetch-site").eq_ignore_ascii_case("cross-site"),
                    block_in: crate::attacks::block_scope(&ctx.rt.cfg, project),
                },
            );
        }
        if outcome != "health" {
            self.shared.stats.record(Event {
                ts_ms,
                request_id: &ctx.request_id,
                method: req.method.as_str(),
                path: req.uri.path(),
                route: route.map(|r| r.name.as_str()),
                consumer: ctx.consumer.as_deref(),
                by_key: ctx.consumer_auth.as_deref() == Some("api_key"),
                status,
                duration_ms,
                outcome,
            });
        }
    }
}

/// A body framing or `host` header shape used for request smuggling, if
/// the request has one: a repeated `content-length` (even when the copies
/// agree), a `transfer-encoding` other than one `chunked`, both
/// `transfer-encoding` and `content-length`, or not exactly one `host` on
/// HTTP/1.1.
fn framing_problem(req: &RequestHeader, http1: bool) -> Option<&'static str> {
    let lengths = req.headers.get_all("content-length").iter().count();
    let encodings: Vec<_> = req.headers.get_all("transfer-encoding").iter().collect();
    if lengths > 1 {
        return Some("repeated content-length");
    }
    if encodings.len() > 1 {
        return Some("repeated transfer-encoding");
    }
    if let Some(te) = encodings.first() {
        if !te.as_bytes().trim_ascii().eq_ignore_ascii_case(b"chunked") {
            return Some("unsupported transfer-encoding");
        }
        if lengths == 1 {
            return Some("both transfer-encoding and content-length");
        }
    }
    let hosts = req.headers.get_all("host").iter().count();
    if http1 && (hosts > 1 || (req.version == http::Version::HTTP_11 && hosts != 1)) {
        return Some("a request needs exactly one host header");
    }
    None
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
