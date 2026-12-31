// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Takes personal data out of LLM request bodies before they go to a
//! provider (`redact` and `redact_patterns` on an `[[llm.route]]`).
//!
//! In a JSON body only string values change, keys and structure stay; any
//! other UTF-8 body is redacted as text. Each match becomes a label in
//! brackets (`[email]`, `[card]`, `[phone]`, `[ip]`, or `[redacted]` for a
//! route's own patterns), so the model still sees that something was
//! there. Built in:
//!
//! - `email`: `name@domain.tld`
//! - `card`: 13 to 19 digits, spaces or dashes between them allowed, that
//!   pass the Luhn check (so most other long numbers are left alone); a
//!   card written next to its CVV or expiry is found within them
//! - `phone`: a number starting with `+` and a country code, or written in
//!   groups such as `(555) 123-4567` or `555-123-4567`
//! - `ipv4`: dotted IPv4 addresses
//!
//! Redaction is a safety net for mistakes, not a guarantee: data in an
//! unusual shape, in another language's format or split across fields can
//! pass through.

use regex::Regex;
use serde_json::Value;

/// The built-in kinds, in the order they run: cards before phones, as a
/// card number can look like a phone number.
pub const KINDS: [&str; 4] = ["email", "card", "phone", "ipv4"];

/// Most patterns of its own a route may add.
pub const MAX_PATTERNS: usize = 32;

/// Longest pattern a route may add, in bytes.
pub const MAX_PATTERN_LEN: usize = 512;

/// Compiled size limit for one pattern, so a pattern can't take much
/// memory or time.
const PATTERN_SIZE: usize = 1 << 20;

struct Rule {
    re: Regex,
    label: &'static str,
    luhn: bool,
}

pub struct Redactor {
    rules: Vec<Rule>,
}

impl std::fmt::Debug for Redactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Redactor")
            .field("rules", &self.rules.len())
            .finish()
    }
}

fn builtin(kind: &str) -> Option<(&'static str, &'static str, bool)> {
    Some(match kind {
        "email" => (
            r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}",
            "[email]",
            false,
        ),
        // Up to 30 digits, so a card with its CVV or expiry next to it is
        // one match; `card_within` finds the card in it.
        "card" => (r"\b\d(?:[ -]?\d){12,29}\b", "[card]", true),
        "phone" => (
            r"(?:\+\d{1,3}[ .-]?(?:\(\d{1,4}\)[ .-]?)?\d{2,5}(?:[ .-]?\d{2,5}){1,3}|\(\d{2,4}\)[ .-]?\d{3,4}[ .-]\d{3,4}|\b\d{3}[.-]\d{3,4}[.-]\d{4}\b)",
            "[phone]",
            false,
        ),
        "ipv4" => (
            r"\b(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(?:\.(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}\b",
            "[ip]",
            false,
        ),
        _ => return None,
    })
}

/// The Luhn check, over the digits of `s` only.
fn luhn(s: &str) -> bool {
    let digits: Vec<u32> = s.chars().filter_map(|c| c.to_digit(10)).collect();
    if !(13..=19).contains(&digits.len()) {
        return false;
    }
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &d)| {
            if i % 2 == 1 {
                let x = d * 2;
                if x > 9 { x - 9 } else { x }
            } else {
                d
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

/// In a run of digit groups that fails the Luhn check as a whole, the
/// longest run of whole groups, 13 to 19 digits, that passes: the card in
/// "4111 1111 1111 1111 123" or "12 28 4111 1111 1111 1111". Its byte
/// range in `s`.
fn card_within(s: &str) -> Option<(usize, usize)> {
    let mut groups: Vec<(usize, usize)> = Vec::new();
    let mut start = None;
    for (i, ch) in s.char_indices() {
        match (ch.is_ascii_digit(), start) {
            (true, None) => start = Some(i),
            (false, Some(st)) => {
                groups.push((st, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(st) = start {
        groups.push((st, s.len()));
    }
    let mut best: Option<(usize, usize)> = None;
    for i in 0..groups.len() {
        for j in i..groups.len() {
            if i == 0 && j == groups.len() - 1 {
                continue;
            }
            let (a, b) = (groups[i].0, groups[j].1);
            let digits = s[a..b].bytes().filter(u8::is_ascii_digit).count();
            if (13..=19).contains(&digits)
                && best.is_none_or(|(x, y)| b - a > y - x)
                && luhn(&s[a..b])
            {
                best = Some((a, b));
            }
        }
    }
    best
}

fn compile(pattern: &str) -> Result<Regex, String> {
    regex::RegexBuilder::new(pattern)
        .size_limit(PATTERN_SIZE)
        .dfa_size_limit(PATTERN_SIZE)
        .build()
        .map_err(|e| format!("redact pattern '{pattern}' is not valid: {e}"))
}

impl Redactor {
    /// `None` when there is nothing to redact. Fails on an unknown kind or
    /// a pattern that doesn't compile.
    pub fn new(kinds: &[String], patterns: &[String]) -> Result<Option<Redactor>, String> {
        if kinds.is_empty() && patterns.is_empty() {
            return Ok(None);
        }
        if patterns.len() > MAX_PATTERNS {
            return Err(format!("at most {MAX_PATTERNS} redact patterns"));
        }
        for k in kinds {
            if builtin(k).is_none() {
                return Err(format!(
                    "unknown redact kind '{k}'; use {}",
                    KINDS.join(", ")
                ));
            }
        }
        let mut rules = Vec::new();
        for kind in KINDS {
            if kinds.iter().any(|k| k == kind) {
                let (re, label, luhn) = builtin(kind).expect("a built-in kind");
                rules.push(Rule {
                    re: compile(re)?,
                    label,
                    luhn,
                });
            }
        }
        for p in patterns {
            if p.is_empty() || p.len() > MAX_PATTERN_LEN {
                return Err(format!(
                    "a redact pattern must be 1 to {MAX_PATTERN_LEN} bytes"
                ));
            }
            rules.push(Rule {
                re: compile(p)?,
                label: "[redacted]",
                luhn: false,
            });
        }
        Ok(Some(Redactor { rules }))
    }

    /// The kind of the first thing found in `text` (`email`, `card`, ...,
    /// or `pattern` for a route's own), or `None` when there is none.
    pub fn find(&self, text: &str) -> Option<&'static str> {
        for rule in &self.rules {
            for m in rule.re.find_iter(text) {
                let s = m.as_str();
                if !s.is_empty() && (!rule.luhn || luhn(s) || card_within(s).is_some()) {
                    let label = rule.label.trim_matches(|c| c == '[' || c == ']');
                    return Some(if label == "redacted" {
                        "pattern"
                    } else {
                        label
                    });
                }
            }
        }
        None
    }

    /// The text with every match replaced, or `None` when nothing matched.
    pub fn redact_text(&self, text: &str) -> Option<String> {
        let mut out: Option<String> = None;
        for rule in &self.rules {
            let current = out.as_deref().unwrap_or(text);
            let mut changed = false;
            let next = rule.re.replace_all(current, |c: &regex::Captures<'_>| {
                let m = &c[0];
                if m.is_empty() {
                    return m.to_string();
                }
                if !rule.luhn || luhn(m) {
                    changed = true;
                    return rule.label.to_string();
                }
                // A card written next to its CVV or expiry runs on into
                // them; redact the card inside and keep the rest.
                match card_within(m) {
                    Some((start, end)) => {
                        changed = true;
                        format!("{}{}{}", &m[..start], rule.label, &m[end..])
                    }
                    None => m.to_string(),
                }
            });
            if changed {
                out = Some(next.into_owned());
            }
        }
        out
    }

    /// Redacts every string in a JSON value; true when any changed.
    fn redact_value(&self, v: &mut Value) -> bool {
        match v {
            Value::String(s) => match self.redact_text(s) {
                Some(new) => {
                    *s = new;
                    true
                }
                None => false,
            },
            Value::Array(items) => items
                .iter_mut()
                .fold(false, |any, i| self.redact_value(i) | any),
            Value::Object(map) => map
                .values_mut()
                .fold(false, |any, i| self.redact_value(i) | any),
            _ => false,
        }
    }

    /// The body to send instead, or `None` when nothing was redacted.
    /// `json` is the body already parsed, when it is JSON; it is redacted
    /// in place, so what reads it next sees the redacted request.
    pub fn redact_body(&self, body: &[u8], json: Option<&mut Value>) -> Option<Vec<u8>> {
        match json {
            Some(v) => self
                .redact_value(v)
                .then(|| serde_json::to_vec(v).ok())
                .flatten(),
            None => {
                let text = std::str::from_utf8(body).ok()?;
                self.redact_text(text).map(String::into_bytes)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Redactor {
        let kinds: Vec<String> = KINDS.iter().map(|k| k.to_string()).collect();
        Redactor::new(&kinds, &[]).unwrap().unwrap()
    }

    #[test]
    fn builtins_replace_what_they_name() {
        let r = all();
        assert_eq!(
            r.redact_text("mail me at jo.ann+x@mail.example.org today")
                .unwrap(),
            "mail me at [email] today"
        );
        // A test card number passes Luhn; one digit off does not.
        assert_eq!(
            r.redact_text("card 4111 1111 1111 1111 ok").unwrap(),
            "card [card] ok"
        );
        assert_eq!(r.redact_text("order 4111111111111112"), None);
        // A card next to its CVV or expiry is still found.
        assert_eq!(
            r.redact_text("card 4111 1111 1111 1111 123 ok").unwrap(),
            "card [card] 123 ok"
        );
        assert_eq!(
            r.redact_text("4111111111111111 12/28").unwrap(),
            "[card] 12/28"
        );
        assert_eq!(
            r.redact_text("exp 01 29 4111-1111-1111-1111").unwrap(),
            "exp 01 29 [card]"
        );
        assert_eq!(r.redact_text("order 4111 1111 1111 1112 123"), None);
        assert_eq!(
            r.redact_text("call +1 415 555 0100 or (415) 555-0100")
                .unwrap(),
            "call [phone] or [phone]"
        );
        assert_eq!(
            r.redact_text("from 192.168.10.4 now").unwrap(),
            "from [ip] now"
        );
        assert_eq!(r.redact_text("nothing to see, version 1.2.3"), None);
        assert_eq!(r.redact_text("the year 2026 and 300 tokens"), None);
    }

    #[test]
    fn json_keeps_its_shape() {
        let r = all();
        let body = br#"{"model":"m","messages":[{"role":"user","content":"I am a@b.co"}],"n":1}"#;
        let mut v: Value = serde_json::from_slice(body).unwrap();
        let out = r.redact_body(body, Some(&mut v)).unwrap();
        let back: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(back["messages"][0]["content"], "I am [email]");
        assert_eq!(back["model"], "m");
        assert_eq!(back["n"], 1);
        assert_eq!(v, back);
        // Nothing to redact: the body stays as the client sent it.
        let clean = br#"{"model":"m","messages":[]}"#;
        let mut v: Value = serde_json::from_slice(clean).unwrap();
        assert_eq!(r.redact_body(clean, Some(&mut v)), None);
        // Plain text is redacted as text.
        assert_eq!(
            r.redact_body(b"ping a@b.co", None).unwrap(),
            b"ping [email]".to_vec()
        );
    }

    #[test]
    fn own_patterns_and_bad_settings() {
        let r = Redactor::new(&[], &["EMP-\\d{6}".into()]).unwrap().unwrap();
        assert_eq!(
            r.redact_text("staff EMP-123456 asked").unwrap(),
            "staff [redacted] asked"
        );
        assert!(Redactor::new(&[], &[]).unwrap().is_none());
        assert!(Redactor::new(&["ssn".into()], &[]).is_err());
        assert!(Redactor::new(&[], &["(".into()]).is_err());
        assert!(Redactor::new(&[], &["".into()]).is_err());
        let many = vec!["a".to_string(); MAX_PATTERNS + 1];
        assert!(Redactor::new(&[], &many).is_err());
    }
}
