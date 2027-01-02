// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Bot blocking by `user-agent` (a route's `[route.bots]`, Kong's
//! bot-detection).
//!
//! A route lists `allow` and `deny` regexes; `block_known = true` adds
//! [`KNOWN`], a built-in list of attack and vulnerability scanners and a
//! few crawlers known for ignoring robots.txt; `deny_empty = true` refuses
//! requests with no (or an empty) `user-agent`. `allow` is checked first,
//! so it overrides both deny lists. Generic HTTP clients (curl, wget,
//! python-requests, Go, Java, okhttp) are not on the built-in list: many
//! real integrations use them.
//!
//! The check runs before sign-in and answers 403 `bot_blocked`. Regexes are
//! compiled once per config into one `RegexSet` per list, with the size
//! limits `redact_patterns` has; the built-in list is one case-insensitive
//! Aho-Corasick automaton built once per process. Routes without
//! `[route.bots]` pay nothing.

use aho_corasick::AhoCorasick;
use regex::bytes::{RegexSet, RegexSetBuilder};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// Most regexes in one list.
pub const MAX_PATTERNS: usize = 32;
/// Longest regex, in bytes.
pub const MAX_PATTERN_LEN: usize = 512;
/// Compiled size limit for one list, so a regex can't take much memory
/// or time.
const SET_SIZE: usize = 1 << 20;

/// User agents `block_known` refuses: a case-insensitive match anywhere in
/// the header. Scanners and attack tools, and crawlers widely blocked for
/// ignoring robots.txt or crawling far too fast.
pub const KNOWN: &[&str] = &[
    // Vulnerability and attack scanners.
    "sqlmap",
    "nikto",
    "nmap scripting engine",
    "nmap.org",
    "masscan",
    "zgrab",
    "zmap",
    "nuclei",
    "wpscan",
    "dirbuster",
    "gobuster",
    "dirsearch",
    "feroxbuster",
    "ffuf",
    "fuzz faster u fool",
    "wfuzz",
    "acunetix",
    "netsparker",
    "nessus",
    "openvas",
    "havij",
    "w3af",
    "arachni",
    "commix",
    "xsstrike",
    "skipfish",
    "whatweb",
    "jorgee",
    "zmeu",
    "morfeus",
    "l9explore",
    "l9tcpid",
    // Crawlers widely blocked for abusive crawling.
    "mj12bot",
    "bytespider",
];

/// A route's bot rules, as written.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BotsConfig {
    /// Regexes of user agents let through, checked first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    /// Regexes of user agents refused.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny: Vec<String>,
    /// Refuse [`KNOWN`] scanners and abusive crawlers too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub block_known: bool,
    /// Refuse requests without a `user-agent`, or with an empty one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deny_empty: bool,
}

/// Why a request was refused, the label in `dwarpal_bot_blocked_total`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Matched the route's `deny`.
    Deny,
    /// Matched the built-in list.
    Known,
    /// No user agent, with `deny_empty`.
    Empty,
}

const REASONS: [&str; 3] = ["deny", "known", "empty"];
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

impl Reason {
    pub fn as_str(self) -> &'static str {
        REASONS[self as usize]
    }
}

/// Requests refused by bot rules since the gateway started, by reason.
pub fn counts() -> Vec<(&'static str, u64)> {
    REASONS
        .iter()
        .zip(&COUNTS)
        .map(|(r, n)| (*r, n.load(Ordering::Relaxed)))
        .collect()
}

/// The error code and message a refused request gets (403).
pub const ERROR: &str = "bot_blocked";
pub const MESSAGE: &str = "this client may not use this route";

fn known() -> &'static AhoCorasick {
    static K: OnceLock<AhoCorasick> = OnceLock::new();
    K.get_or_init(|| {
        AhoCorasick::builder()
            .ascii_case_insensitive(true)
            .build(KNOWN)
            .expect("the built-in bot list builds")
    })
}

fn set(patterns: &[String], what: &str) -> Result<Option<RegexSet>, String> {
    if patterns.is_empty() {
        return Ok(None);
    }
    if patterns.len() > MAX_PATTERNS {
        return Err(format!(
            "bots.{what} may have at most {MAX_PATTERNS} regexes"
        ));
    }
    if let Some(p) = patterns
        .iter()
        .find(|p| p.is_empty() || p.len() > MAX_PATTERN_LEN)
    {
        return Err(format!(
            "bots.{what} regex '{p}' must be 1 to {MAX_PATTERN_LEN} bytes"
        ));
    }
    RegexSetBuilder::new(patterns)
        .size_limit(SET_SIZE)
        .dfa_size_limit(SET_SIZE)
        .build()
        .map(Some)
        .map_err(|e| format!("bots.{what} has a regex that is not valid: {e}"))
}

/// A route's bot rules, compiled.
#[derive(Debug)]
pub struct Bots {
    allow: Option<RegexSet>,
    deny: Option<RegexSet>,
    block_known: bool,
    deny_empty: bool,
}

impl Bots {
    /// `None` for a route whose rules can never refuse anything.
    pub fn build(c: &BotsConfig) -> Result<Option<Bots>, String> {
        let bots = Bots {
            allow: set(&c.allow, "allow")?,
            deny: set(&c.deny, "deny")?,
            block_known: c.block_known,
            deny_empty: c.deny_empty,
        };
        if bots.deny.is_none() && !bots.block_known && !bots.deny_empty {
            return Ok(None);
        }
        // Built here, so the first request doesn't wait for it.
        if bots.block_known {
            known();
        }
        Ok(Some(bots))
    }

    /// Why a request with this `user-agent` is refused, if it is: `allow`
    /// first, then an empty agent, `deny` and the built-in list. A refusal
    /// is counted.
    pub fn refuses(&self, user_agent: Option<&[u8]>) -> Option<Reason> {
        let ua = user_agent.unwrap_or_default().trim_ascii();
        if self.allow.as_ref().is_some_and(|a| a.is_match(ua)) {
            return None;
        }
        let why = if ua.is_empty() {
            self.deny_empty.then_some(Reason::Empty)
        } else if self.deny.as_ref().is_some_and(|d| d.is_match(ua)) {
            Some(Reason::Deny)
        } else if self.block_known && known().is_match(ua) {
            Some(Reason::Known)
        } else {
            None
        };
        if let Some(r) = why {
            COUNTS[r as usize].fetch_add(1, Ordering::Relaxed);
        }
        why
    }
}

/// Checks a route's `[route.bots]`.
pub fn check_config(c: &BotsConfig) -> Result<(), String> {
    Bots::build(c).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bots(allow: &[&str], deny: &[&str], block_known: bool, deny_empty: bool) -> Bots {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect();
        Bots::build(&BotsConfig {
            allow: s(allow),
            deny: s(deny),
            block_known,
            deny_empty,
        })
        .unwrap()
        .unwrap()
    }

    #[test]
    fn deny_and_allow_lists() {
        let b = bots(&["(?i)goodbot"], &["(?i)bot", "^Scrapy/"], false, false);
        assert_eq!(b.refuses(Some(b"EvilBot/1.0")), Some(Reason::Deny));
        assert_eq!(b.refuses(Some(b"Scrapy/2.11")), Some(Reason::Deny));
        // Allow wins over deny.
        assert_eq!(b.refuses(Some(b"GoodBot/2.0 (+https://x)")), None);
        assert_eq!(b.refuses(Some(b"Mozilla/5.0 Firefox/130.0")), None);
        // Without deny_empty, no agent passes.
        assert_eq!(b.refuses(None), None);
        // Not UTF-8 is still matched.
        assert_eq!(b.refuses(Some(b"\xffbot")), Some(Reason::Deny));
    }

    #[test]
    fn built_in_list() {
        let b = bots(&["^sqlmap/1\\.7 \\(internal-pentest\\)"], &[], true, false);
        for ua in [
            "sqlmap/1.8#stable (https://sqlmap.org)",
            "Mozilla/5.00 (Nikto/2.1.6) (Evasions:None) (Test:Port Check)",
            "Mozilla/5.0 (compatible; Nmap Scripting Engine; https://nmap.org/book/nse.html)",
            "masscan/1.3 (https://github.com/robertdavidgraham/masscan)",
            "Mozilla/5.0 zgrab/0.x",
            "Nuclei - Open-source project (github.com/projectdiscovery/nuclei)",
            "WPScan v3.8.25 (https://wpscan.com/wordpress-security-scanner)",
            "DirBuster-1.0-RC1 (http://www.owasp.org/index.php/Category:OWASP_DirBuster_Project)",
            "gobuster/3.6",
            "Mozilla/5.0 (compatible; MJ12bot/v1.4.8; http://mj12bot.com/)",
        ] {
            assert_eq!(b.refuses(Some(ua.as_bytes())), Some(Reason::Known), "{ua}");
        }
        // Generic clients and browsers are not on it.
        for ua in [
            "curl/8.5.0",
            "python-requests/2.32.3",
            "Wget/1.21.4",
            "Go-http-client/2.0",
            "okhttp/4.12.0",
            "Java/17.0.2",
            "PostmanRuntime/7.39.0",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/126.0 Safari/537.36",
            "Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)",
        ] {
            assert_eq!(b.refuses(Some(ua.as_bytes())), None, "{ua}");
        }
        // Allow overrides the built-in list.
        assert_eq!(b.refuses(Some(b"sqlmap/1.7 (internal-pentest)")), None);
    }

    #[test]
    fn empty_user_agents() {
        let b = bots(&[], &[], false, true);
        assert_eq!(b.refuses(None), Some(Reason::Empty));
        assert_eq!(b.refuses(Some(b"")), Some(Reason::Empty));
        assert_eq!(b.refuses(Some(b"   ")), Some(Reason::Empty));
        assert_eq!(b.refuses(Some(b"curl/8")), None);
        // An allow regex that matches nothing lets nothing empty through.
        let b = bots(&["^x"], &[], false, true);
        assert_eq!(b.refuses(None), Some(Reason::Empty));
    }

    #[test]
    fn counts_by_reason() {
        let before = counts();
        let b = bots(&[], &["^x"], true, true);
        b.refuses(Some(b"x"));
        b.refuses(Some(b"nikto"));
        b.refuses(None);
        let after = counts();
        for i in 0..3 {
            assert!(after[i].1 > before[i].1, "{:?}", after[i]);
        }
    }

    #[test]
    fn checks_config() {
        let c = |allow: Vec<String>, deny: Vec<String>| BotsConfig {
            allow,
            deny,
            ..BotsConfig::default()
        };
        // Nothing that refuses: builds to nothing.
        assert!(Bots::build(&c(vec!["a".into()], vec![])).unwrap().is_none());
        let e = check_config(&c(vec![], vec!["(".into()])).unwrap_err();
        assert!(e.contains("bots.deny") && e.contains("not valid"), "{e}");
        let e = check_config(&c(vec!["[".into()], vec!["a".into()])).unwrap_err();
        assert!(e.contains("bots.allow"), "{e}");
        let e = check_config(&c(vec![], vec![String::new()])).unwrap_err();
        assert!(e.contains("1 to 512"), "{e}");
        let e = check_config(&c(vec![], vec!["a".into(); 33])).unwrap_err();
        assert!(e.contains("at most 32"), "{e}");
        // A regex too big to compile within the limit.
        let e = check_config(&c(vec![], vec!["(\\w{100}){100}".into()])).unwrap_err();
        assert!(e.contains("not valid"), "{e}");
    }
}
