// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! In-memory traffic counters and a short list of recent requests, for the
//! admin dashboard. Counters reset when the process restarts.

use dashmap::DashMap;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// How many recent requests the dashboard can show.
pub const RECENT_LIMIT: usize = 200;

/// Route name used for requests that matched no route.
pub const NO_ROUTE: &str = "(no route)";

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
}

/// One finished request, as the dashboard shows it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RecentRequest {
    pub ts: String,
    pub request_id: String,
    pub method: String,
    pub path: String,
    pub route: Option<String>,
    pub consumer: Option<String>,
    pub status: u16,
    pub duration_ms: f64,
    pub outcome: String,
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
    recent: Mutex<VecDeque<RecentRequest>>,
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
            recent: Mutex::new(VecDeque::with_capacity(RECENT_LIMIT)),
        }
    }

    pub fn record(&self, r: RecentRequest) {
        self.total.fetch_add(1, Ordering::Relaxed);
        let key = r.route.clone().unwrap_or_else(|| NO_ROUTE.to_string());
        {
            let c = self.routes.entry(key).or_default();
            c.requests.fetch_add(1, Ordering::Relaxed);
            let bucket = match r.status {
                200..=299 => &c.status_2xx,
                300..=399 => &c.status_3xx,
                400..=499 => &c.status_4xx,
                _ => &c.status_5xx,
            };
            bucket.fetch_add(1, Ordering::Relaxed);
            match r.outcome.as_str() {
                "rate_limited" => c.rate_limited.fetch_add(1, Ordering::Relaxed),
                "unauthorized" | "forbidden" => c.auth_failed.fetch_add(1, Ordering::Relaxed),
                "upstream_error" | "no_healthy_upstream" => {
                    c.upstream_errors.fetch_add(1, Ordering::Relaxed)
                }
                _ => 0,
            };
            c.total_micros
                .fetch_add((r.duration_ms * 1000.0) as u64, Ordering::Relaxed);
        }
        if let Ok(mut q) = self.recent.lock() {
            if q.len() == RECENT_LIMIT {
                q.pop_front();
            }
            q.push_back(r);
        }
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

    fn req(route: Option<&str>, status: u16, outcome: &str) -> RecentRequest {
        RecentRequest {
            ts: "t".into(),
            request_id: "id".into(),
            method: "GET".into(),
            path: "/".into(),
            route: route.map(Into::into),
            consumer: None,
            status,
            duration_ms: 2.0,
            outcome: outcome.into(),
        }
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
    fn recent_list_is_bounded() {
        let s = Stats::new();
        for i in 0..(RECENT_LIMIT + 10) {
            s.record(req(Some("a"), 200 + (i % 2) as u16, "proxied"));
        }
        assert_eq!(s.snapshot().recent.len(), RECENT_LIMIT);
    }
}
