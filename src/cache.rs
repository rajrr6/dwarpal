// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! The HTTP response cache: a route with `cache` answers repeated `GET`
//! requests from the gateway's memory instead of sending each one to the
//! upstream.
//!
//! An answer is kept when its status is one of the route's `statuses`, it
//! sets no cookie, and (unless `respect_cache_control = false`) its
//! `Cache-Control` doesn't say `no-store`, `private` or `no-cache`. It is
//! kept for the answer's `s-maxage` or `max-age`, less any `Age`, or the
//! route's `ttl_secs` when it gives neither. An answer with `Vary` is kept
//! once for each set of values of the headers it names; `Vary: *` is never
//! kept.
//!
//! A request is answered from the cache by route, host, path and query (or
//! just the path, with `ignore_query`), the route's `key_headers`, and the
//! caller: a signed-in consumer gets answers kept for them alone, unless the
//! route is `shared`. A request that carries a cookie or an `Authorization`
//! header the gateway didn't check itself goes to the upstream, since the
//! answer may be that caller's own, unless the route keys on that header.
//!
//! Clients can't make the gateway skip its cache (a `Cache-Control:
//! no-cache` from a client is passed on but not obeyed), so one client
//! can't send every request through to the upstream. An operator empties
//! the cache through the admin API instead.
//!
//! With `stale_if_error_secs`, an answer past its time is kept that much
//! longer, and sent (with `x-cache: STALE`) when the upstream can't be
//! reached, has no healthy target, or answers with a 5xx.
//!
//! Each gateway keeps its cache in its own memory, at most `[cache]
//! max_bytes` in all, dropping the least recently used answers first. With
//! `[cluster]` the gateways of a site also copy each other's answers (see
//! [`crate::cacheshare`]): an answer one gateway keeps is sent, in the
//! background, through the site's store to the others, which keep it too,
//! so a page fetched once is a hit on every gateway within about a second.
//! A request never waits for the store; when it is down each gateway goes
//! on with its own cache. A purge on one gateway empties every gateway's.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The answer header that says how the cache served a request: `HIT`,
/// `MISS` or `STALE`.
pub const HEADER: &str = "x-cache";

/// Total size of kept answers when `[cache]` doesn't say.
pub const DEFAULT_MAX_BYTES: usize = 256 * 1024 * 1024;

/// Largest cache the config may ask for.
pub const MAX_MAX_BYTES: usize = 64 * 1024 * 1024 * 1024;

/// Most versions (by `Vary`) of one answer kept.
const MAX_VARIANTS: usize = 16;

/// The store is split by key so gateway workers rarely wait on each other.
const SHARDS: usize = 16;

/// `[cache]`: gateway-wide settings.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CacheConfig {
    /// Most bytes of answers kept, over every route.
    #[serde(default = "default_max_bytes")]
    pub max_bytes: usize,
    /// With `[cluster]`: copy answers to and from the site's other
    /// gateways. Off: each gateway caches alone.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub fleet: bool,
}

impl Default for CacheConfig {
    fn default() -> CacheConfig {
        CacheConfig {
            max_bytes: DEFAULT_MAX_BYTES,
            fleet: true,
        }
    }
}

/// Largest answer body copied to the site's other gateways; larger ones
/// stay on the gateway that fetched them, so the store stays small.
pub const FLEET_MAX_BODY: usize = 1024 * 1024;

fn default_max_bytes() -> usize {
    DEFAULT_MAX_BYTES
}

/// A route's `cache` settings.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteCache {
    /// Seconds an answer is kept when it doesn't say itself.
    #[serde(default = "default_ttl")]
    pub ttl_secs: u64,
    /// Statuses whose answers are kept.
    #[serde(default = "default_statuses")]
    pub statuses: Vec<u16>,
    /// Request headers whose values pick the answer too, such as
    /// `accept-language`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key_headers: Vec<String>,
    /// Key on the path alone, so `?utm_source=x` gets the same answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_query: bool,
    /// Signed-in consumers share answers. Off: each consumer has their own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
    /// Follow the upstream's `Cache-Control` (and `Age`). Off: keep every
    /// answer with a listed status for `ttl_secs`.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub respect_cache_control: bool,
    /// Largest answer body kept; a larger one is passed on, not kept.
    #[serde(default = "default_max_body")]
    pub max_body_bytes: usize,
    /// Seconds an expired answer is still kept, to send when the upstream
    /// fails.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub stale_if_error_secs: u64,
}

impl Default for RouteCache {
    fn default() -> RouteCache {
        RouteCache {
            ttl_secs: default_ttl(),
            statuses: default_statuses(),
            key_headers: Vec::new(),
            ignore_query: false,
            shared: false,
            respect_cache_control: true,
            max_body_bytes: default_max_body(),
            stale_if_error_secs: 0,
        }
    }
}

fn default_ttl() -> u64 {
    60
}

fn default_statuses() -> Vec<u16> {
    vec![200, 203, 204, 300, 301, 308, 404, 410]
}

fn default_max_body() -> usize {
    1024 * 1024
}

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Checks a route's cache settings.
pub fn check(c: &RouteCache) -> Result<(), String> {
    if !(1..=31_536_000).contains(&c.ttl_secs) {
        return Err("cache ttl_secs must be 1 to 31536000 (a year)".into());
    }
    if c.statuses.is_empty() || c.statuses.iter().any(|s| !(200..=599).contains(s)) {
        return Err("cache statuses must be a list of statuses from 200 to 599".into());
    }
    if c.statuses.contains(&206) {
        return Err("cache statuses can't hold 206: partial answers are not kept".into());
    }
    for h in &c.key_headers {
        if http::HeaderName::from_bytes(h.as_bytes()).is_err() {
            return Err(format!("cache key header '{h}' is not a header name"));
        }
    }
    if !(1..=64 * 1024 * 1024).contains(&c.max_body_bytes) {
        return Err("cache max_body_bytes must be 1 to 67108864 (64 MiB)".into());
    }
    if c.stale_if_error_secs > 604_800 {
        return Err("cache stale_if_error_secs must be at most 604800 (7 days)".into());
    }
    Ok(())
}

/// Checks `[cache]`.
pub fn check_global(c: &CacheConfig) -> Result<(), String> {
    if !(1024 * 1024..=MAX_MAX_BYTES).contains(&c.max_bytes) {
        return Err("cache.max_bytes must be 1 MiB to 64 GiB".into());
    }
    Ok(())
}

/// A kept answer.
#[derive(Debug)]
pub struct Entry {
    pub status: u16,
    /// End-to-end headers as the upstream sent them, without length,
    /// framing, `age` or the gateway's own.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The request headers the answer's `Vary` names, and their values.
    vary: Vec<(String, Option<String>)>,
    route: String,
    path: String,
    /// The answer's age when it arrived.
    age_then: u64,
    stored: Instant,
    /// When it was kept, in Unix milliseconds, for other gateways.
    stored_ms: u64,
    fresh_until: Instant,
    keep_until: Instant,
    /// The body compressed, brotli then gzip, made at the first hit that
    /// asks for it, so later hits send it without compressing again.
    /// Smaller than `body`, and not counted in `size`: at most about as
    /// much again on top of a compressible answer.
    compressed: [OnceLock<Option<Vec<u8>>>; 2],
}

/// An answer as it goes to the site's other gateways: its parts, with
/// times in Unix milliseconds, then the body.
#[derive(Debug, Serialize, Deserialize)]
struct Wire {
    status: u16,
    headers: Vec<(String, String)>,
    vary: Vec<(String, Option<String>)>,
    route: String,
    path: String,
    age_then: u64,
    stored_ms: u64,
    fresh_ms: u64,
    keep_ms: u64,
}

/// What to tell the site's other gateways.
#[derive(Debug)]
pub enum Share {
    /// An answer kept here: its key, its place in the store (key and
    /// variant), how long to keep it there, and its bytes.
    Keep {
        id: String,
        ttl_ms: u64,
        bytes: Vec<u8>,
    },
    /// A purge made here.
    Purge {
        route: Option<String>,
        path_prefix: Option<String>,
        at_ms: u64,
    },
}

impl Entry {
    /// The body compressed with `enc`, made once and kept; `None` if
    /// compressing failed, and the answer then goes as it is.
    fn compressed(&self, enc: crate::shaping::Encoding) -> Option<&[u8]> {
        let slot = match enc {
            crate::shaping::Encoding::Br => &self.compressed[0],
            crate::shaping::Encoding::Gzip => &self.compressed[1],
        };
        slot.get_or_init(|| {
            let mut w = crate::shaping::Encoder::sized(enc, Some(self.body.len() as u64));
            let mut out = w.feed(&self.body).ok()?;
            out.extend(w.finish().ok()?);
            Some(out)
        })
        .as_deref()
    }

    /// The entry's bytes for the site's other gateways, and until when (in
    /// Unix milliseconds) they may keep it.
    fn to_wire(&self, now: Instant, now_ms: u64) -> (Vec<u8>, u64) {
        let left = |t: Instant| now_ms + t.saturating_duration_since(now).as_millis() as u64;
        let w = Wire {
            status: self.status,
            headers: self.headers.clone(),
            vary: self.vary.clone(),
            route: self.route.clone(),
            path: self.path.clone(),
            age_then: self.age_then,
            stored_ms: self.stored_ms,
            fresh_ms: left(self.fresh_until),
            keep_ms: left(self.keep_until),
        };
        let meta = serde_json::to_vec(&w).unwrap_or_default();
        let mut out = Vec::with_capacity(4 + meta.len() + self.body.len());
        out.extend_from_slice(&(meta.len() as u32).to_be_bytes());
        out.extend_from_slice(&meta);
        out.extend_from_slice(&self.body);
        (out, w.keep_ms)
    }

    /// An entry another gateway sent, or `None` when it is malformed or
    /// past its keep time.
    fn from_wire(b: &[u8], now: Instant, now_ms: u64) -> Option<Entry> {
        let n = u32::from_be_bytes(b.get(..4)?.try_into().ok()?) as usize;
        let meta = b.get(4..4 + n)?;
        let body = b.get(4 + n..)?.to_vec();
        let w: Wire = serde_json::from_slice(meta).ok()?;
        if w.keep_ms <= now_ms {
            return None;
        }
        let at = |ms: u64| now + Duration::from_millis(ms.saturating_sub(now_ms));
        let stored = now
            .checked_sub(Duration::from_millis(now_ms.saturating_sub(w.stored_ms)))
            .unwrap_or(now);
        Some(Entry {
            status: w.status,
            headers: w.headers,
            body,
            vary: w.vary,
            route: w.route,
            path: w.path,
            age_then: w.age_then,
            stored,
            stored_ms: w.stored_ms,
            fresh_until: at(w.fresh_ms),
            keep_until: at(w.keep_ms),
            compressed: Default::default(),
        })
    }

    fn size(&self) -> usize {
        self.body.len()
            + self
                .headers
                .iter()
                .map(|(n, v)| n.len() + v.len() + 16)
                .sum::<usize>()
            + self.route.len()
            + self.path.len()
            + 200
    }

    /// Seconds since the upstream made this answer.
    pub fn age(&self, now: Instant) -> u64 {
        self.age_then + now.saturating_duration_since(self.stored).as_secs()
    }

    fn matches(&self, req: &[(String, String)]) -> bool {
        self.vary
            .iter()
            .all(|(n, v)| header(req, n) == v.as_deref())
    }

    /// The answer's headers as the gateway sends them from the cache.
    pub fn answer_headers(&self, how: &str, now: Instant) -> Vec<(String, String)> {
        let mut h = self.headers.clone();
        h.push(("age".into(), self.age(now).to_string()));
        h.push((HEADER.into(), how.into()));
        h
    }
}

fn header<'a>(req: &'a [(String, String)], name: &str) -> Option<&'a str> {
    req.iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// How a request's lookup went.
#[derive(Debug)]
pub enum Lookup {
    /// A fresh answer to send.
    Hit(Arc<Entry>),
    /// Go to the upstream; with an expired answer to fall back on.
    Miss(Option<Arc<Entry>>),
}

/// Counts of how requests went, for one route.
#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct Counts {
    pub hits: u64,
    pub misses: u64,
    /// Requests the cache had to pass by: a cookie, an unchecked
    /// `Authorization`.
    pub bypassed: u64,
    /// Expired answers sent because the upstream failed.
    pub stale: u64,
    /// Answers kept.
    pub stored: u64,
    /// Answers copied here from the site's other gateways.
    pub from_fleet: u64,
}

impl Counts {
    fn add(&mut self, o: &Counts) {
        self.hits += o.hits;
        self.misses += o.misses;
        self.bypassed += o.bypassed;
        self.stale += o.stale;
        self.stored += o.stored;
        self.from_fleet += o.from_fleet;
    }
}

#[derive(Debug)]
struct Slot {
    seq: u64,
    variants: Vec<Arc<Entry>>,
}

#[derive(Debug, Default)]
struct Shard {
    map: HashMap<[u8; 32], Slot>,
    /// Keys by when they were last used, oldest first.
    lru: BTreeMap<u64, [u8; 32]>,
    seq: u64,
    bytes: usize,
    counts: HashMap<String, Counts>,
}

impl Shard {
    fn count(&mut self, route: &str) -> &mut Counts {
        if !self.counts.contains_key(route) {
            self.counts.insert(route.to_string(), Counts::default());
        }
        self.counts.get_mut(route).expect("just added")
    }

    fn touch(&mut self, key: &[u8; 32]) {
        self.seq += 1;
        let seq = self.seq;
        if let Some(s) = self.map.get_mut(key) {
            self.lru.remove(&s.seq);
            s.seq = seq;
            self.lru.insert(seq, *key);
        }
    }

    fn drop_key(&mut self, key: &[u8; 32]) {
        if let Some(s) = self.map.remove(key) {
            self.lru.remove(&s.seq);
            self.bytes -= s.variants.iter().map(|e| e.size()).sum::<usize>();
        }
    }

    /// Drops answers past their keep time from a slot.
    fn prune(&mut self, key: &[u8; 32], now: Instant) {
        let Some(s) = self.map.get_mut(key) else {
            return;
        };
        let mut freed = 0;
        s.variants.retain(|e| {
            let keep = e.keep_until > now;
            if !keep {
                freed += e.size();
            }
            keep
        });
        self.bytes -= freed;
        if s.variants.is_empty() {
            self.drop_key(key);
        }
    }
}

/// Every route's kept answers.
pub struct Store {
    shards: Vec<Mutex<Shard>>,
    /// With `[cluster]`: where answers and purges go to be told to the
    /// site's other gateways.
    share: std::sync::OnceLock<tokio::sync::mpsc::Sender<Share>>,
    /// Whether `[cache] fleet` is on; set from the live config.
    sharing: std::sync::atomic::AtomicBool,
    /// Recent purges (route, prefix, Unix ms): a copy of an answer kept
    /// before one arriving late is not taken.
    purged: Mutex<std::collections::VecDeque<Purged>>,
}

/// A purge remembered: route, path prefix, and when, in Unix ms.
type Purged = (Option<String>, Option<String>, u64);

/// How long a purge is remembered, to turn away copies kept before it.
const PURGE_MEMORY_MS: u64 = 60_000;

impl Default for Store {
    fn default() -> Store {
        Store::new()
    }
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (entries, bytes) = self.size();
        f.debug_struct("Store")
            .field("entries", &entries)
            .field("bytes", &bytes)
            .finish()
    }
}

fn shard_of(key: &[u8; 32]) -> usize {
    key[0] as usize % SHARDS
}

fn route_shard(route: &str) -> usize {
    shard_of(&Sha256::digest(route.as_bytes()).into())
}

impl Store {
    pub fn new() -> Store {
        Store {
            shards: (0..SHARDS).map(|_| Mutex::default()).collect(),
            share: std::sync::OnceLock::new(),
            sharing: std::sync::atomic::AtomicBool::new(false),
            purged: Mutex::default(),
        }
    }

    /// Tells the site's other gateways of answers and purges through
    /// `tx`. Only the first call counts.
    pub fn share_through(&self, tx: tokio::sync::mpsc::Sender<Share>) {
        let _ = self.share.set(tx);
    }

    /// Turns sharing with the site's other gateways on or off.
    pub fn set_sharing(&self, on: bool) {
        self.sharing.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    fn sharing(&self) -> Option<&tokio::sync::mpsc::Sender<Share>> {
        self.share
            .get()
            .filter(|_| self.sharing.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// Takes an answer another gateway of the site kept. `id` is its place
    /// in the store, as [`Share::Keep`] gave it. Returns whether it was
    /// kept here.
    pub fn take_shared(&self, id: &str, bytes: &[u8], max_bytes: usize) -> bool {
        let Some(key) = id
            .split(':')
            .next()
            .and_then(|k| hex::decode(k).ok())
            .and_then(|k| <[u8; 32]>::try_from(k).ok())
        else {
            return false;
        };
        let now_ms = crate::access_log::now_ms();
        let Some(e) = Entry::from_wire(bytes, Instant::now(), now_ms) else {
            return false;
        };
        let purged = self.purged.lock().unwrap_or_else(|p| p.into_inner());
        if purged.iter().any(|(r, p, at)| {
            e.stored_ms <= *at
                && r.as_deref().is_none_or(|r| e.route == r)
                && p.as_deref().is_none_or(|p| e.path.starts_with(p))
        }) {
            return false;
        }
        drop(purged);
        self.insert(key, e, max_bytes, true);
        true
    }

    fn remember_purge(&self, route: Option<&str>, path_prefix: Option<&str>, at_ms: u64) {
        let mut p = self.purged.lock().unwrap_or_else(|p| p.into_inner());
        let now = crate::access_log::now_ms();
        while p
            .front()
            .is_some_and(|(_, _, at)| at + PURGE_MEMORY_MS < now)
        {
            p.pop_front();
        }
        if p.len() < 10_000 {
            p.push_back((
                route.map(str::to_string),
                path_prefix.map(str::to_string),
                at_ms,
            ));
        }
    }

    /// Applies a purge made on another gateway of the site at `at_ms`.
    pub fn purge_shared(
        &self,
        route: Option<&str>,
        path_prefix: Option<&str>,
        at_ms: u64,
    ) -> usize {
        self.remember_purge(route, path_prefix, at_ms);
        self.purge_here(route, path_prefix)
    }

    fn shard(&self, i: usize) -> std::sync::MutexGuard<'_, Shard> {
        self.shards[i].lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Looks a request up, and counts a hit or a miss.
    pub fn lookup(&self, fill: &Fill, now: Instant) -> Lookup {
        let mut s = self.shard(shard_of(&fill.key));
        s.prune(&fill.key, now);
        let found = s
            .map
            .get(&fill.key)
            .and_then(|slot| slot.variants.iter().find(|e| e.matches(&fill.req_headers)))
            .cloned();
        match found {
            Some(e) if e.fresh_until > now => {
                s.touch(&fill.key);
                s.count(&fill.route).hits += 1;
                Lookup::Hit(e)
            }
            stale => {
                s.count(&fill.route).misses += 1;
                Lookup::Miss(stale)
            }
        }
    }

    /// Counts a request the cache let by.
    pub fn bypassed(&self, route: &str) {
        self.shard(route_shard(route)).count(route).bypassed += 1;
    }

    /// Counts an expired answer sent because the upstream failed.
    pub fn served_stale(&self, route: &str) {
        self.shard(route_shard(route)).count(route).stale += 1;
    }

    /// Keeps an answer, making room under `max_bytes` by dropping the least
    /// recently used ones.
    fn insert(&self, key: [u8; 32], e: Entry, max_bytes: usize, copied: bool) {
        let room = max_bytes / SHARDS;
        let size = e.size();
        if size > room {
            return;
        }
        let now = Instant::now();
        if !copied
            && e.body.len() <= FLEET_MAX_BODY
            && let Some(tx) = self.sharing()
        {
            let (bytes, keep_ms) = e.to_wire(now, crate::access_log::now_ms());
            let variant = Sha256::digest(serde_json::to_vec(&e.vary).unwrap_or_default());
            let _ = tx.try_send(Share::Keep {
                id: format!("{}:{}", hex::encode(key), hex::encode(&variant[..8])),
                ttl_ms: keep_ms.saturating_sub(crate::access_log::now_ms()),
                bytes,
            });
        }
        let mut s = self.shard(shard_of(&key));
        if copied {
            s.count(&e.route).from_fleet += 1;
        } else {
            s.count(&e.route).stored += 1;
        }
        s.prune(&key, now);
        s.seq += 1;
        let seq = s.seq;
        let e = Arc::new(e);
        let mut freed = 0;
        match s.map.get_mut(&key) {
            Some(slot) => {
                // The same variant again replaces the old one.
                slot.variants.retain(|old| {
                    let same = old.vary == e.vary;
                    if same {
                        freed += old.size();
                    }
                    !same
                });
                if slot.variants.len() >= MAX_VARIANTS {
                    freed += slot.variants.remove(0).size();
                }
                slot.variants.push(e);
                let old_seq = std::mem::replace(&mut slot.seq, seq);
                s.lru.remove(&old_seq);
            }
            None => {
                s.map.insert(
                    key,
                    Slot {
                        seq,
                        variants: vec![e],
                    },
                );
            }
        }
        s.lru.insert(seq, key);
        s.bytes = s.bytes + size - freed;
        while s.bytes > room {
            let Some((_, oldest)) = s.lru.pop_first() else {
                break;
            };
            if let Some(slot) = s.map.remove(&oldest) {
                s.bytes -= slot.variants.iter().map(|e| e.size()).sum::<usize>();
            }
        }
    }

    /// Drops kept answers: every route's, one route's, or one route's under
    /// a path prefix. Returns how many.
    /// With `[cluster]` every gateway of the site drops them too.
    pub fn purge(&self, route: Option<&str>, path_prefix: Option<&str>) -> usize {
        let at_ms = crate::access_log::now_ms();
        self.remember_purge(route, path_prefix, at_ms);
        if let Some(tx) = self.sharing() {
            let _ = tx.try_send(Share::Purge {
                route: route.map(str::to_string),
                path_prefix: path_prefix.map(str::to_string),
                at_ms,
            });
        }
        self.purge_here(route, path_prefix)
    }

    fn purge_here(&self, route: Option<&str>, path_prefix: Option<&str>) -> usize {
        let mut n = 0;
        for i in 0..SHARDS {
            let mut s = self.shard(i);
            let keys: Vec<[u8; 32]> = s
                .map
                .iter()
                .filter(|(_, slot)| {
                    slot.variants.iter().any(|e| {
                        route.is_none_or(|r| e.route == r)
                            && path_prefix.is_none_or(|p| e.path.starts_with(p))
                    })
                })
                .map(|(k, _)| *k)
                .collect();
            for k in keys {
                n += s.map.get(&k).map_or(0, |slot| slot.variants.len());
                s.drop_key(&k);
            }
        }
        n
    }

    /// Answers and bytes kept now.
    pub fn size(&self) -> (usize, usize) {
        let mut entries = 0;
        let mut bytes = 0;
        for i in 0..SHARDS {
            let s = self.shard(i);
            entries += s
                .map
                .values()
                .map(|slot| slot.variants.len())
                .sum::<usize>();
            bytes += s.bytes;
        }
        (entries, bytes)
    }

    /// Each route's answers, bytes and counts, for the admin API.
    pub fn view(&self) -> Vec<RouteView> {
        let mut by: BTreeMap<String, RouteView> = BTreeMap::new();
        let now = Instant::now();
        for i in 0..SHARDS {
            let s = self.shard(i);
            for slot in s.map.values() {
                for e in &slot.variants {
                    let v = by.entry(e.route.clone()).or_insert_with(|| RouteView {
                        route: e.route.clone(),
                        ..RouteView::default()
                    });
                    v.entries += 1;
                    v.bytes += e.size();
                    if e.fresh_until <= now {
                        v.expired += 1;
                    }
                }
            }
            for (r, c) in &s.counts {
                by.entry(r.clone())
                    .or_insert_with(|| RouteView {
                        route: r.clone(),
                        ..RouteView::default()
                    })
                    .counts
                    .add(c);
            }
        }
        by.into_values().collect()
    }
}

/// One route's share of the cache.
#[derive(Debug, Default, Clone, Serialize)]
pub struct RouteView {
    pub route: String,
    pub entries: usize,
    /// Kept past their time, for `stale_if_error_secs`.
    pub expired: usize,
    pub bytes: usize,
    #[serde(flatten)]
    pub counts: Counts,
}

/// A request the cache may answer, or keep the answer to.
#[derive(Debug)]
pub struct Fill {
    key: [u8; 32],
    pub route: String,
    path: String,
    /// The request's headers, for the answer's `Vary`.
    req_headers: Vec<(String, String)>,
    rule: RouteCache,
    /// An expired answer to send if the upstream fails.
    pub stale: Option<Arc<Entry>>,
}

/// Who a request is, as the cache keys it.
pub struct Caller<'a> {
    /// The consumer the gateway signed in, and how.
    pub consumer: Option<&'a str>,
    pub auth: Option<&'a str>,
    /// Signed in by a check that named no one: an `ext` route whose
    /// auth service gave no consumer. The answer may still be the
    /// caller's own (the service may have added a header naming them),
    /// and nothing in the key says who they are, so the cache lets the
    /// request by unless the route's cache is `shared`.
    pub unnamed: bool,
}

/// A `GET` request on a route that caches: what to look up, or `None` when
/// the cache must let it by (it carries a cookie or credentials the
/// gateway didn't check).
pub fn fill(
    rule: &RouteCache,
    route: &str,
    host: &str,
    target: &str,
    caller: &Caller<'_>,
    req_headers: Vec<(String, String)>,
) -> Option<Fill> {
    if caller.unnamed && !rule.shared {
        return None;
    }
    let signed_in = caller.consumer.is_some();
    let keyed = |n: &str| rule.key_headers.iter().any(|k| k.eq_ignore_ascii_case(n));
    if !signed_in
        && ["authorization", "cookie"]
            .iter()
            .any(|n| header(&req_headers, n).is_some() && !keyed(n))
    {
        return None;
    }
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (target, None),
    };
    let mut h = Sha256::new();
    let mut part = |b: &[u8]| {
        h.update((b.len() as u64).to_be_bytes());
        h.update(b);
    };
    part(route.as_bytes());
    part(host.to_ascii_lowercase().as_bytes());
    part(path.as_bytes());
    part(if rule.ignore_query {
        b""
    } else {
        query.unwrap_or("").as_bytes()
    });
    match (rule.shared, caller.consumer) {
        (false, Some(c)) => {
            part(caller.auth.unwrap_or("").as_bytes());
            part(c.as_bytes());
        }
        _ => part(b"*"),
    }
    for k in &rule.key_headers {
        part(k.to_ascii_lowercase().as_bytes());
        match header(&req_headers, k) {
            Some(v) => part(v.as_bytes()),
            None => part(b"\0none"),
        }
    }
    Some(Fill {
        key: h.finalize().into(),
        route: route.to_string(),
        path: path.to_string(),
        req_headers,
        rule: rule.clone(),
        stale: None,
    })
}

/// The directives of a `Cache-Control` value, names lower-cased.
fn directives(v: &str) -> impl Iterator<Item = (String, Option<&str>)> {
    v.split(',').filter_map(|d| {
        let d = d.trim();
        if d.is_empty() {
            return None;
        }
        Some(match d.split_once('=') {
            Some((n, v)) => (
                n.trim().to_ascii_lowercase(),
                Some(v.trim().trim_matches('"')),
            ),
            None => (d.to_ascii_lowercase(), None),
        })
    })
}

/// How long an answer may be kept, or `None` when it must not be.
pub fn lifetime(rule: &RouteCache, status: u16, headers: &[(String, String)]) -> Option<u64> {
    if !rule.statuses.contains(&status) {
        return None;
    }
    fn all<'h>(
        headers: &'h [(String, String)],
        name: &'static str,
    ) -> impl Iterator<Item = &'h str> {
        headers
            .iter()
            .filter(move |(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    let all = |name: &'static str| all(headers, name);
    if all("set-cookie").next().is_some() {
        return None;
    }
    if all("vary")
        .flat_map(|v| v.split(','))
        .any(|t| t.trim() == "*")
    {
        return None;
    }
    if !rule.respect_cache_control {
        return Some(rule.ttl_secs);
    }
    let mut max_age = None;
    let mut s_maxage = None;
    for (n, v) in all("cache-control").flat_map(directives) {
        match n.as_str() {
            "no-store" | "private" | "no-cache" => return None,
            "max-age" => max_age = v.and_then(|v| v.parse::<u64>().ok()),
            "s-maxage" => s_maxage = v.and_then(|v| v.parse::<u64>().ok()),
            _ => {}
        }
    }
    let age = all("age")
        .next()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let ttl = match s_maxage.or(max_age) {
        Some(t) => t.saturating_sub(age),
        None => rule.ttl_secs,
    };
    (ttl > 0).then_some(ttl)
}

impl Fill {
    /// Starts keeping an upstream answer, when it may be kept.
    pub fn record(self, status: u16, headers: Vec<(String, String)>) -> Option<Recorder> {
        let ttl = lifetime(&self.rule, status, &headers)?;
        let age = if self.rule.respect_cache_control {
            headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case("age"))
                .and_then(|(_, v)| v.trim().parse::<u64>().ok())
                .unwrap_or(0)
        } else {
            0
        };
        let vary: Vec<String> = headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case("vary"))
            .flat_map(|(_, v)| v.split(','))
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty())
            .collect();
        // An answer the upstream compressed differs by what the client
        // accepts, whether or not the upstream said so.
        let mut vary = vary;
        let encoded = headers.iter().any(|(n, v)| {
            n.eq_ignore_ascii_case("content-encoding") && !v.trim().eq_ignore_ascii_case("identity")
        });
        if encoded && !vary.iter().any(|v| v == "accept-encoding") {
            vary.push("accept-encoding".into());
        }
        let headers = headers
            .into_iter()
            .filter(|(n, _)| {
                !matches!(
                    n.to_ascii_lowercase().as_str(),
                    "connection"
                        | "keep-alive"
                        | "proxy-connection"
                        | "transfer-encoding"
                        | "te"
                        | "trailer"
                        | "upgrade"
                        | "content-length"
                        | "x-request-id"
                        | "age"
                        | "x-cache"
                        | "ratelimit-limit"
                        | "ratelimit-remaining"
                        | "ratelimit-reset"
                        | "alt-svc"
                )
            })
            .collect();
        Some(Recorder {
            ttl,
            age,
            vary,
            status,
            headers,
            body: Vec::new(),
            too_large: false,
            fill: self,
        })
    }
}

/// Collects an upstream answer to keep.
#[derive(Debug)]
pub struct Recorder {
    fill: Fill,
    ttl: u64,
    age: u64,
    vary: Vec<String>,
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    too_large: bool,
}

impl Recorder {
    pub fn feed(&mut self, d: &[u8]) {
        if self.too_large {
            return;
        }
        if self.body.len() + d.len() > self.fill.rule.max_body_bytes {
            self.too_large = true;
            self.body = Vec::new();
        } else {
            self.body.extend_from_slice(d);
        }
    }

    /// The whole answer arrived: keep it.
    pub fn finish(self, store: &Store, max_bytes: usize) {
        if self.too_large {
            return;
        }
        let now = Instant::now();
        let fresh = Duration::from_secs(self.ttl);
        let vary = self
            .vary
            .into_iter()
            .map(|n| {
                let v = header(&self.fill.req_headers, &n).map(str::to_string);
                (n, v)
            })
            .collect();
        let e = Entry {
            status: self.status,
            headers: self.headers,
            body: self.body,
            vary,
            route: self.fill.route,
            path: self.fill.path,
            age_then: self.age,
            stored: now,
            stored_ms: crate::access_log::now_ms(),
            fresh_until: now + fresh,
            keep_until: now + fresh + Duration::from_secs(self.fill.rule.stale_if_error_secs),
            compressed: Default::default(),
        };
        store.insert(self.fill.key, e, max_bytes, false);
    }
}

/// A kept answer as it goes to the client: the route's response header
/// rules applied (CORS is added by the caller, for the request's origin),
/// and compressed when the route compresses and `accept` (the request's
/// `accept-encoding`) allows. `how` is the `x-cache` value.
pub fn answer(
    e: &Entry,
    how: &str,
    shape: Option<&crate::shaping::Shape>,
    accept: Option<&str>,
) -> (Vec<(String, String)>, Vec<u8>) {
    let mut headers = e.answer_headers(how, Instant::now());
    let Some(s) = shape else {
        return (headers, e.body.clone());
    };
    let pairs = || {
        headers
            .iter()
            .map(|(n, v)| (n.as_str(), v.as_str()))
            .collect::<Vec<_>>()
    };
    let mut action = crate::plugins::ResponseAction::default();
    if s.has_response_rules() {
        action = s.response(None, &pairs());
    }
    let enc = accept.and_then(|a| s.compression(Some(a), e.status, &pairs()));
    let body = match enc.and_then(|enc| e.compressed(enc).map(|b| (enc, b))) {
        Some((enc, b)) => {
            crate::shaping::compressed_headers(enc, &pairs(), &mut action);
            b.to_vec()
        }
        None => e.body.clone(),
    };
    headers.retain(|(n, _)| {
        !action
            .remove_headers
            .iter()
            .any(|r| r.eq_ignore_ascii_case(n))
            && !action
                .set_headers
                .iter()
                .any(|(r, _)| r.eq_ignore_ascii_case(n))
    });
    for (n, v) in action.set_headers {
        if !crate::fastcore::gateway_sets_response(&n) && !n.eq_ignore_ascii_case("content-length")
        {
            headers.push((n, v));
        }
    }
    (headers, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX: usize = DEFAULT_MAX_BYTES;

    fn h(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect()
    }

    fn anon() -> Caller<'static> {
        Caller {
            consumer: None,
            auth: None,
            unnamed: false,
        }
    }

    fn get(rule: &RouteCache, target: &str, req: &[(&str, &str)]) -> Fill {
        fill(rule, "r", "api.example.com", target, &anon(), h(req)).unwrap()
    }

    fn keep(s: &Store, f: Fill, status: u16, resp: &[(&str, &str)], body: &[u8]) {
        let mut r = f.record(status, h(resp)).expect("cacheable");
        r.feed(body);
        r.finish(s, MAX);
    }

    fn hit(s: &Store, f: &Fill) -> Option<Arc<Entry>> {
        match s.lookup(f, Instant::now()) {
            Lookup::Hit(e) => Some(e),
            Lookup::Miss(_) => None,
        }
    }

    #[test]
    fn answers_are_copied_to_the_sites_other_gateways() {
        let (a, b) = (Store::new(), Store::new());
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        a.share_through(tx);
        let rule = RouteCache::default();
        // Sharing off: nothing is told.
        keep(&a, get(&rule, "/x", &[]), 200, &[], b"one");
        assert!(rx.try_recv().is_err());
        a.set_sharing(true);
        keep(
            &a,
            get(&rule, "/y", &[]),
            200,
            &[("content-type", "text/plain")],
            b"two",
        );
        let Ok(Share::Keep { id, ttl_ms, bytes }) = rx.try_recv() else {
            panic!("no copy was told")
        };
        assert!(ttl_ms > 55_000 && ttl_ms <= 60_000, "{ttl_ms}");
        assert!(b.take_shared(&id, &bytes, MAX));
        let e = hit(&b, &get(&rule, "/y", &[])).expect("a hit on the other gateway");
        assert_eq!(e.body, b"two");
        assert!(
            e.headers
                .contains(&("content-type".into(), "text/plain".into()))
        );
        assert_eq!(b.view()[0].counts.from_fleet, 1);
        assert_eq!(b.view()[0].counts.stored, 0);
        // A copy is never told again from where it landed.
        b.share_through(tokio::sync::mpsc::channel(8).0);
        b.set_sharing(true);
        assert!(b.take_shared(&id, &bytes, MAX));

        // Garbage and bad ids are turned away.
        assert!(!b.take_shared(&id, b"xx", MAX));
        assert!(!b.take_shared("zz", &bytes, MAX));
    }

    #[test]
    fn purges_reach_the_fleet_and_turn_away_older_copies() {
        let (a, b) = (Store::new(), Store::new());
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        a.share_through(tx);
        a.set_sharing(true);
        let rule = RouteCache::default();
        keep(&a, get(&rule, "/y", &[]), 200, &[], b"old");
        let Ok(Share::Keep { id, bytes, .. }) = rx.try_recv() else {
            panic!()
        };
        assert_eq!(a.purge(Some("r"), None), 1);
        let Ok(Share::Purge {
            route,
            path_prefix,
            at_ms,
        }) = rx.try_recv()
        else {
            panic!("the purge was not told")
        };
        assert_eq!((route.as_deref(), path_prefix), (Some("r"), None));
        // The copy arrives after the purge: it is older, so not taken.
        b.purge_shared(Some("r"), None, at_ms);
        assert!(!b.take_shared(&id, &bytes, MAX));
        assert!(hit(&b, &get(&rule, "/y", &[])).is_none());
    }

    #[test]
    fn keeps_and_serves_an_answer() {
        let s = Store::new();
        let rule = RouteCache::default();
        let f = get(&rule, "/items?page=2", &[]);
        assert!(hit(&s, &f).is_none());
        keep(
            &s,
            f,
            200,
            &[
                ("content-type", "application/json"),
                ("content-length", "2"),
            ],
            b"[]",
        );
        let e = hit(&s, &get(&rule, "/items?page=2", &[])).expect("hit");
        assert_eq!(e.body, b"[]");
        let hs = e.answer_headers("HIT", Instant::now());
        assert!(hs.iter().any(|(n, v)| n == "x-cache" && v == "HIT"));
        assert!(hs.iter().any(|(n, _)| n == "age"));
        assert!(!hs.iter().any(|(n, _)| n == "content-length"));
        // Another query is another answer, unless the route ignores it.
        assert!(hit(&s, &get(&rule, "/items?page=3", &[])).is_none());
        let v = s.view();
        assert_eq!(v[0].counts.hits, 1);
        assert_eq!(v[0].counts.misses, 2);
        assert_eq!(v[0].counts.stored, 1);
    }

    #[test]
    fn keeps_each_compressed_copy_once() {
        use std::io::Read;
        let s = Store::new();
        let rule = RouteCache::default();
        let body = br#"{"items":[1,2,3,4,5,6,7,8,9,10,1,2,3,4,5,6,7,8,9,10]}"#.repeat(40);
        keep(
            &s,
            get(&rule, "/z", &[]),
            200,
            &[("content-type", "application/json")],
            &body,
        );
        let e = hit(&s, &get(&rule, "/z", &[])).expect("hit");
        let gz = e
            .compressed(crate::shaping::Encoding::Gzip)
            .unwrap()
            .to_vec();
        let mut plain = Vec::new();
        flate2::read::GzDecoder::new(&gz[..])
            .read_to_end(&mut plain)
            .unwrap();
        assert_eq!(plain, body);
        assert!(gz.len() < body.len());
        // The second ask gets the same bytes, kept, not made again.
        let again = e.compressed(crate::shaping::Encoding::Gzip).unwrap();
        assert_eq!(
            again.as_ptr(),
            e.compressed[1].get().unwrap().as_ref().unwrap().as_ptr()
        );
        let br = e.compressed(crate::shaping::Encoding::Br).unwrap();
        let mut plain = Vec::new();
        brotli::Decompressor::new(br, 4096)
            .read_to_end(&mut plain)
            .unwrap();
        assert_eq!(plain, body);
    }

    #[test]
    fn ignore_query_and_key_headers() {
        let s = Store::new();
        let rule = RouteCache {
            ignore_query: true,
            key_headers: vec!["Accept-Language".into()],
            ..RouteCache::default()
        };
        keep(
            &s,
            get(&rule, "/a?x=1", &[("accept-language", "en")]),
            200,
            &[],
            b"en",
        );
        assert!(hit(&s, &get(&rule, "/a?utm=2", &[("accept-language", "en")])).is_some());
        assert!(hit(&s, &get(&rule, "/a", &[("accept-language", "fr")])).is_none());
        assert!(hit(&s, &get(&rule, "/a", &[])).is_none());
    }

    #[test]
    fn follows_cache_control() {
        let rule = RouteCache::default();
        let l = |st: u16, hs: &[(&str, &str)]| lifetime(&rule, st, &h(hs));
        assert_eq!(l(200, &[]), Some(60));
        assert_eq!(
            l(200, &[("cache-control", "public, max-age=300")]),
            Some(300)
        );
        assert_eq!(
            l(200, &[("Cache-Control", "max-age=300, s-maxage=30")]),
            Some(30)
        );
        assert_eq!(
            l(200, &[("cache-control", "max-age=300"), ("age", "100")]),
            Some(200)
        );
        assert_eq!(l(200, &[("cache-control", "max-age=0")]), None);
        assert_eq!(l(200, &[("cache-control", "no-store")]), None);
        assert_eq!(l(200, &[("cache-control", "private, max-age=60")]), None);
        assert_eq!(l(200, &[("cache-control", "no-cache")]), None);
        assert_eq!(l(200, &[("set-cookie", "a=b")]), None);
        assert_eq!(l(200, &[("vary", "accept, *")]), None);
        assert_eq!(l(500, &[]), None);
        assert_eq!(l(201, &[]), None);
        let loose = RouteCache {
            respect_cache_control: false,
            ..RouteCache::default()
        };
        assert_eq!(
            lifetime(&loose, 200, &h(&[("cache-control", "no-store")])),
            Some(60)
        );
        assert_eq!(lifetime(&loose, 200, &h(&[("set-cookie", "a=b")])), None);
    }

    #[test]
    fn vary_keeps_one_answer_per_value() {
        let s = Store::new();
        let rule = RouteCache::default();
        let resp = [("vary", "Accept-Encoding")];
        keep(
            &s,
            get(&rule, "/v", &[("accept-encoding", "gzip")]),
            200,
            &resp,
            b"gz",
        );
        keep(&s, get(&rule, "/v", &[]), 200, &resp, b"plain");
        let gz = hit(&s, &get(&rule, "/v", &[("Accept-Encoding", "gzip")])).unwrap();
        assert_eq!(gz.body, b"gz");
        let plain = hit(&s, &get(&rule, "/v", &[])).unwrap();
        assert_eq!(plain.body, b"plain");
        assert!(hit(&s, &get(&rule, "/v", &[("accept-encoding", "br")])).is_none());
        assert_eq!(s.size().0, 2);
    }

    #[test]
    fn credentials_pass_by_and_consumers_are_apart() {
        let rule = RouteCache::default();
        let f = |req: &[(&str, &str)], caller: &Caller<'_>| {
            fill(&rule, "r", "h", "/me", caller, h(req))
        };
        assert!(f(&[("cookie", "s=1")], &anon()).is_none());
        assert!(f(&[("authorization", "Bearer x")], &anon()).is_none());
        let alice = Caller {
            consumer: Some("alice"),
            auth: Some("jwt:idp"),
            unnamed: false,
        };
        let bob = Caller {
            consumer: Some("bob"),
            auth: Some("jwt:idp"),
            unnamed: false,
        };
        let a = f(&[("authorization", "Bearer x")], &alice).unwrap();
        let b = f(&[("authorization", "Bearer y")], &bob).unwrap();
        assert_ne!(a.key, b.key);
        let shared = RouteCache {
            shared: true,
            ..RouteCache::default()
        };
        let a = fill(&shared, "r", "h", "/me", &alice, Vec::new()).unwrap();
        let b = fill(&shared, "r", "h", "/me", &bob, Vec::new()).unwrap();
        assert_eq!(a.key, b.key);
        // A route that keys on the cookie may keep answers for it.
        let by_cookie = RouteCache {
            key_headers: vec!["cookie".into()],
            ..RouteCache::default()
        };
        assert!(fill(&by_cookie, "r", "h", "/", &anon(), h(&[("cookie", "ab=1")])).is_some());
        // Signed in by an auth service that named no one: never kept,
        // whatever header carried the credential, unless shared.
        let unnamed = Caller {
            consumer: None,
            auth: None,
            unnamed: true,
        };
        assert!(f(&[("x-session", "s1")], &unnamed).is_none());
        assert!(f(&[], &unnamed).is_none());
        assert!(fill(&shared, "r", "h", "/me", &unnamed, Vec::new()).is_some());
        // An `oauth` route always names the consumer (an answer naming no
        // one is a 503), so its answers are kept per consumer, and apart
        // from a JWT subject or an API key of the same name.
        let oauth = |who| Caller {
            consumer: Some(who),
            auth: Some("oauth:kc"),
            unnamed: false,
        };
        let a = f(&[("authorization", "Bearer t1")], &oauth("alice")).unwrap();
        let a2 = f(&[("authorization", "Bearer t2")], &oauth("alice")).unwrap();
        let b = f(&[("authorization", "Bearer t3")], &oauth("bob")).unwrap();
        let jwt_alice = f(&[("authorization", "Bearer x")], &alice).unwrap();
        assert_eq!(a.key, a2.key);
        assert_ne!(a.key, b.key);
        assert_ne!(a.key, jwt_alice.key);
    }

    #[test]
    fn stale_answers_wait_for_an_error() {
        let s = Store::new();
        let rule = RouteCache {
            stale_if_error_secs: 60,
            ..RouteCache::default()
        };
        keep(
            &s,
            get(&rule, "/s", &[]),
            200,
            &[("cache-control", "max-age=1")],
            b"old",
        );
        let later = Instant::now() + Duration::from_secs(5);
        match s.lookup(&get(&rule, "/s", &[]), later) {
            Lookup::Miss(Some(e)) => assert_eq!(e.body, b"old"),
            other => panic!("{other:?}"),
        }
        // Past the stale window it's gone.
        let much_later = Instant::now() + Duration::from_secs(120);
        assert!(matches!(
            s.lookup(&get(&rule, "/s", &[]), much_later),
            Lookup::Miss(None)
        ));
        assert_eq!(s.size().0, 0);
    }

    #[test]
    fn large_answers_are_not_kept_and_old_ones_make_room() {
        let s = Store::new();
        let rule = RouteCache {
            max_body_bytes: 10,
            ..RouteCache::default()
        };
        let mut r = get(&rule, "/big", &[]).record(200, Vec::new()).unwrap();
        r.feed(b"0123456789abc");
        r.finish(&s, MAX);
        assert_eq!(s.size().0, 0);

        // A tiny cache keeps only the most recently used answers.
        let rule = RouteCache::default();
        let tiny = SHARDS * 4096;
        for i in 0..2000 {
            let mut r = get(&rule, &format!("/p{i}"), &[])
                .record(200, Vec::new())
                .unwrap();
            r.feed(&[b'x'; 500]);
            r.finish(&s, tiny);
        }
        let (n, bytes) = s.size();
        assert!(n > 0 && n < 200, "{n}");
        assert!(bytes <= tiny);
        assert!(hit(&s, &get(&rule, "/p1999", &[])).is_some());
        assert!(hit(&s, &get(&rule, "/p0", &[])).is_none());
    }

    #[test]
    fn purges_by_route_and_prefix() {
        let s = Store::new();
        let rule = RouteCache::default();
        for (route, path) in [
            ("a", "/users/1"),
            ("a", "/users/2"),
            ("a", "/orders/1"),
            ("b", "/x"),
        ] {
            let f = fill(&rule, route, "h", path, &anon(), Vec::new()).unwrap();
            keep(&s, f, 200, &[], b"1");
        }
        assert_eq!(s.purge(Some("a"), Some("/users/")), 2);
        assert_eq!(s.size().0, 2);
        assert_eq!(s.purge(Some("b"), None), 1);
        assert_eq!(s.purge(None, None), 1);
        assert_eq!(s.size(), (0, 0));
    }

    #[test]
    fn checks_settings() {
        assert!(check(&RouteCache::default()).is_ok());
        let bad = |c: RouteCache| check(&c).unwrap_err();
        assert!(
            bad(RouteCache {
                ttl_secs: 0,
                ..RouteCache::default()
            })
            .contains("ttl_secs")
        );
        assert!(
            bad(RouteCache {
                statuses: vec![],
                ..RouteCache::default()
            })
            .contains("statuses")
        );
        assert!(
            bad(RouteCache {
                statuses: vec![206],
                ..RouteCache::default()
            })
            .contains("206")
        );
        assert!(
            bad(RouteCache {
                key_headers: vec!["a b".into()],
                ..RouteCache::default()
            })
            .contains("header")
        );
        assert!(
            bad(RouteCache {
                stale_if_error_secs: 700_000,
                ..RouteCache::default()
            })
            .contains("stale")
        );
        assert!(
            check_global(&CacheConfig {
                max_bytes: 10,
                fleet: true
            })
            .is_err()
        );
    }
}
