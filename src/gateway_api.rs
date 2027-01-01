// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! The Kubernetes Gateway API: dwarpal as the controller of a
//! GatewayClass. Every `sync_secs` it reads the GatewayClass, the Gateways
//! of that class and the HTTPRoutes attached to them, and turns each
//! HTTPRoute rule into routes, with upstreams that follow the ready
//! endpoints of the Services they name (see [`crate::discovery`]). Then it
//! writes back `status`, so `kubectl get httproute` says whether each
//! route was taken and, if not, why.
//!
//! Routes and upstreams made this way are named `k8s.…` and carry
//! `kubernetes = "HTTPRoute ns/name"`. They live next to the config file's
//! own routes but are never written to it, nor shared with a fleet: each
//! gateway reads them from its cluster. A read that fails keeps the routes
//! the last good one made.
//!
//! What maps to what:
//!
//! | Gateway API                      | dwarpal                                 |
//! |----------------------------------|-----------------------------------------|
//! | `hostnames`, listener `hostname` | `host` (one route per host)             |
//! | `PathPrefix`, `Exact` path match | `path_prefix`, `path_exact`             |
//! | `method` match                   | `methods`                               |
//! | `backendRefs` to a Service       | upstream with `kubernetes` discovery    |
//! | two weighted `backendRefs`       | `canary` with the second one's share    |
//! | `RequestHeaderModifier`          | `request_headers`                       |
//! | `ResponseHeaderModifier`         | `response_headers`                      |
//! | `RequestRedirect`                | `redirect`                              |
//! | `URLRewrite` path                | `strip_prefix` and `rewrite`            |
//! | `RequestMirror`                  | `mirror`                                |
//!
//! GRPCRoutes are read the same way. A method match becomes a path: with
//! service and method, `/service/method` exactly; with a service alone,
//! the `/service/` prefix; with neither, every path. Their Services get
//! upstreams of their own that speak HTTP/2 without TLS (h2c), as gRPC
//! services in a cluster do. `RegularExpression` method matches and a
//! method without a service are left out, as header matches are.
//!
//! Header, query and regex matches, `URLRewrite` hostnames, more than two
//! weighted backends, per-backend filters and `ExtensionRef` are not
//! supported: such a match or rule is left out and the HTTPRoute's status
//! says so. Listeners don't open ports: the gateway serves every listener
//! on its own `server.listen`, behind the Kubernetes Service in front of
//! it, with the certificates of its own config.

use crate::config::{Config, KUBERNETES_PREFIX, KubernetesConfig, RouteConfig, UpstreamConfig};
use crate::kube::{self, Client, KubeError, s};
use crate::runtime::Shared;
use async_trait::async_trait;
use pingora::server::ShutdownWatch;
use pingora::services::background::BackgroundService;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

pub const GROUP: &str = "gateway.networking.k8s.io";
const API: &str = "/apis/gateway.networking.k8s.io/v1";
const GRANTS: &str = "/apis/gateway.networking.k8s.io/v1beta1/referencegrants";

/// What one read of the cluster found.
#[derive(Debug, Default, Clone)]
pub struct Snapshot {
    /// The GatewayClass named in `[kubernetes] gateway_class`, if it exists.
    pub class: Option<Value>,
    pub gateways: Vec<Value>,
    pub routes: Vec<Value>,
    /// GRPCRoutes; none where the cluster's Gateway API has no GRPCRoute.
    pub grpc_routes: Vec<Value>,
    pub grants: Vec<Value>,
}

impl Snapshot {
    /// Reads the objects a sync needs. Blocks.
    pub fn read(client: &Client, class: &str) -> Result<Snapshot, KubeError> {
        let none_if_missing = |r: Result<Vec<Value>, KubeError>| match r {
            Err(KubeError::NotFound) => Ok(Vec::new()),
            r => r,
        };
        let class = match client.get(&format!("{API}/gatewayclasses/{class}")) {
            Ok(v) => Some(v),
            Err(KubeError::NotFound) => None,
            Err(e) => return Err(e),
        };
        Ok(Snapshot {
            class,
            gateways: none_if_missing(client.list(&format!("{API}/gateways")))?,
            routes: none_if_missing(client.list(&format!("{API}/httproutes")))?,
            grpc_routes: none_if_missing(client.list(&format!("{API}/grpcroutes")))?,
            grants: none_if_missing(client.list(GRANTS))?,
        })
    }
}

/// A status condition, as the Gateway API writes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    pub kind: &'static str,
    pub ok: bool,
    pub reason: &'static str,
    pub message: String,
}

impl Condition {
    fn new(kind: &'static str, ok: bool, reason: &'static str, message: impl Into<String>) -> Self {
        Condition {
            kind,
            ok,
            reason,
            message: message.into(),
        }
    }
}

/// What a sync makes: routes and upstreams, and the status of each object.
#[derive(Debug, Default)]
pub struct Translation {
    pub routes: Vec<RouteConfig>,
    pub upstreams: Vec<UpstreamConfig>,
    /// The class's conditions, when it is ours.
    pub class: Option<(String, i64, Vec<Condition>)>,
    /// By namespace and name: generation, conditions, and each listener's
    /// name, attached route count and conditions.
    pub gateways: BTreeMap<(String, String), GatewayStatus>,
    /// By namespace and name: generation and each of our parents' entry.
    pub routes_status: BTreeMap<(String, String), RouteStatus>,
    /// The same for GRPCRoutes.
    pub grpc_routes_status: BTreeMap<(String, String), RouteStatus>,
}

#[derive(Debug, Default, Clone)]
pub struct GatewayStatus {
    pub generation: i64,
    pub conditions: Vec<Condition>,
    pub listeners: Vec<(String, usize, Vec<Condition>)>,
}

#[derive(Debug, Default, Clone)]
pub struct RouteStatus {
    pub generation: i64,
    /// The parentRef as given, and its conditions.
    pub parents: Vec<(Value, Vec<Condition>)>,
}

fn generation(v: &Value) -> i64 {
    v.pointer("/metadata/generation")
        .and_then(Value::as_i64)
        .unwrap_or(0)
}

/// One of our Gateways' listeners.
struct Listener<'a> {
    name: &'a str,
    hostname: Option<&'a str>,
    /// `allowedRoutes.namespaces.from`: `Same` (default) or `All`;
    /// `Selector` is not supported and lets no route in.
    from: &'a str,
}

fn listeners(gw: &Value) -> Vec<Listener<'_>> {
    gw.pointer("/spec/listeners")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|l| Listener {
            name: s(l, "name"),
            hostname: l
                .get("hostname")
                .and_then(Value::as_str)
                .filter(|h| !h.is_empty()),
            from: l
                .pointer("/allowedRoutes/namespaces/from")
                .and_then(Value::as_str)
                .unwrap_or("Same"),
        })
        .collect()
}

/// Protocols a listener may have for HTTPRoutes.
fn supported_protocol(l: &Value) -> bool {
    matches!(s(l, "protocol"), "HTTP" | "HTTPS")
}

/// The hostnames a route gets on a listener: `Some(vec![])` when any host
/// matches, `None` when route and listener share no host.
pub fn hosts_on(listener: Option<&str>, route: &[String]) -> Option<Vec<String>> {
    match (listener, route.is_empty()) {
        (None, true) => Some(Vec::new()),
        (None, false) => Some(route.to_vec()),
        (Some(l), true) => Some(vec![l.to_ascii_lowercase()]),
        (Some(l), false) => {
            let l = l.to_ascii_lowercase();
            let mut out = Vec::new();
            for r in route {
                let r = r.to_ascii_lowercase();
                if let Some(h) = intersect(&l, &r) {
                    out.push(h);
                }
            }
            (!out.is_empty()).then_some(out)
        }
    }
}

/// The more specific of two hostnames that overlap.
fn intersect(a: &str, b: &str) -> Option<String> {
    let covers = |wild: &str, h: &str| {
        wild.strip_prefix('*')
            .is_some_and(|suffix| h.len() > suffix.len() && h.ends_with(suffix))
    };
    if a == b {
        Some(a.to_string())
    } else if covers(a, b) {
        Some(b.to_string())
    } else if covers(b, a) {
        Some(a.to_string())
    } else {
        None
    }
}

/// A name of at most 64 characters, `k8s.` and the parts, with a hash in
/// place of the end when they are too long.
pub fn generated_name(parts: &[&str]) -> String {
    let clean: String = parts
        .join(".")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let full = format!("{KUBERNETES_PREFIX}{clean}");
    if full.len() <= 64 {
        return full;
    }
    let hash = hex::encode(&Sha256::digest(full.as_bytes())[..4]);
    format!("{}.{hash}", &full[..55])
}

/// Whether a ReferenceGrant in `to_ns` lets routes of this kind in
/// `from_ns` name Service `name` there.
fn granted(grants: &[Value], kind: &str, from_ns: &str, to_ns: &str, name: &str) -> bool {
    grants.iter().any(|g| {
        kube::ns_name(g).0 == to_ns
            && g.pointer("/spec/from")
                .and_then(Value::as_array)
                .is_some_and(|f| {
                    f.iter().any(|f| {
                        s(f, "group") == GROUP
                            && s(f, "kind") == kind
                            && s(f, "namespace") == from_ns
                    })
                })
            && g.pointer("/spec/to")
                .and_then(Value::as_array)
                .is_some_and(|t| {
                    t.iter().any(|t| {
                        s(t, "group").is_empty()
                            && s(t, "kind") == "Service"
                            && (s(t, "name").is_empty() || s(t, "name") == name)
                    })
                })
    })
}

/// A backendRef, checked.
struct Backend {
    upstream: String,
    weight: u64,
}

/// Turns what was read into routes, upstreams and status. Pure, so it can
/// be tested without a cluster.
pub fn translate(snap: &Snapshot, k: &KubernetesConfig, base: &Config) -> Translation {
    let mut out = Translation::default();
    let Some(class) = &snap.class else {
        return out;
    };
    if s(class.get("spec").unwrap_or(&Value::Null), "controllerName") != k.controller_name {
        // Another controller's class: not ours to serve or mark.
        return out;
    }
    out.class = Some((
        kube::ns_name(class).1.to_string(),
        generation(class),
        vec![Condition::new(
            "Accepted",
            true,
            "Accepted",
            "dwarpal serves this class",
        )],
    ));
    let ours: Vec<&Value> = snap
        .gateways
        .iter()
        .filter(|g| s(g.get("spec").unwrap_or(&Value::Null), "gatewayClassName") == k.gateway_class)
        .collect();
    let mut attached: HashMap<(String, String, String), usize> = HashMap::new();
    let mut upstreams: BTreeMap<String, UpstreamConfig> = BTreeMap::new();
    // Routes made so far, checked against the config as they are added.
    let mut candidate = base.clone();
    candidate.routes.retain(|r| r.kubernetes.is_none());
    candidate.upstreams.retain(|u| u.kubernetes.is_none());

    let mut routes: Vec<(&'static str, &Value)> = snap
        .routes
        .iter()
        .map(|r| ("HTTPRoute", r))
        .chain(snap.grpc_routes.iter().map(|r| ("GRPCRoute", r)))
        .collect();
    // Older routes first, as the Gateway API asks for conflicts.
    routes.sort_by(|(_, a), (_, b)| {
        let key = |v: &Value| {
            (
                kube::s(
                    v.get("metadata").unwrap_or(&Value::Null),
                    "creationTimestamp",
                )
                .to_string(),
                kube::ns_name(v).0.to_string(),
                kube::ns_name(v).1.to_string(),
            )
        };
        key(a).cmp(&key(b))
    });
    for (kind, route) in routes {
        let grpc = kind == "GRPCRoute";
        let (rns, rname) = kube::ns_name(route);
        let spec = route.get("spec").unwrap_or(&Value::Null);
        let hostnames: Vec<String> = spec
            .get("hostnames")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|h| h.as_str().map(str::to_string))
            .collect();
        let mut status = RouteStatus {
            generation: generation(route),
            parents: Vec::new(),
        };
        // Hosts across every parent that takes the route; empty Vec in the
        // set means any host.
        let mut hosts: BTreeSet<Option<String>> = BTreeSet::new();
        let mut accepted_parents = Vec::new();
        for pref in spec
            .get("parentRefs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let group = pref.get("group").and_then(Value::as_str).unwrap_or(GROUP);
            let kind = pref
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("Gateway");
            let pns = pref.get("namespace").and_then(Value::as_str).unwrap_or(rns);
            let pname = s(pref, "name");
            if group != GROUP || kind != "Gateway" {
                continue;
            }
            let Some(gw) = ours.iter().find(|g| kube::ns_name(g) == (pns, pname)) else {
                continue; // Not one of ours: another controller answers.
            };
            let section = pref.get("sectionName").and_then(Value::as_str);
            let mut took = false;
            let mut why = "no listener of the Gateway matches";
            let gw_listeners = gw.pointer("/spec/listeners").and_then(Value::as_array);
            for (i, l) in listeners(gw).iter().enumerate() {
                if section.is_some_and(|s| s != l.name) {
                    continue;
                }
                if !gw_listeners
                    .and_then(|a| a.get(i))
                    .is_some_and(supported_protocol)
                {
                    if section.is_some() {
                        why = "the listener's protocol is not HTTP or HTTPS";
                    }
                    continue;
                }
                let ns_ok = match l.from {
                    "All" => true,
                    "Same" => rns == pns,
                    _ => false,
                };
                if !ns_ok {
                    why = "the listener does not allow routes from this namespace";
                    continue;
                }
                let Some(hs) = hosts_on(l.hostname, &hostnames) else {
                    why = "no hostname of the route matches the listener's";
                    continue;
                };
                took = true;
                *attached
                    .entry((pns.to_string(), pname.to_string(), l.name.to_string()))
                    .or_default() += 1;
                if hs.is_empty() {
                    hosts.insert(None);
                } else {
                    hosts.extend(hs.into_iter().map(Some));
                }
            }
            let cond = if took {
                accepted_parents.push(status.parents.len());
                Condition::new("Accepted", true, "Accepted", "")
            } else if why.starts_with("no hostname") {
                Condition::new("Accepted", false, "NoMatchingListenerHostname", why)
            } else if why.starts_with("the listener does not allow") {
                Condition::new("Accepted", false, "NotAllowedByListeners", why)
            } else {
                Condition::new("Accepted", false, "NoMatchingParent", why)
            };
            status.parents.push((pref.clone(), vec![cond]));
        }
        if status.parents.is_empty() {
            continue; // Attached to no Gateway of ours.
        }
        // A host that any host covers needs no route of its own.
        let hosts: Vec<Option<String>> = if hosts.contains(&None) {
            vec![None]
        } else {
            hosts.into_iter().collect()
        };
        let mut problems: Vec<String> = Vec::new();
        let mut refs_ok = true;
        let mut refs_reason = "ResolvedRefs";
        let source = format!("{kind} {rns}/{rname}");
        let rkind = RouteKind { kind, grpc };
        if !accepted_parents.is_empty() {
            let rules = spec.get("rules").and_then(Value::as_array);
            let default_rules = vec![json!({})];
            for (ri, rule) in rules.unwrap_or(&default_rules).iter().enumerate() {
                // Backends.
                let mut backends: Vec<Backend> = Vec::new();
                let mut rule_ok = true;
                for b in rule
                    .get("backendRefs")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    match backend(b, rns, &snap.grants, &source, rkind, &mut upstreams) {
                        Ok(Some(be)) => backends.push(be),
                        Ok(None) => {}
                        Err((reason, msg)) => {
                            refs_ok = false;
                            refs_reason = reason;
                            problems.push(format!("rule {ri}: {msg}"));
                        }
                    }
                    if b.get("filters")
                        .and_then(Value::as_array)
                        .is_some_and(|f| !f.is_empty())
                    {
                        problems.push(format!(
                            "rule {ri}: filters on a backendRef are not supported and were ignored"
                        ));
                    }
                }
                let mut shape = json!({});
                let mut mirror: Option<String> = None;
                for f in rule
                    .get("filters")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    match filter(
                        f,
                        &mut shape,
                        rns,
                        &snap.grants,
                        &source,
                        rkind,
                        &mut upstreams,
                    ) {
                        Ok(Some(m)) => mirror = Some(m),
                        Ok(None) => {}
                        Err(msg) => {
                            problems.push(format!("rule {ri}: {msg}"));
                            rule_ok = false;
                        }
                    }
                }
                if !rule_ok {
                    continue;
                }
                let redirects = shape.get("redirect").is_some();
                let (upstream, canary) = match backends.as_slice() {
                    _ if redirects => (None, None),
                    [] => {
                        problems.push(format!("rule {ri}: no backend can take requests"));
                        continue;
                    }
                    [one] => (Some(one.upstream.clone()), None),
                    [a, b] => {
                        let pct =
                            (b.weight * 100 + (a.weight + b.weight) / 2) / (a.weight + b.weight);
                        let canary = (pct > 0)
                            .then(|| json!({"upstream": b.upstream, "percent": pct.min(100)}));
                        if pct >= 100 {
                            (Some(b.upstream.clone()), None)
                        } else {
                            (Some(a.upstream.clone()), canary)
                        }
                    }
                    _ => {
                        problems.push(format!(
                            "rule {ri}: at most two backendRefs with a weight are supported"
                        ));
                        continue;
                    }
                };
                // A redirect still needs an upstream named; any of ours.
                let upstream =
                    match upstream.or_else(|| backends.first().map(|b| b.upstream.clone())) {
                        Some(u) => u,
                        None => placeholder_upstream(&mut upstreams),
                    };
                let matches = rule.get("matches").and_then(Value::as_array);
                let default_match = vec![json!({})];
                for (mi, m) in matches.unwrap_or(&default_match).iter().enumerate() {
                    let unsupported = ["headers", "queryParams"].into_iter().find(|f| {
                        m.get(*f)
                            .and_then(Value::as_array)
                            .is_some_and(|a| !a.is_empty())
                    });
                    if let Some(f) = unsupported {
                        problems.push(format!(
                            "rule {ri} match {mi}: {f} matches are not supported"
                        ));
                        continue;
                    }
                    let (path, path_type, methods) = if grpc {
                        match grpc_match(m) {
                            Ok((path, exact)) => {
                                (path, if exact { "Exact" } else { "PathPrefix" }, Vec::new())
                            }
                            Err(e) => {
                                problems.push(format!("rule {ri} match {mi}: {e}"));
                                continue;
                            }
                        }
                    } else {
                        let path_type = m
                            .pointer("/path/type")
                            .and_then(Value::as_str)
                            .unwrap_or("PathPrefix");
                        let path = m
                            .pointer("/path/value")
                            .and_then(Value::as_str)
                            .unwrap_or("/");
                        if !matches!(path_type, "PathPrefix" | "Exact") {
                            problems.push(format!(
                                "rule {ri} match {mi}: {path_type} paths are not supported"
                            ));
                            continue;
                        }
                        let methods: Vec<&str> = m
                            .get("method")
                            .and_then(Value::as_str)
                            .into_iter()
                            .collect();
                        (path.to_string(), path_type, methods)
                    };
                    for (hi, host) in hosts.iter().enumerate() {
                        let (ri, mi, hi) = (ri.to_string(), mi.to_string(), hi.to_string());
                        let mut parts = vec![rns, rname, &ri, &mi, &hi];
                        if grpc {
                            parts.insert(0, "grpc");
                        }
                        let name = generated_name(&parts);
                        let mut r = json!({
                            "name": name,
                            "path_prefix": path,
                            "path_exact": path_type == "Exact",
                            "methods": methods,
                            "upstream": upstream,
                            "kubernetes": source,
                        });
                        if let Some(h) = host {
                            r["host"] = json!(h);
                        }
                        if let Some(c) = &canary {
                            r["canary"] = c.clone();
                        }
                        if let Some(m) = &mirror {
                            r["mirror"] = json!({"upstream": m, "percent": 100});
                        }
                        for (k, v) in shape.as_object().into_iter().flatten() {
                            r[k] = v.clone();
                        }
                        match add_route(&mut candidate, &upstreams, r) {
                            Ok(()) => {}
                            Err(e) => problems.push(format!("rule {ri} match {mi}: {e}")),
                        }
                    }
                }
            }
        }
        for i in accepted_parents {
            let conds = &mut status.parents[i].1;
            if !problems.is_empty() && !refs_ok {
                conds.push(Condition::new(
                    "ResolvedRefs",
                    false,
                    refs_reason,
                    problems.join("; "),
                ));
            } else {
                conds.push(Condition::new("ResolvedRefs", true, "ResolvedRefs", ""));
                if !problems.is_empty() {
                    conds[0] = Condition::new(
                        "Accepted",
                        true,
                        "Accepted",
                        format!("taken in part: {}", problems.join("; ")),
                    );
                }
            }
        }
        let statuses = if grpc {
            &mut out.grpc_routes_status
        } else {
            &mut out.routes_status
        };
        statuses.insert((rns.to_string(), rname.to_string()), status);
    }

    for gw in ours {
        let (ns, name) = kube::ns_name(gw);
        let ls = gw.pointer("/spec/listeners").and_then(Value::as_array);
        let mut st = GatewayStatus {
            generation: generation(gw),
            conditions: vec![
                Condition::new("Accepted", true, "Accepted", ""),
                Condition::new("Programmed", true, "Programmed", ""),
            ],
            listeners: Vec::new(),
        };
        for (i, l) in listeners(gw).iter().enumerate() {
            let raw = ls.and_then(|a| a.get(i)).unwrap_or(&Value::Null);
            let n = attached
                .get(&(ns.to_string(), name.to_string(), l.name.to_string()))
                .copied()
                .unwrap_or(0);
            let conds = if !supported_protocol(raw) {
                vec![
                    Condition::new(
                        "Accepted",
                        false,
                        "UnsupportedProtocol",
                        "only HTTP and HTTPS",
                    ),
                    Condition::new("Programmed", false, "Invalid", ""),
                    Condition::new("ResolvedRefs", true, "ResolvedRefs", ""),
                ]
            } else if l.from != "Same" && l.from != "All" {
                vec![
                    Condition::new(
                        "Accepted",
                        true,
                        "Accepted",
                        "allowedRoutes namespace selectors are not supported: no route attaches",
                    ),
                    Condition::new("Programmed", true, "Programmed", ""),
                    Condition::new("ResolvedRefs", true, "ResolvedRefs", ""),
                ]
            } else {
                vec![
                    Condition::new("Accepted", true, "Accepted", ""),
                    Condition::new("Programmed", true, "Programmed", ""),
                    Condition::new("ResolvedRefs", true, "ResolvedRefs", ""),
                ]
            };
            st.listeners.push((l.name.to_string(), n, conds));
        }
        out.gateways.insert((ns.to_string(), name.to_string()), st);
    }

    out.routes = candidate
        .routes
        .into_iter()
        .filter(|r| r.kubernetes.is_some())
        .collect();
    // Only upstreams a route still uses.
    let used: BTreeSet<&str> = out
        .routes
        .iter()
        .flat_map(|r| {
            std::iter::once(r.upstream.as_str())
                .chain(r.canary.as_ref().map(|c| c.upstream.as_str()))
                .chain(r.mirror.as_ref().map(|m| m.upstream.as_str()))
        })
        .collect();
    out.upstreams = upstreams
        .into_values()
        .filter(|u| used.contains(u.name.as_str()))
        .collect();
    out
}

/// Adds a route to `cfg` if, with the upstreams it uses, the config still
/// validates; else leaves `cfg` as it was.
fn add_route(
    cfg: &mut Config,
    upstreams: &BTreeMap<String, UpstreamConfig>,
    r: Value,
) -> Result<(), String> {
    let route: RouteConfig = serde_json::from_value(r).map_err(|e| e.to_string())?;
    let mut needed: Vec<&UpstreamConfig> = std::iter::once(route.upstream.as_str())
        .chain(route.canary.as_ref().map(|c| c.upstream.as_str()))
        .chain(route.mirror.as_ref().map(|m| m.upstream.as_str()))
        .filter(|n| cfg.upstream(n).is_none())
        .filter_map(|n| upstreams.get(n))
        .collect();
    needed.dedup_by_key(|u| u.name.clone());
    let (routes, ups) = (cfg.routes.len(), cfg.upstreams.len());
    cfg.upstreams.extend(needed.into_iter().cloned());
    if cfg.routes.iter().any(|x| {
        x.host == route.host
            && x.path_prefix == route.path_prefix
            && x.path_exact == route.path_exact
            && x.methods == route.methods
    }) {
        cfg.upstreams.truncate(ups);
        return Err(format!(
            "another route already takes {}{}",
            route.host.as_deref().unwrap_or(""),
            route.path_prefix
        ));
    }
    cfg.routes.push(route);
    match cfg.validate() {
        Ok(()) => Ok(()),
        Err(e) => {
            cfg.routes.truncate(routes);
            cfg.upstreams.truncate(ups);
            Err(e.0)
        }
    }
}

/// The upstream for a Service port, made once per sync.
fn service_upstream(
    ns: &str,
    name: &str,
    port: u16,
    source: &str,
    http2: bool,
    upstreams: &mut BTreeMap<String, UpstreamConfig>,
) -> String {
    // A Service a GRPCRoute names is spoken to over HTTP/2 (h2c), so it
    // gets an upstream of its own.
    let kind = if http2 { "grpc" } else { "svc" };
    let uname = generated_name(&[kind, ns, name, &port.to_string()]);
    upstreams.entry(uname.clone()).or_insert_with(|| {
        serde_json::from_value(json!({
            "name": uname,
            "targets": [],
            "http2": http2,
            // EndpointSlices list only ready pods: Kubernetes checks them.
            "health_check_interval_secs": 0,
            "discovery": {
                "kind": "kubernetes",
                "service": name,
                "namespace": ns,
                "port": port.to_string(),
                "refresh_secs": 5,
            },
            "kubernetes": format!("Service {ns}/{name} (from {source})"),
        }))
        .expect("a valid upstream")
    });
    uname
}

/// An upstream with nothing behind it, for routes that only redirect.
fn placeholder_upstream(upstreams: &mut BTreeMap<String, UpstreamConfig>) -> String {
    let uname = format!("{KUBERNETES_PREFIX}redirect-only");
    upstreams.entry(uname.clone()).or_insert_with(|| {
        serde_json::from_value(json!({
            "name": uname,
            "targets": ["127.0.0.1:9"],
            "health_check_interval_secs": 0,
            "dns_refresh_secs": 0,
            "kubernetes": "routes that only redirect",
        }))
        .expect("a valid upstream")
    });
    uname
}

/// Checks one backendRef. `Ok(None)` for weight 0.
fn backend(
    b: &Value,
    rns: &str,
    grants: &[Value],
    source: &str,
    kind: RouteKind,
    upstreams: &mut BTreeMap<String, UpstreamConfig>,
) -> Result<Option<Backend>, (&'static str, String)> {
    let weight = b.get("weight").and_then(Value::as_u64).unwrap_or(1);
    let (ns, name, port) = service_ref(b, rns, grants, kind.kind)?;
    if weight == 0 {
        return Ok(None);
    }
    Ok(Some(Backend {
        upstream: service_upstream(&ns, &name, port, source, kind.grpc, upstreams),
        weight,
    }))
}

/// Which kind of route is being read; GRPCRoutes' upstreams speak HTTP/2.
#[derive(Clone, Copy)]
struct RouteKind {
    kind: &'static str,
    grpc: bool,
}

/// A GRPCRoute match as a path: `/service/method` exactly, `/service/`
/// as a prefix, or every path. Only `Exact` method matches.
pub fn grpc_match(m: &Value) -> Result<(String, bool), String> {
    let Some(method) = m.get("method") else {
        return Ok(("/".into(), false));
    };
    let kind = method
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("Exact");
    if kind != "Exact" {
        return Err(format!("{kind} method matches are not supported"));
    }
    let valid = |v: &str| {
        !v.is_empty()
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    let service = method.get("service").and_then(Value::as_str).unwrap_or("");
    let name = method.get("method").and_then(Value::as_str).unwrap_or("");
    match (service.is_empty(), name.is_empty()) {
        (true, true) => Ok(("/".into(), false)),
        (false, true) if valid(service) => Ok((format!("/{service}/"), false)),
        (false, false) if valid(service) && valid(name) => Ok((format!("/{service}/{name}"), true)),
        (true, false) => Err("a method match without a service is not supported".into()),
        _ => Err("the service or method name is not valid".into()),
    }
}

/// A reference to a Service port: its namespace, name and port, checked.
fn service_ref(
    b: &Value,
    rns: &str,
    grants: &[Value],
    route_kind: &str,
) -> Result<(String, String, u16), (&'static str, String)> {
    let group = s(b, "group");
    let kind = b.get("kind").and_then(Value::as_str).unwrap_or("Service");
    let name = s(b, "name");
    if !group.is_empty() || kind != "Service" {
        return Err((
            "InvalidKind",
            format!("{group}/{kind} {name} is not a Service"),
        ));
    }
    let ns = b.get("namespace").and_then(Value::as_str).unwrap_or(rns);
    if ns != rns && !granted(grants, route_kind, rns, ns, name) {
        return Err((
            "RefNotPermitted",
            format!("no ReferenceGrant in {ns} lets this route use Service {name}"),
        ));
    }
    let port = b
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
        .ok_or((
            "UnsupportedValue",
            format!("Service {ns}/{name} needs a port"),
        ))?;
    Ok((ns.to_string(), name.to_string(), port))
}

fn header_rules(f: &Value) -> Value {
    let mut set = serde_json::Map::new();
    for key in ["set", "add"] {
        for h in f.get(key).and_then(Value::as_array).into_iter().flatten() {
            set.insert(s(h, "name").to_ascii_lowercase(), json!(s(h, "value")));
        }
    }
    let remove: Vec<String> = f
        .get("remove")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_ascii_lowercase))
        .collect();
    json!({"set": set, "remove": remove})
}

/// Applies one rule filter to `shape` (the route fields it sets). Returns
/// the mirror upstream for `RequestMirror`.
fn filter(
    f: &Value,
    shape: &mut Value,
    rns: &str,
    grants: &[Value],
    source: &str,
    kind: RouteKind,
    upstreams: &mut BTreeMap<String, UpstreamConfig>,
) -> Result<Option<String>, String> {
    let t = s(f, "type");
    if kind.grpc && matches!(t, "RequestRedirect" | "URLRewrite") {
        return Err(format!("{t} filters are not part of GRPCRoute"));
    }
    match t {
        "RequestHeaderModifier" => {
            shape["request_headers"] =
                header_rules(f.get("requestHeaderModifier").unwrap_or(&Value::Null));
        }
        "ResponseHeaderModifier" => {
            shape["response_headers"] =
                header_rules(f.get("responseHeaderModifier").unwrap_or(&Value::Null));
        }
        "RequestRedirect" => {
            let r = f.get("requestRedirect").unwrap_or(&Value::Null);
            let path = match r.pointer("/path/type").and_then(Value::as_str) {
                None => "$path".to_string(),
                Some("ReplaceFullPath") => {
                    s(r.get("path").unwrap_or(&Value::Null), "replaceFullPath").to_string()
                }
                Some("ReplacePrefixMatch") => format!(
                    "{}$rest",
                    s(r.get("path").unwrap_or(&Value::Null), "replacePrefixMatch")
                        .trim_end_matches('/')
                ),
                Some(t) => return Err(format!("redirect path type {t} is not supported")),
            };
            let host = s(r, "hostname");
            let scheme = s(r, "scheme");
            let port = r.get("port").and_then(Value::as_u64);
            let to = if host.is_empty() && scheme.is_empty() && port.is_none() {
                path
            } else {
                let scheme = if scheme.is_empty() { "http" } else { scheme };
                let host = if host.is_empty() { "$host" } else { host };
                let port = port.map(|p| format!(":{p}")).unwrap_or_default();
                format!("{scheme}://{host}{port}{path}")
            };
            let status = r.get("statusCode").and_then(Value::as_u64).unwrap_or(302);
            shape["redirect"] = json!({"to": to, "status": status});
        }
        "URLRewrite" => {
            let r = f.get("urlRewrite").unwrap_or(&Value::Null);
            if !s(r, "hostname").is_empty() {
                return Err("URLRewrite hostname is not supported".into());
            }
            match r.pointer("/path/type").and_then(Value::as_str) {
                None => {}
                Some("ReplaceFullPath") => {
                    let to = s(r.get("path").unwrap_or(&Value::Null), "replaceFullPath");
                    shape["rewrite"] = json!({"from": "^.*$", "to": to});
                }
                Some("ReplacePrefixMatch") => {
                    let to = s(r.get("path").unwrap_or(&Value::Null), "replacePrefixMatch")
                        .trim_end_matches('/');
                    shape["strip_prefix"] = json!(true);
                    if !to.is_empty() {
                        shape["rewrite"] = json!({"from": "^/(.*)$", "to": format!("{to}/${{1}}")});
                    }
                }
                Some(t) => return Err(format!("URLRewrite path type {t} is not supported")),
            }
        }
        "RequestMirror" => {
            let r = f.get("requestMirror").unwrap_or(&Value::Null);
            let b = r.get("backendRef").unwrap_or(&Value::Null);
            let (ns, name, port) = service_ref(b, rns, grants, kind.kind).map_err(|e| e.1)?;
            return Ok(Some(service_upstream(
                &ns, &name, port, source, kind.grpc, upstreams,
            )));
        }
        t => return Err(format!("{t} filters are not supported")),
    }
    Ok(None)
}

// -------------------------------------------------------------------- status

fn now_rfc3339() -> String {
    // Kubernetes wants whole seconds, ending in Z.
    let t = crate::access_log::now_rfc3339();
    match t.find('.') {
        Some(dot) => format!("{}Z", &t[..dot]),
        None => t,
    }
}

/// Conditions as JSON, keeping the transition time of any that has not
/// changed since `old`.
fn conditions_json(conds: &[Condition], generation: i64, old: Option<&Value>) -> Value {
    let now = now_rfc3339();
    let olds: Vec<&Value> = old
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    Value::Array(
        conds
            .iter()
            .map(|c| {
                let status = if c.ok { "True" } else { "False" };
                let since = olds
                    .iter()
                    .find(|o| s(o, "type") == c.kind && s(o, "status") == status)
                    .map(|o| s(o, "lastTransitionTime").to_string())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| now.clone());
                json!({
                    "type": c.kind,
                    "status": status,
                    "reason": c.reason,
                    "message": c.message.chars().take(30_000).collect::<String>(),
                    "observedGeneration": generation,
                    "lastTransitionTime": since,
                })
            })
            .collect(),
    )
}

/// The status patches a translation calls for, as (path, patch, whether it
/// differs from what is there), against the objects as read.
pub fn status_patches(t: &Translation, snap: &Snapshot, controller: &str) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    let changed = |old: Option<&Value>, new: &Value| {
        // Compare without transition times, which a rewrite keeps anyway.
        fn strip(v: &Value) -> Value {
            match v {
                Value::Object(m) => Value::Object(
                    m.iter()
                        .filter(|(k, _)| *k != "lastTransitionTime")
                        .map(|(k, v)| (k.clone(), strip(v)))
                        .collect(),
                ),
                Value::Array(a) => Value::Array(a.iter().map(strip).collect()),
                v => v.clone(),
            }
        }
        old.map(strip) != Some(strip(new))
    };
    if let (Some((name, gen_, conds)), Some(class)) = (&t.class, &snap.class) {
        let old = class.pointer("/status/conditions");
        let new = conditions_json(conds, *gen_, old);
        if changed(old, &new) {
            out.push((
                format!("{API}/gatewayclasses/{name}/status"),
                json!({"status": {"conditions": new}}),
            ));
        }
    }
    for ((ns, name), st) in &t.gateways {
        let Some(gw) = snap
            .gateways
            .iter()
            .find(|g| kube::ns_name(g) == (ns.as_str(), name.as_str()))
        else {
            continue;
        };
        let old_status = gw.get("status").unwrap_or(&Value::Null);
        let conds = conditions_json(&st.conditions, st.generation, old_status.get("conditions"));
        let old_listeners: Vec<&Value> = old_status
            .get("listeners")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .collect();
        let listeners: Vec<Value> = st
            .listeners
            .iter()
            .map(|(lname, n, lc)| {
                let old = old_listeners
                    .iter()
                    .find(|o| s(o, "name") == lname)
                    .and_then(|o| o.get("conditions"));
                json!({
                    "name": lname,
                    "attachedRoutes": n,
                    "supportedKinds": [
                        {"group": GROUP, "kind": "HTTPRoute"},
                        {"group": GROUP, "kind": "GRPCRoute"},
                    ],
                    "conditions": conditions_json(lc, st.generation, old),
                })
            })
            .collect();
        let new = json!({"conditions": conds, "listeners": listeners});
        let old = json!({
            "conditions": old_status.get("conditions").cloned().unwrap_or(Value::Null),
            "listeners": old_status.get("listeners").cloned().unwrap_or(Value::Null),
        });
        if changed(Some(&old), &new) {
            out.push((
                format!("{API}/namespaces/{ns}/gateways/{name}/status"),
                json!({"status": new}),
            ));
        }
    }
    let statuses = t
        .routes_status
        .iter()
        .map(|s| (s, &snap.routes, "httproutes"))
        .chain(
            t.grpc_routes_status
                .iter()
                .map(|s| (s, &snap.grpc_routes, "grpcroutes")),
        );
    for (((ns, name), st), objects, plural) in statuses {
        let Some(route) = objects
            .iter()
            .find(|r| kube::ns_name(r) == (ns.as_str(), name.as_str()))
        else {
            continue;
        };
        let old_parents: Vec<&Value> = route
            .pointer("/status/parents")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .collect();
        // Other controllers' entries stay as they are.
        let mut parents: Vec<Value> = old_parents
            .iter()
            .filter(|p| s(p, "controllerName") != controller)
            .map(|p| (*p).clone())
            .collect();
        let ours_before: Vec<&Value> = old_parents
            .iter()
            .filter(|p| s(p, "controllerName") == controller)
            .copied()
            .collect();
        for (pref, conds) in &st.parents {
            let old = ours_before
                .iter()
                .find(|p| p.get("parentRef") == Some(pref))
                .and_then(|p| p.get("conditions"));
            parents.push(json!({
                "parentRef": pref,
                "controllerName": controller,
                "conditions": conditions_json(conds, st.generation, old),
            }));
        }
        let old = route
            .pointer("/status/parents")
            .cloned()
            .unwrap_or(json!([]));
        let new = Value::Array(parents);
        if changed(Some(&old), &new) {
            out.push((
                format!("{API}/namespaces/{ns}/{plural}/{name}/status"),
                json!({"status": {"parents": new}}),
            ));
        }
    }
    out
}

// ------------------------------------------------------------------- service

/// Background service that keeps the routes made from the Gateway API in
/// step with the cluster.
pub struct GatewayController {
    pub shared: Arc<Shared>,
}

#[async_trait]
impl BackgroundService for GatewayController {
    async fn start(&self, mut shutdown: ShutdownWatch) {
        let mut last_error = String::new();
        loop {
            let cfg = self.shared.current().cfg.clone();
            let k = cfg.kubernetes.clone().unwrap_or_default();
            let every = Duration::from_secs(k.sync_secs.max(1));
            if k.gateway_class.is_empty() {
                if cfg.routes.iter().any(|r| {
                    r.kubernetes
                        .as_deref()
                        .is_some_and(|s| s.starts_with("HTTPRoute ") || s.starts_with("GRPCRoute "))
                }) && let Err(e) = self.shared.apply_kubernetes(Vec::new(), Vec::new()).await
                {
                    log::warn!("cannot remove the routes made from the Gateway API: {e}");
                }
            } else {
                match self.sync(&cfg, &k).await {
                    Ok(()) => last_error.clear(),
                    Err(e) => {
                        if e != last_error {
                            log::warn!("Gateway API sync: {e}; keeping the routes it made before");
                        }
                        last_error = e;
                    }
                }
            }
            tokio::select! {
                _ = shutdown.changed() => return,
                _ = tokio::time::sleep(every) => {}
            }
        }
    }
}

impl GatewayController {
    async fn sync(&self, cfg: &Config, k: &KubernetesConfig) -> Result<(), String> {
        let client = Client::shared(Some(k)).map_err(|e| e.to_string())?;
        let class = k.gateway_class.clone();
        let snap = {
            let client = Arc::clone(&client);
            tokio::task::spawn_blocking(move || Snapshot::read(&client, &class))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?
        };
        let t = translate(&snap, k, cfg);
        let now: Vec<&RouteConfig> = cfg
            .routes
            .iter()
            .filter(|r| r.kubernetes.is_some())
            .collect();
        let now_up: Vec<&UpstreamConfig> = cfg
            .upstreams
            .iter()
            .filter(|u| u.kubernetes.is_some())
            .collect();
        if now != t.routes.iter().collect::<Vec<_>>()
            || now_up != t.upstreams.iter().collect::<Vec<_>>()
        {
            let (n, m) = (t.routes.len(), t.upstreams.len());
            self.shared
                .apply_kubernetes(t.routes.clone(), t.upstreams.clone())
                .await
                .map_err(|e| format!("cannot apply the routes: {e}"))?;
            log::info!("Gateway API: {n} routes and {m} upstreams from the cluster");
        }
        if k.write_status {
            let patches = status_patches(&t, &snap, &k.controller_name);
            if !patches.is_empty() {
                let client = Arc::clone(&client);
                tokio::task::spawn_blocking(move || {
                    for (path, patch) in patches {
                        if let Err(e) = client.merge_patch(&path, &patch) {
                            log::warn!("cannot write status at {path}: {e}");
                        }
                    }
                })
                .await
                .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
