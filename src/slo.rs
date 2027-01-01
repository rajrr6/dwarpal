// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Reliability targets (SLOs): "99.9% of requests on this route succeed
//! in under 300 ms, over 30 days". Each target has an error budget, the
//! bad requests it may have in its window, and warns when the budget is
//! being used up too fast.
//!
//! A request is bad when it is answered 5xx or, when the target sets
//! `latency_ms`, takes longer than that. Every [`CHECK_SECS`] the gateway
//! reads how many requests each target's routes had and how many were bad
//! from the counters in [`crate::stats`], and adds what is new to two
//! lists of counts: one per minute for the last 6 hours and one per hour
//! for the longest window. Nothing is added to the request path beyond one
//! counter per latency threshold.
//!
//! Warnings follow the multi-window, multi-burn-rate alerts of the Google
//! SRE workbook (<https://sre.google/workbook/alerting-on-slos/>). The burn
//! rate is how fast the budget goes: 1 uses exactly the whole budget over
//! the window. A warning needs a long and a short window both above the
//! same rate, so it starts fast and stops soon after the problem does:
//!
//! | Warning | Long, short window | Budget used | Rate over 30 days |
//! |---------|--------------------|-------------|-------------------|
//! | fast    | 1 h, 5 min         | 2%          | 14.4              |
//! | fast    | 6 h, 30 min        | 5%          | 6                 |
//! | slow    | 3 days, 6 h        | 10%         | 1                 |
//!
//! Other windows scale the rates so each still means that share of the
//! budget. A third warning fires when the budget is gone.
//!
//! With `state_file` the counts are written to disk every few minutes and
//! at shutdown, and read back at start, so a restart keeps the budget.
//! Each gateway counts its own traffic.

use crate::alerts::format_value;
use crate::config::{AlertEmailConfig, AlertMetric, Config, SloConfig, SloTarget};
use crate::runtime::Shared;
use crate::smtp;
use crate::stats::{NO_ROUTE, Snapshot};
use async_trait::async_trait;
use pingora::server::ShutdownWatch;
use pingora::services::background::BackgroundService;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Seconds between checks.
pub const CHECK_SECS: u64 = 30;

/// How many warnings the dashboard can show.
pub const HISTORY_LIMIT: usize = 100;

/// Windows up to this long are read from the per-minute counts.
const MINUTE_SPAN_SECS: u64 = 6 * 3600;

/// Per-minute counts kept: the longest short window and a spare minute.
const MINUTES_KEPT: u64 = MINUTE_SPAN_SECS / 60 + 1;

/// Per-hour counts kept: the longest target window and a spare hour.
const HOURS_KEPT: u64 = 90 * 24 + 1;

/// How often the counts are written to `state_file`.
const SAVE_EVERY_MS: u64 = 5 * 60_000;

/// The windows the dashboard shows burn rates for.
pub const BURN_WINDOWS: [(&str, u64); 5] = [
    ("5m", 300),
    ("30m", 1800),
    ("1h", 3600),
    ("6h", 6 * 3600),
    ("3d", 3 * 86400),
];

/// What a warning is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Warning {
    /// The budget would be gone in a day or two at this rate.
    FastBurn,
    /// The budget would be gone before the window ends at this rate.
    SlowBurn,
    /// The budget is gone.
    BudgetExhausted,
}

impl Warning {
    pub const ALL: [Warning; 3] = [
        Warning::FastBurn,
        Warning::SlowBurn,
        Warning::BudgetExhausted,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Warning::FastBurn => "fast_burn",
            Warning::SlowBurn => "slow_burn",
            Warning::BudgetExhausted => "budget_exhausted",
        }
    }
}

/// One multi-window burn check: warns when both windows burn faster than
/// the rate that uses `share` of the budget over `long_secs`.
struct BurnCheck {
    warning: Warning,
    long_secs: u64,
    short_secs: u64,
    share: f64,
}

const CHECKS: [BurnCheck; 3] = [
    BurnCheck {
        warning: Warning::FastBurn,
        long_secs: 3600,
        short_secs: 300,
        share: 0.02,
    },
    BurnCheck {
        warning: Warning::FastBurn,
        long_secs: 6 * 3600,
        short_secs: 1800,
        share: 0.05,
    },
    BurnCheck {
        warning: Warning::SlowBurn,
        long_secs: 3 * 86400,
        short_secs: 6 * 3600,
        share: 0.10,
    },
];

impl BurnCheck {
    /// The burn rate above which this check warns, for a window of days.
    fn threshold(&self, window_days: u64) -> f64 {
        self.share * (window_days * 86400) as f64 / self.long_secs as f64
    }
}

/// Requests and bad requests in one minute or hour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Bucket {
    /// Minutes or hours since the Unix epoch.
    at: u64,
    total: u64,
    bad: u64,
}

/// One target's counts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct History {
    /// What was counted (scope and latency): a target that changes either
    /// starts over.
    key: String,
    minutes: VecDeque<Bucket>,
    hours: VecDeque<Bucket>,
}

fn add_to(list: &mut VecDeque<Bucket>, at: u64, keep: u64, total: u64, bad: u64) {
    match list.back_mut() {
        Some(b) if b.at == at => {
            b.total += total;
            b.bad += bad;
        }
        // A clock that went back adds to the newest bucket.
        Some(b) if b.at > at => {
            b.total += total;
            b.bad += bad;
        }
        _ => list.push_back(Bucket { at, total, bad }),
    }
    while list.front().is_some_and(|b| b.at + keep <= at) {
        list.pop_front();
    }
}

impl History {
    fn add(&mut self, now_ms: u64, total: u64, bad: u64) {
        add_to(&mut self.minutes, now_ms / 60_000, MINUTES_KEPT, total, bad);
        add_to(&mut self.hours, now_ms / 3_600_000, HOURS_KEPT, total, bad);
    }

    /// Requests and bad requests in the last `secs`, the current minute or
    /// hour included. Up to 6 hours by the minute, longer by the hour.
    fn sum(&self, now_ms: u64, secs: u64) -> (u64, u64) {
        let (list, unit) = if secs <= MINUTE_SPAN_SECS {
            (&self.minutes, 60)
        } else {
            (&self.hours, 3600)
        };
        let now = now_ms / 1000 / unit;
        let from = now.saturating_sub(secs / unit);
        list.iter()
            .filter(|b| b.at > from)
            .fold((0, 0), |(t, b), x| (t + x.total, b + x.bad))
    }

    /// When counting began, if it has.
    fn since_ms(&self) -> Option<u64> {
        self.hours.front().map(|b| b.at * 3_600_000)
    }
}

/// What a target counts: its routes, or `None` for every route.
fn scope_routes(t: &SloTarget, cfg: &Config) -> Option<HashSet<String>> {
    if !t.route.is_empty() {
        Some(HashSet::from([t.route.clone()]))
    } else if !t.project.is_empty() {
        Some(
            cfg.routes
                .iter()
                .filter(|r| r.project == t.project)
                .map(|r| r.name.clone())
                .collect(),
        )
    } else {
        None
    }
}

/// `route orders`, `project shop` or `all routes`.
pub fn scope(t: &SloTarget) -> String {
    if !t.route.is_empty() {
        format!("route {}", t.route)
    } else if !t.project.is_empty() {
        format!("project {}", t.project)
    } else {
        "all routes".to_string()
    }
}

fn history_key(t: &SloTarget) -> String {
    format!(
        "{}|{}|{}",
        t.route,
        t.project,
        t.latency_ms.map(|l| l.to_string()).unwrap_or_default()
    )
}

/// Requests and bad requests the target's routes have had since start.
fn totals(t: &SloTarget, cfg: &Config, snap: &Snapshot) -> (u64, u64) {
    let routes = scope_routes(t, cfg);
    let mut total = 0;
    let mut bad = 0;
    for r in &snap.routes {
        let inside = match &routes {
            Some(set) => set.contains(&r.route),
            None => r.route != NO_ROUTE,
        };
        if !inside {
            continue;
        }
        total += r.requests;
        bad += r.status_5xx;
        if let Some(ms) = t.latency_ms {
            bad += r
                .slower_than
                .iter()
                .find(|(b, _)| *b == ms)
                .map_or(0, |(_, n)| *n);
        }
    }
    (total, bad)
}

/// A target as the dashboard shows it, with how it stands now.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TargetStatus {
    #[serde(flatten)]
    pub target: SloTarget,
    /// `ok`, `fast_burn`, `slow_burn`, `budget_exhausted`, `no_data`, or
    /// `pending` before the first check.
    pub state: &'static str,
    /// Requests and bad requests over the window.
    pub requests: u64,
    pub bad: u64,
    /// Bad requests the budget allows over the window so far.
    pub allowed_bad: f64,
    /// Percent of requests that were good over the window.
    pub achieved: Option<f64>,
    /// Percent of the budget left; below 0 once overspent.
    pub budget_remaining: Option<f64>,
    /// Burn rate over each of [`BURN_WINDOWS`]; `None` with no requests.
    pub burn: BTreeMap<&'static str, Option<f64>>,
    /// At the last hour's burn rate, hours until the budget is gone.
    pub exhausts_in_hours: Option<f64>,
    /// The warnings firing now, each with when it started.
    #[serde(serialize_with = "ser_firing")]
    pub firing: BTreeMap<Warning, u64>,
    /// When counting began; later than the window's start early on.
    #[serde(serialize_with = "ser_opt_ts")]
    pub counting_since: Option<u64>,
    /// The budget left over the window, one point per hour: Unix
    /// milliseconds and percent.
    pub burndown: Vec<(u64, f64)>,
}

fn ser_ts<S: serde::Serializer>(ms: &u64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&crate::access_log::format_unix_millis(*ms as i64))
}

fn ser_opt_ts<S: serde::Serializer>(ms: &Option<u64>, s: S) -> Result<S::Ok, S::Error> {
    match ms {
        Some(ms) => ser_ts(ms, s),
        None => s.serialize_none(),
    }
}

fn ser_firing<S: serde::Serializer>(m: &BTreeMap<Warning, u64>, s: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeMap;
    let mut map = s.serialize_map(Some(m.len()))?;
    for (w, ms) in m {
        map.serialize_entry(
            w.as_str(),
            &crate::access_log::format_unix_millis(*ms as i64),
        )?;
    }
    map.end()
}

impl TargetStatus {
    fn pending(t: &SloTarget) -> TargetStatus {
        TargetStatus {
            target: t.clone(),
            state: "pending",
            requests: 0,
            bad: 0,
            allowed_bad: 0.0,
            achieved: None,
            budget_remaining: None,
            burn: BURN_WINDOWS.iter().map(|(w, _)| (*w, None)).collect(),
            exhausts_in_hours: None,
            firing: BTreeMap::new(),
            counting_since: None,
            burndown: Vec::new(),
        }
    }
}

/// Whether a warning started or ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Firing,
    Resolved,
}

/// One warning that started or ended.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SloEvent {
    #[serde(rename = "ts", serialize_with = "ser_ts")]
    pub ts_ms: u64,
    pub target: String,
    pub warning: Warning,
    pub change: Change,
    /// `route orders`, `project shop` or `all routes`.
    pub scope: String,
    pub objective: f64,
    pub latency_ms: Option<u64>,
    pub window_days: u64,
    pub budget_remaining: Option<f64>,
    /// For burn warnings: the windows that set it off, their burn rates
    /// and the rate they had to pass.
    pub long_secs: u64,
    pub short_secs: u64,
    pub burn_long: Option<f64>,
    pub burn_short: Option<f64>,
    pub threshold: f64,
    pub exhausts_in_hours: Option<f64>,
    #[serde(rename = "since", serialize_with = "ser_ts")]
    pub since_ms: u64,
    /// Whether this target emails at all.
    #[serde(skip)]
    pub email: bool,
    /// `sending`, `sent`, `failed: ...` or `log only`.
    pub delivery: String,
}

/// Works out each target's budget and warnings from counter snapshots.
/// Pure apart from the clock values it is given, so it can be tested
/// without waiting.
#[derive(Default)]
pub struct Evaluator {
    histories: HashMap<String, History>,
    /// Each target's running totals at the last check, under its history
    /// key; the first check of a target only takes these.
    last: HashMap<String, (String, u64, u64)>,
    /// Warnings firing, by target, with when each started.
    firing: HashMap<String, BTreeMap<Warning, u64>>,
    statuses: Vec<TargetStatus>,
}

fn burn(total: u64, bad: u64, objective: f64) -> Option<f64> {
    (total > 0).then_some((bad as f64 / total as f64) / (1.0 - objective / 100.0))
}

impl Evaluator {
    /// Adds the traffic since the last check and checks every target.
    /// Returns the warnings that started or ended.
    pub fn observe(
        &mut self,
        now_ms: u64,
        snap: &Snapshot,
        cfg: &Config,
        targets: &[SloTarget],
    ) -> Vec<SloEvent> {
        let names: HashSet<&str> = targets.iter().map(|t| t.name.as_str()).collect();
        self.histories.retain(|n, _| names.contains(n.as_str()));
        self.last.retain(|n, _| names.contains(n.as_str()));
        self.firing.retain(|n, _| names.contains(n.as_str()));

        let mut events = Vec::new();
        let mut statuses = Vec::new();
        for t in targets {
            let key = history_key(t);
            let h = self.histories.entry(t.name.clone()).or_default();
            if h.key != key {
                *h = History {
                    key: key.clone(),
                    ..History::default()
                };
                self.firing.remove(&t.name);
            }
            let (total, bad) = totals(t, cfg, snap);
            match self.last.get(&t.name) {
                Some((k, t0, b0)) if *k == key => {
                    h.add(now_ms, total.saturating_sub(*t0), bad.saturating_sub(*b0));
                }
                // First sight: only the start line, or everything the
                // route had before would land in this minute.
                _ => h.add(now_ms, 0, 0),
            }
            self.last.insert(t.name.clone(), (key, total, bad));

            let (st, mut evs) = self.check(t, now_ms);
            statuses.push(st);
            events.append(&mut evs);
        }
        self.statuses = statuses;
        events
    }

    fn check(&mut self, t: &SloTarget, now_ms: u64) -> (TargetStatus, Vec<SloEvent>) {
        let h = &self.histories[&t.name];
        let obj = t.objective;
        let window = t.window_days * 86400;
        let (total, bad) = h.sum(now_ms, window);
        let allowed = total as f64 * (1.0 - obj / 100.0);
        let remaining = (total > 0).then_some(100.0 * (1.0 - bad as f64 / allowed));
        let burn_of = |secs| {
            let (n, b) = h.sum(now_ms, secs);
            (n, burn(n, b, obj))
        };
        let burn1h = burn_of(3600).1;
        let exhausts = match (remaining, burn1h) {
            (Some(r), Some(b)) if r > 0.0 && b > 0.0 => {
                Some(r / 100.0 * (t.window_days * 24) as f64 / b)
            }
            _ => None,
        };

        // Which warnings hold now, with the check that set each off.
        let mut now_on: BTreeMap<Warning, Option<&BurnCheck>> = BTreeMap::new();
        for c in &CHECKS {
            let (n_long, b_long) = burn_of(c.long_secs);
            let (_, b_short) = burn_of(c.short_secs);
            let limit = c.threshold(t.window_days);
            if n_long >= t.min_requests.max(1)
                && b_long.is_some_and(|b| b > limit)
                && b_short.is_some_and(|b| b > limit)
            {
                now_on.entry(c.warning).or_insert(Some(c));
            }
        }
        if total >= t.min_requests.max(1) && remaining.is_some_and(|r| r <= 0.0) {
            now_on.insert(Warning::BudgetExhausted, None);
        }

        let firing = self.firing.entry(t.name.clone()).or_default();
        let mut events = Vec::new();
        let event = |w: Warning, change, since_ms, check: Option<&BurnCheck>| {
            // A resolved burn warning reports the first check of its kind.
            let c = check.or_else(|| CHECKS.iter().find(|c| c.warning == w));
            let (long_secs, short_secs, threshold) = match (w, c) {
                (Warning::BudgetExhausted, _) | (_, None) => (window, 0, 0.0),
                (_, Some(c)) => (c.long_secs, c.short_secs, c.threshold(t.window_days)),
            };
            SloEvent {
                ts_ms: now_ms,
                target: t.name.clone(),
                warning: w,
                change,
                scope: scope(t),
                objective: obj,
                latency_ms: t.latency_ms,
                window_days: t.window_days,
                budget_remaining: remaining,
                long_secs,
                short_secs,
                burn_long: (short_secs > 0).then(|| burn_of(long_secs).1).flatten(),
                burn_short: (short_secs > 0).then(|| burn_of(short_secs).1).flatten(),
                threshold,
                exhausts_in_hours: exhausts,
                since_ms,
                email: t.email,
                delivery: String::new(),
            }
        };
        for w in Warning::ALL {
            match (firing.get(&w).copied(), now_on.get(&w)) {
                (None, Some(c)) => {
                    firing.insert(w, now_ms);
                    events.push(event(w, Change::Firing, now_ms, *c));
                }
                (Some(since), None) => {
                    firing.remove(&w);
                    events.push(event(w, Change::Resolved, since, None));
                }
                _ => {}
            }
        }

        let state = if firing.contains_key(&Warning::BudgetExhausted) {
            "budget_exhausted"
        } else if firing.contains_key(&Warning::FastBurn) {
            "fast_burn"
        } else if firing.contains_key(&Warning::SlowBurn) {
            "slow_burn"
        } else if total == 0 {
            "no_data"
        } else {
            "ok"
        };

        // The budget left as the window went by: what was spent from its
        // start up to each hour, against the budget of the whole window.
        let mut burndown = Vec::new();
        if allowed > 0.0 {
            let from = (now_ms / 3_600_000).saturating_sub(window / 3600);
            let mut spent = 0u64;
            for b in h.hours.iter().filter(|b| b.at > from) {
                spent += b.bad;
                let at = ((b.at + 1) * 3_600_000).min(now_ms);
                burndown.push((at, 100.0 * (1.0 - spent as f64 / allowed)));
            }
        }

        let status = TargetStatus {
            target: t.clone(),
            state,
            requests: total,
            bad,
            allowed_bad: allowed,
            achieved: (total > 0).then_some(100.0 * (1.0 - bad as f64 / total as f64)),
            budget_remaining: remaining,
            burn: BURN_WINDOWS
                .iter()
                .map(|(w, secs)| (*w, burn_of(*secs).1))
                .collect(),
            exhausts_in_hours: exhausts,
            firing: firing.clone(),
            counting_since: h.since_ms(),
            burndown,
        };
        (status, events)
    }

    pub fn status(&self) -> &[TargetStatus] {
        &self.statuses
    }

    /// The counts to write to the state file.
    fn saved(&self) -> Saved {
        Saved {
            version: 1,
            targets: self
                .histories
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        }
    }

    /// Takes counts read from the state file, for targets that have none
    /// of their own yet.
    fn restore(&mut self, saved: Saved) {
        for (name, h) in saved.targets {
            if self.histories.get(&name).is_none_or(|m| m.hours.is_empty()) {
                self.histories.insert(name, h);
            }
        }
    }
}

/// The state file's contents.
#[derive(Debug, Serialize, Deserialize, Default)]
struct Saved {
    version: u32,
    targets: BTreeMap<String, History>,
}

fn load(path: &str) -> Result<Option<Saved>, String> {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b)
            .map(Some)
            .map_err(|e| format!("cannot read {path}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {path}: {e}")),
    }
}

/// Writes the state file through a temporary file, so a crash mid-write
/// leaves the old one.
fn save(path: &str, data: &[u8]) -> Result<(), String> {
    let tmp = format!("{path}.tmp");
    std::fs::write(&tmp, data)
        .and_then(|_| std::fs::rename(&tmp, path))
        .map_err(|e| format!("cannot write {path}: {e}"))
}

fn span_text(secs: u64) -> String {
    match secs {
        s if s % 86400 == 0 => format!("{} days", s / 86400),
        s if s % 3600 == 0 => format!("{} h", s / 3600),
        s => format!("{} min", s / 60),
    }
}

fn pct(v: f64) -> String {
    // Enough digits to tell 99.9 from 99.95.
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{s}%")
}

fn hours_text(h: f64) -> String {
    if h < 1.0 {
        format!("{:.0} min", (h * 60.0).max(1.0))
    } else if h < 48.0 {
        format!("{h:.0} h")
    } else {
        format!("{:.0} days", h / 24.0)
    }
}

/// What a target promises, as one sentence part: `99.9% of requests
/// answered without a 5xx in under 300 ms, over 30 days`.
pub fn objective_text(objective: f64, latency_ms: Option<u64>, window_days: u64) -> String {
    let speed = latency_ms
        .map(|l| format!(" in {}", format_value(AlertMetric::LatencyP95Ms, l as f64)))
        .unwrap_or_default();
    format!(
        "{} of requests answered without a 5xx{speed}, over {window_days} days",
        pct(objective)
    )
}

/// The email for one warning.
pub fn email_for(cfg: &AlertEmailConfig, e: &SloEvent, gateway: &str) -> smtp::Message {
    let left = e
        .budget_remaining
        .map(|r| format!("{r:.1}%"))
        .unwrap_or_else(|| "no data".into());
    let bad_is = match e.latency_ms {
        Some(l) => format!(
            "failed or took longer than {}",
            format_value(AlertMetric::LatencyP95Ms, l as f64)
        ),
        None => "failed".to_string(),
    };
    let rate = |b: Option<f64>| b.map(|b| format!("{b:.1}x")).unwrap_or_else(|| "-".into());
    let (word, what) = match (e.change, e.warning) {
        (Change::Firing, Warning::FastBurn) => ("FIRING", "burning its error budget fast"),
        (Change::Firing, Warning::SlowBurn) => ("FIRING", "burning its error budget"),
        (Change::Firing, Warning::BudgetExhausted) => ("FIRING", "error budget used up"),
        (Change::Resolved, Warning::FastBurn) => ("RESOLVED", "no longer burning fast"),
        (Change::Resolved, Warning::SlowBurn) => ("RESOLVED", "no longer burning its budget"),
        (Change::Resolved, Warning::BudgetExhausted) => ("RESOLVED", "error budget back"),
    };
    let subject = format!(
        "{} {word}: {} {what} - {left} left on {}",
        cfg.subject_prefix, e.target, e.scope
    );
    let allowed = pct(100.0 - e.objective);
    let headline = match (e.change, e.warning) {
        (Change::Firing, Warning::FastBurn) => format!(
            "Reliability target {} is using up its error budget fast: at this rate it is gone in a day or two.",
            e.target
        ),
        (Change::Firing, Warning::SlowBurn) => format!(
            "Reliability target {} is using up its error budget faster than it can last the {} days.",
            e.target, e.window_days
        ),
        (Change::Firing, Warning::BudgetExhausted) => format!(
            "Reliability target {} has used up its error budget: more than {allowed} of requests on {} {bad_is} over the last {} days.",
            e.target, e.scope, e.window_days
        ),
        (Change::Resolved, Warning::BudgetExhausted) => format!(
            "Reliability target {} is back within its error budget.",
            e.target
        ),
        (Change::Resolved, _) => format!(
            "Reliability target {} is no longer burning its error budget at that rate.",
            e.target
        ),
    };
    let mut body = format!("{headline}\n\n");
    if e.warning != Warning::BudgetExhausted && e.change == Change::Firing {
        body.push_str(&format!(
            "Over the last {}, requests on {} that {bad_is} used the budget {} as fast as it can last (warns above {:.1}x); over the last {} it is {}. The objective allows {allowed} of requests to be bad.\n",
            span_text(e.long_secs),
            e.scope,
            rate(e.burn_long),
            e.threshold,
            span_text(e.short_secs),
            rate(e.burn_short),
        ));
        if let Some(h) = e.exhausts_in_hours {
            body.push_str(&format!(
                "At the last hour's rate, the {left} of the budget left runs out in {}.\n",
                hours_text(h)
            ));
        }
        body.push('\n');
    }
    let ts = |ms: u64| crate::access_log::format_unix_millis(ms as i64);
    let mut rows = vec![
        ("Target", e.target.clone()),
        ("Scope", e.scope.clone()),
        (
            "Objective",
            objective_text(e.objective, e.latency_ms, e.window_days),
        ),
        ("Budget left", left),
    ];
    if e.warning != Warning::BudgetExhausted {
        rows.push((
            "Burn rate",
            format!(
                "{} over {}, {} over {}",
                rate(e.burn_long),
                span_text(e.long_secs),
                rate(e.burn_short),
                span_text(e.short_secs)
            ),
        ));
    }
    rows.push(("Firing since", ts(e.since_ms)));
    if e.change == Change::Resolved {
        rows.push(("Resolved at", ts(e.ts_ms)));
    }
    rows.push(("Gateway", gateway.to_string()));
    for (k, v) in rows {
        body.push_str(&format!("{:<13} {v}\n", format!("{k}:")));
    }
    body.push_str("\nSee the Reliability tab of the Dwarpal admin dashboard for every target.\n");
    smtp::Message { subject, body }
}

/// How the state file is doing, for the dashboard.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
struct StoreInfo {
    #[serde(serialize_with = "ser_opt_ts")]
    last_saved: Option<u64>,
    error: Option<String>,
}

/// What the dashboard reads: each target's state and recent warnings.
#[derive(Default)]
pub struct Board {
    inner: Mutex<BoardInner>,
}

#[derive(Default)]
struct BoardInner {
    targets: Vec<TargetStatus>,
    history: VecDeque<SloEvent>,
    last_check_ms: Option<u64>,
    store: StoreInfo,
}

impl Board {
    fn lock(&self) -> std::sync::MutexGuard<'_, BoardInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_delivery(&self, e: &SloEvent, delivery: &str) {
        let mut b = self.lock();
        if let Some(h) = b.history.iter_mut().find(|h| {
            h.ts_ms == e.ts_ms
                && h.target == e.target
                && h.warning == e.warning
                && h.change == e.change
        }) {
            h.delivery = delivery.to_string();
        }
    }

    fn push(&self, e: SloEvent) {
        let mut b = self.lock();
        if b.history.len() == HISTORY_LIMIT {
            b.history.pop_back();
        }
        b.history.push_front(e);
    }

    /// The dashboard's view. With no `[slo]` section the list is empty.
    pub fn view(&self, cfg: &Config) -> serde_json::Value {
        let b = self.lock();
        let slo = cfg.slo.as_ref();
        let targets: Vec<TargetStatus> = slo
            .map(|s| {
                s.targets
                    .iter()
                    .map(|t| {
                        // One saved since the last check shows as waiting.
                        b.targets
                            .iter()
                            .find(|s| s.target == *t)
                            .cloned()
                            .unwrap_or_else(|| TargetStatus::pending(t))
                    })
                    .collect()
            })
            .unwrap_or_default();
        serde_json::json!({
            "enabled": slo.is_some(),
            "check_interval_secs": CHECK_SECS,
            "email": cfg.alerts.as_ref().is_some_and(|a| a.email.is_some()),
            "state_file": slo.is_some_and(|s| !s.state_file.is_empty()),
            "store": b.store,
            "last_check": b.last_check_ms.map(|ms| crate::access_log::format_unix_millis(ms as i64)),
            "checks": CHECKS.iter().map(|c| serde_json::json!({
                "warning": c.warning,
                "long_secs": c.long_secs,
                "short_secs": c.short_secs,
                "budget_share": c.share,
            })).collect::<Vec<_>>(),
            "targets": targets,
            "history": b.history,
        })
    }

    /// Each checked target, for Prometheus.
    pub fn targets(&self) -> Vec<TargetStatus> {
        self.lock().targets.clone()
    }
}

/// One JSON line on stdout, beside the access log.
fn log_event(e: &SloEvent) {
    use std::io::Write;
    let mut v = serde_json::to_value(e).unwrap_or_default();
    if let Some(m) = v.as_object_mut() {
        m.remove("delivery");
    }
    v["kind"] = serde_json::json!("slo");
    v["ts"] = serde_json::json!(crate::access_log::now_rfc3339());
    let _ = writeln!(std::io::stdout().lock(), "{v}");
}

async fn send_queued(shared: Arc<Shared>, mut queue: tokio::sync::mpsc::Receiver<SloEvent>) {
    while let Some(e) = queue.recv().await {
        let outcome = crate::alerts::send_with_retries(
            &shared,
            &format!("reliability warning for {}", e.target),
            |email, gw| email_for(email, &e, gw),
            |o| shared.slo.set_delivery(&e, o),
        )
        .await;
        shared.slo.set_delivery(&e, &outcome);
    }
}

/// Every different latency threshold the targets use.
fn latencies(s: &SloConfig) -> Vec<u64> {
    s.targets.iter().filter_map(|t| t.latency_ms).collect()
}

/// Background service that checks the reliability targets of whichever
/// runtime is current and sends the warnings.
pub struct SloService {
    pub shared: Arc<Shared>,
}

impl SloService {
    fn write(&self, eval: &Evaluator, path: &str, now_ms: u64) {
        let data = serde_json::to_vec(&eval.saved()).unwrap_or_default();
        let result = save(path, &data);
        let mut b = self.shared.slo.lock();
        match result {
            Ok(()) => {
                b.store.last_saved = Some(now_ms);
                b.store.error = None;
            }
            Err(m) => {
                if b.store.error.as_deref() != Some(m.as_str()) {
                    eprintln!("dwarpal: {m}");
                }
                b.store.error = Some(m);
            }
        }
    }
}

#[async_trait]
impl BackgroundService for SloService {
    async fn start(&self, mut shutdown: ShutdownWatch) {
        let mut eval = Evaluator::default();
        let (tx, rx) = tokio::sync::mpsc::channel(HISTORY_LIMIT);
        let sender = tokio::spawn(send_queued(Arc::clone(&self.shared), rx));
        // The state file read last, and when the counts were last written.
        let mut loaded = String::new();
        let mut saved_ms = 0u64;
        loop {
            let rt = self.shared.current();
            let path = rt
                .cfg
                .slo
                .as_ref()
                .map(|s| s.state_file.clone())
                .unwrap_or_default();
            let wait = match &rt.cfg.slo {
                None => {
                    self.shared.stats.set_slo_latencies(&[]);
                    let mut b = self.shared.slo.lock();
                    b.targets.clear();
                    b.last_check_ms = None;
                    Duration::from_secs(5)
                }
                Some(cfg) => {
                    if !path.is_empty() && path != loaded {
                        loaded = path.clone();
                        match load(&path) {
                            Ok(Some(s)) => eval.restore(s),
                            Ok(None) => {}
                            Err(m) => {
                                eprintln!("dwarpal: {m}; reliability targets start over");
                                self.shared.slo.lock().store.error = Some(m);
                            }
                        }
                    }
                    self.shared.stats.set_slo_latencies(&latencies(cfg));
                    let now_ms = crate::access_log::now_ms();
                    let snap = self.shared.stats.snapshot();
                    let events = eval.observe(now_ms, &snap, &rt.cfg, &cfg.targets);
                    {
                        let mut b = self.shared.slo.lock();
                        b.targets = eval.status().to_vec();
                        b.last_check_ms = Some(now_ms);
                    }
                    let email = rt.cfg.alerts.as_ref().is_some_and(|a| a.email.is_some());
                    for mut e in events {
                        log_event(&e);
                        let send = email && e.email;
                        e.delivery = if send { "sending" } else { "log only" }.to_string();
                        self.shared.slo.push(e.clone());
                        if send && tx.try_send(e.clone()).is_err() {
                            self.shared
                                .slo
                                .set_delivery(&e, "failed: too many warnings waiting to be sent");
                        }
                    }
                    if !path.is_empty() && now_ms.saturating_sub(saved_ms) >= SAVE_EVERY_MS {
                        saved_ms = now_ms;
                        self.write(&eval, &path, now_ms);
                    }
                    Duration::from_secs(CHECK_SECS)
                }
            };
            tokio::select! {
                _ = shutdown.changed() => {
                    if !path.is_empty() && rt.cfg.slo.is_some() {
                        self.write(&eval, &path, crate::access_log::now_ms());
                    }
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
    use crate::stats::{Event, Stats};

    fn target(name: &str) -> SloTarget {
        SloTarget {
            name: name.into(),
            route: "a".into(),
            project: String::new(),
            objective: 99.0,
            latency_ms: None,
            window_days: 30,
            min_requests: 20,
            email: true,
        }
    }

    fn cfg() -> Config {
        let text = r#"
            [server]
            listen = "127.0.0.1:8080"
            [[upstream]]
            name = "u"
            targets = ["127.0.0.1:9000"]
            [[project]]
            name = "shop"
            [[route]]
            name = "a"
            path_prefix = "/a"
            upstream = "u"
            project = "shop"
            [[route]]
            name = "b"
            path_prefix = "/b"
            upstream = "u"
        "#;
        toml::from_str(text).unwrap()
    }

    fn hit(s: &Stats, route: &str, status: u16, ms: f64) {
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
            outcome: "proxied",
        });
    }

    const MIN: u64 = 60_000;
    const T0: u64 = 1_800_000_000_000;

    #[test]
    fn budget_counts_5xx_and_slow_requests() {
        let s = Stats::new();
        let c = cfg();
        let mut t = target("fast");
        t.latency_ms = Some(300);
        s.set_slo_latencies(&[300]);
        let mut e = Evaluator::default();
        e.observe(T0, &s.snapshot(), &c, std::slice::from_ref(&t));
        for _ in 0..996 {
            hit(&s, "a", 200, 10.0);
        }
        hit(&s, "a", 200, 400.0); // slow
        hit(&s, "a", 503, 400.0); // 5xx, counted once
        hit(&s, "a", 404, 10.0); // a 4xx is not bad
        hit(&s, "b", 500, 1.0); // another route
        hit(&s, "a", 200, 300.0); // exactly the limit is fine
        assert!(
            e.observe(T0 + MIN, &s.snapshot(), &c, std::slice::from_ref(&t))
                .is_empty()
        );
        let st = &e.status()[0];
        assert_eq!((st.requests, st.bad), (1000, 2));
        // 1% of 1000 may be bad: 10; 2 are, so 80% is left.
        let left = st.budget_remaining.unwrap();
        assert!((left - 80.0).abs() < 1e-9, "{left}");
        assert_eq!(st.state, "ok");
        assert!(st.achieved.unwrap() > 99.79);
        assert_eq!(st.burndown.len(), 1);
    }

    #[test]
    fn first_check_of_a_target_takes_no_old_traffic() {
        let s = Stats::new();
        let c = cfg();
        for _ in 0..100 {
            hit(&s, "a", 500, 1.0);
        }
        let t = target("late");
        let mut e = Evaluator::default();
        assert!(
            e.observe(T0, &s.snapshot(), &c, std::slice::from_ref(&t))
                .is_empty()
        );
        assert_eq!(e.status()[0].requests, 0);
        assert_eq!(e.status()[0].state, "no_data");
    }

    #[test]
    fn fast_burn_needs_both_windows_and_resolves() {
        let s = Stats::new();
        let c = cfg();
        let t = target("shop");
        let ts = std::slice::from_ref(&t);
        let mut e = Evaluator::default();
        e.observe(T0, &s.snapshot(), &c, ts);
        // Three days of good traffic, 6000 an hour, then an hour at 100
        // a minute.
        let mut now = T0;
        for _ in 0..72 {
            for _ in 0..6000 {
                hit(&s, "a", 200, 1.0);
            }
            now += 60 * MIN;
            assert!(e.observe(now, &s.snapshot(), &c, ts).is_empty());
        }
        for _ in 0..60 {
            for _ in 0..100 {
                hit(&s, "a", 200, 1.0);
            }
            now += MIN;
            assert!(e.observe(now, &s.snapshot(), &c, ts).is_empty());
        }
        // Then 30% fail: burn 30 against 14.4 (1% allowed). After one
        // minute the 5 min window burns fast but the hour does not yet.
        let bad_minute = |s: &Stats| {
            for i in 0..100 {
                hit(s, "a", if i < 30 { 500 } else { 200 }, 1.0);
            }
        };
        bad_minute(&s);
        now += MIN;
        assert!(e.observe(now, &s.snapshot(), &c, ts).is_empty());
        let mut fired = Vec::new();
        for _ in 0..40 {
            bad_minute(&s);
            now += MIN;
            fired.extend(e.observe(now, &s.snapshot(), &c, ts));
            if !fired.is_empty() {
                break;
            }
        }
        assert_eq!(fired.len(), 1, "{fired:?}");
        assert_eq!(fired[0].warning, Warning::FastBurn);
        assert_eq!(fired[0].change, Change::Firing);
        assert_eq!((fired[0].long_secs, fired[0].short_secs), (3600, 300));
        assert!(fired[0].burn_long.unwrap() > 14.4);
        assert_eq!(e.status()[0].state, "fast_burn");
        assert!(e.status()[0].exhausts_in_hours.is_some());
        // Good again: the 5 min window clears it within minutes, while the
        // hour still shows the burn.
        let mut resolved = Vec::new();
        for _ in 0..10 {
            for _ in 0..100 {
                hit(&s, "a", 200, 1.0);
            }
            now += MIN;
            resolved.extend(e.observe(now, &s.snapshot(), &c, ts));
            if resolved.iter().any(|x| x.warning == Warning::FastBurn) {
                break;
            }
        }
        let r = resolved
            .iter()
            .find(|x| x.warning == Warning::FastBurn)
            .expect("fast burn resolves");
        assert_eq!(r.change, Change::Resolved);
        assert!(e.status()[0].burn["1h"].unwrap() > 1.0);
    }

    #[test]
    fn overspent_budget_warns_and_a_quiet_route_never_does() {
        let s = Stats::new();
        let c = cfg();
        let mut t = target("t");
        t.min_requests = 50;
        let ts = std::slice::from_ref(&t);
        let mut e = Evaluator::default();
        e.observe(T0, &s.snapshot(), &c, ts);
        // A handful of requests, all failing: too few to judge.
        for _ in 0..10 {
            hit(&s, "a", 500, 1.0);
        }
        assert!(e.observe(T0 + MIN, &s.snapshot(), &c, ts).is_empty());
        assert!(e.status()[0].budget_remaining.unwrap() < 0.0);
        for _ in 0..50 {
            hit(&s, "a", 500, 1.0);
        }
        let ev = e.observe(T0 + 2 * MIN, &s.snapshot(), &c, ts);
        let kinds: Vec<_> = ev.iter().map(|x| x.warning).collect();
        assert!(kinds.contains(&Warning::BudgetExhausted), "{kinds:?}");
        assert!(kinds.contains(&Warning::FastBurn), "{kinds:?}");
        assert_eq!(e.status()[0].state, "budget_exhausted");
    }

    #[test]
    fn project_scope_and_changed_targets_start_over() {
        let s = Stats::new();
        let c = cfg();
        let mut t = target("p");
        t.route.clear();
        t.project = "shop".into();
        let mut all = target("all");
        all.route.clear();
        let mut e = Evaluator::default();
        e.observe(T0, &s.snapshot(), &c, &[t.clone(), all.clone()]);
        hit(&s, "a", 200, 1.0);
        hit(&s, "b", 200, 1.0);
        e.observe(T0 + MIN, &s.snapshot(), &c, &[t.clone(), all.clone()]);
        assert_eq!(e.status()[0].requests, 1, "only the project's route");
        assert_eq!(e.status()[1].requests, 2, "every route");
        assert_eq!(scope(&t), "project shop");
        // A new objective keeps the counts; a new scope does not.
        t.objective = 99.9;
        e.observe(T0 + 2 * MIN, &s.snapshot(), &c, std::slice::from_ref(&t));
        assert_eq!(e.status()[0].requests, 1);
        t.project.clear();
        t.route = "b".into();
        e.observe(T0 + 3 * MIN, &s.snapshot(), &c, std::slice::from_ref(&t));
        assert_eq!(e.status()[0].requests, 0);
    }

    #[test]
    fn windows_by_minute_and_by_hour() {
        let mut h = History::default();
        let hour = 3_600_000;
        // One request a minute for 8 hours, the last hour all bad.
        for m in 0..480u64 {
            h.add(T0 + m * MIN, 1, u64::from(m >= 420));
        }
        let now = T0 + 479 * MIN;
        assert_eq!(h.sum(now, 300), (5, 5));
        assert_eq!(h.sum(now, 3600), (60, 60));
        assert_eq!(h.minutes.len() as u64, MINUTES_KEPT);
        // Longer windows go by whole hours.
        let (n, bad) = h.sum(now, 86400);
        assert_eq!((n, bad), (480, 60));
        assert!(h.hours.len() >= 8);
        // Old hours fall out past the longest window.
        h.add(now + HOURS_KEPT * hour, 0, 0);
        assert_eq!(h.hours.len(), 1);
        assert_eq!(h.sum(now + HOURS_KEPT * hour, 86400), (0, 0));
    }

    #[test]
    fn thresholds_scale_with_the_window() {
        assert!((CHECKS[0].threshold(30) - 14.4).abs() < 1e-9);
        assert!((CHECKS[1].threshold(30) - 6.0).abs() < 1e-9);
        assert!((CHECKS[2].threshold(30) - 1.0).abs() < 1e-9);
        assert!((CHECKS[0].threshold(7) - 3.36).abs() < 1e-9);
    }

    #[test]
    fn counts_survive_a_restart_through_the_state_file() {
        let dir = std::env::temp_dir().join(format!("dwarpal-slo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("slo.json");
        let path = path.to_str().unwrap();
        let c = cfg();
        let t = target("kept");
        let s = Stats::new();
        let mut e = Evaluator::default();
        e.observe(T0, &s.snapshot(), &c, std::slice::from_ref(&t));
        for _ in 0..40 {
            hit(&s, "a", 200, 1.0);
        }
        hit(&s, "a", 500, 1.0);
        e.observe(T0 + MIN, &s.snapshot(), &c, std::slice::from_ref(&t));
        save(path, &serde_json::to_vec(&e.saved()).unwrap()).unwrap();

        // A new process: empty counters, counts from the file.
        let s = Stats::new();
        let mut e = Evaluator::default();
        e.restore(load(path).unwrap().unwrap());
        e.observe(T0 + 2 * MIN, &s.snapshot(), &c, std::slice::from_ref(&t));
        hit(&s, "a", 200, 1.0);
        e.observe(T0 + 3 * MIN, &s.snapshot(), &c, std::slice::from_ref(&t));
        assert_eq!((e.status()[0].requests, e.status()[0].bad), (42, 1));
        assert!(
            load(dir.join("missing.json").to_str().unwrap())
                .unwrap()
                .is_none()
        );
        std::fs::write(path, b"not json").unwrap();
        assert!(load(path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn email_says_what_burns_and_how_long_is_left() {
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
        let e = SloEvent {
            ts_ms: T0,
            target: "checkout".into(),
            warning: Warning::FastBurn,
            change: Change::Firing,
            scope: "route orders".into(),
            objective: 99.9,
            latency_ms: Some(300),
            window_days: 30,
            budget_remaining: Some(82.04),
            long_secs: 3600,
            short_secs: 300,
            burn_long: Some(15.2),
            burn_short: Some(18.0),
            threshold: 14.4,
            exhausts_in_hours: Some(38.9),
            since_ms: T0,
            email: true,
            delivery: String::new(),
        };
        let m = email_for(&cfg, &e, "gw");
        assert_eq!(
            m.subject,
            "[dwarpal] FIRING: checkout burning its error budget fast - 82.0% left on route orders"
        );
        assert!(
            m.body
                .contains("failed or took longer than 300 ms used the budget 15.2x"),
            "{}",
            m.body
        );
        assert!(m.body.contains("runs out in 39 h"), "{}", m.body);
        assert!(
            m.body
                .contains("99.9% of requests answered without a 5xx in 300 ms, over 30 days"),
            "{}",
            m.body
        );
        let done = SloEvent {
            change: Change::Resolved,
            warning: Warning::BudgetExhausted,
            ..e
        };
        let m = email_for(&cfg, &done, "gw");
        assert!(
            m.subject
                .starts_with("[dwarpal] RESOLVED: checkout error budget back")
        );
        assert!(!m.body.contains("Burn rate"));
    }
}
