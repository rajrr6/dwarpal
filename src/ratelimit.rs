// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! In-memory token-bucket rate limiting, keyed by route and caller.
//!
//! Each bucket holds up to `burst` tokens and refills at
//! `requests_per_second`. A request takes one token or is refused.
//! Limits are per gateway instance, unless `[rate_limit_store]` shares
//! them: then `src/sharedlimit.rs` adds up what every instance spent and
//! takes the others' share out of this one's buckets a few times a second.

use crate::config::RateLimitConfig;
use dashmap::DashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    last: Instant,
    burst: f64,
    /// Tokens added per second, as last checked: a bucket is full again
    /// `(burst - tokens) / rate` seconds after `last`.
    rate: f64,
    /// Tokens taken here and not yet reported to the shared store.
    unsynced: u64,
}

/// The result of one check.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Decision {
    pub allowed: bool,
    pub limit: u32,
    /// Whole tokens left after this request.
    pub remaining: u32,
    /// When refused: seconds until one token is back (at least 1).
    pub retry_after_secs: u64,
    /// Tokens missing from a full bucket, and its rate: `reset_secs`
    /// works out the wait only when a response needs it.
    missing: f32,
    rate: f64,
}

impl Decision {
    /// Seconds until the bucket is full again (0 when it is full).
    pub fn reset_secs(&self) -> u64 {
        (f64::from(self.missing) / self.rate).ceil() as u64
    }

    /// The headers of a 429 answer.
    pub fn refusal_headers(&self) -> [(&'static str, String); 4] {
        [
            ("retry-after", self.retry_after_secs.to_string()),
            ("ratelimit-limit", self.limit.to_string()),
            ("ratelimit-remaining", "0".to_string()),
            ("ratelimit-reset", self.reset_secs().to_string()),
        ]
    }
}

/// A route's limits for one request: the caller's own (`caller`: bucket key
/// and limit), then the route-wide `total`, kept as `route|*`. `Ok` carries
/// the decision to report in the response's headers, the tighter of the
/// two; `Err` the one that refused. A caller refused by the route-wide
/// limit gets its own token back, so a busy route does not also use up
/// each caller's budget.
pub fn check_route(
    limiter: &RateLimiter,
    caller: Option<(&str, &RateLimitConfig)>,
    route: &str,
    total: Option<&RateLimitConfig>,
) -> Result<Option<Decision>, Decision> {
    let mine = match caller {
        Some((key, limit)) => {
            let d = limiter.check(key, limit);
            if !d.allowed {
                return Err(d);
            }
            Some(d)
        }
        None => None,
    };
    let Some(total) = total else {
        return Ok(mine);
    };
    let all = limiter.check(&format!("{route}|*"), total);
    if !all.allowed {
        if let Some((key, _)) = caller {
            limiter.refund(key);
        }
        return Err(all);
    }
    Ok(Some(match mine {
        Some(m) if m.remaining <= all.remaining => m,
        _ => all,
    }))
}

pub struct RateLimiter {
    buckets: DashMap<String, Bucket>,
    max_entries: usize,
    checks: AtomicU64,
    /// When the last sweep ran, in milliseconds since `started`.
    last_sweep_ms: AtomicU64,
    started: Instant,
}

/// Sweeps run at most this often, so a table held over its bound by
/// buckets still refilling is not scanned again on every 1024th check.
const SWEEP_EVERY: Duration = Duration::from_secs(1);

impl RateLimiter {
    /// `max_entries` bounds memory: past it, buckets that have refilled are
    /// dropped. A bucket still refilling is kept even then, as dropping it
    /// would hand its caller a full burst back.
    pub fn new(max_entries: usize) -> RateLimiter {
        RateLimiter {
            buckets: DashMap::new(),
            max_entries: max_entries.max(1),
            checks: AtomicU64::new(0),
            last_sweep_ms: AtomicU64::new(0),
            started: Instant::now(),
        }
    }

    pub fn len(&self) -> usize {
        self.buckets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buckets.is_empty()
    }

    pub fn check(&self, key: &str, limit: &RateLimitConfig) -> Decision {
        self.check_at(key, limit, Instant::now())
    }

    /// Same as `check`, with the clock passed in for tests.
    pub fn check_at(&self, key: &str, limit: &RateLimitConfig, now: Instant) -> Decision {
        let burst = f64::from(limit.burst);
        let rate = limit.requests_per_second;

        let decision = {
            let mut b = self.buckets.entry(key.to_string()).or_insert(Bucket {
                tokens: burst,
                last: now,
                burst,
                rate,
                unsynced: 0,
            });
            b.burst = burst;
            b.rate = rate;
            let elapsed = now.saturating_duration_since(b.last).as_secs_f64();
            b.tokens = (b.tokens + elapsed * rate).min(burst);
            b.last = now;
            if b.tokens >= 1.0 {
                b.tokens -= 1.0;
                b.unsynced += 1;
                Decision {
                    allowed: true,
                    limit: limit.burst,
                    remaining: b.tokens.floor() as u32,
                    retry_after_secs: 0,
                    missing: (burst - b.tokens) as f32,
                    rate,
                }
            } else {
                let wait = ((1.0 - b.tokens) / rate).ceil().max(1.0);
                Decision {
                    allowed: false,
                    limit: limit.burst,
                    remaining: 0,
                    retry_after_secs: wait as u64,
                    missing: (burst - b.tokens) as f32,
                    rate,
                }
            }
        };

        // Every 1024 checks, drop refilled buckets if over the size bound,
        // at most once a second.
        if self.checks.fetch_add(1, Ordering::Relaxed) % 1024 == 1023
            && self.buckets.len() > self.max_entries
        {
            let at = now.saturating_duration_since(self.started).as_millis() as u64;
            let last = self.last_sweep_ms.load(Ordering::Relaxed);
            if (last == 0 || at.saturating_sub(last) >= SWEEP_EVERY.as_millis() as u64)
                && self
                    .last_sweep_ms
                    .compare_exchange(last, at.max(1), Ordering::Relaxed, Ordering::Relaxed)
                    .is_ok()
            {
                self.sweep(now, Duration::from_secs(60));
            }
        }
        decision
    }

    /// Gives back the token a check just took, when a later check on the
    /// same request refused it (a route-wide limit after a caller's own).
    pub fn refund(&self, key: &str) {
        if let Some(mut b) = self.buckets.get_mut(key) {
            b.tokens = (b.tokens + 1.0).min(b.burst);
            b.unsynced = b.unsynced.saturating_sub(1);
        }
    }

    /// True when `key` has a whole token now, without taking one. Used to
    /// refuse callers that already spent their budget of failures.
    pub fn has_token(&self, key: &str, limit: &RateLimitConfig) -> bool {
        self.has_token_at(key, limit, Instant::now())
    }

    pub fn has_token_at(&self, key: &str, limit: &RateLimitConfig, now: Instant) -> bool {
        match self.buckets.get(key) {
            None => true,
            Some(b) => {
                let elapsed = now.saturating_duration_since(b.last).as_secs_f64();
                (b.tokens + elapsed * limit.requests_per_second).min(f64::from(limit.burst)) >= 1.0
            }
        }
    }

    /// For the shared store: every bucket used within `active`, with the
    /// tokens it took since the last call (which are then counted as
    /// reported).
    pub fn take_unsynced(&self, now: Instant, active: Duration) -> Vec<(String, u64)> {
        let mut out = Vec::new();
        for mut e in self.buckets.iter_mut() {
            if now.saturating_duration_since(e.last) < active {
                out.push((e.key().clone(), std::mem::take(&mut e.unsynced)));
            }
        }
        out
    }

    /// Puts back tokens that could not be reported, to try again.
    pub fn restore_unsynced(&self, key: &str, n: u64) {
        if let Some(mut b) = self.buckets.get_mut(key) {
            b.unsynced += n;
        }
    }

    /// Takes tokens other instances spent out of this one's bucket. A
    /// bucket can go below zero, down to minus its burst: it then refuses
    /// until it has refilled past zero.
    pub fn charge_others(&self, key: &str, n: u64) {
        if let Some(mut b) = self.buckets.get_mut(key) {
            b.tokens = (b.tokens - n as f64).max(-b.burst);
        }
    }

    /// Drops buckets not used within `idle` that have refilled and have
    /// nothing left to report to the shared store. Dropping one changes no
    /// decision: it would come back full. A bucket still refilling (a slow
    /// limit, or one charged for other instances' spending) is kept.
    pub fn sweep(&self, now: Instant, idle: Duration) {
        self.buckets.retain(|_, b| {
            let elapsed = now.saturating_duration_since(b.last);
            elapsed < idle || b.unsynced > 0 || b.tokens + elapsed.as_secs_f64() * b.rate < b.burst
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lim(rps: f64, burst: u32) -> RateLimitConfig {
        RateLimitConfig {
            requests_per_second: rps,
            burst,
        }
    }

    #[test]
    fn allows_a_burst_then_refuses() {
        let rl = RateLimiter::new(100);
        let t0 = Instant::now();
        let l = lim(1.0, 3);
        let seen: Vec<bool> = (0..4).map(|_| rl.check_at("k", &l, t0).allowed).collect();
        assert_eq!(seen, vec![true, true, true, false]);
        let refused = rl.check_at("k", &l, t0);
        assert_eq!(refused.retry_after_secs, 1);
        assert_eq!(refused.remaining, 0);
    }

    #[test]
    fn refills_over_time() {
        let rl = RateLimiter::new(100);
        let t0 = Instant::now();
        let l = lim(2.0, 2);
        assert!(rl.check_at("k", &l, t0).allowed);
        assert!(rl.check_at("k", &l, t0).allowed);
        assert!(!rl.check_at("k", &l, t0).allowed);
        // Half a second at 2/s brings one token back.
        assert!(
            rl.check_at("k", &l, t0 + Duration::from_millis(500))
                .allowed
        );
        assert!(
            !rl.check_at("k", &l, t0 + Duration::from_millis(500))
                .allowed
        );
        // A long pause refills only up to the burst.
        let later = t0 + Duration::from_secs(60);
        assert_eq!(rl.check_at("k", &l, later).remaining, 1);
    }

    #[test]
    fn keys_are_independent() {
        let rl = RateLimiter::new(100);
        let t0 = Instant::now();
        let l = lim(1.0, 1);
        assert!(rl.check_at("a", &l, t0).allowed);
        assert!(!rl.check_at("a", &l, t0).allowed);
        assert!(rl.check_at("b", &l, t0).allowed);
    }

    #[test]
    fn slow_rates_give_long_retry_after() {
        let rl = RateLimiter::new(100);
        let t0 = Instant::now();
        let l = lim(0.1, 1);
        assert!(rl.check_at("k", &l, t0).allowed);
        assert_eq!(rl.check_at("k", &l, t0).retry_after_secs, 10);
    }

    #[test]
    fn has_token_does_not_spend() {
        let rl = RateLimiter::new(100);
        let t0 = Instant::now();
        let l = lim(1.0, 1);
        assert!(rl.has_token_at("k", &l, t0));
        assert!(rl.has_token_at("k", &l, t0));
        assert!(rl.check_at("k", &l, t0).allowed);
        assert!(!rl.has_token_at("k", &l, t0));
        assert!(rl.has_token_at("k", &l, t0 + Duration::from_secs(1)));
    }

    #[test]
    fn sweep_drops_idle_buckets() {
        let rl = RateLimiter::new(1);
        let t0 = Instant::now();
        let l = lim(1.0, 1);
        rl.check_at("old", &l, t0);
        rl.check_at("new", &l, t0 + Duration::from_secs(120));
        rl.take_unsynced(t0 + Duration::from_secs(121), Duration::from_secs(600));
        rl.sweep(t0 + Duration::from_secs(121), Duration::from_secs(60));
        assert_eq!(rl.len(), 1);
    }

    #[test]
    fn sweep_keeps_a_spent_slow_bucket() {
        // A slow limit takes 500 s to refill. Dropping the bucket after a
        // minute idle would give the caller its whole burst back.
        let rl = RateLimiter::new(1);
        let t0 = Instant::now();
        let slow = lim(0.01, 5);
        for _ in 0..5 {
            assert!(rl.check_at("victim", &slow, t0).allowed);
        }
        assert!(!rl.check_at("victim", &slow, t0).allowed);
        rl.take_unsynced(t0, Duration::from_secs(600));
        let t1 = t0 + Duration::from_secs(61);
        let fast = lim(1.0, 1);
        for i in 0..2048 {
            rl.check_at(&format!("ip:{i}"), &fast, t1);
        }
        let allowed = (0..10)
            .filter(|_| rl.check_at("victim", &slow, t1).allowed)
            .count();
        assert_eq!(allowed, 0);
        // Once it has refilled (and the rest have reported), it may go.
        rl.take_unsynced(t0 + Duration::from_secs(600), Duration::from_secs(600));
        rl.sweep(t0 + Duration::from_secs(600), Duration::from_secs(60));
        assert_eq!(rl.len(), 0);
    }

    #[test]
    fn sweep_keeps_unreported_spending() {
        let rl = RateLimiter::new(1);
        let t0 = Instant::now();
        rl.check_at("k", &lim(100.0, 1), t0);
        rl.sweep(t0 + Duration::from_secs(120), Duration::from_secs(60));
        assert_eq!(rl.len(), 1);
    }

    #[test]
    fn reset_counts_to_a_full_bucket() {
        let rl = RateLimiter::new(100);
        let t0 = Instant::now();
        let l = lim(0.5, 4);
        assert_eq!(rl.check_at("k", &l, t0).reset_secs(), 2);
        rl.check_at("k", &l, t0);
        rl.check_at("k", &l, t0);
        rl.check_at("k", &l, t0);
        let refused = rl.check_at("k", &l, t0);
        assert!(!refused.allowed);
        assert_eq!(refused.reset_secs(), 8);
    }

    #[test]
    fn a_route_wide_limit_caps_every_caller() {
        let rl = RateLimiter::new(100);
        let mine = lim(0.001, 5);
        let total = lim(0.001, 3);
        let call = |who: &str| check_route(&rl, Some((who, &mine)), "r", Some(&total));
        assert!(call("r|a").is_ok());
        assert!(call("r|b").is_ok());
        assert_eq!(call("r|a").unwrap().unwrap().remaining, 0);
        // The route is spent: refused, and a keeps the token it would
        // have used.
        assert!(call("r|a").is_err());
        assert!(call("r|c").is_err());
        assert!(rl.has_token("r|c", &mine));
        let left = (0..10).filter(|_| rl.check("r|a", &mine).allowed).count();
        assert_eq!(left, 3);
        // Without a caller limit, only the route's counts.
        let rl = RateLimiter::new(100);
        assert!(check_route(&rl, None, "r", Some(&lim(0.001, 1))).is_ok());
        assert!(check_route(&rl, None, "r", Some(&lim(0.001, 1))).is_err());
        assert_eq!(check_route(&rl, None, "r", None), Ok(None));
    }

    #[test]
    fn refund_gives_the_token_back() {
        let rl = RateLimiter::new(100);
        let t0 = Instant::now();
        let l = lim(1.0, 1);
        assert!(rl.check_at("k", &l, t0).allowed);
        rl.refund("k");
        assert!(rl.check_at("k", &l, t0).allowed);
        assert!(!rl.check_at("k", &l, t0).allowed);
    }
}
