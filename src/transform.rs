// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Query-string and JSON body transforms on a route, like Kong's
//! request-transformer and response-transformer: parameters and JSON
//! fields set, added, removed or renamed on the way to the upstream, and
//! JSON fields on the way back.
//!
//! ```toml
//! [[route]]
//! name = "orders"
//! path_prefix = "/api/orders"
//! upstream = "orders"
//!
//! [route.request_transform]
//! max_bytes = 1048576                 # default 1 MiB, at most max_body_bytes
//! query = { set = { "source" = "gateway" }, remove = ["debug"], rename = { "q" = "search" } }
//! json = { set = { "meta.caller" = "$consumer" }, remove = ["card.cvv", "items[0].secret"] }
//!
//! [route.response_transform]
//! json = { remove = ["internal"], rename = { "id" = "order_id" }, add = { "api_version" = 2 } }
//! ```
//!
//! Both engines ask this module; it only decides and rewrites bytes. Rules
//! apply in the order remove, rename, set, add. A JSON body is transformed
//! only when its `content-type` is `application/json` or `*/*+json`; any
//! other body passes as it is. Bodies are held whole to be transformed, up
//! to `max_bytes`: a larger request body gets 413, a larger answer passes
//! unchanged. A request body that is not JSON gets 400; an answer that is
//! not JSON passes unchanged. Only uncompressed answers are transformed.
//!
//! The JSON model here keeps a body's key order and its numbers exactly as
//! written, so what the upstream or client gets differs from what was sent
//! only where a rule said so (and in whitespace: the output is compact).

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::config::RouteConfig;

/// The cap on a body held for a transform when `max_bytes` isn't set.
pub const DEFAULT_MAX_BYTES: u64 = 1024 * 1024;

/// How deep a JSON body may nest; deeper is refused as not valid.
const MAX_DEPTH: usize = 128;

/// Query parameter changes.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QueryRules {
    /// Parameters to set, replacing any of that name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub set: BTreeMap<String, String>,
    /// Parameters to append, even when one of that name is there.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub add: BTreeMap<String, String>,
    /// Parameters to remove, every one of each name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove: Vec<String>,
    /// Parameters to rename, old name to new; values are kept.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rename: BTreeMap<String, String>,
}

impl QueryRules {
    fn is_empty(&self) -> bool {
        self.set.is_empty()
            && self.add.is_empty()
            && self.remove.is_empty()
            && self.rename.is_empty()
    }
}

/// JSON body changes. Keys are paths: `a.b.c`, `items[0].id`, and
/// `["a.b"]` for a key that holds a dot.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct JsonRules {
    /// Fields to set, replacing what is there; missing objects on the way
    /// are made.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub set: BTreeMap<String, serde_json::Value>,
    /// Fields to set only when absent.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub add: BTreeMap<String, serde_json::Value>,
    /// Fields to remove.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove: Vec<String>,
    /// Fields to move, old path to new; a value at the new path is replaced.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rename: BTreeMap<String, String>,
}

impl JsonRules {
    fn is_empty(&self) -> bool {
        self.set.is_empty()
            && self.add.is_empty()
            && self.remove.is_empty()
            && self.rename.is_empty()
    }
}

/// `[route.request_transform]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RequestTransform {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<QueryRules>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json: Option<JsonRules>,
    /// The largest body held to transform; past it, 413. Default 1 MiB,
    /// or the route's `max_body_bytes` when that is smaller.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

/// `[route.response_transform]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ResponseTransform {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json: Option<JsonRules>,
    /// The largest answer held to transform; a larger one passes as it
    /// is. Default 1 MiB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

// ---------------------------------------------------------------------------
// Paths

/// One step of a path: an object key or an array index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seg {
    Key(String),
    Index(usize),
}

/// Parses `a.b[0]["c.d"]` into its steps.
pub fn parse_path(s: &str) -> Result<Vec<Seg>, String> {
    let bad = |why: &str| Err(format!("path '{s}' {why}"));
    if s.is_empty() {
        return bad("is empty");
    }
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    // A plain key may start here: at the start, or after a dot.
    let mut want_key = true;
    while i < b.len() {
        match b[i] {
            b'[' => {
                i += 1;
                if i < b.len() && b[i] == b'"' {
                    i += 1;
                    let mut key = String::new();
                    loop {
                        let Some(&c) = b.get(i) else {
                            return bad("has an unclosed quote");
                        };
                        match c {
                            b'"' => break,
                            b'\\' => {
                                match b.get(i + 1) {
                                    Some(b'"') => key.push('"'),
                                    Some(b'\\') => key.push('\\'),
                                    _ => return bad("has an escape other than \\\" or \\\\"),
                                }
                                i += 2;
                            }
                            _ => {
                                // Copy one whole UTF-8 character.
                                let ch = s[i..].chars().next().expect("in bounds");
                                key.push(ch);
                                i += ch.len_utf8();
                            }
                        }
                    }
                    i += 1;
                    if b.get(i) != Some(&b']') {
                        return bad("needs ] after a quoted key");
                    }
                    if key.is_empty() {
                        return bad("has an empty key");
                    }
                    out.push(Seg::Key(key));
                } else {
                    let start = i;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                    if i == start || b.get(i) != Some(&b']') {
                        return bad("needs a number or a quoted key in [ ]");
                    }
                    let n: usize = s[start..i]
                        .parse()
                        .map_err(|_| format!("path '{s}' has an index too large"))?;
                    out.push(Seg::Index(n));
                }
                i += 1;
                want_key = false;
                // After ] comes the end, a dot or another [.
                match b.get(i) {
                    None | Some(b'[') => {}
                    Some(b'.') => {
                        i += 1;
                        if i == b.len() {
                            return bad("ends with a dot");
                        }
                        want_key = true;
                    }
                    Some(_) => return bad("needs a dot or [ after ]"),
                }
            }
            b'.' => return bad("has an empty key"),
            b']' => return bad("has a ] without ["),
            _ if want_key => {
                let start = i;
                while i < b.len() && !matches!(b[i], b'.' | b'[' | b']') {
                    i += 1;
                }
                out.push(Seg::Key(s[start..i].to_string()));
                want_key = false;
                match b.get(i) {
                    None | Some(b'[') => {}
                    Some(b'.') => {
                        i += 1;
                        if i == b.len() {
                            return bad("ends with a dot");
                        }
                        want_key = true;
                    }
                    Some(_) => return bad("has a ] without ["),
                }
            }
            _ => return bad("is not valid"),
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// JSON, keeping key order and numbers as written

/// A JSON value. Objects keep their keys in order; numbers keep their text.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
    /// Memory the parsed value may take, reserved from the gateway-wide
    /// body budget as it grows; `None` for config values and tests.
    budget: Option<Budget>,
}

/// Room held in the gateway-wide body budget (shared with `sign_body`,
/// idempotency and OpenAPI bodies) for a body being transformed: the parsed
/// value is many times the size of its text (a node is 32 bytes, for as
/// little as 2 bytes of `[0,0,...]`: up to about 48 times while arrays
/// grow), so it is charged as it is built.
#[derive(Default)]
pub struct Budget {
    permits: Vec<crate::signing::BodyPermit>,
    used: usize,
    held: usize,
    /// The budget ran out: the body is not transformed.
    pub busy: bool,
}

/// How much room is taken from the budget at a time.
const BUDGET_STEP: usize = 256 * 1024;

impl Budget {
    /// Charges `n` bytes; `false` when the budget has no more room.
    pub fn charge(&mut self, n: usize) -> bool {
        self.used = self.used.saturating_add(n);
        while self.used > self.held {
            let step = BUDGET_STEP.max(self.used - self.held);
            match crate::signing::reserve_body(step) {
                Some(p) => {
                    self.permits.push(p);
                    self.held += step;
                }
                None => {
                    self.busy = true;
                    return false;
                }
            }
        }
        true
    }
}

/// Why a body was not transformed.
#[derive(Debug, PartialEq, Eq)]
pub enum BodyError {
    /// Not valid JSON (or a key repeated in one object); the reason.
    Invalid(String),
    /// The gateway-wide body budget is full.
    Busy,
}

impl Json {
    /// Parses a whole JSON text (RFC 8259); a leading BOM is skipped. A
    /// key repeated in one object is refused: readers disagree about which
    /// copy counts, so a rule could change one while the upstream reads
    /// the other.
    pub fn parse(bytes: &[u8]) -> Result<Json, String> {
        Json::parse_in(bytes, None)
            .map(|(v, _)| v)
            .map_err(|e| match e {
                BodyError::Invalid(m) => m,
                BodyError::Busy => "busy".into(),
            })
    }

    /// As `parse`, charging the value's memory to `budget`, which is
    /// handed back to hold until the value is dropped.
    pub fn parse_in(
        bytes: &[u8],
        budget: Option<Budget>,
    ) -> Result<(Json, Option<Budget>), BodyError> {
        let b = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let mut p = Parser { b, i: 0, budget };
        let done = (|| {
            // The rewritten text, about the size of this one.
            p.charge(b.len())?;
            p.ws();
            let v = p.value(0)?;
            p.ws();
            if p.i != b.len() {
                return Err(p.err("unexpected text after the value"));
            }
            Ok(v)
        })();
        match done {
            Ok(v) => Ok((v, p.budget)),
            Err(_) if p.budget.as_ref().is_some_and(|b| b.busy) => Err(BodyError::Busy),
            Err(m) => Err(BodyError::Invalid(m)),
        }
    }

    /// The compact JSON text.
    pub fn to_vec(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Json::Null => out.extend_from_slice(b"null"),
            Json::Bool(true) => out.extend_from_slice(b"true"),
            Json::Bool(false) => out.extend_from_slice(b"false"),
            Json::Num(n) => out.extend_from_slice(n.as_bytes()),
            Json::Str(s) => write_str(s, out),
            Json::Arr(a) => {
                out.push(b'[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    v.write(out);
                }
                out.push(b']');
            }
            Json::Obj(m) => {
                out.push(b'{');
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    write_str(k, out);
                    out.push(b':');
                    v.write(out);
                }
                out.push(b'}');
            }
        }
    }

    /// A config value (from TOML or the admin API's JSON) as a `Json`.
    fn from_value(v: &serde_json::Value) -> Json {
        match v {
            serde_json::Value::Null => Json::Null,
            serde_json::Value::Bool(b) => Json::Bool(*b),
            serde_json::Value::Number(n) => Json::Num(n.to_string()),
            serde_json::Value::String(s) => Json::Str(s.clone()),
            serde_json::Value::Array(a) => Json::Arr(a.iter().map(Json::from_value).collect()),
            serde_json::Value::Object(m) => {
                // A TOML date or time comes through serde as this one-key
                // table; it goes into JSON as its text.
                if m.len() == 1
                    && let Some(serde_json::Value::String(s)) = m.get("$__toml_private_datetime")
                {
                    return Json::Str(s.clone());
                }
                Json::Obj(
                    m.iter()
                        .map(|(k, v)| (k.clone(), Json::from_value(v)))
                        .collect(),
                )
            }
        }
    }

    fn has_vars(&self) -> bool {
        match self {
            Json::Str(s) => s.contains('$'),
            Json::Arr(a) => a.iter().any(Json::has_vars),
            Json::Obj(m) => m.iter().any(|(_, v)| v.has_vars()),
            _ => false,
        }
    }

    /// A copy with the variables in its strings filled in.
    fn filled(&self, env: &Env) -> Json {
        match self {
            Json::Str(s) => Json::Str(env.expand(s)),
            Json::Arr(a) => Json::Arr(a.iter().map(|v| v.filled(env)).collect()),
            Json::Obj(m) => Json::Obj(m.iter().map(|(k, v)| (k.clone(), v.filled(env))).collect()),
            v => v.clone(),
        }
    }

    /// The value at `path`, if there is one.
    pub fn get(&self, path: &[Seg]) -> Option<&Json> {
        let mut cur = self;
        for seg in path {
            cur = match (seg, cur) {
                (Seg::Key(k), Json::Obj(m)) => &m.iter().find(|(n, _)| n == k)?.1,
                (Seg::Index(i), Json::Arr(a)) => a.get(*i)?,
                _ => return None,
            };
        }
        Some(cur)
    }

    fn get_mut(&mut self, path: &[Seg]) -> Option<&mut Json> {
        let mut cur = self;
        for seg in path {
            cur = match (seg, cur) {
                (Seg::Key(k), Json::Obj(m)) => &mut m.iter_mut().find(|(n, _)| n == k)?.1,
                (Seg::Index(i), Json::Arr(a)) => a.get_mut(*i)?,
                _ => return None,
            };
        }
        Some(cur)
    }

    /// Removes the value at `path` (every entry of a repeated key) and
    /// returns it; later array items move up one.
    pub fn take(&mut self, path: &[Seg]) -> Option<Json> {
        let (last, parent) = path.split_last()?;
        match (last, self.get_mut(parent)?) {
            (Seg::Key(k), Json::Obj(m)) => {
                let at = m.iter().position(|(n, _)| n == k)?;
                let v = m.remove(at).1;
                m.retain(|(n, _)| n != k);
                Some(v)
            }
            (Seg::Index(i), Json::Arr(a)) if *i < a.len() => Some(a.remove(*i)),
            _ => None,
        }
    }

    /// Whether `put` could place a value at `path`: every step that exists
    /// is an object or array of the right kind, and the rest can be made.
    fn reachable(&self, path: &[Seg]) -> bool {
        let mut cur = Some(self);
        for (k, seg) in path.iter().enumerate() {
            let last = k + 1 == path.len();
            let Some(v) = cur else {
                // Made from here on: an index must start a new array.
                return path[k..]
                    .iter()
                    .all(|s| !matches!(s, Seg::Index(i) if *i > 0));
            };
            cur = match (seg, v) {
                (Seg::Key(key), Json::Obj(m)) => m.iter().find(|(n, _)| n == key).map(|(_, v)| v),
                (Seg::Index(i), Json::Arr(a)) if *i <= a.len() => a.get(*i),
                _ => return false,
            };
            if last {
                return true;
            }
        }
        true
    }

    /// Puts `val` at `path`, making missing objects and arrays on the way.
    /// With `replace` false, an existing value stays. `false` when the
    /// value was not placed.
    pub fn put(&mut self, path: &[Seg], val: Json, replace: bool) -> bool {
        let Some((last, parent)) = path.split_last() else {
            return false;
        };
        let mut cur = self;
        for (k, seg) in parent.iter().enumerate() {
            let next = &path[k + 1];
            let empty = || match next {
                Seg::Key(_) => Json::Obj(Vec::new()),
                Seg::Index(_) => Json::Arr(Vec::new()),
            };
            cur = match (seg, cur) {
                (Seg::Key(key), Json::Obj(m)) => {
                    let at = match m.iter().position(|(n, _)| n == key) {
                        Some(at) => at,
                        None => {
                            m.push((key.clone(), empty()));
                            m.len() - 1
                        }
                    };
                    &mut m[at].1
                }
                (Seg::Index(i), Json::Arr(a)) if *i <= a.len() => {
                    if *i == a.len() {
                        a.push(empty());
                    }
                    &mut a[*i]
                }
                _ => return false,
            };
        }
        match (last, cur) {
            (Seg::Key(key), Json::Obj(m)) => match m.iter().position(|(n, _)| n == key) {
                Some(at) if replace => {
                    m[at].1 = val;
                    let mut seen = false;
                    m.retain(|(n, _)| {
                        if n != key {
                            return true;
                        }
                        let keep = !seen;
                        seen = true;
                        keep
                    });
                    true
                }
                Some(_) => false,
                None => {
                    m.push((key.clone(), val));
                    true
                }
            },
            (Seg::Index(i), Json::Arr(a)) => {
                if *i < a.len() {
                    if replace {
                        a[*i] = val;
                    }
                    replace
                } else if *i == a.len() {
                    a.push(val);
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }
}

fn write_str(s: &str, out: &mut Vec<u8>) {
    out.push(b'"');
    for &c in s.as_bytes() {
        match c {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            0x08 => out.extend_from_slice(b"\\b"),
            0x0c => out.extend_from_slice(b"\\f"),
            c if c < 0x20 => {
                out.extend_from_slice(format!("\\u{c:04x}").as_bytes());
            }
            c => out.push(c),
        }
    }
    out.push(b'"');
}

impl Parser<'_> {
    fn err(&self, what: &str) -> String {
        format!("{what} at byte {}", self.i)
    }

    fn charge(&mut self, n: usize) -> Result<(), String> {
        if let Some(b) = &mut self.budget
            && !b.charge(n)
        {
            return Err("busy".into());
        }
        Ok(())
    }

    /// Refuses an object that repeats a key.
    fn unique(&self, m: &[(String, Json)]) -> Result<(), String> {
        let dup = if m.len() <= 16 {
            m.iter()
                .enumerate()
                .find(|(i, (k, _))| m[..*i].iter().any(|(o, _)| o == k))
                .map(|(_, (k, _))| k)
        } else {
            let mut seen = std::collections::HashSet::with_capacity(m.len());
            m.iter().map(|(k, _)| k).find(|k| !seen.insert(k.as_str()))
        };
        match dup {
            Some(k) => Err(self.err(&format!("the key \"{k}\" is repeated in an object ending"))),
            None => Ok(()),
        }
    }

    fn ws(&mut self) {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.b.get(self.i) {
            self.i += 1;
        }
    }

    fn lit(&mut self, word: &[u8], v: Json) -> Result<Json, String> {
        if self.b[self.i..].starts_with(word) {
            self.i += word.len();
            Ok(v)
        } else {
            Err(self.err("unexpected character"))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > MAX_DEPTH {
            return Err(self.err("nested too deep"));
        }
        // The node, three times over: a vector that doubles holds its old
        // and new buffers at once while it grows.
        self.charge(3 * std::mem::size_of::<Json>())?;
        match self.b.get(self.i) {
            None => Err(self.err("unexpected end")),
            Some(b'{') => {
                self.i += 1;
                let mut m = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(Json::Obj(m));
                }
                loop {
                    self.ws();
                    if self.b.get(self.i) != Some(&b'"') {
                        return Err(self.err("expected a key"));
                    }
                    self.charge(3 * std::mem::size_of::<String>())?;
                    let k = self.string()?;
                    self.ws();
                    if self.b.get(self.i) != Some(&b':') {
                        return Err(self.err("expected ':'"));
                    }
                    self.i += 1;
                    self.ws();
                    let v = self.value(depth + 1)?;
                    m.push((k, v));
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            self.unique(&m)?;
                            return Ok(Json::Obj(m));
                        }
                        _ => return Err(self.err("expected ',' or '}'")),
                    }
                }
            }
            Some(b'[') => {
                self.i += 1;
                let mut a = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(Json::Arr(a));
                }
                loop {
                    self.ws();
                    a.push(self.value(depth + 1)?);
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(Json::Arr(a));
                        }
                        _ => return Err(self.err("expected ',' or ']'")),
                    }
                }
            }
            Some(b'"') => self.string().map(Json::Str),
            Some(b't') => self.lit(b"true", Json::Bool(true)),
            Some(b'f') => self.lit(b"false", Json::Bool(false)),
            Some(b'n') => self.lit(b"null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => Err(self.err("unexpected character")),
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.i;
        while self.b.get(self.i).is_some_and(u8::is_ascii_digit) {
            self.i += 1;
        }
        self.i - start
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.i;
        if self.b[self.i] == b'-' {
            self.i += 1;
        }
        match self.b.get(self.i) {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return Err(self.err("bad number")),
        }
        if self.b.get(self.i) == Some(&b'.') {
            self.i += 1;
            if self.digits() == 0 {
                return Err(self.err("bad number"));
            }
        }
        if let Some(b'e' | b'E') = self.b.get(self.i) {
            self.i += 1;
            if let Some(b'+' | b'-') = self.b.get(self.i) {
                self.i += 1;
            }
            if self.digits() == 0 {
                return Err(self.err("bad number"));
            }
        }
        self.charge(self.i - start)?;
        // All ASCII, checked above.
        Ok(Json::Num(
            String::from_utf8_lossy(&self.b[start..self.i]).into_owned(),
        ))
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let h = self
            .b
            .get(self.i..self.i + 4)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u32::from_str_radix(h, 16).ok())
            .filter(|_| self.b[self.i..self.i + 4].iter().all(u8::is_ascii_hexdigit))
            .ok_or_else(|| self.err("bad \\u escape"))?;
        self.i += 4;
        Ok(h)
    }

    /// A string, with the opening quote at `self.i`.
    fn string(&mut self) -> Result<String, String> {
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let start = self.i;
            while let Some(&c) = self.b.get(self.i) {
                if c == b'"' || c == b'\\' || c < 0x20 {
                    break;
                }
                self.i += 1;
            }
            out.extend_from_slice(&self.b[start..self.i]);
            match self.b.get(self.i) {
                None => return Err(self.err("unclosed string")),
                Some(b'"') => {
                    self.i += 1;
                    self.charge(out.len())?;
                    return String::from_utf8(out).map_err(|_| self.err("a string is not UTF-8"));
                }
                Some(b'\\') => {
                    self.i += 1;
                    let Some(&e) = self.b.get(self.i) else {
                        return Err(self.err("unclosed string"));
                    };
                    self.i += 1;
                    let ch = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let hi = self.hex4()?;
                            let code = if (0xd800..0xdc00).contains(&hi) {
                                if self.b.get(self.i..self.i + 2) != Some(b"\\u") {
                                    return Err(self.err("lone surrogate"));
                                }
                                self.i += 2;
                                let lo = self.hex4()?;
                                if !(0xdc00..0xe000).contains(&lo) {
                                    return Err(self.err("lone surrogate"));
                                }
                                0x10000 + ((hi - 0xd800) << 10) + (lo - 0xdc00)
                            } else if (0xdc00..0xe000).contains(&hi) {
                                return Err(self.err("lone surrogate"));
                            } else {
                                hi
                            };
                            char::from_u32(code).ok_or_else(|| self.err("bad \\u escape"))?
                        }
                        _ => return Err(self.err("bad escape")),
                    };
                    let mut tmp = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut tmp).as_bytes());
                }
                Some(_) => return Err(self.err("a control character in a string")),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Variables

/// The values a transform's strings may use: request shaping's variables
/// (`$consumer`, `$client_ip`, `$request_id`, `$route`), and the request's
/// `$header.<name>` and `$query.<name>` for the names the route's rules
/// use. Owned, so the response side can use it too.
#[derive(Debug, Default, Clone)]
pub struct Env {
    consumer: String,
    client_ip: String,
    request_id: String,
    route: String,
    headers: Vec<(String, String)>,
    query: Vec<(String, String)>,
}

/// The header and query names a route's rules read.
#[derive(Debug, Default)]
struct Wants {
    headers: Vec<String>,
    query: Vec<String>,
}

const VARS: [&str; 4] = ["$consumer", "$client_ip", "$request_id", "$route"];

fn var_name(s: &str) -> &str {
    let end = s
        .bytes()
        .position(|b| !(b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
        .unwrap_or(s.len());
    &s[..end]
}

impl Env {
    /// Fills in the variables of `s`. One pass, so a value that holds
    /// `$route` is not filled in again.
    pub fn expand(&self, s: &str) -> String {
        if !s.contains('$') {
            return s.to_string();
        }
        let mut out = String::with_capacity(s.len());
        let mut rest = s;
        while let Some(at) = rest.find('$') {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            let simple = [
                (VARS[0], self.consumer.as_str()),
                (VARS[1], self.client_ip.as_str()),
                (VARS[2], self.request_id.as_str()),
                (VARS[3], self.route.as_str()),
            ];
            if let Some((name, v)) = simple.iter().find(|(n, _)| rest.starts_with(n)) {
                out.push_str(v);
                rest = &rest[name.len()..];
                continue;
            }
            let named = [
                ("$header.", &self.headers, true),
                ("$query.", &self.query, false),
            ];
            let mut done = false;
            for (prefix, list, fold) in named {
                if let Some(tail) = rest.strip_prefix(prefix) {
                    let n = var_name(tail);
                    if !n.is_empty() {
                        let v = list
                            .iter()
                            .find(|(k, _)| {
                                if fold {
                                    k.eq_ignore_ascii_case(n)
                                } else {
                                    k == n
                                }
                            })
                            .map_or("", |(_, v)| v.as_str());
                        out.push_str(v);
                        rest = &tail[n.len()..];
                        done = true;
                    }
                    break;
                }
            }
            if !done {
                out.push('$');
                rest = &rest[1..];
            }
        }
        out.push_str(rest);
        out
    }
}

/// Adds the `$header.` and `$query.` names `s` uses to `w`.
fn collect_wants(s: &str, w: &mut Wants) {
    for (prefix, list) in [("$header.", &mut w.headers), ("$query.", &mut w.query)] {
        let mut rest = s;
        while let Some(at) = rest.find(prefix) {
            let n = var_name(&rest[at + prefix.len()..]);
            if !n.is_empty() && !list.iter().any(|x| x == n) {
                list.push(n.to_string());
            }
            rest = &rest[at + prefix.len()..];
        }
    }
}

fn collect_json_wants(v: &Json, w: &mut Wants) {
    match v {
        Json::Str(s) => collect_wants(s, w),
        Json::Arr(a) => a.iter().for_each(|v| collect_json_wants(v, w)),
        Json::Obj(m) => m.iter().for_each(|(_, v)| collect_json_wants(v, w)),
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Query strings

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3])
                    .ok()
                    .filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()))
                    .and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                        continue;
                    }
                    None => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn pct_encode(s: &str, out: &mut String) {
    for &c in s.as_bytes() {
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~') {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
}

fn query_pair(name: &str, value: &str) -> String {
    let mut s = String::new();
    pct_encode(name, &mut s);
    s.push('=');
    pct_encode(value, &mut s);
    s
}

/// The first value of the query parameter `name`, decoded.
fn query_value(q: &str, name: &str) -> Option<String> {
    q.split('&').find_map(|p| {
        let (n, v) = p.split_once('=').unwrap_or((p, ""));
        (pct_decode(n) == name).then(|| pct_decode(v))
    })
}

fn apply_query(rules: &QueryRules, query: Option<&str>, env: &Env) -> String {
    // (decoded name, the pair as it goes out)
    let mut pairs: Vec<(String, String)> = query
        .unwrap_or("")
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let n = p.split_once('=').map_or(p, |(n, _)| n);
            (pct_decode(n), p.to_string())
        })
        .collect();
    pairs.retain(|(n, _)| !rules.remove.iter().any(|r| r == n));
    for (old, new) in &rules.rename {
        for (n, raw) in pairs.iter_mut().filter(|(n, _)| n == old) {
            let mut out = String::new();
            pct_encode(new, &mut out);
            if let Some((_, v)) = raw.split_once('=') {
                out.push('=');
                out.push_str(v);
            }
            *n = new.clone();
            *raw = out;
        }
    }
    for (name, v) in &rules.set {
        let pair = query_pair(name, &env.expand(v));
        match pairs.iter().position(|(n, _)| n == name) {
            Some(at) => {
                pairs[at].1 = pair;
                let mut i = 0;
                pairs.retain(|(n, _)| {
                    i += 1;
                    i - 1 == at || n != name
                });
            }
            None => pairs.push((name.clone(), pair)),
        }
    }
    for (name, v) in &rules.add {
        pairs.push((name.clone(), query_pair(name, &env.expand(v))));
    }
    pairs
        .into_iter()
        .map(|(_, raw)| raw)
        .collect::<Vec<_>>()
        .join("&")
}

// ---------------------------------------------------------------------------
// Compiled rules

#[derive(Debug)]
struct JsonOps {
    remove: Vec<Vec<Seg>>,
    rename: Vec<(Vec<Seg>, Vec<Seg>)>,
    /// (path, value, whether its strings hold variables)
    set: Vec<(Vec<Seg>, Json, bool)>,
    add: Vec<(Vec<Seg>, Json, bool)>,
}

impl JsonOps {
    fn build(r: &JsonRules, w: &mut Wants) -> Result<JsonOps, String> {
        let values = |m: &BTreeMap<String, serde_json::Value>, w: &mut Wants| {
            m.iter()
                .map(|(p, v)| {
                    let j = Json::from_value(v);
                    collect_json_wants(&j, w);
                    let vars = j.has_vars();
                    Ok((parse_path(p)?, j, vars))
                })
                .collect::<Result<Vec<_>, String>>()
        };
        Ok(JsonOps {
            remove: r
                .remove
                .iter()
                .map(|p| parse_path(p))
                .collect::<Result<_, _>>()?,
            rename: r
                .rename
                .iter()
                .map(|(a, b)| Ok((parse_path(a)?, parse_path(b)?)))
                .collect::<Result<_, String>>()?,
            set: values(&r.set, w)?,
            add: values(&r.add, w)?,
        })
    }

    fn apply(&self, v: &mut Json, env: &Env) {
        for p in &self.remove {
            v.take(p);
        }
        for (from, to) in &self.rename {
            if v.get(from).is_some() && v.reachable(to) {
                let moved = v.take(from).expect("checked");
                v.put(to, moved, true);
            }
        }
        for (p, val, vars) in &self.set {
            let val = if *vars { val.filled(env) } else { val.clone() };
            v.put(p, val, true);
        }
        for (p, val, vars) in &self.add {
            if v.get(p).is_none() {
                let val = if *vars { val.filled(env) } else { val.clone() };
                v.put(p, val, false);
            }
        }
    }
}

/// Whether a `content-type` is JSON: `application/json` or any `+json`
/// type, in any case, parameters allowed.
pub fn is_json(content_type: Option<&str>) -> bool {
    let Some(ct) = content_type else {
        return false;
    };
    let media = ct.split(';').next().unwrap_or("").trim();
    let Some((major, minor)) = media.split_once('/') else {
        return false;
    };
    let minor = minor.trim();
    !major.trim().is_empty()
        && ((major.trim().eq_ignore_ascii_case("application")
            && minor.eq_ignore_ascii_case("json"))
            || (minor.len() > 5
                && minor.is_char_boundary(minor.len() - 5)
                && minor[minor.len() - 5..].eq_ignore_ascii_case("+json")))
}

/// How one route's transforms went, for `/metrics`. Kept across config
/// reloads, by route name.
#[derive(Debug, Default)]
pub struct Counters {
    pub request_applied: AtomicU64,
    pub request_not_json: AtomicU64,
    pub request_invalid_json: AtomicU64,
    pub request_too_big: AtomicU64,
    pub request_busy: AtomicU64,
    pub response_applied: AtomicU64,
    pub response_not_json: AtomicU64,
    pub response_compressed: AtomicU64,
    pub response_too_big: AtomicU64,
    pub response_invalid_json: AtomicU64,
    pub response_busy: AtomicU64,
}

fn counters_for(route: &str) -> Arc<Counters> {
    static ALL: OnceLock<Mutex<HashMap<String, Arc<Counters>>>> = OnceLock::new();
    let mut all = ALL
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    Arc::clone(all.entry(route.to_string()).or_default())
}

/// One route's transforms, compiled once per config.
#[derive(Debug)]
pub struct Transform {
    query: Option<QueryRules>,
    request: Option<JsonOps>,
    request_max: usize,
    response: Option<JsonOps>,
    response_max: usize,
    wants: Wants,
    counters: Arc<Counters>,
}

fn cap(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

impl Transform {
    /// `None` when the route has no transforms, so it costs nothing.
    pub fn build(r: &RouteConfig) -> Result<Option<Transform>, String> {
        let req = r.request_transform.as_ref();
        let resp = r.response_transform.as_ref();
        if req.is_none() && resp.is_none() {
            return Ok(None);
        }
        let mut wants = Wants::default();
        let query = req.and_then(|t| t.query.clone()).filter(|q| !q.is_empty());
        if let Some(q) = &query {
            for v in q.set.values().chain(q.add.values()) {
                collect_wants(v, &mut wants);
            }
        }
        let request = match req.and_then(|t| t.json.as_ref()) {
            Some(j) if !j.is_empty() => Some(JsonOps::build(j, &mut wants)?),
            _ => None,
        };
        let response = match resp.and_then(|t| t.json.as_ref()) {
            Some(j) if !j.is_empty() => Some(JsonOps::build(j, &mut wants)?),
            _ => None,
        };
        let request_max = req
            .and_then(|t| t.max_bytes)
            .unwrap_or(DEFAULT_MAX_BYTES)
            .min(r.max_body_bytes.unwrap_or(u64::MAX));
        let response_max = resp
            .and_then(|t| t.max_bytes)
            .unwrap_or(DEFAULT_MAX_BYTES)
            .min(r.max_body_bytes.unwrap_or(u64::MAX));
        Ok(Some(Transform {
            query,
            request,
            request_max: cap(request_max),
            response,
            response_max: cap(response_max),
            wants,
            counters: counters_for(&r.name),
        }))
    }

    pub fn counters(&self) -> &Counters {
        &self.counters
    }

    pub fn has_query(&self) -> bool {
        self.query.is_some()
    }

    pub fn has_request_json(&self) -> bool {
        self.request.is_some()
    }

    pub fn has_response_json(&self) -> bool {
        self.response.is_some()
    }

    /// The largest request body held for the JSON transform.
    pub fn request_max(&self) -> usize {
        self.request_max
    }

    /// The largest answer held for the JSON transform.
    pub fn response_max(&self) -> usize {
        self.response_max
    }

    /// The variables for one request. `header` looks a request header up;
    /// `query` is the request's query string.
    pub fn env<'h>(
        &self,
        vars: &crate::shaping::Vars<'_>,
        header: impl Fn(&str) -> Option<&'h str>,
        query: Option<&str>,
    ) -> Env {
        Env {
            consumer: vars.consumer.unwrap_or("").to_string(),
            client_ip: vars.client_ip.to_string(),
            request_id: vars.request_id.to_string(),
            route: vars.route.to_string(),
            headers: self
                .wants
                .headers
                .iter()
                .filter_map(|n| Some((n.clone(), header(n)?.to_string())))
                .collect(),
            query: self
                .wants
                .query
                .iter()
                .filter_map(|n| Some((n.clone(), query_value(query?, n)?)))
                .collect(),
        }
    }

    /// The query string to send upstream (without `?`; empty for none).
    pub fn query(&self, query: Option<&str>, env: &Env) -> String {
        match &self.query {
            Some(r) => apply_query(r, query, env),
            None => query.unwrap_or("").to_string(),
        }
    }

    /// Whether a request body of this type is transformed; a body that
    /// isn't JSON is counted and passes as it is.
    pub fn request_wanted(&self, content_type: Option<&str>) -> bool {
        if self.request.is_none() {
            return false;
        }
        if is_json(content_type) {
            true
        } else {
            self.counters.request_not_json.fetch_add(1, Relaxed);
            false
        }
    }

    /// Counts a request body refused for its size.
    pub fn request_too_big(&self) {
        self.counters.request_too_big.fetch_add(1, Relaxed);
    }

    /// The transformed request body, or why it isn't: not valid JSON
    /// (the message says where), or the body budget is full.
    pub fn request_body(&self, body: &[u8], env: &Env) -> Result<Vec<u8>, BodyError> {
        let Some(ops) = &self.request else {
            return Ok(body.to_vec());
        };
        match Json::parse_in(body, Some(Budget::default())) {
            Ok((mut v, _budget)) => {
                ops.apply(&mut v, env);
                self.counters.request_applied.fetch_add(1, Relaxed);
                Ok(v.to_vec())
            }
            Err(BodyError::Busy) => {
                self.counters.request_busy.fetch_add(1, Relaxed);
                Err(BodyError::Busy)
            }
            Err(BodyError::Invalid(e)) => {
                self.counters.request_invalid_json.fetch_add(1, Relaxed);
                Err(BodyError::Invalid(format!(
                    "the request body is not valid JSON: {e}"
                )))
            }
        }
    }

    /// Whether an answer is held to be transformed, from its head: it has
    /// a body, it is JSON, uncompressed, and not larger than the cap (when
    /// its length is known). The ones passed on for their type, coding or
    /// size are counted.
    pub fn response_wanted(
        &self,
        status: u16,
        content_type: Option<&str>,
        content_encoding: Option<&str>,
        content_length: Option<u64>,
    ) -> bool {
        if self.response.is_none()
            || status < 200
            || matches!(status, 204 | 206 | 304)
            || content_length == Some(0)
        {
            return false;
        }
        let c = &self.counters;
        if !is_json(content_type) {
            c.response_not_json.fetch_add(1, Relaxed);
            return false;
        }
        if content_encoding.is_some_and(|e| !e.trim().eq_ignore_ascii_case("identity")) {
            c.response_compressed.fetch_add(1, Relaxed);
            return false;
        }
        if content_length.is_some_and(|n| n > self.response_max as u64) {
            c.response_too_big.fetch_add(1, Relaxed);
            return false;
        }
        true
    }

    /// Counts an answer passed on because it grew past the cap.
    pub fn response_too_big(&self) {
        self.counters.response_too_big.fetch_add(1, Relaxed);
    }

    /// The transformed answer, or `None` (counted) when it is not valid
    /// JSON or the body budget is full, and it goes as it is.
    pub fn response_body(&self, body: &[u8], env: &Env) -> Option<Vec<u8>> {
        let ops = self.response.as_ref()?;
        match Json::parse_in(body, Some(Budget::default())) {
            Ok((mut v, _budget)) => {
                ops.apply(&mut v, env);
                self.counters.response_applied.fetch_add(1, Relaxed);
                Some(v.to_vec())
            }
            Err(BodyError::Busy) => {
                self.counters.response_busy.fetch_add(1, Relaxed);
                None
            }
            Err(BodyError::Invalid(_)) => {
                self.counters.response_invalid_json.fetch_add(1, Relaxed);
                None
            }
        }
    }

    /// Room in the body budget for an answer held whole: its length when
    /// known, else the cap. `None` (counted as busy) when there is none,
    /// and the answer goes as it is.
    pub fn hold_permit(&self, length: Option<u64>) -> Option<crate::signing::BodyPermit> {
        let n = length.map_or(self.response_max, cap).min(self.response_max);
        let p = crate::signing::reserve_body(n);
        if p.is_none() {
            self.counters.response_busy.fetch_add(1, Relaxed);
        }
        p
    }
}

/// The ETag an answer whose body the gateway changed goes out with: a
/// strong one turns weak, as the bytes differ.
pub fn weak_etag(etag: &str) -> Option<String> {
    let e = etag.trim();
    (!e.starts_with("W/") && !e.is_empty()).then(|| format!("W/{e}"))
}

// ---------------------------------------------------------------------------
// Config checks

fn check_json(r: &JsonRules, what: &str) -> Result<(), String> {
    let paths = r
        .set
        .keys()
        .chain(r.add.keys())
        .chain(r.remove.iter())
        .chain(r.rename.keys())
        .chain(r.rename.values());
    for p in paths {
        parse_path(p).map_err(|e| format!("{what}: {e}"))?;
    }
    let prefix = |a: &[Seg], b: &[Seg]| a.len() <= b.len() && b[..a.len()] == *a;
    let mut targets: Vec<(&str, Vec<Seg>)> = Vec::new();
    for (from, to) in &r.rename {
        let (f, t) = (parse_path(from)?, parse_path(to)?);
        if prefix(&f, &t) || prefix(&t, &f) {
            return Err(format!(
                "{what}: rename '{from}' to '{to}' moves a field into itself or its parent"
            ));
        }
        if let Some((other, _)) = targets.iter().find(|(_, x)| *x == t) {
            return Err(format!(
                "{what}: renames '{other}' and '{from}' both go to '{to}'"
            ));
        }
        targets.push((from, t));
    }
    for (from, to) in &r.rename {
        let t = parse_path(to)?;
        if let Some(other) = r
            .rename
            .keys()
            .find(|k| parse_path(k).is_ok_and(|k| k == t))
        {
            return Err(format!(
                "{what}: rename '{from}' goes to '{to}', which rename '{other}' moves away; \
                 renames don't chain"
            ));
        }
    }
    Ok(())
}

fn check_max(max: Option<u64>, what: &str) -> Result<(), String> {
    if max == Some(0) {
        return Err(format!("{what}.max_bytes must be at least 1"));
    }
    Ok(())
}

/// Checks a route's transform settings; the message names what is wrong.
pub fn check(r: &RouteConfig) -> Result<(), String> {
    let (req, resp) = (r.request_transform.as_ref(), r.response_transform.as_ref());
    if req.is_none() && resp.is_none() {
        return Ok(());
    }
    if r.grpc_web || r.grpc_json.is_some() {
        return Err(
            "gRPC routes (grpc_web, grpc_json) can't have request_transform or \
                    response_transform"
                .into(),
        );
    }
    if r.redirect.is_some() {
        return Err(
            "a route with redirect answers every request itself; it can't have \
             request_transform or response_transform"
                .into(),
        );
    }
    if let Some(t) = req {
        check_max(t.max_bytes, "request_transform")?;
        if let (Some(m), Some(route)) = (t.max_bytes, r.max_body_bytes)
            && m > route
        {
            return Err(format!(
                "request_transform.max_bytes ({m}) is larger than the route's max_body_bytes ({route})"
            ));
        }
        let q = t.query.as_ref().filter(|q| !q.is_empty());
        let j = t.json.as_ref().filter(|j| !j.is_empty());
        if q.is_none() && j.is_none() {
            return Err("request_transform has no query or json rules".into());
        }
        if let Some(q) = q {
            let names = q
                .set
                .keys()
                .chain(q.add.keys())
                .chain(q.remove.iter())
                .chain(q.rename.keys())
                .chain(q.rename.values());
            for n in names {
                if n.is_empty() {
                    return Err("request_transform.query has an empty parameter name".into());
                }
            }
            for (from, to) in &q.rename {
                if from == to {
                    return Err(format!(
                        "request_transform.query renames '{from}' to itself"
                    ));
                }
                if q.rename.contains_key(to) {
                    return Err(format!(
                        "request_transform.query renames '{from}' to '{to}', which is renamed too; \
                         renames don't chain"
                    ));
                }
            }
        }
        if let Some(j) = j {
            check_json(j, "request_transform.json")?;
        }
    }
    if let Some(t) = resp {
        check_max(t.max_bytes, "response_transform")?;
        if let (Some(m), Some(route)) = (t.max_bytes, r.max_body_bytes)
            && m > route
        {
            return Err(format!(
                "response_transform.max_bytes ({m}) is larger than the route's max_body_bytes ({route})"
            ));
        }
        match t.json.as_ref().filter(|j| !j.is_empty()) {
            Some(j) => check_json(j, "response_transform.json")?,
            None => return Err("response_transform has no json rules".into()),
        }
    }
    Ok(())
}

/// Adds the transform counters of every route that has transforms.
pub fn render_metrics(out: &mut String, routes: &[RouteConfig], transforms: &[Option<Transform>]) {
    use std::fmt::Write;
    let with: Vec<(&str, &Transform)> = routes
        .iter()
        .zip(transforms)
        .filter_map(|(r, t)| Some((r.name.as_str(), t.as_ref()?)))
        .collect();
    if with.is_empty() {
        return;
    }
    let label = |s: &str| {
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
    };
    let head = |out: &mut String, name: &str, help: &str| {
        let _ = writeln!(out, "# HELP {name} {help}");
        let _ = writeln!(out, "# TYPE {name} counter");
    };
    head(
        out,
        "dwarpal_transform_applied_total",
        "Request and response bodies a route's JSON transform rewrote.",
    );
    for (route, t) in &with {
        let c = t.counters();
        for (dir, on, n) in [
            ("request", t.has_request_json(), &c.request_applied),
            ("response", t.has_response_json(), &c.response_applied),
        ] {
            if on {
                let _ = writeln!(
                    out,
                    "dwarpal_transform_applied_total{{route=\"{}\",direction=\"{dir}\"}} {}",
                    label(route),
                    n.load(Relaxed)
                );
            }
        }
    }
    head(
        out,
        "dwarpal_transform_skipped_total",
        "Bodies a route's JSON transform passed on unchanged: not JSON, compressed, larger than max_bytes, or while the gateway-wide body budget was full (answers only; such requests are refused and counted in errors).",
    );
    for (route, t) in &with {
        let c = t.counters();
        let mut rows = Vec::new();
        if t.has_request_json() {
            rows.push(("request", "not_json", &c.request_not_json));
        }
        if t.has_response_json() {
            rows.push(("response", "not_json", &c.response_not_json));
            rows.push(("response", "compressed", &c.response_compressed));
            rows.push(("response", "too_big", &c.response_too_big));
            rows.push(("response", "busy", &c.response_busy));
        }
        for (dir, reason, n) in rows {
            let _ = writeln!(
                out,
                "dwarpal_transform_skipped_total{{route=\"{}\",direction=\"{dir}\",reason=\"{reason}\"}} {}",
                label(route),
                n.load(Relaxed)
            );
        }
    }
    head(
        out,
        "dwarpal_transform_errors_total",
        "Bodies a route's JSON transform could not rewrite: not valid JSON or a repeated key (a request gets 400, an answer passes unchanged), a request body over max_bytes (413), or a request while the gateway-wide body budget was full (503).",
    );
    for (route, t) in &with {
        let c = t.counters();
        let mut rows = Vec::new();
        if t.has_request_json() {
            rows.push(("request", "invalid_json", &c.request_invalid_json));
            rows.push(("request", "too_big", &c.request_too_big));
            rows.push(("request", "busy", &c.request_busy));
        }
        if t.has_response_json() {
            rows.push(("response", "invalid_json", &c.response_invalid_json));
        }
        for (dir, reason, n) in rows {
            let _ = writeln!(
                out,
                "dwarpal_transform_errors_total{{route=\"{}\",direction=\"{dir}\",reason=\"{reason}\"}} {}",
                label(route),
                n.load(Relaxed)
            );
        }
    }
}

#[cfg(test)]
mod tests;
