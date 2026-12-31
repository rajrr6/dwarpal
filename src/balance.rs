// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Picks a target of an upstream for each request.
//!
//! Every upstream keeps a Pingora `LoadBalancer`, which owns the target list
//! and its health checks. Round robin, the default, is that balancer's own
//! weighted round robin. `least_connections` and `hash` pick from the same
//! targets and health, in this module:
//!
//! - `least_connections` sends a request to the target with the fewest
//!   requests in flight for its weight, so a slow target gets less.
//! - `hash` sends requests with the same key (client address, a header, a
//!   cookie, the path or the consumer) to the same target, on a consistent
//!   hash ring: adding or losing one target moves only that target's share.
//!
//! An upstream with a `circuit_breaker` also takes a target out for a while
//! after it fails requests in a row, without waiting for a health check.

use crate::config::{Balance, CircuitBreaker, UpstreamConfig};
use pingora::lb::discovery::Static;
use pingora::lb::selection::RoundRobin;
use pingora::lb::{Backend, Backends, LoadBalancer};
use std::collections::BTreeSet;
use std::future::Future;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

/// A health check for an upstream's targets.
pub type HealthCheck = Box<dyn pingora::lb::health_check::HealthCheck + Send + Sync>;

/// Most targets the round robin balancer looks at before it gives up.
const MAX_TRIES: usize = 256;

/// Ring points for the heaviest target; lighter ones get fewer, in
/// proportion. Enough to spread keys evenly over a few dozen targets.
const RING_POINTS: u64 = 160;

/// What a `hash` upstream keys requests on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HashOn {
    /// The client's address, read past trusted proxies.
    ClientIp,
    /// A request header, by lower-case name.
    Header(String),
    /// A cookie, by name.
    Cookie(String),
    /// The request path, without the query.
    Path,
    /// The authenticated consumer.
    Consumer,
}

impl HashOn {
    /// Reads `hash_on` from the config: `client_ip` (also when empty),
    /// `path`, `consumer`, `header:<name>` or `cookie:<name>`.
    pub fn parse(s: &str) -> Result<HashOn, String> {
        let token = |n: &str| {
            !n.is_empty()
                && n.len() <= 128
                && n.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        };
        match s {
            "" | "client_ip" => Ok(HashOn::ClientIp),
            "path" => Ok(HashOn::Path),
            "consumer" => Ok(HashOn::Consumer),
            _ => match s.split_once(':') {
                Some(("header", n)) if token(n) => Ok(HashOn::Header(n.to_ascii_lowercase())),
                Some(("cookie", n)) if token(n) => Ok(HashOn::Cookie(n.to_string())),
                _ => Err(format!(
                    "hash_on '{s}' must be client_ip, path, consumer, header:<name> or cookie:<name>"
                )),
            },
        }
    }
}

/// Whether a request goes to a route's canary. `header` is the value of
/// the canary's header, when it has one and the request sent it; `key` is
/// the `sticky_on` key, empty to split requests one by one. A canary with
/// no healthy target is skipped by the caller.
pub fn to_canary(c: &crate::config::Canary, header: Option<&[u8]>, key: &[u8]) -> bool {
    static SPLIT: AtomicU64 = AtomicU64::new(0);
    match header
        .map(|v| v.trim_ascii().to_ascii_lowercase())
        .as_deref()
    {
        Some(b"1" | b"true" | b"yes" | b"always") => return true,
        Some(b"0" | b"false" | b"no" | b"never") => return false,
        _ => {}
    }
    share(c.percent, key, &SPLIT)
}

/// Whether a request is copied to a route's mirror.
pub fn to_mirror(m: &crate::config::Mirror) -> bool {
    static SPLIT: AtomicU64 = AtomicU64::new(0);
    share(m.percent, b"", &SPLIT)
}

/// `percent` of requests: by the key's hash when there is one, else
/// every request in turn, so 10 is exactly 10 of each 100.
fn share(percent: u8, key: &[u8], turn: &AtomicU64) -> bool {
    if percent == 0 {
        return false;
    }
    if percent >= 100 {
        return true;
    }
    let roll = if key.is_empty() {
        // Spread the chosen turns out: 10% is every tenth, not the first
        // ten of each hundred.
        (turn.fetch_add(1, Relaxed) * 37) % 100
    } else {
        fnv1a(key) % 100
    };
    roll < u64::from(percent)
}

/// The value of cookie `name` in a `cookie` header, if it is there.
pub fn cookie<'a>(header: &'a [u8], name: &str) -> Option<&'a [u8]> {
    header.split(|&b| b == b';').find_map(|pair| {
        let pair = pair.trim_ascii();
        let eq = pair.iter().position(|&b| b == b'=')?;
        (&pair[..eq] == name.as_bytes()).then(|| &pair[eq + 1..])
    })
}

struct Target {
    backend: Backend,
    addr: SocketAddr,
    weight: u32,
    state: Arc<TargetState>,
}

/// Live counts for one target.
#[derive(Debug, Default)]
pub struct TargetState {
    in_flight: AtomicU32,
    /// Failed requests in a row, for the circuit breaker.
    fails: AtomicU32,
    /// Until when, on `now_ms`'s clock, the circuit is open; 0 when closed.
    open_until: AtomicU64,
    /// Times the circuit opened with no success between: the next opening
    /// lasts longer, and one failure is enough for it.
    trips: AtomicU32,
}

/// Milliseconds since the first call, plus one, so 0 never means now.
fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// One request in flight to a target, for `least_connections`. Dropping it
/// ends the count.
#[derive(Debug)]
pub struct InFlight(Arc<TargetState>);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Relaxed);
    }
}

/// Looks up an upstream's targets: each address once, with its weight, in
/// the order given, then those its `discovery` finds. Name lookups block, so call this off the async threads.
pub fn resolve(u: &UpstreamConfig) -> std::io::Result<Vec<(SocketAddr, u32)>> {
    let mut seen = BTreeSet::new();
    let mut targets = Vec::new();
    for (i, t) in u.targets.iter().enumerate() {
        let weight = u.weights.get(i).copied().map_or(1, u32::from).max(1);
        let addrs = t.to_socket_addrs().map_err(|e| {
            std::io::Error::new(
                e.kind(),
                format!("cannot resolve upstream '{}' target '{t}': {e}", u.name),
            )
        })?;
        for addr in addrs {
            // A name that resolves to an address already listed adds
            // nothing: the first weight given for it stands.
            if seen.insert(addr) {
                targets.push((addr, weight));
            }
        }
    }
    if let Some(d) = &u.discovery {
        for (addr, weight) in crate::discovery::lookup(&u.name, d) {
            if seen.insert(addr) {
                targets.push((addr, weight));
            }
        }
    }
    if targets.len() > usize::from(u16::MAX) {
        return Err(std::io::Error::other(format!(
            "upstream '{}' resolves to too many targets",
            u.name
        )));
    }
    Ok(targets)
}

/// Whether any of an upstream's targets is a host name rather than an IP
/// address, so that looking it up again could give another answer.
pub fn has_names(u: &UpstreamConfig) -> bool {
    u.discovery.is_some()
        || u.targets.iter().any(|t| {
            let host = t.rsplit_once(':').map_or(t.as_str(), |(h, _)| h);
            host.trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<std::net::IpAddr>()
                .is_err()
        })
}

/// An upstream's targets and how one is picked.
pub struct Balancer {
    lb: LoadBalancer<RoundRobin>,
    balance: Balance,
    hash_on: HashOn,
    targets: Box<[Target]>,
    /// For `hash`: points on the ring, sorted, each naming a target.
    ring: Box<[(u64, u16)]>,
    /// Where the next least-connections scan starts, so ties spread out.
    next: AtomicUsize,
    breaker: Option<CircuitBreaker>,
    /// Most targets the breaker may have open at once.
    max_open: usize,
    name: String,
}

impl Balancer {
    /// Resolves an upstream's targets and builds its balancer, with the
    /// health check given. Name lookups block, so call this off the async
    /// threads.
    pub fn new(u: &UpstreamConfig, check: Option<HealthCheck>) -> std::io::Result<Balancer> {
        let targets = resolve(u)?;
        let backends: BTreeSet<Backend> = targets
            .iter()
            .map(|&(addr, weight)| Backend {
                addr: pingora::protocols::l4::socket::SocketAddr::Inet(addr),
                weight: weight as usize,
                ext: Default::default(),
            })
            .collect();
        let mut lb =
            LoadBalancer::<RoundRobin>::from_backends(Backends::new(Static::new(backends)));
        if let Some(c) = check {
            lb.set_health_check(c);
        }
        // Static discovery answers at once; this fills in the selector.
        {
            let mut update = std::pin::pin!(lb.update());
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            let _ = update.as_mut().poll(&mut cx);
        }
        let targets: Box<[Target]> = targets
            .into_iter()
            .map(|(addr, weight)| Target {
                backend: Backend {
                    addr: pingora::protocols::l4::socket::SocketAddr::Inet(addr),
                    weight: weight as usize,
                    ext: Default::default(),
                },
                addr,
                weight,
                state: Arc::default(),
            })
            .collect();
        let hash_on = HashOn::parse(&u.hash_on).map_err(std::io::Error::other)?;
        let ring = if u.balance == Balance::Hash {
            build_ring(&targets)
        } else {
            Box::default()
        };
        Ok(Balancer {
            lb,
            balance: u.balance,
            hash_on,
            max_open: u.circuit_breaker.as_ref().map_or(0, |cb| {
                targets.len() * usize::from(cb.max_open_percent) / 100
            }),
            ring,
            targets,
            next: AtomicUsize::new(0),
            breaker: u.circuit_breaker.clone(),
            name: u.name.clone(),
        })
    }

    /// The resolved targets and their weights, in order.
    pub fn addrs(&self) -> Vec<(SocketAddr, u32)> {
        self.targets.iter().map(|t| (t.addr, t.weight)).collect()
    }

    /// The Pingora balancer: the targets and their health checks.
    pub fn lb(&self) -> &LoadBalancer<RoundRobin> {
        &self.lb
    }

    /// The targets and their health.
    pub fn backends(&self) -> &Backends {
        self.lb.backends()
    }

    /// What a `hash` upstream keys on; `None` for other upstreams, which
    /// need no key.
    pub fn hash_on(&self) -> Option<&HashOn> {
        (self.balance == Balance::Hash).then_some(&self.hash_on)
    }

    /// A healthy target for a request. `key` is only read by `hash`
    /// upstreams; an empty key falls back to round robin.
    pub fn pick(&self, key: &[u8]) -> Option<SocketAddr> {
        self.pick_except(key, &[])
    }

    /// A healthy target that is not in `tried`. Targets whose circuit is
    /// open are passed over, unless no other is left.
    pub fn pick_except(&self, key: &[u8], tried: &[SocketAddr]) -> Option<SocketAddr> {
        if self.breaker.is_some() {
            let now = now_ms();
            let closed = |a: SocketAddr| !self.is_open(a, now);
            if let Some(a) = self.pick_where(key, tried, closed) {
                return Some(a);
            }
        }
        self.pick_where(key, tried, |_| true)
    }

    fn pick_where(
        &self,
        key: &[u8],
        tried: &[SocketAddr],
        also: impl Fn(SocketAddr) -> bool,
    ) -> Option<SocketAddr> {
        let ok = |t: &Target| {
            !tried.contains(&t.addr) && self.lb.backends().ready(&t.backend) && also(t.addr)
        };
        match self.balance {
            Balance::LeastConnections => self.least_connections(ok),
            Balance::Hash if !key.is_empty() => self.on_ring(key, ok),
            _ => self.round_robin(tried, also),
        }
    }

    fn is_open(&self, addr: SocketAddr, now: u64) -> bool {
        self.targets
            .iter()
            .find(|t| t.addr == addr)
            .is_some_and(|t| t.state.open_until.load(Relaxed) > now)
    }

    /// Whether an answer with this status counts against the target.
    pub fn failed_status(&self, status: u16) -> bool {
        self.breaker
            .as_ref()
            .is_some_and(|cb| cb.failure_statuses.contains(&status))
    }

    /// Records how a request to `addr` went, for the circuit breaker: a
    /// failure is a connection error, a timeout or a `failure_statuses`
    /// answer. Does nothing without a breaker.
    pub fn record(&self, addr: SocketAddr, ok: bool) {
        let Some(cb) = &self.breaker else {
            return;
        };
        let Some(t) = self.targets.iter().find(|t| t.addr == addr) else {
            return;
        };
        let s = &t.state;
        let now = now_ms();
        // Requests that were already in flight when it opened don't count.
        if s.open_until.load(Relaxed) > now {
            return;
        }
        if ok {
            if s.fails.load(Relaxed) != 0 {
                s.fails.store(0, Relaxed);
            }
            if s.trips.load(Relaxed) != 0 {
                s.trips.store(0, Relaxed);
            }
            return;
        }
        let trips = s.trips.load(Relaxed);
        let need = if trips > 0 { 1 } else { cb.failures };
        if s.fails.fetch_add(1, Relaxed) + 1 < need {
            return;
        }
        let open = self
            .targets
            .iter()
            .filter(|t| t.state.open_until.load(Relaxed) > now)
            .count();
        if open >= self.max_open {
            return;
        }
        let secs = cb.open_secs * u64::from(trips + 1).min(10);
        s.open_until.store(now + secs * 1000, Relaxed);
        s.trips.store(trips + 1, Relaxed);
        s.fails.store(0, Relaxed);
        log_circuit_open(&self.name, addr, secs);
    }

    /// Targets whose circuit is open now.
    pub fn open_targets(&self) -> Vec<SocketAddr> {
        if self.breaker.is_none() {
            return Vec::new();
        }
        let now = now_ms();
        self.targets
            .iter()
            .filter(|t| t.state.open_until.load(Relaxed) > now)
            .map(|t| t.addr)
            .collect()
    }

    /// Whether any target is healthy now.
    pub fn any_healthy(&self) -> bool {
        self.targets
            .iter()
            .any(|t| self.lb.backends().ready(&t.backend))
    }

    /// Counts a request to `addr` as in flight until the result is
    /// dropped, for `least_connections` upstreams; `None` for others.
    pub fn start(&self, addr: SocketAddr) -> Option<InFlight> {
        if self.balance != Balance::LeastConnections {
            return None;
        }
        let t = self.targets.iter().find(|t| t.addr == addr)?;
        t.state.in_flight.fetch_add(1, Relaxed);
        Some(InFlight(Arc::clone(&t.state)))
    }

    /// Requests in flight to each target, for `least_connections`.
    pub fn in_flight(&self) -> Vec<(SocketAddr, u32)> {
        self.targets
            .iter()
            .map(|t| (t.addr, t.state.in_flight.load(Relaxed)))
            .collect()
    }

    fn round_robin(
        &self,
        tried: &[SocketAddr],
        also: impl Fn(SocketAddr) -> bool,
    ) -> Option<SocketAddr> {
        let inet = |b: &Backend| b.addr.as_inet().copied();
        let b = if tried.is_empty() && self.breaker.is_none() {
            self.lb.select(b"", MAX_TRIES)
        } else {
            self.lb.select_with(b"", MAX_TRIES, |b, healthy| {
                healthy && inet(b).is_some_and(|a| !tried.contains(&a) && also(a))
            })
        };
        b.and_then(|b| inet(&b))
    }

    fn least_connections(&self, ok: impl Fn(&Target) -> bool) -> Option<SocketAddr> {
        let n = self.targets.len();
        if n == 0 {
            return None;
        }
        let start = self.next.fetch_add(1, Relaxed) % n;
        let mut best: Option<(&Target, u64)> = None;
        for i in 0..n {
            let t = &self.targets[(start + i) % n];
            if !ok(t) {
                continue;
            }
            let busy = u64::from(t.state.in_flight.load(Relaxed));
            // Fewest in flight for the weight: busy / weight, compared by
            // cross multiplying so no division is needed.
            let better = best.is_none_or(|(b, b_busy)| {
                busy * u64::from(b.weight) < b_busy * u64::from(t.weight)
            });
            if better {
                best = Some((t, busy));
            }
        }
        best.map(|(t, _)| t.addr)
    }

    fn on_ring(&self, key: &[u8], ok: impl Fn(&Target) -> bool) -> Option<SocketAddr> {
        if self.ring.is_empty() {
            return None;
        }
        let h = fnv1a(key);
        let at = self.ring.partition_point(|&(p, _)| p < h);
        // The first point at or after the key's hash, and on round the ring
        // past targets that are down or already tried.
        let mut last = usize::MAX;
        for step in 0..self.ring.len() {
            let (_, i) = self.ring[(at + step) % self.ring.len()];
            let i = usize::from(i);
            if i == last {
                continue;
            }
            last = i;
            if ok(&self.targets[i]) {
                return Some(self.targets[i].addr);
            }
        }
        None
    }
}

/// One JSON line on stdout when a target's circuit opens, like the health
/// checker's.
fn log_circuit_open(upstream: &str, target: SocketAddr, secs: u64) {
    use std::io::Write;
    let line = serde_json::json!({
        "ts": crate::access_log::now_rfc3339(),
        "kind": "circuit_open",
        "upstream": upstream,
        "target": target.to_string(),
        "open_secs": secs,
    });
    let _ = writeln!(std::io::stdout().lock(), "{line}");
}

fn build_ring(targets: &[Target]) -> Box<[(u64, u16)]> {
    let heaviest = targets.iter().map(|t| t.weight).max().unwrap_or(1);
    let mut ring = Vec::new();
    for (i, t) in targets.iter().enumerate() {
        let points = (RING_POINTS * u64::from(t.weight)).div_ceil(u64::from(heaviest));
        for p in 0..points {
            let name = format!("{}-{p}", t.addr);
            ring.push((fnv1a(name.as_bytes()), i as u16));
        }
    }
    ring.sort_unstable();
    ring.into_boxed_slice()
}

/// 64-bit FNV-1a: fast, and the same on every gateway, so a fleet sends a
/// key to the same target.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    // FNV mixes the last bytes weakly; a final avalanche spreads them.
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn upstream(extra: &str) -> UpstreamConfig {
        let toml = format!(
            "name = \"u\"\ntargets = [\"127.0.0.1:9001\", \"127.0.0.1:9002\", \"127.0.0.1:9003\"]\n\
             health_check_interval_secs = 0\n{extra}"
        );
        toml::from_str(&toml).unwrap()
    }

    fn counts(b: &Balancer, keys: impl Iterator<Item = String>) -> HashMap<u16, usize> {
        let mut m = HashMap::new();
        for k in keys {
            *m.entry(b.pick(k.as_bytes()).unwrap().port()).or_default() += 1;
        }
        m
    }

    #[test]
    fn round_robin_follows_weights() {
        let b = Balancer::new(&upstream("weights = [3, 1, 1]"), None).unwrap();
        let m = counts(&b, (0..500).map(|_| String::new()));
        assert_eq!(m[&9001], 300);
        assert_eq!(m[&9002], 100);
        assert_eq!(m[&9003], 100);
    }

    #[test]
    fn retries_skip_tried_targets() {
        for balance in ["round_robin", "least_connections", "hash"] {
            let b = Balancer::new(&upstream(&format!("balance = \"{balance}\"")), None).unwrap();
            let first = b.pick(b"k").unwrap();
            let second = b.pick_except(b"k", &[first]).unwrap();
            let third = b.pick_except(b"k", &[first, second]).unwrap();
            assert!(
                first != second && second != third && first != third,
                "{balance}"
            );
            assert_eq!(b.pick_except(b"k", &[first, second, third]), None);
        }
    }

    #[test]
    fn least_connections_avoids_busy_targets() {
        let b = Balancer::new(&upstream("balance = \"least_connections\""), None).unwrap();
        let a = b.pick(b"").unwrap();
        let _held = b.start(a).unwrap();
        let _held2 = b.start(a).unwrap();
        for _ in 0..20 {
            assert_ne!(b.pick(b"").unwrap(), a);
        }
        drop((_held, _held2));
        assert!(b.in_flight().iter().all(|&(_, n)| n == 0));
    }

    #[test]
    fn least_connections_spreads_ties_and_follows_weights() {
        let b = Balancer::new(
            &upstream("balance = \"least_connections\"\nweights = [2, 1, 1]"),
            None,
        )
        .unwrap();
        let mut held = Vec::new();
        for _ in 0..8 {
            let a = b.pick(b"").unwrap();
            held.push(b.start(a).unwrap());
        }
        let per: HashMap<u16, u32> = b.in_flight().iter().map(|(a, n)| (a.port(), *n)).collect();
        assert_eq!(per[&9001], 4);
        assert_eq!(per[&9002], 2);
        assert_eq!(per[&9003], 2);
    }

    #[test]
    fn round_robin_counts_nothing() {
        let b = Balancer::new(&upstream(""), None).unwrap();
        assert!(b.start(b.pick(b"").unwrap()).is_none());
        assert!(b.hash_on().is_none());
    }

    #[test]
    fn hash_is_sticky_and_spread() {
        let b = Balancer::new(
            &upstream("balance = \"hash\"\nhash_on = \"header:x-user\""),
            None,
        )
        .unwrap();
        assert_eq!(b.hash_on(), Some(&HashOn::Header("x-user".into())));
        for k in ["alice", "bob", "carol"] {
            let t = b.pick(k.as_bytes());
            assert!((0..10).all(|_| b.pick(k.as_bytes()) == t));
        }
        let m = counts(&b, (0..3000).map(|i| format!("user-{i}")));
        for port in [9001, 9002, 9003] {
            assert!((700..1300).contains(&m[&port]), "{m:?}");
        }
    }

    #[test]
    fn hash_moves_few_keys_when_a_target_goes() {
        let three = Balancer::new(&upstream("balance = \"hash\""), None).unwrap();
        let mut two = upstream("balance = \"hash\"");
        two.targets.pop();
        let two = Balancer::new(&two, None).unwrap();
        let mut moved = 0;
        for i in 0..2000 {
            let k = format!("10.0.{}.{}", i / 256, i % 256);
            let before = three.pick(k.as_bytes()).unwrap();
            let after = two.pick(k.as_bytes()).unwrap();
            if before.port() != 9003 && before != after {
                moved += 1;
            }
        }
        assert_eq!(
            moved, 0,
            "keys of the targets that stayed keep their target"
        );
    }

    #[test]
    fn breaker_opens_after_failures_and_comes_back() {
        let b = Balancer::new(
            &upstream("circuit_breaker = { failures = 3, open_secs = 1, max_open_percent = 70 }"),
            None,
        )
        .unwrap();
        let bad: SocketAddr = "127.0.0.1:9001".parse().unwrap();
        assert!(b.failed_status(503) && !b.failed_status(500));
        b.record(bad, false);
        b.record(bad, false);
        b.record(bad, true);
        b.record(bad, false);
        b.record(bad, false);
        assert!(
            b.open_targets().is_empty(),
            "a success starts the count again"
        );
        b.record(bad, false);
        assert_eq!(b.open_targets(), vec![bad]);
        for key in [&b""[..], b"k"] {
            for _ in 0..30 {
                assert_ne!(b.pick(key), Some(bad));
            }
        }
        // A second target may open too (2 of 3 is under 70%), but not the
        // third.
        let other: SocketAddr = "127.0.0.1:9002".parse().unwrap();
        let last: SocketAddr = "127.0.0.1:9003".parse().unwrap();
        for _ in 0..3 {
            b.record(other, false);
            b.record(last, false);
        }
        assert_eq!(b.open_targets(), vec![bad, other]);
        assert_eq!(b.pick(b""), Some(last));
        // With every closed target tried, an open one is better than none.
        assert!(b.pick_except(b"", &[last]).is_some());

        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert!(b.open_targets().is_empty());
        // Back, but on probation: one failure opens it again, for longer.
        b.record(bad, false);
        assert_eq!(b.open_targets(), vec![bad]);
        let s = &b.targets[0].state;
        assert!(s.open_until.load(Relaxed) > now_ms() + 1500);
    }

    #[test]
    fn breaker_never_opens_the_only_target() {
        let mut u = upstream("circuit_breaker = { failures = 1 }");
        u.targets.truncate(1);
        let b = Balancer::new(&u, None).unwrap();
        let a = b.pick(b"").unwrap();
        b.record(a, false);
        assert!(b.open_targets().is_empty());
        assert_eq!(b.pick(b""), Some(a));
    }

    #[test]
    fn canary_shares_follow_percent_header_and_key() {
        let c = |percent, header: &str, sticky: &str| crate::config::Canary {
            upstream: "v2".into(),
            percent,
            header: header.into(),
            sticky_on: sticky.into(),
        };
        let ten = c(10, "", "");
        let n = (0..1000).filter(|_| to_canary(&ten, None, b"")).count();
        assert_eq!(n, 100);
        // Spread out, not ten in a row.
        let first: Vec<bool> = (0..10).map(|_| to_canary(&ten, None, b"")).collect();
        assert_eq!(first.iter().filter(|x| **x).count(), 1, "{first:?}");
        assert!(!(0..50).any(|_| to_canary(&c(0, "", ""), None, b"")));
        assert!((0..50).all(|_| to_canary(&c(100, "", ""), None, b"")));
        assert!(to_canary(&c(0, "x-canary", ""), Some(b"always"), b""));
        assert!(to_canary(&c(0, "x-canary", ""), Some(b" True "), b""));
        assert!(!to_canary(&c(100, "x-canary", ""), Some(b"never"), b""));
        assert!(to_canary(&c(100, "x-canary", ""), Some(b"maybe"), b""));
        let half = c(50, "", "client_ip");
        let mut both = std::collections::HashSet::new();
        for i in 0..100 {
            let k = format!("10.0.0.{i}");
            let side = to_canary(&half, None, k.as_bytes());
            assert!((0..5).all(|_| to_canary(&half, None, k.as_bytes()) == side));
            both.insert(side);
        }
        assert_eq!(both.len(), 2);
        let m = crate::config::Mirror {
            upstream: "shadow".into(),
            percent: 25,
        };
        assert_eq!((0..400).filter(|_| to_mirror(&m)).count(), 100);
    }

    #[test]
    fn names_are_told_from_addresses() {
        let with = |t: &str| {
            let mut u = upstream("");
            u.targets = vec![t.to_string()];
            has_names(&u)
        };
        assert!(!with("127.0.0.1:80"));
        assert!(!with("[::1]:80"));
        assert!(with("api.internal:80"));
        assert!(with("localhost:80"));
    }

    #[test]
    fn hash_on_parses() {
        assert_eq!(HashOn::parse(""), Ok(HashOn::ClientIp));
        assert_eq!(HashOn::parse("path"), Ok(HashOn::Path));
        assert_eq!(HashOn::parse("consumer"), Ok(HashOn::Consumer));
        assert_eq!(
            HashOn::parse("header:X-User"),
            Ok(HashOn::Header("x-user".into()))
        );
        assert_eq!(
            HashOn::parse("cookie:sid"),
            Ok(HashOn::Cookie("sid".into()))
        );
        for bad in ["header:", "cookie:a b", "ip", "header:a:b"] {
            assert!(HashOn::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn cookies_are_found_by_name() {
        let h = b"a=1; sid=xyz; other=2";
        assert_eq!(cookie(h, "sid"), Some(&b"xyz"[..]));
        assert_eq!(cookie(h, "a"), Some(&b"1"[..]));
        assert_eq!(cookie(h, "id"), None);
    }
}
