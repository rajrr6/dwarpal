// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Idempotency keys: a retried request is answered from the first one's
//! response instead of reaching the upstream again.
//!
//! A client that may retry a request that changes something, such as a
//! payment, sends an `Idempotency-Key` header with a value of its own
//! choosing (a UUID, say). The first request with a key goes upstream and
//! its answer is kept for `ttl_secs`. A request with the same key, from the
//! same consumer, on the same route, then gets:
//!
//! - the kept answer, with `idempotent-replayed: true`, when it is the same
//!   request (method, path, query and body);
//! - 422 when it is a different request: the key was used for something
//!   else;
//! - 409 while the first is still in progress, or when the first's outcome
//!   is unknown: it may have reached the upstream and then failed, so the
//!   gateway can't say whether it was carried out, and sending it again
//!   could carry it out twice.
//!
//! A first request that never reached the upstream (no target, a refused
//! connection) frees its key, so a retry goes through. Keys live in this
//! gateway's memory, and with `[cluster]` also in the site's store, so a
//! retry that lands on another gateway of the site is answered the same
//! way: a new key is claimed there by a Lua script that also counts it against
//! the caller's quota, and its answer written
//! there once known. When the store can't be reached the gateway goes on
//! with its own keys alone, and says so at most once a minute.

use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Most keys kept at once, over every route. Past it new keys are refused
/// with 503 until old ones expire.
pub const MAX_KEYS: usize = 1_000_000;

/// Most bytes of kept answers, over every route.
pub const MAX_BYTES: usize = 256 * 1024 * 1024;

/// The answer header that marks a replay.
pub const REPLAYED: &str = "idempotent-replayed";

/// A kept answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub status: u16,
    /// End-to-end headers, as the upstream sent them (no hop-by-hop ones,
    /// no length or framing).
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Stored {
    fn size(&self) -> usize {
        self.body.len()
            + self
                .headers
                .iter()
                .map(|(n, v)| n.len() + v.len())
                .sum::<usize>()
            + 64
    }
}

#[derive(Debug)]
enum State {
    InProgress,
    Done(Arc<Stored>),
    /// Reached the upstream, then failed or was too large to keep.
    Unknown,
}

#[derive(Debug)]
struct Entry {
    fingerprint: [u8; 32],
    state: State,
    expires: Instant,
    /// Matches the eviction queue's entry and the ticket's, so a key used
    /// again is not dropped by its old place in the queue, and an old
    /// ticket never touches the new entry.
    seq: u64,
}

#[derive(Debug, Default)]
struct Inner {
    map: HashMap<String, Entry>,
    /// Keys in the order they were added, for expiry.
    order: VecDeque<(u64, String)>,
    /// Keys held per scope (route and caller), for the per-caller quota.
    per_scope: HashMap<String, usize>,
    seq: u64,
    bytes: usize,
}

impl Inner {
    /// Takes a key out, keeping the byte and per-scope counts right.
    fn remove(&mut self, id: &str) -> Option<Entry> {
        let e = self.map.remove(id)?;
        if let State::Done(s) = &e.state {
            self.bytes -= s.size();
        }
        let scope = scope_of(id);
        if let Some(n) = self.per_scope.get_mut(scope) {
            *n -= 1;
            if *n == 0 {
                self.per_scope.remove(scope);
            }
        }
        Some(e)
    }
}

fn scope_of(id: &str) -> &str {
    id.split('\u{0}').next().unwrap_or("")
}

/// Every route's keys.
///
/// A key is kept until its TTL ends, never evicted early to make room:
/// an evicted key would let a retry through a second time, which is what
/// keys are for. So when the store is full a new key is refused (503)
/// until old ones expire, and each caller has a quota of its own (429
/// past it), so one caller can't fill the store for everyone.
#[derive(Default)]
pub struct Store {
    inner: Mutex<Inner>,
    max_keys: usize,
    max_bytes: usize,
    /// The site's store, shared with the other gateways, when set.
    fleet: std::sync::OnceLock<Fleet>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store")
            .field("keys", &self.len())
            .field("shared", &self.fleet.get().is_some())
            .finish()
    }
}

/// Connections to the site's store, used in turn.
struct Fleet {
    stores: Vec<Arc<crate::cluster::Store>>,
    next: std::sync::atomic::AtomicUsize,
    /// When the store was last said to be down, in seconds since start.
    warned: std::sync::atomic::AtomicU64,
    /// Until when, in seconds since start, the store is not asked after a
    /// failure, so requests don't each wait for it to time out.
    skip_until: std::sync::atomic::AtomicU64,
}

/// Seconds since the first call, plus 60, so 0 is always in the past.
fn secs() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs() + 60
}

impl Fleet {
    fn pick(&self) -> Arc<crate::cluster::Store> {
        let i = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Arc::clone(&self.stores[i % self.stores.len()])
    }

    fn usable(&self) -> bool {
        self.skip_until.load(std::sync::atomic::Ordering::Relaxed) <= secs()
    }

    fn warn(&self, e: &std::io::Error) {
        use std::sync::atomic::Ordering::Relaxed;
        let now = secs();
        self.skip_until.store(now + 5, Relaxed);
        let last = self.warned.load(Relaxed);
        if now >= last + 60
            && self
                .warned
                .compare_exchange(last, now, Relaxed, Relaxed)
                .is_ok()
        {
            log::warn!(
                "idempotency keys: the site's store can't be reached ({e}); this gateway checks only its own keys until it can"
            );
        }
    }
}

/// A key as the site's store keeps it.
#[derive(serde::Serialize, serde::Deserialize)]
struct Shared {
    fp: String,
    /// "in_progress", "unknown" or "done".
    state: String,
    #[serde(default)]
    status: u16,
    #[serde(default)]
    headers: Vec<(String, String)>,
    /// Base64.
    #[serde(default)]
    body: String,
}

/// Where a ticket's outcome goes in the site's store.
#[derive(Clone)]
struct Slot {
    store: Arc<crate::cluster::Store>,
    key: String,
    /// The caller's set of live keys, for its quota.
    scope: String,
    fp: String,
    ttl_ms: u64,
}

impl std::fmt::Debug for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slot").field("key", &self.key).finish()
    }
}

impl Slot {
    fn write(self, state: &str, answer: Option<&Stored>) {
        use base64::Engine;
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let value = Shared {
            fp: self.fp.clone(),
            state: state.to_string(),
            status: answer.map_or(0, |a| a.status),
            headers: answer.map(|a| a.headers.clone()).unwrap_or_default(),
            body: answer.map_or(String::new(), |a| {
                base64::engine::general_purpose::STANDARD.encode(&a.body)
            }),
        };
        let delete = state == "free";
        handle.spawn(async move {
            let r = if delete {
                self.store.unclaim(&self.key, &self.scope).await
            } else {
                let json = serde_json::to_vec(&value).unwrap_or_default();
                self.store.replace(&self.key, &json, self.ttl_ms).await
            };
            if let Err(e) = r {
                log::warn!("idempotency keys: cannot record an outcome in the site's store: {e}");
            }
        });
    }
}

/// What to do with a request that carries a key.
#[derive(Debug)]
pub enum Begin {
    /// Send it upstream; the ticket keeps its answer.
    Go(Ticket),
    /// Answer with this, from the first request.
    Replay(Arc<Stored>),
    /// 409: the first is in progress.
    InProgress,
    /// 409: the first's outcome is unknown.
    Unknown,
    /// 422: the key was used for a different request.
    Mismatch,
    /// 429: this caller holds its most keys on this route.
    CallerFull,
    /// 503: the gateway holds its most keys.
    Full,
}

/// The hash a request is told apart by: method, path and query, body.
pub fn fingerprint(method: &str, target: &str, body: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    for part in [method.as_bytes(), target.as_bytes()] {
        h.update((part.len() as u64).to_be_bytes());
        h.update(part);
    }
    h.update(body);
    h.finalize().into()
}

/// A key the client may send: 1 to 255 visible ASCII characters.
pub fn valid_key(k: &[u8]) -> bool {
    !k.is_empty() && k.len() <= 255 && k.iter().all(|b| b.is_ascii_graphic())
}

impl Store {
    pub fn new() -> Store {
        Store::with_limits(MAX_KEYS, MAX_BYTES)
    }

    pub fn with_limits(max_keys: usize, max_bytes: usize) -> Store {
        Store {
            inner: Mutex::default(),
            max_keys,
            max_bytes,
            fleet: std::sync::OnceLock::new(),
        }
    }

    /// Shares keys with the other gateways of the site through these
    /// connections to its store. Only the first call counts.
    pub(crate) fn share_through(&self, stores: Vec<crate::cluster::Store>) {
        if stores.is_empty() {
            return;
        }
        let _ = self.fleet.set(Fleet {
            stores: stores.into_iter().map(Arc::new).collect(),
            next: Default::default(),
            warned: Default::default(),
            skip_until: Default::default(),
        });
    }

    /// Like [`Store::begin`], and with keys shared through the site's
    /// store, the other gateways' keys count too.
    pub async fn begin_fleet(
        self: &Arc<Self>,
        scope: &str,
        key: &str,
        fingerprint: [u8; 32],
        ttl: Duration,
        per_scope: usize,
    ) -> Begin {
        use base64::Engine;
        let local = self.begin(scope, key, fingerprint, ttl, per_scope);
        let Begin::Go(mut ticket) = local else {
            return local;
        };
        let Some(fleet) = self.fleet.get().filter(|f| f.usable()) else {
            return Begin::Go(ticket);
        };
        let store = fleet.pick();
        let id = hex::encode(Sha256::digest(format!("{scope}\u{0}{key}").as_bytes()));
        let fp = hex::encode(fingerprint);
        let ttl_ms = ttl.as_millis() as u64;
        let claim = Shared {
            fp: fp.clone(),
            state: "in_progress".into(),
            status: 0,
            headers: Vec::new(),
            body: String::new(),
        };
        let claim = serde_json::to_vec(&claim).unwrap_or_default();
        let scope_key = format!("scope:{}", hex::encode(Sha256::digest(scope.as_bytes())));
        let seen = match store
            .claim(&id, &scope_key, &claim, ttl_ms, per_scope)
            .await
        {
            Ok(crate::cluster::Claim::Claimed) => {
                ticket.slot = Some(Slot {
                    store,
                    key: id,
                    scope: scope_key,
                    fp,
                    ttl_ms,
                });
                return Begin::Go(ticket);
            }
            Ok(crate::cluster::Claim::Held(v)) => v,
            Ok(crate::cluster::Claim::CallerFull) => {
                ticket.forget();
                return Begin::CallerFull;
            }
            Err(e) => {
                fleet.warn(&e);
                return Begin::Go(ticket);
            }
        };
        // Another gateway has the key: answer as it would.
        ticket.forget();
        let Ok(seen) = serde_json::from_slice::<Shared>(&seen) else {
            return Begin::Unknown;
        };
        if seen.fp != fp {
            return Begin::Mismatch;
        }
        match seen.state.as_str() {
            "in_progress" => Begin::InProgress,
            "done" => match base64::engine::general_purpose::STANDARD.decode(&seen.body) {
                Ok(body) => Begin::Replay(Arc::new(Stored {
                    status: seen.status,
                    headers: seen.headers,
                    body,
                })),
                Err(_) => Begin::Unknown,
            },
            _ => Begin::Unknown,
        }
    }

    /// Looks up `key` for `scope` (the route and who is calling). A new key
    /// is held as in progress until the ticket finishes or is dropped.
    /// `per_scope` is the most keys one scope may hold at once.
    pub fn begin(
        self: &Arc<Self>,
        scope: &str,
        key: &str,
        fingerprint: [u8; 32],
        ttl: Duration,
        per_scope: usize,
    ) -> Begin {
        let id = format!("{scope}\u{0}{key}");
        let now = Instant::now();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = g.map.get(&id) {
            if e.expires > now {
                if e.fingerprint != fingerprint {
                    return Begin::Mismatch;
                }
                return match &e.state {
                    State::InProgress => Begin::InProgress,
                    State::Unknown => Begin::Unknown,
                    State::Done(s) => Begin::Replay(Arc::clone(s)),
                };
            }
            g.remove(&id);
        }
        Self::expire(&mut g, now);
        if g.per_scope.get(scope).copied().unwrap_or(0) >= per_scope {
            return Begin::CallerFull;
        }
        if g.map.len() >= self.max_keys {
            return Begin::Full;
        }
        g.seq += 1;
        let seq = g.seq;
        g.order.push_back((seq, id.clone()));
        *g.per_scope.entry(scope.to_string()).or_default() += 1;
        g.map.insert(
            id.clone(),
            Entry {
                fingerprint,
                state: State::InProgress,
                expires: now + ttl,
                seq,
            },
        );
        Begin::Go(Ticket {
            store: Arc::clone(self),
            id,
            seq,
            done: false,
            slot: None,
        })
    }

    /// Drops keys whose TTL has ended. Keys are queued in the order they
    /// were added; TTLs differ by route, so a long-lived key at the front
    /// can hold back shorter ones behind it for a while, which only delays
    /// freeing memory, never keeps a key past its TTL for lookups. Keys
    /// still in progress stay: their requests are running.
    fn expire(g: &mut Inner, now: Instant) {
        // Look past a bounded number of long-lived keys at the front, so
        // shorter TTLs behind them are freed too.
        let mut skipped = 0;
        let mut i = 0;
        while i < g.order.len() && skipped < 64 {
            let (seq, id) = &g.order[i];
            let (seq, live) = match g.map.get(id) {
                Some(e) if e.seq == *seq => (
                    *seq,
                    e.expires > now || matches!(e.state, State::InProgress),
                ),
                _ => (0, false),
            };
            if live {
                skipped += 1;
                i += 1;
                continue;
            }
            let (_, id) = g.order.remove(i).expect("in range");
            if seq != 0 {
                g.remove(&id);
            }
        }
    }

    /// Sets the outcome of ticket `seq`'s key, if the key is still that
    /// ticket's.
    fn set(&self, id: &str, seq: u64, state: Option<State>) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.map.get(id).is_none_or(|e| e.seq != seq) {
            return;
        }
        match state {
            None => {
                g.remove(id);
            }
            Some(State::Done(s)) => {
                let size = s.size();
                Self::expire(&mut g, Instant::now());
                // No room to keep it: it reached the upstream, so its
                // outcome is unknown, which is safe; keys are never
                // evicted early to make room.
                let state = if g.bytes + size > self.max_bytes {
                    State::Unknown
                } else {
                    g.bytes += size;
                    State::Done(s)
                };
                if let Some(e) = g.map.get_mut(id) {
                    e.state = state;
                }
            }
            Some(s) => {
                if let Some(e) = g.map.get_mut(id) {
                    e.state = s;
                }
            }
        }
    }

    /// Keys held now, for tests and the dashboard.
    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A first request with a key, on its way upstream. Dropping it without
/// `finish` or `release` marks the key's outcome unknown.
#[derive(Debug)]
pub struct Ticket {
    store: Arc<Store>,
    id: String,
    seq: u64,
    done: bool,
    /// The key's place in the site's store, when this gateway claimed it
    /// there.
    slot: Option<Slot>,
}

impl Ticket {
    /// Keeps the upstream's answer for replays.
    pub fn finish(mut self, answer: Stored) {
        self.done = true;
        if let Some(s) = self.slot.take() {
            s.write("done", Some(&answer));
        }
        self.store
            .set(&self.id, self.seq, Some(State::Done(Arc::new(answer))));
    }

    /// The request was not carried out: the key is free again.
    pub fn release(mut self) {
        self.done = true;
        if let Some(s) = self.slot.take() {
            s.write("free", None);
        }
        self.store.set(&self.id, self.seq, None);
    }

    /// Drops this gateway's own hold on the key, leaving the site's store
    /// as it is: another gateway owns it.
    fn forget(mut self) {
        self.done = true;
        self.store.set(&self.id, self.seq, None);
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if !self.done {
            if let Some(s) = self.slot.take() {
                s.write("unknown", None);
            }
            self.store.set(&self.id, self.seq, Some(State::Unknown));
        }
    }
}

/// Collects an answer for a ticket, up to a size.
#[derive(Debug)]
pub struct Recorder {
    pub ticket: Option<Ticket>,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    max: usize,
    too_large: bool,
}

impl Recorder {
    pub fn new(ticket: Ticket, max: usize) -> Recorder {
        Recorder {
            ticket: Some(ticket),
            status: 0,
            headers: Vec::new(),
            body: Vec::new(),
            max,
            too_large: false,
        }
    }

    /// The answer's head. Hop-by-hop and framing headers are not kept.
    pub fn head(&mut self, status: u16, headers: impl Iterator<Item = (String, String)>) {
        self.status = status;
        self.headers = headers
            .filter(|(n, _)| {
                let n = n.to_ascii_lowercase();
                !matches!(
                    n.as_str(),
                    "connection"
                        | "keep-alive"
                        | "proxy-connection"
                        | "transfer-encoding"
                        | "te"
                        | "trailer"
                        | "upgrade"
                        | "content-length"
                        | "x-request-id"
                )
            })
            .collect();
    }

    pub fn feed(&mut self, d: &[u8]) {
        if self.too_large {
            return;
        }
        if self.body.len() + d.len() > self.max {
            self.too_large = true;
            self.body = Vec::new();
        } else {
            self.body.extend_from_slice(d);
        }
    }

    /// The whole answer went to the client. One too large to keep leaves
    /// the key's outcome unknown.
    pub fn finish(mut self) {
        let Some(t) = self.ticket.take() else {
            return;
        };
        if self.too_large || self.status == 0 {
            return;
        }
        // 429 and 503 say the request was not carried out: a retry with
        // the same key should go through, not get this answer for a day.
        if matches!(self.status, 429 | 503) {
            return t.release();
        }
        t.finish(Stored {
            status: self.status,
            headers: std::mem::take(&mut self.headers),
            body: std::mem::take(&mut self.body),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TTL: Duration = Duration::from_secs(60);
    const PER: usize = 1000;

    fn answer(body: &str) -> Stored {
        Stored {
            status: 201,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn replays_the_first_answer() {
        let s = Arc::new(Store::new());
        let fp = fingerprint("POST", "/pay", b"{\"amount\":5}");
        let Begin::Go(t) = s.begin("r|alice", "k1", fp, TTL, PER) else {
            panic!()
        };
        assert!(matches!(
            s.begin("r|alice", "k1", fp, TTL, PER),
            Begin::InProgress
        ));
        t.finish(answer("charged"));
        match s.begin("r|alice", "k1", fp, TTL, PER) {
            Begin::Replay(a) => assert_eq!(*a, answer("charged")),
            other => panic!("{other:?}"),
        }
        // Another consumer's key of the same name is its own.
        assert!(matches!(s.begin("r|bob", "k1", fp, TTL, PER), Begin::Go(_)));
        // The same key for a different request is refused.
        let other = fingerprint("POST", "/pay", b"{\"amount\":6}");
        assert!(matches!(
            s.begin("r|alice", "k1", other, TTL, PER),
            Begin::Mismatch
        ));
    }

    #[test]
    fn released_keys_are_free_and_dropped_ones_unknown() {
        let s = Arc::new(Store::new());
        let fp = fingerprint("POST", "/pay", b"");
        let Begin::Go(t) = s.begin("r", "k", fp, TTL, PER) else {
            panic!()
        };
        t.release();
        let Begin::Go(t) = s.begin("r", "k", fp, TTL, PER) else {
            panic!("a released key is free")
        };
        drop(t);
        assert!(matches!(s.begin("r", "k", fp, TTL, PER), Begin::Unknown));
    }

    #[test]
    fn keys_expire() {
        let s = Arc::new(Store::new());
        let fp = fingerprint("POST", "/", b"");
        let Begin::Go(t) = s.begin("r", "k", fp, Duration::from_millis(20), PER) else {
            panic!()
        };
        t.finish(answer("x"));
        std::thread::sleep(Duration::from_millis(40));
        assert!(matches!(s.begin("r", "k", fp, TTL, PER), Begin::Go(_)));
    }

    #[test]
    fn live_keys_are_never_evicted_to_make_room() {
        let s = Arc::new(Store::with_limits(3, 10_000));
        let fp = fingerprint("POST", "/", b"");
        for k in ["a", "b", "c"] {
            let Begin::Go(t) = s.begin("r|x", k, fp, TTL, PER) else {
                panic!()
            };
            t.finish(answer(k));
        }
        // Full: a new key is refused, and the old ones still replay.
        assert!(matches!(s.begin("r|y", "d", fp, TTL, PER), Begin::Full));
        assert!(matches!(
            s.begin("r|x", "a", fp, TTL, PER),
            Begin::Replay(_)
        ));
        // Room comes back as keys expire.
        let s = Arc::new(Store::with_limits(1, 10_000));
        let Begin::Go(t) = s.begin("r", "a", fp, Duration::from_millis(20), PER) else {
            panic!()
        };
        t.finish(answer("a"));
        assert!(matches!(s.begin("r", "b", fp, TTL, PER), Begin::Full));
        std::thread::sleep(Duration::from_millis(40));
        assert!(matches!(s.begin("r", "b", fp, TTL, PER), Begin::Go(_)));
        // No bytes left: the answer is not kept, and its outcome is unknown.
        let s = Arc::new(Store::with_limits(100, 300));
        for k in ["a", "b", "c"] {
            let Begin::Go(t) = s.begin("r", k, fp, TTL, PER) else {
                panic!()
            };
            t.finish(answer(&"x".repeat(100)));
        }
        assert!(matches!(s.begin("r", "a", fp, TTL, PER), Begin::Replay(_)));
        assert!(matches!(s.begin("r", "c", fp, TTL, PER), Begin::Unknown));
        assert!(s.inner.lock().unwrap().bytes <= 300);
    }

    #[test]
    fn one_caller_cannot_fill_the_store() {
        let s = Arc::new(Store::new());
        let fp = fingerprint("POST", "/", b"");
        for k in 0..5 {
            let Begin::Go(t) = s.begin("r|mallory", &k.to_string(), fp, TTL, 5) else {
                panic!()
            };
            t.finish(answer("x"));
        }
        assert!(matches!(
            s.begin("r|mallory", "6", fp, TTL, 5),
            Begin::CallerFull
        ));
        assert!(matches!(s.begin("r|alice", "6", fp, TTL, 5), Begin::Go(_)));
        // Released keys give their place back.
        let Begin::Go(t) = s.begin("r|bob", "1", fp, TTL, 1) else {
            panic!()
        };
        t.release();
        assert!(matches!(s.begin("r|bob", "2", fp, TTL, 1), Begin::Go(_)));
    }

    #[test]
    fn an_old_ticket_never_touches_a_new_entry() {
        let s = Arc::new(Store::new());
        let fp = fingerprint("POST", "/", b"");
        let Begin::Go(old) = s.begin("r", "k", fp, Duration::from_millis(10), PER) else {
            panic!()
        };
        std::thread::sleep(Duration::from_millis(20));
        // The first ran past its TTL; the key starts again.
        let Begin::Go(new) = s.begin("r", "k", fp, TTL, PER) else {
            panic!()
        };
        old.release();
        assert!(matches!(s.begin("r", "k", fp, TTL, PER), Begin::InProgress));
        new.finish(answer("second"));
        assert!(matches!(s.begin("r", "k", fp, TTL, PER), Begin::Replay(_)));
    }

    #[test]
    fn refusals_from_upstream_free_the_key() {
        let s = Arc::new(Store::new());
        let fp = fingerprint("POST", "/", b"");
        for status in [429, 503] {
            let Begin::Go(t) = s.begin("r", "k", fp, TTL, PER) else {
                panic!("{status}")
            };
            let mut r = Recorder::new(t, 100);
            r.head(status, std::iter::empty());
            r.finish();
        }
        let Begin::Go(t) = s.begin("r", "k", fp, TTL, PER) else {
            panic!()
        };
        let mut r = Recorder::new(t, 100);
        r.head(500, std::iter::empty());
        r.finish();
        assert!(matches!(s.begin("r", "k", fp, TTL, PER), Begin::Replay(_)));
    }

    #[test]
    fn recorder_keeps_small_answers_only() {
        let s = Arc::new(Store::new());
        let fp = fingerprint("POST", "/", b"");
        let Begin::Go(t) = s.begin("r", "small", fp, TTL, PER) else {
            panic!()
        };
        let mut r = Recorder::new(t, 10);
        r.head(
            200,
            [
                ("Content-Type".to_string(), "text/plain".to_string()),
                ("Transfer-Encoding".to_string(), "chunked".to_string()),
            ]
            .into_iter(),
        );
        r.feed(b"hello");
        r.finish();
        let Begin::Replay(a) = s.begin("r", "small", fp, TTL, PER) else {
            panic!()
        };
        assert_eq!(a.body, b"hello");
        assert_eq!(
            a.headers,
            vec![("Content-Type".into(), "text/plain".into())]
        );

        let Begin::Go(t) = s.begin("r", "big", fp, TTL, PER) else {
            panic!()
        };
        let mut r = Recorder::new(t, 10);
        r.head(200, std::iter::empty());
        r.feed(b"hello world, too long");
        r.finish();
        assert!(matches!(s.begin("r", "big", fp, TTL, PER), Begin::Unknown));
    }

    #[test]
    fn keys_are_checked() {
        assert!(valid_key(b"0f1e2d3c-aaaa-bbbb"));
        assert!(!valid_key(b""));
        assert!(!valid_key(b"has space"));
        assert!(!valid_key(&[b'a'; 256]));
    }
}
