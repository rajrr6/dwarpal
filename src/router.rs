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
}

impl Router {
    pub fn new(routes: &[RouteConfig]) -> Router {
        let mut compiled: Vec<CompiledRoute> = routes
            .iter()
            .enumerate()
            .map(|(index, r)| CompiledRoute {
                index,
                host: HostMatch::from_config(&r.host),
                prefix: normalize_prefix(&r.path_prefix),
                methods: r.methods.clone(),
            })
            .collect();
        // Exact host first, then wildcard host, then any host; within each,
        // the longest prefix wins. Ties keep config order.
        compiled.sort_by(|a, b| {
            b.host
                .rank()
                .cmp(&a.host.rank())
                .then(b.prefix.len().cmp(&a.prefix.len()))
                .then(a.index.cmp(&b.index))
        });
        let uses_hosts = compiled.iter().any(|r| r.host != HostMatch::Any);
        Router {
            routes: compiled,
            uses_hosts,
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
        for r in &self.routes {
            if !r.host.matches(&host) || !prefix_matches(&r.prefix, path) {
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

fn prefix_matches(prefix: &str, path: &str) -> bool {
    if prefix == "/" {
        return true;
    }
    match path.strip_prefix(prefix) {
        Some(rest) => rest.is_empty() || rest.starts_with('/'),
        None => false,
    }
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
    match path_and_query.strip_prefix(prefix.as_str()) {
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
            host: host.map(Into::into),
            methods: methods.iter().map(|m| m.to_string()).collect(),
            upstream: "u".into(),
            strip_prefix: false,
            auth: AuthMode::None,
            rate_limit: None,
        }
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
