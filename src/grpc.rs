// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! gRPC: telling gRPC requests apart, answering them with gRPC status codes
//! when the gateway refuses them itself, and the standard gRPC health check
//! (`grpc.health.v1.Health/Check`) for upstreams.
//!
//! gRPC runs over HTTP/2 with the status in trailers, so proxying it needs
//! no more than HTTP/2 to the upstream (`http2 = true`) and trailers passed
//! on; the engines do that. What is here is the part a gateway adds: a
//! client that speaks gRPC expects `grpc-status`, not a JSON error body, when
//! a key is missing or a limit is hit.

use std::time::Duration;

use async_trait::async_trait;
use bytes::{Buf, Bytes};
use pingora::lb::Backend;
use pingora::lb::health_check::HealthCheck;

/// Whether a `content-type` is gRPC's (`application/grpc`, with or without
/// a `+proto`-style suffix). gRPC-Web is not (see [`web_kind`]): it runs
/// over HTTP/1.1 as well, with its trailers at the end of the body.
pub fn is_grpc(content_type: &[u8]) -> bool {
    let ct = content_type.trim_ascii();
    let Some(rest) = ct
        .get(..16)
        .filter(|p| p.eq_ignore_ascii_case(b"application/grpc"))
        .map(|_| &ct[16..])
    else {
        return false;
    };
    rest.is_empty() || rest[0] == b'+' || rest[0] == b';'
}

/// gRPC status codes the gateway answers with.
pub mod code {
    pub const INVALID_ARGUMENT: u32 = 3;
    pub const DEADLINE_EXCEEDED: u32 = 4;
    pub const PERMISSION_DENIED: u32 = 7;
    pub const RESOURCE_EXHAUSTED: u32 = 8;
    pub const UNIMPLEMENTED: u32 = 12;
    pub const INTERNAL: u32 = 13;
    pub const UNAVAILABLE: u32 = 14;
    pub const UNAUTHENTICATED: u32 = 16;
    pub const UNKNOWN: u32 = 2;
}

/// The gRPC status for an HTTP status the gateway would have answered
/// with, following gRPC's own mapping (doc/http-grpc-status-mapping.md),
/// except that a rate limit (429) or a body over the limit (413) is
/// `RESOURCE_EXHAUSTED`, which is what gRPC clients retry with backoff.
pub fn status_for_http(status: u16) -> u32 {
    match status {
        400 => code::INVALID_ARGUMENT,
        401 => code::UNAUTHENTICATED,
        403 => code::PERMISSION_DENIED,
        404 | 405 | 501 => code::UNIMPLEMENTED,
        408 | 504 => code::DEADLINE_EXCEEDED,
        413 | 429 => code::RESOURCE_EXHAUSTED,
        502 | 503 => code::UNAVAILABLE,
        500 => code::INTERNAL,
        _ => code::UNKNOWN,
    }
}

/// A `grpc-message` value: percent-encoded as the gRPC spec asks (bytes
/// outside printable ASCII, and `%` itself).
pub fn encode_message(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    for &b in message.as_bytes() {
        if (0x20..=0x7e).contains(&b) && b != b'%' {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The headers of a gateway-made gRPC answer, sent as "Trailers-Only": an
/// HTTP 200 head with the status in it and no body. A gRPC-Web call gets
/// its own content type; its clients read a trailers-only status from the
/// head too.
pub fn trailers_only(
    http_status: u16,
    message: &str,
    web: Option<Web>,
) -> [(&'static str, String); 3] {
    let content_type = match web {
        None => "application/grpc",
        Some(Web::Binary) => "application/grpc-web+proto",
        Some(Web::Text) => "application/grpc-web-text+proto",
    };
    [
        ("content-type", content_type.to_string()),
        ("grpc-status", status_for_http(http_status).to_string()),
        ("grpc-message", encode_message(message)),
    ]
}

/// The `grpc-status` in a header or trailer value, when it is a number.
pub fn parse_status(v: &[u8]) -> Option<u32> {
    std::str::from_utf8(v).ok()?.trim().parse().ok()
}

// ---------------------------------------------------------------------------
// gRPC-Web
//
// Browsers can't read HTTP/2 trailers, so gRPC-Web sends the same
// length-prefixed messages with the trailers as one last message of their
// own (flag 0x80) in the body, over HTTP/1.1 or HTTP/2. `-text` variants
// carry the whole body base64-encoded. The gateway turns a gRPC-Web call
// into a plain gRPC one to an `http2` upstream and the answer back.

/// Which gRPC-Web a request speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Web {
    /// `application/grpc-web`, `application/grpc-web+proto`: binary.
    Binary,
    /// `application/grpc-web-text`: the body base64-encoded both ways.
    Text,
}

/// The gRPC-Web flavour of a `content-type`, if it is one.
pub fn web_kind(content_type: &[u8]) -> Option<Web> {
    let ct = content_type.trim_ascii();
    let rest = ct
        .get(..21)
        .filter(|p| p.eq_ignore_ascii_case(b"application/grpc-web-"))
        .map(|_| &ct[21..]);
    if let Some(rest) = rest {
        let text = rest
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"text"));
        let after = rest.get(4..).unwrap_or(b"");
        return (text && (after.is_empty() || after[0] == b'+' || after[0] == b';'))
            .then_some(Web::Text);
    }
    let rest = ct
        .get(..20)
        .filter(|p| p.eq_ignore_ascii_case(b"application/grpc-web"))
        .map(|_| &ct[20..])?;
    (rest.is_empty() || rest[0] == b'+' || rest[0] == b';').then_some(Web::Binary)
}

/// The `+suffix` of a gRPC or gRPC-Web content type (`+proto`, `+json`),
/// or `""`.
fn suffix(content_type: &str) -> &str {
    let ct = content_type.split(';').next().unwrap_or("").trim();
    ct.find('+').map_or("", |i| &ct[i..])
}

/// The `content-type` a gRPC-Web call goes upstream with: plain gRPC, the
/// same message format.
pub fn upstream_content_type(client: &str) -> String {
    format!("application/grpc{}", suffix(client))
}

/// The `content-type` of the answer to a gRPC-Web call, in the client's
/// flavour and message format (`+proto` when it named none).
pub fn web_content_type(web: Web, client: &str) -> String {
    let sfx = match suffix(client) {
        "" => "+proto",
        s => s,
    };
    match web {
        Web::Binary => format!("application/grpc-web{sfx}"),
        Web::Text => format!("application/grpc-web-text{sfx}"),
    }
}

/// Headers the answer to a gRPC-Web call does not carry from the
/// upstream's head (the gateway sets its own `content-type`; the length
/// changes).
pub fn web_drops(name: &str) -> bool {
    name.eq_ignore_ascii_case("content-type")
        || name.eq_ignore_ascii_case("content-length")
        || name.eq_ignore_ascii_case("trailer")
}

/// The trailers as gRPC-Web's last message: flag 0x80, the length, then
/// `name:value\r\n` lines, names in lower case.
pub fn web_trailer_frame<'a>(trailers: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> Bytes {
    let mut block = Vec::with_capacity(64);
    for (name, value) in trailers {
        block.extend(name.bytes().map(|b| b.to_ascii_lowercase()));
        block.push(b':');
        block.extend_from_slice(value);
        block.extend_from_slice(b"\r\n");
    }
    let mut out = Vec::with_capacity(5 + block.len());
    out.push(0x80);
    out.extend_from_slice(&(block.len() as u32).to_be_bytes());
    out.extend_from_slice(&block);
    Bytes::from(out)
}

/// Decodes a `grpc-web-text` request body as it comes. Each 4-character
/// group is decoded on its own, so bodies made of several padded pieces
/// (as some clients send) decode too.
#[derive(Default)]
pub struct TextDecoder {
    held: Vec<u8>,
}

impl TextDecoder {
    /// The bytes that `input` completes; up to three characters wait for
    /// the next piece.
    pub fn feed(&mut self, input: &[u8]) -> Result<Vec<u8>, &'static str> {
        use base64::Engine;
        self.held
            .extend(input.iter().copied().filter(|b| !b.is_ascii_whitespace()));
        let whole = self.held.len() / 4 * 4;
        let mut out = Vec::with_capacity(whole / 4 * 3);
        let mut start = 0;
        // Runs without padding decode at once; a group with padding ends
        // its run.
        for group in 0..whole / 4 {
            let end = group * 4 + 4;
            if self.held[end - 1] == b'=' || end == whole {
                base64::engine::general_purpose::STANDARD
                    .decode_vec(&self.held[start..end], &mut out)
                    .map_err(|_| "the gRPC-Web text body is not base64")?;
                start = end;
            }
        }
        self.held.drain(..whole);
        Ok(out)
    }

    /// Whether the body ended on a whole group.
    pub fn finished(&self) -> bool {
        self.held.is_empty()
    }
}

/// Encodes a `grpc-web-text` answer as it goes, keeping back up to two
/// bytes so every piece but the last is unpadded.
#[derive(Default)]
pub struct TextEncoder {
    held: Vec<u8>,
}

impl TextEncoder {
    pub fn feed(&mut self, input: &[u8]) -> Bytes {
        use base64::Engine;
        self.held.extend_from_slice(input);
        let whole = self.held.len() / 3 * 3;
        let out = base64::engine::general_purpose::STANDARD.encode(&self.held[..whole]);
        self.held.drain(..whole);
        Bytes::from(out)
    }

    /// The rest, padded.
    pub fn finish(&mut self) -> Bytes {
        use base64::Engine;
        let out = base64::engine::general_purpose::STANDARD.encode(&self.held);
        self.held.clear();
        Bytes::from(out)
    }
}

/// What one gRPC-Web answer needs as it goes back to the client: its
/// flavour, and the text encoder when it is `-text`.
pub struct WebAnswer {
    pub web: Web,
    text: TextEncoder,
}

impl WebAnswer {
    pub fn new(web: Web) -> WebAnswer {
        WebAnswer {
            web,
            text: TextEncoder::default(),
        }
    }

    /// A piece of the upstream's body, as the client gets it.
    pub fn body(&mut self, data: &[u8]) -> Bytes {
        match self.web {
            Web::Binary => Bytes::copy_from_slice(data),
            Web::Text => self.text.feed(data),
        }
    }

    /// The end of the answer: the trailers (none for an answer that ended
    /// without them) as the last message, and what the text encoder held.
    pub fn end<'a>(
        &mut self,
        trailers: Option<impl IntoIterator<Item = (&'a str, &'a [u8])>>,
    ) -> Bytes {
        let frame = trailers.map(web_trailer_frame);
        match (self.web, frame) {
            (Web::Binary, Some(f)) => f,
            (Web::Binary, None) => Bytes::new(),
            (Web::Text, f) => {
                let mut out = self.text.feed(b"").to_vec();
                if let Some(f) = f {
                    out.extend_from_slice(&self.text.feed(&f));
                }
                out.extend_from_slice(&self.text.finish());
                Bytes::from(out)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Health checks

/// The body of a `HealthCheckRequest { service }`, as one gRPC message:
/// a flag byte (not compressed), the length, then the protobuf.
pub fn health_request(service: &str) -> Bytes {
    let mut pb = Vec::with_capacity(service.len() + 4);
    if !service.is_empty() {
        pb.push(0x0a); // field 1, length-delimited
        put_varint(&mut pb, service.len() as u64);
        pb.extend_from_slice(service.as_bytes());
    }
    let mut msg = Vec::with_capacity(5 + pb.len());
    msg.push(0);
    msg.extend_from_slice(&(pb.len() as u32).to_be_bytes());
    msg.extend_from_slice(&pb);
    Bytes::from(msg)
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn get_varint(b: &mut &[u8]) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = b.split_first()?;
        *b = rest;
        v |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// `SERVING` in `HealthCheckResponse.status`.
const SERVING: u64 = 1;

/// Reads a `HealthCheckResponse` message (with its 5-byte gRPC prefix) and
/// returns its status; fields it doesn't know are skipped.
pub fn health_status(body: &[u8]) -> Option<u64> {
    if body.len() < 5 || body[0] != 0 {
        return None;
    }
    let len = u32::from_be_bytes([body[1], body[2], body[3], body[4]]) as usize;
    let mut pb = body.get(5..5 + len)?;
    // proto3 leaves out a field at its default, UNKNOWN (0).
    let mut status = 0;
    while !pb.is_empty() {
        let key = get_varint(&mut pb)?;
        match (key >> 3, key & 7) {
            (1, 0) => status = get_varint(&mut pb)?,
            (_, 0) => {
                get_varint(&mut pb)?;
            }
            (_, 1) => pb = pb.get(8..)?,
            (_, 2) => {
                let n = get_varint(&mut pb)? as usize;
                pb = pb.get(n..)?;
            }
            (_, 5) => pb = pb.get(4..)?,
            _ => return None,
        }
    }
    Some(status)
}

/// An upstream health check that calls `grpc.health.v1.Health/Check` over
/// HTTP/2, cleartext or TLS as the upstream is set up.
pub struct GrpcHealthCheck {
    pub service: String,
    pub tls: bool,
    pub sni: String,
    pub authority: String,
    pub timeout: Duration,
    pub consecutive_failure: usize,
    pub consecutive_success: usize,
}

fn check_error(why: impl Into<String>) -> Box<pingora::Error> {
    pingora::Error::explain(
        pingora::ErrorType::CustomCode("grpc health check", 1),
        why.into(),
    )
}

impl GrpcHealthCheck {
    async fn call(&self, addr: std::net::SocketAddr) -> Result<(), String> {
        let tcp = tokio::net::TcpStream::connect(addr)
            .await
            .map_err(|e| e.to_string())?;
        let _ = tcp.set_nodelay(true);
        if self.tls {
            let name = rustls::pki_types::ServerName::try_from(self.sni.clone())
                .map_err(|e| e.to_string())?;
            let config = crate::fastcore::tls_config_h2().map_err(|e| e.to_string())?;
            let tls = tokio_rustls::TlsConnector::from(config)
                .connect(name, tcp)
                .await
                .map_err(|e| e.to_string())?;
            if tls.get_ref().1.alpn_protocol() != Some(b"h2") {
                return Err("the target does not offer HTTP/2".into());
            }
            self.exchange(tls, "https").await
        } else {
            self.exchange(tcp, "http").await
        }
    }

    async fn exchange<T>(&self, io: T, scheme: &str) -> Result<(), String>
    where
        T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (client, conn) = h2::client::handshake(io).await.map_err(|e| e.to_string())?;
        let driver = tokio::spawn(async move {
            let _ = conn.await;
        });
        let result = async {
            let mut client = client.ready().await.map_err(|e| e.to_string())?;
            let req = http::Request::builder()
                .method("POST")
                .uri(format!(
                    "{scheme}://{}/grpc.health.v1.Health/Check",
                    self.authority
                ))
                .header("content-type", "application/grpc")
                .header("te", "trailers")
                .header("user-agent", "dwarpal-health-check")
                .body(())
                .map_err(|e| e.to_string())?;
            let (resp, mut send) = client.send_request(req, false).map_err(|e| e.to_string())?;
            send.send_data(health_request(&self.service), true)
                .map_err(|e| e.to_string())?;
            let resp = resp.await.map_err(|e| e.to_string())?;
            if resp.status() != http::StatusCode::OK {
                return Err(format!("HTTP status {}", resp.status().as_u16()));
            }
            let head_status = resp
                .headers()
                .get("grpc-status")
                .and_then(|v| parse_status(v.as_bytes()));
            let mut body = resp.into_body();
            let mut data = bytes::BytesMut::new();
            while let Some(chunk) = body.data().await {
                let chunk = chunk.map_err(|e| e.to_string())?;
                let _ = body.flow_control().release_capacity(chunk.len());
                data.extend_from_slice(chunk.chunk());
                if data.len() > 64 * 1024 {
                    return Err("health answer too large".into());
                }
            }
            let trailers = body.trailers().await.map_err(|e| e.to_string())?;
            let grpc_status = head_status.or_else(|| {
                trailers
                    .as_ref()
                    .and_then(|t| t.get("grpc-status"))
                    .and_then(|v| parse_status(v.as_bytes()))
            });
            match grpc_status {
                Some(0) => {}
                Some(c) => return Err(format!("gRPC status {c}")),
                None => return Err("no gRPC status".into()),
            }
            match health_status(&data) {
                Some(SERVING) => Ok(()),
                Some(s) => Err(format!("health status {s}, not SERVING")),
                None => Err("unreadable health answer".into()),
            }
        }
        .await;
        driver.abort();
        result
    }
}

#[async_trait]
impl HealthCheck for GrpcHealthCheck {
    async fn check(&self, target: &Backend) -> pingora::Result<()> {
        let Some(addr) = target.addr.as_inet().copied() else {
            return Err(check_error("not an IP address"));
        };
        match tokio::time::timeout(self.timeout, self.call(addr)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(check_error(e)),
            Err(_) => Err(check_error("timed out")),
        }
    }

    fn health_threshold(&self, success: bool) -> usize {
        if success {
            self.consecutive_success
        } else {
            self.consecutive_failure
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grpc_content_types() {
        assert!(is_grpc(b"application/grpc"));
        assert!(is_grpc(b"application/grpc+proto"));
        assert!(is_grpc(b"Application/GRPC; charset=utf-8"));
        assert!(!is_grpc(b"application/grpc-web"));
        assert!(!is_grpc(b"application/grpc-web+proto"));
        assert!(!is_grpc(b"application/json"));
        assert!(!is_grpc(b""));
    }

    #[test]
    fn grpc_web_content_types() {
        assert_eq!(web_kind(b"application/grpc-web"), Some(Web::Binary));
        assert_eq!(web_kind(b"application/grpc-web+proto"), Some(Web::Binary));
        assert_eq!(web_kind(b"Application/gRPC-Web-Text"), Some(Web::Text));
        assert_eq!(
            web_kind(b"application/grpc-web-text+proto; charset=x"),
            Some(Web::Text)
        );
        assert_eq!(web_kind(b"application/grpc-webby"), None);
        assert_eq!(web_kind(b"application/grpc-web-textual"), None);
        assert_eq!(web_kind(b"application/grpc"), None);
        assert_eq!(
            upstream_content_type("application/grpc-web+proto"),
            "application/grpc+proto"
        );
        assert_eq!(
            upstream_content_type("application/grpc-web-text"),
            "application/grpc"
        );
        assert_eq!(
            web_content_type(Web::Text, "application/grpc-web-text"),
            "application/grpc-web-text+proto"
        );
        assert_eq!(
            web_content_type(Web::Binary, "application/grpc-web+json"),
            "application/grpc-web+json"
        );
    }

    #[test]
    fn grpc_web_trailer_frames() {
        let f = web_trailer_frame([("grpc-status", &b"0"[..]), ("Grpc-Message", &b"ok"[..])]);
        assert_eq!(f[0], 0x80);
        assert_eq!(&f[1..5], &32u32.to_be_bytes());
        assert_eq!(&f[5..], b"grpc-status:0\r\ngrpc-message:ok\r\n");
    }

    #[test]
    fn grpc_web_text_both_ways() {
        use base64::Engine;
        let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        // Two padded pieces back to back, fed a few characters at a time.
        let body = format!("{}{}", b64(&frame_of(b"hi")), b64(&frame_of(b"there!")));
        let mut d = TextDecoder::default();
        let mut got = Vec::new();
        for piece in body.as_bytes().chunks(3) {
            got.extend(d.feed(piece).unwrap());
        }
        assert!(d.finished());
        let mut want = frame_of(b"hi");
        want.extend(frame_of(b"there!"));
        assert_eq!(got, want);
        assert!(TextDecoder::default().feed(b"!!!!").is_err());

        let mut a = WebAnswer::new(Web::Text);
        let mut out = Vec::new();
        for piece in want.chunks(4) {
            out.extend_from_slice(&a.body(piece));
        }
        out.extend_from_slice(&a.end(Some([("grpc-status", &b"0"[..])])));
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&out)
            .unwrap();
        let mut all = want.clone();
        all.extend_from_slice(&web_trailer_frame([("grpc-status", &b"0"[..])]));
        assert_eq!(decoded, all);

        let mut a = WebAnswer::new(Web::Binary);
        assert_eq!(&a.body(b"abc")[..], b"abc");
        assert!(a.end(None::<[(&str, &[u8]); 0]>).is_empty());
    }

    fn frame_of(msg: &[u8]) -> Vec<u8> {
        let mut b = vec![0];
        b.extend_from_slice(&(msg.len() as u32).to_be_bytes());
        b.extend_from_slice(msg);
        b
    }

    #[test]
    fn statuses_follow_grpc_mapping() {
        assert_eq!(status_for_http(401), code::UNAUTHENTICATED);
        assert_eq!(status_for_http(403), code::PERMISSION_DENIED);
        assert_eq!(status_for_http(404), code::UNIMPLEMENTED);
        assert_eq!(status_for_http(429), code::RESOURCE_EXHAUSTED);
        assert_eq!(status_for_http(502), code::UNAVAILABLE);
        assert_eq!(status_for_http(503), code::UNAVAILABLE);
        assert_eq!(status_for_http(504), code::DEADLINE_EXCEEDED);
        assert_eq!(status_for_http(418), code::UNKNOWN);
    }

    #[test]
    fn messages_are_percent_encoded() {
        assert_eq!(encode_message("rate limit hit"), "rate limit hit");
        assert_eq!(encode_message("100% sure"), "100%25 sure");
        assert_eq!(encode_message("née\n"), "n%C3%A9e%0A");
    }

    #[test]
    fn health_messages_round_trip() {
        assert_eq!(&health_request("")[..], &[0, 0, 0, 0, 0]);
        assert_eq!(
            &health_request("foo")[..],
            &[0, 0, 0, 0, 5, 0x0a, 3, b'f', b'o', b'o']
        );
        // HealthCheckResponse { status: SERVING }
        assert_eq!(health_status(&[0, 0, 0, 0, 2, 0x08, 1]), Some(1));
        // NOT_SERVING, with an unknown string field before it.
        assert_eq!(
            health_status(&[0, 0, 0, 0, 6, 0x12, 2, b'h', b'i', 0x08, 2]),
            Some(2)
        );
        // Empty message: status left at its default, UNKNOWN.
        assert_eq!(health_status(&[0, 0, 0, 0, 0]), Some(0));
        assert_eq!(health_status(&[1, 0, 0, 0, 0]), None);
        assert_eq!(health_status(&[0, 0, 0, 0, 9, 0x08]), None);
    }
}
