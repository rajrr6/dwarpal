//! Request shaping on a route: CORS, header changes both ways, path
//! rewrites, redirects and a request body size limit.
//!
//! Both engines ask this module; it only decides. Header changes come out
//! as the same `set_headers` / `remove_headers` lists plugins produce, so
//! the engines apply them the way they already apply a plugin's, and a
//! plugin on the same route runs after shaping and wins where both set one
//! header.
//!
//! ```toml
//! [[route]]
//! name = "orders"
//! path_prefix = "/api/orders"
//! upstream = "orders"
//! max_body_bytes = 1048576
//! https_only = true
//!
//! [route.cors]
//! allow_origins = ["https://shop.example.com", "https://*.example.com"]
//! allow_credentials = true
//!
//! [route.rewrite]
//! from = "^/api/orders/(\\d+)$"
//! to = "/v2/orders/$1"
//!
//! [route.request_headers]
//! set = { "x-env" = "prod", "x-caller" = "$consumer" }
//! remove = ["cookie"]
//! rename = { "x-old-trace" = "x-trace" }
//!
//! [route.response_headers]
//! remove = ["server", "x-powered-by"]
//!
//! [route.compress]
//! min_bytes = 1024
//! ```

use std::collections::BTreeMap;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::config::RouteConfig;
use crate::plugins::{Answer, RequestAction, ResponseAction};

fn is_false(b: &bool) -> bool {
    !*b
}

/// Browser cross-origin access to a route.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CorsConfig {
    /// Origins allowed, such as `https://app.example.com`. A leading
    /// wildcard (`https://*.example.com`) allows its subdomains; `*`
    /// allows any origin (not with `allow_credentials`).
    pub allow_origins: Vec<String>,
    /// Methods a preflight allows. Empty: the route's own methods, or the
    /// usual ones when the route takes any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_methods: Vec<String>,
    /// Request headers a preflight allows. Empty: whatever the browser
    /// asks for (the route's own sign-in still applies).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_headers: Vec<String>,
    /// Response headers the browser's script may read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expose_headers: Vec<String>,
    /// Let the browser send cookies and other credentials.
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_credentials: bool,
    /// How long a browser may keep a preflight's answer. Default 600.
    #[serde(default = "default_max_age")]
    pub max_age_secs: u32,
}

fn default_max_age() -> u32 {
    600
}

/// Header changes for one direction.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HeaderRules {
    /// Headers to set, replacing any of that name. On requests, values may
    /// hold `$consumer`, `$client_ip`, `$request_id` and `$route`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub set: BTreeMap<String, String>,
    /// Headers to remove.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove: Vec<String>,
    /// Headers to rename, old name to new; the value is kept.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rename: BTreeMap<String, String>,
}

impl HeaderRules {
    fn is_empty(&self) -> bool {
        self.set.is_empty() && self.remove.is_empty() && self.rename.is_empty()
    }
}

/// A path rewrite: the first match of `from` in the path sent upstream
/// (after `strip_prefix`) is replaced by `to`, where `$1`, `$name` and the
/// like are the regex's groups. A path it doesn't match goes as it is.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RewriteConfig {
    pub from: String,
    pub to: String,
}

/// Answer every request on the route with a redirect instead of
/// forwarding it.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RedirectConfig {
    /// Where to: a URL or a path. `$host`, `$path` (the request's path) and
    /// `$rest` (the path after `path_prefix`) are filled in; the query is
    /// kept.
    pub to: String,
    /// 301, 302, 303, 307 or 308 (default).
    #[serde(default = "default_redirect_status")]
    pub status: u16,
}

fn default_redirect_status() -> u16 {
    308
}

/// Compress responses for clients that accept it: brotli or gzip.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CompressConfig {
    /// Smaller answers (by `content-length`) go as they are. Default 1024.
    #[serde(default = "default_min_bytes")]
    pub min_bytes: u64,
    /// Content types to compress, such as `text/html` or `text/*`. Empty:
    /// text, JSON, JavaScript, XML and SVG.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
}

fn default_min_bytes() -> u64 {
    1024
}

const DEFAULT_TYPES: &[&str] = &[
    "text/*",
    "application/json",
    "application/javascript",
    "application/xml",
    "application/x-ndjson",
    "application/graphql-response+json",
    "image/svg+xml",
];

/// A content coding the gateway writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Br,
    Gzip,
}

impl Encoding {
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Br => "br",
            Encoding::Gzip => "gzip",
        }
    }

    /// The coding a client's `accept-encoding` prefers among the two,
    /// brotli first when both are equally welcome.
    pub fn pick(accept: &str) -> Option<Encoding> {
        let (mut br, mut gzip, mut star) = (None, None, None);
        for item in accept.split(',') {
            let mut parts = item.split(';');
            let name = parts.next().unwrap_or("").trim();
            let q = parts
                .find_map(|p| p.trim().strip_prefix("q=").or(p.trim().strip_prefix("Q=")))
                .and_then(|q| q.trim().parse::<f32>().ok())
                .unwrap_or(1.0);
            if name.eq_ignore_ascii_case("br") {
                br = Some(q);
            } else if name.eq_ignore_ascii_case("gzip") || name.eq_ignore_ascii_case("x-gzip") {
                gzip = Some(q);
            } else if name == "*" {
                star = Some(q);
            }
        }
        let br = br.or(star).unwrap_or(0.0);
        let gzip = gzip.or(star).unwrap_or(0.0);
        if br <= 0.0 && gzip <= 0.0 {
            None
        } else if br >= gzip {
            Some(Encoding::Br)
        } else {
            Some(Encoding::Gzip)
        }
    }
}

/// Compresses one response body as it streams. Each piece is flushed, so
/// a streamed answer (server-sent events, say) still arrives piece by
/// piece.
pub enum Encoder {
    Gzip(flate2::write::GzEncoder<Vec<u8>>),
    Br(Box<brotli::CompressorWriter<Vec<u8>>>),
}

/// The brotli window, as a power of two: the answer's size when it is
/// known, from 64 KiB up to 4 MiB, else 256 KiB. A window far larger than
/// the answer buys nothing, and brotli sets the whole window up at the
/// second piece of a stream: with a 4 MiB window that cost ten times the
/// compressing itself on an 8 KiB answer (bench/load).
fn brotli_window(len: Option<u64>) -> u32 {
    match len {
        Some(n) => (64 - n.saturating_sub(1).leading_zeros()).clamp(16, 22),
        None => 18,
    }
}

impl Encoder {
    /// An encoder for an answer of unknown size.
    pub fn new(e: Encoding) -> Encoder {
        Encoder::sized(e, None)
    }

    /// An encoder for an answer of `len` bytes, when the upstream said.
    pub fn sized(e: Encoding, len: Option<u64>) -> Encoder {
        match e {
            Encoding::Gzip => Encoder::Gzip(flate2::write::GzEncoder::new(
                Vec::new(),
                flate2::Compression::new(6),
            )),
            // Quality 4: fast enough for a proxy, and still well ahead of
            // gzip on text.
            Encoding::Br => Encoder::Br(Box::new(brotli::CompressorWriter::new(
                Vec::new(),
                16 * 1024,
                4,
                brotli_window(len),
            ))),
        }
    }

    /// Compresses `data` and returns what is ready to send.
    pub fn feed(&mut self, data: &[u8]) -> std::io::Result<Vec<u8>> {
        use std::io::Write;
        match self {
            Encoder::Gzip(g) => {
                g.write_all(data)?;
                g.flush()?;
                Ok(std::mem::take(g.get_mut()))
            }
            Encoder::Br(b) => {
                b.write_all(data)?;
                b.flush()?;
                Ok(std::mem::take(b.get_mut()))
            }
        }
    }

    /// Ends the stream and returns the last bytes.
    pub fn finish(self) -> std::io::Result<Vec<u8>> {
        match self {
            Encoder::Gzip(g) => g.finish(),
            Encoder::Br(b) => Ok(b.into_inner()),
        }
    }
}

fn type_matches(pattern: &str, ctype: &str) -> bool {
    match pattern.strip_suffix("/*") {
        Some(major) => ctype
            .split_once('/')
            .is_some_and(|(m, _)| m.eq_ignore_ascii_case(major)),
        None => pattern.eq_ignore_ascii_case(ctype),
    }
}

/// Request headers shaping may not touch: framing, hop-by-hop headers and
/// the ones the gateway writes itself.
const RESERVED_REQUEST: &[&str] = &[
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "upgrade",
    "te",
    "trailer",
    "proxy-connection",
    "x-request-id",
    "x-forwarded-for",
    "x-forwarded-proto",
    "traceparent",
    "tracestate",
    "content-digest",
    crate::signing::HEADER,
    crate::fastcore::CONSUMER_AUTH_HEADER,
];

const RESERVED_RESPONSE: &[&str] = &[
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "upgrade",
    "trailer",
    "x-request-id",
    "ratelimit-limit",
    "ratelimit-remaining",
    "ratelimit-reset",
    "alt-svc",
];

fn token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn header_value(s: &str) -> bool {
    s.bytes()
        .all(|b| b == b'\t' || (0x20..0x7f).contains(&b) || b >= 0x80)
}

fn check_rules(
    r: &HeaderRules,
    reserved: &[&str],
    extra_reserved: &[&str],
    what: &str,
) -> Result<(), String> {
    let names = r
        .set
        .keys()
        .chain(r.remove.iter())
        .chain(r.rename.keys())
        .chain(r.rename.values());
    for n in names {
        if !token(n) {
            return Err(format!("{what} header name '{n}' is not valid"));
        }
        if reserved
            .iter()
            .chain(extra_reserved)
            .any(|x| crate::fastcore::eq_hdr(n.as_bytes(), x))
        {
            return Err(format!("{what} header '{n}' is set by the gateway itself"));
        }
    }
    for (n, v) in &r.set {
        if !header_value(v) {
            return Err(format!("{what} header '{n}' has a value that is not valid"));
        }
    }
    Ok(())
}

/// Checks a route's shaping settings; the message names what is wrong.
pub fn check(r: &RouteConfig, api_key_header: &str, consumer_header: &str) -> Result<(), String> {
    if let Some(c) = &r.cors {
        if c.allow_origins.is_empty() {
            return Err("cors.allow_origins is empty".into());
        }
        for o in &c.allow_origins {
            if o == "*" {
                if c.allow_credentials {
                    return Err(
                        "cors: allow_origins \"*\" cannot go with allow_credentials; list the origins"
                            .into(),
                    );
                }
                continue;
            }
            let ok = (o.starts_with("https://") || o.starts_with("http://"))
                && !o.ends_with('/')
                && o.bytes().all(|b| b.is_ascii_graphic())
                && o.split("://").nth(1).is_some_and(|h| {
                    !h.is_empty() && !h.contains('/') && (!h.contains('*') || h.starts_with("*."))
                });
            if !ok {
                return Err(format!(
                    "cors origin '{o}' must look like https://app.example.com or https://*.example.com"
                ));
            }
        }
        for m in &c.allow_methods {
            if !token(m) || !m.bytes().all(|b| b.is_ascii_uppercase()) {
                return Err(format!("cors method '{m}' must be upper case"));
            }
        }
        for h in c.allow_headers.iter().chain(&c.expose_headers) {
            if h != "*" && !token(h) {
                return Err(format!("cors header '{h}' is not valid"));
            }
        }
    }
    let gateway = [api_key_header, consumer_header];
    if let Some(h) = &r.request_headers {
        check_rules(h, RESERVED_REQUEST, &gateway, "request")?;
    }
    if let Some(h) = &r.response_headers {
        check_rules(h, RESERVED_RESPONSE, &[], "response")?;
    }
    if let Some(w) = &r.rewrite {
        Regex::new(&w.from).map_err(|e| format!("rewrite.from is not a valid regex: {e}"))?;
        if !w.to.starts_with('/') {
            return Err("rewrite.to must start with '/'".into());
        }
        if w.to.contains('?') || !header_value(&w.to) || w.to.contains(' ') {
            return Err("rewrite.to must be a path, without a query or spaces".into());
        }
    }
    if let Some(d) = &r.redirect {
        if ![301, 302, 303, 307, 308].contains(&d.status) {
            return Err("redirect.status must be 301, 302, 303, 307 or 308".into());
        }
        let t = d.to.as_str();
        let ok = (t.starts_with('/') && !t.starts_with("//"))
            || t.starts_with("https://")
            || t.starts_with("http://");
        if !ok || !t.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("redirect.to must be a path or an http(s) URL, without spaces".into());
        }
    }
    if let Some(c) = &r.compress {
        for t in &c.types {
            let ok = t
                .split_once('/')
                .is_some_and(|(a, b)| token(a) && (b == "*" || token(b)));
            if !ok {
                return Err(format!(
                    "compress type '{t}' must look like text/html or text/*"
                ));
            }
        }
    }
    if r.max_body_bytes == Some(0) {
        return Err("max_body_bytes must be at least 1".into());
    }
    Ok(())
}

/// One route's shaping, compiled.
#[derive(Debug)]
pub struct Shape {
    cors: Option<CorsConfig>,
    /// The methods a preflight allows, joined.
    cors_methods: String,
    request: HeaderRules,
    response: HeaderRules,
    rewrite: Option<(Regex, String)>,
    redirect: Option<RedirectConfig>,
    https_only: bool,
    prefix: String,
    max_body: Option<u64>,
    compress: Option<CompressConfig>,
}

/// What a request looks like to `Shape::early`.
pub struct Incoming<'a> {
    pub method: &'a str,
    /// The path, without the query.
    pub path: &'a str,
    pub query: Option<&'a str>,
    pub host: &'a str,
    pub https: bool,
    pub origin: Option<&'a str>,
    /// `access-control-request-method`: set on a CORS preflight.
    pub preflight_method: Option<&'a str>,
    pub preflight_headers: Option<&'a str>,
}

/// Values a request header may be set from.
pub struct Vars<'a> {
    pub consumer: Option<&'a str>,
    pub client_ip: &'a str,
    pub request_id: &'a str,
    pub route: &'a str,
}

impl Shape {
    /// `None` when the route has no shaping.
    pub fn build(r: &RouteConfig) -> Result<Option<Shape>, String> {
        let request = r.request_headers.clone().unwrap_or_default();
        let response = r.response_headers.clone().unwrap_or_default();
        if r.cors.is_none()
            && request.is_empty()
            && response.is_empty()
            && r.rewrite.is_none()
            && r.redirect.is_none()
            && !r.https_only
            && r.max_body_bytes.is_none()
            && r.compress.is_none()
        {
            return Ok(None);
        }
        let rewrite = match &r.rewrite {
            Some(w) => Some((
                Regex::new(&w.from).map_err(|e| format!("route '{}': {e}", r.name))?,
                w.to.clone(),
            )),
            None => None,
        };
        let cors_methods = match &r.cors {
            Some(c) if !c.allow_methods.is_empty() => c.allow_methods.join(", "),
            _ if !r.methods.is_empty() => {
                let mut m = r.methods.clone();
                if !m.iter().any(|x| x == "OPTIONS") {
                    m.push("OPTIONS".into());
                }
                m.join(", ")
            }
            _ => "GET, HEAD, POST, PUT, PATCH, DELETE, OPTIONS".into(),
        };
        Ok(Some(Shape {
            cors: r.cors.clone(),
            cors_methods,
            request,
            response,
            rewrite,
            redirect: r.redirect.clone(),
            https_only: r.https_only,
            prefix: r.path_prefix.clone(),
            max_body: r.max_body_bytes,
            compress: r.compress.clone(),
        }))
    }

    /// The largest request body the route takes.
    pub fn max_body(&self) -> Option<u64> {
        self.max_body
    }

    /// Whether the route has CORS settings, so the request's `origin`
    /// matters to its response.
    pub fn has_cors(&self) -> bool {
        self.cors.is_some()
    }

    pub fn has_request_rules(&self) -> bool {
        !self.request.is_empty()
    }

    pub fn has_compress(&self) -> bool {
        self.compress.is_some()
    }

    /// The smallest answer worth compressing, when the route compresses.
    pub fn compress_min_bytes(&self) -> Option<u64> {
        self.compress.as_ref().map(|c| c.min_bytes)
    }

    /// The coding to compress this answer with, if any: the route
    /// compresses, the client accepts it, and the answer is an
    /// uncompressed body of a listed type, large enough, that the upstream
    /// didn't ask to keep as is.
    pub fn compression(
        &self,
        accept: Option<&str>,
        status: u16,
        headers: &[(&str, &str)],
    ) -> Option<Encoding> {
        let c = self.compress.as_ref()?;
        if status < 200 || matches!(status, 204 | 206 | 304) {
            return None;
        }
        let enc = Encoding::pick(accept?)?;
        let get = |n: &str| {
            headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(n))
                .map(|(_, v)| v.trim())
        };
        if get("content-encoding").is_some_and(|v| !v.eq_ignore_ascii_case("identity"))
            || get("content-range").is_some()
            || get("cache-control").is_some_and(|v| v.to_ascii_lowercase().contains("no-transform"))
        {
            return None;
        }
        if get("content-length")
            .and_then(|v| v.parse::<u64>().ok())
            .is_some_and(|n| n < c.min_bytes.max(1))
        {
            return None;
        }
        let ctype = get("content-type")?.split(';').next().unwrap_or("").trim();
        let listed = if c.types.is_empty() {
            DEFAULT_TYPES.iter().any(|t| type_matches(t, ctype))
                || ctype.ends_with("+json")
                || ctype.ends_with("+xml")
        } else {
            c.types.iter().any(|t| type_matches(t, ctype))
        };
        listed.then_some(enc)
    }

    pub fn has_response_rules(&self) -> bool {
        !self.response.is_empty() || self.cors.is_some()
    }

    /// The CORS headers an answer to a request from `origin` carries:
    /// none when the route has no CORS or the origin isn't allowed. The
    /// gateway's own error answers carry them too, so a browser's script
    /// can read why a call failed.
    pub fn cors_headers(&self, origin: &str) -> Vec<(String, String)> {
        let Some(cors) = &self.cors else {
            return Vec::new();
        };
        let Some(allow) = allowed_origin(cors, origin) else {
            return Vec::new();
        };
        let mut h = vec![("access-control-allow-origin".into(), allow.to_string())];
        if cors.allow_credentials {
            h.push(("access-control-allow-credentials".into(), "true".into()));
        }
        if !cors.expose_headers.is_empty() {
            h.push((
                "access-control-expose-headers".into(),
                cors.expose_headers.join(", "),
            ));
        }
        h
    }

    /// An answer the gateway gives itself, before any sign-in: a redirect
    /// to HTTPS or elsewhere, or the answer to a CORS preflight.
    pub fn early(&self, req: &Incoming<'_>) -> Option<Answer> {
        if self.https_only && !req.https {
            let mut to = format!("https://{}{}", req.host, req.path);
            if let Some(q) = req.query {
                to.push('?');
                to.push_str(q);
            }
            // 308 keeps the method and body, so a POST stays a POST.
            return Some(redirect_answer(308, to));
        }
        if let Some(d) = &self.redirect {
            let rest = crate::router::strip_path_prefix(&self.prefix, req.path);
            let mut to =
                d.to.replace("$host", req.host)
                    .replace("$rest", &rest)
                    .replace("$path", req.path);
            if let Some(q) = req.query.filter(|q| !q.is_empty()) {
                to.push(if to.contains('?') { '&' } else { '?' });
                to.push_str(q);
            }
            return Some(redirect_answer(d.status, to));
        }
        let cors = self.cors.as_ref()?;
        if req.method != "OPTIONS" || req.preflight_method.is_none() {
            return None;
        }
        let origin = req.origin?;
        let Some(allow) = allowed_origin(cors, origin) else {
            return Some(Answer {
                status: 403,
                headers: vec![
                    ("content-type".into(), "application/json".into()),
                    ("vary".into(), "origin".into()),
                ],
                body: br#"{"error":"forbidden","message":"this origin may not call this route"}"#
                    .to_vec(),
            });
        };
        let mut headers = vec![
            ("access-control-allow-origin".into(), allow.to_string()),
            (
                "access-control-allow-methods".into(),
                self.cors_methods.clone(),
            ),
        ];
        let asked = req
            .preflight_headers
            .map(str::trim)
            .filter(|h| !h.is_empty() && h.split(',').all(|t| token(t.trim())));
        if !cors.allow_headers.is_empty() {
            headers.push((
                "access-control-allow-headers".into(),
                cors.allow_headers.join(", "),
            ));
        } else if let Some(h) = asked {
            headers.push(("access-control-allow-headers".into(), h.to_string()));
        }
        if cors.allow_credentials {
            headers.push(("access-control-allow-credentials".into(), "true".into()));
        }
        headers.push((
            "access-control-max-age".into(),
            cors.max_age_secs.to_string(),
        ));
        headers.push((
            "vary".into(),
            "origin, access-control-request-method, access-control-request-headers".into(),
        ));
        Some(Answer {
            status: 204,
            headers,
            body: Vec::new(),
        })
    }

    /// The path to send upstream, after `strip_prefix`: rewritten, or
    /// `None` when there is no rewrite or it doesn't match. `Err` when the
    /// result is a path the gateway won't send.
    pub fn rewrite(&self, path: &str) -> Option<Result<String, &'static str>> {
        let (re, to) = self.rewrite.as_ref()?;
        if !re.is_match(path) {
            return None;
        }
        let new = re.replacen(path, 1, to.as_str()).into_owned();
        Some(match crate::router::path_problem(&new) {
            Some(p) => Err(p),
            None => Ok(new),
        })
    }

    /// The request header changes, given the request's headers.
    pub fn request<'h>(&self, headers: &[(&'h str, &'h str)], vars: &Vars<'_>) -> RequestAction {
        let mut a = RequestAction::default();
        apply(
            &self.request,
            headers,
            &mut a.set_headers,
            &mut a.remove_headers,
            |v| fill(v, vars),
        );
        a
    }

    /// The response header changes, given the response's headers and the
    /// request's `origin`.
    pub fn response<'h>(
        &self,
        origin: Option<&str>,
        headers: &[(&'h str, &'h str)],
    ) -> ResponseAction {
        let mut a = ResponseAction::default();
        apply(
            &self.response,
            headers,
            &mut a.set_headers,
            &mut a.remove_headers,
            str::to_string,
        );
        if let Some(cors) = &self.cors {
            // The gateway answers for the route's CORS, not the upstream.
            for n in [
                "access-control-allow-origin",
                "access-control-allow-credentials",
                "access-control-expose-headers",
                "access-control-allow-methods",
                "access-control-allow-headers",
                "access-control-max-age",
            ] {
                a.remove_headers.push(n.into());
            }
            if let Some(o) = origin {
                a.set_headers.extend(self.cors_headers(o));
            }
            // The answer differs by origin unless every origin gets "*".
            let any = cors.allow_origins.iter().any(|o| o == "*");
            if !any
                && !a
                    .set_headers
                    .iter()
                    .any(|(n, _)| n.eq_ignore_ascii_case("vary"))
            {
                let old: Vec<&str> = headers
                    .iter()
                    .filter(|(n, _)| n.eq_ignore_ascii_case("vary"))
                    .map(|(_, v)| *v)
                    .collect();
                let has = old
                    .iter()
                    .flat_map(|v| v.split(','))
                    .any(|t| t.trim().eq_ignore_ascii_case("origin") || t.trim() == "*");
                if !has {
                    let mut v = old.join(", ");
                    if !v.is_empty() {
                        v.push_str(", ");
                    }
                    v.push_str("origin");
                    a.set_headers.push(("vary".into(), v));
                }
            }
        }
        a
    }
}

/// The header changes a compressed answer needs, added to `a`: no length
/// (the body goes chunked), the coding, `vary: accept-encoding`, and a
/// strong ETag made weak, since the bytes differ.
pub fn compressed_headers(enc: Encoding, headers: &[(&str, &str)], a: &mut ResponseAction) {
    a.remove_headers.push("content-length".into());
    a.remove_headers.push("transfer-encoding".into());
    a.remove_headers.push("content-encoding".into());
    a.set_headers
        .retain(|(n, _)| !n.eq_ignore_ascii_case("content-encoding"));
    a.set_headers
        .push(("content-encoding".into(), enc.name().into()));
    let vary_has = |v: &str| {
        v.split(',')
            .any(|t| t.trim().eq_ignore_ascii_case("accept-encoding") || t.trim() == "*")
    };
    if let Some((_, v)) = a
        .set_headers
        .iter_mut()
        .find(|(n, _)| n.eq_ignore_ascii_case("vary"))
    {
        if !vary_has(v) {
            v.push_str(", accept-encoding");
        }
    } else {
        let old: Vec<&str> = headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case("vary"))
            .map(|(_, v)| *v)
            .collect();
        if !old.iter().any(|v| vary_has(v)) {
            let mut v = old.join(", ");
            if !v.is_empty() {
                v.push_str(", ");
            }
            v.push_str("accept-encoding");
            a.set_headers.push(("vary".into(), v));
        }
    }
    if !a
        .set_headers
        .iter()
        .any(|(n, _)| n.eq_ignore_ascii_case("etag"))
        && let Some((_, e)) = headers.iter().find(|(n, _)| n.eq_ignore_ascii_case("etag"))
        && !e.starts_with("W/")
    {
        a.set_headers.push(("etag".into(), format!("W/{e}")));
    }
}

fn redirect_answer(status: u16, to: String) -> Answer {
    Answer {
        status,
        headers: vec![("location".into(), to)],
        body: Vec::new(),
    }
}

/// What `access-control-allow-origin` says for this origin, or `None`
/// when it isn't allowed.
fn allowed_origin<'o>(cors: &CorsConfig, origin: &'o str) -> Option<&'o str> {
    if !origin.bytes().all(|b| b.is_ascii_graphic()) || origin.is_empty() {
        return None;
    }
    for o in &cors.allow_origins {
        if o == "*" {
            return Some(if cors.allow_credentials { origin } else { "*" });
        }
        if o.eq_ignore_ascii_case(origin) {
            return Some(origin);
        }
        if let Some((scheme, host)) = o.split_once("://*.")
            && let Some((oscheme, ohost)) = origin.split_once("://")
            && oscheme.eq_ignore_ascii_case(scheme)
            && ohost.len() > host.len() + 1
            && ohost[ohost.len() - host.len()..].eq_ignore_ascii_case(host)
            && ohost.as_bytes()[ohost.len() - host.len() - 1] == b'.'
        {
            return Some(origin);
        }
    }
    None
}

fn apply<'h>(
    rules: &HeaderRules,
    headers: &[(&'h str, &'h str)],
    set: &mut Vec<(String, String)>,
    remove: &mut Vec<String>,
    value: impl Fn(&str) -> String,
) {
    for (old, new) in &rules.rename {
        let values: Vec<&str> = headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(old))
            .map(|(_, v)| *v)
            .collect();
        remove.push(old.clone());
        if !values.is_empty() && !rules.set.keys().any(|k| k.eq_ignore_ascii_case(new)) {
            set.push((new.clone(), values.join(", ")));
        }
    }
    remove.extend(rules.remove.iter().cloned());
    for (n, v) in &rules.set {
        let v = value(v);
        if header_value(&v) {
            set.push((n.clone(), v));
        }
    }
}

fn fill(v: &str, vars: &Vars<'_>) -> String {
    if !v.contains('$') {
        return v.to_string();
    }
    v.replace("$consumer", vars.consumer.unwrap_or(""))
        .replace("$client_ip", vars.client_ip)
        .replace("$request_id", vars.request_id)
        .replace("$route", vars.route)
}

/// Shaping's request changes with a plugin's: the plugin ran later, so
/// where both set a header, the plugin's value goes.
pub fn merge_request(shape: RequestAction, plugin: Option<RequestAction>) -> RequestAction {
    let Some(mut p) = plugin else {
        return shape;
    };
    let mut set: Vec<(String, String)> = shape
        .set_headers
        .into_iter()
        .filter(|(n, _)| {
            !p.set_headers.iter().any(|(m, _)| m.eq_ignore_ascii_case(n))
                && !p.remove_headers.iter().any(|m| m.eq_ignore_ascii_case(n))
        })
        .collect();
    set.append(&mut p.set_headers);
    p.set_headers = set;
    p.remove_headers.extend(shape.remove_headers);
    p
}

/// Shaping's response changes with a plugin's, which win.
pub fn merge_response(shape: ResponseAction, plugin: Option<ResponseAction>) -> ResponseAction {
    let Some(mut p) = plugin else {
        return shape;
    };
    let mut set: Vec<(String, String)> = shape
        .set_headers
        .into_iter()
        .filter(|(n, _)| {
            !p.set_headers.iter().any(|(m, _)| m.eq_ignore_ascii_case(n))
                && !p.remove_headers.iter().any(|m| m.eq_ignore_ascii_case(n))
        })
        .collect();
    set.append(&mut p.set_headers);
    p.set_headers = set;
    p.remove_headers.extend(shape.remove_headers);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(extra: &str) -> RouteConfig {
        let text = format!("name = \"r\"\npath_prefix = \"/api\"\nupstream = \"u\"\n{extra}");
        toml::from_str(&text).unwrap()
    }

    fn shape(extra: &str) -> Shape {
        let r = route(extra);
        check(&r, "x-api-key", "x-consumer-name").unwrap();
        Shape::build(&r).unwrap().unwrap()
    }

    fn req<'a>(method: &'a str, path: &'a str) -> Incoming<'a> {
        Incoming {
            method,
            path,
            query: None,
            host: "api.example.com",
            https: true,
            origin: None,
            preflight_method: None,
            preflight_headers: None,
        }
    }

    #[test]
    fn no_settings_no_shape() {
        assert!(Shape::build(&route("")).unwrap().is_none());
    }

    #[test]
    fn preflight_for_an_allowed_origin() {
        let s = shape(
            "[cors]\nallow_origins = [\"https://shop.example.com\", \"https://*.example.org\"]\nallow_credentials = true\n",
        );
        let mut r = req("OPTIONS", "/api/x");
        r.origin = Some("https://a.b.example.org");
        r.preflight_method = Some("POST");
        r.preflight_headers = Some("content-type, x-api-key");
        let a = s.early(&r).unwrap();
        assert_eq!(a.status, 204);
        let get = |n: &str| {
            a.headers
                .iter()
                .find(|(k, _)| k == n)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(
            get("access-control-allow-origin"),
            Some("https://a.b.example.org")
        );
        assert_eq!(get("access-control-allow-credentials"), Some("true"));
        assert_eq!(
            get("access-control-allow-headers"),
            Some("content-type, x-api-key")
        );
        assert_eq!(get("access-control-max-age"), Some("600"));

        r.origin = Some("https://example.org");
        assert_eq!(s.early(&r).unwrap().status, 403);
        r.origin = Some("https://evilexample.org");
        assert_eq!(s.early(&r).unwrap().status, 403);
        r.origin = Some("http://a.example.org");
        assert_eq!(s.early(&r).unwrap().status, 403);
        // Not a preflight: on to the upstream.
        r.preflight_method = None;
        assert!(s.early(&r).is_none());
    }

    #[test]
    fn cors_on_a_normal_response() {
        let s = shape(
            "[cors]\nallow_origins = [\"https://shop.example.com\"]\nexpose_headers = [\"x-total\"]\n",
        );
        let up = [
            ("vary", "accept-encoding"),
            ("access-control-allow-origin", "*"),
        ];
        let a = s.response(Some("https://shop.example.com"), &up);
        assert!(
            a.remove_headers
                .iter()
                .any(|n| n == "access-control-allow-origin")
        );
        assert!(a.set_headers.contains(&(
            "access-control-allow-origin".into(),
            "https://shop.example.com".into()
        )));
        assert!(
            a.set_headers
                .contains(&("access-control-expose-headers".into(), "x-total".into()))
        );
        assert!(
            a.set_headers
                .contains(&("vary".into(), "accept-encoding, origin".into()))
        );
        // Another origin gets nothing, and the upstream's own "*" is gone.
        let a = s.response(Some("https://other.example"), &up);
        assert!(
            !a.set_headers
                .iter()
                .any(|(n, _)| n == "access-control-allow-origin")
        );
        assert!(
            a.remove_headers
                .iter()
                .any(|n| n == "access-control-allow-origin")
        );
    }

    #[test]
    fn star_origin_and_credentials_refused() {
        let r = route("[cors]\nallow_origins = [\"*\"]\nallow_credentials = true\n");
        assert!(check(&r, "x-api-key", "x-consumer-name").is_err());
        let r = route("[cors]\nallow_origins = [\"shop.example.com\"]\n");
        assert!(check(&r, "x-api-key", "x-consumer-name").is_err());
    }

    #[test]
    fn headers_set_remove_rename() {
        let s = shape(
            "[request_headers]\nset = { \"x-env\" = \"prod\", \"x-who\" = \"$consumer@$client_ip\" }\nremove = [\"cookie\"]\nrename = { \"x-old\" = \"x-new\" }\n",
        );
        let headers = [("X-Old", "1"), ("cookie", "a=b")];
        let a = s.request(
            &headers,
            &Vars {
                consumer: Some("shop"),
                client_ip: "10.0.0.1",
                request_id: "rid",
                route: "r",
            },
        );
        assert!(a.remove_headers.contains(&"x-old".to_string()));
        assert!(a.remove_headers.contains(&"cookie".to_string()));
        assert!(a.set_headers.contains(&("x-new".into(), "1".into())));
        assert!(a.set_headers.contains(&("x-env".into(), "prod".into())));
        assert!(
            a.set_headers
                .contains(&("x-who".into(), "shop@10.0.0.1".into()))
        );
    }

    #[test]
    fn reserved_headers_refused() {
        for h in [
            "host",
            "x-request-id",
            "x-api-key",
            "x-consumer-name",
            "content-length",
        ] {
            let r = route(&format!("[request_headers]\nremove = [\"{h}\"]\n"));
            assert!(check(&r, "x-api-key", "x-consumer-name").is_err(), "{h}");
        }
        let r = route("[response_headers]\nset = { \"x-request-id\" = \"1\" }\n");
        assert!(check(&r, "x-api-key", "x-consumer-name").is_err());
        let r = route("[response_headers]\nset = { \"bad name\" = \"1\" }\n");
        assert!(check(&r, "x-api-key", "x-consumer-name").is_err());
    }

    #[test]
    fn rewrite_paths() {
        let s = shape("[rewrite]\nfrom = \"^/orders/(\\\\d+)$\"\nto = \"/v2/orders/$1\"\n");
        assert_eq!(s.rewrite("/orders/42"), Some(Ok("/v2/orders/42".into())));
        assert_eq!(s.rewrite("/orders/x"), None);
        let s = shape("[rewrite]\nfrom = \"^/a/(.*)$\"\nto = \"/$1\"\n");
        // A rewrite never builds a path the router would refuse.
        assert!(matches!(s.rewrite("/a//x"), Some(Err(_))));
        assert_eq!(s.rewrite("/a/b"), Some(Ok("/b".into())));
        let r = route("[rewrite]\nfrom = \"(\"\nto = \"/x\"\n");
        assert!(check(&r, "k", "c").is_err());
        let r = route("[rewrite]\nfrom = \"x\"\nto = \"x\"\n");
        assert!(check(&r, "k", "c").is_err());
    }

    #[test]
    fn redirects() {
        let s = shape("https_only = true\n");
        let mut r = req("POST", "/api/pay");
        r.https = false;
        r.query = Some("a=1");
        let a = s.early(&r).unwrap();
        assert_eq!(a.status, 308);
        assert_eq!(a.headers[0].1, "https://api.example.com/api/pay?a=1");
        r.https = true;
        assert!(s.early(&r).is_none());

        let s = shape("[redirect]\nto = \"https://new.example.com/v2$rest\"\nstatus = 301\n");
        let mut r = req("GET", "/api/users/1");
        r.query = Some("x=y");
        let a = s.early(&r).unwrap();
        assert_eq!(a.status, 301);
        assert_eq!(a.headers[0].1, "https://new.example.com/v2/users/1?x=y");

        let r = route("[redirect]\nto = \"//evil.example\"\n");
        assert!(check(&r, "k", "c").is_err());
        let r = route("[redirect]\nto = \"/x\"\nstatus = 200\n");
        assert!(check(&r, "k", "c").is_err());
    }

    #[test]
    fn picks_a_coding() {
        assert_eq!(Encoding::pick("gzip, deflate, br"), Some(Encoding::Br));
        assert_eq!(Encoding::pick("gzip"), Some(Encoding::Gzip));
        assert_eq!(Encoding::pick("br;q=0, gzip;q=0.5"), Some(Encoding::Gzip));
        assert_eq!(Encoding::pick("identity"), None);
        assert_eq!(Encoding::pick("*"), Some(Encoding::Br));
        assert_eq!(Encoding::pick("gzip;q=0"), None);
    }

    #[test]
    fn compresses_only_what_it_should() {
        let s = shape("[compress]\nmin_bytes = 100\n");
        let json = [("content-type", "application/json; charset=utf-8")];
        assert_eq!(
            s.compression(Some("gzip"), 200, &json),
            Some(Encoding::Gzip)
        );
        assert_eq!(s.compression(None, 200, &json), None);
        assert_eq!(s.compression(Some("gzip"), 206, &json), None);
        let small = [("content-type", "text/html"), ("content-length", "99")];
        assert_eq!(s.compression(Some("br"), 200, &small), None);
        let done = [("content-type", "text/html"), ("content-encoding", "gzip")];
        assert_eq!(s.compression(Some("br"), 200, &done), None);
        let png = [("content-type", "image/png")];
        assert_eq!(s.compression(Some("br"), 200, &png), None);
        let keep = [
            ("content-type", "text/html"),
            ("cache-control", "no-transform"),
        ];
        assert_eq!(s.compression(Some("br"), 200, &keep), None);
        let problem = [("content-type", "application/problem+json")];
        assert_eq!(s.compression(Some("br"), 500, &problem), Some(Encoding::Br));

        let mut a = ResponseAction::default();
        compressed_headers(
            Encoding::Gzip,
            &[("etag", "\"abc\""), ("vary", "origin")],
            &mut a,
        );
        assert!(
            a.set_headers
                .contains(&("content-encoding".into(), "gzip".into()))
        );
        assert!(
            a.set_headers
                .contains(&("vary".into(), "origin, accept-encoding".into()))
        );
        assert!(a.set_headers.contains(&("etag".into(), "W/\"abc\"".into())));
        assert!(a.remove_headers.contains(&"content-length".into()));
    }

    #[test]
    fn encoders_round_trip() {
        use std::io::Read;
        let text = "hello hello hello hello ".repeat(100);
        for e in [Encoding::Gzip, Encoding::Br] {
            let mut enc = Encoder::new(e);
            let mut out = enc.feed(&text.as_bytes()[..1000]).unwrap();
            // Flushed: the first piece can be decoded before the end.
            assert!(!out.is_empty());
            out.extend(enc.feed(&text.as_bytes()[1000..]).unwrap());
            out.extend(enc.finish().unwrap());
            assert!(out.len() < text.len() / 4);
            let mut back = String::new();
            match e {
                Encoding::Gzip => {
                    flate2::read::GzDecoder::new(&out[..])
                        .read_to_string(&mut back)
                        .unwrap();
                }
                Encoding::Br => {
                    brotli::Decompressor::new(&out[..], 4096)
                        .read_to_string(&mut back)
                        .unwrap();
                }
            }
            assert_eq!(back, text);
        }
    }

    #[test]
    fn plugin_wins_over_shaping() {
        let shape_a = RequestAction {
            set_headers: vec![
                ("x-a".into(), "shape".into()),
                ("x-b".into(), "shape".into()),
            ],
            remove_headers: vec!["cookie".into()],
            ..Default::default()
        };
        let plugin = RequestAction {
            set_headers: vec![("X-A".into(), "plugin".into())],
            ..Default::default()
        };
        let m = merge_request(shape_a, Some(plugin));
        assert_eq!(
            m.set_headers,
            vec![
                ("x-b".to_string(), "shape".to_string()),
                ("X-A".into(), "plugin".into())
            ]
        );
        assert_eq!(m.remove_headers, vec!["cookie".to_string()]);
    }

    #[test]
    fn brotli_window_fits_the_answer() {
        assert_eq!(brotli_window(Some(0)), 16);
        assert_eq!(brotli_window(Some(8 * 1024)), 16);
        assert_eq!(brotli_window(Some(64 * 1024)), 16);
        assert_eq!(brotli_window(Some(64 * 1024 + 1)), 17);
        assert_eq!(brotli_window(Some(1 << 20)), 20);
        assert_eq!(brotli_window(Some(1 << 30)), 22);
        assert_eq!(brotli_window(None), 18);
    }
}
