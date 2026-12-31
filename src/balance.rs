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

use crate::config::{Balance, UpstreamConfig};
use pingora::lb::discovery::Static;
use pingora::lb::selection::RoundRobin;
use pingora::lb::{Backend, Backends, LoadBalancer};
use std::collections::BTreeSet;
use std::future::Future;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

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
}

impl Balancer {
    /// Resolves an upstream's targets and builds its balancer, with the
    /// health check given. Name lookups block, so call this off the async
    /// threads.
    pub fn new(u: &UpstreamConfig, check: Option<HealthCheck>) -> std::io::Result<Balancer> {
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
        if targets.len() > usize::from(u16::MAX) {
            return Err(std::io::Error::other(format!(
                "upstream '{}' resolves to too many targets",
                u.name
            )));
        }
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
            targets,
            ring,
            next: AtomicUsize::new(0),
        })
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

    /// A healthy target that is not in `tried`.
    pub fn pick_except(&self, key: &[u8], tried: &[SocketAddr]) -> Option<SocketAddr> {
        let ok = |t: &Target| !tried.contains(&t.addr) && self.lb.backends().ready(&t.backend);
        match self.balance {
            Balance::LeastConnections => self.least_connections(ok),
            Balance::Hash if !key.is_empty() => self.on_ring(key, ok),
            _ => self.round_robin(tried),
        }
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

    fn round_robin(&self, tried: &[SocketAddr]) -> Option<SocketAddr> {
        let inet = |b: &Backend| b.addr.as_inet().copied();
        let b = if tried.is_empty() {
            self.lb.select(b"", MAX_TRIES)
        } else {
            self.lb.select_with(b"", MAX_TRIES, |b, healthy| {
                healthy && inet(b).is_some_and(|a| !tried.contains(&a))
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
