// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Maintenance mode and request termination (a route's
//! `[route.terminate]` and the global `[maintenance]`, Kong's
//! request-termination).
//!
//! A terminated route answers every request itself, without calling its
//! upstream: 503 by default with the gateway's JSON error, or the status,
//! body and content type the config gives, with `retry-after` when
//! `retry_after_secs` is set. Clients in `allow_ips` (the ops team) and
//! requests carrying `allow_header` with its secret value (testers) pass
//! as usual; that header never reaches the upstream.
//!
//! `[maintenance]` with `enabled = true` does the same on every route, or
//! on those it lists. A route's own `[route.terminate]` wins over it.
//! Owners and Admins turn it on and off at runtime with
//! `POST /api/maintenance`, which saves the config and writes the history.
//! The health path, ACME challenges and the admin listener are never
//! terminated: they are answered before a route is found, or elsewhere.
//!
//! What applies to each route is worked out when the config loads, so a
//! route that is not terminated pays one `Option` check per request.

use crate::iplist::Block;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use subtle::ConstantTimeEq;

/// Requests answered by a terminated route, for
/// `dwarpal_terminated_total`.
static TERMINATED: AtomicU64 = AtomicU64::new(0);

/// Requests terminated since the gateway started.
pub fn terminated_total() -> u64 {
    TERMINATED.load(Ordering::Relaxed)
}

/// Largest `body`, in bytes.
pub const MAX_BODY: usize = 64 * 1024;
/// The error code, and the outcome in logs and metrics.
pub const OUTCOME: &str = "terminated";
/// The default answer's message.
pub const MESSAGE: &str = "this service is down for maintenance; try again later";

fn default_status() -> u16 {
    503
}

fn is_503(s: &u16) -> bool {
    *s == 503
}

/// A header that lets a request through: its name, and where its secret
/// value is (a file or `secret:NAME`, never inline).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AllowHeader {
    pub name: String,
    /// Left out of what the admin API shows. A route saved through the
    /// admin API without it keeps the one it had.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value_file: String,
}

/// A route's `[route.terminate]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TerminateConfig {
    #[serde(default = "default_status", skip_serializing_if = "is_503")]
    pub status: u16,
    /// The answer's body. Without it, the gateway's JSON error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// With `body`: its content type. `application/json; charset=utf-8`
    /// when not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    /// Sent as `retry-after`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<u64>,
    /// Client addresses or CIDR blocks that still pass.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_ips: Vec<String>,
    /// A header with a secret value that still passes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_header: Option<AllowHeader>,
}

impl Default for TerminateConfig {
    fn default() -> Self {
        TerminateConfig {
            status: 503,
            body: None,
            content_type: None,
            retry_after_secs: None,
            allow_ips: Vec::new(),
            allow_header: None,
        }
    }
}

/// The global `[maintenance]`: [`TerminateConfig`]'s fields, with
/// `enabled` and `routes`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MaintenanceConfig {
    /// Off unless set; `POST /api/maintenance` sets it.
    #[serde(default)]
    pub enabled: bool,
    /// The routes it applies to. Empty means every route.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<String>,
    #[serde(default = "default_status", skip_serializing_if = "is_503")]
    pub status: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_ips: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_header: Option<AllowHeader>,
}

impl Default for MaintenanceConfig {
    fn default() -> Self {
        MaintenanceConfig {
            enabled: false,
            routes: Vec::new(),
            status: 503,
            body: None,
            content_type: None,
            retry_after_secs: None,
            allow_ips: Vec::new(),
            allow_header: None,
        }
    }
}

impl MaintenanceConfig {
    /// The answer and exceptions, as a route's terminate would have them.
    pub fn rules(&self) -> TerminateConfig {
        TerminateConfig {
            status: self.status,
            body: self.body.clone(),
            content_type: self.content_type.clone(),
            retry_after_secs: self.retry_after_secs,
            allow_ips: self.allow_ips.clone(),
            allow_header: self.allow_header.clone(),
        }
    }
}

/// Header names `allow_header` may not take: framing and hop-by-hop
/// headers, credentials, and headers the gateway reads or sets. The
/// server's API key and consumer headers are checked with the rest of the
/// config.
const RESERVED: &[&str] = &[
    "host",
    "content-length",
    "transfer-encoding",
    "content-type",
    "content-encoding",
    "connection",
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "upgrade",
    "expect",
    "authorization",
    "proxy-authorization",
    "cookie",
    "user-agent",
    "origin",
    "accept-encoding",
    "forwarded",
    "x-forwarded-for",
    "x-forwarded-proto",
    "x-forwarded-host",
    "x-real-ip",
    "x-request-id",
    "traceparent",
    "tracestate",
    "idempotency-key",
    crate::signing::HEADER,
    crate::fastcore::CONSUMER_AUTH_HEADER,
];

/// Checks a `[route.terminate]` or `[maintenance]`; `what` names it.
pub fn check_config(c: &TerminateConfig, what: &str) -> Result<(), String> {
    if !(200..=599).contains(&c.status) {
        return Err(format!("{what} status must be 200 to 599"));
    }
    if c.body.as_ref().is_some_and(|b| b.len() > MAX_BODY) {
        return Err(format!("{what} body may be at most {MAX_BODY} bytes"));
    }
    if let Some(t) = &c.content_type {
        if c.body.is_none() {
            return Err(format!("{what} sets content_type but no body"));
        }
        if t.is_empty() || t.len() > 256 || http::HeaderValue::from_str(t).is_err() {
            return Err(format!("{what} content_type is not a header value"));
        }
    }
    if c.retry_after_secs.is_some_and(|s| s > 7 * 86_400) {
        return Err(format!(
            "{what} retry_after_secs may be at most 604800 (7 days)"
        ));
    }
    for ip in &c.allow_ips {
        Block::parse(ip).map_err(|e| format!("{what} allow_ips: {e}"))?;
    }
    if let Some(h) = &c.allow_header {
        let name = h.name.to_ascii_lowercase();
        if h.name.is_empty() || http::HeaderName::from_bytes(name.as_bytes()).is_err() {
            return Err(format!(
                "{what} allow_header name '{}' is not a header name",
                h.name
            ));
        }
        // The header is kept from every upstream of the routes it covers,
        // so it must not be one the gateway or an upstream relies on
        // (under either spelling, `_` for `-`).
        if RESERVED
            .iter()
            .any(|r| crate::fastcore::eq_hdr(name.as_bytes(), r))
        {
            return Err(format!(
                "{what} allow_header may not be {name}: the gateway or the upstream relies on it"
            ));
        }
        if h.value_file.is_empty() {
            return Err(format!(
                "{what} allow_header needs value_file (a file or secret:NAME; the value is never inline)"
            ));
        }
    }
    Ok(())
}

/// What a terminated route answers, and who still passes.
#[derive(Debug)]
pub struct Terminator {
    pub status: u16,
    /// The configured body and its content type; `None`: the gateway's
    /// JSON error.
    pub body: Option<(Vec<u8>, String)>,
    /// The `retry-after` value.
    pub retry_after: Option<String>,
    allow_ips: Vec<Block>,
    /// The bypass header's name (lower case) and value.
    header: Option<(String, Vec<u8>)>,
}

impl Drop for Terminator {
    fn drop(&mut self) {
        if let Some((_, v)) = &mut self.header {
            v.fill(0);
        }
    }
}

impl Terminator {
    /// Reads the bypass header's value, if any (at least 32 bytes).
    pub fn build(c: &TerminateConfig, what: &str) -> std::io::Result<Terminator> {
        let allow_ips = c
            .allow_ips
            .iter()
            .map(|s| Block::parse(s))
            .collect::<Result<_, _>>()
            .map_err(|e| std::io::Error::other(format!("{what} allow_ips: {e}")))?;
        let header = match &c.allow_header {
            Some(h) => Some((
                h.name.to_ascii_lowercase(),
                crate::signing::load_secret(&h.value_file).map_err(|e| {
                    std::io::Error::other(format!("{what} allow_header value_file: {e}"))
                })?,
            )),
            None => None,
        };
        Ok(Terminator {
            status: c.status,
            body: c.body.as_ref().map(|b| {
                (
                    b.clone().into_bytes(),
                    c.content_type
                        .clone()
                        .unwrap_or_else(|| "application/json; charset=utf-8".into()),
                )
            }),
            retry_after: c.retry_after_secs.map(|s| s.to_string()),
            allow_ips,
            header,
        })
    }

    /// Whether the client's address matters, so the caller can skip
    /// working it out.
    pub fn checks_ip(&self) -> bool {
        !self.allow_ips.is_empty()
    }

    /// The bypass header's name, lower case, which the caller reads from
    /// the request ([`bypass_headers`] keeps it from the upstream).
    pub fn header_name(&self) -> Option<&str> {
        self.header.as_ref().map(|(n, _)| n.as_str())
    }

    /// Whether a request passes: its client is in `allow_ips`, or it
    /// carries the bypass header with the right value (compared in
    /// constant time).
    pub fn lets_through(&self, client: Option<IpAddr>, header: Option<&[u8]>) -> bool {
        if let Some(ip) = client
            && self.allow_ips.iter().any(|b| b.contains(ip))
        {
            return true;
        }
        match (&self.header, header) {
            (Some((_, want)), Some(got)) => bool::from(got.trim_ascii().ct_eq(want)),
            _ => false,
        }
    }

    /// As [`Terminator::lets_through`], the other way round: whether the
    /// request is answered here. Counts it when it is.
    pub fn stops(&self, client: Option<IpAddr>, header: Option<&[u8]>) -> bool {
        let stop = !self.lets_through(client, header);
        if stop {
            TERMINATED.fetch_add(1, Ordering::Relaxed);
        }
        stop
    }

    /// `retry-after`, for the gateway's own error answer.
    pub fn extra(&self) -> Vec<(&'static str, String)> {
        self.retry_after
            .iter()
            .map(|s| ("retry-after", s.clone()))
            .collect()
    }

    /// The headers for a configured body: its content type and
    /// `retry-after`.
    pub fn headers(&self) -> Vec<(String, String)> {
        let mut h = Vec::with_capacity(2);
        if let Some((_, t)) = &self.body {
            h.push(("content-type".to_string(), t.clone()));
        }
        if let Some(s) = &self.retry_after {
            h.push(("retry-after".to_string(), s.clone()));
        }
        h
    }
}

/// What terminates each route, by route index: its own `[route.terminate]`,
/// else `[maintenance]` when it is on and covers the route, else nothing.
pub fn build_all(
    routes: &[crate::config::RouteConfig],
    maintenance: Option<&MaintenanceConfig>,
) -> std::io::Result<Vec<Option<Arc<Terminator>>>> {
    let global = match maintenance.filter(|m| m.enabled) {
        Some(m) => Some(Arc::new(Terminator::build(&m.rules(), "maintenance")?)),
        None => None,
    };
    routes
        .iter()
        .map(|r| match &r.terminate {
            Some(t) => Terminator::build(t, &format!("route '{}' terminate", r.name))
                .map(|t| Some(Arc::new(t))),
            None => Ok(global.clone().filter(|_| {
                let m = maintenance.expect("global is only set with maintenance");
                m.routes.is_empty() || m.routes.contains(&r.name)
            })),
        })
        .collect()
}

/// The bypass header names to keep from each route's upstream, by route
/// index, lower case: the route's own `allow_header` and `[maintenance]`'s,
/// whether or not the route is terminated right now. A tester who keeps
/// sending the header once maintenance is over, or to a route outside
/// `maintenance.routes`, must not hand its secret value to an upstream
/// (which could log it). Turning maintenance on or off rebuilds the
/// runtime, so this follows the config. `None` for a route with neither.
pub fn bypass_headers(
    routes: &[crate::config::RouteConfig],
    maintenance: Option<&MaintenanceConfig>,
) -> Vec<Option<Box<[String]>>> {
    let global = maintenance
        .and_then(|m| m.allow_header.as_ref())
        .map(|h| h.name.to_ascii_lowercase());
    routes
        .iter()
        .map(|r| {
            let own = r
                .terminate
                .as_ref()
                .and_then(|t| t.allow_header.as_ref())
                .map(|h| h.name.to_ascii_lowercase());
            let mut names: Vec<String> = own.into_iter().chain(global.clone()).collect();
            names.dedup();
            (!names.is_empty()).then(|| names.into_boxed_slice())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret_file(tag: &str, value: &str) -> String {
        let p = std::env::temp_dir().join(format!("dwarpal-term-{tag}-{}", std::process::id()));
        std::fs::write(&p, value).unwrap();
        p.display().to_string()
    }

    #[test]
    fn answers_and_exceptions() {
        let value = "a-tester-secret-of-at-least-32-bytes";
        let c = TerminateConfig {
            status: 503,
            body: None,
            content_type: None,
            retry_after_secs: Some(120),
            allow_ips: vec!["10.0.0.0/8".into(), "192.0.2.7".into()],
            allow_header: Some(AllowHeader {
                name: "X-Maintenance-Bypass".into(),
                value_file: secret_file("answers", &format!("{value}\n")),
            }),
        };
        check_config(&c, "t").unwrap();
        let t = Terminator::build(&c, "t").unwrap();
        assert_eq!(t.header_name(), Some("x-maintenance-bypass"));
        assert!(t.checks_ip());
        assert_eq!(t.extra(), [("retry-after", "120".to_string())]);
        assert!(t.body.is_none());
        let ip = |s: &str| Some(s.parse::<IpAddr>().unwrap());
        assert!(t.lets_through(ip("10.1.2.3"), None));
        assert!(t.lets_through(ip("192.0.2.7"), None));
        assert!(!t.lets_through(ip("192.0.2.8"), None));
        assert!(!t.lets_through(None, None));
        assert!(t.lets_through(ip("203.0.113.1"), Some(value.as_bytes())));
        assert!(t.lets_through(None, Some(format!(" {value} ").as_bytes())));
        assert!(!t.lets_through(ip("203.0.113.1"), Some(b"wrong")));
        assert!(!t.lets_through(None, Some(&value.as_bytes()[1..])));

        // A configured body goes with its content type.
        let c = TerminateConfig {
            status: 410,
            body: Some("gone".into()),
            content_type: Some("text/plain".into()),
            ..TerminateConfig::default()
        };
        let t = Terminator::build(&c, "t").unwrap();
        assert_eq!(t.status, 410);
        assert_eq!(t.body, Some((b"gone".to_vec(), "text/plain".into())));
        assert_eq!(
            t.headers(),
            [("content-type".to_string(), "text/plain".to_string())]
        );
        assert!(!t.checks_ip() && t.header_name().is_none());
    }

    #[test]
    fn checks_config() {
        let bad = |c: TerminateConfig, want: &str| {
            let e = check_config(&c, "route 'r' terminate").unwrap_err();
            assert!(e.contains(want), "{e}");
        };
        let d = TerminateConfig::default;
        bad(TerminateConfig { status: 99, ..d() }, "status");
        bad(
            TerminateConfig {
                content_type: Some("text/plain".into()),
                ..d()
            },
            "no body",
        );
        bad(
            TerminateConfig {
                body: Some("x".repeat(MAX_BODY + 1)),
                ..d()
            },
            "body may be",
        );
        bad(
            TerminateConfig {
                allow_ips: vec!["10.0.0.0/99".into()],
                ..d()
            },
            "allow_ips",
        );
        bad(
            TerminateConfig {
                allow_header: Some(AllowHeader {
                    name: "x-bypass".into(),
                    value_file: String::new(),
                }),
                ..d()
            },
            "needs value_file",
        );
        bad(
            TerminateConfig {
                allow_header: Some(AllowHeader {
                    name: "bad header".into(),
                    value_file: "/s".into(),
                }),
                ..d()
            },
            "not a header name",
        );
        for name in [
            "Authorization",
            "connection",
            "x_forwarded_for",
            "user-agent",
            "host",
        ] {
            bad(
                TerminateConfig {
                    allow_header: Some(AllowHeader {
                        name: name.into(),
                        value_file: "/s".into(),
                    }),
                    ..d()
                },
                "relies on it",
            );
        }
        bad(
            TerminateConfig {
                retry_after_secs: Some(604_801),
                ..d()
            },
            "retry_after_secs",
        );
        assert!(check_config(&d(), "t").is_ok());
        // A bypass value under 32 bytes is refused when the config loads.
        let c = TerminateConfig {
            allow_header: Some(AllowHeader {
                name: "x-bypass".into(),
                value_file: secret_file("short", "short"),
            }),
            ..d()
        };
        let e = Terminator::build(&c, "t").unwrap_err().to_string();
        assert!(e.contains("under 32 bytes"), "{e}");
    }

    #[test]
    fn maintenance_covers_its_routes_and_yields_to_a_routes_own() {
        let route = |name: &str, own: bool| {
            let mut r: crate::config::RouteConfig = toml::from_str(&format!(
                "name = \"{name}\"\npath_prefix = \"/{name}\"\nupstream = \"u\""
            ))
            .unwrap();
            if own {
                r.terminate = Some(TerminateConfig {
                    status: 410,
                    ..TerminateConfig::default()
                });
            }
            r
        };
        let routes = [route("a", false), route("b", false), route("c", true)];
        let mut m = MaintenanceConfig {
            routes: vec!["a".into(), "c".into()],
            ..MaintenanceConfig::default()
        };
        // Off: only the route's own.
        let built = build_all(&routes, Some(&m)).unwrap();
        assert!(built[0].is_none() && built[1].is_none());
        assert_eq!(built[2].as_ref().unwrap().status, 410);
        m.enabled = true;
        let built = build_all(&routes, Some(&m)).unwrap();
        assert_eq!(built[0].as_ref().unwrap().status, 503);
        assert!(built[1].is_none());
        assert_eq!(built[2].as_ref().unwrap().status, 410);
        // No routes listed: every route.
        m.routes.clear();
        let built = build_all(&routes, Some(&m)).unwrap();
        assert!(built.iter().all(Option::is_some));
        assert!(build_all(&routes, None).unwrap()[0].is_none());
    }

    #[test]
    fn bypass_headers_are_kept_from_upstreams_whether_or_not_terminated() {
        let header = |name: &str| {
            Some(AllowHeader {
                name: name.into(),
                value_file: "secret:X".into(),
            })
        };
        let mut routes: Vec<crate::config::RouteConfig> = ["a", "b", "c"]
            .iter()
            .map(|n| {
                toml::from_str(&format!(
                    "name = \"{n}\"\npath_prefix = \"/{n}\"\nupstream = \"u\""
                ))
                .unwrap()
            })
            .collect();
        routes[1].terminate = Some(TerminateConfig {
            allow_header: header("X-Tester"),
            ..TerminateConfig::default()
        });
        routes[2].terminate = Some(TerminateConfig {
            allow_header: header("x-ops"),
            ..TerminateConfig::default()
        });
        // Maintenance off and listing only `c`: its header is still kept
        // from every route.
        let m = MaintenanceConfig {
            routes: vec!["c".into()],
            allow_header: header("X-Ops"),
            ..MaintenanceConfig::default()
        };
        let names = bypass_headers(&routes, Some(&m));
        let got = |i: usize| names[i].as_deref().map(<[String]>::to_vec);
        assert_eq!(got(0), Some(vec!["x-ops".to_string()]));
        assert_eq!(got(1), Some(vec!["x-tester".into(), "x-ops".into()]));
        assert_eq!(got(2), Some(vec!["x-ops".to_string()]));
        let names = bypass_headers(&routes, None);
        assert!(names[0].is_none());
        assert_eq!(names[1].as_deref().unwrap(), ["x-tester".to_string()]);
    }
}
