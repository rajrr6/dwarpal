// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! JSON to gRPC transcoding: REST and JSON clients call gRPC services
//! through the gateway.
//!
//! A route with `grpc_json` reads the services from a protobuf descriptor
//! set (`protoc --include_imports --descriptor_set_out=api.pb`). Each
//! method is reachable as `POST /package.Service/Method` with the request
//! message as JSON, and at the paths its `google.api.http` options name
//! (`get: "/v1/books/{id}"`, with `body`, `response_body` and
//! `additional_bindings`), as Google's HTTP rules describe: path variables,
//! then query parameters (for fields the body does not hold), fill the
//! request message. The gateway calls the method over HTTP/2 and answers
//! with the reply as JSON (proto3's JSON mapping), a server-streaming
//! method's replies as a JSON array, and a gRPC error as its HTTP status
//! with `{"code": n, "message": "..."}`.
//!
//! The call is made by the gateway itself, once the whole answer (and its
//! trailers) is in, so the HTTP status always matches the gRPC status.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use bytes::{Buf, Bytes};
use prost_reflect::{
    DescriptorPool, DeserializeOptions, DynamicMessage, FieldDescriptor, Kind, MessageDescriptor,
    MethodDescriptor, ReflectMessage, SerializeOptions, Value as PValue,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};

use crate::config::{RouteConfig, UpstreamConfig};

const DEFAULT_MAX_BODY: usize = 1024 * 1024;
const DEFAULT_MAX_RESPONSE: usize = 16 * 1024 * 1024;
/// The most any one setting may raise either limit to.
const MAX_LIMIT: usize = 256 * 1024 * 1024;

fn default_max_body() -> usize {
    DEFAULT_MAX_BODY
}
fn is_default_max_body(n: &usize) -> bool {
    *n == DEFAULT_MAX_BODY
}
fn default_max_response() -> usize {
    DEFAULT_MAX_RESPONSE
}
fn is_default_max_response(n: &usize) -> bool {
    *n == DEFAULT_MAX_RESPONSE
}
fn is_false(b: &bool) -> bool {
    !*b
}

/// A route's `grpc_json` setting.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteGrpcJson {
    /// The descriptor set on disk. One of `descriptors` and
    /// `descriptors_base64`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub descriptors: String,
    /// The descriptor set itself, base64-encoded: it travels with the
    /// config, so every gateway of a fleet has it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub descriptors_base64: String,
    /// The services (full names, `package.Service`) this route reaches.
    /// Empty: every service in the set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<String>,
    /// The largest JSON request body; past it, 413. Default 1 MiB.
    #[serde(
        default = "default_max_body",
        skip_serializing_if = "is_default_max_body"
    )]
    pub max_body_bytes: usize,
    /// The largest answer read from the service; past it, 502. Default
    /// 16 MiB.
    #[serde(
        default = "default_max_response",
        skip_serializing_if = "is_default_max_response"
    )]
    pub max_response_bytes: usize,
    /// Write fields at their default values (`0`, `""`, `false`) too.
    #[serde(default, skip_serializing_if = "is_false")]
    pub emit_defaults: bool,
    /// Write fields by their proto names (`display_name`) instead of
    /// their JSON names (`displayName`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub proto_names: bool,
}

// ---------------------------------------------------------------------------
// Config checks and building

/// Checks each route's `grpc_json`, reading and compiling its descriptor
/// set, so a bad one stops the config from loading.
pub fn check_config(routes: &[RouteConfig], upstreams: &[UpstreamConfig]) -> Result<(), String> {
    for r in routes {
        let up_http2 = |name: &str| upstreams.iter().any(|u| u.name == name && u.http2);
        let upstreams_of = || {
            std::iter::once(r.upstream.as_str()).chain(r.canary.iter().map(|c| c.upstream.as_str()))
        };
        if r.grpc_web && !upstreams_of().all(up_http2) {
            return Err(format!(
                "route '{}': grpc_web needs its upstream to have http2 = true",
                r.name
            ));
        }
        let Some(g) = &r.grpc_json else { continue };
        if !upstreams_of().all(up_http2) {
            return Err(format!(
                "route '{}': grpc_json needs its upstream to have http2 = true",
                r.name
            ));
        }
        for (what, set) in [
            ("cache", r.cache.is_some()),
            ("idempotency", r.idempotency.is_some()),
            ("mirror", r.mirror.is_some()),
        ] {
            if set {
                return Err(format!(
                    "route '{}': grpc_json can't be used with {what}",
                    r.name
                ));
            }
        }
        if g.max_body_bytes == 0 || g.max_body_bytes > MAX_LIMIT {
            return Err(format!(
                "route '{}': grpc_json max_body_bytes must be 1 to {MAX_LIMIT}",
                r.name
            ));
        }
        if g.max_response_bytes == 0 || g.max_response_bytes > MAX_LIMIT {
            return Err(format!(
                "route '{}': grpc_json max_response_bytes must be 1 to {MAX_LIMIT}",
                r.name
            ));
        }
        Transcoder::build(g).map_err(|e| format!("route '{}': grpc_json: {e}", r.name))?;
    }
    Ok(())
}

/// Each route's transcoder, by route index.
pub fn build_all(routes: &[RouteConfig]) -> Result<Vec<Option<Arc<Transcoder>>>, String> {
    routes
        .iter()
        .map(|r| match &r.grpc_json {
            None => Ok(None),
            Some(g) => Transcoder::build(g)
                .map(|t| Some(Arc::new(t)))
                .map_err(|e| format!("route '{}': grpc_json: {e}", r.name)),
        })
        .collect()
}

fn read_descriptors(g: &RouteGrpcJson) -> Result<Vec<u8>, String> {
    use base64::Engine;
    match (g.descriptors.is_empty(), g.descriptors_base64.is_empty()) {
        (true, true) => Err("needs descriptors or descriptors_base64".into()),
        (false, false) => Err("has both descriptors and descriptors_base64; keep one".into()),
        (false, true) => std::fs::read(&g.descriptors)
            .map_err(|e| format!("can't read descriptors file {}: {e}", g.descriptors)),
        (true, false) => base64::engine::general_purpose::STANDARD
            .decode(g.descriptors_base64.trim())
            .map_err(|_| "descriptors_base64 is not base64".into()),
    }
}

// ---------------------------------------------------------------------------
// Path templates (google.api.http)

#[derive(Debug, Clone, PartialEq)]
enum Seg {
    Lit(String),
    /// `*`: one segment.
    Star,
    /// `**`: the rest of the path, at least nothing.
    Rest,
}

/// A parsed path template: its segments, the variables over them, and
/// the `:verb` after the last one.
#[derive(Debug, Clone)]
struct Template {
    segs: Vec<Seg>,
    /// Field path, first and end segment index (end exclusive).
    vars: Vec<(String, usize, usize)>,
    verb: Option<String>,
}

impl Template {
    fn parse(t: &str) -> Result<Template, String> {
        let bad = |why: &str| format!("path template '{t}': {why}");
        let body = t
            .strip_prefix('/')
            .ok_or_else(|| bad("must start with '/'"))?;
        // The verb is after the last ':' that is outside braces.
        let mut depth = 0;
        let mut verb_at = None;
        for (i, c) in body.char_indices() {
            match c {
                '{' => depth += 1,
                '}' => depth -= 1,
                ':' if depth == 0 => verb_at = Some(i),
                _ => {}
            }
        }
        let (path, verb) = match verb_at {
            Some(i) => (&body[..i], Some(body[i + 1..].to_string())),
            None => (body, None),
        };
        let mut segs = Vec::new();
        let mut vars = Vec::new();
        let mut rest = path;
        while !rest.is_empty() {
            if let Some(inner) = rest.strip_prefix('{') {
                let close = inner.find('}').ok_or_else(|| bad("'{' without '}'"))?;
                let (field, pattern) = match inner[..close].split_once('=') {
                    Some((f, p)) => (f, p),
                    None => (&inner[..close], "*"),
                };
                if field.is_empty() || !field.split('.').all(valid_ident) {
                    return Err(bad("a variable must name a field"));
                }
                let start = segs.len();
                for p in pattern.split('/') {
                    segs.push(match p {
                        "*" => Seg::Star,
                        "**" => Seg::Rest,
                        l if !l.is_empty() && !l.contains(['{', '}', '*']) => Seg::Lit(l.into()),
                        _ => return Err(bad("bad segment in a variable")),
                    });
                }
                vars.push((field.to_string(), start, segs.len()));
                rest = &inner[close + 1..];
            } else {
                let end = rest.find('/').unwrap_or(rest.len());
                segs.push(match &rest[..end] {
                    "*" => Seg::Star,
                    "**" => Seg::Rest,
                    l if !l.is_empty() && !l.contains(['{', '}', '*']) => Seg::Lit(l.into()),
                    _ => return Err(bad("empty or bad segment")),
                });
                rest = &rest[end..];
            }
            match rest.strip_prefix('/') {
                Some(r) if !r.is_empty() => rest = r,
                Some(_) => return Err(bad("ends with '/'")),
                None if rest.is_empty() => {}
                None => return Err(bad("a variable must fill whole segments")),
            }
        }
        if let Some(i) = segs.iter().position(|s| *s == Seg::Rest)
            && i + 1 != segs.len()
        {
            return Err(bad("'**' must be last"));
        }
        if verb.as_deref().is_some_and(str::is_empty) {
            return Err(bad("empty verb"));
        }
        Ok(Template { segs, vars, verb })
    }

    /// The variables' values, when `path` fits.
    fn matches(&self, path: &str) -> Option<Vec<(usize, String)>> {
        let body = path.strip_prefix('/')?;
        let body = match &self.verb {
            Some(v) => body.strip_suffix(v.as_str())?.strip_suffix(':')?,
            None => body,
        };
        let parts: Vec<&str> = if body.is_empty() {
            Vec::new()
        } else {
            body.split('/').collect()
        };
        let rest = self.segs.last() == Some(&Seg::Rest);
        let fixed = self.segs.len() - usize::from(rest);
        if parts.len() < fixed || (!rest && parts.len() != fixed) {
            return None;
        }
        for (seg, part) in self.segs.iter().zip(&parts) {
            match seg {
                Seg::Lit(l) if l != part => return None,
                Seg::Star if part.is_empty() => return None,
                _ => {}
            }
        }
        let mut out = Vec::with_capacity(self.vars.len());
        for (i, (_, start, end)) in self.vars.iter().enumerate() {
            let end = if *end == self.segs.len() && rest {
                parts.len()
            } else {
                *end
            };
            let raw = parts[*start..end].join("/");
            // One segment: every escape decodes; more: `/` stays escaped.
            let value = if end - start == 1 && !rest {
                percent_decode(&raw, true)?
            } else {
                percent_decode(&raw, false)?
            };
            out.push((i, value));
        }
        Some(out)
    }

    /// How specific the template is, for trying the most specific first.
    fn rank(&self) -> (bool, usize, usize) {
        let literals = self
            .segs
            .iter()
            .filter(|s| matches!(s, Seg::Lit(_)))
            .count();
        (
            self.segs.last() != Some(&Seg::Rest),
            literals,
            self.segs.len(),
        )
    }
}

fn valid_ident(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !s.as_bytes()[0].is_ascii_digit()
}

fn percent_decode(s: &str, slash: bool) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            let v = u8::from_str_radix(hex, 16).ok()?;
            if v == b'/' && !slash {
                out.extend_from_slice(&b[i..i + 3]);
            } else {
                out.push(v);
            }
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A query parameter's key or value: `+` is a space, then escapes.
fn query_decode(s: &str) -> Option<String> {
    percent_decode(&s.replace('+', " "), true)
}

// ---------------------------------------------------------------------------
// Bindings

#[derive(Debug, Clone, PartialEq)]
enum BodySel {
    /// `body: ""`: nothing from the body; every field from the path and
    /// query.
    None,
    /// `body: "*"`: the body is the whole request message.
    All,
    /// `body: "field"`: the body is that field.
    Field(String),
}

struct Binding {
    /// `GET`, `POST`, ..., or a custom rule's kind.
    method: String,
    template: Template,
    /// The method's index in `Transcoder::methods`.
    target: usize,
    /// Each variable's field path, as the input message has it.
    var_fields: Vec<Vec<FieldDescriptor>>,
    body: BodySel,
    response_body: Option<FieldDescriptor>,
}

struct Method {
    desc: MethodDescriptor,
    /// `/package.Service/Method`.
    path: String,
}

/// A route's compiled `grpc_json`.
pub struct Transcoder {
    methods: Vec<Method>,
    bindings: Vec<Binding>,
    pub max_body: usize,
    pub max_response: usize,
    emit_defaults: bool,
    proto_names: bool,
}

/// Why a request fits no method.
#[derive(Debug, PartialEq)]
pub enum Miss {
    /// No rule has this path.
    NotFound,
    /// Rules have this path, for these methods only.
    Method(String),
    /// A client-streaming method, which JSON can't call.
    Streaming,
}

/// A request matched to a method: what to send and how to read the
/// answer.
pub struct Call {
    binding: usize,
    /// The variables' values.
    vars: Vec<(usize, String)>,
    /// The gRPC path, `/package.Service/Method`.
    pub path: String,
    /// The method streams its answers: they come back as a JSON array.
    pub server_streaming: bool,
}

impl Transcoder {
    pub fn build(g: &RouteGrpcJson) -> Result<Transcoder, String> {
        let bytes = read_descriptors(g)?;
        let pool = DescriptorPool::decode(bytes.as_slice())
            .map_err(|e| format!("not a descriptor set: {e}"))?;
        let http_ext = pool.get_extension_by_name("google.api.http");
        for s in &g.services {
            if pool.get_service_by_name(s).is_none() {
                return Err(format!("service '{s}' is not in the descriptor set"));
            }
        }
        let mut methods = Vec::new();
        let mut bindings = Vec::new();
        for svc in pool.services() {
            if !g.services.is_empty() && !g.services.iter().any(|s| s == svc.full_name()) {
                continue;
            }
            for m in svc.methods() {
                let path = format!("/{}/{}", svc.full_name(), m.name());
                let target = methods.len();
                // Every method answers at its gRPC path, the whole message
                // as the body.
                bindings.push(Binding {
                    method: "POST".into(),
                    template: Template {
                        segs: vec![Seg::Lit(svc.full_name().into()), Seg::Lit(m.name().into())],
                        vars: Vec::new(),
                        verb: None,
                    },
                    target,
                    var_fields: Vec::new(),
                    body: BodySel::All,
                    response_body: None,
                });
                if let Some(ext) = &http_ext {
                    let opts = m.options();
                    if opts.has_extension(ext)
                        && let PValue::Message(rule) = opts.get_extension(ext).as_ref()
                    {
                        add_rule(&mut bindings, rule, &m, target, true)
                            .map_err(|e| format!("{}: {e}", m.full_name()))?;
                    }
                }
                methods.push(Method { desc: m, path });
            }
        }
        if methods.is_empty() {
            return Err("the descriptor set has no services".into());
        }
        // The most specific template first; among equals, the order given.
        bindings.sort_by_key(|b| std::cmp::Reverse(b.template.rank()));
        Ok(Transcoder {
            methods,
            bindings,
            max_body: g.max_body_bytes,
            max_response: g.max_response_bytes,
            emit_defaults: g.emit_defaults,
            proto_names: g.proto_names,
        })
    }

    /// The method `method path` calls.
    pub fn find(&self, method: &str, path: &str) -> Result<Call, Miss> {
        let mut allowed: Vec<&str> = Vec::new();
        for (i, b) in self.bindings.iter().enumerate() {
            let Some(vars) = b.template.matches(path) else {
                continue;
            };
            let head_as_get = method == "HEAD" && b.method == "GET";
            if b.method != method && !head_as_get {
                if !allowed.contains(&b.method.as_str()) {
                    allowed.push(&b.method);
                }
                continue;
            }
            let m = &self.methods[b.target];
            if m.desc.is_client_streaming() {
                return Err(Miss::Streaming);
            }
            return Ok(Call {
                binding: i,
                vars,
                path: m.path.clone(),
                server_streaming: m.desc.is_server_streaming(),
            });
        }
        if allowed.is_empty() {
            Err(Miss::NotFound)
        } else {
            Err(Miss::Method(allowed.join(", ")))
        }
    }

    /// The gRPC request body (one length-prefixed message) for a call,
    /// from its JSON body and query; `Err` is the message of a 400.
    pub fn request(&self, call: &Call, body: &[u8], query: Option<&str>) -> Result<Bytes, String> {
        let b = &self.bindings[call.binding];
        let input = self.methods[b.target].desc.input();
        let body = body.trim_ascii();
        let mut root = match &b.body {
            BodySel::None => Map::new(),
            BodySel::All => match parse_body(body)? {
                None => Map::new(),
                Some(Json::Object(o)) => o,
                Some(_) => return Err("the body must be a JSON object".into()),
            },
            BodySel::Field(f) => {
                let mut m = Map::new();
                if let Some(v) = parse_body(body)? {
                    m.insert(f.clone(), v);
                }
                m
            }
        };
        for (i, value) in &call.vars {
            set_path(&mut root, &b.var_fields[*i], value, false)?;
        }
        // Query parameters fill fields the body doesn't: none when the
        // body is the whole message.
        if b.body != BodySel::All
            && let Some(q) = query
        {
            for pair in q.split('&').filter(|p| !p.is_empty()) {
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                let k = query_decode(k).ok_or("a query parameter is not valid UTF-8")?;
                let v = query_decode(v).ok_or("a query parameter is not valid UTF-8")?;
                let fields =
                    field_path(&input, &k).map_err(|e| format!("query parameter '{k}': {e}"))?;
                if let BodySel::Field(f) = &b.body
                    && fields.first().is_some_and(|d| d.name() == f)
                {
                    return Err(format!("query parameter '{k}' is in the body already"));
                }
                set_path(&mut root, &fields, &v, true)
                    .map_err(|e| format!("query parameter '{k}': {e}"))?;
            }
        }
        let msg = DynamicMessage::deserialize_with_options(
            input,
            Json::Object(root),
            &DeserializeOptions::new().deny_unknown_fields(true),
        )
        .map_err(|e| format!("the request does not fit the method's message: {e}"))?;
        let pb = prost::Message::encode_to_vec(&msg);
        let mut out = Vec::with_capacity(5 + pb.len());
        out.push(0);
        out.extend_from_slice(&(pb.len() as u32).to_be_bytes());
        out.extend_from_slice(&pb);
        Ok(Bytes::from(out))
    }

    /// The answer to the client for the service's answer.
    pub fn response(&self, call: &Call, ex: &Exchange) -> Reply {
        let head_status = ex
            .headers
            .get("grpc-status")
            .and_then(|v| crate::grpc::parse_status(v.as_bytes()));
        let trailer = |name: &str| {
            ex.trailers
                .as_ref()
                .and_then(|t| t.get(name))
                .or_else(|| ex.headers.get(name))
        };
        let grpc_status = head_status.or_else(|| {
            ex.trailers
                .as_ref()
                .and_then(|t| t.get("grpc-status"))
                .and_then(|v| crate::grpc::parse_status(v.as_bytes()))
        });
        let mut headers = metadata(&ex.headers);
        if let Some(t) = &ex.trailers {
            headers.extend(
                metadata(t)
                    .into_iter()
                    .map(|(k, v)| (format!("grpc-trailer-{k}"), v)),
            );
        }
        let ct_ok = ex
            .headers
            .get("content-type")
            .is_some_and(|v| crate::grpc::is_grpc(v.as_bytes()));
        if ex.status != 200 || !ct_ok {
            return Reply::gateway(502, "upstream_error", "the upstream is not a gRPC service")
                .with_grpc(grpc_status);
        }
        let Some(code) = grpc_status else {
            return Reply::gateway(502, "upstream_error", "the upstream sent no gRPC status");
        };
        if code != 0 {
            let message = trailer("grpc-message")
                .and_then(|v| v.to_str().ok())
                .and_then(|m| percent_decode(m, true))
                .unwrap_or_default();
            let body = serde_json::json!({ "code": code, "message": message }).to_string();
            return Reply {
                status: http_status(code),
                headers,
                body: body.into_bytes(),
                grpc_status: Some(code),
                outcome: "proxied",
            };
        }
        let b = &self.bindings[call.binding];
        let output = self.methods[b.target].desc.output();
        let compressed = ex
            .headers
            .get("grpc-encoding")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("identity");
        let messages = match read_messages(&ex.data, compressed) {
            Ok(m) => m,
            Err(e) => return Reply::gateway(502, "upstream_error", e).with_grpc(Some(0)),
        };
        let opts = SerializeOptions::new()
            .skip_default_fields(!self.emit_defaults)
            .use_proto_field_name(self.proto_names);
        let mut values = Vec::with_capacity(messages.len());
        for m in messages {
            let msg = match DynamicMessage::decode(output.clone(), m.as_slice()) {
                Ok(msg) => msg,
                Err(_) => {
                    return Reply::gateway(
                        502,
                        "upstream_error",
                        "the upstream's answer does not fit the method's message",
                    )
                    .with_grpc(Some(0));
                }
            };
            let v = match &b.response_body {
                Some(f) => field_json(&msg, f, &opts, self.proto_names),
                None => msg.serialize_with_options(serde_json::value::Serializer, &opts),
            };
            match v {
                Ok(v) => values.push(v),
                Err(_) => {
                    return Reply::gateway(502, "upstream_error", "the answer can't be made JSON")
                        .with_grpc(Some(0));
                }
            }
        }
        let json = if call.server_streaming {
            Json::Array(values)
        } else {
            match values.len() {
                1 => values.pop().unwrap_or(Json::Null),
                _ => {
                    return Reply::gateway(
                        502,
                        "upstream_error",
                        "the upstream did not send exactly one answer",
                    )
                    .with_grpc(Some(0));
                }
            }
        };
        Reply {
            status: 200,
            headers,
            body: json.to_string().into_bytes(),
            grpc_status: Some(0),
            outcome: "proxied",
        }
    }
}

fn parse_body(body: &[u8]) -> Result<Option<Json>, String> {
    if body.is_empty() {
        return Ok(None);
    }
    serde_json::from_slice(body)
        .map(Some)
        .map_err(|e| format!("the body is not JSON: {e}"))
}

/// One field of a message, as JSON.
fn field_json(
    msg: &DynamicMessage,
    f: &FieldDescriptor,
    opts: &SerializeOptions,
    proto_names: bool,
) -> Result<Json, serde_json::Error> {
    // The field alone, as a message of its own would write it, then
    // taken out of that object.
    let mut only = DynamicMessage::new(msg.descriptor());
    only.set_field(f, msg.get_field(f).into_owned());
    let all = only.serialize_with_options(
        serde_json::value::Serializer,
        &opts.clone().skip_default_fields(false),
    )?;
    let key = if proto_names { f.name() } else { f.json_name() };
    Ok(all.get(key).cloned().unwrap_or(Json::Null))
}

/// The messages of a gRPC body, decompressed as the upstream's
/// `grpc-encoding` says.
fn read_messages(mut data: &[u8], encoding: &str) -> Result<Vec<Vec<u8>>, &'static str> {
    let mut out = Vec::new();
    while !data.is_empty() {
        if data.len() < 5 {
            return Err("the upstream's answer is cut short");
        }
        let flag = data[0];
        let len = u32::from_be_bytes([data[1], data[2], data[3], data[4]]) as usize;
        let body = data
            .get(5..5 + len)
            .ok_or("the upstream's answer is cut short")?;
        let msg = match (flag, encoding) {
            (0, _) => body.to_vec(),
            (1, "gzip") => {
                let mut d = flate2::read::GzDecoder::new(body);
                let mut v = Vec::new();
                std::io::Read::read_to_end(&mut d, &mut v)
                    .map_err(|_| "the upstream's answer does not unzip")?;
                v
            }
            (1, "deflate") => {
                let mut d = flate2::read::ZlibDecoder::new(body);
                let mut v = Vec::new();
                std::io::Read::read_to_end(&mut d, &mut v)
                    .map_err(|_| "the upstream's answer does not inflate")?;
                v
            }
            _ => return Err("the upstream's answer is compressed in a way the gateway can't read"),
        };
        out.push(msg);
        data.advance(5 + len);
    }
    Ok(out)
}

/// The response metadata passed on as HTTP headers: not gRPC's own, not
/// hop-by-hop, no framing.
fn metadata(h: &http::HeaderMap) -> Vec<(String, String)> {
    h.iter()
        .filter(|(n, _)| {
            let n = n.as_str();
            !(n.starts_with("grpc-")
                || n.ends_with("-bin")
                || matches!(
                    n,
                    "content-type"
                        | "content-length"
                        | "transfer-encoding"
                        | "connection"
                        | "keep-alive"
                        | "trailer"
                        | "te"
                        | "upgrade"
                ))
        })
        .filter_map(|(n, v)| Some((n.as_str().to_string(), v.to_str().ok()?.to_string())))
        .collect()
}

/// The HTTP status for a gRPC status, as Google's APIs map them.
pub fn http_status(code: u32) -> u16 {
    match code {
        0 => 200,
        1 => 499,
        3 | 9 | 11 => 400,
        4 => 504,
        5 => 404,
        6 | 10 => 409,
        7 => 403,
        8 => 429,
        12 => 501,
        14 => 503,
        16 => 401,
        _ => 500,
    }
}

fn add_rule(
    bindings: &mut Vec<Binding>,
    rule: &DynamicMessage,
    m: &MethodDescriptor,
    target: usize,
    top: bool,
) -> Result<(), String> {
    let s = |name: &str| match rule.get_field_by_name(name).as_deref() {
        Some(PValue::String(v)) => v.clone(),
        _ => String::new(),
    };
    let mut pattern = None;
    for verb in ["get", "put", "post", "delete", "patch"] {
        let v = s(verb);
        if !v.is_empty() {
            pattern = Some((verb.to_ascii_uppercase(), v));
        }
    }
    if let Some(PValue::Message(c)) = rule.get_field_by_name("custom").as_deref()
        && rule.has_field_by_name("custom")
    {
        let get = |name: &str| match c.get_field_by_name(name).as_deref() {
            Some(PValue::String(v)) => v.clone(),
            _ => String::new(),
        };
        if !get("kind").is_empty() {
            pattern = Some((get("kind"), get("path")));
        }
    }
    let input = m.input();
    if let Some((method, path)) = pattern {
        let template = Template::parse(&path)?;
        let var_fields = template
            .vars
            .iter()
            .map(|(f, ..)| {
                let fields = field_path(&input, f).map_err(|e| format!("{path}: {e}"))?;
                if fields.last().is_some_and(|d| d.is_list()) {
                    return Err(format!("{path}: variable '{f}' is a repeated field"));
                }
                Ok(fields)
            })
            .collect::<Result<Vec<_>, String>>()?;
        let body = match s("body").as_str() {
            "" => BodySel::None,
            "*" => BodySel::All,
            f => {
                let d = input
                    .get_field_by_name(f)
                    .ok_or_else(|| format!("{path}: body field '{f}' is not in the request"))?;
                BodySel::Field(d.name().to_string())
            }
        };
        let response_body =
            match s("response_body").as_str() {
                "" => None,
                f => Some(m.output().get_field_by_name(f).ok_or_else(|| {
                    format!("{path}: response_body field '{f}' is not in the reply")
                })?),
            };
        bindings.push(Binding {
            method,
            template,
            target,
            var_fields,
            body,
            response_body,
        });
    }
    if top
        && let Some(PValue::List(more)) = rule.get_field_by_name("additional_bindings").as_deref()
    {
        for r in more {
            if let PValue::Message(r) = r {
                add_rule(bindings, r, m, target, false)?;
            }
        }
    }
    Ok(())
}

/// The fields a dotted name (proto or JSON names) walks through; every
/// one but the last is a singular message.
fn field_path(msg: &MessageDescriptor, dotted: &str) -> Result<Vec<FieldDescriptor>, String> {
    let mut out = Vec::new();
    let mut cur = msg.clone();
    let parts: Vec<&str> = dotted.split('.').collect();
    for (i, p) in parts.iter().enumerate() {
        let f = cur
            .get_field_by_name(p)
            .or_else(|| cur.get_field_by_json_name(p))
            .ok_or_else(|| format!("no field '{p}' in {}", cur.full_name()))?;
        if i + 1 < parts.len() {
            match f.kind() {
                Kind::Message(m) if !f.is_list() && !f.is_map() => cur = m,
                _ => return Err(format!("'{p}' is not a message field")),
            }
        }
        out.push(f);
    }
    Ok(out)
}

/// Sets a field, by its path, in the JSON the request message is read
/// from; `append` adds to a repeated field instead of failing.
fn set_path(
    root: &mut Map<String, Json>,
    fields: &[FieldDescriptor],
    value: &str,
    append: bool,
) -> Result<(), String> {
    let Some((last, parents)) = fields.split_last() else {
        return Ok(());
    };
    let mut cur = root;
    for f in parents {
        let entry = cur
            .entry(f.name().to_string())
            .or_insert_with(|| Json::Object(Map::new()));
        if entry.is_null() {
            *entry = Json::Object(Map::new());
        }
        cur = entry
            .as_object_mut()
            .ok_or_else(|| format!("'{}' is set to something other than an object", f.name()))?;
    }
    let v = scalar_json(last, value)?;
    // A JSON name set in the body and a proto name set here would be the
    // same field twice.
    if last.json_name() != last.name() {
        cur.remove(last.json_name());
    }
    if last.is_list() {
        if !append {
            return Err(format!("'{}' is a repeated field", last.name()));
        }
        let entry = cur
            .entry(last.name().to_string())
            .or_insert_with(|| Json::Array(Vec::new()));
        match entry {
            Json::Array(a) => a.push(v),
            other => *other = Json::Array(vec![v]),
        }
    } else {
        cur.insert(last.name().to_string(), v);
    }
    Ok(())
}

/// A path or query value as JSON for its field's kind. Numbers the JSON
/// mapping takes as strings stay strings, so the message reader's errors
/// name what is wrong.
fn scalar_json(f: &FieldDescriptor, value: &str) -> Result<Json, String> {
    let kind = match f.kind() {
        Kind::Message(m) => match m.full_name() {
            // Wrappers read as the value they wrap.
            "google.protobuf.DoubleValue" | "google.protobuf.FloatValue" => Kind::Double,
            "google.protobuf.Int32Value" | "google.protobuf.UInt32Value" => Kind::Int32,
            "google.protobuf.BoolValue" => Kind::Bool,
            "google.protobuf.Int64Value"
            | "google.protobuf.UInt64Value"
            | "google.protobuf.StringValue"
            | "google.protobuf.BytesValue"
            | "google.protobuf.Timestamp"
            | "google.protobuf.Duration"
            | "google.protobuf.FieldMask" => Kind::String,
            other => return Err(format!("'{}' is a message ({other})", f.name())),
        },
        k => k,
    };
    Ok(match kind {
        Kind::Int32
        | Kind::Sint32
        | Kind::Sfixed32
        | Kind::Uint32
        | Kind::Fixed32
        | Kind::Float
        | Kind::Double => match serde_json::from_str::<serde_json::Number>(value) {
            Ok(n) => Json::Number(n),
            Err(_) => Json::String(value.to_string()),
        },
        Kind::Bool => match value {
            "true" => Json::Bool(true),
            "false" => Json::Bool(false),
            _ => return Err(format!("'{}' must be true or false", f.name())),
        },
        Kind::Enum(_) => match value.parse::<i64>() {
            Ok(n) => Json::Number(n.into()),
            Err(_) => Json::String(value.to_string()),
        },
        _ => Json::String(value.to_string()),
    })
}

// ---------------------------------------------------------------------------
// The call

/// The gateway's answer to a transcoded call.
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub grpc_status: Option<u32>,
    /// How the access log names it: `proxied`, or the gateway's error.
    pub outcome: &'static str,
}

impl Reply {
    /// An error the gateway itself makes, in its usual JSON shape (the
    /// request id is added by the engine).
    fn gateway(status: u16, error: &'static str, message: &str) -> Reply {
        Reply {
            status,
            headers: Vec::new(),
            body: serde_json::json!({ "error": error, "message": message })
                .to_string()
                .into_bytes(),
            grpc_status: None,
            outcome: error,
        }
    }

    fn with_grpc(mut self, s: Option<u32>) -> Reply {
        self.grpc_status = s;
        self
    }

    /// The error body with the request id in it, as other gateway errors
    /// have.
    pub fn with_request_id(mut self, id: &str) -> Reply {
        if self.outcome != "proxied"
            && let Ok(Json::Object(mut o)) = serde_json::from_slice::<Json>(&self.body)
        {
            o.insert("request_id".into(), Json::String(id.to_string()));
            self.body = Json::Object(o).to_string().into_bytes();
        }
        self
    }
}

/// The upstream's whole answer to one call.
pub struct Exchange {
    pub status: u16,
    pub headers: http::HeaderMap,
    pub data: Vec<u8>,
    pub trailers: Option<http::HeaderMap>,
}

/// Why a call failed: before the target took it (another target may be
/// tried), or after.
enum Failed {
    Connect(io::Error),
    Call(io::Error),
}

type Pool = Mutex<HashMap<(SocketAddr, Option<String>), h2::client::SendRequest<Bytes>>>;

fn pool() -> &'static Pool {
    static POOL: OnceLock<Pool> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

async fn connect(
    addr: SocketAddr,
    sni: Option<&str>,
    within: Duration,
) -> io::Result<h2::client::SendRequest<Bytes>> {
    let timed_out = || io::Error::new(io::ErrorKind::TimedOut, "connect timed out");
    let tcp = tokio::time::timeout(within, tokio::net::TcpStream::connect(addr))
        .await
        .map_err(|_| timed_out())??;
    let _ = tcp.set_nodelay(true);
    let h2 = h2::client::Builder::new();
    let send = match sni {
        None => {
            let (send, conn) = tokio::time::timeout(within, h2.handshake::<_, Bytes>(tcp))
                .await
                .map_err(|_| timed_out())?
                .map_err(io::Error::other)?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            send
        }
        Some(name) => {
            let server_name = rustls::pki_types::ServerName::try_from(name.to_string())
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            let connector = tokio_rustls::TlsConnector::from(crate::fastcore::tls_config_h2()?);
            let tls = tokio::time::timeout(within, connector.connect(server_name, tcp))
                .await
                .map_err(|_| timed_out())??;
            if tls.get_ref().1.alpn_protocol() != Some(b"h2") {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the upstream does not offer HTTP/2",
                ));
            }
            let (send, conn) = tokio::time::timeout(within, h2.handshake::<_, Bytes>(tls))
                .await
                .map_err(|_| timed_out())?
                .map_err(io::Error::other)?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            send
        }
    };
    Ok(send)
}

/// One call on a connection: the request, then the whole answer.
async fn exchange(
    conn: h2::client::SendRequest<Bytes>,
    req: http::Request<()>,
    body: Bytes,
    max: usize,
) -> Result<Exchange, Failed> {
    let mut conn = conn
        .ready()
        .await
        .map_err(|e| Failed::Connect(io::Error::other(e)))?;
    let (resp, mut send) = conn
        .send_request(req, false)
        .map_err(|e| Failed::Connect(io::Error::other(e)))?;
    send.send_data(body, true)
        .map_err(|e| Failed::Call(io::Error::other(e)))?;
    let resp = resp.await.map_err(|e| {
        // A stream refused, or a connection going away, never reached the
        // service.
        if e.is_go_away() || e.reason() == Some(h2::Reason::REFUSED_STREAM) {
            Failed::Connect(io::Error::other(e))
        } else {
            Failed::Call(io::Error::other(e))
        }
    })?;
    let (parts, mut body) = resp.into_parts();
    let mut data = Vec::new();
    while let Some(chunk) = body.data().await {
        let chunk = chunk.map_err(|e| Failed::Call(io::Error::other(e)))?;
        let _ = body.flow_control().release_capacity(chunk.len());
        data.extend_from_slice(&chunk);
        if data.len() > max {
            return Err(Failed::Call(io::Error::new(
                io::ErrorKind::InvalidData,
                "the upstream's answer is larger than max_response_bytes",
            )));
        }
    }
    let trailers = body
        .trailers()
        .await
        .map_err(|e| Failed::Call(io::Error::other(e)))?;
    Ok(Exchange {
        status: parts.status.as_u16(),
        headers: parts.headers,
        data,
        trailers,
    })
}

/// Who and what one transcoded call goes to.
pub struct Target<'a> {
    pub up: &'a UpstreamConfig,
    pub lb: Option<&'a crate::balance::Balancer>,
    /// What the upstream's `hash_on` picks by.
    pub key: Vec<u8>,
    pub first: SocketAddr,
}

/// Makes a call: the request, with these headers (the metadata), to the
/// first target and, when it can't be reached, others of the upstream as
/// its `retries` allow. Returns the answer and the target that gave it.
pub async fn send(
    to: &Target<'_>,
    authority: &str,
    path: &str,
    headers: &[(String, String)],
    body: Bytes,
    max: usize,
) -> (Result<Exchange, io::Error>, SocketAddr) {
    let up = to.up;
    let sni = up.tls.then_some(up.sni.as_str());
    let mut target = to.first;
    let mut tried = Vec::new();
    let mut retries = up.retries;
    loop {
        let _in_flight = to.lb.and_then(|b| b.start(target));
        let key = (target, sni.map(str::to_string));
        let result = tokio::time::timeout(up.read_timeout(), async {
            let pooled = pool().lock().ok().and_then(|p| p.get(&key).cloned());
            let mut fresh = pooled.is_none();
            let mut conn = match pooled {
                Some(c) => c,
                None => connect(target, sni, up.connect_timeout())
                    .await
                    .map_err(Failed::Connect)?,
            };
            loop {
                let req = request(up, authority, target, path, headers)
                    .map_err(|e| Failed::Call(io::Error::other(e)))?;
                match exchange(conn.clone(), req, body.clone(), max).await {
                    Err(Failed::Connect(_)) if !fresh => {
                        // A pooled connection the upstream closed: once more
                        // on a new one.
                        fresh = true;
                        conn = connect(target, sni, up.connect_timeout())
                            .await
                            .map_err(Failed::Connect)?;
                    }
                    other => {
                        if let Ok(mut p) = pool().lock() {
                            if other.is_ok() || fresh {
                                p.insert(key.clone(), conn.clone());
                            }
                            if matches!(other, Err(Failed::Connect(_))) {
                                p.remove(&key);
                            }
                        }
                        return other;
                    }
                }
            }
        })
        .await
        .unwrap_or_else(|_| {
            Err(Failed::Call(io::Error::new(
                io::ErrorKind::TimedOut,
                "the upstream did not answer in time",
            )))
        });
        match result {
            Ok(ex) => {
                if let Some(b) = to.lb {
                    b.record(target, !b.failed_status(ex.status));
                }
                return (Ok(ex), target);
            }
            Err(Failed::Call(e)) => {
                if let Some(b) = to.lb {
                    b.record(target, false);
                }
                return (Err(e), target);
            }
            Err(Failed::Connect(e)) => {
                if let Some(b) = to.lb {
                    b.record(target, false);
                }
                tried.push(target);
                let next = (retries > 0)
                    .then(|| to.lb.and_then(|b| b.pick_except(&to.key, &tried)))
                    .flatten();
                match next {
                    Some(n) => {
                        retries -= 1;
                        target = n;
                    }
                    None => return (Err(e), target),
                }
            }
        }
    }
}

fn request(
    up: &UpstreamConfig,
    authority: &str,
    target: SocketAddr,
    path: &str,
    headers: &[(String, String)],
) -> Result<http::Request<()>, http::Error> {
    let authority = if authority.is_empty() {
        target.to_string()
    } else {
        authority.to_string()
    };
    let mut req = http::Request::builder()
        .method("POST")
        .uri(format!(
            "{}://{authority}{path}",
            if up.tls { "https" } else { "http" }
        ))
        .header("content-type", "application/grpc")
        .header("te", "trailers")
        .header("grpc-accept-encoding", "identity,gzip,deflate");
    for (k, v) in headers {
        if passes_up(k) {
            req = req.header(k.as_str(), v.as_str());
        }
    }
    req.body(())
}

/// Request headers that go to the service as metadata: not the HTTP
/// request's framing or content negotiation, nor gRPC's own.
fn passes_up(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    !(n.starts_with(':')
        || n.starts_with("grpc-") && n != "grpc-timeout"
        || n.starts_with("proxy-")
        || matches!(
            n.as_str(),
            "host"
                | "content-type"
                | "content-length"
                | "transfer-encoding"
                | "connection"
                | "keep-alive"
                | "upgrade"
                | "te"
                | "trailer"
                | "accept"
                | "accept-encoding"
                | "content-encoding"
                | "expect"
                | "http2-settings"
        ))
}

/// A whole transcoded call, as both engines make it: the request message
/// from the client's JSON, the call, and the answer as JSON.
pub async fn run(
    t: &Transcoder,
    call: &Call,
    to: &Target<'_>,
    authority: &str,
    headers: &[(String, String)],
    body: &[u8],
    query: Option<&str>,
) -> (Reply, Option<SocketAddr>, Option<String>) {
    let msg = match t.request(call, body, query) {
        Ok(m) => m,
        Err(e) => return (Reply::gateway(400, "bad_request", &e), None, None),
    };
    let (ex, target) = send(to, authority, &call.path, headers, msg, t.max_response).await;
    match ex {
        Ok(ex) => (t.response(call, &ex), Some(target), None),
        Err(e) => {
            let (status, message) = if e.kind() == io::ErrorKind::TimedOut {
                (504, "the upstream service did not answer in time")
            } else {
                (502, "the upstream service failed to answer")
            };
            (
                Reply::gateway(status, "upstream_error", message),
                Some(target),
                Some(e.to_string()),
            )
        }
    }
}

/// The refusal for a request that fits no method: status, error, message
/// and an `allow` header's value.
pub fn refusal(m: &Miss) -> (u16, &'static str, String, Option<String>) {
    match m {
        Miss::NotFound => (
            404,
            "not_found",
            "no gRPC method answers this path".into(),
            None,
        ),
        Miss::Method(allow) => (
            405,
            "method_not_allowed",
            "this path takes other methods".into(),
            Some(allow.clone()),
        ),
        Miss::Streaming => (
            501,
            "not_implemented",
            "client-streaming methods can't be called with JSON".into(),
            None,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transcoder(extra: impl FnOnce(&mut RouteGrpcJson)) -> Transcoder {
        let mut g = RouteGrpcJson {
            descriptors: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/grpc/echo.pb").into(),
            descriptors_base64: String::new(),
            services: Vec::new(),
            max_body_bytes: DEFAULT_MAX_BODY,
            max_response_bytes: DEFAULT_MAX_RESPONSE,
            emit_defaults: false,
            proto_names: false,
        };
        extra(&mut g);
        Transcoder::build(&g).unwrap()
    }

    fn msg(t: &Transcoder, call: &Call, body: &[u8], query: Option<&str>) -> Json {
        let framed = t.request(call, body, query).unwrap();
        let b = &t.bindings[call.binding];
        let m = DynamicMessage::decode(t.methods[b.target].desc.input(), &framed[5..]).unwrap();
        m.serialize_with_options(
            serde_json::value::Serializer,
            &SerializeOptions::new().use_proto_field_name(true),
        )
        .unwrap()
    }

    #[test]
    fn templates_parse_and_match() {
        let t = Template::parse("/v1/{name=shelves/*}/books/{book.id}:get").unwrap();
        assert_eq!(t.verb.as_deref(), Some("get"));
        assert_eq!(
            t.matches("/v1/shelves/s1/books/b%202:get"),
            Some(vec![(0, "shelves/s1".into()), (1, "b 2".into())])
        );
        assert_eq!(t.matches("/v1/shelves/s1/books/b2"), None);
        assert_eq!(t.matches("/v1/racks/s1/books/b2:get"), None);
        let t = Template::parse("/files/{path=**}").unwrap();
        assert_eq!(
            t.matches("/files/a/b%2Fc/d"),
            Some(vec![(0, "a/b%2Fc/d".into())])
        );
        assert_eq!(t.matches("/files"), Some(vec![(0, String::new())]));
        for bad in ["v1", "/v1/", "/{}", "/a/**/b", "/a/{x", "/a:", "/a/b{x}"] {
            assert!(Template::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn methods_are_found_by_rule_and_by_grpc_path() {
        let t = transcoder(|_| {});
        let c = t.find("GET", "/v1/echo/bob").unwrap();
        assert_eq!(c.path, "/test.Echo/Unary");
        assert!(!c.server_streaming);
        assert_eq!(
            t.find("HEAD", "/v1/echo/bob").unwrap().path,
            "/test.Echo/Unary"
        );
        assert_eq!(
            t.find("POST", "/test.Echo/Missing").unwrap().path,
            "/test.Echo/Missing"
        );
        assert!(t.find("POST", "/v1/stream").unwrap().server_streaming);
        assert_eq!(
            t.find("DELETE", "/v1/echo/bob").err(),
            Some(Miss::Method("GET".into()))
        );
        assert_eq!(t.find("GET", "/v2/nothing").err(), Some(Miss::NotFound));
        assert_eq!(
            t.find("POST", "/test.Echo/Upload").err(),
            Some(Miss::Streaming)
        );
    }

    #[test]
    #[should_panic(expected = "not in the descriptor set")]
    fn unknown_services_are_refused() {
        transcoder(|g| g.services = vec!["test.Nope".into()]);
    }

    #[test]
    fn requests_fill_from_path_query_and_body() {
        let t = transcoder(|_| {});
        let c = t.find("GET", "/v1/echo/bob").unwrap();
        let m = msg(
            &t,
            &c,
            b"",
            Some("count=7&flag=true&tags=a&tags=b+c&kind=KIND_BIG&note.stars=3"),
        );
        assert_eq!(
            m,
            serde_json::json!({
                "name": "bob", "count": "7", "flag": true, "tags": ["a", "b c"],
                "kind": "KIND_BIG", "note": { "stars": 3 }
            })
        );
        // JSON names work in the query too.
        let m = msg(&t, &c, b"", Some("displayName=Bo"));
        assert_eq!(
            m,
            serde_json::json!({ "name": "bob", "display_name": "Bo" })
        );
        assert!(
            t.request(&c, b"", Some("nope=1"))
                .unwrap_err()
                .contains("nope")
        );
        assert!(t.request(&c, b"", Some("flag=maybe")).is_err());
        assert!(t.request(&c, b"", Some("note=1")).is_err());

        let c = t.find("POST", "/v1/echo").unwrap();
        let m = msg(
            &t,
            &c,
            br#"{"name":"al","displayName":"Al","count":5}"#,
            Some("flag=true"),
        );
        // The whole body is the message: the query is not read.
        assert_eq!(
            m,
            serde_json::json!({ "name": "al", "display_name": "Al", "count": "5" })
        );
        assert!(t.request(&c, b"[1]", None).is_err());
        assert!(t.request(&c, b"{bad", None).is_err());
        assert!(t.request(&c, br#"{"unknown":1}"#, None).is_err());

        let c = t.find("PUT", "/v1/shelves/s%201/note").unwrap();
        let m = msg(&t, &c, br#"{"text":"hi","stars":2}"#, Some("count=1"));
        assert_eq!(
            m,
            serde_json::json!({ "name": "shelves/s 1", "count": "1", "note": { "text": "hi", "stars": 2 } })
        );
        assert!(t.request(&c, b"{}", Some("note.text=x")).is_err());

        let c = t.find("GET", "/v1/count/12:peek").unwrap();
        assert_eq!(msg(&t, &c, b"", None), serde_json::json!({ "count": "12" }));
    }

    fn answer(body: &[u8], trailers: &[(&str, &str)]) -> Exchange {
        let mut h = http::HeaderMap::new();
        h.insert("content-type", "application/grpc".parse().unwrap());
        h.insert("x-served-by", "b1".parse().unwrap());
        let mut t = http::HeaderMap::new();
        for (k, v) in trailers {
            t.insert(
                http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                v.parse().unwrap(),
            );
        }
        Exchange {
            status: 200,
            headers: h,
            data: body.to_vec(),
            trailers: Some(t),
        }
    }

    fn framed(t: &Transcoder, call: &Call, json: &str) -> Vec<u8> {
        t.request(call, json.as_bytes(), None).unwrap().to_vec()
    }

    #[test]
    fn answers_become_json() {
        let t = transcoder(|_| {});
        let c = t.find("POST", "/v1/echo").unwrap();
        let body = framed(&t, &c, r#"{"name":"al","displayName":"Al","flag":false}"#);
        let r = t.response(&c, &answer(&body, &[("grpc-status", "0"), ("x-cost", "3")]));
        assert_eq!(r.status, 200);
        assert_eq!(
            serde_json::from_slice::<Json>(&r.body).unwrap(),
            serde_json::json!({ "name": "al", "displayName": "Al" })
        );
        assert!(r.headers.contains(&("x-served-by".into(), "b1".into())));
        assert!(
            r.headers
                .contains(&("grpc-trailer-x-cost".into(), "3".into()))
        );

        let t2 = transcoder(|g| {
            g.emit_defaults = true;
            g.proto_names = true;
        });
        let c2 = t2.find("POST", "/v1/echo").unwrap();
        let r = t2.response(&c2, &answer(&body, &[("grpc-status", "0")]));
        let v: Json = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["display_name"], "Al");
        assert_eq!(v["flag"], false);
        assert_eq!(v["count"], "0");

        // A server stream: an array.
        let c = t.find("POST", "/v1/stream").unwrap();
        let mut two = framed(&t, &c, r#"{"name":"a"}"#);
        two.extend(framed(&t, &c, r#"{"name":"b"}"#));
        let r = t.response(&c, &answer(&two, &[("grpc-status", "0")]));
        assert_eq!(
            serde_json::from_slice::<Json>(&r.body).unwrap(),
            serde_json::json!([{ "name": "a" }, { "name": "b" }])
        );

        // response_body: that field alone.
        let post = t.find("POST", "/v1/echo").unwrap();
        let body = framed(&t, &post, r#"{"tags":["x","y"]}"#);
        let c = t.find("GET", "/v1/count/1:peek").unwrap();
        let r = t.response(&c, &answer(&body, &[("grpc-status", "0")]));
        assert_eq!(
            serde_json::from_slice::<Json>(&r.body).unwrap(),
            serde_json::json!(["x", "y"])
        );
    }

    #[test]
    fn grpc_errors_keep_their_meaning() {
        let t = transcoder(|_| {});
        let c = t.find("GET", "/v1/echo/x").unwrap();
        let r = t.response(
            &c,
            &answer(
                b"",
                &[("grpc-status", "5"), ("grpc-message", "no%20such%20echo")],
            ),
        );
        assert_eq!(r.status, 404);
        assert_eq!(r.grpc_status, Some(5));
        assert_eq!(
            serde_json::from_slice::<Json>(&r.body).unwrap(),
            serde_json::json!({ "code": 5, "message": "no such echo" })
        );
        // Trailers-only: the status in the head.
        let mut ex = answer(b"", &[]);
        ex.trailers = None;
        ex.headers.insert("grpc-status", "16".parse().unwrap());
        assert_eq!(t.response(&c, &ex).status, 401);
        // Not gRPC at all.
        let mut ex = answer(b"", &[]);
        ex.headers
            .insert("content-type", "text/html".parse().unwrap());
        assert_eq!(t.response(&c, &ex).status, 502);
        // Cut short, or no status.
        assert_eq!(
            t.response(&c, &answer(&[0, 0, 0, 0, 9, 1], &[("grpc-status", "0")]))
                .status,
            502
        );
        assert_eq!(t.response(&c, &answer(b"", &[])).status, 502);
        // No message for a unary call.
        assert_eq!(
            t.response(&c, &answer(b"", &[("grpc-status", "0")])).status,
            502
        );
        for (code, http) in [
            (0, 200),
            (3, 400),
            (7, 403),
            (8, 429),
            (12, 501),
            (14, 503),
            (99, 500),
        ] {
            assert_eq!(http_status(code), http);
        }
    }

    #[test]
    fn gzip_answers_are_read() {
        let t = transcoder(|_| {});
        let c = t.find("POST", "/v1/echo").unwrap();
        let plain = framed(&t, &c, r#"{"name":"zip"}"#);
        let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut z, &plain[5..]).unwrap();
        let z = z.finish().unwrap();
        let mut body = vec![1];
        body.extend_from_slice(&(z.len() as u32).to_be_bytes());
        body.extend_from_slice(&z);
        let mut ex = answer(&body, &[("grpc-status", "0")]);
        ex.headers.insert("grpc-encoding", "gzip".parse().unwrap());
        let r = t.response(&c, &ex);
        assert_eq!(
            serde_json::from_slice::<Json>(&r.body).unwrap(),
            serde_json::json!({ "name": "zip" })
        );
    }

    #[test]
    fn metadata_headers_pass_and_framing_does_not() {
        for n in ["authorization", "x-api-key", "grpc-timeout", "x-request-id"] {
            assert!(passes_up(n), "{n}");
        }
        for n in [
            "host",
            "content-type",
            "Content-Length",
            "grpc-encoding",
            "accept-encoding",
            ":path",
        ] {
            assert!(!passes_up(n), "{n}");
        }
    }

    #[test]
    fn inline_descriptors_work() {
        use base64::Engine;
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/grpc/echo.pb"
        ))
        .unwrap();
        let t = transcoder(|g| {
            g.descriptors.clear();
            g.descriptors_base64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        });
        assert!(t.find("GET", "/v1/echo/a").is_ok());
        let mut g = RouteGrpcJson {
            descriptors: String::new(),
            descriptors_base64: "!!".into(),
            services: Vec::new(),
            max_body_bytes: 1,
            max_response_bytes: 1,
            emit_defaults: false,
            proto_names: false,
        };
        assert!(Transcoder::build(&g).is_err());
        g.descriptors_base64 = "AAAA".into();
        assert!(Transcoder::build(&g).is_err());
    }
}
