// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Client address lists for a route (`allow_ips`, `deny_ips`): single
//! addresses or CIDR blocks, IPv4 and IPv6.
//!
//! A client in `deny_ips` is refused. When `allow_ips` is not empty, a
//! client must be in it too. The address checked is the connection's peer,
//! or, when that peer is in `server.trusted_proxies`, the client it names in
//! `X-Forwarded-For` (see [`client_ip`]). An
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

/// The client's address as the gateway should see it. `peer` is the
/// connection's other end. When it is one of `trusted` (a load balancer or
/// proxy the operator named in `server.trusted_proxies`), the address comes
/// from `X-Forwarded-For` instead: the rightmost entry that is not itself a
/// trusted proxy, since every entry left of the first untrusted one could
/// have been written by the client. `xff` holds each `X-Forwarded-For`
/// header's value, in the order they came. An entry that is not an address
/// stops the walk at the trusted hop to its right.
pub fn client_ip<'a, I>(peer: IpAddr, xff: I, trusted: &[Block]) -> IpAddr
where
    I: DoubleEndedIterator<Item = &'a [u8]>,
{
    let peer = peer.to_canonical();
    if trusted.is_empty() || !trusted.iter().any(|b| b.contains(peer)) {
        return peer;
    }
    let mut ip = peer;
    for value in xff.rev() {
        for part in value.rsplit(|&c| c == b',') {
            let Some(next) = std::str::from_utf8(part)
                .ok()
                .and_then(|p| p.trim().parse::<IpAddr>().ok())
            else {
                return ip;
            };
            ip = next.to_canonical();
            if !trusted.iter().any(|b| b.contains(ip)) {
                return ip;
            }
        }
    }
    ip
}

/// The part of an address that rate limits count by: the whole IPv4
/// address, or the /64 network of an IPv6 address, as one subscriber or
/// host is commonly given a whole /64 and could otherwise take a fresh
/// address for every request.
pub fn limit_ip(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(a) => a.to_string(),
        IpAddr::V6(a) => {
            let net = std::net::Ipv6Addr::from(u128::from(a) & !(u128::from(u64::MAX)));
            format!("{net}/64")
        }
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
    fn the_client_is_read_past_trusted_proxies() {
        let t = vec![
            Block::parse("10.0.0.0/8").unwrap(),
            Block::parse("fd00::/8").unwrap(),
        ];
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let xff = |v: &[&'static str]| v.iter().map(|s| s.as_bytes()).collect::<Vec<_>>();
        // No list, or a peer that is not trusted: the peer.
        assert_eq!(
            client_ip(ip("10.0.0.1"), xff(&["1.2.3.4"]).into_iter(), &[]),
            ip("10.0.0.1")
        );
        assert_eq!(
            client_ip(ip("8.8.8.8"), xff(&["1.2.3.4"]).into_iter(), &t),
            ip("8.8.8.8")
        );
        // Behind a trusted balancer: the rightmost untrusted entry, not
        // the leftmost the client could have written.
        assert_eq!(
            client_ip(ip("10.0.0.1"), xff(&["6.6.6.6, 1.2.3.4"]).into_iter(), &t),
            ip("1.2.3.4")
        );
        assert_eq!(
            client_ip(
                ip("10.0.0.1"),
                xff(&["6.6.6.6", "1.2.3.4, 10.1.1.1"]).into_iter(),
                &t
            ),
            ip("1.2.3.4")
        );
        // Junk stops the walk at the last trusted hop.
        assert_eq!(
            client_ip(ip("10.0.0.1"), xff(&["1.2.3.4, nonsense"]).into_iter(), &t),
            ip("10.0.0.1")
        );
        // No header: the balancer itself.
        assert_eq!(
            client_ip(ip("10.0.0.1"), xff(&[]).into_iter(), &t),
            ip("10.0.0.1")
        );
        assert_eq!(
            client_ip(ip("fd00::1"), xff(&["2001:db8::7"]).into_iter(), &t),
            ip("2001:db8::7")
        );
    }

    #[test]
    fn ipv6_limits_count_by_64() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(limit_ip(ip("192.0.2.9")), "192.0.2.9");
        assert_eq!(limit_ip(ip("::ffff:192.0.2.9")), "192.0.2.9");
        assert_eq!(limit_ip(ip("2001:db8:1:2:aaaa::1")), "2001:db8:1:2::/64");
        assert_eq!(limit_ip(ip("2001:db8:1:2:ffff::9")), "2001:db8:1:2::/64");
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
