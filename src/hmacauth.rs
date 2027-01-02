// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! HMAC request signing (`auth = "hmac"`, Kong's hmac-auth).
//!
//! A client signs each request with a secret it shares with the gateway
//! and sends the signature in the draft-cavage HTTP Signatures form Kong
//! accepts:
//!
//! ```text
//! Authorization: Signature keyId="ci",algorithm="hmac-sha256",
//!     headers="(request-target) host date digest",signature="<base64>"
//! ```
//!
//! The signed text is one `name: value` line per listed header, joined by
//! `\n`; `(request-target)` is the lower-case method, a space and the path
//! with its query, as sent. The gateway checks, in this order: the header
//! parses; `keyId` names a `[[hmac_credential]]`; the algorithm is
//! `hmac-sha256` or `hmac-sha512` (never `hmac-sha1`); `(request-target)`
//! and `date` or `x-date` are signed (and `digest`, when the route sets
//! `hmac_validate_body`); every signed date is within the clock skew; the
//! signature matches, compared in constant time; and it was not seen
//! before within the skew window. A route with `hmac_validate_body` then
//! reads the body (up to its `max_body_bytes`) and compares it with the
//! signed `digest: SHA-256=<base64>`.
//!
//! Replays are caught by a bounded cache of the signatures that checked
//! out, each kept until its date falls out of the skew window. The cache
//! holds a keyed hash of each signature, lives as long as the process
//! (across reloads) and is per gateway: in a fleet, each gateway keeps its
//! own, so a captured request could be replayed once to each other
//! gateway within the window. When the cache is full of live entries, new
//! signed requests get 503 rather than pass unchecked.

use crate::auth::Consumer;
use crate::config::RateLimitConfig;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// Seconds a signed date may be off the gateway's clock, either way, when
/// neither the route nor `[hmac_auth]` says.
pub const DEFAULT_CLOCK_SKEW_SECS: u64 = 300;
/// Most signatures the replay cache holds by default.
pub const DEFAULT_REPLAY_CACHE_ENTRIES: usize = 1_000_000;
/// Largest body an `hmac_validate_body` route reads whole when it has no
/// `max_body_bytes` of its own. The Pingora engine reads at most 64 KiB.
pub const DEFAULT_MAX_BODY: usize = 1024 * 1024;
/// Largest body the Pingora engine reads whole to check a digest (what its
/// replay buffer holds).
pub const PINGORA_MAX_BODY: usize = 64 * 1024;
/// Most headers one signature may list.
const MAX_SIGNED_HEADERS: usize = 32;
/// Longest `Authorization: Signature` header read, in bytes.
const MAX_HEADER_LEN: usize = 8 * 1024;

/// A key id and secret for routes with `auth = "hmac"`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HmacCredentialConfig {
    /// The consumer, in logs, limits, metrics and the consumer header.
    /// Several credentials may share one (a key being rotated).
    pub name: String,
    /// What the client sends as `keyId`. Unique.
    pub key_id: String,
    /// Where the shared secret is: a file path or `secret:NAME`. Never
    /// inline. At least 32 bytes.
    pub secret_file: String,
    /// Routes this credential may call. Empty means every `hmac` route.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<String>,
    /// A limit for this consumer, replacing the route's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit: Option<RateLimitConfig>,
    /// Consumer groups, for routes' `allow_groups` and `deny_groups`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
}

/// Gateway-wide settings for `auth = "hmac"` routes (`[hmac_auth]`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HmacAuthConfig {
    /// Seconds a signed `date` may be off, either way. A route's own
    /// `clock_skew_secs` replaces it.
    #[serde(default = "default_skew")]
    pub clock_skew_secs: u64,
    /// Most signatures remembered against replay. Size it for the peak
    /// rate of signed requests times twice the largest clock skew.
    #[serde(default = "default_replay_entries")]
    pub replay_cache_entries: usize,
}

impl Default for HmacAuthConfig {
    fn default() -> Self {
        HmacAuthConfig {
            clock_skew_secs: DEFAULT_CLOCK_SKEW_SECS,
            replay_cache_entries: DEFAULT_REPLAY_CACHE_ENTRIES,
        }
    }
}

fn default_skew() -> u64 {
    DEFAULT_CLOCK_SKEW_SECS
}

fn default_replay_entries() -> usize {
    DEFAULT_REPLAY_CACHE_ENTRIES
}

/// Checks the `[[hmac_credential]]`s and `[hmac_auth]`. `routes` are the
/// route names there are. Rate limits and groups are checked with the
/// other consumers'.
pub fn check_config(
    creds: &[HmacCredentialConfig],
    global: Option<&HmacAuthConfig>,
    routes: &std::collections::HashSet<&str>,
) -> Result<(), String> {
    if let Some(g) = global {
        check_skew(g.clock_skew_secs, "hmac_auth.clock_skew_secs")?;
        if !(1_000..=50_000_000).contains(&g.replay_cache_entries) {
            return Err("hmac_auth.replay_cache_entries must be 1000 to 50000000".into());
        }
    }
    let mut ids = std::collections::HashSet::new();
    for c in creds {
        if !crate::config::valid_name(&c.name) {
            return Err(format!(
                "hmac_credential name '{}' may use only letters, digits, - _ .",
                c.name
            ));
        }
        let at = format!("hmac_credential '{}'", c.name);
        // The key id is matched as the client quotes it: printable ASCII
        // without quotes or backslashes.
        if c.key_id.is_empty()
            || c.key_id.len() > 256
            || !c
                .key_id
                .bytes()
                .all(|b| (b' '..=b'~').contains(&b) && b != b'"' && b != b'\\')
        {
            return Err(format!(
                "{at} key_id must be 1 to 256 printable ASCII characters, without \" or \\"
            ));
        }
        if !ids.insert(c.key_id.as_str()) {
            return Err(format!("{at}: key_id '{}' is used twice", c.key_id));
        }
        if c.secret_file.is_empty() {
            return Err(format!(
                "{at} needs secret_file (a file or secret:NAME; the secret is never inline)"
            ));
        }
        for r in &c.routes {
            if !routes.contains(r.as_str()) {
                return Err(format!("{at} names unknown route '{r}'"));
            }
        }
    }
    Ok(())
}

/// A clock skew setting: 1 second to 1 hour.
pub fn check_skew(secs: u64, what: &str) -> Result<(), String> {
    if !(1..=3600).contains(&secs) {
        return Err(format!("{what} must be 1 to 3600"));
    }
    Ok(())
}

// ---- the Authorization header ----------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algorithm {
    Sha256,
    Sha512,
}

impl Algorithm {
    fn ring(self) -> ring::hmac::Algorithm {
        match self {
            Algorithm::Sha256 => ring::hmac::HMAC_SHA256,
            Algorithm::Sha512 => ring::hmac::HMAC_SHA512,
        }
    }
}

/// Why a signed request was refused. Each is a 401, except `Busy` (503).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// No `Authorization: Signature` header.
    Missing,
    Malformed(&'static str),
    UnknownKey,
    /// `hmac-sha1`, or an algorithm that is not HMAC.
    Algorithm(&'static str),
    /// A header the gateway needs signed is not in `headers`.
    NotSigned(&'static str),
    /// A header the signature lists is not in the request.
    HeaderMissing,
    /// A signed date is outside the clock skew, or not a date.
    Stale,
    BadSignature,
    Replayed,
    /// The body does not match the signed digest, or the digest header is
    /// not `SHA-256=<base64>`.
    BadDigest,
    /// The replay cache is full of live signatures.
    Busy,
}

impl Refusal {
    pub fn message(self) -> &'static str {
        match self {
            Refusal::Missing => "this route needs an Authorization: Signature header",
            Refusal::Malformed(m) | Refusal::Algorithm(m) | Refusal::NotSigned(m) => m,
            Refusal::UnknownKey => "unknown keyId",
            Refusal::HeaderMissing => "a header the signature lists is not in the request",
            Refusal::Stale => "the signed date is missing, not an HTTP date, or too far from now",
            Refusal::BadSignature => "the signature does not match",
            Refusal::Replayed => "this signature was already used",
            Refusal::BadDigest => "the body does not match the signed digest: SHA-256=<base64>",
            Refusal::Busy => "too many signed requests to remember; try again shortly",
        }
    }

    /// The label in `dwarpal_hmac_auth_total`.
    fn result(self) -> &'static str {
        match self {
            Refusal::Missing => "missing",
            Refusal::Malformed(_) | Refusal::NotSigned(_) | Refusal::HeaderMissing => "malformed",
            Refusal::UnknownKey => "unknown_key",
            Refusal::Algorithm(_) => "bad_algorithm",
            Refusal::Stale => "stale",
            Refusal::BadSignature => "bad_signature",
            Refusal::Replayed => "replayed",
            Refusal::BadDigest => "bad_digest",
            Refusal::Busy => "busy",
        }
    }
}

/// The parts of an `Authorization: Signature` header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Params<'a> {
    pub key_id: &'a str,
    pub algorithm: Algorithm,
    /// The signed headers, lower case, in order.
    pub headers: Vec<String>,
    pub signature: &'a str,
}

/// Reads `Signature keyId="..",algorithm="..",headers="..",signature=".."`.
/// Values are quoted, with no escapes; the scheme and parameter names are
/// case-insensitive; unknown parameters are ignored; a parameter given
/// twice is refused.
pub fn parse(header: Option<&[u8]>) -> Result<Params<'_>, Refusal> {
    let Some(raw) = header else {
        return Err(Refusal::Missing);
    };
    if raw.len() > MAX_HEADER_LEN {
        return Err(Refusal::Malformed("the Authorization header is too long"));
    }
    let s = std::str::from_utf8(raw)
        .map_err(|_| Refusal::Malformed("the Authorization header is not text"))?
        .trim();
    let rest = match s.split_once(' ') {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("signature") => rest,
        _ => return Err(Refusal::Missing),
    };
    let (mut key_id, mut algorithm, mut headers, mut signature) = (None, None, None, None);
    let mut at = rest.trim_start();
    while !at.is_empty() {
        let eq = at
            .find('=')
            .ok_or(Refusal::Malformed("a Signature parameter has no value"))?;
        let name = at[..eq].trim();
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(Refusal::Malformed(
                "a Signature parameter name is not valid",
            ));
        }
        let after = at[eq + 1..].trim_start();
        let Some(quoted) = after.strip_prefix('"') else {
            return Err(Refusal::Malformed(
                "Signature parameter values must be quoted",
            ));
        };
        let end = quoted.find('"').ok_or(Refusal::Malformed(
            "a Signature parameter value is not closed",
        ))?;
        let value = &quoted[..end];
        if value.contains('\\') {
            return Err(Refusal::Malformed(
                "Signature parameter values may not hold backslashes",
            ));
        }
        let slot = match name.to_ascii_lowercase().as_str() {
            "keyid" => Some(&mut key_id),
            "algorithm" => Some(&mut algorithm),
            "headers" => Some(&mut headers),
            "signature" => Some(&mut signature),
            _ => None,
        };
        if let Some(slot) = slot {
            if slot.is_some() {
                return Err(Refusal::Malformed("a Signature parameter is given twice"));
            }
            *slot = Some(value);
        }
        at = quoted[end + 1..].trim_start();
        if let Some(next) = at.strip_prefix(',') {
            at = next.trim_start();
        } else if !at.is_empty() {
            return Err(Refusal::Malformed(
                "Signature parameters must be separated by commas",
            ));
        }
    }
    let key_id = key_id
        .filter(|k| !k.is_empty())
        .ok_or(Refusal::Malformed("the Signature header has no keyId"))?;
    let signature = signature
        .filter(|s| !s.is_empty())
        .ok_or(Refusal::Malformed("the Signature header has no signature"))?;
    let algorithm = match algorithm.map(str::to_ascii_lowercase).as_deref() {
        Some("hmac-sha256") => Algorithm::Sha256,
        Some("hmac-sha512") => Algorithm::Sha512,
        Some("hmac-sha1") => {
            return Err(Refusal::Algorithm(
                "hmac-sha1 is not accepted; sign with hmac-sha256 or hmac-sha512",
            ));
        }
        Some(_) => {
            return Err(Refusal::Algorithm(
                "unknown algorithm; sign with hmac-sha256 or hmac-sha512",
            ));
        }
        None => {
            return Err(Refusal::Malformed(
                "the Signature header has no algorithm; use hmac-sha256 or hmac-sha512",
            ));
        }
    };
    let headers = headers.ok_or(Refusal::NotSigned(
        "the Signature header lists no headers; sign (request-target) and date",
    ))?;
    let mut list: Vec<String> = Vec::new();
    for h in headers.split_ascii_whitespace() {
        let h = h.to_ascii_lowercase();
        if h.starts_with('(') && h != "(request-target)" {
            return Err(Refusal::Malformed(
                "only the (request-target) pseudo-header is supported",
            ));
        }
        if list.contains(&h) {
            return Err(Refusal::Malformed("a signed header is listed twice"));
        }
        list.push(h);
        if list.len() > MAX_SIGNED_HEADERS {
            return Err(Refusal::Malformed("the signature lists too many headers"));
        }
    }
    Ok(Params {
        key_id,
        algorithm,
        headers: list,
        signature,
    })
}

/// The text a signature covers: `name: value` for each signed header,
/// joined by `\n`. `value_of` gives a header's value (several joined by
/// `, `), or `None` when the request has none; `(request-target)` is
/// `<method, lower case> <target>`.
pub fn signing_string(
    headers: &[String],
    method: &str,
    target: &str,
    value_of: &dyn Fn(&str) -> Option<String>,
) -> Result<String, Refusal> {
    let mut out = String::with_capacity(256);
    for (i, h) in headers.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(h);
        out.push_str(": ");
        if h == "(request-target)" {
            out.push_str(&method.to_ascii_lowercase());
            out.push(' ');
            out.push_str(target);
        } else {
            let v = value_of(h).ok_or(Refusal::HeaderMissing)?;
            out.push_str(v.trim());
        }
    }
    Ok(out)
}

/// Seconds since the epoch of an HTTP date in the IMF-fixdate form
/// (`Sun, 06 Nov 1994 08:49:37 GMT`, RFC 9110 5.6.7), which every client
/// must send.
pub fn parse_http_date(s: &str) -> Option<i64> {
    let mut parts = s.split_ascii_whitespace();
    let wkday = parts.next()?;
    if wkday.len() != 4 || !wkday.ends_with(',') {
        return None;
    }
    let day: u32 = parts.next().filter(|d| d.len() == 2)?.parse().ok()?;
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = parts.next()?;
    let month = MONTHS.iter().position(|m| *m == month)? as u32 + 1;
    let year: i64 = parts.next().filter(|y| y.len() == 4)?.parse().ok()?;
    let time = parts.next()?;
    if parts.next()? != "GMT" || parts.next().is_some() || time.len() != 8 {
        return None;
    }
    let mut hms = time.split(':').map(|x| x.parse::<i64>().ok());
    let (h, m, sec) = (hms.next()??, hms.next()??, hms.next()??);
    if !(1..=31).contains(&day) || h > 23 || m > 59 || sec > 60 {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + h * 3600 + m * 60 + sec)
}

/// Formats `secs` as an IMF-fixdate, for clients and tests that sign.
pub fn http_date(secs: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{}, {d:02} {} {y:04} {:02}:{:02}:{:02} GMT",
        DAYS[days.rem_euclid(7) as usize],
        MONTHS[(m - 1) as usize],
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60
    )
}

// Days since 1970-01-01 for a proleptic Gregorian date (H. Hinnant's
// method), and back.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Whether an HTTP date is within `skew` seconds of `now`, either way.
pub fn date_fresh(value: &str, now: i64, skew: u64) -> bool {
    parse_http_date(value.trim()).is_some_and(|t| t.abs_diff(now) <= skew)
}

/// The SHA-256 in a `digest` header (`SHA-256=<base64>`, RFC 3230; other
/// algorithms listed beside it are skipped).
pub fn parse_digest(value: &str) -> Option<[u8; 32]> {
    value.split(',').find_map(|part| {
        let (alg, b64) = part.trim().split_once('=')?;
        if !alg.trim().eq_ignore_ascii_case("sha-256") {
            return None;
        }
        let raw = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .ok()?;
        raw.try_into().ok()
    })
}

/// SHA-256 of a body, to compare with [`parse_digest`]'s.
pub fn body_digest(body: &[u8]) -> [u8; 32] {
    Sha256::digest(body).into()
}

/// The `digest` header value for a body, for clients and tests.
pub fn digest_header(body: &[u8]) -> String {
    format!(
        "SHA-256={}",
        base64::engine::general_purpose::STANDARD.encode(body_digest(body))
    )
}

/// The signature over `text` with `secret`, in base64, for clients and
/// tests.
pub fn sign(algorithm: Algorithm, secret: &[u8], text: &str) -> String {
    let key = ring::hmac::Key::new(algorithm.ring(), secret);
    base64::engine::general_purpose::STANDARD.encode(ring::hmac::sign(&key, text.as_bytes()))
}

// ---- counters --------------------------------------------------------------

const RESULTS: [&str; 10] = [
    "ok",
    "missing",
    "malformed",
    "unknown_key",
    "bad_algorithm",
    "stale",
    "bad_signature",
    "replayed",
    "bad_digest",
    "busy",
];
static COUNTS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

fn count(result: &str) {
    if let Some(i) = RESULTS.iter().position(|r| *r == result) {
        COUNTS[i].fetch_add(1, Ordering::Relaxed);
    }
}

/// Counts a refusal found after [`Store::verify`], such as a body that
/// does not match its digest.
pub fn count_refusal(r: Refusal) {
    count(r.result());
}

/// Signed requests by result since the gateway started, for
/// `dwarpal_hmac_auth_total`.
pub fn counts() -> Vec<(&'static str, u64)> {
    RESULTS
        .iter()
        .zip(&COUNTS)
        .map(|(r, n)| (*r, n.load(Ordering::Relaxed)))
        .collect()
}

// ---- replay cache ----------------------------------------------------------

/// Signatures that checked out, until their date leaves the skew window.
/// Entries are a keyed hash of the key id and signature under a key made
/// for this process, so memory holds nothing a client could reuse.
///
/// The entries are split over [`REPLAY_SHARDS`] shards, each behind its
/// own lock (one lock per check, as a `DashMap` shard's). Expired entries
/// go one shard at a time, so a request does a bounded amount of that
/// work and holds one shard while it does: each second one shard is swept
/// in turn, and while the cache is full a check also sweeps its own shard
/// and the next one, each at most once a second. A full cache therefore
/// makes room within [`REPLAY_SHARDS`] checks of its entries expiring;
/// until then it fails closed (`Busy`).
pub struct ReplayCache {
    shards: Box<[ReplayShard]>,
    key: ring::hmac::Key,
    len: AtomicUsize,
    /// The second the last timed sweep ran, since the epoch.
    swept: AtomicU64,
    /// The next shard the timed sweep takes.
    cursor: AtomicUsize,
}

/// How many shards the replay cache has.
pub const REPLAY_SHARDS: usize = 64;

struct ReplayShard {
    seen: std::sync::Mutex<HashMap<[u8; 16], u64>>,
    /// The second this shard was last swept, since the epoch.
    swept: AtomicU64,
}

impl Default for ReplayCache {
    fn default() -> Self {
        ReplayCache::new()
    }
}

impl ReplayCache {
    pub fn new() -> ReplayCache {
        let mut secret = [0u8; 32];
        // Without a random source the cache still works; its key is just
        // less secret.
        let _ = getrandom::fill(&mut secret);
        ReplayCache {
            shards: (0..REPLAY_SHARDS)
                .map(|_| ReplayShard {
                    seen: std::sync::Mutex::new(HashMap::new()),
                    swept: AtomicU64::new(0),
                })
                .collect(),
            key: ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &secret),
            len: AtomicUsize::new(0),
            swept: AtomicU64::new(0),
            cursor: AtomicUsize::new(0),
        }
    }

    /// Entries held now, live or expired.
    pub fn len(&self) -> usize {
        self.len.load(Ordering::Relaxed)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn lock(shard: &ReplayShard) -> std::sync::MutexGuard<'_, HashMap<[u8; 16], u64>> {
        // A panic while holding it leaves a map that is still whole.
        shard.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Claims `shard`'s sweep for second `now`: false when it already ran.
    fn claim(shard: &ReplayShard, now: u64) -> bool {
        let last = shard.swept.load(Ordering::Relaxed);
        last < now
            && shard
                .swept
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
    }

    /// Drops a locked shard's expired entries.
    fn sweep(&self, seen: &mut HashMap<[u8; 16], u64>, now: u64) {
        let before = seen.len();
        seen.retain(|_, until| *until > now);
        self.len.fetch_sub(before - seen.len(), Ordering::Relaxed);
    }

    /// Sweeps the next shard in turn, if it was not swept this second.
    fn sweep_next(&self, now: u64) {
        let i = self.cursor.fetch_add(1, Ordering::Relaxed) % REPLAY_SHARDS;
        let shard = &self.shards[i];
        if Self::claim(shard, now) {
            self.sweep(&mut Self::lock(shard), now);
        }
    }

    /// Records a signature as used until `until` (seconds since the
    /// epoch): `Replayed` when it is already held and live, `Busy` when
    /// `max` live ones are held. The cap is approximate under concurrency:
    /// the size is read, then the entry added, under one shard's lock, so
    /// checks on other shards at the same moment may each add one past
    /// `max` (at most one per shard, [`REPLAY_SHARDS`] in all).
    pub fn first_use(
        &self,
        key_id: &str,
        signature: &[u8],
        now: u64,
        until: u64,
        max: usize,
    ) -> Result<(), Refusal> {
        let mut ctx = ring::hmac::Context::with_key(&self.key);
        ctx.update(key_id.as_bytes());
        ctx.update(&[0]);
        ctx.update(signature);
        let tag = ctx.sign();
        let mut k = [0u8; 16];
        k.copy_from_slice(&tag.as_ref()[..16]);
        // One shard a second, in turn; one more per check while full.
        let last = self.swept.load(Ordering::Relaxed);
        let full = self.len() >= max;
        if full
            || (now > last
                && self
                    .swept
                    .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                    .is_ok())
        {
            self.sweep_next(now);
        }
        let shard = &self.shards[usize::from(k[0]) % REPLAY_SHARDS];
        let mut seen = Self::lock(shard);
        match seen.get_mut(&k) {
            Some(held) if *held > now => return Err(Refusal::Replayed),
            Some(held) => {
                *held = until;
                return Ok(());
            }
            None => {}
        }
        if self.len() >= max && Self::claim(shard, now) {
            self.sweep(&mut seen, now);
        }
        if self.len() >= max {
            return Err(Refusal::Busy);
        }
        seen.insert(k, until);
        self.len.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

// ---- credentials -----------------------------------------------------------

struct Credential {
    consumer: Consumer,
    secret: Vec<u8>,
}

impl Drop for Credential {
    fn drop(&mut self) {
        self.secret.fill(0);
    }
}

/// The `[[hmac_credential]]`s, by key id, with their secrets read.
#[derive(Default)]
pub struct Store {
    by_key: HashMap<String, Credential>,
    /// Most signatures the replay cache may hold
    /// (`hmac_auth.replay_cache_entries`).
    replay_max: usize,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store")
            .field("credentials", &self.by_key.len())
            .finish()
    }
}

/// One request, as the signature check needs it.
pub struct Request<'a> {
    /// The `Authorization` header, if any.
    pub authorization: Option<&'a [u8]>,
    pub method: &'a str,
    /// The path and query, as the client sent them.
    pub target: &'a str,
    /// A header's value (several joined by `, `); `host` is the host the
    /// request was routed by, which HTTP/2 sends as `:authority`.
    pub value_of: &'a dyn Fn(&str) -> Option<String>,
    pub clock_skew_secs: u64,
    /// The route sets `hmac_validate_body`: `digest` must be signed.
    pub validate_body: bool,
    /// Seconds since the epoch.
    pub now: i64,
}

/// A request whose signature checked out.
#[derive(Debug)]
pub struct Verified<'s> {
    pub consumer: &'s Consumer,
    /// With `validate_body`: the SHA-256 the body must have.
    pub digest: Option<[u8; 32]>,
}

impl Store {
    /// Reads each credential's secret (a file or `secret:NAME`, at least
    /// 32 bytes). Expects credentials already checked by
    /// `Config::validate`.
    pub fn new(
        creds: &[HmacCredentialConfig],
        global: Option<&HmacAuthConfig>,
    ) -> std::io::Result<Store> {
        let mut by_key = HashMap::new();
        for c in creds {
            let secret = crate::signing::load_secret(&c.secret_file).map_err(|e| {
                std::io::Error::other(format!("hmac_credential '{}' secret_file: {e}", c.name))
            })?;
            by_key.insert(
                c.key_id.clone(),
                Credential {
                    consumer: Consumer {
                        name: c.name.clone(),
                        rate_limit: c.rate_limit,
                        routes: c.routes.clone(),
                        groups: c.groups.clone(),
                    },
                    secret,
                },
            );
        }
        Ok(Store {
            by_key,
            replay_max: global.map_or(DEFAULT_REPLAY_CACHE_ENTRIES, |g| g.replay_cache_entries),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.by_key.is_empty()
    }

    /// Checks a request's signature, and records it against replay. Each
    /// outcome is counted, except a later body mismatch
    /// ([`count_refusal`]).
    pub fn verify(&self, r: &Request, replay: &ReplayCache) -> Result<Verified<'_>, Refusal> {
        let out = self.check(r, replay);
        match &out {
            Ok(_) => count("ok"),
            Err(e) => count(e.result()),
        }
        out
    }

    fn check(&self, r: &Request, replay: &ReplayCache) -> Result<Verified<'_>, Refusal> {
        let p = parse(r.authorization)?;
        let cred = self.by_key.get(p.key_id).ok_or(Refusal::UnknownKey)?;
        let signed = |h: &str| p.headers.iter().any(|x| x == h);
        if !signed("(request-target)") {
            return Err(Refusal::NotSigned(
                "the signature must cover (request-target)",
            ));
        }
        let dates: Vec<&str> = ["date", "x-date"]
            .into_iter()
            .filter(|h| signed(h))
            .collect();
        if dates.is_empty() {
            return Err(Refusal::NotSigned(
                "the signature must cover date or x-date",
            ));
        }
        if r.validate_body && !signed("digest") {
            return Err(Refusal::NotSigned(
                "this route checks bodies: the signature must cover digest",
            ));
        }
        // The date first, so an old capture is refused before any HMAC.
        let mut oldest = i64::MAX;
        for d in dates {
            let v = (r.value_of)(d).ok_or(Refusal::Stale)?;
            if !date_fresh(&v, r.now, r.clock_skew_secs) {
                return Err(Refusal::Stale);
            }
            oldest = oldest.min(parse_http_date(v.trim()).unwrap_or(r.now));
        }
        let digest = if r.validate_body {
            let v = (r.value_of)("digest").ok_or(Refusal::BadDigest)?;
            Some(parse_digest(&v).ok_or(Refusal::BadDigest)?)
        } else {
            None
        };
        let text = signing_string(&p.headers, r.method, r.target, r.value_of)?;
        let sig = base64::engine::general_purpose::STANDARD
            .decode(p.signature)
            .map_err(|_| Refusal::Malformed("the signature is not base64"))?;
        let key = ring::hmac::Key::new(p.algorithm.ring(), &cred.secret);
        // Constant time.
        ring::hmac::verify(&key, text.as_bytes(), &sig).map_err(|_| Refusal::BadSignature)?;
        // Kept until the oldest signed date can no longer pass the check.
        let now = u64::try_from(r.now).unwrap_or(0);
        let until = u64::try_from(oldest)
            .unwrap_or(0)
            .saturating_add(r.clock_skew_secs)
            .saturating_add(1);
        replay.first_use(p.key_id, &sig, now, until, self.replay_max)?;
        Ok(Verified {
            consumer: &cred.consumer,
            digest,
        })
    }
}

/// Seconds since the epoch, now.
pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"0123456789abcdef0123456789abcdef";
    const NOW: i64 = 1_798_700_000;

    fn store() -> Store {
        let mut by_key = HashMap::new();
        by_key.insert(
            "ci".to_string(),
            Credential {
                consumer: Consumer {
                    name: "ci-bot".into(),
                    rate_limit: None,
                    routes: Vec::new(),
                    groups: vec!["deploy".into()],
                },
                secret: SECRET.to_vec(),
            },
        );
        Store {
            by_key,
            replay_max: 1000,
        }
    }

    /// Headers for a request signed at `at`, with `extra` headers.
    fn signed(
        alg: &str,
        list: &str,
        at: i64,
        body: Option<&[u8]>,
    ) -> (String, HashMap<String, String>) {
        let mut h = HashMap::new();
        h.insert("host".to_string(), "api.example.com".to_string());
        h.insert("date".to_string(), http_date(at));
        h.insert("x-date".to_string(), http_date(at));
        if let Some(b) = body {
            h.insert("digest".to_string(), digest_header(b));
        }
        let headers: Vec<String> = list.split(' ').map(str::to_string).collect();
        let text = signing_string(&headers, "POST", "/orders?x=1", &|n| h.get(n).cloned()).unwrap();
        let a = if alg == "hmac-sha512" {
            Algorithm::Sha512
        } else {
            Algorithm::Sha256
        };
        let auth = format!(
            "Signature keyId=\"ci\",algorithm=\"{alg}\",headers=\"{list}\",signature=\"{}\"",
            sign(a, SECRET, &text)
        );
        (auth, h)
    }

    fn check(
        s: &Store,
        cache: &ReplayCache,
        auth: &str,
        h: &HashMap<String, String>,
        validate_body: bool,
    ) -> Result<Option<[u8; 32]>, Refusal> {
        let value_of = |n: &str| h.get(n).cloned();
        s.verify(
            &Request {
                authorization: Some(auth.as_bytes()),
                method: "POST",
                target: "/orders?x=1",
                value_of: &value_of,
                clock_skew_secs: 300,
                validate_body,
                now: NOW,
            },
            cache,
        )
        .map(|v| {
            assert_eq!(v.consumer.name, "ci-bot");
            v.digest
        })
    }

    #[test]
    fn parses_signature_headers() {
        let p = parse(Some(
            b"Signature keyId=\"k 1\", algorithm=\"HMAC-SHA512\" ,headers=\"(request-target) Date\",signature=\"c2ln\"",
        ))
        .unwrap();
        assert_eq!(p.key_id, "k 1");
        assert_eq!(p.algorithm, Algorithm::Sha512);
        assert_eq!(p.headers, ["(request-target)", "date"]);
        assert_eq!(p.signature, "c2ln");
        // Scheme and names in any case; unknown parameters skipped.
        let p = parse(Some(
            b"signature KEYID=\"k\",created=\"1\",algorithm=\"hmac-sha256\",headers=\"date\",signature=\"x\"",
        ))
        .unwrap();
        assert_eq!(p.key_id, "k");

        assert_eq!(parse(None), Err(Refusal::Missing));
        assert_eq!(parse(Some(b"Basic abc")), Err(Refusal::Missing));
        for (bad, why) in [
            (&b"Signature keyId=k,algorithm=\"hmac-sha256\""[..], "quoted"),
            (b"Signature keyId=\"k", "not closed"),
            (b"Signature keyId", "no value"),
            (b"Signature keyId=\"a\" algorithm=\"b\"", "commas"),
            (
                b"Signature keyId=\"a\",keyId=\"b\",algorithm=\"hmac-sha256\",headers=\"date\",signature=\"x\"",
                "twice",
            ),
            (
                b"Signature algorithm=\"hmac-sha256\",headers=\"date\",signature=\"x\"",
                "no keyId",
            ),
            (
                b"Signature keyId=\"k\",algorithm=\"hmac-sha256\",headers=\"date\"",
                "no signature",
            ),
            (
                b"Signature keyId=\"k\",headers=\"date\",signature=\"x\"",
                "no algorithm",
            ),
            (
                b"Signature keyId=\"k\\\"\",algorithm=\"hmac-sha256\",headers=\"date\",signature=\"x\"",
                "backslashes",
            ),
            (
                b"Signature keyId=\"k\",algorithm=\"hmac-sha256\",headers=\"(created) date\",signature=\"x\"",
                "pseudo-header",
            ),
            (
                b"Signature keyId=\"k\",algorithm=\"hmac-sha256\",headers=\"date Date\",signature=\"x\"",
                "twice",
            ),
        ] {
            match parse(Some(bad)) {
                Err(Refusal::Malformed(m)) => assert!(m.contains(why), "{m}"),
                other => panic!("{}: {other:?}", String::from_utf8_lossy(bad)),
            }
        }
        // hmac-sha1 is refused by name; other algorithms as unknown.
        for (alg, why) in [("hmac-sha1", "hmac-sha1"), ("rsa-sha256", "unknown")] {
            let h = format!(
                "Signature keyId=\"k\",algorithm=\"{alg}\",headers=\"date\",signature=\"x\""
            );
            match parse(Some(h.as_bytes())) {
                Err(Refusal::Algorithm(m)) => assert!(m.contains(why), "{m}"),
                other => panic!("{alg}: {other:?}"),
            }
        }
        assert!(matches!(
            parse(Some(
                b"Signature keyId=\"k\",algorithm=\"hmac-sha256\",signature=\"x\""
            )),
            Err(Refusal::NotSigned(_))
        ));
    }

    #[test]
    fn builds_the_signing_string() {
        let headers: Vec<String> = ["(request-target)", "host", "date", "x-multi"]
            .map(str::to_string)
            .to_vec();
        let text = signing_string(&headers, "GET", "/a/b?c=1", &|n| match n {
            "host" => Some("example.com".into()),
            "date" => Some(" Tue, 07 Jun 2014 20:51:35 GMT ".into()),
            "x-multi" => Some("a, b".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            text,
            "(request-target): get /a/b?c=1\nhost: example.com\ndate: Tue, 07 Jun 2014 20:51:35 GMT\nx-multi: a, b"
        );
        assert_eq!(
            signing_string(&["x-gone".to_string()], "GET", "/", &|_| None),
            Err(Refusal::HeaderMissing)
        );
    }

    #[test]
    fn reads_http_dates() {
        assert_eq!(
            parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(784_111_777)
        );
        for t in [0, 951_782_400, NOW, 4_102_444_800] {
            assert_eq!(parse_http_date(&http_date(t)), Some(t), "{}", http_date(t));
        }
        for bad in [
            "",
            "Sunday, 06-Nov-94 08:49:37 GMT",
            "Sun Nov  6 08:49:37 1994",
            "Sun, 06 Nov 1994 08:49:37 UTC",
            "Sun, 06 Nov 1994 8:49:37 GMT",
            "Sun, 32 Nov 1994 08:49:37 GMT",
            "Sun, 06 Nov 1994 24:00:00 GMT",
            "Sun, 06 Foo 1994 08:49:37 GMT",
            "Sun, 06 Nov 1994 08:49:37 GMT extra",
        ] {
            assert_eq!(parse_http_date(bad), None, "{bad}");
        }
        assert!(date_fresh(&http_date(NOW - 300), NOW, 300));
        assert!(date_fresh(&http_date(NOW + 300), NOW, 300));
        assert!(!date_fresh(&http_date(NOW - 301), NOW, 300));
        assert!(!date_fresh(&http_date(NOW + 301), NOW, 300));
        assert!(!date_fresh("yesterday", NOW, 300));
    }

    #[test]
    fn reads_digests() {
        let d = digest_header(b"{}");
        assert_eq!(parse_digest(&d), Some(body_digest(b"{}")));
        let both = format!("SHA-512=abc, {}", d.replace("SHA-256", "sha-256"));
        assert_eq!(parse_digest(&both), Some(body_digest(b"{}")));
        assert_eq!(parse_digest("SHA-256=bm90IDMyIGJ5dGVz"), None);
        assert_eq!(parse_digest("MD5=abc"), None);
        assert_eq!(parse_digest("SHA-256=!!"), None);
    }

    #[test]
    fn verifies_signatures() {
        let s = store();
        let cache = ReplayCache::new();
        let list = "(request-target) host date";
        for alg in ["hmac-sha256", "hmac-sha512"] {
            let (auth, h) = signed(alg, list, NOW - 10, None);
            assert_eq!(check(&s, &cache, &auth, &h, false), Ok(None), "{alg}");
        }
        // x-date counts as the date.
        let (auth, h) = signed("hmac-sha256", "(request-target) x-date", NOW, None);
        assert_eq!(check(&s, &cache, &auth, &h, false), Ok(None));

        // A changed header, path or key breaks it.
        let (auth, mut h) = signed("hmac-sha256", list, NOW, None);
        h.insert("host".into(), "evil.example.com".into());
        assert_eq!(
            check(&s, &cache, &auth, &h, false),
            Err(Refusal::BadSignature)
        );
        let (auth, h) = signed("hmac-sha256", list, NOW + 1, None);
        let other = auth.replace("keyId=\"ci\"", "keyId=\"nope\"");
        assert_eq!(
            check(&s, &cache, &other, &h, false),
            Err(Refusal::UnknownKey)
        );
        let flipped = auth.replace("signature=\"", "signature=\"AAAA");
        assert!(check(&s, &cache, &flipped, &h, false).is_err());

        // (request-target) and a date must be signed.
        let (auth, h) = signed("hmac-sha256", "host date", NOW, None);
        assert!(matches!(
            check(&s, &cache, &auth, &h, false),
            Err(Refusal::NotSigned(_))
        ));
        let (auth, h) = signed("hmac-sha256", "(request-target) host", NOW, None);
        assert!(matches!(
            check(&s, &cache, &auth, &h, false),
            Err(Refusal::NotSigned(_))
        ));
        // A signed header the request lacks.
        let (auth, mut h) = signed("hmac-sha256", list, NOW + 2, None);
        h.remove("host");
        assert_eq!(
            check(&s, &cache, &auth, &h, false),
            Err(Refusal::HeaderMissing)
        );
    }

    #[test]
    fn refuses_stale_dates() {
        let s = store();
        let cache = ReplayCache::new();
        let list = "(request-target) date";
        for at in [NOW - 301, NOW + 301, NOW - 86_400] {
            let (auth, h) = signed("hmac-sha256", list, at, None);
            assert_eq!(
                check(&s, &cache, &auth, &h, false),
                Err(Refusal::Stale),
                "{at}"
            );
        }
        let (auth, mut h) = signed("hmac-sha256", list, NOW, None);
        h.insert("date".into(), "not a date".into());
        assert_eq!(check(&s, &cache, &auth, &h, false), Err(Refusal::Stale));
        // Stale ones are not remembered.
        assert!(cache.is_empty());
    }

    #[test]
    fn digests_must_be_signed_when_bodies_are_checked() {
        let s = store();
        let cache = ReplayCache::new();
        let (auth, h) = signed("hmac-sha256", "(request-target) date", NOW, Some(b"{}"));
        assert!(matches!(
            check(&s, &cache, &auth, &h, true),
            Err(Refusal::NotSigned(_))
        ));
        let (auth, h) = signed(
            "hmac-sha256",
            "(request-target) date digest",
            NOW,
            Some(b"{}"),
        );
        assert_eq!(
            check(&s, &cache, &auth, &h, true),
            Ok(Some(body_digest(b"{}")))
        );
        // A digest that is not SHA-256=<base64> is refused even if signed.
        let mut h2 = h.clone();
        h2.insert("digest".into(), "MD5=abc".into());
        let text = signing_string(
            &["(request-target)".into(), "date".into(), "digest".into()],
            "POST",
            "/orders?x=1",
            &|n| h2.get(n).cloned(),
        )
        .unwrap();
        let auth = format!(
            "Signature keyId=\"ci\",algorithm=\"hmac-sha256\",headers=\"(request-target) date digest\",signature=\"{}\"",
            sign(Algorithm::Sha256, SECRET, &text)
        );
        assert_eq!(check(&s, &cache, &auth, &h2, true), Err(Refusal::BadDigest));
    }

    #[test]
    fn refuses_replays_within_the_window() {
        let s = store();
        let cache = ReplayCache::new();
        let (auth, h) = signed("hmac-sha256", "(request-target) date", NOW, None);
        assert_eq!(check(&s, &cache, &auth, &h, false), Ok(None));
        assert_eq!(check(&s, &cache, &auth, &h, false), Err(Refusal::Replayed));
        assert_eq!(cache.len(), 1);

        // Past the window the date is stale anyway; the entry may go.
        let c = ReplayCache::new();
        assert_eq!(c.first_use("k", b"sig", 100, 200, 10), Ok(()));
        assert_eq!(
            c.first_use("k", b"sig", 199, 200, 10),
            Err(Refusal::Replayed)
        );
        assert_eq!(c.first_use("k", b"sig", 200, 300, 10), Ok(()));
        // The same signature bytes under another key id are another entry.
        assert_eq!(c.first_use("j", b"sig", 200, 300, 10), Ok(()));
    }

    #[test]
    fn replay_cache_is_bounded() {
        let c = ReplayCache::new();
        for i in 0..3u8 {
            assert_eq!(c.first_use("k", &[i], 1000, 1100, 3), Ok(()));
        }
        // Full of live entries: refused, not forgotten.
        assert_eq!(c.first_use("k", &[9], 1000, 1100, 3), Err(Refusal::Busy));
        assert_eq!(
            c.first_use("k", &[0], 1000, 1100, 3),
            Err(Refusal::Replayed)
        );
        // Once they expire, a full cache makes room within one check per
        // shard (each check sweeps its own shard and the next), failing
        // closed until then.
        let tries = (1..=REPLAY_SHARDS)
            .find(|_| c.first_use("k", &[9], 1100, 1200, 3).is_ok())
            .expect("room within one check per shard");
        assert!(tries <= REPLAY_SHARDS);
        assert!(c.len() <= 3, "{}", c.len());
        assert_eq!(
            c.first_use("k", &[9], 1100, 1200, 3),
            Err(Refusal::Replayed)
        );
        // In a cache that is not full, one shard a second: all of them
        // within a shard count of seconds.
        let c = ReplayCache::new();
        for i in 0..200u8 {
            assert_eq!(c.first_use("k", &[i], 1000, 1100, 1000), Ok(()));
        }
        for t in 0..REPLAY_SHARDS as u64 {
            assert_eq!(c.first_use("k", &[255], 1100 + t, 1100 + t, 1000), Ok(()));
        }
        assert!(c.len() <= 1, "{}", c.len());
    }

    #[test]
    fn checks_credentials_config() {
        let cred = |name: &str, key: &str| HmacCredentialConfig {
            name: name.into(),
            key_id: key.into(),
            secret_file: "/run/secrets/ci".into(),
            routes: Vec::new(),
            rate_limit: None,
            groups: Vec::new(),
        };
        let routes = std::collections::HashSet::from(["r"]);
        assert!(check_config(&[cred("a", "k1"), cred("a", "k2")], None, &routes).is_ok());
        let e = check_config(&[cred("a", "k1"), cred("b", "k1")], None, &routes).unwrap_err();
        assert!(e.contains("used twice"), "{e}");
        let e = check_config(&[cred("a b", "k")], None, &routes).unwrap_err();
        assert!(e.contains("name"), "{e}");
        let e = check_config(&[cred("a", "k\"")], None, &routes).unwrap_err();
        assert!(e.contains("key_id"), "{e}");
        let mut c = cred("a", "k");
        c.secret_file.clear();
        let e = check_config(&[c], None, &routes).unwrap_err();
        assert!(e.contains("needs secret_file"), "{e}");
        let mut c = cred("a", "k");
        c.routes = vec!["nope".into()];
        let e = check_config(&[c], None, &routes).unwrap_err();
        assert!(e.contains("unknown route"), "{e}");
        let g = HmacAuthConfig {
            clock_skew_secs: 0,
            ..HmacAuthConfig::default()
        };
        assert!(check_config(&[], Some(&g), &routes).is_err());
    }
}
