// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Client address lists for a route (`allow_ips`, `deny_ips`): single
//! addresses or CIDR blocks, IPv4 and IPv6.
//!
//! A client in `deny_ips` is refused. When `allow_ips` is not empty, a
//! client must be in it too. The address checked is the connection's peer:
//! behind a load balancer that is the balancer, not the end client. An
//! IPv4 address mapped into IPv6 (`::ffff:10.0.0.1`) counts as the IPv4
//! address.

use std::net::IpAddr;

/// One address or block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    net: IpAddr,
    prefix: u8,
}

impl Block {
    /// Parses `10.0.0.0/8`, `192.168.1.7`, `2001:db8::/32` or `::1`. The
    /// address must be the block's first: `10.0.0.1/8` is refused, as it
    /// is most likely a typo.
    pub fn parse(s: &str) -> Result<Block, String> {
        let (addr, prefix) = match s.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (s, None),
        };
        let net: IpAddr = addr
            .trim()
            .parse()
            .map_err(|_| format!("'{s}' is not an IP address or CIDR block"))?;
        let net = net.to_canonical();
        let max = if net.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            None => max,
            Some(p) => p
                .trim()
                .parse::<u8>()
                .ok()
                .filter(|p| *p <= max)
                .ok_or_else(|| format!("'{s}' has a prefix length outside 0 to {max}"))?,
        };
        let block = Block { net, prefix };
        if block.masked(net) != net {
            return Err(format!(
                "'{s}' has bits set past its prefix; write the block's first address"
            ));
        }
        Ok(block)
    }

    fn masked(&self, ip: IpAddr) -> IpAddr {
        match ip {
            IpAddr::V4(a) => {
                let bits = u32::from(a);
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                IpAddr::V4((bits & mask).into())
            }
            IpAddr::V6(a) => {
                let bits = u128::from(a);
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                IpAddr::V6((bits & mask).into())
            }
        }
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = ip.to_canonical();
        ip.is_ipv4() == self.net.is_ipv4() && self.masked(ip) == self.net
    }
}

/// A route's allow and deny lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IpRules {
    allow: Vec<Block>,
    deny: Vec<Block>,
}

impl IpRules {
    /// `None` when both lists are empty, so routes without lists cost
    /// nothing.
    pub fn new(allow: &[String], deny: &[String]) -> Result<Option<IpRules>, String> {
        if allow.is_empty() && deny.is_empty() {
            return Ok(None);
        }
        let parse = |v: &[String]| v.iter().map(|s| Block::parse(s)).collect::<Result<_, _>>();
        Ok(Some(IpRules {
            allow: parse(allow)?,
            deny: parse(deny)?,
        }))
    }

    /// Whether a client at `ip` may use the route. A client whose address
    /// can't be read is refused.
    pub fn admits(&self, ip: Option<IpAddr>) -> bool {
        let Some(ip) = ip else {
            return false;
        };
        if self.deny.iter().any(|b| b.contains(ip)) {
            return false;
        }
        self.allow.is_empty() || self.allow.iter().any(|b| b.contains(ip))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> Option<IpAddr> {
        Some(s.parse().unwrap())
    }

    fn rules(allow: &[&str], deny: &[&str]) -> IpRules {
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        IpRules::new(&v(allow), &v(deny)).unwrap().unwrap()
    }

    #[test]
    fn blocks_match_their_addresses_only() {
        let b = Block::parse("10.0.0.0/8").unwrap();
        assert!(b.contains("10.255.1.2".parse().unwrap()));
        assert!(!b.contains("11.0.0.1".parse().unwrap()));
        assert!(b.contains("::ffff:10.1.2.3".parse().unwrap()));
        let one = Block::parse("192.168.1.7").unwrap();
        assert!(one.contains("192.168.1.7".parse().unwrap()));
        assert!(!one.contains("192.168.1.8".parse().unwrap()));
        let v6 = Block::parse("2001:db8::/32").unwrap();
        assert!(v6.contains("2001:db8:1::5".parse().unwrap()));
        assert!(!v6.contains("2001:db9::1".parse().unwrap()));
        assert!(!v6.contains("10.0.0.1".parse().unwrap()));
        let all = Block::parse("0.0.0.0/0").unwrap();
        assert!(all.contains("8.8.8.8".parse().unwrap()));
        assert!(!all.contains("::1".parse().unwrap()));
    }

    #[test]
    fn bad_blocks_are_refused() {
        for s in [
            "10.0.0.1/8",
            "10.0.0.0/33",
            "::/129",
            "nope",
            "10.0.0.0/x",
            "",
        ] {
            assert!(Block::parse(s).is_err(), "{s}");
        }
    }

    #[test]
    fn deny_wins_and_allow_narrows() {
        let r = rules(&["10.0.0.0/8"], &["10.0.0.5"]);
        assert!(r.admits(ip("10.0.0.4")));
        assert!(!r.admits(ip("10.0.0.5")));
        assert!(!r.admits(ip("192.168.0.1")));
        let deny_only = rules(&[], &["203.0.113.0/24"]);
        assert!(deny_only.admits(ip("198.51.100.1")));
        assert!(!deny_only.admits(ip("203.0.113.9")));
        assert!(!deny_only.admits(None));
        assert!(IpRules::new(&[], &[]).unwrap().is_none());
    }
}
