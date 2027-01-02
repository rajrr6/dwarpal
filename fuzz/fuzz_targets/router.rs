// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Any request path against a few route prefixes. The router must never
//! panic, a path it accepts must split into the same segments after an
//! upstream percent-decodes it (no hidden `/`, `\`, `.` or `..`), the route
//! it picks must be the longest prefix that matches whatever the case, and
//! stripping that prefix must leave a path it would also accept.

#![no_main]
use dwarpal::config::{AuthMode, RouteConfig};
use dwarpal::router::{RouteMatch, Router, path_problem, strip_path_prefix};
use libfuzzer_sys::fuzz_target;

fn route(name: usize, prefix: &str) -> RouteConfig {
    RouteConfig {
        name: format!("r{name}"),
        path_prefix: prefix.to_string(),
        path_exact: false,
        host: None,
        methods: Vec::new(),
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

/// The prefix as the router keeps it: without a trailing `/`.
fn trimmed(p: &str) -> &str {
    if p.len() > 1 {
        p.trim_end_matches('/')
    } else {
        p
    }
}

/// Does `prefix` match `path` on whole segments, ignoring ASCII case?
fn matches(prefix: &str, path: &str) -> bool {
    let prefix = trimmed(prefix);
    if prefix == "/" {
        return true;
    }
    let (p, q) = (path.as_bytes(), prefix.as_bytes());
    p.len() >= q.len()
        && p[..q.len()].eq_ignore_ascii_case(q)
        && (p.len() == q.len() || p[q.len()] == b'/')
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// Each segment of `path` as an upstream that percent-decodes would see it.
fn decoded_segments(path: &str) -> Vec<Vec<u8>> {
    path[1..]
        .split('/')
        .map(|seg| {
            let b = seg.as_bytes();
            let mut out = Vec::new();
            let mut i = 0;
            while i < b.len() {
                if b[i] == b'%'
                    && let (Some(h), Some(l)) = (
                        b.get(i + 1).copied().and_then(hex),
                        b.get(i + 2).copied().and_then(hex),
                    )
                {
                    out.push(h * 16 + l);
                    i += 3;
                    continue;
                }
                out.push(b[i]);
                i += 1;
            }
            out
        })
        .collect()
}

fuzz_target!(|input: (Vec<String>, String)| {
    let (prefixes, path) = input;
    let _ = path_problem(&path);

    // Prefixes as config validation would accept them.
    let prefixes: Vec<String> = prefixes
        .into_iter()
        .take(6)
        .filter(|p| p.starts_with('/') && path_problem(p).is_none())
        .collect();
    let routes: Vec<RouteConfig> = prefixes
        .iter()
        .enumerate()
        .map(|(i, p)| route(i, p))
        .collect();
    let router = Router::new(&routes);
    let found = router.find("", "GET", &path);

    if path_problem(&path).is_some() {
        return;
    }

    // What the gateway checked is what the upstream will read.
    for seg in decoded_segments(&path) {
        assert!(!seg.contains(&b'/'), "hidden / in {path:?}");
        assert!(!seg.contains(&b'\\'), "hidden \\ in {path:?}");
        assert!(seg != b"." && seg != b"..", "dot segment in {path:?}");
        assert!(!seg.contains(&0), "NUL in {path:?}");
    }

    // The longest matching prefix wins; ties go to the first route.
    let best = prefixes
        .iter()
        .enumerate()
        .filter(|(_, p)| matches(p, &path))
        .max_by(|(i, a), (j, b)| trimmed(a).len().cmp(&trimmed(b).len()).then(j.cmp(i)))
        .map(|(i, _)| i);
    match (found, best) {
        (RouteMatch::Found(i), Some(b)) => {
            assert_eq!(
                trimmed(&prefixes[i]).len(),
                trimmed(&prefixes[b]).len(),
                "{path:?} went to {:?}, not {:?}",
                prefixes[i],
                prefixes[b]
            );
            assert!(matches(&prefixes[i], &path));
            let rest = strip_path_prefix(&prefixes[i], &path);
            assert!(rest.starts_with('/'), "{rest:?}");
            assert_eq!(path_problem(&rest), None, "{path:?} stripped to {rest:?}");
        }
        (RouteMatch::NotFound, None) => {}
        (got, want) => panic!("{path:?}: router said {got:?}, longest match is {want:?}"),
    }
});
