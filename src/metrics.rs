// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Prometheus metrics: `GET /metrics` in the text exposition format, on its
//! own listener (`[metrics]`), with no token.
//!
//! Every series comes from counters the gateway keeps anyway (see
//! [`crate::stats`]), so serving metrics costs nothing per request beyond
//! one histogram bucket increment.

use crate::runtime::{Runtime, Shared};
use crate::stats::{LATENCY_BOUNDS, Snapshot};
use async_trait::async_trait;
use http::Response;
use pingora::apps::http_app::ServeHttp;
use pingora::protocols::http::ServerSession;
use std::fmt::Write;
use std::sync::Arc;

/// The content type Prometheus asks for.
pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// Escapes a label value: backslash, double quote and newline.
fn label(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
}

fn header(out: &mut String, name: &str, kind: &str, help: &str) {
    let _ = writeln!(out, "# HELP {name} {help}");
    let _ = writeln!(out, "# TYPE {name} {kind}");
}

/// Adds how many requests looked like each kind of attack.
fn render_attacks(out: &mut String, totals: &[(crate::attacks::Attack, u64)]) {
    header(
        out,
        "dwarpal_attack_requests_total",
        "counter",
        "Requests that attack detection counted as part of an attack, by kind.",
    );
    for (attack, n) in totals {
        let _ = writeln!(
            out,
            "dwarpal_attack_requests_total{{attack=\"{}\"}} {n}",
            attack.as_str()
        );
    }
}

/// Adds Basic sign-ins by result, when Basic users are configured, and
/// requests refused by consumer groups.
fn render_auth(out: &mut String, basic: bool) {
    if basic {
        header(
            out,
            "dwarpal_basic_auth_total",
            "counter",
            "HTTP Basic sign-ins by result: cached, verified (slow hash run), wrong, missing, malformed or busy.",
        );
        for (result, n) in crate::auth::basic_auth_counts() {
            let _ = writeln!(out, "dwarpal_basic_auth_total{{result=\"{result}\"}} {n}");
        }
    }
    header(
        out,
        "dwarpal_group_denied_total",
        "counter",
        "Requests refused by a route's allow_groups or deny_groups.",
    );
    let _ = writeln!(
        out,
        "dwarpal_group_denied_total {}",
        crate::auth::group_denied_total()
    );
}

/// Adds signed requests by result, when HMAC credentials are configured;
/// requests refused by bot rules, when a route has any; and requests
/// answered by terminated routes, when any route is or can be.
fn render_plugins(out: &mut String, rt: &Runtime) {
    if !rt.hmac.is_empty() {
        header(
            out,
            "dwarpal_hmac_auth_total",
            "counter",
            "Signed requests (auth = \"hmac\") by result: ok, missing, malformed, unknown_key, bad_algorithm, stale, bad_signature, replayed, bad_digest or busy.",
        );
        for (result, n) in crate::hmacauth::counts() {
            let _ = writeln!(out, "dwarpal_hmac_auth_total{{result=\"{result}\"}} {n}");
        }
    }
    if rt.bots.iter().any(Option::is_some) {
        header(
            out,
            "dwarpal_bot_blocked_total",
            "counter",
            "Requests refused by a route's bot rules, by reason: deny (the route's list), known (the built-in list) or empty (no user-agent).",
        );
        for (reason, n) in crate::bots::counts() {
            let _ = writeln!(out, "dwarpal_bot_blocked_total{{reason=\"{reason}\"}} {n}");
        }
    }
    if rt.cfg.maintenance.is_some() || rt.cfg.routes.iter().any(|r| r.terminate.is_some()) {
        header(
            out,
            "dwarpal_terminated_total",
            "counter",
            "Requests answered by the gateway for a terminated route or maintenance mode, without their upstream.",
        );
        let _ = writeln!(
            out,
            "dwarpal_terminated_total {}",
            crate::terminate::terminated_total()
        );
    }
}

/// Adds whether each alert rule is firing. Nothing without rules.
fn render_alerts(out: &mut String, rules: &[(String, bool)]) {
    if rules.is_empty() {
        return;
    }
    header(
        out,
        "dwarpal_alert_firing",
        "gauge",
        "1 while the alert rule is firing, else 0.",
    );
    for (rule, firing) in rules {
        let _ = writeln!(
            out,
            "dwarpal_alert_firing{{rule=\"{}\"}} {}",
            label(rule),
            u8::from(*firing)
        );
    }
}

/// Adds each reliability target's objective, budget left, burn rates and
/// warnings. Nothing without targets.
pub fn render_slo(out: &mut String, targets: &[crate::slo::TargetStatus]) {
    if targets.is_empty() {
        return;
    }
    header(
        out,
        "dwarpal_slo_objective_ratio",
        "gauge",
        "Share of requests a reliability target wants good, such as 0.999.",
    );
    for t in targets {
        let _ = writeln!(
            out,
            "dwarpal_slo_objective_ratio{{target=\"{}\"}} {}",
            label(&t.target.name),
            t.target.objective / 100.0
        );
    }
    header(
        out,
        "dwarpal_slo_error_budget_remaining_ratio",
        "gauge",
        "Share of the error budget left over the target's window; below 0 once overspent.",
    );
    for t in targets {
        if let Some(r) = t.budget_remaining {
            let _ = writeln!(
                out,
                "dwarpal_slo_error_budget_remaining_ratio{{target=\"{}\"}} {}",
                label(&t.target.name),
                r / 100.0
            );
        }
    }
    header(
        out,
        "dwarpal_slo_burn_rate",
        "gauge",
        "How fast the error budget is used over a window; 1 uses it exactly over the target's window.",
    );
    for t in targets {
        for (w, b) in &t.burn {
            if let Some(b) = b {
                let _ = writeln!(
                    out,
                    "dwarpal_slo_burn_rate{{target=\"{}\",window=\"{w}\"}} {b}",
                    label(&t.target.name)
                );
            }
        }
    }
    header(
        out,
        "dwarpal_slo_warning",
        "gauge",
        "1 while a reliability warning (fast_burn, slow_burn, budget_exhausted) is firing, else 0.",
    );
    for t in targets {
        for w in crate::slo::Warning::ALL {
            let _ = writeln!(
                out,
                "dwarpal_slo_warning{{target=\"{}\",warning=\"{}\"}} {}",
                label(&t.target.name),
                w.as_str(),
                u8::from(t.firing.contains_key(&w))
            );
        }
    }
}

/// Renders every metric. `engine` names the proxy engine; `in_flight` is
/// the number of requests being served, where the engine counts them.
pub fn render(rt: &Runtime, snap: &Snapshot, engine: &str, in_flight: Option<u64>) -> String {
    let mut out = String::with_capacity(4096);

    header(
        &mut out,
        "dwarpal_build_info",
        "gauge",
        "Version and engine of this gateway.",
    );
    let _ = writeln!(
        out,
        "dwarpal_build_info{{version=\"{}\",engine=\"{}\"}} 1",
        label(env!("CARGO_PKG_VERSION")),
        label(engine)
    );
    header(
        &mut out,
        "dwarpal_uptime_seconds",
        "gauge",
        "Seconds since the gateway started.",
    );
    let _ = writeln!(out, "dwarpal_uptime_seconds {}", snap.uptime_secs);
    if let Some(n) = in_flight {
        header(
            &mut out,
            "dwarpal_requests_in_flight",
            "gauge",
            "Requests being served now.",
        );
        let _ = writeln!(out, "dwarpal_requests_in_flight {n}");
    }

    header(
        &mut out,
        "dwarpal_requests_total",
        "counter",
        "Requests by route and status class; route \"(no route)\" matched none.",
    );
    for r in &snap.routes {
        let route = label(&r.route);
        for (class, n) in [
            ("2xx", r.status_2xx),
            ("3xx", r.status_3xx),
            ("4xx", r.status_4xx),
            ("5xx", r.status_5xx),
        ] {
            let _ = writeln!(
                out,
                "dwarpal_requests_total{{route=\"{route}\",code=\"{class}\"}} {n}"
            );
        }
    }
    for (name, help, pick) in [
        (
            "dwarpal_rate_limited_total",
            "Requests refused by a rate limit.",
            (|r: &crate::stats::RouteSnapshot| r.rate_limited) as fn(&_) -> u64,
        ),
        (
            "dwarpal_auth_failed_total",
            "Requests refused for a missing, wrong or out-of-scope API key, token, certificate or password, or by a route's consumer groups.",
            |r| r.auth_failed,
        ),
        (
            "dwarpal_upstream_errors_total",
            "Requests that failed because the upstream did not answer properly.",
            |r| r.upstream_errors,
        ),
    ] {
        header(&mut out, name, "counter", help);
        for r in &snap.routes {
            let _ = writeln!(out, "{name}{{route=\"{}\"}} {}", label(&r.route), pick(r));
        }
    }

    header(
        &mut out,
        "dwarpal_request_duration_seconds",
        "histogram",
        "Time from the request head to the end of the response, by route.",
    );
    for r in &snap.routes {
        let route = label(&r.route);
        let mut cumulative = 0;
        for (i, bound) in LATENCY_BOUNDS.iter().enumerate() {
            cumulative += r.latency.get(i).copied().unwrap_or(0);
            let _ = writeln!(
                out,
                "dwarpal_request_duration_seconds_bucket{{route=\"{route}\",le=\"{bound}\"}} {cumulative}"
            );
        }
        let _ = writeln!(
            out,
            "dwarpal_request_duration_seconds_bucket{{route=\"{route}\",le=\"+Inf\"}} {}",
            r.requests
        );
        let _ = writeln!(
            out,
            "dwarpal_request_duration_seconds_sum{{route=\"{route}\"}} {}",
            r.total_micros as f64 / 1e6
        );
        let _ = writeln!(
            out,
            "dwarpal_request_duration_seconds_count{{route=\"{route}\"}} {}",
            r.requests
        );
    }

    render_ext_auth(&mut out, &rt.ext_auth);
    render_oauth_introspection(&mut out, &rt.oauth_introspection);
    crate::transform::render_metrics(&mut out, &rt.cfg.routes, &rt.transforms);

    header(
        &mut out,
        "dwarpal_upstream_target_healthy",
        "gauge",
        "1 when the target passes its health check (or checks are off), else 0.",
    );
    for u in rt.health() {
        for t in &u.targets {
            let _ = writeln!(
                out,
                "dwarpal_upstream_target_healthy{{upstream=\"{}\",target=\"{}\"}} {}",
                label(&u.upstream),
                label(&t.address),
                u8::from(t.healthy)
            );
        }
    }
    render_auth(&mut out, !rt.basic.is_empty());
    render_plugins(&mut out, rt);
    if let Some((exported, failed, dropped)) = crate::otel::counts() {
        header(
            &mut out,
            "dwarpal_trace_spans_total",
            "counter",
            "Trace spans by what became of them: sent to the collector, refused or not reached, or dropped because the queue was full.",
        );
        for (result, n) in [
            ("exported", exported),
            ("failed", failed),
            ("dropped", dropped),
        ] {
            let _ = writeln!(out, "dwarpal_trace_spans_total{{result=\"{result}\"}} {n}");
        }
    }
    if !rt.log_sinks.is_empty() {
        render_log_sinks(&mut out, rt.log_sinks.counts());
    }
    out
}

/// Adds each `[[ext_auth]]` service's answers and call latency. Nothing
/// without services.
fn render_ext_auth(out: &mut String, services: &[Arc<crate::extauth::Service>]) {
    use std::sync::atomic::Ordering::Relaxed;
    if services.is_empty() {
        return;
    }
    for (name, help, pick) in [
        (
            "dwarpal_ext_auth_allowed_total",
            "Requests an external authorization service let through (cached answers included).",
            (|c: &crate::extauth::Counters| c.allowed.load(Relaxed)) as fn(&_) -> u64,
        ),
        (
            "dwarpal_ext_auth_denied_total",
            "Requests an external authorization service refused (cached answers included).",
            |c| c.denied.load(Relaxed),
        ),
        (
            "dwarpal_ext_auth_errors_total",
            "Calls to an external authorization service that failed, timed out or got an unreadable answer.",
            |c| c.errors.load(Relaxed),
        ),
        (
            "dwarpal_ext_auth_cache_hits_total",
            "Requests answered from an external authorization service's cache.",
            |c| c.cache_hits.load(Relaxed),
        ),
    ] {
        header(out, name, "counter", help);
        for s in services {
            let _ = writeln!(
                out,
                "{name}{{service=\"{}\"}} {}",
                label(s.name()),
                pick(&s.counters)
            );
        }
    }
    header(
        out,
        "dwarpal_ext_auth_duration_seconds",
        "histogram",
        "Time an external authorization service took to answer, by service.",
    );
    for s in services {
        let c = &s.counters;
        service_latency(
            out,
            "dwarpal_ext_auth_duration_seconds",
            s.name(),
            &c.latency,
            c.calls.load(Relaxed),
            c.latency_micros.load(Relaxed),
        );
    }
}

/// One service's rows of a latency histogram: `latency` holds calls per
/// `LATENCY_BOUNDS` bucket, not cumulative.
fn service_latency(
    out: &mut String,
    metric: &str,
    service: &str,
    latency: &[std::sync::atomic::AtomicU64],
    calls: u64,
    micros: u64,
) {
    use std::sync::atomic::Ordering::Relaxed;
    let name = label(service);
    let mut cumulative = 0;
    for (i, bound) in LATENCY_BOUNDS.iter().enumerate() {
        cumulative += latency[i].load(Relaxed);
        let _ = writeln!(
            out,
            "{metric}_bucket{{service=\"{name}\",le=\"{bound}\"}} {cumulative}"
        );
    }
    let _ = writeln!(
        out,
        "{metric}_bucket{{service=\"{name}\",le=\"+Inf\"}} {calls}"
    );
    let _ = writeln!(
        out,
        "{metric}_sum{{service=\"{name}\"}} {}",
        micros as f64 / 1e6
    );
    let _ = writeln!(out, "{metric}_count{{service=\"{name}\"}} {calls}");
}

/// Adds each `[[oauth_introspection]]` endpoint's answers and call
/// latency. Nothing without endpoints.
fn render_oauth_introspection(out: &mut String, services: &[Arc<crate::introspect::Service>]) {
    use std::sync::atomic::Ordering::Relaxed;
    if services.is_empty() {
        return;
    }
    for (name, help, pick) in [
        (
            "dwarpal_oauth_introspection_active_total",
            "Requests let through with an active token that passed every check (cached answers included).",
            (|c: &crate::introspect::Counters| c.active.load(Relaxed)) as fn(&_) -> u64,
        ),
        (
            "dwarpal_oauth_introspection_inactive_total",
            "Requests refused because the token was inactive, expired, not yet valid, for another audience or short of a scope (cached answers included).",
            |c| c.inactive.load(Relaxed),
        ),
        (
            "dwarpal_oauth_introspection_errors_total",
            "Calls to an introspection endpoint that failed, timed out or got an unusable answer (each a 503).",
            |c| c.errors.load(Relaxed),
        ),
        (
            "dwarpal_oauth_introspection_cache_hits_total",
            "Requests answered from an introspection endpoint's cache.",
            |c| c.cache_hits.load(Relaxed),
        ),
    ] {
        header(out, name, "counter", help);
        for s in services {
            let _ = writeln!(
                out,
                "{name}{{service=\"{}\"}} {}",
                label(s.name()),
                pick(&s.counters)
            );
        }
    }
    header(
        out,
        "dwarpal_oauth_introspection_duration_seconds",
        "histogram",
        "Time an introspection endpoint took to answer, by endpoint.",
    );
    for s in services {
        let c = &s.counters;
        service_latency(
            out,
            "dwarpal_oauth_introspection_duration_seconds",
            s.name(),
            &c.latency,
            c.calls.load(Relaxed),
            c.latency_micros.load(Relaxed),
        );
    }
}

/// Adds each log sink's entries sent and dropped, and its failed sends.
fn render_log_sinks<'a>(out: &mut String, counts: impl Iterator<Item = (&'a str, u64, u64, u64)>) {
    let counts: Vec<_> = counts.collect();
    for (name, help, pick) in [
        (
            "dwarpal_log_sink_entries_sent_total",
            "Access log entries a log sink took.",
            (|c: &(&str, u64, u64, u64)| c.1) as fn(&_) -> u64,
        ),
        (
            "dwarpal_log_sink_entries_dropped_total",
            "Access log entries dropped: the sink's queue was full, or every try to send them failed.",
            |c| c.2,
        ),
        (
            "dwarpal_log_sink_send_errors_total",
            "Sends to a log sink that failed, each try counted.",
            |c| c.3,
        ),
    ] {
        header(out, name, "counter", help);
        for c in &counts {
            let _ = writeln!(out, "{name}{{sink=\"{}\"}} {}", label(c.0), pick(c));
        }
    }
}

/// Serves `GET /metrics`; everything else is 404.
pub struct MetricsApp {
    shared: Arc<Shared>,
    engine: &'static str,
    in_flight: Option<fn() -> u64>,
}

impl MetricsApp {
    pub fn new(shared: Arc<Shared>, engine: &'static str, in_flight: Option<fn() -> u64>) -> Self {
        MetricsApp {
            shared,
            engine,
            in_flight,
        }
    }
}

#[async_trait]
impl ServeHttp for MetricsApp {
    async fn response(&self, session: &mut ServerSession) -> Response<Vec<u8>> {
        let req = session.req_header();
        let (status, ctype, body) =
            if req.method == http::Method::GET && req.uri.path() == "/metrics" {
                let rt = self.shared.current();
                let snap = self.shared.stats.snapshot();
                let mut text = render(&rt, &snap, self.engine, self.in_flight.map(|f| f()));
                render_alerts(&mut text, &self.shared.alerts.firing());
                render_slo(&mut text, &self.shared.slo.targets());
                if rt.attacks_anywhere() {
                    render_attacks(&mut text, &self.shared.attacks.totals());
                    header(
                        &mut text,
                        "dwarpal_attack_blocked_clients",
                        "gauge",
                        "Client addresses blocked after an attack, now.",
                    );
                    let _ = writeln!(
                        text,
                        "dwarpal_attack_blocked_clients {}",
                        self.shared.attacks.blocked_now()
                    );
                }
                (200, CONTENT_TYPE, text.into_bytes())
            } else {
                (404, "text/plain", b"not found\n".to_vec())
            };
        Response::builder()
            .status(status)
            .header("content-type", ctype)
            .header("content-length", body.len())
            .body(body)
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alert_rules_are_a_gauge() {
        let mut out = String::new();
        render_alerts(&mut out, &[]);
        assert!(out.is_empty());
        render_alerts(&mut out, &[("a".into(), true), ("b".into(), false)]);
        assert!(out.contains("dwarpal_alert_firing{rule=\"a\"} 1\n"));
        assert!(out.contains("dwarpal_alert_firing{rule=\"b\"} 0\n"));
    }
    use crate::config::Config;
    use crate::stats::{Event, Stats};

    #[test]
    fn log_sinks_are_counters_by_sink() {
        let mut out = String::new();
        render_log_sinks(&mut out, [("a", 5, 1, 2), ("b\"x", 0, 0, 0)].into_iter());
        for line in [
            "# TYPE dwarpal_log_sink_entries_sent_total counter\n",
            "dwarpal_log_sink_entries_sent_total{sink=\"a\"} 5\n",
            "dwarpal_log_sink_entries_dropped_total{sink=\"a\"} 1\n",
            "dwarpal_log_sink_send_errors_total{sink=\"a\"} 2\n",
            "dwarpal_log_sink_entries_sent_total{sink=\"b\\\"x\"} 0\n",
        ] {
            assert!(out.contains(line), "missing {line}\n{out}");
        }
        // Without sinks, nothing.
        let text = render(&runtime(), &Stats::new().snapshot(), "core", None);
        assert!(!text.contains("dwarpal_log_sink"));
    }

    fn runtime() -> Runtime {
        let cfg = Config::from_toml(
            r#"
[server]
listen = "127.0.0.1:1"

[[upstream]]
name = "users"
targets = ["127.0.0.1:2"]
health_check_interval_secs = 0

[[route]]
name = "users"
path_prefix = "/users"
upstream = "users"
"#,
        )
        .unwrap();
        Runtime::build(cfg).unwrap()
    }

    fn event(route: Option<&str>, status: u16, ms: f64, outcome: &str) -> Event<'static> {
        let outcome: &'static str = Box::leak(outcome.to_string().into_boxed_str());
        let route = route.map(|r| &*Box::leak(r.to_string().into_boxed_str()));
        Event {
            ts_ms: 0,
            request_id: "id",
            method: "GET",
            path: "/users",
            route,
            consumer: None,
            by_key: false,
            status,
            duration_ms: ms,
            outcome,
        }
    }

    #[test]
    fn renders_counters_and_a_cumulative_histogram() {
        let stats = Stats::new();
        stats.record(event(Some("users"), 200, 0.3, "proxied"));
        stats.record(event(Some("users"), 200, 3.0, "proxied"));
        stats.record(event(Some("users"), 429, 0.1, "rate_limited"));
        stats.record(event(Some("users"), 502, 20_000.0, "upstream_error"));
        stats.record(event(None, 404, 0.1, "no_route"));
        let text = render(&runtime(), &stats.snapshot(), "core", Some(2));

        for line in [
            "dwarpal_build_info{version=\"",
            "dwarpal_requests_in_flight 2",
            "dwarpal_requests_total{route=\"users\",code=\"2xx\"} 2",
            "dwarpal_requests_total{route=\"users\",code=\"4xx\"} 1",
            "dwarpal_requests_total{route=\"users\",code=\"5xx\"} 1",
            "dwarpal_requests_total{route=\"(no route)\",code=\"4xx\"} 1",
            "dwarpal_rate_limited_total{route=\"users\"} 1",
            "dwarpal_upstream_errors_total{route=\"users\"} 1",
            // 0.1 ms and 0.3 ms are under 0.5 ms; 3 ms is under 5 ms; 20 s
            // is past every bound.
            "dwarpal_request_duration_seconds_bucket{route=\"users\",le=\"0.0005\"} 2",
            "dwarpal_request_duration_seconds_bucket{route=\"users\",le=\"0.005\"} 3",
            "dwarpal_request_duration_seconds_bucket{route=\"users\",le=\"10\"} 3",
            "dwarpal_request_duration_seconds_bucket{route=\"users\",le=\"+Inf\"} 4",
            "dwarpal_request_duration_seconds_count{route=\"users\"} 4",
            "dwarpal_upstream_target_healthy{upstream=\"users\",target=\"127.0.0.1:2\"} 1",
        ] {
            assert!(text.contains(line), "missing {line}\n{text}");
        }
        // Every non-comment line is `name{labels} value` or `name value`.
        for l in text.lines().filter(|l| !l.starts_with('#')) {
            let (series, value) = l.rsplit_once(' ').unwrap();
            assert!(value.parse::<f64>().is_ok(), "{l}");
            assert!(series.starts_with("dwarpal_"), "{l}");
        }
    }

    #[test]
    fn renders_ext_auth_counts_and_latency() {
        use std::sync::atomic::Ordering::Relaxed;
        let cfg = Config::from_toml(
            "[server]\nlisten = \"127.0.0.1:1\"\n\n[[ext_auth]]\nname = \"idp\"\nurl = \"http://127.0.0.1:9/\"\n",
        )
        .unwrap();
        let rt = Runtime::build(cfg).unwrap();
        let c = &rt.ext_auth[0].counters;
        c.allowed.fetch_add(3, Relaxed);
        c.denied.fetch_add(2, Relaxed);
        c.errors.fetch_add(1, Relaxed);
        c.latency[1].fetch_add(4, Relaxed);
        c.calls.fetch_add(4, Relaxed);
        c.latency_micros.fetch_add(2_000, Relaxed);
        let text = render(&rt, &Stats::new().snapshot(), "core", None);
        for line in [
            "dwarpal_ext_auth_allowed_total{service=\"idp\"} 3",
            "dwarpal_ext_auth_denied_total{service=\"idp\"} 2",
            "dwarpal_ext_auth_errors_total{service=\"idp\"} 1",
            "dwarpal_ext_auth_cache_hits_total{service=\"idp\"} 0",
            "dwarpal_ext_auth_duration_seconds_bucket{service=\"idp\",le=\"0.0005\"} 0",
            "dwarpal_ext_auth_duration_seconds_bucket{service=\"idp\",le=\"0.001\"} 4",
            "dwarpal_ext_auth_duration_seconds_bucket{service=\"idp\",le=\"+Inf\"} 4",
            "dwarpal_ext_auth_duration_seconds_sum{service=\"idp\"} 0.002",
            "dwarpal_ext_auth_duration_seconds_count{service=\"idp\"} 4",
        ] {
            assert!(text.contains(line), "missing {line}\n{text}");
        }
        // Counts carry over a reload.
        let (again, _) = Runtime::build_reusing(rt.cfg.clone(), Some(&rt)).unwrap();
        assert_eq!(again.ext_auth[0].counters.allowed.load(Relaxed), 3);
        assert!(!render(&runtime(), &Stats::new().snapshot(), "core", None).contains("ext_auth"));
    }

    #[test]
    fn renders_oauth_introspection_counts_and_latency() {
        use std::sync::atomic::Ordering::Relaxed;
        let secret =
            std::env::temp_dir().join(format!("dwarpal-metrics-oauth-{}", std::process::id()));
        std::fs::write(&secret, "s").unwrap();
        let cfg = Config::from_toml(&format!(
            "[server]\nlisten = \"127.0.0.1:1\"\n\n[[oauth_introspection]]\nname = \"kc\"\nurl = \"http://127.0.0.1:9/\"\nclient_id = \"gw\"\nclient_secret_file = \"{}\"\n",
            secret.display()
        ))
        .unwrap();
        let rt = Runtime::build(cfg).unwrap();
        let _ = std::fs::remove_file(&secret);
        let c = &rt.oauth_introspection[0].counters;
        c.active.fetch_add(3, Relaxed);
        c.inactive.fetch_add(2, Relaxed);
        c.errors.fetch_add(1, Relaxed);
        c.cache_hits.fetch_add(5, Relaxed);
        c.latency[1].fetch_add(4, Relaxed);
        c.calls.fetch_add(4, Relaxed);
        c.latency_micros.fetch_add(2_000, Relaxed);
        let text = render(&rt, &Stats::new().snapshot(), "core", None);
        for line in [
            "dwarpal_oauth_introspection_active_total{service=\"kc\"} 3",
            "dwarpal_oauth_introspection_inactive_total{service=\"kc\"} 2",
            "dwarpal_oauth_introspection_errors_total{service=\"kc\"} 1",
            "dwarpal_oauth_introspection_cache_hits_total{service=\"kc\"} 5",
            "dwarpal_oauth_introspection_duration_seconds_bucket{service=\"kc\",le=\"0.0005\"} 0",
            "dwarpal_oauth_introspection_duration_seconds_bucket{service=\"kc\",le=\"0.001\"} 4",
            "dwarpal_oauth_introspection_duration_seconds_bucket{service=\"kc\",le=\"+Inf\"} 4",
            "dwarpal_oauth_introspection_duration_seconds_sum{service=\"kc\"} 0.002",
            "dwarpal_oauth_introspection_duration_seconds_count{service=\"kc\"} 4",
        ] {
            assert!(text.contains(line), "missing {line}\n{text}");
        }
        assert!(!render(&runtime(), &Stats::new().snapshot(), "core", None).contains("oauth"));
    }

    #[test]
    fn escapes_label_values() {
        assert_eq!(label("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
    }
}
