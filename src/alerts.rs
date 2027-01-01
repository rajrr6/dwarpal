// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Alerts: rules on the gateway's own traffic counters and upstream health,
//! checked on an interval. When a rule starts or stops firing the gateway
//! logs an `alert` line, keeps it for the dashboard and, with
//! `[alerts.email]`, sends an email.
//!
//! Counts and rates are taken over each rule's window from snapshots of the
//! counters in [`crate::stats`], so checking costs nothing on the request
//! path. The counters reset on restart, and so do the alerts' windows.

use crate::config::{AlertEmailConfig, AlertMetric, AlertRule, AlertsConfig, MAX_ALERT_WINDOW};
use crate::runtime::{Shared, UpstreamHealth};
use crate::smtp;
use crate::stats::{LATENCY_BOUNDS, Snapshot};
use async_trait::async_trait;
use pingora::server::ShutdownWatch;
use pingora::services::background::BackgroundService;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How many alert events the dashboard can show.
pub const HISTORY_LIMIT: usize = 100;

/// One route's counters at one moment.
#[derive(Debug, Clone, Default, PartialEq)]
struct Totals {
    requests: u64,
    s4xx: u64,
    s5xx: u64,
    rate_limited: u64,
    auth_failed: u64,
    upstream_errors: u64,
    latency: Vec<u64>,
}

impl Totals {
    fn add(&mut self, o: &Totals) {
        self.requests += o.requests;
        self.s4xx += o.s4xx;
        self.s5xx += o.s5xx;
        self.rate_limited += o.rate_limited;
        self.auth_failed += o.auth_failed;
        self.upstream_errors += o.upstream_errors;
        if self.latency.len() < o.latency.len() {
            self.latency.resize(o.latency.len(), 0);
        }
        for (a, b) in self.latency.iter_mut().zip(&o.latency) {
            *a += b;
        }
    }

    /// What happened between `older` and `self`.
    fn since(&self, older: &Totals) -> Totals {
        Totals {
            requests: self.requests.saturating_sub(older.requests),
            s4xx: self.s4xx.saturating_sub(older.s4xx),
            s5xx: self.s5xx.saturating_sub(older.s5xx),
            rate_limited: self.rate_limited.saturating_sub(older.rate_limited),
            auth_failed: self.auth_failed.saturating_sub(older.auth_failed),
            upstream_errors: self.upstream_errors.saturating_sub(older.upstream_errors),
            latency: self
                .latency
                .iter()
                .enumerate()
                .map(|(i, n)| n.saturating_sub(older.latency.get(i).copied().unwrap_or(0)))
                .collect(),
        }
    }
}

struct Sample {
    /// Seconds since the engine started.
    at: f64,
    routes: HashMap<String, Totals>,
}

impl Sample {
    fn from_snapshot(at: f64, snap: &Snapshot) -> Sample {
        Sample {
            at,
            routes: snap
                .routes
                .iter()
                .map(|r| {
                    (
                        r.route.clone(),
                        Totals {
                            requests: r.requests,
                            s4xx: r.status_4xx,
                            s5xx: r.status_5xx,
                            rate_limited: r.rate_limited,
                            auth_failed: r.auth_failed,
                            upstream_errors: r.upstream_errors,
                            latency: r.latency.clone(),
                        },
                    )
                })
                .collect(),
        }
    }

    /// One route's totals, or every route's added up when `route` is empty.
    fn totals(&self, route: &str) -> Totals {
        if route.is_empty() {
            let mut all = Totals::default();
            for t in self.routes.values() {
                all.add(t);
            }
            all
        } else {
            self.routes.get(route).cloned().unwrap_or_default()
        }
    }
}

/// The latency at quantile `q`, in milliseconds, from bucket counts,
/// interpolated inside its bucket. `None` with no requests.
pub fn percentile_ms(buckets: &[u64], q: f64) -> Option<f64> {
    let total: u64 = buckets.iter().sum();
    if total == 0 {
        return None;
    }
    let bound = |i: usize| LATENCY_BOUNDS[i] * 1000.0;
    let last = bound(LATENCY_BOUNDS.len() - 1);
    let want = q * total as f64;
    let mut seen = 0.0;
    for (i, &n) in buckets.iter().enumerate() {
        if n == 0 {
            continue;
        }
        let n = n as f64;
        if seen + n >= want {
            if i >= LATENCY_BOUNDS.len() {
                return Some(last);
            }
            let lo = if i == 0 { 0.0 } else { bound(i - 1) };
            return Some(lo + (bound(i) - lo) * ((want - seen) / n));
        }
        seen += n;
    }
    Some(last)
}

/// Whether an alert started, is still going (a reminder) or ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Firing,
    Reminder,
    Resolved,
    /// A test email sent from the dashboard.
    Test,
}

impl EventKind {
    fn word(&self) -> &'static str {
        match self {
            EventKind::Firing => "FIRING",
            EventKind::Reminder => "STILL FIRING",
            EventKind::Resolved => "RESOLVED",
            EventKind::Test => "TEST",
        }
    }
}

/// One alert that fired, repeated or resolved.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AlertEvent {
    #[serde(rename = "ts", serialize_with = "ser_ts")]
    pub ts_ms: u64,
    pub rule: String,
    pub kind: EventKind,
    pub metric: AlertMetric,
    /// `route orders`, `upstream api`, or `all routes`.
    pub scope: String,
    pub value: Option<f64>,
    /// `above` or `below`.
    pub comparison: &'static str,
    pub threshold: f64,
    pub window_secs: u64,
    /// When the alert started firing.
    #[serde(rename = "since", serialize_with = "ser_ts")]
    pub since_ms: u64,
    /// `sending`, `sent`, `sent, but refused for ...`, `failed: ...` or
    /// `log only`.
    pub delivery: String,
}

fn ser_ts<S: serde::Serializer>(ms: &u64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&crate::access_log::format_unix_millis(*ms as i64))
}

fn scope(rule: &AlertRule) -> String {
    if rule.metric == AlertMetric::UnhealthyTargets {
        if rule.upstream.is_empty() {
            "all upstreams".to_string()
        } else {
            format!("upstream {}", rule.upstream)
        }
    } else if rule.route.is_empty() {
        "all routes".to_string()
    } else {
        format!("route {}", rule.route)
    }
}

fn threshold(rule: &AlertRule) -> (&'static str, f64) {
    match (rule.above, rule.below) {
        (_, Some(b)) => ("below", b),
        (a, None) => ("above", a.unwrap_or(0.0)),
    }
}

/// A value as people read it: `12.3%`, `250 ms`, `4.2/s` or `7`.
pub fn format_value(metric: AlertMetric, v: f64) -> String {
    match metric {
        AlertMetric::ErrorRate | AlertMetric::ClientErrorRate => format!("{v:.1}%"),
        AlertMetric::LatencyP95Ms | AlertMetric::LatencyP99Ms => {
            if v >= 1000.0 {
                format!("{:.2} s", v / 1000.0)
            } else {
                format!("{v:.0} ms")
            }
        }
        AlertMetric::RequestsPerSecond => format!("{v:.2}/s"),
        _ => format!("{v:.0}"),
    }
}

fn metric_name(metric: AlertMetric) -> &'static str {
    match metric {
        AlertMetric::ErrorRate => "Error rate (5xx)",
        AlertMetric::ClientErrorRate => "Client error rate (4xx)",
        AlertMetric::LatencyP95Ms => "p95 latency",
        AlertMetric::LatencyP99Ms => "p99 latency",
        AlertMetric::RequestsPerSecond => "Requests per second",
        AlertMetric::RateLimited => "Rate-limited requests",
        AlertMetric::AuthFailed => "Auth failures",
        AlertMetric::UpstreamErrors => "Upstream errors",
        AlertMetric::UnhealthyTargets => "Unhealthy upstream targets",
    }
}

fn window_text(secs: u64) -> String {
    match secs {
        s if s % 3600 == 0 => format!("{} h", s / 3600),
        s if s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

/// A rule as the dashboard shows it, with how it stands now.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RuleStatus {
    #[serde(flatten)]
    pub rule: AlertRule,
    /// `ok`, `firing` or `no_data`.
    pub state: &'static str,
    pub value: Option<f64>,
    #[serde(serialize_with = "ser_opt_ts")]
    pub since: Option<u64>,
}

fn ser_opt_ts<S: serde::Serializer>(ms: &Option<u64>, s: S) -> Result<S::Ok, S::Error> {
    match ms {
        Some(ms) => ser_ts(ms, s),
        None => s.serialize_none(),
    }
}

struct RuleState {
    rule: AlertRule,
    firing: bool,
    since_ms: u64,
    last_sent_ms: u64,
    value: Option<f64>,
}

/// Checks rules against counter snapshots. Pure apart from the clock
/// values it is given, so it can be tested without waiting.
#[derive(Default)]
pub struct Evaluator {
    samples: VecDeque<Sample>,
    states: HashMap<String, RuleState>,
}

impl Evaluator {
    /// The value of `rule` now, from the newest sample and the one that
    /// starts its window (or the oldest kept, early on). `None` when there
    /// is not enough data.
    fn value(&self, rule: &AlertRule, health: &[UpstreamHealth]) -> Option<f64> {
        if rule.metric == AlertMetric::UnhealthyTargets {
            let down = health
                .iter()
                .filter(|u| u.checks_enabled)
                .filter(|u| rule.upstream.is_empty() || u.upstream == rule.upstream)
                .flat_map(|u| &u.targets)
                .filter(|t| !t.healthy)
                .count();
            return Some(down as f64);
        }
        let newest = self.samples.back()?;
        let start = newest.at - rule.window_secs as f64;
        let full = self.samples.iter().rev().find(|s| s.at <= start + 0.5);
        let older = match full {
            Some(s) => s,
            // Too little traffic can only be judged over a whole window, or
            // every restart would fire.
            None if rule.below.is_some() => return None,
            None => self.samples.front()?,
        };
        let secs = newest.at - older.at;
        if secs < 1.0 {
            return None;
        }
        let w = newest.totals(&rule.route).since(&older.totals(&rule.route));
        if rule.metric.needs_min_requests() && w.requests < rule.min_requests.max(1) {
            return None;
        }
        let pct = |n: u64| 100.0 * n as f64 / w.requests as f64;
        Some(match rule.metric {
            AlertMetric::ErrorRate => pct(w.s5xx),
            AlertMetric::ClientErrorRate => pct(w.s4xx),
            AlertMetric::LatencyP95Ms => percentile_ms(&w.latency, 0.95)?,
            AlertMetric::LatencyP99Ms => percentile_ms(&w.latency, 0.99)?,
            AlertMetric::RequestsPerSecond => w.requests as f64 / secs,
            AlertMetric::RateLimited => w.rate_limited as f64,
            AlertMetric::AuthFailed => w.auth_failed as f64,
            AlertMetric::UpstreamErrors => w.upstream_errors as f64,
            AlertMetric::UnhealthyTargets => unreachable!(),
        })
    }

    /// Takes a new sample at `at` seconds (monotonic), checks every rule
    /// and returns the alerts to send. `now_ms` is wall clock time.
    pub fn observe(
        &mut self,
        at: f64,
        now_ms: u64,
        snap: &Snapshot,
        health: &[UpstreamHealth],
        rules: &[AlertRule],
    ) -> Vec<AlertEvent> {
        self.samples.push_back(Sample::from_snapshot(at, snap));
        let keep = rules
            .iter()
            .map(|r| r.window_secs)
            .max()
            .unwrap_or(0)
            .min(MAX_ALERT_WINDOW) as f64
            + 60.0;
        // Keep one sample at or before the longest window's start.
        while self.samples.len() > 2 && self.samples[1].at <= at - keep {
            self.samples.pop_front();
        }

        // A changed or removed rule starts over.
        self.states
            .retain(|name, st| rules.iter().any(|r| &r.name == name && *r == st.rule));

        let mut events = Vec::new();
        for rule in rules {
            let value = self.value(rule, health);
            let (cmp, limit) = threshold(rule);
            let breached = value.is_some_and(|v| match cmp {
                "below" => v < limit,
                _ => v > limit,
            });
            let st = self.states.entry(rule.name.clone()).or_insert(RuleState {
                rule: rule.clone(),
                firing: false,
                since_ms: now_ms,
                last_sent_ms: 0,
                value: None,
            });
            st.value = value;
            let kind = match (st.firing, breached) {
                (false, true) => {
                    st.firing = true;
                    st.since_ms = now_ms;
                    Some(EventKind::Firing)
                }
                (true, false) => {
                    st.firing = false;
                    Some(EventKind::Resolved)
                }
                (true, true)
                    if rule.repeat_minutes > 0
                        && now_ms.saturating_sub(st.last_sent_ms)
                            >= rule.repeat_minutes * 60_000 =>
                {
                    Some(EventKind::Reminder)
                }
                _ => None,
            };
            if let Some(kind) = kind {
                st.last_sent_ms = now_ms;
                events.push(AlertEvent {
                    ts_ms: now_ms,
                    rule: rule.name.clone(),
                    kind,
                    metric: rule.metric,
                    scope: scope(rule),
                    value,
                    comparison: cmp,
                    threshold: limit,
                    window_secs: rule.window_secs,
                    since_ms: st.since_ms,
                    delivery: String::new(),
                });
            }
        }
        events
    }

    /// Every rule with its state, in config order.
    pub fn status(&self, rules: &[AlertRule]) -> Vec<RuleStatus> {
        rules
            .iter()
            .map(|r| {
                let st = self.states.get(&r.name);
                let firing = st.is_some_and(|s| s.firing);
                let value = st.and_then(|s| s.value);
                RuleStatus {
                    rule: r.clone(),
                    state: if firing {
                        "firing"
                    } else if value.is_none() {
                        "no_data"
                    } else {
                        "ok"
                    },
                    value,
                    since: st.filter(|s| s.firing).map(|s| s.since_ms),
                }
            })
            .collect()
    }
}

/// The event a test email from the dashboard carries.
pub fn test_event(now_ms: u64) -> AlertEvent {
    AlertEvent {
        ts_ms: now_ms,
        rule: "test".to_string(),
        kind: EventKind::Test,
        metric: AlertMetric::ErrorRate,
        scope: "all routes".to_string(),
        value: None,
        comparison: "above",
        threshold: 0.0,
        window_secs: 300,
        since_ms: now_ms,
        delivery: String::new(),
    }
}

/// The email for one event.
pub fn email_for(cfg: &AlertEmailConfig, e: &AlertEvent, gateway: &str) -> smtp::Message {
    if e.kind == EventKind::Test {
        return smtp::Message {
            subject: format!("{} Test alert", cfg.subject_prefix),
            body: format!(
                "This is a test from the Alerts tab of the Dwarpal admin dashboard.\n\
                 Email delivery works: real alerts will arrive at this address.\n\n\
                 Gateway: {gateway}\nSent at: {}\n",
                crate::access_log::format_unix_millis(e.ts_ms as i64)
            ),
        };
    }
    let value = e
        .value
        .map(|v| format_value(e.metric, v))
        .unwrap_or_else(|| "no data".to_string());
    let limit = format_value(e.metric, e.threshold);
    let what = metric_name(e.metric);
    let windowed = e.metric != AlertMetric::UnhealthyTargets;
    let over = if windowed {
        format!(" over the last {}", window_text(e.window_secs))
    } else {
        String::new()
    };
    let subject = format!(
        "{} {}: {} - {} {} on {}",
        cfg.subject_prefix,
        e.kind.word(),
        e.rule,
        what.to_lowercase(),
        value,
        e.scope
    );
    let headline = match e.kind {
        EventKind::Firing => format!("Alert {} is firing.", e.rule),
        EventKind::Reminder => format!("Alert {} is still firing.", e.rule),
        EventKind::Resolved => format!("Alert {} has resolved.", e.rule),
        EventKind::Test => unreachable!("handled above"),
    };
    let detail = match e.kind {
        EventKind::Resolved if e.value.is_none() => format!(
            "There is no longer enough traffic on {} to measure it{over}.",
            e.scope
        ),
        EventKind::Resolved => format!(
            "{what} on {}: {value}{over}, back within the threshold ({} {limit}).",
            e.scope, e.comparison
        ),
        _ => format!(
            "{what} on {}: {value}{over}, {} the threshold of {limit}.",
            e.scope, e.comparison
        ),
    };
    let mut body = format!("{headline}\n\n{detail}\n\n");
    let ts = |ms: u64| crate::access_log::format_unix_millis(ms as i64);
    let mut rows = vec![
        ("Rule", e.rule.clone()),
        ("Metric", e.metric.as_str().to_string()),
        ("Scope", e.scope.clone()),
        ("Value", value),
        ("Threshold", format!("{} {limit}", e.comparison)),
    ];
    if windowed {
        rows.push(("Window", window_text(e.window_secs)));
    }
    rows.push(("Firing since", ts(e.since_ms)));
    if e.kind == EventKind::Resolved {
        rows.push(("Resolved at", ts(e.ts_ms)));
    }
    rows.push(("Gateway", gateway.to_string()));
    for (k, v) in rows {
        body.push_str(&format!("{:<13} {v}\n", format!("{k}:")));
    }
    body.push_str("\nSee the Alerts tab of the Dwarpal admin dashboard for every rule.\n");
    smtp::Message { subject, body }
}

/// What the dashboard reads: each rule's state and the recent events.
#[derive(Default)]
pub struct Board {
    inner: Mutex<BoardInner>,
}

#[derive(Default)]
struct BoardInner {
    rules: Vec<RuleStatus>,
    history: VecDeque<AlertEvent>,
    last_check_ms: Option<u64>,
}

impl Board {
    fn lock(&self) -> std::sync::MutexGuard<'_, BoardInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Records how the delivery of a pushed event went.
    fn set_delivery(&self, e: &AlertEvent, delivery: &str) {
        let mut b = self.lock();
        if let Some(h) = b
            .history
            .iter_mut()
            .find(|h| h.ts_ms == e.ts_ms && h.rule == e.rule && h.kind == e.kind)
        {
            h.delivery = delivery.to_string();
        }
    }

    fn set_rules(&self, rules: Vec<RuleStatus>, now_ms: Option<u64>) {
        let mut b = self.lock();
        b.rules = rules;
        b.last_check_ms = now_ms;
    }

    pub fn push(&self, e: AlertEvent) {
        let mut b = self.lock();
        if b.history.len() == HISTORY_LIMIT {
            b.history.pop_back();
        }
        b.history.push_front(e);
    }

    /// The dashboard's view, newest event first. With no `[alerts]`
    /// section the rules list is empty.
    pub fn view(&self, cfg: Option<&AlertsConfig>) -> serde_json::Value {
        let b = self.lock();
        let rules: Vec<serde_json::Value> = cfg
            .map(|c| {
                c.rules
                    .iter()
                    .map(|r| {
                        // A rule saved since the last check shows as waiting.
                        let known = b.rules.iter().find(|s| s.rule == *r);
                        serde_json::to_value(known.cloned().unwrap_or(RuleStatus {
                            rule: r.clone(),
                            state: "pending",
                            value: None,
                            since: None,
                        }))
                        .unwrap_or_default()
                    })
                    .collect()
            })
            .unwrap_or_default();
        serde_json::json!({
            "enabled": cfg.is_some(),
            "check_interval_secs": cfg.map(|c| c.check_interval_secs),
            "email": cfg.and_then(|c| c.email.as_ref()).map(|e| serde_json::json!({
                "smtp_host": e.smtp_host,
                "smtp_port": e.smtp_port,
                "security": e.security,
                "from": e.from,
                "to": e.to,
                "username": e.username,
                // Whether the password is there, never its variable's name.
                // Null when none is configured.
                "password_set": (!e.password_env.is_empty())
                    .then(|| crate::secrets::is_set(&e.password_env)),
            })),
            "last_check": b.last_check_ms.map(|ms| crate::access_log::format_unix_millis(ms as i64)),
            "rules": rules,
            "history": b.history,
        })
    }

    /// 1 for each firing rule, 0 for the others, for Prometheus.
    pub fn firing(&self) -> Vec<(String, bool)> {
        self.lock()
            .rules
            .iter()
            .map(|r| (r.rule.name.clone(), r.state == "firing"))
            .collect()
    }
}

/// The SMTP password from `password_env`, if one is named and set.
pub fn password(cfg: &AlertEmailConfig) -> Result<Option<String>, String> {
    if cfg.password_env.is_empty() {
        return Ok(None);
    }
    crate::secrets::var(&cfg.password_env)
        .map(Some)
        .ok_or_else(|| format!("environment variable {} is not set", cfg.password_env))
}

/// Names this gateway in an email: host name and proxy address.
pub fn gateway_name(listen: &str) -> String {
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty());
    let v = env!("CARGO_PKG_VERSION");
    match host {
        Some(h) => format!("dwarpal {v} on {h}, listening on {listen}"),
        None => format!("dwarpal {v}, listening on {listen}"),
    }
}

/// Sends one email in the blocking pool. `Ok` holds what to record.
pub async fn deliver(cfg: AlertEmailConfig, msg: smtp::Message) -> Result<String, String> {
    let password = password(&cfg)?;
    let refused = tokio::task::spawn_blocking(move || smtp::send(&cfg, password.as_deref(), &msg))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    Ok(if refused.is_empty() {
        "sent".to_string()
    } else {
        format!("sent, but refused for {}", refused.join(", "))
    })
}

/// How long to wait before each try at sending an alert.
const TRIES: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_secs(10),
    Duration::from_secs(60),
];

/// Emails one message with whatever `[alerts.email]` settings are current
/// at each try, trying 3 times over about a minute. `failed` hears each
/// failed try. Returns what to record: `sent`, `failed: ...` or `log only`.
pub async fn send_with_retries(
    shared: &Shared,
    what: &str,
    make: impl Fn(&AlertEmailConfig, &str) -> smtp::Message,
    failed: impl Fn(&str),
) -> String {
    let mut outcome = String::new();
    for wait in TRIES {
        tokio::time::sleep(wait).await;
        let rt = shared.current();
        let Some(email) = rt.cfg.alerts.as_ref().and_then(|a| a.email.clone()) else {
            return "log only".to_string();
        };
        let msg = make(&email, &gateway_name(&rt.cfg.server.listen));
        match deliver(email, msg).await {
            Ok(done) => return done,
            Err(m) => {
                eprintln!("dwarpal: cannot email {what}: {m}");
                outcome = format!("failed: {m}");
                failed(&outcome);
            }
        }
    }
    outcome
}

/// Emails alerts one at a time, apart from the checks, so a slow or dead
/// SMTP server never holds those up. Each try uses the current settings.
async fn send_queued(shared: Arc<Shared>, mut queue: tokio::sync::mpsc::Receiver<AlertEvent>) {
    while let Some(e) = queue.recv().await {
        let outcome = send_with_retries(
            &shared,
            &format!("alert {}", e.rule),
            |email, gw| email_for(email, &e, gw),
            |o| shared.alerts.set_delivery(&e, o),
        )
        .await;
        shared.alerts.set_delivery(&e, &outcome);
    }
}

/// One JSON line on stdout, beside the access log.
fn log_event(e: &AlertEvent) {
    use std::io::Write;
    let mut v = serde_json::to_value(e).unwrap_or_default();
    if let Some(m) = v.as_object_mut() {
        // The email goes out later; see the dashboard for how it went.
        m.remove("delivery");
    }
    v["kind"] = serde_json::json!("alert");
    v["state"] = serde_json::to_value(e.kind).unwrap_or_default();
    v["ts"] = serde_json::json!(crate::access_log::now_rfc3339());
    let _ = writeln!(std::io::stdout().lock(), "{v}");
}

/// Background service that checks the alert rules of whichever runtime is
/// current and sends what fires.
pub struct AlertService {
    pub shared: Arc<Shared>,
}

#[async_trait]
impl BackgroundService for AlertService {
    async fn start(&self, mut shutdown: ShutdownWatch) {
        let started = Instant::now();
        let mut eval = Evaluator::default();
        let (tx, rx) = tokio::sync::mpsc::channel(HISTORY_LIMIT);
        let sender = tokio::spawn(send_queued(Arc::clone(&self.shared), rx));
        loop {
            let rt = self.shared.current();
            let wait = match &rt.cfg.alerts {
                None => {
                    eval = Evaluator::default();
                    self.shared.alerts.set_rules(Vec::new(), None);
                    Duration::from_secs(5)
                }
                Some(cfg) => {
                    let now_ms = crate::access_log::now_ms();
                    let snap = self.shared.stats.snapshot();
                    let health = rt.health();
                    let events = eval.observe(
                        started.elapsed().as_secs_f64(),
                        now_ms,
                        &snap,
                        &health,
                        &cfg.rules,
                    );
                    self.shared
                        .alerts
                        .set_rules(eval.status(&cfg.rules), Some(now_ms));
                    for mut e in events {
                        log_event(&e);
                        e.delivery = match &cfg.email {
                            None => "log only".to_string(),
                            Some(_) => "sending".to_string(),
                        };
                        self.shared.alerts.push(e.clone());
                        if cfg.email.is_some() && tx.try_send(e.clone()).is_err() {
                            self.shared
                                .alerts
                                .set_delivery(&e, "failed: too many alerts waiting to be sent");
                        }
                    }
                    Duration::from_secs(cfg.check_interval_secs)
                }
            };
            tokio::select! {
                _ = shutdown.changed() => {
                    sender.abort();
                    return;
                }
                _ = tokio::time::sleep(wait) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::TargetHealth;
    use crate::stats::{Event, Stats};

    fn rule(name: &str, metric: AlertMetric, above: f64) -> AlertRule {
        AlertRule {
            name: name.into(),
            metric,
            route: String::new(),
            upstream: String::new(),
            above: Some(above),
            below: None,
            window_secs: 60,
            min_requests: 10,
            repeat_minutes: 0,
        }
    }

    fn hit(s: &Stats, route: &str, status: u16, outcome: &str, ms: f64) {
        s.record(Event {
            ts_ms: 1,
            request_id: "id",
            method: "GET",
            path: "/",
            route: Some(route),
            consumer: None,
            by_key: false,
            status,
            duration_ms: ms,
            outcome,
        });
    }

    #[test]
    fn fires_once_and_resolves_on_error_rate() {
        let s = Stats::new();
        let rules = [rule("errs", AlertMetric::ErrorRate, 10.0)];
        let mut e = Evaluator::default();
        assert!(e.observe(0.0, 0, &s.snapshot(), &[], &rules).is_empty());
        for _ in 0..18 {
            hit(&s, "a", 200, "proxied", 1.0);
        }
        hit(&s, "a", 502, "upstream_error", 1.0);
        hit(&s, "a", 502, "upstream_error", 1.0);
        // 2 of 20 is 10%: not above 10.
        assert!(
            e.observe(15.0, 15_000, &s.snapshot(), &[], &rules)
                .is_empty()
        );
        hit(&s, "a", 502, "upstream_error", 1.0);
        let ev = e.observe(30.0, 30_000, &s.snapshot(), &[], &rules);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].kind, EventKind::Firing);
        assert!((ev[0].value.unwrap() - 300.0 / 21.0).abs() < 1e-9);
        assert_eq!(e.status(&rules)[0].state, "firing");
        // Still firing, no repeat set: nothing new.
        hit(&s, "a", 502, "upstream_error", 1.0);
        assert!(
            e.observe(45.0, 45_000, &s.snapshot(), &[], &rules)
                .is_empty()
        );
        // Enough good traffic brings the rate down: 4 of 72 is under 10%.
        for _ in 0..50 {
            hit(&s, "a", 200, "proxied", 1.0);
        }
        let ev = e.observe(60.0, 60_000, &s.snapshot(), &[], &rules);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].kind, EventKind::Resolved);
        assert_eq!(ev[0].since_ms, 30_000);
        assert_eq!(e.status(&rules)[0].state, "ok");
    }

    #[test]
    fn too_few_requests_is_no_data() {
        let s = Stats::new();
        let rules = [rule("errs", AlertMetric::ErrorRate, 1.0)];
        let mut e = Evaluator::default();
        e.observe(0.0, 0, &s.snapshot(), &[], &rules);
        for _ in 0..5 {
            hit(&s, "a", 500, "proxied", 1.0);
        }
        assert!(
            e.observe(30.0, 30_000, &s.snapshot(), &[], &rules)
                .is_empty()
        );
        assert_eq!(e.status(&rules)[0].state, "no_data");
    }

    #[test]
    fn per_route_latency_and_low_traffic() {
        let s = Stats::new();
        let mut slow = rule("slow", AlertMetric::LatencyP95Ms, 100.0);
        slow.route = "b".into();
        let mut quiet = rule("quiet", AlertMetric::RequestsPerSecond, 0.0);
        quiet.above = None;
        quiet.below = Some(0.5);
        let rules = [slow, quiet];
        let mut e = Evaluator::default();
        e.observe(0.0, 0, &s.snapshot(), &[], &rules);
        for _ in 0..40 {
            hit(&s, "a", 200, "proxied", 1.0);
            hit(&s, "b", 200, "proxied", 400.0);
        }
        let ev = e.observe(60.0, 60_000, &s.snapshot(), &[], &rules);
        assert_eq!(
            ev.iter().map(|x| x.rule.as_str()).collect::<Vec<_>>(),
            ["slow"]
        );
        assert!(ev[0].value.unwrap() > 250.0 && ev[0].value.unwrap() <= 500.0);
        assert_eq!(ev[0].scope, "route b");
        // No traffic for a minute: under half a request per second.
        let ev = e.observe(120.0, 120_000, &s.snapshot(), &[], &rules);
        let kinds: Vec<_> = ev.iter().map(|x| (x.rule.as_str(), x.kind)).collect();
        assert!(kinds.contains(&("quiet", EventKind::Firing)), "{kinds:?}");
        assert!(kinds.contains(&("slow", EventKind::Resolved)), "{kinds:?}");
    }

    #[test]
    fn reminders_repeat_while_firing() {
        let mut r = rule("down", AlertMetric::UnhealthyTargets, 0.0);
        r.repeat_minutes = 10;
        let rules = [r];
        let health = vec![UpstreamHealth {
            upstream: "u".into(),
            checks_enabled: true,
            targets: vec![TargetHealth {
                address: "10.0.0.1:80".into(),
                healthy: false,
                circuit_open: false,
            }],
        }];
        let s = Stats::new().snapshot();
        let mut e = Evaluator::default();
        let kinds = |ev: Vec<AlertEvent>| ev.into_iter().map(|x| x.kind).collect::<Vec<_>>();
        assert_eq!(
            kinds(e.observe(0.0, 0, &s, &health, &rules)),
            [EventKind::Firing]
        );
        assert!(e.observe(300.0, 300_000, &s, &health, &rules).is_empty());
        assert_eq!(
            kinds(e.observe(600.0, 600_000, &s, &health, &rules)),
            [EventKind::Reminder]
        );
        // A changed rule starts over and fires again.
        let mut changed = rules[0].clone();
        changed.above = Some(5.0);
        assert!(
            e.observe(601.0, 601_000, &s, &health, &[changed])
                .is_empty()
        );
    }

    #[test]
    fn percentiles_from_buckets() {
        assert_eq!(percentile_ms(&[0; 15], 0.5), None);
        let mut b = vec![0u64; 15];
        b[2] = 10; // 1 to 2.5 ms
        let p = percentile_ms(&b, 0.5).unwrap();
        assert!((p - 1.75).abs() < 1e-9, "{p}");
        b[14] = 100; // slower than every bound
        assert_eq!(percentile_ms(&b, 0.99), Some(10_000.0));
    }

    #[test]
    fn email_text_says_what_fired() {
        let cfg = AlertEmailConfig {
            smtp_host: "localhost".into(),
            smtp_port: 25,
            security: crate::config::SmtpSecurity::None,
            username: String::new(),
            password_env: String::new(),
            from: "alerts@example.com".into(),
            to: vec!["ops@example.com".into()],
            subject_prefix: "[dwarpal]".into(),
            timeout_secs: 5,
        };
        let e = AlertEvent {
            ts_ms: 0,
            rule: "errs".into(),
            kind: EventKind::Firing,
            metric: AlertMetric::ErrorRate,
            scope: "route orders".into(),
            value: Some(12.345),
            comparison: "above",
            threshold: 5.0,
            window_secs: 300,
            since_ms: 0,
            delivery: String::new(),
        };
        let m = email_for(&cfg, &e, "gw");
        assert_eq!(
            m.subject,
            "[dwarpal] FIRING: errs - error rate (5xx) 12.3% on route orders"
        );
        assert!(m.body.contains("Error rate (5xx) on route orders: 12.3% over the last 5 min, above the threshold of 5.0%."));
        assert!(m.body.contains("Window:       5 min\n"), "{}", m.body);
    }
}
