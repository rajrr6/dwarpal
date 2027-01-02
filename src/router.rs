// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Matches a request (host, method, path) to one configured route.

use crate::config::RouteConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
enum HostMatch {
    Any,
    Exact(String),
    /// `*.example.com`, stored as `.example.com`.
    Suffix(String),
}

impl HostMatch {
    fn from_config(h: &Option<String>) -> HostMatch {
        match h.as_deref() {
            None => HostMatch::Any,
            Some(h) if h.starts_with("*.") => HostMatch::Suffix(h[1..].to_ascii_lowercase()),
            Some(h) => HostMatch::Exact(h.to_ascii_lowercase()),
        }
    }

    fn matches(&self, host: &str) -> bool {
        match self {
            HostMatch::Any => true,
            HostMatch::Exact(h) => host == h,
            HostMatch::Suffix(s) => host.len() > s.len() && host.ends_with(s.as_str()),
        }
    }

    /// Higher is more specific, so an exact host beats a wildcard.
    fn rank(&self) -> u8 {
        match self {
            HostMatch::Exact(_) => 2,
            HostMatch::Suffix(_) => 1,
            HostMatch::Any => 0,
        }
    }
}

#[derive(Debug, Clone)]
struct CompiledRoute {
    index: usize,
    host: HostMatch,
    prefix: String,
    /// The path must equal `prefix` (ignoring ASCII case).
    exact: bool,
    methods: Vec<String>,
}

/// What the router decided for one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteMatch {
    /// Index into the config's route list.
    Found(usize),
    /// A route has this path but not this method.
    MethodNotAllowed,
    NotFound,
}

/// Routes sorted from most to least specific.
#[derive(Debug, Clone)]
pub struct Router {
    routes: Vec<CompiledRoute>,
    /// False when no route matches on host, so lookups skip host work.
    uses_hosts: bool,
    /// Positions in `routes`, in order, of the routes a path can match,
    /// by the path's first segment (lower-cased): a route whose prefix
    /// starts with `/seg` can only match a path whose first segment is
    /// `seg`. Routes on `/` (and any other) are in every list and in
    /// `anywhere`. With many routes this saves trying each in turn:
    /// 2,000 routes cost a third of the throughput before
    /// (bench/load/extra.py).
    by_segment: std::collections::HashMap<String, Vec<usize>>,
    anywhere: Vec<usize>,
}

/// The first segment of a path or prefix, lower-cased: `api` for
/// `/api/v1`. `None` for `/` or anything not starting with `/`.
fn first_segment(p: &str) -> Option<String> {
    let rest = p.strip_prefix('/')?;
    let seg = rest.split('/').next().unwrap_or("");
    (!seg.is_empty()).then(|| seg.to_ascii_lowercase())
}

impl Router {
    pub fn new(routes: &[RouteConfig]) -> Router {
        let mut compiled: Vec<CompiledRoute> = routes
            .iter()
            .enumerate()
            .map(|(index, r)| CompiledRoute {
                index,
                host: HostMatch::from_config(&r.host),
                prefix: if r.path_exact {
                    r.path_prefix.clone()
                } else {
                    normalize_prefix(&r.path_prefix)
                },
                exact: r.path_exact,
                methods: r.methods.clone(),
            })
            .collect();
        // Exact host first, then wildcard host, then any host; within each,
        // an exact path beats any prefix, then the longest prefix wins.
        // Ties keep config order.
        compiled.sort_by(|a, b| {
            b.host
                .rank()
                .cmp(&a.host.rank())
                .then(b.exact.cmp(&a.exact))
                .then(b.prefix.len().cmp(&a.prefix.len()))
                .then(a.index.cmp(&b.index))
        });
        let uses_hosts = compiled.iter().any(|r| r.host != HostMatch::Any);
        let mut by_segment: std::collections::HashMap<String, Vec<usize>> =
            std::collections::HashMap::new();
        let mut anywhere = Vec::new();
        for (pos, r) in compiled.iter().enumerate() {
            match first_segment(&r.prefix) {
                Some(seg) => by_segment.entry(seg).or_default().push(pos),
                None => anywhere.push(pos),
            }
        }
        // Each list gets the routes that match anywhere, in their place.
        for list in by_segment.values_mut() {
            list.extend(&anywhere);
            list.sort_unstable();
        }
        Router {
            routes: compiled,
            uses_hosts,
            by_segment,
            anywhere,
        }
    }

    /// `host` may include a port; it is ignored.
    pub fn find(&self, host: &str, method: &str, path: &str) -> RouteMatch {
        let host: std::borrow::Cow<'_, str> = if !self.uses_hosts {
            std::borrow::Cow::Borrowed("")
        } else {
            let h = strip_port(host);
            if h.bytes().any(|b| b.is_ascii_uppercase()) {
                std::borrow::Cow::Owned(h.to_ascii_lowercase())
            } else {
                std::borrow::Cow::Borrowed(h)
            }
        };
        let mut path_matched = false;
        let candidates = first_segment(path)
            .and_then(|seg| self.by_segment.get(&seg))
            .unwrap_or(&self.anywhere);
        for r in candidates.iter().map(|&i| &self.routes[i]) {
            let path_ok = if r.exact {
                path.eq_ignore_ascii_case(&r.prefix)
            } else {
                prefix_matches(&r.prefix, path)
            };
            if !r.host.matches(&host) || !path_ok {
                continue;
            }
            if r.methods.is_empty() || r.methods.iter().any(|m| m == method) {
                return RouteMatch::Found(r.index);
            }
            path_matched = true;
        }
        if path_matched {
            RouteMatch::MethodNotAllowed
        } else {
            RouteMatch::NotFound
        }
    }
}

fn normalize_prefix(p: &str) -> String {
    if p.len() > 1 {
        p.trim_end_matches('/').to_string()
    } else {
        p.to_string()
    }
}

/// Strips `prefix` from the start of `s`, ignoring ASCII case.
fn strip_prefix_ic<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &s[prefix.len()..])
}

/// Matches on whole segments, ignoring ASCII case. Many upstreams route
/// case-insensitively, so `/ADMIN` must reach the same route (and the same
/// auth) as `/admin`.
fn prefix_matches(prefix: &str, path: &str) -> bool {
    if prefix == "/" {
        return true;
    }
    match strip_prefix_ic(path, prefix) {
        Some(rest) => rest.is_empty() || rest.starts_with('/'),
        None => false,
    }
}

/// Why a request path (without its query) is refused before routing, or
/// `None` if it is in canonical form.
///
/// Routing compares the path as sent, and the upstream gets it unchanged.
/// An upstream that decodes `%61`, resolves `..`, merges `//` or drops
/// `;params` could otherwise see a different path than the one the route,
/// and so its auth, was chosen for. Paths that could be read two ways are
/// therefore refused rather than rewritten.
pub fn path_problem(path: &str) -> Option<&'static str> {
    let bytes = path.as_bytes();
    if bytes.first() != Some(&b'/') {
        return Some("the request path must start with /");
    }
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => return Some("the request path must not contain a backslash"),
            b';' => return Some("the request path must not contain path parameters (;)"),
            b if b < 0x21 || b == 0x7f => {
                return Some("the request path must not contain control characters");
            }
            b'%' => {
                let hex = |b: u8| (b as char).to_digit(16);
                let (Some(h), Some(l)) = (
                    bytes.get(i + 1).copied().and_then(hex),
                    bytes.get(i + 2).copied().and_then(hex),
                ) else {
                    return Some("the request path has an invalid percent escape");
                };
                let c = (h * 16 + l) as u8;
                if c == b'/' || c == b'\\' {
                    return Some("the request path must not contain an encoded slash");
                }
                if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~') {
                    return Some(
                        "the request path must not percent-encode letters, digits or - . _ ~",
                    );
                }
                if c < 0x20 || c == 0x7f {
                    return Some("the request path must not contain control characters");
                }
                i += 3;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    let mut segments = path[1..].split('/').peekable();
    while let Some(seg) = segments.next() {
        match seg {
            // A trailing slash is fine; an empty segment elsewhere is `//`.
            "" if segments.peek().is_some() => {
                return Some("the request path must not contain //");
            }
            "." | ".." => return Some("the request path must not contain . or .. segments"),
            _ => {}
        }
    }
    None
}

fn strip_port(host: &str) -> &str {
    // Bracketed IPv6, for example [::1]:8080.
    if let Some(end) = host.find(']') {
        return &host[..=end];
    }
    match host.rsplit_once(':') {
        Some((h, p)) if p.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => host,
    }
}

/// Removes `prefix` from `path_and_query`, keeping a leading `/`.
pub fn strip_path_prefix(prefix: &str, path_and_query: &str) -> String {
    let prefix = normalize_prefix(prefix);
    if prefix == "/" {
        return path_and_query.to_string();
    }
    match strip_prefix_ic(path_and_query, prefix.as_str()) {
        Some("") => "/".to_string(),
        Some(rest) if rest.starts_with('?') => format!("/{rest}"),
        Some(rest) => rest.to_string(),
        None => path_and_query.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AuthMode;

    fn route(name: &str, prefix: &str, host: Option<&str>, methods: &[&str]) -> RouteConfig {
        RouteConfig {
            name: name.into(),
            path_prefix: prefix.into(),
            path_exact: false,
            host: host.map(Into::into),
            methods: methods.iter().map(|m| m.to_string()).collect(),
            upstream: "u".into(),
            strip_prefix: false,
            auth: AuthMode::None,
            jwt_issuers: Vec::new(),
            ext_auth: String::new(),
            oauth_introspection: String::new(),
            rate_limit: None,
            ip_rate_limit: None,
            total_rate_limit: None,
            allow_ips: Vec::new(),
            deny_ips: Vec::new(),
            allow_groups: Vec::new(),
            deny_groups: Vec::new(),
            realm: String::new(),
            forward_credentials: false,
            hmac_validate_body: false,
            clock_skew_secs: None,
            terminate: None,
            bots: None,
            project: String::new(),
            cors: None,
            request_headers: None,
            response_headers: None,
            rewrite: None,
            redirect: None,
            https_only: false,
            max_body_bytes: None,
            compress: None,
            request_transform: None,
            response_transform: None,
            canary: None,
            mirror: None,
            idempotency: None,
            openapi: None,
            cache: None,
            grpc_web: false,
            grpc_json: None,
            kubernetes: None,
        }
    }

    #[test]
    fn many_routes_match_as_one_by_one_would() {
        let mut routes = vec![route("root", "/", None, &[])];
        for i in 0..500 {
            routes.push(route(&format!("r{i}"), &format!("/R{i}/"), None, &[]));
        }
        routes.push(route("deep", "/r7/deep", None, &[]));
        routes.push(route("host", "/", Some("api.example.com"), &[]));
        let r = Router::new(&routes);
        assert_eq!(r.find("", "GET", "/r7"), RouteMatch::Found(8));
        assert_eq!(r.find("", "GET", "/R7/x"), RouteMatch::Found(8));
        assert_eq!(r.find("", "GET", "/r7/deep/x"), RouteMatch::Found(501));
        assert_eq!(r.find("", "GET", "/r499/"), RouteMatch::Found(500));
        assert_eq!(r.find("", "GET", "/r500"), RouteMatch::Found(0));
        assert_eq!(r.find("", "GET", "/"), RouteMatch::Found(0));
        assert_eq!(
            r.find("api.example.com", "GET", "/r7"),
            RouteMatch::Found(502)
        );
    }

    #[test]
    fn exact_paths() {
        let mut exact = route("exact", "/health", None, &[]);
        exact.path_exact = true;
        let r = Router::new(&[route("prefix", "/", None, &[]), exact]);
        assert_eq!(r.find("", "GET", "/health"), RouteMatch::Found(1));
        assert_eq!(r.find("", "GET", "/HEALTH"), RouteMatch::Found(1));
        assert_eq!(r.find("", "GET", "/health/x"), RouteMatch::Found(0));
        assert_eq!(r.find("", "GET", "/health/"), RouteMatch::Found(0));
    }

    #[test]
    fn longest_prefix_wins_on_segment_boundaries() {
        let r = Router::new(&[
            route("root", "/", None, &[]),
            route("users", "/users", None, &[]),
            route("admin", "/users/admin/", None, &[]),
        ]);
        assert_eq!(r.find("x", "GET", "/users"), RouteMatch::Found(1));
        assert_eq!(r.find("x", "GET", "/users/42"), RouteMatch::Found(1));
        assert_eq!(r.find("x", "GET", "/users/admin/x"), RouteMatch::Found(2));
        assert_eq!(r.find("x", "GET", "/usersx"), RouteMatch::Found(0));
        assert_eq!(r.find("x", "GET", "/other"), RouteMatch::Found(0));
    }

    #[test]
    fn no_route_is_not_found() {
        let r = Router::new(&[route("users", "/users", None, &[])]);
        assert_eq!(r.find("x", "GET", "/usersx"), RouteMatch::NotFound);
    }

    #[test]
    fn host_specificity_beats_prefix_length() {
        let r = Router::new(&[
            route("any", "/api/v1", None, &[]),
            route("wild", "/api", Some("*.example.com"), &[]),
            route("exact", "/", Some("pay.example.com"), &[]),
        ]);
        assert_eq!(
            r.find("pay.example.com:443", "GET", "/api/v1"),
            RouteMatch::Found(2)
        );
        assert_eq!(
            r.find("Shop.Example.com", "GET", "/api/v1"),
            RouteMatch::Found(1)
        );
        assert_eq!(
            r.find("example.com", "GET", "/api/v1"),
            RouteMatch::Found(0)
        );
    }

    #[test]
    fn method_filter_and_405() {
        let r = Router::new(&[
            route("read", "/orders", None, &["GET"]),
            route("write", "/orders", None, &["POST", "PUT"]),
        ]);
        assert_eq!(r.find("h", "GET", "/orders/1"), RouteMatch::Found(0));
        assert_eq!(r.find("h", "PUT", "/orders/1"), RouteMatch::Found(1));
        assert_eq!(
            r.find("h", "DELETE", "/orders/1"),
            RouteMatch::MethodNotAllowed
        );
    }

    #[test]
    fn prefixes_match_whatever_the_case() {
        let r = Router::new(&[
            route("site", "/", None, &[]),
            route("admin", "/admin", None, &[]),
        ]);
        for p in ["/admin", "/ADMIN/users", "/Admin/x"] {
            assert_eq!(r.find("h", "GET", p), RouteMatch::Found(1), "{p}");
        }
        assert_eq!(r.find("h", "GET", "/adminx"), RouteMatch::Found(0));
        assert_eq!(strip_path_prefix("/api", "/API/v1?q=1"), "/v1?q=1");
    }

    #[test]
    fn canonical_paths_pass() {
        for p in [
            "/",
            "/admin/users",
            "/users/",
            "/a/b.c/~x_y-z",
            "/files/a%20b",
            "/caf%C3%A9",
            "/q/%3A%40",
            "/.well-known/acme-challenge/abc",
        ] {
            assert_eq!(path_problem(p), None, "{p}");
        }
    }

    #[test]
    fn paths_an_upstream_could_read_differently_are_refused() {
        for p in [
            "/%61dmin/users",
            "/admin%2Fusers",
            "/admin%2fusers",
            "/admin%5Cusers",
            "/%2e%2e/admin",
            "/x/../admin/users",
            "/./admin",
            "/admin/..",
            "//admin/users",
            "/admin//users",
            "/admin;x/users",
            "/admin\\users",
            "/bad%zz",
            "/bad%4",
            "/nul%00",
            "admin",
        ] {
            assert!(path_problem(p).is_some(), "{p} should be refused");
        }
    }

    #[test]
    fn strips_prefix_and_keeps_query() {
        assert_eq!(strip_path_prefix("/users", "/users/42?x=1"), "/42?x=1");
        assert_eq!(strip_path_prefix("/users/", "/users"), "/");
        assert_eq!(strip_path_prefix("/users", "/users?x=1"), "/?x=1");
        assert_eq!(strip_path_prefix("/", "/a"), "/a");
    }

    #[test]
    fn strips_ports_from_hosts() {
        assert_eq!(strip_port("a.b:80"), "a.b");
        assert_eq!(strip_port("[::1]:80"), "[::1]");
        assert_eq!(strip_port("a.b"), "a.b");
    }
}
