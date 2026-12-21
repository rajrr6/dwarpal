// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! OpenTelemetry tracing (`[tracing]`).
//!
//! The gateway reads a client's W3C `traceparent` and `tracestate`, makes
//! one server span for each request, and sends the upstream a
//! `traceparent` whose parent is that span. Finished spans go to an OTLP
//! collector over HTTP, as JSON, from one background thread, in batches.
//!
//! Nothing here blocks a request: a span is handed to a bounded queue, and
//! when the queue is full the span is dropped and counted. The ids come
//! from a fast per-thread generator seeded from the system's random
//! source, not from a cryptographic one: trace ids only need to be unique.

use crate::config::TracingConfig;
use std::cell::Cell;
use std::fmt::Write as _;
use std::io::{self, Read, Write as _};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Spans waiting to be sent. Past this, new spans are dropped.
const QUEUE: usize = 4096;
/// Spans in one request to the collector, at most.
const BATCH: usize = 512;
/// How long a span waits for others before its batch goes out.
const FLUSH: Duration = Duration::from_secs(1);
/// Connect, write and read timeout for the collector.
const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest `tracestate` passed on (the W3C limit for one header).
const MAX_TRACESTATE: usize = 512;

/// Spans handed to the collector, refused by it, or dropped before sending.
static EXPORTED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);

static TRACER: OnceLock<Tracer> = OnceLock::new();

/// The running tracer, when `[tracing]` is set.
pub fn tracer() -> Option<&'static Tracer> {
    TRACER.get()
}

/// Spans exported, failed and dropped since start, when tracing is on.
pub fn counts() -> Option<(u64, u64, u64)> {
    tracer().map(|_| {
        (
            EXPORTED.load(Ordering::Relaxed),
            FAILED.load(Ordering::Relaxed),
            DROPPED.load(Ordering::Relaxed),
        )
    })
}

/// Starts the exporter thread. Call once, before the proxy serves.
pub fn init(cfg: &TracingConfig) -> Result<(), String> {
    let endpoint = Endpoint::parse(&cfg.endpoint)?;
    let (tx, rx) = sync_channel(QUEUE);
    let exporter = Exporter {
        endpoint,
        headers: cfg
            .headers
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        prefix: body_prefix(&cfg.service_name),
    };
    std::thread::Builder::new()
        .name("dwarpal-otel".into())
        .spawn(move || exporter.run(rx))
        .map_err(|e| format!("cannot start the trace exporter: {e}"))?;
    TRACER
        .set(Tracer {
            ratio: cfg.sample_ratio,
            tx,
        })
        .map_err(|_| "tracing is already set up".to_string())
}

/// One request's place in a trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceContext {
    pub trace_id: [u8; 16],
    /// The gateway's own span, which the upstream sees as its parent.
    pub span_id: [u8; 8],
    /// The client's span, when the client sent a valid `traceparent`.
    pub parent_span_id: Option<[u8; 8]>,
    pub sampled: bool,
    /// The client's `tracestate`, passed on unchanged.
    pub tracestate: Option<String>,
}

impl TraceContext {
    /// The `traceparent` value for the upstream.
    pub fn traceparent(&self) -> String {
        format!(
            "00-{}-{}-{}",
            hex::encode(self.trace_id),
            hex::encode(self.span_id),
            if self.sampled { "01" } else { "00" }
        )
    }

    /// Writes `traceparent` (and `tracestate`, if any) header lines.
    pub fn write_headers(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(b"traceparent: ");
        out.extend_from_slice(self.traceparent().as_bytes());
        out.extend_from_slice(b"\r\n");
        if let Some(s) = &self.tracestate {
            out.extend_from_slice(b"tracestate: ");
            out.extend_from_slice(s.as_bytes());
            out.extend_from_slice(b"\r\n");
        }
    }
}

/// The trace headers of one request, as they are read.
#[derive(Default)]
pub struct Incoming {
    parent: Option<([u8; 16], [u8; 8], u8)>,
    parents: u32,
    state: Option<String>,
    state_bad: bool,
}

impl Incoming {
    pub fn traceparent(&mut self, value: &[u8]) {
        self.parents += 1;
        self.parent = parse_traceparent(value);
    }

    /// Several `tracestate` headers join into one list (W3C Trace Context,
    /// section 3.3.1.1). One too long or with a control byte drops it all.
    pub fn tracestate(&mut self, value: &[u8]) {
        let value = value.trim_ascii();
        if value.is_empty() || self.state_bad {
            return;
        }
        if !value.iter().all(|b| (0x20..0x7f).contains(b)) {
            self.state_bad = true;
            return;
        }
        let s = self.state.get_or_insert_with(String::new);
        if !s.is_empty() {
            s.push(',');
        }
        s.push_str(std::str::from_utf8(value).unwrap_or(""));
        if s.len() > MAX_TRACESTATE {
            self.state_bad = true;
        }
    }
}

/// Reads a `traceparent` value (W3C Trace Context, section 3.2). Returns
/// the trace id, the parent span id and the flags.
pub fn parse_traceparent(v: &[u8]) -> Option<([u8; 16], [u8; 8], u8)> {
    let v = v.trim_ascii();
    if v.len() < 55 {
        return None;
    }
    let version = hex_byte(&v[0..2])?;
    // Version ff is invalid; 00 has exactly four fields; a later version
    // may add fields after a dash.
    if version == 0xff || (version == 0 && v.len() != 55) || (v.len() > 55 && v[55] != b'-') {
        return None;
    }
    if v[2] != b'-' || v[35] != b'-' || v[52] != b'-' {
        return None;
    }
    let mut trace = [0u8; 16];
    let mut span = [0u8; 8];
    for (i, out) in trace.iter_mut().enumerate() {
        *out = hex_byte(&v[3 + 2 * i..5 + 2 * i])?;
    }
    for (i, out) in span.iter_mut().enumerate() {
        *out = hex_byte(&v[36 + 2 * i..38 + 2 * i])?;
    }
    let flags = hex_byte(&v[53..55])?;
    if trace == [0; 16] || span == [0; 8] {
        return None;
    }
    Some((trace, span, flags))
}

/// Two lower-case hex digits; the format allows no upper case.
fn hex_byte(two: &[u8]) -> Option<u8> {
    let d = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    Some(d(two[0])? << 4 | d(two[1])?)
}

thread_local! {
    static RNG: Cell<u64> = Cell::new({
        let mut b = [0u8; 8];
        let _ = getrandom::fill(&mut b);
        u64::from_le_bytes(b)
    });
}

/// wyrand: fast, and good enough for ids that only need to be unique.
fn next_u64() -> u64 {
    RNG.with(|s| {
        let x = s.get().wrapping_add(0xa076_1d64_78bd_642f);
        s.set(x);
        let t = (x as u128).wrapping_mul((x ^ 0xe703_7ed1_a0b4_28db) as u128);
        ((t >> 64) as u64) ^ (t as u64)
    })
}

fn nonzero_u64() -> u64 {
    loop {
        let v = next_u64();
        if v != 0 {
            return v;
        }
    }
}

/// The span data that both engines fill in at the end of a request.
pub struct RequestSpan<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub https: bool,
    /// `1.0`, `1.1`, `2` or `3`.
    pub protocol: &'a str,
    pub host: &'a str,
    pub client_ip: &'a str,
    pub request_id: &'a str,
    pub route: Option<&'a str>,
    pub route_prefix: Option<&'a str>,
    pub upstream: Option<&'a str>,
    pub target: Option<SocketAddr>,
    pub consumer: Option<&'a str>,
    /// 0 when no response was sent.
    pub status: u16,
    pub outcome: &'a str,
    pub error: Option<&'a str>,
    pub duration: Duration,
}

pub struct Tracer {
    ratio: f64,
    tx: SyncSender<Span>,
}

impl Tracer {
    /// Starts this request's span: it continues the client's trace when
    /// the client sent one valid `traceparent` (and keeps its sampling
    /// decision), and starts a new trace otherwise.
    pub fn start(&self, incoming: Incoming) -> TraceContext {
        let span_id = nonzero_u64().to_le_bytes();
        match incoming.parent {
            Some((trace_id, parent, flags)) if incoming.parents == 1 => TraceContext {
                trace_id,
                span_id,
                parent_span_id: Some(parent),
                sampled: flags & 1 == 1,
                tracestate: if incoming.state_bad {
                    None
                } else {
                    incoming.state
                },
            },
            _ => {
                let mut trace_id = [0u8; 16];
                trace_id[..8].copy_from_slice(&nonzero_u64().to_le_bytes());
                trace_id[8..].copy_from_slice(&next_u64().to_le_bytes());
                // 53 random bits as a number in [0, 1).
                let draw = (next_u64() >> 11) as f64 / (1u64 << 53) as f64;
                TraceContext {
                    trace_id,
                    span_id,
                    parent_span_id: None,
                    sampled: draw < self.ratio,
                    tracestate: None,
                }
            }
        }
    }

    /// Ends the request's span and queues it, if it is sampled. The span
    /// is written as its OTLP JSON object here, into one buffer, so the
    /// exporter only joins buffers.
    pub fn finish(&self, ctx: TraceContext, r: &RequestSpan) {
        if !ctx.sampled {
            return;
        }
        let end = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let start = end.saturating_sub(r.duration);
        let span = Span(span_json(
            &ctx,
            r,
            start.as_nanos() as u64,
            end.as_nanos() as u64,
        ));
        if self.tx.try_send(span).is_err() {
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// A finished span: its OTLP JSON object, ready to send.
struct Span(String);

/// Appends `v` as a JSON string.
fn json_str(out: &mut String, v: &str) {
    out.push('"');
    for c in v.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn hex_into(out: &mut String, bytes: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 15) as usize] as char);
    }
}

/// Writes OTLP JSON attributes, comma first after the first one.
struct Attrs<'a> {
    out: &'a mut String,
    first: bool,
}

impl Attrs<'_> {
    fn key(&mut self, k: &str) {
        if !self.first {
            self.out.push(',');
        }
        self.first = false;
        self.out.push_str("{\"key\":\"");
        self.out.push_str(k);
        self.out.push_str("\",\"value\":");
    }

    fn str(&mut self, k: &str, v: &str) {
        self.key(k);
        self.out.push_str("{\"stringValue\":");
        json_str(self.out, v);
        self.out.push_str("}}");
    }

    fn int(&mut self, k: &str, v: i64) {
        self.key(k);
        // OTLP's JSON form writes 64-bit integers as strings.
        let _ = write!(self.out, "{{\"intValue\":\"{v}\"}}}}");
    }
}

/// One span as an OTLP JSON object. The attributes are named as in
/// OpenTelemetry's HTTP semantic conventions where one fits, and under
/// `dwarpal.` otherwise.
fn span_json(ctx: &TraceContext, r: &RequestSpan, start: u64, end: u64) -> String {
    let mut out = String::with_capacity(1024);
    out.push_str("{\"traceId\":\"");
    hex_into(&mut out, &ctx.trace_id);
    out.push_str("\",\"spanId\":\"");
    hex_into(&mut out, &ctx.span_id);
    out.push('"');
    if let Some(p) = ctx.parent_span_id {
        out.push_str(",\"parentSpanId\":\"");
        hex_into(&mut out, &p);
        out.push('"');
    }
    if let Some(t) = &ctx.tracestate {
        out.push_str(",\"traceState\":");
        json_str(&mut out, t);
    }
    out.push_str(",\"name\":");
    match r.route_prefix {
        Some(p) => json_str(&mut out, &format!("{} {p}", r.method)),
        None => json_str(&mut out, r.method),
    }
    // SPAN_KIND_SERVER
    let _ = write!(
        out,
        ",\"kind\":2,\"startTimeUnixNano\":\"{start}\",\"endTimeUnixNano\":\"{end}\",\"attributes\":["
    );
    let method = match r.method {
        "GET" | "HEAD" | "POST" | "PUT" | "DELETE" | "CONNECT" | "OPTIONS" | "TRACE" | "PATCH" => {
            r.method
        }
        _ => "_OTHER",
    };
    let mut a = Attrs {
        out: &mut out,
        first: true,
    };
    a.str("http.request.method", method);
    if method == "_OTHER" {
        a.str("http.request.method_original", r.method);
    }
    a.str("url.path", r.path);
    a.str("url.scheme", if r.https { "https" } else { "http" });
    a.str("network.protocol.name", "http");
    a.str("network.protocol.version", r.protocol);
    a.str("client.address", r.client_ip);
    let host = host_name(r.host);
    if !host.is_empty() {
        a.str("server.address", host);
    }
    if r.status > 0 {
        a.int("http.response.status_code", r.status as i64);
    }
    if r.status >= 500 {
        a.str("error.type", &r.status.to_string());
    } else if r.status == 0 && r.error.is_some() {
        a.str("error.type", r.outcome);
    }
    if let Some(p) = r.route_prefix {
        a.str("http.route", p);
    }
    a.str("dwarpal.request_id", r.request_id);
    a.str("dwarpal.outcome", r.outcome);
    if let Some(v) = r.route {
        a.str("dwarpal.route", v);
    }
    if let Some(v) = r.upstream {
        a.str("dwarpal.upstream", v);
    }
    if let Some(t) = r.target {
        a.str("dwarpal.upstream.address", &t.to_string());
    }
    if let Some(v) = r.consumer {
        a.str("dwarpal.consumer", v);
    }
    out.push_str("],\"status\":");
    let error = if r.status >= 500 {
        Some(r.outcome)
    } else if r.status == 0 {
        r.error
    } else {
        None
    };
    match error {
        // STATUS_CODE_ERROR
        Some(m) => {
            out.push_str("{\"code\":2,\"message\":");
            json_str(&mut out, m);
            out.push_str("}}");
        }
        None => out.push_str("{}}"),
    }
    out
}

/// The host header without its port (an IPv6 literal keeps its brackets).
fn host_name(host: &str) -> &str {
    if host.starts_with('[') {
        return host.split_inclusive(']').next().unwrap_or(host);
    }
    host.rsplit_once(':')
        .filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit()))
        .map(|(h, _)| h)
        .unwrap_or(host)
}

/// The resource and scope part of every export, up to the span list.
fn body_prefix(service_name: &str) -> String {
    let mut out = String::from("{\"resourceSpans\":[{\"resource\":{\"attributes\":[");
    let mut a = Attrs {
        out: &mut out,
        first: true,
    };
    a.str("service.name", service_name);
    a.str("service.version", env!("CARGO_PKG_VERSION"));
    a.str("telemetry.sdk.name", "dwarpal");
    a.str("telemetry.sdk.language", "rust");
    let _ = write!(
        out,
        "]}},\"scopeSpans\":[{{\"scope\":{{\"name\":\"dwarpal\",\"version\":\"{}\"}},\"spans\":[",
        env!("CARGO_PKG_VERSION")
    );
    out
}

/// The OTLP/HTTP JSON body for a batch of spans (`ExportTraceServiceRequest`).
fn encode(prefix: &str, spans: &[Span]) -> Vec<u8> {
    let mut body =
        Vec::with_capacity(prefix.len() + 8 + spans.iter().map(|s| s.0.len() + 1).sum::<usize>());
    body.extend_from_slice(prefix.as_bytes());
    for (i, s) in spans.iter().enumerate() {
        if i > 0 {
            body.push(b',');
        }
        body.extend_from_slice(s.0.as_bytes());
    }
    body.extend_from_slice(b"]}]}]}");
    body
}

/// Where spans go: an `http://` or `https://` URL.
#[derive(Debug, PartialEq, Eq)]
struct Endpoint {
    tls: bool,
    host: String,
    port: u16,
    /// The host header: host, and port when it is not the default.
    authority: String,
    path: String,
}

impl Endpoint {
    fn parse(url: &str) -> Result<Endpoint, String> {
        let bad = || format!("tracing.endpoint '{url}' is not an http:// or https:// URL");
        let uri: http::Uri = url.parse().map_err(|_| bad())?;
        let tls = match uri.scheme_str() {
            Some("http") => false,
            Some("https") => true,
            _ => return Err(bad()),
        };
        let auth = uri.authority().ok_or_else(bad)?;
        if auth.as_str().contains('@') {
            return Err(format!(
                "tracing.endpoint '{url}' must not hold a user name or password; use tracing.headers"
            ));
        }
        let host = auth.host().trim_start_matches('[').trim_end_matches(']');
        if host.is_empty() {
            return Err(bad());
        }
        let path = match uri.path_and_query().map(|p| p.as_str()) {
            None | Some("") | Some("/") => "/v1/traces".to_string(),
            Some(p) => p.to_string(),
        };
        Ok(Endpoint {
            tls,
            host: host.to_string(),
            port: auth.port_u16().unwrap_or(if tls { 443 } else { 80 }),
            authority: auth.as_str().to_string(),
            path,
        })
    }
}

/// Checks `tracing.endpoint` for the config validator.
pub fn check_endpoint(url: &str) -> Result<(), String> {
    Endpoint::parse(url).map(|_| ())
}

struct Exporter {
    endpoint: Endpoint,
    headers: Vec<(String, String)>,
    prefix: String,
}

impl Exporter {
    fn run(self, rx: Receiver<Span>) {
        let mut batch = Vec::with_capacity(BATCH);
        let mut last_warning: Option<Instant> = None;
        loop {
            let mut done = false;
            match rx.recv() {
                Ok(s) => batch.push(s),
                Err(_) => return,
            }
            let deadline = Instant::now() + FLUSH;
            while batch.len() < BATCH {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                match rx.recv_timeout(deadline - now) {
                    Ok(s) => batch.push(s),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => {
                        done = true;
                        break;
                    }
                }
            }
            let n = batch.len() as u64;
            let body = encode(&self.prefix, &batch);
            batch.clear();
            match self.post(&body) {
                Ok(()) => {
                    EXPORTED.fetch_add(n, Ordering::Relaxed);
                }
                Err(e) => {
                    FAILED.fetch_add(n, Ordering::Relaxed);
                    // One warning a minute at most, so a collector outage
                    // does not flood the log.
                    if last_warning.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
                        log::warn!(
                            "could not send {n} spans to {}:{}: {e}",
                            self.endpoint.host,
                            self.endpoint.port
                        );
                        last_warning = Some(Instant::now());
                    }
                }
            }
            if done {
                return;
            }
        }
    }

    /// One POST on a new connection; only a 2xx answer counts as sent.
    fn post(&self, body: &[u8]) -> io::Result<()> {
        let ep = &self.endpoint;
        let addr = (ep.host.as_str(), ep.port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| io::Error::other("the collector's name has no address"))?;
        let tcp = TcpStream::connect_timeout(&addr, IO_TIMEOUT)?;
        tcp.set_read_timeout(Some(IO_TIMEOUT))?;
        tcp.set_write_timeout(Some(IO_TIMEOUT))?;
        let _ = tcp.set_nodelay(true);
        let mut req = Vec::with_capacity(256 + body.len());
        let _ = write!(
            req,
            "POST {} HTTP/1.1\r\nhost: {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\nuser-agent: dwarpal/{}\r\n",
            ep.path,
            ep.authority,
            body.len(),
            env!("CARGO_PKG_VERSION")
        );
        for (k, v) in &self.headers {
            let _ = write!(req, "{k}: {v}\r\n");
        }
        req.extend_from_slice(b"\r\n");
        req.extend_from_slice(body);
        if ep.tls {
            let config = crate::fastcore::tls_config()?;
            let name = rustls::pki_types::ServerName::try_from(ep.host.clone())
                .map_err(|e| io::Error::other(e.to_string()))?;
            let conn = rustls::ClientConnection::new(config, name).map_err(io::Error::other)?;
            let mut s = rustls::StreamOwned::new(conn, tcp);
            s.write_all(&req)?;
            s.flush()?;
            read_status(&mut s)
        } else {
            let mut s = tcp;
            s.write_all(&req)?;
            read_status(&mut s)
        }
    }
}

/// Reads the response's status line and fails unless it is 2xx.
fn read_status<R: Read>(r: &mut R) -> io::Result<()> {
    let mut buf = [0u8; 512];
    let mut have = 0;
    while !buf[..have].contains(&b'\n') {
        if have == buf.len() {
            break;
        }
        let n = r.read(&mut buf[have..])?;
        if n == 0 {
            break;
        }
        have += n;
    }
    let line = std::str::from_utf8(&buf[..have]).unwrap_or("");
    let code = line
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse::<u16>().ok());
    match code {
        Some(c) if (200..300).contains(&c) => Ok(()),
        Some(c) => Err(io::Error::other(format!("the collector answered {c}"))),
        None => Err(io::Error::other("the collector sent no HTTP answer")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const TP: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

    #[test]
    fn reads_traceparent() {
        let (t, s, f) = parse_traceparent(TP.as_bytes()).unwrap();
        assert_eq!(hex::encode(t), "4bf92f3577b34da6a3ce929d0e0e4736");
        assert_eq!(hex::encode(s), "00f067aa0ba902b7");
        assert_eq!(f, 1);
        // A later version may add fields after a dash.
        assert!(parse_traceparent(format!("cc{}-what", &TP[2..]).as_bytes()).is_some());
    }

    #[test]
    fn refuses_bad_traceparent() {
        for bad in [
            "",
            &TP[..54],
            &TP.to_uppercase(),
            &format!("ff{}", &TP[2..]),
            &format!("{TP}-extra"),
            "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736x00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e473g-00f067aa0ba902b7-01",
        ] {
            assert!(parse_traceparent(bad.as_bytes()).is_none(), "{bad}");
        }
    }

    fn tracer(ratio: f64) -> (Tracer, Receiver<Span>) {
        let (tx, rx) = sync_channel(16);
        (Tracer { ratio, tx }, rx)
    }

    #[test]
    fn continues_a_clients_trace() {
        let (t, _) = tracer(0.0);
        let mut i = Incoming::default();
        i.traceparent(TP.as_bytes());
        i.tracestate(b"vendor=a");
        i.tracestate(b"other=b");
        let c = t.start(i);
        assert_eq!(hex::encode(c.trace_id), "4bf92f3577b34da6a3ce929d0e0e4736");
        assert_eq!(
            c.parent_span_id.map(hex::encode).as_deref(),
            Some("00f067aa0ba902b7")
        );
        assert_ne!(c.span_id, [0; 8]);
        // The client's decision wins over the ratio.
        assert!(c.sampled);
        assert_eq!(c.tracestate.as_deref(), Some("vendor=a,other=b"));
        let tp = c.traceparent();
        assert!(tp.starts_with("00-4bf92f3577b34da6a3ce929d0e0e4736-"));
        assert!(tp.ends_with("-01"));
        assert!(!tp.contains("00f067aa0ba902b7"));
    }

    #[test]
    fn starts_a_new_trace_when_the_header_is_bad_or_repeated() {
        let (t, _) = tracer(1.0);
        let mut i = Incoming::default();
        i.traceparent(TP.as_bytes());
        i.traceparent(TP.as_bytes());
        i.tracestate(b"vendor=a");
        let c = t.start(i);
        assert_ne!(hex::encode(c.trace_id), "4bf92f3577b34da6a3ce929d0e0e4736");
        assert_eq!(c.parent_span_id, None);
        assert_eq!(c.tracestate, None);
        assert!(c.sampled);
        let (never, _) = tracer(0.0);
        assert!(!never.start(Incoming::default()).sampled);
    }

    #[test]
    fn drops_a_bad_tracestate() {
        let (t, _) = tracer(1.0);
        let mut i = Incoming::default();
        i.traceparent(TP.as_bytes());
        i.tracestate("a=\u{7}".as_bytes());
        assert_eq!(t.start(i).tracestate, None);
        let mut i = Incoming::default();
        i.traceparent(TP.as_bytes());
        i.tracestate("a=".repeat(300).as_bytes());
        assert_eq!(t.start(i).tracestate, None);
    }

    #[test]
    fn samples_about_the_ratio() {
        let (t, _) = tracer(0.25);
        let n = (0..20_000)
            .filter(|_| t.start(Incoming::default()).sampled)
            .count();
        assert!((4_000..6_000).contains(&n), "{n}");
    }

    fn span_for(status: u16, error: Option<&str>) -> RequestSpan<'_> {
        RequestSpan {
            method: "GET",
            path: "/api/users",
            https: true,
            protocol: "2",
            host: "api.example.com:8443",
            client_ip: "192.0.2.7",
            request_id: "abc",
            route: Some("users"),
            route_prefix: Some("/api"),
            upstream: Some("backend"),
            target: Some("10.0.0.5:9000".parse().unwrap()),
            consumer: Some("mobile"),
            status,
            outcome: if status >= 500 {
                "upstream_error"
            } else {
                "proxied"
            },
            error,
            duration: Duration::from_millis(5),
        }
    }

    #[test]
    fn encodes_otlp_json() {
        let (t, rx) = tracer(1.0);
        let mut i = Incoming::default();
        i.traceparent(TP.as_bytes());
        let c = t.start(i);
        t.finish(c.clone(), &span_for(502, None));
        let span = rx.try_recv().unwrap();
        let body: Value = serde_json::from_slice(&encode(&body_prefix("gw"), &[span])).unwrap();
        let rs = &body["resourceSpans"][0];
        assert_eq!(
            rs["resource"]["attributes"][0],
            json!({ "key": "service.name", "value": { "stringValue": "gw" } })
        );
        let s = &rs["scopeSpans"][0]["spans"][0];
        assert_eq!(s["traceId"], "4bf92f3577b34da6a3ce929d0e0e4736");
        assert_eq!(s["parentSpanId"], "00f067aa0ba902b7");
        assert_eq!(s["spanId"], hex::encode(c.span_id));
        assert_eq!(s["name"], "GET /api");
        assert_eq!(s["kind"], 2);
        assert_eq!(s["status"]["code"], 2);
        let start: u64 = s["startTimeUnixNano"].as_str().unwrap().parse().unwrap();
        let end: u64 = s["endTimeUnixNano"].as_str().unwrap().parse().unwrap();
        assert_eq!(end - start, 5_000_000);
        let attr = |k: &str| {
            s["attributes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["key"] == k)
                .map(|a| a["value"].clone())
        };
        assert_eq!(
            attr("http.response.status_code"),
            Some(json!({ "intValue": "502" }))
        );
        assert_eq!(
            attr("server.address"),
            Some(json!({ "stringValue": "api.example.com" }))
        );
        assert_eq!(attr("http.route"), Some(json!({ "stringValue": "/api" })));
        assert_eq!(attr("error.type"), Some(json!({ "stringValue": "502" })));
        assert_eq!(
            attr("dwarpal.upstream.address"),
            Some(json!({ "stringValue": "10.0.0.5:9000" }))
        );
    }

    #[test]
    fn escapes_strings_and_joins_spans() {
        let (t, rx) = tracer(1.0);
        let mut r = span_for(200, None);
        r.path = "/a\"b\\c\u{1}d\u{e9}";
        r.host = "";
        t.finish(t.start(Incoming::default()), &r);
        t.finish(t.start(Incoming::default()), &span_for(404, None));
        let spans = [rx.try_recv().unwrap(), rx.try_recv().unwrap()];
        let body: Value = serde_json::from_slice(&encode(&body_prefix("g\"w"), &spans)).unwrap();
        let rs = &body["resourceSpans"][0];
        assert_eq!(
            rs["resource"]["attributes"][0]["value"]["stringValue"],
            "g\"w"
        );
        let got = rs["scopeSpans"][0]["spans"].as_array().unwrap();
        assert_eq!(got.len(), 2);
        let path = got[0]["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["key"] == "url.path")
            .unwrap()["value"]["stringValue"]
            .clone();
        assert_eq!(path, "/a\"b\\c\u{1}d\u{e9}");
        assert!(got[0].get("parentSpanId").is_none());
        assert_eq!(got[1]["status"], json!({}));
    }

    #[test]
    fn keeps_unsampled_spans_out_of_the_queue() {
        let (t, rx) = tracer(0.0);
        let c = t.start(Incoming::default());
        t.finish(c, &span_for(200, None));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn reads_endpoints() {
        let e = Endpoint::parse("http://127.0.0.1:4318").unwrap();
        assert_eq!(
            (e.tls, e.port, e.path.as_str()),
            (false, 4318, "/v1/traces")
        );
        let e = Endpoint::parse("https://otel.example.com/otlp/v1/traces").unwrap();
        assert_eq!(
            (
                e.tls,
                e.host.as_str(),
                e.port,
                e.authority.as_str(),
                e.path.as_str()
            ),
            (
                true,
                "otel.example.com",
                443,
                "otel.example.com",
                "/otlp/v1/traces"
            )
        );
        let e = Endpoint::parse("http://[::1]:4318/v1/traces").unwrap();
        assert_eq!(e.host, "::1");
        for bad in [
            "ftp://x/v1/traces",
            "127.0.0.1:4318",
            "http://u:p@h/v1/traces",
            "nope",
        ] {
            assert!(Endpoint::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn host_names() {
        assert_eq!(host_name("a.example:80"), "a.example");
        assert_eq!(host_name("a.example"), "a.example");
        assert_eq!(host_name("[::1]:80"), "[::1]");
    }

    #[test]
    fn exports_to_a_collector() {
        use std::net::TcpListener;
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let got = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut all = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = s.read(&mut buf).unwrap();
                all.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&all).to_string();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    if body.len() >= len {
                        s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}")
                            .unwrap();
                        return text;
                    }
                }
            }
        });
        let ex = Exporter {
            endpoint: Endpoint::parse(&format!("http://{addr}/v1/traces")).unwrap(),
            headers: vec![("x-token".into(), "t1".into())],
            prefix: body_prefix("gw"),
        };
        ex.post(br#"{"resourceSpans":[]}"#).unwrap();
        let text = got.join().unwrap();
        assert!(text.starts_with("POST /v1/traces HTTP/1.1\r\n"));
        assert!(text.contains("\r\nx-token: t1\r\n"));
        assert!(text.contains("content-type: application/json"));
        assert!(text.ends_with(r#"{"resourceSpans":[]}"#));
    }
}
