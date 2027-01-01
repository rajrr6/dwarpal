// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! OpenAPI specs: routes made from a spec, and requests checked against it.
//!
//! A spec is loaded once per config (from `file`, or from `inline` text
//! the dashboard stores) and compiled into its operations. A route with
//! `openapi` set has each request checked before it goes upstream: the
//! path and method must be in the spec, path, query, header and cookie
//! parameters must fit their schemas, and a JSON body must fit the
//! operation's request body schema. In `enforce` mode a request that
//! does not fit is answered 400 (404, 405, 413 or 415 where those say
//! more); in `report` mode it goes on, and the problem is counted and kept
//! for the dashboard.
//!
//! With `responses` set, the upstream's answers are checked too: the
//! status must be one the operation lists (exactly, as `2XX`, or through
//! `default`), required response headers must be there and fit, the
//! content type must be one the spec lists, and a JSON body must fit its
//! schema. In `enforce` mode an answer whose status, headers or content
//! type do not fit is replaced by a 502 before anything reaches the
//! client; a body that does not fit is always only reported, because it
//! streams to the client as it arrives.
//!
//! ```toml
//! [[openapi]]
//! name = "petstore"
//! file = "specs/petstore.yaml"     # JSON or YAML, OpenAPI 3.0 or 3.1
//! # base_path = "/v1"              # default: the path of servers[0].url
//!
//! [[route]]
//! name = "pets"
//! path_prefix = "/v1/pets"
//! upstream = "pets"
//! openapi = { spec = "petstore", mode = "enforce", responses = "report" }
//! ```
//!
//! `dwarpal openapi import <spec> --upstream <name>` prints routes for a
//! spec; the dashboard's APIs tab does the same and saves them.
//!
//! Supported schema keywords: `type` (with 3.0 `nullable` and 3.1 type
//! lists), `enum`, `const`, number and length bounds, `pattern`, `format`
//! (date-time, date, time, uuid, email, ipv4, ipv6, int32, int64), array
//! and object keywords, `additionalProperties`, `patternProperties`,
//! `allOf`, `anyOf`, `oneOf`, `not` and local `$ref`s. A spec with
//! `$ref`s to other files must be bundled into one file first.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::config::RouteConfig;

fn is_false(b: &bool) -> bool {
    !*b
}

fn default_max_body() -> u64 {
    1024 * 1024
}

fn is_default_max_body(n: &u64) -> bool {
    *n == default_max_body()
}

/// One `[[openapi]]` entry: a spec routes can be checked against.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SpecConfig {
    /// What routes call it by.
    pub name: String,
    /// The spec on disk, JSON or YAML. One of `file` and `inline`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    /// The spec itself, JSON or YAML, as the dashboard saves it. It
    /// travels with the config, so every gateway of a fleet has it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub inline: String,
    /// The part of the request path before the spec's paths. Default: the
    /// path of the spec's first `servers` URL, or none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_path: Option<String>,
    /// The largest body checked against a schema; past it, 413 (in
    /// `enforce` mode). Default 1 MiB.
    #[serde(
        default = "default_max_body",
        skip_serializing_if = "is_default_max_body"
    )]
    pub max_body_bytes: u64,
    /// Refuse query parameters the operation does not list.
    #[serde(default, skip_serializing_if = "is_false")]
    pub reject_unknown_query: bool,
}

/// What a route does with requests that do not fit its spec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Refuse them.
    #[default]
    Enforce,
    /// Let them through, and count and keep what was wrong.
    Report,
}

/// A route's `openapi` setting.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteOpenApi {
    /// The `[[openapi]]` entry's name.
    pub spec: String,
    #[serde(default)]
    pub mode: Mode,
    /// Check only the path, method and parameters, never the body (no
    /// body is read before going upstream).
    #[serde(default, skip_serializing_if = "is_false")]
    pub skip_body: bool,
    /// Check the upstream's answers too, and how. `None`: requests only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub responses: Option<Mode>,
}

/// Checks the `[[openapi]]` entries and the routes' references to them.
/// The spec text itself is read when the runtime is built.
pub fn check_config(specs: &[SpecConfig], routes: &[RouteConfig]) -> Result<(), String> {
    for (i, s) in specs.iter().enumerate() {
        if !valid_name(&s.name) {
            return Err(format!(
                "openapi '{}': name must be 1 to 64 letters, digits, '.', '_' or '-'",
                s.name
            ));
        }
        if specs[..i].iter().any(|o| o.name == s.name) {
            return Err(format!("openapi '{}' is defined twice", s.name));
        }
        match (s.file.is_empty(), s.inline.is_empty()) {
            (true, true) => return Err(format!("openapi '{}' needs file or inline", s.name)),
            (false, false) => {
                return Err(format!(
                    "openapi '{}' has both file and inline; keep one",
                    s.name
                ));
            }
            _ => {}
        }
        if let Some(b) = &s.base_path
            && !b.is_empty()
            && !b.starts_with('/')
        {
            return Err(format!(
                "openapi '{}': base_path must start with '/'",
                s.name
            ));
        }
        if s.max_body_bytes == 0 {
            return Err(format!(
                "openapi '{}': max_body_bytes must be above 0",
                s.name
            ));
        }
    }
    for r in routes {
        if let Some(o) = &r.openapi
            && !specs.iter().any(|s| s.name == o.spec)
        {
            return Err(format!(
                "route '{}' uses openapi spec '{}', which is not defined",
                r.name, o.spec
            ));
        }
    }
    Ok(())
}

fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
}

/// Reads spec text, JSON or YAML, into a JSON value.
pub fn parse_text(text: &str) -> Result<Value, String> {
    let t = text.trim_start_matches('\u{feff}').trim_start();
    if t.starts_with('{') {
        return serde_json::from_str(t).map_err(|e| format!("not valid JSON: {e}"));
    }
    let y: serde_yaml::Value =
        serde_yaml::from_str(t).map_err(|e| format!("not valid JSON or YAML: {e}"))?;
    yaml_to_json(y)
}

fn yaml_to_json(y: serde_yaml::Value) -> Result<Value, String> {
    use serde_yaml::Value as Y;
    Ok(match y {
        Y::Null => Value::Null,
        Y::Bool(b) => Value::Bool(b),
        Y::Number(n) => {
            if let Some(i) = n.as_i64() {
                json!(i)
            } else if let Some(u) = n.as_u64() {
                json!(u)
            } else {
                n.as_f64()
                    .and_then(serde_json::Number::from_f64)
                    .map_or(Value::Null, Value::Number)
            }
        }
        Y::String(s) => Value::String(s),
        Y::Sequence(s) => Value::Array(s.into_iter().map(yaml_to_json).collect::<Result<_, _>>()?),
        Y::Mapping(m) => {
            let mut out = Map::new();
            for (k, v) in m {
                // Status codes (`200:`) and other plain keys become strings.
                let key = match k {
                    Y::String(s) => s,
                    Y::Number(n) => n.to_string(),
                    Y::Bool(b) => b.to_string(),
                    _ => return Err("a YAML key that is not a string".into()),
                };
                out.insert(key, yaml_to_json(v)?);
            }
            Value::Object(out)
        }
        Y::Tagged(t) => yaml_to_json(t.value)?,
    })
}

/// Methods an OpenAPI path item can have.
const METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// Where a parameter goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum In {
    Path,
    Query,
    Header,
    Cookie,
}

impl In {
    fn label(self) -> &'static str {
        match self {
            In::Path => "path parameter",
            In::Query => "query parameter",
            In::Header => "header",
            In::Cookie => "cookie",
        }
    }
}

#[derive(Debug, Clone)]
struct Param {
    name: String,
    at: In,
    required: bool,
    /// The schema, `$ref`s left in place. `Null` when the parameter has
    /// none (or uses `content`): only its presence is checked.
    schema: Value,
    explode: bool,
    deep_object: bool,
}

/// One piece of a path template: `pets`, `{id}` or `{id}.json`.
#[derive(Debug, Clone, PartialEq)]
enum Seg {
    Lit(String),
    Param {
        name: String,
        before: String,
        after: String,
    },
}

#[derive(Debug, Clone)]
struct Body {
    required: bool,
    /// Media types listed (lowercase), each with its schema or `Null`.
    content: Vec<(String, Value)>,
}

#[derive(Debug, Clone)]
struct Op {
    method: String,
    template: String,
    segs: Vec<Seg>,
    params: Vec<Param>,
    body: Option<Body>,
    /// Responses by status key (`200`, `2XX`, `DEFAULT`), in spec order.
    responses: Vec<(String, Resp)>,
    operation_id: String,
    summary: String,
}

/// One response an operation lists.
#[derive(Debug, Clone)]
struct Resp {
    /// Media types listed (lowercase), each with its schema or `Null`.
    content: Vec<(String, Value)>,
    /// Headers listed (lowercase names), but never `content-type`.
    headers: Vec<RespHeader>,
}

#[derive(Debug, Clone)]
struct RespHeader {
    name: String,
    required: bool,
    schema: Value,
}

impl Op {
    /// The response a status answers with: exact, then `NXX`, then
    /// `default`.
    fn response(&self, status: u16) -> Option<usize> {
        let exact = status.to_string();
        let range = format!("{}XX", status / 100);
        self.responses
            .iter()
            .position(|(k, _)| *k == exact)
            .or_else(|| self.responses.iter().position(|(k, _)| *k == range))
            .or_else(|| self.responses.iter().position(|(k, _)| k == "DEFAULT"))
    }

    fn literals(&self) -> usize {
        self.segs
            .iter()
            .filter(|s| matches!(s, Seg::Lit(_)))
            .count()
    }
}

/// A spec compiled for checking requests.
#[derive(Debug)]
pub struct Spec {
    pub name: String,
    pub title: String,
    pub version: String,
    /// 3.0.x or 3.1.x.
    pub openapi: String,
    /// The path before the spec's paths, without a trailing `/`.
    pub base_path: String,
    pub max_body_bytes: u64,
    reject_unknown_query: bool,
    /// The whole document, for `$ref`s.
    doc: Value,
    /// Operations, the most literal paths first.
    ops: Vec<Op>,
    /// Every `pattern` and `patternProperties` key the spec holds that
    /// compiles; a pattern missing here is not checked.
    patterns: HashMap<String, Regex>,
    /// Patterns that use what Rust's regex cannot (lookaround and the
    /// like), so are not checked.
    pub skipped_patterns: Vec<String>,
}

/// An operation, as the dashboard lists them.
#[derive(Debug, Clone, Serialize)]
pub struct OpView {
    pub method: String,
    pub path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub operation_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub summary: String,
    pub body: bool,
    /// The statuses the operation lists (`200`, `4XX`, `default`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub responses: Vec<String>,
}

/// What was wrong with a request.
#[derive(Debug, Clone, PartialEq)]
pub struct Violation {
    pub status: u16,
    pub error: &'static str,
    pub message: String,
    /// The methods the path takes, for a 405's `allow` header.
    pub allow: Option<String>,
}

impl Violation {
    /// An upstream answer that does not fit: what the client gets, if it is
    /// refused, is a 502.
    fn bad_response(message: String) -> Violation {
        Violation {
            status: 502,
            error: "response_not_in_spec",
            message,
            allow: None,
        }
    }

    fn bad(message: String) -> Violation {
        Violation {
            status: 400,
            error: "invalid_request",
            message,
            allow: None,
        }
    }
}

impl Spec {
    /// Compiles a spec entry, reading its file or inline text.
    pub fn load(c: &SpecConfig) -> Result<Spec, String> {
        let text = if c.inline.is_empty() {
            std::fs::read_to_string(&c.file)
                .map_err(|e| format!("openapi '{}': cannot read {}: {e}", c.name, c.file))?
        } else {
            c.inline.clone()
        };
        let doc = parse_text(&text).map_err(|e| format!("openapi '{}': {e}", c.name))?;
        Spec::compile(c, doc).map_err(|e| format!("openapi '{}': {e}", c.name))
    }

    /// Compiles a parsed document.
    pub fn compile(c: &SpecConfig, doc: Value) -> Result<Spec, String> {
        let version = doc["openapi"].as_str().unwrap_or("").to_string();
        if version.is_empty() {
            if doc.get("swagger").is_some() {
                return Err(
                    "Swagger 2.0 specs are not supported; convert it to OpenAPI 3 first".into(),
                );
            }
            return Err("not an OpenAPI document (no 'openapi' field)".into());
        }
        if !version.starts_with("3.") {
            return Err(format!(
                "OpenAPI {version} is not supported; use 3.0 or 3.1"
            ));
        }
        let Some(paths) = doc["paths"].as_object() else {
            return Err("the spec has no 'paths'".into());
        };
        let mut refs = Vec::new();
        collect_refs(&doc, &mut refs);
        for r in &refs {
            if !r.starts_with('#') {
                return Err(format!(
                    "$ref '{r}' points outside the spec; bundle it into one file first"
                ));
            }
            if resolve_pointer(&doc, r).is_none() {
                return Err(format!("$ref '{r}' points at nothing"));
            }
        }
        let mut ops = Vec::new();
        for (template, item) in paths {
            if !template.starts_with('/') {
                return Err(format!("path '{template}' must start with '/'"));
            }
            let item = deref(&doc, item);
            let segs = parse_template(template)?;
            let shared = item["parameters"].as_array().cloned().unwrap_or_default();
            for m in METHODS {
                let Some(op) = item.get(m) else { continue };
                let op = deref(&doc, op);
                let mut params: Vec<Param> = Vec::new();
                for p in shared
                    .iter()
                    .chain(op["parameters"].as_array().into_iter().flatten())
                {
                    let p = param(&doc, p)?;
                    // An operation's parameter replaces the path item's.
                    params.retain(|o| !(o.name == p.name && o.at == p.at));
                    params.push(p);
                }
                for s in &segs {
                    if let Seg::Param { name, .. } = s
                        && !params.iter().any(|p| p.at == In::Path && &p.name == name)
                    {
                        // A template name with no declared parameter: any
                        // string.
                        params.push(Param {
                            name: name.clone(),
                            at: In::Path,
                            required: true,
                            schema: Value::Null,
                            explode: false,
                            deep_object: false,
                        });
                    }
                }
                let body = op.get("requestBody").map(|b| {
                    let b = deref(&doc, b);
                    Body {
                        required: b["required"].as_bool().unwrap_or(false),
                        content: b["content"]
                            .as_object()
                            .map(|c| {
                                c.iter()
                                    .map(|(t, v)| {
                                        (
                                            t.to_ascii_lowercase(),
                                            deref(&doc, v)
                                                .get("schema")
                                                .cloned()
                                                .unwrap_or(Value::Null),
                                        )
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                    }
                });
                let mut responses = Vec::new();
                for (k, r) in op["responses"].as_object().into_iter().flatten() {
                    let r = deref(&doc, r);
                    let key = k.to_ascii_uppercase();
                    let valid = key == "DEFAULT"
                        || (key.len() == 3
                            && matches!(key.as_bytes()[0], b'1'..=b'5')
                            && (key[1..].bytes().all(|b| b.is_ascii_digit()) || &key[1..] == "XX"));
                    if !valid {
                        // Not a status, a range like 2XX, or default
                        // (an `x-` extension, say): not an answer.
                        continue;
                    }
                    let content = r["content"]
                        .as_object()
                        .map(|c| {
                            c.iter()
                                .map(|(t, v)| {
                                    (
                                        t.to_ascii_lowercase(),
                                        deref(&doc, v)
                                            .get("schema")
                                            .cloned()
                                            .unwrap_or(Value::Null),
                                    )
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let headers = r["headers"]
                        .as_object()
                        .map(|h| {
                            h.iter()
                                .filter(|(n, _)| !n.eq_ignore_ascii_case("content-type"))
                                .map(|(n, v)| {
                                    let v = deref(&doc, v);
                                    RespHeader {
                                        name: n.to_ascii_lowercase(),
                                        required: v["required"].as_bool().unwrap_or(false),
                                        schema: v.get("schema").cloned().unwrap_or(Value::Null),
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    responses.push((key, Resp { content, headers }));
                }
                ops.push(Op {
                    method: m.to_ascii_uppercase(),
                    template: template.clone(),
                    segs: segs.clone(),
                    params,
                    body,
                    responses,
                    operation_id: op["operationId"].as_str().unwrap_or("").to_string(),
                    summary: op["summary"].as_str().unwrap_or("").to_string(),
                });
            }
        }
        // A concrete path wins over a templated one of the same shape.
        ops.sort_by(|a, b| {
            b.literals()
                .cmp(&a.literals())
                .then(a.template.cmp(&b.template))
        });
        let mut patterns = HashMap::new();
        let mut skipped_patterns = Vec::new();
        collect_patterns(&doc, &mut |p: &str| {
            if patterns.contains_key(p) || skipped_patterns.iter().any(|s| s == p) {
                return;
            }
            match Regex::new(p) {
                Ok(re) => {
                    patterns.insert(p.to_string(), re);
                }
                Err(_) => skipped_patterns.push(p.to_string()),
            }
        });
        let base_path = c
            .base_path
            .clone()
            .unwrap_or_else(|| server_path(&doc))
            .trim_end_matches('/')
            .to_string();
        Ok(Spec {
            name: c.name.clone(),
            title: doc["info"]["title"].as_str().unwrap_or("").to_string(),
            version: doc["info"]["version"].as_str().unwrap_or("").to_string(),
            openapi: version,
            base_path,
            max_body_bytes: c.max_body_bytes,
            reject_unknown_query: c.reject_unknown_query,
            doc,
            ops,
            patterns,
            skipped_patterns,
        })
    }

    pub fn operations(&self) -> Vec<OpView> {
        let mut v: Vec<OpView> = self
            .ops
            .iter()
            .map(|o| OpView {
                method: o.method.clone(),
                path: o.template.clone(),
                operation_id: o.operation_id.clone(),
                summary: o.summary.clone(),
                body: o.body.is_some(),
                responses: o
                    .responses
                    .iter()
                    .map(|(k, _)| {
                        if k == "DEFAULT" {
                            "default".to_string()
                        } else {
                            k.clone()
                        }
                    })
                    .collect(),
            })
            .collect();
        v.sort_by(|a, b| {
            a.path
                .cmp(&b.path)
                .then(method_rank(&a.method).cmp(&method_rank(&b.method)))
        });
        v
    }

    /// Finds the operation for a request path (no query) and method.
    fn find(&self, method: &str, path: &str) -> Result<(usize, Vec<(String, String)>), Violation> {
        let rest = if self.base_path.is_empty() {
            Some(path)
        } else {
            strip_prefix_ic(path, &self.base_path).filter(|r| r.is_empty() || r.starts_with('/'))
        };
        let not_found = || Violation {
            status: 404,
            error: "not_in_spec",
            message: format!("{path} is not a path of this API"),
            allow: None,
        };
        let Some(rest) = rest else {
            return Err(not_found());
        };
        let rest = if rest.is_empty() { "/" } else { rest };
        let parts: Vec<&str> = rest[1..].split('/').collect();
        let mut allow: Vec<&str> = Vec::new();
        // The most literal matching template takes the path; its methods
        // are the ones allowed.
        let mut best: Option<usize> = None;
        for (i, op) in self.ops.iter().enumerate() {
            if best.is_some_and(|b| self.ops[b].template != op.template) {
                break;
            }
            let Some(vars) = match_segs(&op.segs, &parts) else {
                continue;
            };
            best.get_or_insert(i);
            if op.method == method
                || (method == "HEAD" && op.method == "GET" && !self.has(&op.template, "HEAD"))
            {
                return Ok((i, vars));
            }
            allow.push(&op.method);
        }
        if best.is_none() {
            return Err(not_found());
        }
        allow.sort_by_key(|m| method_rank(m));
        Err(Violation {
            status: 405,
            error: "method_not_in_spec",
            message: format!(
                "{method} is not an operation of {}",
                self.ops[best.unwrap_or(0)].template
            ),
            allow: Some(allow.join(", ")),
        })
    }

    fn has(&self, template: &str, method: &str) -> bool {
        self.ops
            .iter()
            .any(|o| o.template == template && o.method == method)
    }

    /// Checks a request's method, path, parameters and body headers. On
    /// success, says whether its body is to be checked too: the operation
    /// has a JSON schema for the request's content type.
    pub fn check_head(&self, req: &Head<'_>) -> Result<Option<BodyCheck>, Violation> {
        let (i, vars) = self.find(req.method, req.path)?;
        let op = &self.ops[i];
        let mut errs = Vec::new();
        let query = parse_query(req.query.unwrap_or(""));
        let cookies = req.header("cookie").map(parse_cookies).unwrap_or_default();
        for p in &op.params {
            let raw: Option<Value> = match p.at {
                In::Path => vars
                    .iter()
                    .find(|(n, _)| n == &p.name)
                    .map(|(_, v)| self.coerce(&p.schema, &[v.as_str()], false)),
                In::Query => self.query_value(p, &query),
                In::Header => req
                    .header(&p.name)
                    .map(|v| self.coerce(&p.schema, &[v.trim()], false)),
                In::Cookie => cookies
                    .iter()
                    .find(|(n, _)| n == &p.name)
                    .map(|(_, v)| self.coerce(&p.schema, &[v.as_str()], false)),
            };
            match raw {
                None if p.required => {
                    errs.push(format!("{} '{}' is required", p.at.label(), p.name))
                }
                Some(v) if !p.schema.is_null() => {
                    let mut found = Vec::new();
                    self.validate(&p.schema, &v, "", &mut found, 0, true);
                    for e in found {
                        errs.push(format!("{} '{}'{e}", p.at.label(), p.name));
                    }
                }
                _ => {}
            }
        }
        if self.reject_unknown_query {
            for (k, _) in &query {
                let base = k.split('[').next().unwrap_or(k);
                if !op
                    .params
                    .iter()
                    .any(|p| p.at == In::Query && (p.name == *k || p.name == base))
                {
                    errs.push(format!(
                        "query parameter '{k}' is not part of this operation"
                    ));
                }
            }
        }
        if !errs.is_empty() {
            return Err(Violation::bad(summarize(errs)));
        }
        let Some(body) = &op.body else {
            return Ok(None);
        };
        if !req.has_body {
            if body.required {
                return Err(Violation::bad("a request body is required".into()));
            }
            return Ok(None);
        }
        let ct = req
            .header("content-type")
            .map(|c| {
                c.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
            })
            .unwrap_or_default();
        let Some((_, schema)) = media_match(&body.content, &ct) else {
            if body.content.is_empty() {
                return Ok(None);
            }
            let listed: Vec<&str> = body.content.iter().map(|(t, _)| t.as_str()).collect();
            return Err(Violation {
                status: 415,
                error: "unsupported_media_type",
                message: if ct.is_empty() {
                    format!("the body needs a content-type: {}", listed.join(", "))
                } else {
                    format!(
                        "content-type {ct} is not accepted here; use {}",
                        listed.join(", ")
                    )
                },
                allow: None,
            });
        };
        if schema.is_null() || !is_json(&ct) {
            return Ok(None);
        }
        Ok(Some(BodyCheck { op: i }))
    }

    /// Checks a body read whole against the operation's schema.
    pub fn check_body(
        &self,
        check: &BodyCheck,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Result<(), Violation> {
        let Some(b) = &self.ops[check.op].body else {
            return Ok(());
        };
        if body.is_empty() {
            return if b.required {
                Err(Violation::bad("a request body is required".into()))
            } else {
                Ok(())
            };
        }
        let ct = content_type
            .map(|c| {
                c.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
            })
            .unwrap_or_default();
        let Some((_, schema)) = media_match(&b.content, &ct) else {
            return Ok(());
        };
        let v: Value = serde_json::from_slice(body)
            .map_err(|e| Violation::bad(format!("the body is not valid JSON: {e}")))?;
        let mut errs = Vec::new();
        self.validate(schema, &v, "", &mut errs, 0, true);
        if errs.is_empty() {
            Ok(())
        } else {
            Err(Violation::bad(summarize(
                errs.into_iter().map(|e| format!("body{e}")).collect(),
            )))
        }
    }

    /// Checks an answer's status, headers and content type against the
    /// operation the request matched. On success, says whether its body is
    /// to be checked too: the response has a JSON schema for the answer's
    /// content type.
    pub fn check_response_head<'h>(
        &self,
        op: usize,
        status: u16,
        headers: &dyn Fn(&str) -> Option<&'h str>,
        has_body: bool,
    ) -> Result<Option<RespBodyCheck>, Violation> {
        let o = &self.ops[op];
        if o.responses.is_empty() {
            return Ok(None);
        }
        let Some(ri) = o.response(status) else {
            let listed: Vec<String> = o
                .responses
                .iter()
                .map(|(k, _)| k.replace("DEFAULT", "default"))
                .collect();
            return Err(Violation::bad_response(format!(
                "status {status} is not an answer of {} {} (the spec lists {})",
                o.method,
                o.template,
                listed.join(", ")
            )));
        };
        let r = &o.responses[ri].1;
        let mut errs = Vec::new();
        for h in &r.headers {
            match headers(&h.name) {
                None if h.required => errs.push(format!("header '{}' is required", h.name)),
                Some(v) if !h.schema.is_null() => {
                    let v = self.coerce(&h.schema, &[v.trim()], false);
                    let mut found = Vec::new();
                    self.validate(&h.schema, &v, "", &mut found, 0, false);
                    for e in found {
                        errs.push(format!("header '{}'{e}", h.name));
                    }
                }
                _ => {}
            }
        }
        if !errs.is_empty() {
            return Err(Violation::bad_response(summarize(errs)));
        }
        // A spec that lists no content says nothing about the body.
        if !has_body || r.content.is_empty() {
            return Ok(None);
        }
        let ct = headers("content-type")
            .map(|c| {
                c.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
            })
            .unwrap_or_default();
        let Some((_, schema)) = media_match(&r.content, &ct) else {
            let listed: Vec<&str> = r.content.iter().map(|(t, _)| t.as_str()).collect();
            return Err(Violation::bad_response(if ct.is_empty() {
                format!(
                    "the answer has no content-type; the spec lists {}",
                    listed.join(", ")
                )
            } else {
                format!(
                    "content-type {ct} is not one the spec lists for {status} ({})",
                    listed.join(", ")
                )
            }));
        };
        // A compressed body can't be read as it streams past.
        let encoded = headers("content-encoding")
            .is_some_and(|e| !e.trim().is_empty() && !e.trim().eq_ignore_ascii_case("identity"));
        if schema.is_null() || !is_json(&ct) || encoded {
            return Ok(None);
        }
        Ok(Some(RespBodyCheck { op, response: ri }))
    }

    /// Checks an answer's body, read whole, against its response schema.
    pub fn check_response_body(
        &self,
        check: &RespBodyCheck,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Result<(), Violation> {
        let r = &self.ops[check.op].responses[check.response].1;
        let ct = content_type
            .map(|c| {
                c.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
            })
            .unwrap_or_default();
        let Some((_, schema)) = media_match(&r.content, &ct) else {
            return Ok(());
        };
        if body.is_empty() {
            return Err(Violation::bad_response(
                "the answer's body is empty; the spec describes one".into(),
            ));
        }
        let v: Value = serde_json::from_slice(body).map_err(|e| {
            Violation::bad_response(format!("the answer's body is not valid JSON: {e}"))
        })?;
        let mut errs = Vec::new();
        self.validate(schema, &v, "", &mut errs, 0, false);
        if errs.is_empty() {
            Ok(())
        } else {
            Err(Violation::bad_response(summarize(
                errs.into_iter().map(|e| format!("body{e}")).collect(),
            )))
        }
    }

    fn query_value(&self, p: &Param, query: &[(String, String)]) -> Option<Value> {
        let schema = self.resolve(&p.schema);
        if p.deep_object {
            let prefix = format!("{}[", p.name);
            let mut obj = Map::new();
            for (k, v) in query {
                if let Some(key) = k.strip_prefix(&prefix).and_then(|r| r.strip_suffix(']')) {
                    let ps = self.resolve(&schema["properties"][key]);
                    obj.insert(key.to_string(), self.coerce(ps, &[v.as_str()], false));
                }
            }
            return (!obj.is_empty()).then_some(Value::Object(obj));
        }
        let vals: Vec<&str> = query
            .iter()
            .filter(|(k, _)| *k == p.name)
            .map(|(_, v)| v.as_str())
            .collect();
        if vals.is_empty() {
            return None;
        }
        if is_type(schema, "array") {
            if p.explode {
                return Some(self.coerce(schema, &vals, true));
            }
            let split: Vec<&str> = vals[0].split(',').collect();
            return Some(self.coerce(schema, &split, true));
        }
        Some(self.coerce(schema, &vals[..1], false))
    }

    /// Turns parameter text into the JSON value its schema describes, as
    /// far as it reads that way; what does not stays a string for the
    /// schema check to refuse.
    fn coerce(&self, schema: &Value, vals: &[&str], array: bool) -> Value {
        let schema = self.resolve(schema);
        if array || is_type(schema, "array") {
            let items = self.resolve(&schema["items"]);
            let list: Vec<&str> = if array || vals.len() > 1 {
                vals.to_vec()
            } else {
                vals.first()
                    .map(|v| v.split(',').collect())
                    .unwrap_or_default()
            };
            return Value::Array(list.iter().map(|v| self.scalar(items, v)).collect());
        }
        self.scalar(schema, vals.first().copied().unwrap_or(""))
    }

    fn scalar(&self, schema: &Value, v: &str) -> Value {
        let schema = self.resolve(schema);
        for t in types(schema) {
            match t {
                "integer" => {
                    if let Ok(i) = v.parse::<i64>() {
                        return json!(i);
                    }
                    if let Ok(u) = v.parse::<u64>() {
                        return json!(u);
                    }
                }
                "number" => {
                    if let Ok(f) = v.parse::<f64>()
                        && f.is_finite()
                    {
                        if let Ok(i) = v.parse::<i64>() {
                            return json!(i);
                        }
                        return json!(f);
                    }
                }
                "boolean" => match v {
                    "true" => return Value::Bool(true),
                    "false" => return Value::Bool(false),
                    _ => {}
                },
                "null" if v.is_empty() || v == "null" => return Value::Null,
                _ => {}
            }
        }
        Value::String(v.to_string())
    }

    /// Follows `$ref`s (at most 32 deep).
    fn resolve<'a>(&'a self, mut s: &'a Value) -> &'a Value {
        for _ in 0..32 {
            match s.get("$ref").and_then(Value::as_str) {
                Some(r) => match resolve_pointer(&self.doc, r) {
                    Some(t) => s = t,
                    None => return &Value::Null,
                },
                None => break,
            }
        }
        s
    }

    /// Checks `v` against `schema`, adding a line per problem to `errs`
    /// (at most 10), each starting with where it is.
    fn validate(
        &self,
        schema: &Value,
        v: &Value,
        at: &str,
        errs: &mut Vec<String>,
        depth: usize,
        request: bool,
    ) {
        if errs.len() >= 10 || depth > 64 {
            return;
        }
        let s = match schema {
            Value::Bool(true) | Value::Null => return,
            Value::Bool(false) => {
                errs.push(format!("{at} is not allowed"));
                return;
            }
            Value::Object(o) => o,
            _ => return,
        };
        let here = || {
            if at.is_empty() {
                String::new()
            } else {
                at.to_string()
            }
        };
        if let Some(r) = s.get("$ref").and_then(Value::as_str) {
            match resolve_pointer(&self.doc, r) {
                Some(t) => self.validate(t, v, at, errs, depth + 1, request),
                None => errs.push(format!("{at}: schema {r} is missing")),
            }
            // 3.0 ignores a $ref's siblings; 3.1 keeps them, and the
            // check below does no harm to a 3.0 spec without any.
            if s.len() == 1 {
                return;
            }
        }
        let nullable = s.get("nullable").and_then(Value::as_bool).unwrap_or(false);
        if v.is_null() && nullable {
            return;
        }
        let ts = types(schema);
        if !ts.is_empty() && !ts.iter().any(|t| type_fits(t, v)) {
            errs.push(format!(
                "{}: must be {}, not {}",
                here(),
                ts.iter()
                    .map(|t| article(t))
                    .collect::<Vec<_>>()
                    .join(" or "),
                kind(v)
            ));
            return;
        }
        if let Some(e) = s.get("enum").and_then(Value::as_array)
            && !e.iter().any(|x| json_eq(x, v))
        {
            let shown: Vec<String> = e.iter().take(8).map(Value::to_string).collect();
            errs.push(format!("{}: must be one of {}", here(), shown.join(", ")));
        }
        if let Some(c) = s.get("const")
            && !json_eq(c, v)
        {
            errs.push(format!("{}: must be {c}", here()));
        }
        match v {
            Value::Number(n) => {
                let x = n.as_f64().unwrap_or(0.0);
                let num = |k: &str| s.get(k).and_then(Value::as_f64);
                let excl = |k: &str| s.get(k).and_then(Value::as_bool).unwrap_or(false);
                if let Some(m) = num("minimum") {
                    if excl("exclusiveMinimum") && x <= m {
                        errs.push(format!("{}: must be above {m}", here()));
                    } else if x < m {
                        errs.push(format!("{}: must be at least {m}", here()));
                    }
                }
                if let Some(m) = num("maximum") {
                    if excl("exclusiveMaximum") && x >= m {
                        errs.push(format!("{}: must be below {m}", here()));
                    } else if x > m {
                        errs.push(format!("{}: must be at most {m}", here()));
                    }
                }
                if let Some(m) = num("exclusiveMinimum")
                    && x <= m
                {
                    errs.push(format!("{}: must be above {m}", here()));
                }
                if let Some(m) = num("exclusiveMaximum")
                    && x >= m
                {
                    errs.push(format!("{}: must be below {m}", here()));
                }
                if let Some(m) = num("multipleOf")
                    && m > 0.0
                {
                    let q = x / m;
                    if (q - q.round()).abs() > 1e-9 {
                        errs.push(format!("{}: must be a multiple of {m}", here()));
                    }
                }
                match s.get("format").and_then(Value::as_str) {
                    Some("int32") if !(i32::MIN as f64..=i32::MAX as f64).contains(&x) => {
                        errs.push(format!("{}: must fit in 32 bits", here()));
                    }
                    Some("int64")
                        if n.as_i64().is_none()
                            && n.as_u64().is_none()
                            && x.fract() == 0.0
                            && x.abs() > 9.2e18 =>
                    {
                        errs.push(format!("{}: must fit in 64 bits", here()));
                    }
                    _ => {}
                }
            }
            Value::String(t) => {
                let len = t.chars().count() as u64;
                if let Some(m) = s.get("minLength").and_then(Value::as_u64)
                    && len < m
                {
                    errs.push(format!("{}: must be at least {m} characters long", here()));
                }
                if let Some(m) = s.get("maxLength").and_then(Value::as_u64)
                    && len > m
                {
                    errs.push(format!("{}: must be at most {m} characters", here()));
                }
                if let Some(p) = s.get("pattern").and_then(Value::as_str)
                    && let Some(re) = self.patterns.get(p)
                    && !re.is_match(t)
                {
                    errs.push(format!("{}: must match {p}", here()));
                }
                if let Some(f) = s.get("format").and_then(Value::as_str)
                    && !format_fits(f, t)
                {
                    errs.push(format!("{}: must be a valid {f}", here()));
                }
            }
            Value::Array(items) => {
                let n = items.len() as u64;
                if let Some(m) = s.get("minItems").and_then(Value::as_u64)
                    && n < m
                {
                    errs.push(format!("{}: must have at least {m} items", here()));
                }
                if let Some(m) = s.get("maxItems").and_then(Value::as_u64)
                    && n > m
                {
                    errs.push(format!("{}: must have at most {m} items", here()));
                }
                if s.get("uniqueItems").and_then(Value::as_bool) == Some(true) {
                    'dup: for (i, a) in items.iter().enumerate() {
                        for b in &items[..i] {
                            if json_eq(a, b) {
                                errs.push(format!("{}: items must be unique", here()));
                                break 'dup;
                            }
                        }
                    }
                }
                let prefix = s.get("prefixItems").and_then(Value::as_array);
                let skip = prefix.map_or(0, Vec::len);
                if let Some(p) = prefix {
                    for (i, (sch, item)) in p.iter().zip(items).enumerate() {
                        self.validate(sch, item, &format!("{at}[{i}]"), errs, depth + 1, request);
                    }
                }
                if let Some(is) = s.get("items") {
                    match is {
                        // 3.0 tuple-style items.
                        Value::Array(list) => {
                            for (i, (sch, item)) in list.iter().zip(items).enumerate() {
                                self.validate(
                                    sch,
                                    item,
                                    &format!("{at}[{i}]"),
                                    errs,
                                    depth + 1,
                                    request,
                                );
                            }
                        }
                        sch => {
                            for (i, item) in items.iter().enumerate().skip(skip) {
                                self.validate(
                                    sch,
                                    item,
                                    &format!("{at}[{i}]"),
                                    errs,
                                    depth + 1,
                                    request,
                                );
                                if errs.len() >= 10 {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            Value::Object(obj) => {
                let n = obj.len() as u64;
                if let Some(m) = s.get("minProperties").and_then(Value::as_u64)
                    && n < m
                {
                    errs.push(format!("{}: must have at least {m} properties", here()));
                }
                if let Some(m) = s.get("maxProperties").and_then(Value::as_u64)
                    && n > m
                {
                    errs.push(format!("{}: must have at most {m} properties", here()));
                }
                let props = s.get("properties").and_then(Value::as_object);
                if let Some(req) = s.get("required").and_then(Value::as_array) {
                    for r in req.iter().filter_map(Value::as_str) {
                        if obj.contains_key(r) {
                            continue;
                        }
                        // A read-only property is the server's to fill in:
                        // a request need not send it. A write-only one
                        // (a password) never comes back in an answer.
                        let flag = |k: &str| {
                            props
                                .and_then(|p| p.get(r))
                                .map(|p| self.resolve(p))
                                .and_then(|p| p.get(k))
                                .and_then(Value::as_bool)
                                == Some(true)
                        };
                        let exempt = if request {
                            flag("readOnly")
                        } else {
                            flag("writeOnly")
                        };
                        if !exempt {
                            errs.push(format!(
                                "{}: '{r}' is required",
                                if at.is_empty() { "" } else { at }
                            ));
                        }
                    }
                }
                let pattern_props = s.get("patternProperties").and_then(Value::as_object);
                for (k, item) in obj {
                    let path = format!("{at}.{k}");
                    let mut known = false;
                    if let Some(sch) = props.and_then(|p| p.get(k)) {
                        known = true;
                        self.validate(sch, item, &path, errs, depth + 1, request);
                    }
                    if let Some(pp) = pattern_props {
                        for (p, sch) in pp {
                            if self.patterns.get(p).is_some_and(|re| re.is_match(k)) {
                                known = true;
                                self.validate(sch, item, &path, errs, depth + 1, request);
                            }
                        }
                    }
                    if !known {
                        match s.get("additionalProperties") {
                            Some(Value::Bool(false)) => {
                                errs.push(format!(
                                    "{}: '{k}' is not allowed",
                                    if at.is_empty() { "" } else { at }
                                ));
                            }
                            Some(sch @ Value::Object(_)) => {
                                self.validate(sch, item, &path, errs, depth + 1, request);
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
        if let Some(all) = s.get("allOf").and_then(Value::as_array) {
            for sch in all {
                self.validate(sch, v, at, errs, depth + 1, request);
            }
        }
        if let Some(any) = s.get("anyOf").and_then(Value::as_array) {
            let fits = any.iter().any(|sch| {
                let mut e = Vec::new();
                self.validate(sch, v, at, &mut e, depth + 1, request);
                e.is_empty()
            });
            if !fits {
                errs.push(format!("{}: fits none of the allowed shapes", here()));
            }
        }
        if let Some(one) = s.get("oneOf").and_then(Value::as_array) {
            let mut fitting = 0;
            let mut first_errs: Option<Vec<String>> = None;
            for sch in one {
                let mut e = Vec::new();
                self.validate(sch, v, at, &mut e, depth + 1, request);
                if e.is_empty() {
                    fitting += 1;
                } else if first_errs.is_none() {
                    first_errs = Some(e);
                }
            }
            match fitting {
                1 => {}
                0 if one.len() == 1 => errs.extend(first_errs.unwrap_or_default()),
                0 => errs.push(format!("{}: fits none of the allowed shapes", here())),
                _ => errs.push(format!(
                    "{}: fits more than one of the allowed shapes",
                    here()
                )),
            }
        }
        if let Some(not) = s.get("not") {
            let mut e = Vec::new();
            self.validate(not, v, at, &mut e, depth + 1, request);
            if e.is_empty() {
                errs.push(format!("{}: has a shape that is not allowed", here()));
            }
        }
    }
}

/// The request head a spec checks.
pub struct Head<'a> {
    pub method: &'a str,
    /// The path, without the query.
    pub path: &'a str,
    pub query: Option<&'a str>,
    /// Looks a header up by its name, whatever the case.
    pub headers: &'a dyn Fn(&str) -> Option<&'a str>,
    /// The request has a body (a length above 0, or chunked).
    pub has_body: bool,
}

impl<'a> Head<'a> {
    fn header(&self, name: &str) -> Option<&'a str> {
        (self.headers)(name)
    }
}

/// A body still to check once it is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodyCheck {
    op: usize,
}

/// An answer's body still to check once it has gone by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RespBodyCheck {
    op: usize,
    response: usize,
}

/// A request whose answer a route checks: made when the request starts,
/// used when the answer's head arrives.
#[derive(Debug)]
pub struct ResponseCheck {
    spec: std::sync::Arc<Spec>,
    route: String,
    mode: Mode,
    op: usize,
    method: String,
    path: String,
}

/// What an engine does with an answer's head after
/// `ResponseCheck::head`.
#[derive(Debug)]
pub enum RespVerdict {
    /// Send it on; nothing more to check.
    Pass,
    /// Send it on, feeding the body to the tap as it goes by.
    Body(Box<ResponseTap>),
    /// Answer 502 in its place. The violation says what was wrong, for
    /// logs; the client gets only that the answer did not fit.
    Refuse(Violation),
}

/// The message a client gets with a refused answer: what was wrong stays
/// in the dashboard and the log.
pub const RESPONSE_REFUSED: &str = "the upstream's answer does not fit the API spec";

impl ResponseCheck {
    /// Checks an answer's head; counts it unless its body is still to be
    /// checked. `content_length` is the body's length when known.
    pub fn head<'h>(
        self: Box<Self>,
        status: u16,
        headers: &dyn Fn(&str) -> Option<&'h str>,
        has_body: bool,
        content_length: Option<u64>,
    ) -> RespVerdict {
        let st = stats(&self.spec.name);
        let has_body = has_body && self.method != "HEAD";
        match self
            .spec
            .check_response_head(self.op, status, headers, has_body)
        {
            Ok(Some(check)) => {
                let max = self.spec.max_body_bytes;
                // Too large to keep a copy of: the head fit, which is all
                // that is checked.
                if content_length.is_some_and(|n| n > max) {
                    st.resp_passed.fetch_add(1, Ordering::Relaxed);
                    return RespVerdict::Pass;
                }
                let content_type = headers("content-type").map(str::to_string);
                RespVerdict::Body(Box::new(ResponseTap {
                    check: self,
                    body_check: check,
                    status,
                    content_type,
                    buf: Vec::new(),
                    max: usize::try_from(max).unwrap_or(usize::MAX),
                    over: false,
                }))
            }
            Ok(None) => {
                st.resp_passed.fetch_add(1, Ordering::Relaxed);
                RespVerdict::Pass
            }
            Err(v) => {
                let refused = self.mode == Mode::Enforce;
                self.record(status, &v, refused);
                if refused {
                    RespVerdict::Refuse(v)
                } else {
                    RespVerdict::Pass
                }
            }
        }
    }

    fn record(&self, status: u16, v: &Violation, refused: bool) {
        let st = stats(&self.spec.name);
        if refused {
            st.resp_refused.fetch_add(1, Ordering::Relaxed);
            log::warn!(
                "openapi {}: {} {} on route {}: refused the upstream's {status}: {}",
                self.spec.name,
                self.method,
                self.path,
                self.route,
                v.message
            );
        } else {
            st.resp_reported.fetch_add(1, Ordering::Relaxed);
            log::info!(
                "openapi {}: {} {} on route {}: the upstream's {status} does not fit the spec: {}",
                self.spec.name,
                self.method,
                self.path,
                self.route,
                v.message
            );
        }
        keep_recent(
            st,
            json!({
                "at": crate::access_log::now_ms(),
                "kind": "response",
                "route": self.route,
                "method": self.method,
                "path": self.path,
                "status": status,
                "error": v.error,
                "message": v.message,
                "refused": refused,
            }),
        );
    }
}

/// A copy of an answer's body, kept as it streams to the client (up to
/// the spec's `max_body_bytes`) and checked when it ends.
#[derive(Debug)]
pub struct ResponseTap {
    check: Box<ResponseCheck>,
    body_check: RespBodyCheck,
    status: u16,
    content_type: Option<String>,
    buf: Vec<u8>,
    max: usize,
    over: bool,
}

impl ResponseTap {
    pub fn feed(&mut self, d: &[u8]) {
        if self.over {
            return;
        }
        if self.buf.len() + d.len() > self.max {
            // Past the limit: only the head is checked.
            self.over = true;
            self.buf = Vec::new();
            return;
        }
        self.buf.extend_from_slice(d);
    }

    /// Checks the body once it has all gone by. A body cut off (`complete`
    /// false) is not judged.
    pub fn finish(self, complete: bool) {
        let st = stats(&self.check.spec.name);
        if self.over || !complete {
            st.resp_passed.fetch_add(1, Ordering::Relaxed);
            return;
        }
        match self.check.spec.check_response_body(
            &self.body_check,
            self.content_type.as_deref(),
            &self.buf,
        ) {
            Ok(()) => {
                st.resp_passed.fetch_add(1, Ordering::Relaxed);
            }
            // Already on its way to the client: reported, whatever the
            // mode.
            Err(v) => self.check.record(self.status, &v, false),
        }
    }
}

/// A route's spec and mode, as the runtime keeps them.
#[derive(Debug, Clone)]
pub struct Validator {
    pub spec: std::sync::Arc<Spec>,
    pub mode: Mode,
    pub skip_body: bool,
    /// Check the upstream's answers too, and how.
    pub responses: Option<Mode>,
    pub route: String,
}

/// What an engine does with a request after `Validator::head`.
#[derive(Debug)]
pub enum Verdict {
    /// Go on; nothing more to check.
    Pass,
    /// Go on, reading the body whole (at most `max` bytes) and checking
    /// it with `Validator::body`.
    Body { check: BodyCheck, max: usize },
    /// Refuse with this.
    Refuse(Violation),
}

impl Validator {
    /// For a route that checks answers: the operation the request matched,
    /// to check its answer against. `None` when answers go unchecked or
    /// the request is not in the spec.
    pub fn response_check(&self, method: &str, path: &str) -> Option<Box<ResponseCheck>> {
        let mode = self.responses?;
        let (op, _) = self.spec.find(method, path).ok()?;
        Some(Box::new(ResponseCheck {
            spec: std::sync::Arc::clone(&self.spec),
            route: self.route.clone(),
            mode,
            op,
            method: method.to_string(),
            path: path.to_string(),
        }))
    }

    /// Checks a request head; counts the outcome.
    pub fn head(&self, req: &Head<'_>, content_length: Option<u64>) -> Verdict {
        let st = stats(&self.spec.name);
        match self.spec.check_head(req) {
            Ok(Some(check)) if !self.skip_body => {
                let max = self.spec.max_body_bytes;
                if content_length.is_some_and(|n| n > max) {
                    let v = Violation {
                        status: 413,
                        error: "body_too_large",
                        message: format!(
                            "bodies checked against the API spec can be at most {max} bytes"
                        ),
                        allow: None,
                    };
                    return self.failed(req.method, req.path, v);
                }
                // In report mode a body of unknown length goes on unread:
                // reading it could refuse it for its size.
                if self.mode == Mode::Report && content_length.is_none() {
                    st.passed.fetch_add(1, Ordering::Relaxed);
                    return Verdict::Pass;
                }
                Verdict::Body {
                    check,
                    max: usize::try_from(max).unwrap_or(usize::MAX),
                }
            }
            Ok(_) => {
                st.passed.fetch_add(1, Ordering::Relaxed);
                Verdict::Pass
            }
            Err(v) => self.failed(req.method, req.path, v),
        }
    }

    /// Checks a body read whole; `Some` is the answer to refuse with.
    pub fn body(
        &self,
        method: &str,
        path: &str,
        check: &BodyCheck,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Option<Violation> {
        match self.spec.check_body(check, content_type, body) {
            Ok(()) => {
                stats(&self.spec.name)
                    .passed
                    .fetch_add(1, Ordering::Relaxed);
                None
            }
            Err(v) => match self.failed(method, path, v) {
                Verdict::Refuse(v) => Some(v),
                _ => None,
            },
        }
    }

    fn failed(&self, method: &str, path: &str, v: Violation) -> Verdict {
        let st = stats(&self.spec.name);
        let refused = self.mode == Mode::Enforce;
        if refused {
            st.refused.fetch_add(1, Ordering::Relaxed);
        } else {
            st.reported.fetch_add(1, Ordering::Relaxed);
            log::info!(
                "openapi {}: {method} {path} on route {} does not fit the spec: {}",
                self.spec.name,
                self.route,
                v.message
            );
        }
        keep_recent(
            st,
            json!({
                "at": crate::access_log::now_ms(),
                "kind": "request",
                "route": self.route,
                "method": method,
                "path": path,
                "status": v.status,
                "error": v.error,
                "message": v.message,
                "refused": refused,
            }),
        );
        if refused {
            Verdict::Refuse(v)
        } else {
            Verdict::Pass
        }
    }
}

/// The config's specs, compiled, and each route's validator by route
/// index.
pub struct Built {
    pub specs: Vec<std::sync::Arc<Spec>>,
    pub routes: Vec<Option<Validator>>,
}

/// Compiles every spec (a broken one fails the config, used or not) and
/// gives each route with `openapi` its validator.
pub fn build(specs: &[SpecConfig], routes: &[RouteConfig]) -> Result<Built, String> {
    let mut loaded = Vec::new();
    for s in specs {
        let spec = Spec::load(s)?;
        for p in &spec.skipped_patterns {
            log::warn!(
                "openapi {}: pattern {p} is not checked (unsupported regex)",
                s.name
            );
        }
        loaded.push(std::sync::Arc::new(spec));
    }
    let routes = routes
        .iter()
        .map(|r| {
            let o = r.openapi.as_ref()?;
            Some(Validator {
                spec: std::sync::Arc::clone(loaded.iter().find(|s| s.name == o.spec)?),
                mode: o.mode,
                skip_body: o.skip_body,
                responses: o.responses,
                route: r.name.clone(),
            })
        })
        .collect();
    Ok(Built {
        specs: loaded,
        routes,
    })
}

/// A spec as `GET /api/openapi` shows it: what it is, which routes check
/// against it and how, and its counts.
pub fn view(spec: &Spec, cfg: &crate::config::Config, operations: bool) -> Value {
    let entry = cfg.openapi.iter().find(|s| s.name == spec.name);
    let routes: Vec<Value> = cfg
        .routes
        .iter()
        .filter_map(|r| {
            let o = r.openapi.as_ref().filter(|o| o.spec == spec.name)?;
            Some(json!({
                "name": r.name,
                "project": r.project,
                "path_prefix": r.path_prefix,
                "mode": o.mode,
                "skip_body": o.skip_body,
                "responses": o.responses,
            }))
        })
        .collect();
    let mut v = json!({
        "name": spec.name,
        "title": spec.title,
        "api_version": spec.version,
        "openapi": spec.openapi,
        "base_path": spec.base_path,
        "source": entry.map_or("", |e| if e.inline.is_empty() { "file" } else { "inline" }),
        "file": entry.map_or("", |e| e.file.as_str()),
        "max_body_bytes": spec.max_body_bytes,
        "reject_unknown_query": spec.reject_unknown_query,
        "operation_count": spec.ops.len(),
        "skipped_patterns": spec.skipped_patterns,
        "routes": routes,
        "stats": stats_view(&spec.name),
    });
    if operations {
        v["operations"] = json!(spec.operations());
    }
    v
}

/// Routes an import made earlier, which a new import of the same spec
/// replaces: named `<spec>` or `<spec>.<something>`.
pub fn imported_by(route: &str, spec: &str) -> bool {
    route == spec || route.strip_prefix(spec).is_some_and(|r| r.starts_with('.'))
}

const RECENT: usize = 50;

/// Counts per spec, kept across reloads.
#[derive(Default)]
pub struct SpecStats {
    pub passed: AtomicU64,
    pub refused: AtomicU64,
    pub reported: AtomicU64,
    /// The same for upstream answers, on routes that check them.
    pub resp_passed: AtomicU64,
    pub resp_refused: AtomicU64,
    pub resp_reported: AtomicU64,
    /// Requests and answers that did not fit, newest last.
    pub recent: Mutex<VecDeque<Value>>,
}

fn keep_recent(st: &SpecStats, entry: Value) {
    if let Ok(mut recent) = st.recent.lock() {
        if recent.len() >= RECENT {
            recent.pop_front();
        }
        recent.push_back(entry);
    }
}

static STATS: Mutex<Option<HashMap<String, &'static SpecStats>>> = Mutex::new(None);

/// A spec's counts (made on first use, never freed: specs are few).
pub fn stats(name: &str) -> &'static SpecStats {
    let mut g = STATS.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    if let Some(s) = map.get(name) {
        return s;
    }
    let s: &'static SpecStats = Box::leak(Box::default());
    map.insert(name.to_string(), s);
    s
}

/// What the dashboard shows for a spec.
pub fn stats_view(name: &str) -> Value {
    let s = stats(name);
    let recent: Vec<Value> = s
        .recent
        .lock()
        .map(|r| r.iter().rev().cloned().collect())
        .unwrap_or_default();
    json!({
        "passed": s.passed.load(Ordering::Relaxed),
        "refused": s.refused.load(Ordering::Relaxed),
        "reported": s.reported.load(Ordering::Relaxed),
        "responses": {
            "passed": s.resp_passed.load(Ordering::Relaxed),
            "refused": s.resp_refused.load(Ordering::Relaxed),
            "reported": s.resp_reported.load(Ordering::Relaxed),
        },
        "recent": recent,
    })
}

// ---------------------------------------------------------------------
// Import: routes from a spec.

/// How imported routes are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    /// One route for the whole API, at the paths' common prefix; the spec
    /// check tells its operations apart.
    #[default]
    Single,
    /// A route per path: exact for a fixed path, a prefix for a templated
    /// one, each taking only the path's methods.
    PerPath,
}

/// Options for `import`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImportOptions {
    /// The `[[openapi]]` name the routes check against; also the start of
    /// their names.
    pub spec: String,
    pub upstream: String,
    #[serde(default)]
    pub layout: Layout,
    #[serde(default)]
    pub project: String,
    /// Check requests against the spec, and how. `None`: routes only.
    #[serde(default)]
    pub validate: Option<Mode>,
    /// Check the upstream's answers too (only with `validate`).
    #[serde(default)]
    pub responses: Option<Mode>,
    /// Overrides the spec's base path.
    #[serde(default)]
    pub base_path: Option<String>,
    /// `auth` for the routes (default none).
    #[serde(default)]
    pub auth: Option<crate::config::AuthMode>,
}

/// Routes for a spec. The routes take the spec's base path in front of its
/// paths; with `validate`, each checks requests against `opts.spec`.
pub fn import(spec: &Spec, opts: &ImportOptions) -> Result<Vec<RouteConfig>, String> {
    if spec.ops.is_empty() {
        return Err("the spec has no operations".into());
    }
    let base = opts
        .base_path
        .clone()
        .unwrap_or_else(|| spec.base_path.clone())
        .trim_end_matches('/')
        .to_string();
    if !base.is_empty() && !base.starts_with('/') {
        return Err("base_path must start with '/'".into());
    }
    let mut out: Vec<(String, String, bool, Vec<String>)> = Vec::new();
    match opts.layout {
        Layout::Single => {
            let statics: Vec<Vec<&str>> = spec
                .ops
                .iter()
                .map(|o| {
                    o.segs
                        .iter()
                        .map_while(|s| match s {
                            Seg::Lit(l) => Some(l.as_str()),
                            Seg::Param { .. } => None,
                        })
                        .collect()
                })
                .collect();
            let mut common: Vec<&str> = statics[0].clone();
            for s in &statics[1..] {
                let n = common.iter().zip(s).take_while(|(a, b)| a == b).count();
                common.truncate(n);
            }
            // A fixed path fully in common (`/pets` and `/pets/{id}`)
            // stays in the prefix; an empty last segment does not.
            common.retain(|s| !s.is_empty());
            let prefix = format!("{base}/{}", common.join("/"));
            let prefix = if prefix.len() > 1 {
                prefix.trim_end_matches('/').to_string()
            } else {
                prefix
            };
            out.push((opts.spec.clone(), prefix, false, Vec::new()));
        }
        Layout::PerPath => {
            let mut templates: Vec<&Op> = Vec::new();
            for o in &spec.ops {
                if !templates.iter().any(|t| t.template == o.template) {
                    templates.push(o);
                }
            }
            templates.sort_by(|a, b| a.template.cmp(&b.template));
            for t in templates {
                let mut methods: Vec<String> = spec
                    .ops
                    .iter()
                    .filter(|o| o.template == t.template)
                    .map(|o| o.method.clone())
                    .collect();
                methods.sort_by_key(|m| method_rank(m));
                let fixed: Vec<&str> = t
                    .segs
                    .iter()
                    .map_while(|s| match s {
                        Seg::Lit(l) => Some(l.as_str()),
                        Seg::Param { .. } => None,
                    })
                    .collect();
                let exact = fixed.len() == t.segs.len();
                let prefix = format!("{base}/{}", fixed.join("/"));
                let prefix = if prefix.len() > 1 && !exact {
                    prefix.trim_end_matches('/').to_string()
                } else {
                    prefix
                };
                let label = if !t.operation_id.is_empty()
                    && spec.ops.iter().filter(|o| o.template == t.template).count() == 1
                {
                    t.operation_id.clone()
                } else {
                    t.segs
                        .iter()
                        .map(|s| match s {
                            Seg::Lit(l) => l.clone(),
                            Seg::Param { name, .. } => format!("by-{name}"),
                        })
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join("-")
                };
                let label = if label.is_empty() {
                    "root".to_string()
                } else {
                    label
                };
                // Templated paths sharing one fixed start (`/pets/{id}`
                // and `/pets/{id}/photos`) share one prefix route.
                if !exact && let Some(o) = out.iter_mut().find(|o| !o.2 && o.1 == prefix) {
                    for m in methods {
                        if !o.3.contains(&m) {
                            o.3.push(m);
                        }
                    }
                    o.3.sort_by_key(|m| method_rank(m));
                    continue;
                }
                out.push((format!("{}.{label}", opts.spec), prefix, exact, methods));
            }
        }
    }
    let mut names: Vec<String> = Vec::new();
    let mut routes = Vec::new();
    for (name, prefix, exact, methods) in out {
        let mut n: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    c
                } else {
                    '-'
                }
            })
            .take(60)
            .collect();
        if names.contains(&n) {
            let mut i = 2;
            while names.contains(&format!("{n}-{i}")) {
                i += 1;
            }
            n = format!("{n}-{i}");
        }
        names.push(n.clone());
        let mut r = json!({
            "name": n,
            "path_prefix": prefix,
            "upstream": opts.upstream,
            "methods": methods,
        });
        if exact {
            r["path_exact"] = json!(true);
        }
        if !opts.project.is_empty() {
            r["project"] = json!(opts.project);
        }
        if let Some(a) = opts.auth {
            r["auth"] = serde_json::to_value(a).unwrap_or(Value::Null);
        }
        if let Some(m) = opts.validate {
            r["openapi"] = json!({ "spec": opts.spec, "mode": m });
            if let Some(rm) = opts.responses {
                r["openapi"]["responses"] = json!(rm);
            }
        }
        routes.push(serde_json::from_value(r).map_err(|e| e.to_string())?);
    }
    Ok(routes)
}

// ---------------------------------------------------------------------
// Helpers.

fn method_rank(m: &str) -> usize {
    [
        "GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "TRACE",
    ]
    .iter()
    .position(|x| *x == m)
    .unwrap_or(99)
}

fn summarize(errs: Vec<String>) -> String {
    let n = errs.len();
    let mut s = errs.into_iter().take(5).collect::<Vec<_>>().join("; ");
    if n > 5 {
        s.push_str(&format!("; and {} more", n - 5));
    }
    s
}

fn strip_prefix_ic<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &s[prefix.len()..])
}

fn parse_template(t: &str) -> Result<Vec<Seg>, String> {
    t[1..]
        .split('/')
        .map(|s| match s.find('{') {
            None => Ok(Seg::Lit(s.to_string())),
            Some(i) => {
                let j = s[i..]
                    .find('}')
                    .map(|j| i + j)
                    .ok_or_else(|| format!("path '{t}' has an unclosed '{{'"))?;
                let name = s[i + 1..j].to_string();
                if name.is_empty() || s[j + 1..].contains('{') {
                    return Err(format!(
                        "path '{t}': one parameter per segment, with a name"
                    ));
                }
                Ok(Seg::Param {
                    name,
                    before: s[..i].to_string(),
                    after: s[j + 1..].to_string(),
                })
            }
        })
        .collect()
}

fn match_segs(segs: &[Seg], parts: &[&str]) -> Option<Vec<(String, String)>> {
    if segs.len() != parts.len() {
        // `/pets/` is `/pets`.
        if parts.len() == segs.len() + 1 && parts.last() == Some(&"") {
            return match_segs(segs, &parts[..segs.len()]);
        }
        return None;
    }
    let mut vars = Vec::new();
    for (s, p) in segs.iter().zip(parts) {
        match s {
            Seg::Lit(l) => {
                if !l.eq_ignore_ascii_case(p) && percent_decode(p) != *l {
                    return None;
                }
            }
            Seg::Param {
                name,
                before,
                after,
            } => {
                let inner = p
                    .strip_prefix(before.as_str())?
                    .strip_suffix(after.as_str())?;
                if inner.is_empty() {
                    return None;
                }
                vars.push((name.clone(), percent_decode(inner)));
            }
        }
    }
    Some(vars)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

fn parse_query(q: &str) -> Vec<(String, String)> {
    q.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (
                percent_decode(&k.replace('+', " ")),
                percent_decode(&v.replace('+', " ")),
            )
        })
        .collect()
}

fn parse_cookies(h: &str) -> Vec<(String, String)> {
    h.split(';')
        .filter_map(|c| {
            let (k, v) = c.split_once('=')?;
            Some((k.trim().to_string(), v.trim().trim_matches('"').to_string()))
        })
        .collect()
}

fn param(doc: &Value, p: &Value) -> Result<Param, String> {
    let p = deref(doc, p);
    let name = p["name"]
        .as_str()
        .ok_or("a parameter has no name")?
        .to_string();
    let at = match p["in"].as_str() {
        Some("path") => In::Path,
        Some("query") => In::Query,
        Some("header") => In::Header,
        Some("cookie") => In::Cookie,
        other => return Err(format!("parameter '{name}' has an unknown 'in': {other:?}")),
    };
    let style = p["style"].as_str().unwrap_or(match at {
        In::Query | In::Cookie => "form",
        _ => "simple",
    });
    Ok(Param {
        required: at == In::Path || p["required"].as_bool().unwrap_or(false),
        schema: p.get("schema").cloned().unwrap_or(Value::Null),
        explode: p["explode"].as_bool().unwrap_or(style == "form"),
        deep_object: style == "deepObject",
        name,
        at,
    })
}

/// Follows a `$ref` at the top of `v` (used for path items, operations,
/// parameters and request bodies).
fn deref<'a>(doc: &'a Value, mut v: &'a Value) -> &'a Value {
    for _ in 0..32 {
        match v.get("$ref").and_then(Value::as_str) {
            Some(r) => match resolve_pointer(doc, r) {
                Some(t) => v = t,
                None => return v,
            },
            None => break,
        }
    }
    v
}

fn resolve_pointer<'a>(doc: &'a Value, r: &str) -> Option<&'a Value> {
    let p = r.strip_prefix('#')?;
    if p.is_empty() {
        return Some(doc);
    }
    doc.pointer(&percent_decode(p))
}

fn collect_refs(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                if k == "$ref"
                    && let Some(s) = x.as_str()
                {
                    if !out.iter().any(|o| o == s) {
                        out.push(s.to_string());
                    }
                } else {
                    collect_refs(x, out);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_refs(x, out)),
        _ => {}
    }
}

fn collect_patterns(v: &Value, f: &mut dyn FnMut(&str)) {
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                match (k.as_str(), x) {
                    ("pattern", Value::String(p)) => f(p),
                    ("patternProperties", Value::Object(pp)) => {
                        for (p, sch) in pp {
                            f(p);
                            collect_patterns(sch, f);
                        }
                    }
                    // Examples are data, not schemas.
                    ("example" | "examples", _) => {}
                    _ => collect_patterns(x, f),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_patterns(x, f)),
        _ => {}
    }
}

fn server_path(doc: &Value) -> String {
    let Some(url) = doc["servers"][0]["url"].as_str() else {
        return String::new();
    };
    // `https://api.example.com/v1`, `/v1` or `{scheme}://host/v1`.
    let rest = match url.find("://") {
        Some(i) => &url[i + 3..],
        None if url.starts_with('/') => return clean_base(url),
        None => return String::new(),
    };
    match rest.find('/') {
        Some(i) => clean_base(&rest[i..]),
        None => String::new(),
    }
}

fn clean_base(p: &str) -> String {
    // A templated server path (`/{version}`) cannot be a fixed prefix.
    if p.contains('{') {
        return String::new();
    }
    let p = p.split(['?', '#']).next().unwrap_or("");
    p.trim_end_matches('/').to_string()
}

fn media_match<'a>(content: &'a [(String, Value)], ct: &str) -> Option<&'a (String, Value)> {
    content
        .iter()
        .find(|(t, _)| t == ct)
        .or_else(|| {
            let major = ct.split('/').next().unwrap_or("");
            content
                .iter()
                .find(|(t, _)| t.strip_suffix("/*").is_some_and(|m| m == major))
        })
        .or_else(|| content.iter().find(|(t, _)| t == "*/*"))
}

fn is_json(ct: &str) -> bool {
    ct == "application/json" || ct.ends_with("+json")
}

fn types(schema: &Value) -> Vec<&str> {
    match schema.get("type") {
        Some(Value::String(t)) => vec![t.as_str()],
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    }
}

fn is_type(schema: &Value, t: &str) -> bool {
    types(schema).contains(&t)
}

fn type_fits(t: &str, v: &Value) -> bool {
    match t {
        "string" => v.is_string(),
        "integer" => {
            v.as_i64().is_some()
                || v.as_u64().is_some()
                || v.as_f64()
                    .is_some_and(|f| f.fract() == 0.0 && f.is_finite())
        }
        "number" => v.is_number(),
        "boolean" => v.is_boolean(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        "null" => v.is_null(),
        _ => true,
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(n) if n.is_f64() => "a number",
        Value::Number(_) => "an integer",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn article(t: &str) -> &str {
    match t {
        "string" => "a string",
        "integer" => "an integer",
        "number" => "a number",
        "boolean" => "true or false",
        "array" => "an array",
        "object" => "an object",
        "null" => "null",
        other => other,
    }
}

/// JSON equality with `1` and `1.0` the same.
fn json_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| json_eq(a, b))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| json_eq(v, w)))
        }
        _ => a == b,
    }
}

fn format_fits(f: &str, s: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let date = |s: &str| {
        let p: Vec<&str> = s.split('-').collect();
        p.len() == 3
            && p[0].len() == 4
            && p[1].len() == 2
            && p[2].len() == 2
            && p.iter().all(|x| digits(x))
            && (1..=12).contains(&p[1].parse::<u32>().unwrap_or(0))
            && (1..=31).contains(&p[2].parse::<u32>().unwrap_or(0))
    };
    let time = |s: &str| {
        // hh:mm:ss[.frac](Z|±hh:mm)
        let (clock, zone) = match s.find(['Z', 'z', '+']).or_else(|| s.rfind('-')) {
            Some(i) => (&s[..i], &s[i..]),
            None => return false,
        };
        let clock = clock.split('.').next().unwrap_or("");
        let c: Vec<&str> = clock.split(':').collect();
        let zone_ok = zone.eq_ignore_ascii_case("z") || {
            let z = &zone[1..];
            let zp: Vec<&str> = z.split(':').collect();
            zp.len() == 2 && zp.iter().all(|x| x.len() == 2 && digits(x))
        };
        c.len() == 3
            && c.iter().all(|x| x.len() == 2 && digits(x))
            && c[0].parse::<u32>().unwrap_or(99) < 24
            && c[1].parse::<u32>().unwrap_or(99) < 60
            && c[2].parse::<u32>().unwrap_or(99) <= 60
            && zone_ok
    };
    match f {
        "date" => date(s),
        "time" => time(s),
        "date-time" => s
            .split_once(['T', 't', ' '])
            .is_some_and(|(d, t)| date(d) && time(t)),
        "uuid" => {
            let p: Vec<&str> = s.split('-').collect();
            p.len() == 5
                && [8, 4, 4, 4, 12].iter().zip(&p).all(|(n, x)| x.len() == *n)
                && p.iter().all(|x| x.bytes().all(|b| b.is_ascii_hexdigit()))
        }
        "email" => s.split_once('@').is_some_and(|(l, d)| {
            !l.is_empty()
                && d.contains('.')
                && !d.starts_with('.')
                && !d.ends_with('.')
                && !s.contains(char::is_whitespace)
                && !d.contains('@')
        }),
        "ipv4" => s.parse::<std::net::Ipv4Addr>().is_ok(),
        "ipv6" => s.parse::<std::net::Ipv6Addr>().is_ok(),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PETS: &str = r##"
openapi: 3.0.3
info: { title: Pets, version: "1.2" }
servers:
  - url: https://api.example.com/v1
paths:
  /pets:
    get:
      operationId: listPets
      parameters:
        - name: limit
          in: query
          schema: { type: integer, minimum: 1, maximum: 100 }
        - name: tags
          in: query
          schema: { type: array, items: { type: string } }
    post:
      operationId: createPet
      requestBody:
        required: true
        content:
          application/json:
            schema: { $ref: '#/components/schemas/NewPet' }
  /pets/{petId}:
    parameters:
      - name: petId
        in: path
        required: true
        schema: { type: integer, format: int64 }
    get:
      operationId: showPet
      parameters:
        - name: x-trace
          in: header
          required: true
          schema: { type: string, pattern: '^[a-f0-9]{8}$' }
    delete: {}
  /pets/mine:
    get: {}
components:
  schemas:
    NewPet:
      type: object
      additionalProperties: false
      required: [name, id]
      properties:
        id: { type: integer, readOnly: true }
        name: { type: string, minLength: 1 }
        tag: { type: string, nullable: true }
        kind: { type: string, enum: [cat, dog] }
        born: { type: string, format: date }
        owner: { $ref: '#/components/schemas/Owner' }
    Owner:
      oneOf:
        - { type: object, required: [email], properties: { email: { type: string, format: email } } }
        - { type: string, format: uuid }
"##;

    fn spec() -> Spec {
        let c = SpecConfig {
            name: "pets".into(),
            file: String::new(),
            inline: PETS.into(),
            base_path: None,
            max_body_bytes: default_max_body(),
            reject_unknown_query: false,
        };
        Spec::load(&c).unwrap()
    }

    fn head<'a>(
        method: &'a str,
        path: &'a str,
        query: Option<&'a str>,
        hs: &'a dyn Fn(&str) -> Option<&'a str>,
        has_body: bool,
    ) -> Head<'a> {
        Head {
            method,
            path,
            query,
            headers: hs,
            has_body,
        }
    }

    fn none(_: &str) -> Option<&'static str> {
        None
    }

    #[test]
    fn loads_yaml_and_base_path() {
        let s = spec();
        assert_eq!(s.base_path, "/v1");
        assert_eq!(s.title, "Pets");
        assert_eq!(s.operations().len(), 5);
    }

    #[test]
    fn paths_methods_and_params() {
        let s = spec();
        assert!(
            s.check_head(&head(
                "GET",
                "/v1/pets",
                Some("limit=5&tags=a&tags=b"),
                &none,
                false
            ))
            .is_ok()
        );
        let e = s
            .check_head(&head("GET", "/v1/pets", Some("limit=500"), &none, false))
            .unwrap_err();
        assert_eq!(e.status, 400);
        assert!(e.message.contains("limit"), "{}", e.message);
        let e = s
            .check_head(&head("GET", "/v1/pets", Some("limit=abc"), &none, false))
            .unwrap_err();
        assert!(e.message.contains("must be an integer"), "{}", e.message);
        let e = s
            .check_head(&head("GET", "/v1/cats", None, &none, false))
            .unwrap_err();
        assert_eq!(e.status, 404);
        let e = s
            .check_head(&head("GET", "/pets", None, &none, false))
            .unwrap_err();
        assert_eq!(e.status, 404);
        let e = s
            .check_head(&head("PUT", "/v1/pets", None, &none, false))
            .unwrap_err();
        assert_eq!((e.status, e.allow.as_deref()), (405, Some("GET, POST")));
        // A fixed path wins over the template.
        assert!(
            s.check_head(&head("GET", "/v1/pets/mine", None, &none, false))
                .is_ok()
        );
        let e = s
            .check_head(&head(
                "GET",
                "/v1/pets/abc",
                None,
                &|_| Some("deadbeef"),
                false,
            ))
            .unwrap_err();
        assert!(e.message.contains("petId"), "{}", e.message);
        let e = s
            .check_head(&head("GET", "/v1/pets/7", None, &none, false))
            .unwrap_err();
        assert!(
            e.message.contains("header 'x-trace' is required"),
            "{}",
            e.message
        );
        let e = s
            .check_head(&head(
                "GET",
                "/v1/pets/7",
                None,
                &|_| Some("nothex!!"),
                false,
            ))
            .unwrap_err();
        assert!(e.message.contains("must match"), "{}", e.message);
        assert!(
            s.check_head(&head(
                "GET",
                "/v1/pets/7",
                None,
                &|_| Some("deadbeef"),
                false
            ))
            .is_ok()
        );
        assert!(
            s.check_head(&head("DELETE", "/v1/pets/7/", None, &none, false))
                .is_ok()
        );
        assert!(
            s.check_head(&head("HEAD", "/v1/pets", None, &none, false))
                .is_ok()
        );
    }

    #[test]
    fn bodies() {
        let s = spec();
        let json_ct = |n: &str| (n == "content-type").then_some("application/json; charset=utf-8");
        let e = s
            .check_head(&head("POST", "/v1/pets", None, &none, false))
            .unwrap_err();
        assert!(e.message.contains("body is required"));
        let e = s
            .check_head(&head(
                "POST",
                "/v1/pets",
                None,
                &|n| (n == "content-type").then_some("text/plain"),
                true,
            ))
            .unwrap_err();
        assert_eq!(e.status, 415);
        let c = s
            .check_head(&head("POST", "/v1/pets", None, &json_ct, true))
            .unwrap()
            .unwrap();
        let ok = |b: &str| s.check_body(&c, Some("application/json"), b.as_bytes());
        assert!(ok(r#"{"name":"Rex","kind":"dog","tag":null,"born":"2020-02-29"}"#).is_ok());
        assert!(ok(r#"{"name":"Rex","owner":{"email":"a@b.co"}}"#).is_ok());
        assert!(ok(r#"{"name":"Rex","owner":"123e4567-e89b-12d3-a456-426614174000"}"#).is_ok());
        let e = ok(r#"{"name":"","kind":"bird","extra":1}"#).unwrap_err();
        assert!(e.message.contains("body.name"), "{}", e.message);
        assert!(
            e.message.contains("body.kind: must be one of"),
            "{}",
            e.message
        );
        assert!(
            e.message.contains("'extra' is not allowed"),
            "{}",
            e.message
        );
        let e = ok(r#"{"kind":"cat"}"#).unwrap_err();
        assert!(e.message.contains("'name' is required"), "{}", e.message);
        assert!(
            !e.message.contains("'id'"),
            "read-only id is not required: {}",
            e.message
        );
        let e = ok(r#"{"name":"x","owner":42}"#).unwrap_err();
        assert!(e.message.contains("body.owner"), "{}", e.message);
        let e = ok("{not json").unwrap_err();
        assert!(e.message.contains("not valid JSON"));
        let e = ok(r#"{"name":"x","born":"2020-13-01"}"#).unwrap_err();
        assert!(e.message.contains("valid date"), "{}", e.message);
    }

    #[test]
    fn report_mode_passes_and_counts() {
        let spec = std::sync::Arc::new(
            Spec::compile(
                &SpecConfig {
                    name: "report-test".into(),
                    file: String::new(),
                    inline: "x".into(),
                    base_path: None,
                    max_body_bytes: 10,
                    reject_unknown_query: true,
                },
                parse_text(PETS).unwrap(),
            )
            .unwrap(),
        );
        let v = Validator {
            spec: spec.clone(),
            mode: Mode::Report,
            skip_body: false,
            responses: None,
            route: "r".into(),
        };
        assert!(matches!(
            v.head(&head("GET", "/v1/nope", None, &none, false), None),
            Verdict::Pass
        ));
        assert!(matches!(
            v.head(&head("GET", "/v1/pets", Some("x=1"), &none, false), None),
            Verdict::Pass
        ));
        let e = Validator {
            mode: Mode::Enforce,
            ..v.clone()
        };
        match e.head(&head("GET", "/v1/pets", Some("x=1"), &none, false), None) {
            Verdict::Refuse(v) => assert!(v.message.contains("'x' is not part")),
            other => panic!("{other:?}"),
        }
        let ct = |n: &str| (n == "content-type").then_some("application/json");
        assert!(matches!(
            e.head(&head("POST", "/v1/pets", None, &ct, true), Some(11)),
            Verdict::Refuse(Violation { status: 413, .. })
        ));
        let st = stats_view("report-test");
        assert_eq!(st["reported"], 2);
        assert_eq!(st["refused"], 2);
    }

    #[test]
    fn refuses_what_it_cannot_check() {
        let c = |t: &str| {
            Spec::load(&SpecConfig {
                name: "x".into(),
                file: String::new(),
                inline: t.into(),
                base_path: None,
                max_body_bytes: 1,
                reject_unknown_query: false,
            })
        };
        assert!(
            c(r#"{"swagger":"2.0","paths":{}}"#)
                .unwrap_err()
                .contains("Swagger 2.0")
        );
        assert!(c(r#"{"openapi":"3.0.0","paths":{"/a":{"get":{"parameters":[{"$ref":"other.yaml#/p"}]}}}}"#)
            .unwrap_err()
            .contains("bundle"));
        assert!(
            c(r##"{"openapi":"3.1.0","paths":{"/a":{"$ref":"#/nope"}}}"##)
                .unwrap_err()
                .contains("points at nothing")
        );
    }

    #[test]
    fn openapi_31_types() {
        let s = Spec::load(&SpecConfig {
            name: "t".into(),
            file: String::new(),
            inline: r#"{"openapi":"3.1.0","info":{"title":"t","version":"1"},"paths":{"/a":{"post":{"requestBody":{"content":{"application/json":{"schema":{"type":"object","properties":{"n":{"type":["integer","null"],"exclusiveMinimum":0}},"prefixItems":[]}}}}}}}}"#.into(),
            base_path: None,
            max_body_bytes: 100,
            reject_unknown_query: false,
        })
        .unwrap();
        let ct = |n: &str| (n == "content-type").then_some("application/json");
        let c = s
            .check_head(&head("POST", "/a", None, &ct, true))
            .unwrap()
            .unwrap();
        assert!(
            s.check_body(&c, Some("application/json"), br#"{"n":null}"#)
                .is_ok()
        );
        assert!(
            s.check_body(&c, Some("application/json"), br#"{"n":3}"#)
                .is_ok()
        );
        assert!(
            s.check_body(&c, Some("application/json"), br#"{"n":0}"#)
                .is_err()
        );
        assert!(
            s.check_body(&c, Some("application/json"), br#"{"n":1.5}"#)
                .is_err()
        );
        assert!(s.check_body(&c, Some("application/json"), b"").is_ok());
    }

    #[test]
    fn imports_routes() {
        let s = spec();
        let opts = ImportOptions {
            spec: "pets".into(),
            upstream: "pets".into(),
            validate: Some(Mode::Enforce),
            ..Default::default()
        };
        let one = import(&s, &opts).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].path_prefix, "/v1/pets");
        assert_eq!(one[0].openapi.as_ref().unwrap().spec, "pets");
        let per = import(
            &s,
            &ImportOptions {
                layout: Layout::PerPath,
                project: String::new(),
                ..opts
            },
        )
        .unwrap();
        let got: Vec<(String, String, bool, Vec<String>)> = per
            .iter()
            .map(|r| {
                (
                    r.name.clone(),
                    r.path_prefix.clone(),
                    r.path_exact,
                    r.methods.clone(),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                (
                    "pets.pets".into(),
                    "/v1/pets".into(),
                    true,
                    vec!["GET".into(), "POST".into()]
                ),
                (
                    "pets.pets-mine".into(),
                    "/v1/pets/mine".into(),
                    true,
                    vec!["GET".into()]
                ),
                (
                    "pets.pets-by-petId".into(),
                    "/v1/pets".into(),
                    false,
                    vec!["GET".into(), "DELETE".into()]
                ),
            ]
        );
    }

    #[test]
    fn server_paths() {
        let p = |u: &str| server_path(&json!({"servers":[{"url":u}]}));
        assert_eq!(p("https://x.com/v1/"), "/v1");
        assert_eq!(p("/api"), "/api");
        assert_eq!(p("https://x.com"), "");
        assert_eq!(p("https://x.com/{v}"), "");
        assert_eq!(p("http://localhost:8080/a/b?x"), "/a/b");
    }

    const ANSWERS: &str = r##"
openapi: 3.1.0
info: { title: Users, version: "1" }
paths:
  /users/{id}:
    get:
      responses:
        "200":
          headers:
            X-Rate: { required: true, schema: { type: integer } }
            Content-Type: { required: true }
          content:
            application/json:
              schema:
                type: object
                required: [id, password]
                properties:
                  id: { type: integer }
                  password: { type: string, writeOnly: true }
        4xx:
          content:
            application/problem+json: { schema: { type: object, required: [title] } }
        x-internal: {}
  /health:
    get: {}
"##;

    fn answers() -> Spec {
        let c = SpecConfig {
            name: "users".into(),
            file: String::new(),
            inline: ANSWERS.into(),
            base_path: None,
            max_body_bytes: default_max_body(),
            reject_unknown_query: false,
        };
        Spec::load(&c).unwrap()
    }

    fn answer(
        s: &Spec,
        path: &str,
        status: u16,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<(), Violation> {
        let (op, _) = s.find("GET", path).unwrap();
        let h = |n: &str| {
            headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(n))
                .map(|(_, v)| *v)
        };
        match s.check_response_head(op, status, &h, body.is_some())? {
            Some(c) => s.check_response_body(&c, h("content-type"), body.unwrap().as_bytes()),
            None => Ok(()),
        }
    }

    #[test]
    fn answers_are_checked() {
        let s = answers();
        let ok = [("content-type", "application/json"), ("x-rate", "5")];
        // A write-only property is never sent back, required or not.
        assert_eq!(
            answer(&s, "/users/1", 200, &ok, Some(r#"{"id":1}"#)),
            Ok(())
        );
        let e = answer(&s, "/users/1", 200, &ok, Some(r#"{"id":"x"}"#)).unwrap_err();
        assert_eq!((e.status, e.error), (502, "response_not_in_spec"));
        assert!(
            e.message.contains("body.id: must be an integer"),
            "{}",
            e.message
        );
        let e = answer(&s, "/users/1", 200, &ok, Some("nope")).unwrap_err();
        assert!(e.message.contains("not valid JSON"), "{}", e.message);
        let e = answer(&s, "/users/1", 200, &ok[..1], Some("{}")).unwrap_err();
        assert!(
            e.message.contains("header 'x-rate' is required"),
            "{}",
            e.message
        );
        let bad_rate = [("content-type", "application/json"), ("x-rate", "lots")];
        let e = answer(&s, "/users/1", 200, &bad_rate, Some("{}")).unwrap_err();
        assert!(e.message.contains("header 'x-rate'"), "{}", e.message);
        let e = answer(
            &s,
            "/users/1",
            200,
            &[("x-rate", "1"), ("content-type", "text/html")],
            Some("<p>"),
        )
        .unwrap_err();
        assert!(
            e.message.contains("text/html is not one the spec lists"),
            "{}",
            e.message
        );
        // 4xx is a range; x-internal is not an answer at all.
        let problem = [("content-type", "application/problem+json")];
        assert_eq!(
            answer(&s, "/users/1", 404, &problem, Some(r#"{"title":"no"}"#)),
            Ok(())
        );
        assert!(answer(&s, "/users/1", 409, &problem, Some("{}")).is_err());
        let e = answer(&s, "/users/1", 500, &problem, Some("{}")).unwrap_err();
        assert!(
            e.message.contains(
                "status 500 is not an answer of GET /users/{id} (the spec lists 200, 4XX)"
            ),
            "{}",
            e.message
        );
        // No body to check; a compressed body is not read.
        assert_eq!(answer(&s, "/users/1", 200, &ok, None), Ok(()));
        let gz = [
            ("content-type", "application/json"),
            ("x-rate", "5"),
            ("content-encoding", "gzip"),
        ];
        assert_eq!(
            answer(&s, "/users/1", 200, &gz, Some("\u{1f}\u{8b}")),
            Ok(())
        );
        // An operation that lists no answers takes any.
        assert_eq!(answer(&s, "/health", 503, &[], Some("down")), Ok(()));
        let ops = s.operations();
        assert_eq!(
            ops.iter()
                .find(|o| o.path == "/users/{id}")
                .unwrap()
                .responses,
            ["200", "4XX"]
        );
    }

    #[test]
    fn answer_taps_count_and_keep_misfits() {
        let spec = std::sync::Arc::new(answers());
        let v = Validator {
            spec: std::sync::Arc::clone(&spec),
            mode: Mode::Report,
            skip_body: false,
            responses: Some(Mode::Enforce),
            route: "users".into(),
        };
        let st = stats("users");
        let before = st.resp_reported.load(Ordering::Relaxed);
        assert!(v.response_check("GET", "/nowhere").is_none());
        let off = Validator {
            responses: None,
            ..v.clone()
        };
        assert!(off.response_check("GET", "/users/1").is_none());
        let h = |n: &str| match n {
            "content-type" => Some("application/json"),
            "x-rate" => Some("1"),
            _ => None,
        };
        let RespVerdict::Body(mut t) = v
            .response_check("GET", "/users/1")
            .unwrap()
            .head(200, &h, true, None)
        else {
            panic!("the body is to be checked");
        };
        t.feed(br#"{"id":"#);
        t.feed(br#""one"}"#);
        t.finish(true);
        assert_eq!(st.resp_reported.load(Ordering::Relaxed), before + 1);
        // A status the spec lacks is refused in enforce mode.
        let RespVerdict::Refuse(x) =
            v.response_check("GET", "/users/1")
                .unwrap()
                .head(302, &h, false, Some(0))
        else {
            panic!("302 is not listed");
        };
        assert!(x.message.contains("302"));
        assert!(st.resp_refused.load(Ordering::Relaxed) >= 1);
        let recent = stats_view("users")["recent"].clone();
        assert_eq!(recent[0]["kind"], "response");
        assert_eq!(recent[0]["refused"], true);
        // A body past max_body_bytes is not kept: only its head is checked.
        let RespVerdict::Pass =
            v.response_check("GET", "/users/1")
                .unwrap()
                .head(200, &h, true, Some(u64::MAX))
        else {
            panic!("too large to check");
        };
    }
}
