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

/// Route name used for requests that matched no route.
pub const NO_ROUTE: &str = "(no route)";

/// Upper bounds of the latency histogram's buckets, in seconds. A request
/// slower than the last bound counts only in the `+Inf` bucket.
pub const LATENCY_BOUNDS: [f64; 14] = [
    0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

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
    /// last entry is for requests slower than every bound.
    #[serde(skip)]
    pub latency: Vec<u64>,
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

/// How many sets of per-consumer counters there are. Each thread that
/// records requests uses one of them, so worker threads don't share the
/// counters' cache lines or their map's locks. Readers add them up.
const CONSUMER_SHARDS: usize = 32;

/// One thread's set of per-consumer counters, on cache lines of its own.
#[repr(align(128))]
#[derive(Default)]
struct ConsumerShard(DashMap<String, ConsumerCounters>);

/// The shard this thread records into, picked once per thread.
fn my_shard() -> usize {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    thread_local! {
        static SHARD: usize = (NEXT.fetch_add(1, Ordering::Relaxed) as usize) % CONSUMER_SHARDS;
    }
    SHARD.with(|s| *s)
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
    /// Per API user, by key name, split by recording thread. Only requests
    /// with a valid key count, so each shard holds at most one entry per key.
    consumers: Box<[ConsumerShard]>,
    recent: Mutex<VecDeque<RecentRequest>>,
    /// The second the sample budget belongs to, and how much of it is used.
    sample_sec: AtomicU64,
    sample_used: AtomicU64,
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
            consumers: (0..CONSUMER_SHARDS)
                .map(|_| ConsumerShard::default())
                .collect(),
            recent: Mutex::new(VecDeque::with_capacity(RECENT_LIMIT)),
            sample_sec: AtomicU64::new(0),
            sample_used: AtomicU64::new(0),
        }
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
            let shard = &self.consumers[my_shard()].0;
            match shard.get(name) {
                Some(c) => count(&c),
                None => count(&shard.entry(name.to_string()).or_default()),
            }
        }

        if self.take_sample(r.ts_ms / 1000)
            && let Ok(mut q) = self.recent.lock()
        {
            if q.len() == RECENT_LIMIT {
                q.pop_front();
            }
            q.push_back(RecentRequest {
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
            });
        }
    }

    /// True while this second's sample budget lasts.
    fn take_sample(&self, sec: u64) -> bool {
        let cur = self.sample_sec.load(Ordering::Relaxed);
        if sec != cur
            && self
                .sample_sec
                .compare_exchange(cur, sec, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            self.sample_used.store(0, Ordering::Relaxed);
        }
        self.sample_used.fetch_add(1, Ordering::Relaxed) < RECENT_PER_SEC
    }

    /// One API user's counts, all zero if they have made no request.
    pub fn consumer_usage(&self, name: &str) -> ConsumerUsage {
        let mut u = ConsumerUsage::default();
        let mut last = 0;
        for shard in self.consumers.iter() {
            if let Some(c) = shard.0.get(name) {
                u.requests += c.requests.load(Ordering::Relaxed);
                u.status_2xx += c.status_2xx.load(Ordering::Relaxed);
                u.status_4xx += c.status_4xx.load(Ordering::Relaxed);
                u.status_5xx += c.status_5xx.load(Ordering::Relaxed);
                u.rate_limited += c.rate_limited.load(Ordering::Relaxed);
                last = last.max(c.last_ms.load(Ordering::Relaxed));
            }
        }
        u.last_request = (last > 0).then_some(last);
        u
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
    fn counts_from_many_threads_add_up() {
        let s = Stats::new();
        std::thread::scope(|scope| {
            for t in 0..8u64 {
                let s = &s;
                scope.spawn(move || {
                    for i in 0..100 {
                        s.record(Event {
                            ts_ms: 1_000 + t * 100 + i,
                            consumer: Some("alice"),
                            by_key: true,
                            ..req(Some("a"), 200, "proxied")
                        });
                    }
                });
            }
        });
        let u = s.consumer_usage("alice");
        assert_eq!((u.requests, u.status_2xx), (800, 800));
        assert_eq!(u.last_request, Some(1_000 + 7 * 100 + 99));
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
    fn recent_list_is_bounded() {
        let s = Stats::new();
        for i in 0..(RECENT_LIMIT + 10) {
            s.record(req(Some("a"), 200 + (i % 2) as u16, "proxied"));
        }
        assert_eq!(s.snapshot().recent.len(), RECENT_LIMIT);
    }
}
