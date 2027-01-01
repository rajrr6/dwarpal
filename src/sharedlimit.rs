// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Rate limits shared across gateway instances (`[rate_limit_store]`).
//!
//! Each instance keeps deciding on its own, from its in-memory buckets, so
//! a request never waits on the network. Every `sync_ms` a background task
//! sends Redis what each bucket spent since the last report (`INCRBY` on a
//! counter per bucket and 10-second window, kept 30 seconds), reads back the
//! total every instance has spent in that window, and takes the other
//! instances' part out of the local bucket. Windows keep old spending from
//! counting: a bucket first seen here is charged only what the others spent
//! in the current window, and for the first seconds of a window the one
//! before is still read, so reports from an instance whose clock runs a
//! little behind still count. So across instances a bucket refills at its rate
//! once, not once per instance, as Kong's `sync_rate` and similar designs
//! do.
//!
//! The limit is approximate: between two reports each instance can let a
//! burst through on its own, so with N instances a burst can reach about N
//! times `burst`, and the steady rate is held to within one report's worth.
//! When Redis can't be reached each instance goes on limiting alone, keeps
//! what it spent for the next report, and says so on stderr at most once a
//! minute.

use crate::ratelimit::RateLimiter;
use crate::runtime::Shared;
use async_trait::async_trait;
use pingora::server::ShutdownWatch;
use pingora::services::background::BackgroundService;
use std::collections::HashMap;
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// Each counter covers this many seconds of spending.
const WINDOW_SECS: u64 = 10;

/// How long a counter stays in Redis after its last report: long enough
/// to read the end of the window before.
const KEY_TTL_MS: u64 = 30_000;

/// Buckets used this recently are kept in step, even when they spent
/// nothing here, so they learn what other instances spent.
const ACTIVE: Duration = Duration::from_secs(60);

/// For this many seconds after a window starts, the window before is still
/// read: instances whose clocks are up to this far behind are still
/// adding to it. Clocks further apart than this lose some of each other's
/// spending; keep them in step with NTP.
const SKEW_GRACE_SECS: u64 = 2;

/// Longest wait for Redis to connect or answer one report.
const STORE_TIMEOUT: Duration = Duration::from_secs(2);

/// A connection to Redis, speaking its protocol (RESP).
pub struct Store {
    conn: BufReader<TcpStream>,
}

/// Encodes one command.
fn command(out: &mut Vec<u8>, args: &[&[u8]]) {
    out.extend_from_slice(format!("*{}\r\n", args.len()).as_bytes());
    for a in args {
        out.extend_from_slice(format!("${}\r\n", a.len()).as_bytes());
        out.extend_from_slice(a);
        out.extend_from_slice(b"\r\n");
    }
}

/// One reply, as far as this module needs: an integer, OK, or an error.
#[derive(Debug, PartialEq)]
enum Reply {
    Int(i64),
    Ok,
    Other,
}

impl Store {
    pub async fn connect(addr: &str, password: Option<&str>) -> io::Result<Store> {
        let tcp = tokio::time::timeout(STORE_TIMEOUT, TcpStream::connect(addr))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "connect timed out"))??;
        let _ = tcp.set_nodelay(true);
        let mut store = Store {
            conn: BufReader::new(tcp),
        };
        if let Some(p) = password {
            let mut out = Vec::new();
            command(&mut out, &[b"AUTH", p.as_bytes()]);
            store.conn.get_mut().write_all(&out).await?;
            if store.reply().await? != Reply::Ok {
                return Err(io::Error::other("the store refused the password"));
            }
        }
        Ok(store)
    }

    async fn line(&mut self) -> io::Result<String> {
        let mut line = String::new();
        let n = self.conn.read_line(&mut line).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the store closed the connection",
            ));
        }
        if line.len() > 512 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "reply too long"));
        }
        Ok(line.trim_end().to_string())
    }

    async fn reply(&mut self) -> io::Result<Reply> {
        let line = self.line().await?;
        match line.as_bytes().first() {
            Some(b':') => line[1..]
                .parse()
                .map(Reply::Int)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad integer reply")),
            Some(b'+') => Ok(if &line[1..] == "OK" {
                Reply::Ok
            } else {
                Reply::Other
            }),
            Some(b'-') => Err(io::Error::other(format!("the store said: {}", &line[1..]))),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected reply",
            )),
        }
    }

    /// Adds each count to its key and returns the new totals, in order.
    pub async fn add(&mut self, ops: &[(String, u64)]) -> io::Result<Vec<i64>> {
        let mut out = Vec::with_capacity(ops.len() * 64);
        let ttl = KEY_TTL_MS.to_string();
        for (k, n) in ops {
            command(
                &mut out,
                &[b"INCRBY", k.as_bytes(), n.to_string().as_bytes()],
            );
            command(&mut out, &[b"PEXPIRE", k.as_bytes(), ttl.as_bytes()]);
        }
        let work = async {
            self.conn.get_mut().write_all(&out).await?;
            let mut totals = Vec::with_capacity(ops.len());
            for _ in ops {
                match self.reply().await? {
                    Reply::Int(t) => totals.push(t),
                    _ => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "INCRBY gave no number",
                        ));
                    }
                }
                // PEXPIRE answers 1 or 0.
                self.reply().await?;
            }
            Ok(totals)
        };
        tokio::time::timeout(STORE_TIMEOUT, work)
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "the store did not answer"))?
    }
}

/// For each bucket in a report: which operations carry it.
struct Planned {
    /// The current window's counter.
    current: usize,
    /// The window before, when the last report was in it: its counter and
    /// the total seen then.
    before: Option<(usize, i64)>,
}

/// What one instance knows of one shared bucket between reports.
struct Seen {
    /// The window of the last report.
    window: u64,
    /// The total every instance had spent in it then.
    total: i64,
    /// The last total read for the window before, when there is one.
    before: Option<i64>,
    at: Instant,
}

/// What one instance knows of each shared bucket between reports.
#[derive(Default)]
pub struct Tracker {
    seen: HashMap<String, Seen>,
}

impl Tracker {
    /// The counters to add to: this window's, with what was spent here, and
    /// the window before's (adding nothing, to read it) for a bucket last
    /// reported then, or reported in it already while `grace` holds (the
    /// first seconds of this window).
    fn plan(
        &self,
        prefix: &str,
        counts: &[(String, u64)],
        window: u64,
        grace: bool,
    ) -> (Vec<(String, u64)>, Vec<Planned>) {
        let mut ops = Vec::with_capacity(counts.len());
        let mut plan = Vec::with_capacity(counts.len());
        for (key, n) in counts {
            let current = ops.len();
            ops.push((format!("{prefix}{key}:{window}"), *n));
            let base = match self.seen.get(key) {
                Some(s) if s.window + 1 == window => Some(s.total),
                Some(s) if s.window == window && grace => s.before,
                _ => None,
            };
            let before = base.map(|total| {
                ops.push((format!("{prefix}{key}:{}", window - 1), 0));
                (ops.len() - 1, total)
            });
            plan.push(Planned { current, before });
        }
        (ops, plan)
    }

    /// Given a report's counts and the totals Redis gave back, how many
    /// tokens other instances spent since the last report, per key.
    fn settle(
        &mut self,
        counts: &[(String, u64)],
        plan: &[Planned],
        totals: &[i64],
        window: u64,
        now: Instant,
    ) -> Vec<(String, u64)> {
        let mut out = Vec::new();
        for ((key, mine), p) in counts.iter().zip(plan) {
            let total = totals[p.current];
            let old = self.seen.get(key);
            let last = match old {
                Some(s) if s.window == window => s.total,
                _ => 0,
            };
            // A total below what was seen means the counter expired and
            // started over: nothing to charge.
            let mut others = (total - last - *mine as i64).max(0);
            let mut before = old.filter(|s| s.window == window).and_then(|s| s.before);
            if let Some((i, seen_then)) = p.before {
                others += (totals[i] - seen_then).max(0);
                before = Some(totals[i].max(seen_then));
            }
            self.seen.insert(
                key.clone(),
                Seen {
                    window,
                    total,
                    before,
                    at: now,
                },
            );
            if others > 0 {
                out.push((key.clone(), others as u64));
            }
        }
        self.seen
            .retain(|_, s| now.saturating_duration_since(s.at) < ACTIVE * 2);
        out
    }
}

/// The current window, and whether it began less than `SKEW_GRACE_SECS`
/// ago.
fn unix_window() -> (u64, bool) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    (secs / WINDOW_SECS, secs % WINDOW_SECS < SKEW_GRACE_SECS)
}

/// One report: what this instance spent out, what the others spent in.
pub async fn sync_once(
    limiter: &RateLimiter,
    store: &mut Store,
    prefix: &str,
    tracker: &mut Tracker,
) -> io::Result<()> {
    let (window, grace) = unix_window();
    sync_at(limiter, store, prefix, tracker, window, grace).await
}

async fn sync_at(
    limiter: &RateLimiter,
    store: &mut Store,
    prefix: &str,
    tracker: &mut Tracker,
    window: u64,
    grace: bool,
) -> io::Result<()> {
    let now = Instant::now();
    let counts = limiter.take_unsynced(now, ACTIVE);
    if counts.is_empty() {
        return Ok(());
    }
    let (ops, plan) = tracker.plan(prefix, &counts, window, grace);
    match store.add(&ops).await {
        Ok(totals) => {
            for (key, n) in tracker.settle(&counts, &plan, &totals, window, now) {
                limiter.charge_others(&key, n);
            }
            Ok(())
        }
        Err(e) => {
            for (key, n) in counts {
                if n > 0 {
                    limiter.restore_unsynced(&key, n);
                }
            }
            Err(e)
        }
    }
}

/// The background task that keeps this instance's buckets in step.
pub struct StoreSync {
    pub shared: Arc<Shared>,
}

#[async_trait]
impl BackgroundService for StoreSync {
    async fn start(&self, mut shutdown: ShutdownWatch) {
        let Some(cfg) = self.shared.current().cfg.rate_limit_store.clone() else {
            return;
        };
        let password = (!cfg.password_env.is_empty())
            .then(|| crate::secrets::var(&cfg.password_env))
            .flatten();
        if !cfg.password_env.is_empty() && password.is_none() {
            eprintln!(
                "dwarpal: rate_limit_store.password_env {} is not set; connecting without a password",
                cfg.password_env
            );
        }
        let every = Duration::from_millis(cfg.sync_ms);
        let mut store: Option<Store> = None;
        let mut tracker = Tracker::default();
        let mut last_warning: Option<Instant> = None;
        let mut warn = |what: String| {
            if last_warning.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
                eprintln!(
                    "dwarpal: rate limit store {}: {what}; limiting on this instance alone",
                    cfg.redis
                );
                last_warning = Some(Instant::now());
            }
        };
        loop {
            tokio::select! {
                _ = shutdown.changed() => return,
                _ = tokio::time::sleep(every) => {}
            }
            if store.is_none() {
                match Store::connect(&cfg.redis, password.as_deref()).await {
                    Ok(s) => store = Some(s),
                    Err(e) => {
                        warn(e.to_string());
                        continue;
                    }
                }
            }
            if let Some(s) = store.as_mut()
                && let Err(e) =
                    sync_once(&self.shared.limiter, s, &cfg.key_prefix, &mut tracker).await
            {
                warn(e.to_string());
                // A connection that failed mid-reply is out of step: start over.
                store = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RateLimitConfig;
    use std::sync::Mutex;
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    /// A stand-in for Redis that knows INCRBY, PEXPIRE and AUTH.
    async fn fake_store(password: Option<&'static str>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let data: Arc<Mutex<HashMap<Vec<u8>, i64>>> = Arc::default();
        tokio::spawn(async move {
            loop {
                let Ok((s, _)) = l.accept().await else { return };
                let data = Arc::clone(&data);
                tokio::spawn(async move {
                    let mut s = BufReader::new(s);
                    loop {
                        let mut line = String::new();
                        if s.read_line(&mut line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let n: usize = line.trim()[1..].parse().unwrap();
                        let mut args = Vec::new();
                        for _ in 0..n {
                            let mut len = String::new();
                            s.read_line(&mut len).await.unwrap();
                            let len: usize = len.trim()[1..].parse().unwrap();
                            let mut arg = vec![0; len + 2];
                            s.read_exact(&mut arg).await.unwrap();
                            arg.truncate(len);
                            args.push(arg);
                        }
                        let reply = match args[0].as_slice() {
                            b"AUTH" if Some(args[1].as_slice()) == password.map(str::as_bytes) => {
                                "+OK\r\n".to_string()
                            }
                            b"AUTH" => "-WRONGPASS invalid password\r\n".to_string(),
                            b"INCRBY" => {
                                let by: i64 =
                                    std::str::from_utf8(&args[2]).unwrap().parse().unwrap();
                                let mut d = data.lock().unwrap();
                                let v = d.entry(args[1].clone()).or_insert(0);
                                *v += by;
                                format!(":{v}\r\n")
                            }
                            b"PEXPIRE" => ":1\r\n".to_string(),
                            _ => "-ERR unknown\r\n".to_string(),
                        };
                        if s.get_mut().write_all(reply.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        addr
    }

    #[test]
    fn commands_are_resp_arrays() {
        let mut out = Vec::new();
        command(&mut out, &[b"INCRBY", b"k", b"3"]);
        assert_eq!(out, b"*3\r\n$6\r\nINCRBY\r\n$1\r\nk\r\n$1\r\n3\r\n");
    }

    #[test]
    fn the_tracker_charges_only_what_others_spent() {
        let mut t = Tracker::default();
        let now = Instant::now();
        let k = |n: u64| vec![("a".to_string(), n)];
        // First report in a window: the others spent the rest of its total.
        let (ops, plan) = t.plan("p:", &k(2), 7, false);
        assert_eq!(ops, vec![("p:a:7".to_string(), 2)]);
        assert_eq!(
            t.settle(&k(2), &plan, &[5], 7, now),
            vec![("a".to_string(), 3)]
        );
        // We spent 1, the total rose by 4: the others spent 3.
        let (_, plan) = t.plan("p:", &k(1), 7, false);
        assert_eq!(
            t.settle(&k(1), &plan, &[9], 7, now),
            vec![("a".to_string(), 3)]
        );
        // A new window reads the end of the last one too.
        let (ops, plan) = t.plan("p:", &k(1), 8, false);
        assert_eq!(
            ops,
            vec![("p:a:8".to_string(), 1), ("p:a:7".to_string(), 0)]
        );
        assert_eq!(
            t.settle(&k(1), &plan, &[1, 11], 8, now),
            vec![("a".to_string(), 2)]
        );
        // A counter that expired and started over charges nothing.
        let (_, plan) = t.plan("p:", &k(1), 8, false);
        assert!(t.settle(&k(1), &plan, &[1], 8, now).is_empty());
    }

    #[test]
    fn late_reports_to_the_window_before_still_count() {
        let mut t = Tracker::default();
        let now = Instant::now();
        let k = |n: u64| vec![("a".to_string(), n)];
        let (_, plan) = t.plan("p:", &k(1), 7, false);
        t.settle(&k(1), &plan, &[1], 7, now);
        // Window 8 starts here: window 7 is read once more, at 3.
        let (_, plan) = t.plan("p:", &k(1), 8, true);
        assert_eq!(
            t.settle(&k(1), &plan, &[1, 3], 8, now),
            vec![("a".to_string(), 2)]
        );
        // An instance whose clock is behind still adds to window 7; while
        // the grace lasts, that counts.
        let (ops, plan) = t.plan("p:", &k(0), 8, true);
        assert_eq!(ops[1], ("p:a:7".to_string(), 0));
        assert_eq!(
            t.settle(&k(0), &plan, &[1, 7], 8, now),
            vec![("a".to_string(), 4)]
        );
        // After it, window 7 is no longer read.
        let (ops, _) = t.plan("p:", &k(0), 8, false);
        assert_eq!(ops.len(), 1);
    }

    #[tokio::test]
    async fn two_instances_share_one_limit() {
        let addr = fake_store(Some("s3cret")).await;
        let limit = RateLimitConfig {
            requests_per_second: 0.001,
            burst: 10,
        };
        let a = RateLimiter::new(100);
        let b = RateLimiter::new(100);
        let mut sa = Store::connect(&addr, Some("s3cret")).await.unwrap();
        let mut sb = Store::connect(&addr, Some("s3cret")).await.unwrap();
        let (mut ta, mut tb) = (Tracker::default(), Tracker::default());
        // Both learn of the bucket before spending.
        assert!(a.check("route|k", &limit).allowed);
        assert!(b.check("route|k", &limit).allowed);
        sync_at(&a, &mut sa, "t:", &mut ta, 1, false).await.unwrap();
        sync_at(&b, &mut sb, "t:", &mut tb, 1, false).await.unwrap();
        sync_at(&a, &mut sa, "t:", &mut ta, 1, false).await.unwrap();
        // 2 spent of 10. Instance b spends 6 more, the last 3 after a new
        // window starts; once a hears of it, a has only 2 left, not 9.
        for _ in 0..3 {
            assert!(b.check("route|k", &limit).allowed);
        }
        sync_at(&b, &mut sb, "t:", &mut tb, 1, false).await.unwrap();
        for _ in 0..3 {
            assert!(b.check("route|k", &limit).allowed);
        }
        sync_at(&b, &mut sb, "t:", &mut tb, 2, false).await.unwrap();
        sync_at(&a, &mut sa, "t:", &mut ta, 2, false).await.unwrap();
        let allowed = (0..5)
            .filter(|_| a.check("route|k", &limit).allowed)
            .count();
        assert_eq!(allowed, 2);
    }

    #[tokio::test]
    async fn a_wrong_password_and_a_dead_store_fail_cleanly() {
        let addr = fake_store(Some("right")).await;
        assert!(Store::connect(&addr, Some("wrong")).await.is_err());
        let limit = RateLimitConfig {
            requests_per_second: 1.0,
            burst: 5,
        };
        let rl = RateLimiter::new(100);
        assert!(rl.check("k", &limit).allowed);
        let mut s = Store::connect(&addr, Some("right")).await.unwrap();
        // Spent counts survive a failed report.
        let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead.local_addr().unwrap().to_string();
        drop(dead);
        assert!(Store::connect(&dead_addr, None).await.is_err());
        assert!(rl.check("k", &limit).allowed);
        let counts = rl.take_unsynced(Instant::now(), ACTIVE);
        assert_eq!(counts, vec![("k".to_string(), 2)]);
        rl.restore_unsynced("k", 2);
        sync_at(&rl, &mut s, "t:", &mut Tracker::default(), 1, false)
            .await
            .unwrap();
        assert_eq!(
            rl.take_unsynced(Instant::now(), ACTIVE),
            vec![("k".to_string(), 0)]
        );
    }
}
