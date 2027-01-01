// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! In-memory traffic counters, a latency histogram and a short list of
//! recent requests, for the admin dashboard and the Prometheus metrics.
//! Counters reset when the process restarts.

use dashmap::DashMap;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// How many recent requests the dashboard can show.
pub const RECENT_LIMIT: usize = 200;

/// Most requests per second copied into the recent list. Counters still
/// count every request; past this rate the list shows a sample.
pub const RECENT_PER_SEC: u64 = 500;

/// How many failed requests (status 400 or above) the error log keeps.
pub const ERRORS_LIMIT: usize = 2000;

/// Most failed requests per second copied into the error log. Counters
/// still count every one; past this rate the log shows a sample.
pub const ERRORS_PER_SEC: u64 = 200;

/// Route name used for requests that matched no route.
pub const NO_ROUTE: &str = "(no route)";

/// Upper bounds of the latency histogram's buckets, in seconds. A request
/// slower than the last bound counts only in the `+Inf` bucket.
pub const LATENCY_BOUNDS: [f64; 14] = [
    0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

/// Most latency thresholds counted per request for reliability targets.
pub const SLO_SLOTS: usize = crate::config::MAX_SLO_LATENCIES;

#[derive(Default)]
struct Counters {
    requests: AtomicU64,
    status_2xx: AtomicU64,
    status_3xx: AtomicU64,
    status_4xx: AtomicU64,
    status_5xx: AtomicU64,
    rate_limited: AtomicU64,
    auth_failed: AtomicU64,
    upstream_errors: AtomicU64,
    /// Sum of request durations in microseconds, for the average.
    total_micros: AtomicU64,
    /// Requests per latency bucket (not cumulative); the last one is +Inf.
    latency: [AtomicU64; LATENCY_BOUNDS.len() + 1],
    /// Requests not answered 5xx but slower than each of the `slo_bounds`,
    /// by slot.
    slow: [AtomicU64; SLO_SLOTS],
}

/// One finished request, borrowed from the proxy. Counting it allocates
/// nothing; it is copied only when it goes into the recent list.
#[derive(Debug, Clone, Copy)]
pub struct Event<'a> {
    pub ts_ms: u64,
    pub request_id: &'a str,
    pub method: &'a str,
    pub path: &'a str,
    pub route: Option<&'a str>,
    pub consumer: Option<&'a str>,
    /// The consumer signed in with an API key, not a token or a client
    /// certificate, which can carry the same name.
    pub by_key: bool,
    pub status: u16,
    pub duration_ms: f64,
    pub outcome: &'a str,
}

fn ser_ts<S: serde::Serializer>(ms: &u64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&crate::access_log::format_unix_millis(*ms as i64))
}

/// One failed request in the error log, with its time also as Unix
/// milliseconds so the dashboard can ask for what came after it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ErrorEntry {
    pub ts_ms: u64,
    #[serde(flatten)]
    pub request: RecentRequest,
}

/// One finished request, as the dashboard shows it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RecentRequest {
    #[serde(rename = "ts", serialize_with = "ser_ts")]
    pub ts_ms: u64,
    pub request_id: String,
    pub method: String,
    pub path: String,
    pub route: Option<String>,
    pub consumer: Option<String>,
    pub status: u16,
    pub duration_ms: f64,
    pub outcome: String,
    /// The consumer signed in with an API key: only these show in the
    /// portal, which is for API key users.
    #[serde(skip)]
    pub by_key: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RouteSnapshot {
    pub route: String,
    pub requests: u64,
    pub status_2xx: u64,
    pub status_3xx: u64,
    pub status_4xx: u64,
    pub status_5xx: u64,
    pub rate_limited: u64,
    pub auth_failed: u64,
    pub upstream_errors: u64,
    pub avg_ms: f64,
    /// Sum of request durations, in microseconds.
    #[serde(skip)]
    pub total_micros: u64,
    /// Requests per latency bucket of `LATENCY_BOUNDS`, not cumulative; the
    /// last entry is for requests slower than every bound. The dashboard's
    /// Observability tab reads latency percentiles from it.
    pub latency: Vec<u64>,
    /// For each latency threshold of the reliability targets, in
    /// milliseconds: how many requests not answered 5xx took longer. See
    /// [`Stats::set_slo_latencies`].
    #[serde(skip)]
    pub slower_than: Vec<(u64, u64)>,
}

/// One API user's traffic since the gateway started, for the portal.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct ConsumerUsage {
    pub requests: u64,
    pub status_2xx: u64,
    pub status_4xx: u64,
    pub status_5xx: u64,
    pub rate_limited: u64,
    /// When the last request came, or `None` if there was none.
    #[serde(serialize_with = "ser_opt_ts")]
    pub last_request: Option<u64>,
}

fn ser_opt_ts<S: serde::Serializer>(ms: &Option<u64>, s: S) -> Result<S::Ok, S::Error> {
    match ms {
        Some(ms) => ser_ts(ms, s),
        None => s.serialize_none(),
    }
}

#[derive(Default)]
struct ConsumerCounters {
    requests: AtomicU64,
    status_2xx: AtomicU64,
    status_4xx: AtomicU64,
    status_5xx: AtomicU64,
    rate_limited: AtomicU64,
    last_ms: AtomicU64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub uptime_secs: u64,
    pub total_requests: u64,
    pub routes: Vec<RouteSnapshot>,
    pub recent: Vec<RecentRequest>,
}

pub struct Stats {
    started: Instant,
    total: AtomicU64,
    routes: DashMap<String, Counters>,
    /// Per API user, by key name. Only requests with a valid key count, so
    /// this holds at most one entry per key.
    consumers: DashMap<String, ConsumerCounters>,
    recent: Mutex<VecDeque<RecentRequest>>,
    /// The second the sample budget belongs to, and how much of it is used.
    sample_sec: AtomicU64,
    sample_used: AtomicU64,
    /// Failed requests, oldest first, with their own budget per second, so
    /// a burst of successes never pushes errors out of view.
    errors: Mutex<VecDeque<ErrorEntry>>,
    error_sec: AtomicU64,
    error_used: AtomicU64,
    /// Latency thresholds in microseconds, one per slot; 0 is a free slot.
    slo_bounds: [AtomicU64; SLO_SLOTS],
    /// Slots at or past this index are all free, so requests skip them.
    slo_used: std::sync::atomic::AtomicUsize,
}

impl Default for Stats {
    fn default() -> Self {
        Stats::new()
    }
}

impl Stats {
    pub fn new() -> Stats {
        Stats {
            started: Instant::now(),
            total: AtomicU64::new(0),
            routes: DashMap::new(),
            consumers: DashMap::new(),
            recent: Mutex::new(VecDeque::with_capacity(RECENT_LIMIT)),
            sample_sec: AtomicU64::new(0),
            sample_used: AtomicU64::new(0),
            errors: Mutex::new(VecDeque::new()),
            error_sec: AtomicU64::new(0),
            error_used: AtomicU64::new(0),
            slo_bounds: Default::default(),
            slo_used: Default::default(),
        }
    }

    /// Sets the latency thresholds, in milliseconds, whose slower requests
    /// are counted (at most [`SLO_SLOTS`]; more are ignored). A threshold
    /// kept from before keeps its slot and its count; a new one takes a
    /// free slot, whose count goes on from where it was, so readers look
    /// at how much counts grow, never at what they hold.
    pub fn set_slo_latencies(&self, ms: &[u64]) {
        let want: Vec<u64> = {
            let mut v: Vec<u64> = ms.iter().filter(|&&m| m > 0).map(|m| m * 1000).collect();
            v.sort_unstable();
            v.dedup();
            v.truncate(SLO_SLOTS);
            v
        };
        let mut have: Vec<u64> = self
            .slo_bounds
            .iter()
            .map(|b| b.load(Ordering::Relaxed))
            .collect();
        for h in have.iter_mut() {
            if !want.contains(h) {
                *h = 0;
            }
        }
        for w in &want {
            if !have.contains(w)
                && let Some(free) = have.iter_mut().find(|h| **h == 0)
            {
                *free = *w;
            }
        }
        for (slot, v) in self.slo_bounds.iter().zip(&have) {
            slot.store(*v, Ordering::Relaxed);
        }
        let used = have.iter().rposition(|&h| h != 0).map_or(0, |i| i + 1);
        self.slo_used.store(used, Ordering::Relaxed);
    }

    pub fn record(&self, r: Event<'_>) {
        self.total.fetch_add(1, Ordering::Relaxed);
        let key = r.route.unwrap_or(NO_ROUTE);
        let count = |c: &Counters| {
            c.requests.fetch_add(1, Ordering::Relaxed);
            let bucket = match r.status {
                200..=299 => &c.status_2xx,
                300..=399 => &c.status_3xx,
                400..=499 => &c.status_4xx,
                _ => &c.status_5xx,
            };
            bucket.fetch_add(1, Ordering::Relaxed);
            match r.outcome {
                "rate_limited" => c.rate_limited.fetch_add(1, Ordering::Relaxed),
                "unauthorized" | "forbidden" => c.auth_failed.fetch_add(1, Ordering::Relaxed),
                "upstream_error" | "no_healthy_upstream" => {
                    c.upstream_errors.fetch_add(1, Ordering::Relaxed)
                }
                _ => 0,
            };
            c.total_micros
                .fetch_add((r.duration_ms * 1000.0) as u64, Ordering::Relaxed);
            let secs = r.duration_ms / 1000.0;
            let bucket = LATENCY_BOUNDS
                .iter()
                .position(|&b| secs <= b)
                .unwrap_or(LATENCY_BOUNDS.len());
            c.latency[bucket].fetch_add(1, Ordering::Relaxed);
            let used = self.slo_used.load(Ordering::Relaxed);
            // A 5xx is already bad, so it is not counted as slow too.
            if used > 0 && r.status < 500 {
                let micros = (r.duration_ms * 1000.0) as u64;
                for (bound, n) in self.slo_bounds[..used].iter().zip(&c.slow) {
                    let b = bound.load(Ordering::Relaxed);
                    if b != 0 && micros > b {
                        n.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        };
        // The route's counters almost always exist: look up by &str first,
        // so the common case allocates nothing.
        match self.routes.get(key) {
            Some(c) => count(&c),
            None => count(&self.routes.entry(key.to_string()).or_default()),
        }

        if let Some(name) = r.consumer.filter(|_| r.by_key) {
            let count = |c: &ConsumerCounters| {
                c.requests.fetch_add(1, Ordering::Relaxed);
                match r.status {
                    200..=299 => c.status_2xx.fetch_add(1, Ordering::Relaxed),
                    400..=499 => c.status_4xx.fetch_add(1, Ordering::Relaxed),
                    500.. => c.status_5xx.fetch_add(1, Ordering::Relaxed),
                    _ => 0,
                };
                if r.outcome == "rate_limited" {
                    c.rate_limited.fetch_add(1, Ordering::Relaxed);
                }
                c.last_ms.fetch_max(r.ts_ms, Ordering::Relaxed);
            };
            match self.consumers.get(name) {
                Some(c) => count(&c),
                None => count(&self.consumers.entry(name.to_string()).or_default()),
            }
        }

        let copy = || RecentRequest {
            ts_ms: r.ts_ms,
            request_id: r.request_id.to_string(),
            method: r.method.to_string(),
            path: r.path.to_string(),
            route: r.route.map(str::to_string),
            consumer: r.consumer.map(str::to_string),
            status: r.status,
            duration_ms: r.duration_ms,
            outcome: r.outcome.to_string(),
            by_key: r.by_key,
        };
        let sec = r.ts_ms / 1000;
        if take_budget(&self.sample_sec, &self.sample_used, sec, RECENT_PER_SEC)
            && let Ok(mut q) = self.recent.lock()
        {
            if q.len() == RECENT_LIMIT {
                q.pop_front();
            }
            q.push_back(copy());
        }
        if r.status >= 400
            && take_budget(&self.error_sec, &self.error_used, sec, ERRORS_PER_SEC)
            && let Ok(mut q) = self.errors.lock()
        {
            if q.len() == ERRORS_LIMIT {
                q.pop_front();
            }
            q.push_back(ErrorEntry {
                ts_ms: r.ts_ms,
                request: copy(),
            });
        }
    }

    /// Failed requests logged after `since_ms` (all of them for 0), newest
    /// first.
    pub fn errors_since(&self, since_ms: u64) -> Vec<ErrorEntry> {
        self.errors
            .lock()
            .map(|q| {
                q.iter()
                    .rev()
                    .take_while(|e| e.ts_ms > since_ms)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// One API user's counts, all zero if they have made no request.
    pub fn consumer_usage(&self, name: &str) -> ConsumerUsage {
        let Some(c) = self.consumers.get(name) else {
            return ConsumerUsage::default();
        };
        let last = c.last_ms.load(Ordering::Relaxed);
        ConsumerUsage {
            requests: c.requests.load(Ordering::Relaxed),
            status_2xx: c.status_2xx.load(Ordering::Relaxed),
            status_4xx: c.status_4xx.load(Ordering::Relaxed),
            status_5xx: c.status_5xx.load(Ordering::Relaxed),
            rate_limited: c.rate_limited.load(Ordering::Relaxed),
            last_request: (last > 0).then_some(last),
        }
    }

    /// One API user's requests from the recent list, newest first.
    pub fn recent_for(&self, name: &str, limit: usize) -> Vec<RecentRequest> {
        self.recent
            .lock()
            .map(|q| {
                q.iter()
                    .rev()
                    .filter(|r| r.by_key && r.consumer.as_deref() == Some(name))
                    .take(limit)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut routes: Vec<RouteSnapshot> = self
            .routes
            .iter()
            .map(|e| {
                let c = e.value();
                let n = c.requests.load(Ordering::Relaxed);
                let micros = c.total_micros.load(Ordering::Relaxed);
                RouteSnapshot {
                    route: e.key().clone(),
                    requests: n,
                    status_2xx: c.status_2xx.load(Ordering::Relaxed),
                    status_3xx: c.status_3xx.load(Ordering::Relaxed),
                    status_4xx: c.status_4xx.load(Ordering::Relaxed),
                    status_5xx: c.status_5xx.load(Ordering::Relaxed),
                    rate_limited: c.rate_limited.load(Ordering::Relaxed),
                    auth_failed: c.auth_failed.load(Ordering::Relaxed),
                    upstream_errors: c.upstream_errors.load(Ordering::Relaxed),
                    avg_ms: if n == 0 {
                        0.0
                    } else {
                        micros as f64 / n as f64 / 1000.0
                    },
                    total_micros: micros,
                    latency: c
                        .latency
                        .iter()
                        .map(|b| b.load(Ordering::Relaxed))
                        .collect(),
                    slower_than: self
                        .slo_bounds
                        .iter()
                        .zip(&c.slow)
                        .filter_map(|(b, n)| {
                            let b = b.load(Ordering::Relaxed);
                            (b != 0).then(|| (b / 1000, n.load(Ordering::Relaxed)))
                        })
                        .collect(),
                }
            })
            .collect();
        routes.sort_by(|a, b| a.route.cmp(&b.route));
        // Newest first.
        let recent = self
            .recent
            .lock()
            .map(|q| q.iter().rev().cloned().collect())
            .unwrap_or_default();
        Snapshot {
            uptime_secs: self.started.elapsed().as_secs(),
            total_requests: self.total.load(Ordering::Relaxed),
            routes,
            recent,
        }
    }
}

/// True while this second's budget lasts: `used` counts calls in the
/// second `cur_sec` holds, and starts again when the second changes.
fn take_budget(cur_sec: &AtomicU64, used: &AtomicU64, sec: u64, limit: u64) -> bool {
    let cur = cur_sec.load(Ordering::Relaxed);
    if sec != cur
        && cur_sec
            .compare_exchange(cur, sec, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    {
        used.store(0, Ordering::Relaxed);
    }
    used.fetch_add(1, Ordering::Relaxed) < limit
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req<'a>(route: Option<&'a str>, status: u16, outcome: &'a str) -> Event<'a> {
        Event {
            ts_ms: 1_000_000,
            request_id: "id",
            method: "GET",
            path: "/",
            route,
            consumer: None,
            by_key: false,
            status,
            duration_ms: 2.0,
            outcome,
        }
    }

    #[test]
    fn recent_list_is_sampled_per_second() {
        let s = Stats::new();
        for _ in 0..(RECENT_PER_SEC + 50) {
            s.record(Event {
                request_id: "old",
                ..req(Some("a"), 200, "proxied")
            });
        }
        // Over budget this second: counted, not listed.
        s.record(Event {
            request_id: "skipped",
            ..req(Some("a"), 200, "proxied")
        });
        assert_eq!(s.snapshot().recent[0].request_id, "old");
        // The next second has a fresh budget.
        s.record(Event {
            ts_ms: 1_001_000,
            request_id: "new",
            ..req(Some("a"), 200, "proxied")
        });
        let snap = s.snapshot();
        assert_eq!(snap.recent[0].request_id, "new");
        assert_eq!(snap.total_requests, RECENT_PER_SEC + 52);
        let json = serde_json::to_value(&snap.recent[0]).unwrap();
        assert_eq!(json["ts"], "1970-01-01T00:16:41.000Z");
    }

    #[test]
    fn counts_by_route_status_and_outcome() {
        let s = Stats::new();
        s.record(req(Some("a"), 200, "proxied"));
        s.record(req(Some("a"), 429, "rate_limited"));
        s.record(req(Some("a"), 401, "unauthorized"));
        s.record(req(Some("a"), 502, "upstream_error"));
        s.record(req(None, 404, "no_route"));
        let snap = s.snapshot();
        assert_eq!(snap.total_requests, 5);
        let a = snap.routes.iter().find(|r| r.route == "a").unwrap();
        assert_eq!(
            (a.requests, a.status_2xx, a.status_4xx, a.status_5xx),
            (4, 1, 2, 1)
        );
        assert_eq!(
            (a.rate_limited, a.auth_failed, a.upstream_errors),
            (1, 1, 1)
        );
        assert_eq!(a.avg_ms, 2.0);
        assert!(snap.routes.iter().any(|r| r.route == NO_ROUTE));
        assert_eq!(snap.recent[0].status, 404, "newest first");
    }

    #[test]
    fn error_log_keeps_failures_only_and_answers_since() {
        let s = Stats::new();
        let at = |ts_ms, status, outcome| Event {
            ts_ms,
            ..req(Some("a"), status, outcome)
        };
        s.record(at(1_000, 200, "proxied"));
        s.record(at(2_000, 502, "upstream_error"));
        s.record(at(3_000, 429, "rate_limited"));
        s.record(at(4_000, 204, "proxied"));
        let all = s.errors_since(0);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].request.status, 429, "newest first");
        assert_eq!(all[1].ts_ms, 2_000);
        let newer = s.errors_since(2_000);
        assert_eq!(newer.len(), 1);
        assert_eq!(newer[0].request.outcome, "rate_limited");
        let v = serde_json::to_value(&newer[0]).unwrap();
        assert_eq!(v["ts_ms"], 3_000);
        assert_eq!(v["status"], 429);
        assert!(v["ts"].is_string());
    }

    #[test]
    fn error_log_is_bounded_and_sampled_per_second() {
        let s = Stats::new();
        for i in 0..(ERRORS_PER_SEC + 50) {
            s.record(Event {
                ts_ms: 5_000 + (i % 1000),
                ..req(Some("a"), 500, "proxied")
            });
        }
        assert_eq!(s.errors_since(0).len() as u64, ERRORS_PER_SEC);
        for sec in 0..(ERRORS_LIMIT as u64 / ERRORS_PER_SEC + 2) {
            for _ in 0..ERRORS_PER_SEC {
                s.record(Event {
                    ts_ms: (10 + sec) * 1000,
                    ..req(Some("a"), 500, "proxied")
                });
            }
        }
        assert_eq!(s.errors_since(0).len(), ERRORS_LIMIT);
    }

    #[test]
    fn snapshot_json_carries_the_latency_buckets() {
        let s = Stats::new();
        s.record(req(Some("a"), 200, "proxied"));
        let v = serde_json::to_value(s.snapshot()).unwrap();
        let buckets = v["routes"][0]["latency"].as_array().unwrap();
        assert_eq!(buckets.len(), LATENCY_BOUNDS.len() + 1);
        // 2 ms falls in the bucket that ends at 2.5 ms.
        assert_eq!(buckets[2], 1);
        assert!(v["routes"][0].get("total_micros").is_none());
    }

    #[test]
    fn counts_per_consumer() {
        let s = Stats::new();
        let alice = |status, outcome| Event {
            consumer: Some("alice"),
            by_key: true,
            ..req(Some("a"), status, outcome)
        };
        s.record(alice(200, "proxied"));
        s.record(alice(429, "rate_limited"));
        s.record(Event {
            ts_ms: 2_000_000,
            ..alice(503, "upstream_error")
        });
        s.record(req(Some("a"), 200, "proxied"));
        // A token's subject or a client certificate with the same name is
        // someone else, and is not counted for the API key user.
        s.record(Event {
            consumer: Some("alice"),
            ..req(Some("a"), 200, "proxied")
        });
        let u = s.consumer_usage("alice");
        assert_eq!(
            (
                u.requests,
                u.status_2xx,
                u.status_4xx,
                u.status_5xx,
                u.rate_limited
            ),
            (3, 1, 1, 1, 1)
        );
        assert_eq!(u.last_request, Some(2_000_000));
        assert_eq!(s.consumer_usage("bob"), ConsumerUsage::default());
        let mine = s.recent_for("alice", 10);
        assert_eq!(mine.len(), 3);
        assert_eq!(mine[0].status, 503, "newest first");
        assert!(s.recent_for("bob", 10).is_empty());
    }

    #[test]
    fn counts_requests_slower_than_slo_latencies() {
        let s = Stats::new();
        let at = |ms| Event {
            duration_ms: ms,
            ..req(Some("a"), 200, "proxied")
        };
        s.record(at(500.0));
        s.set_slo_latencies(&[300, 100, 300]);
        for ms in [50.0, 150.0, 300.0, 301.0, 900.0] {
            s.record(at(ms));
        }
        // Bad already: not counted as slow.
        s.record(Event {
            duration_ms: 900.0,
            ..req(Some("a"), 502, "upstream_error")
        });
        let slow = |s: &Stats| {
            let mut v = s.snapshot().routes[0].slower_than.clone();
            v.sort();
            v
        };
        assert_eq!(slow(&s), [(100, 4), (300, 2)]);
        // 300 keeps its slot and count; 100's slot goes to 50, whose count
        // starts from 100's.
        s.set_slo_latencies(&[300, 50]);
        s.record(at(60.0));
        assert_eq!(slow(&s), [(50, 5), (300, 2)]);
        s.set_slo_latencies(&[]);
        s.record(at(900.0));
        assert!(slow(&s).is_empty());
    }

    #[test]
    fn recent_list_is_bounded() {
        let s = Stats::new();
        for i in 0..(RECENT_LIMIT + 10) {
            s.record(req(Some("a"), 200 + (i % 2) as u16, "proxied"));
        }
        assert_eq!(s.snapshot().recent.len(), RECENT_LIMIT);
    }
}
