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
}

pub struct RateLimiter {
    buckets: DashMap<String, Bucket>,
    max_entries: usize,
    checks: AtomicU64,
}

impl RateLimiter {
    /// `max_entries` bounds memory: past it, idle (full) buckets are dropped.
    pub fn new(max_entries: usize) -> RateLimiter {
        RateLimiter {
            buckets: DashMap::new(),
            max_entries: max_entries.max(1),
            checks: AtomicU64::new(0),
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
                unsynced: 0,
            });
            b.burst = burst;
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
                }
            } else {
                let wait = ((1.0 - b.tokens) / rate).ceil().max(1.0);
                Decision {
                    allowed: false,
                    limit: limit.burst,
                    remaining: 0,
                    retry_after_secs: wait as u64,
                }
            }
        };

        // Every 1024 checks, drop idle buckets if over the size bound.
        if self.checks.fetch_add(1, Ordering::Relaxed) % 1024 == 1023
            && self.buckets.len() > self.max_entries
        {
            self.sweep(now, Duration::from_secs(60));
        }
        decision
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

    /// Drops buckets not used within `idle`. A bucket idle that long has
    /// refilled for typical limits, so dropping it changes no decision.
    pub fn sweep(&self, now: Instant, idle: Duration) {
        self.buckets
            .retain(|_, b| now.saturating_duration_since(b.last) < idle);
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
        rl.sweep(t0 + Duration::from_secs(121), Duration::from_secs(60));
        assert_eq!(rl.len(), 1);
    }
}
