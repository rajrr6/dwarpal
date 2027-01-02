// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! API key, client certificate and HTTP Basic authentication, and the
//! consumer groups routes allow or deny.
//!
//! Keys are kept only as SHA-256 hashes, and Basic passwords only as salted
//! PBKDF2-HMAC-SHA256 hashes, so the config file and memory never hold a
//! usable secret.

use crate::config::{ApiKeyConfig, BasicAuthUserConfig, RateLimitConfig};
use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// A caller that presented a valid key.
#[derive(Debug, Clone, PartialEq)]
pub struct Consumer {
    pub name: String,
    pub rate_limit: Option<RateLimitConfig>,
    /// Route names this consumer may call; empty means all.
    pub routes: Vec<String>,
    /// Consumer groups, for routes' `allow_groups` and `deny_groups`.
    pub groups: Vec<String>,
}

impl Consumer {
    pub fn may_call(&self, route: &str) -> bool {
        self.routes.is_empty() || self.routes.iter().any(|r| r == route)
    }
}

// ---- consumer groups -------------------------------------------------------

/// Why a consumer's groups keep it off a route, for the 403 message.
pub const IN_DENIED_GROUP: &str = "this consumer is in a group this route denies";
pub const NOT_IN_ALLOWED_GROUP: &str = "this consumer is in no group this route allows";

/// Requests refused by a route's `allow_groups` or `deny_groups`, for
/// `dwarpal_group_denied_total`.
static GROUP_DENIED: AtomicU64 = AtomicU64::new(0);

/// Why a consumer's groups keep it off a route, if they do: `deny` is
/// checked first, then `allow` (empty: every consumer). Counts nothing.
pub fn group_refusal(groups: &[String], allow: &[String], deny: &[String]) -> Option<&'static str> {
    if groups.iter().any(|g| deny.contains(g)) {
        Some(IN_DENIED_GROUP)
    } else if !allow.is_empty() && !groups.iter().any(|g| allow.contains(g)) {
        Some(NOT_IN_ALLOWED_GROUP)
    } else {
        None
    }
}

/// As [`group_refusal`], for a request: a refusal is counted for
/// `dwarpal_group_denied_total`. Routes with neither list pass at once.
pub fn check_groups(
    groups: &[String],
    allow: &[String],
    deny: &[String],
) -> Result<(), &'static str> {
    if allow.is_empty() && deny.is_empty() {
        return Ok(());
    }
    match group_refusal(groups, allow, deny) {
        None => Ok(()),
        Some(why) => {
            GROUP_DENIED.fetch_add(1, Ordering::Relaxed);
            Err(why)
        }
    }
}

/// Requests refused so far by group lists, since the gateway started.
pub fn group_denied_total() -> u64 {
    GROUP_DENIED.load(Ordering::Relaxed)
}

pub struct KeyStore {
    /// By the key's SHA-256. Looking a presented key up by its hash leaks
    /// nothing about any stored key through timing: the hash of a guess
    /// says nothing about the keys whose hashes are near it.
    by_hash: std::collections::HashMap<[u8; 32], Consumer>,
}

pub fn hash_key(key: &str) -> [u8; 32] {
    Sha256::digest(key.as_bytes()).into()
}

/// A new random key or admin token: `dwp_` and 64 hex characters
/// (256 random bits).
pub fn generate_key() -> Result<String, getrandom::Error> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b)?;
    Ok(format!("dwp_{}", hex::encode(b)))
}

pub fn hash_key_hex(key: &str) -> String {
    hex::encode(hash_key(key))
}

impl KeyStore {
    /// Expects keys already checked by `Config::validate`.
    pub fn new(keys: &[ApiKeyConfig]) -> KeyStore {
        let by_hash = keys
            .iter()
            .filter_map(|k| {
                let bytes = hex::decode(k.key_sha256.to_ascii_lowercase()).ok()?;
                let hash: [u8; 32] = bytes.try_into().ok()?;
                Some((
                    hash,
                    Consumer {
                        name: k.name.clone(),
                        rate_limit: k.rate_limit,
                        routes: k.routes.clone(),
                        groups: k.groups.clone(),
                    },
                ))
            })
            .collect();
        KeyStore { by_hash }
    }

    /// Looks a presented key up, in the same time however many keys there
    /// are. (It used to compare every entry in constant time, which took
    /// 11 times as long with 5,000 keys; bench/load/extra.py.)
    pub fn authenticate(&self, presented: &str) -> Option<&Consumer> {
        if presented.is_empty() {
            return None;
        }
        self.by_hash.get(&hash_key(presented))
    }
}

/// Clients known by their certificate's SHA-256, for `auth = "mtls"`.
pub struct CertStore {
    by_print: std::collections::HashMap<[u8; 32], Consumer>,
}

impl CertStore {
    /// Expects certificates already checked by `Config::validate`.
    pub fn new(certs: &[crate::config::ClientCertConfig]) -> CertStore {
        let by_print = certs
            .iter()
            .filter_map(|c| {
                let hex_print = c.cert_sha256.to_ascii_lowercase().replace(':', "");
                let print: [u8; 32] = hex::decode(hex_print).ok()?.try_into().ok()?;
                Some((
                    print,
                    Consumer {
                        name: c.name.clone(),
                        rate_limit: c.rate_limit,
                        routes: c.routes.clone(),
                        groups: c.groups.clone(),
                    },
                ))
            })
            .collect();
        CertStore { by_print }
    }

    /// The client whose verified leaf certificate has this SHA-256.
    pub fn find(&self, print: Option<&[u8]>) -> Option<&Consumer> {
        let print: [u8; 32] = print?.try_into().ok()?;
        self.by_print.get(&print)
    }
}

/// SHA-256 of a certificate's DER bytes.
pub fn cert_print(der: &[u8]) -> [u8; 32] {
    Sha256::digest(der).into()
}

// ---- HTTP Basic -------------------------------------------------------------

/// The password hash scheme: PBKDF2 with HMAC-SHA256, written as a PHC
/// string, `$pbkdf2-sha256$i=<iterations>$<salt>$<hash>` (base64, no
/// padding). Hashes from Python's passlib, `$pbkdf2-sha256$<iterations>$...`
/// with `.` for `+`, read as well.
pub const PASSWORD_SCHEME: &str = "pbkdf2-sha256";
/// Iterations `dwarpal hash-password` uses by default: OWASP's advice for
/// PBKDF2-HMAC-SHA256.
pub const DEFAULT_ITERATIONS: u32 = 600_000;
/// Fewest iterations a configured hash may have.
pub const MIN_ITERATIONS: u32 = 10_000;
/// Most: past this one check takes seconds of CPU.
pub const MAX_ITERATIONS: u32 = 10_000_000;
/// How long a password that checked out is trusted again without running
/// the slow hash.
pub const BASIC_CACHE_TTL: Duration = Duration::from_secs(60);
/// Most credentials kept as checked at once.
pub const BASIC_CACHE_MAX: usize = 10_000;
/// How long a request waits for a free slot to run the slow hash before
/// it gets 503.
const BASIC_WAIT: Duration = Duration::from_secs(2);
/// The longest `Authorization` value looked at, in bytes.
const MAX_BASIC_HEADER: usize = 4096;

/// Base64 as RFC 7617 clients write it, with or without the padding.
const BASIC_B64: base64::engine::GeneralPurpose = base64::engine::GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    base64::engine::GeneralPurposeConfig::new()
        .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
);

/// A parsed password hash.
#[derive(Clone, PartialEq, Eq)]
pub struct PasswordHash {
    iterations: NonZeroU32,
    salt: Vec<u8>,
    hash: Vec<u8>,
}

impl std::fmt::Debug for PasswordHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PasswordHash")
            .field("iterations", &self.iterations)
            .finish_non_exhaustive()
    }
}

impl PasswordHash {
    /// Reads a hash string; the error says what is wrong with it, for
    /// `Config::validate`.
    pub fn parse(s: &str) -> Result<PasswordHash, String> {
        let parts: Vec<&str> = s.split('$').collect();
        let [empty, scheme, rounds, salt, hash] = parts[..] else {
            return Err(format!(
                "must look like ${PASSWORD_SCHEME}$i=<iterations>$<salt>$<hash>; make one with `dwarpal hash-password`"
            ));
        };
        if !empty.is_empty() || scheme != PASSWORD_SCHEME {
            return Err(format!(
                "must be a {PASSWORD_SCHEME} hash; make one with `dwarpal hash-password`"
            ));
        }
        let iterations: u32 = rounds
            .strip_prefix("i=")
            .unwrap_or(rounds)
            .parse()
            .map_err(|_| "has an unreadable iteration count".to_string())?;
        if !(MIN_ITERATIONS..=MAX_ITERATIONS).contains(&iterations) {
            return Err(format!(
                "iterations must be {MIN_ITERATIONS} to {MAX_ITERATIONS}"
            ));
        }
        let b64 = |v: &str, what: &str| {
            base64::engine::general_purpose::STANDARD_NO_PAD
                .decode(v.replace('.', "+").trim_end_matches('='))
                .map_err(|_| format!("has a {what} that is not base64"))
        };
        let salt = b64(salt, "salt")?;
        let hash = b64(hash, "hash")?;
        if !(8..=64).contains(&salt.len()) {
            return Err("salt must be 8 to 64 bytes".into());
        }
        if !(16..=64).contains(&hash.len()) {
            return Err("hash must be 16 to 64 bytes".into());
        }
        Ok(PasswordHash {
            iterations: NonZeroU32::new(iterations).expect("checked above"),
            salt,
            hash,
        })
    }

    /// Checks a password, comparing in constant time.
    pub fn verify(&self, password: &[u8]) -> bool {
        ring::pbkdf2::verify(
            ring::pbkdf2::PBKDF2_HMAC_SHA256,
            self.iterations,
            &self.salt,
            password,
            &self.hash,
        )
        .is_ok()
    }

    pub fn iterations(&self) -> u32 {
        self.iterations.get()
    }
}

/// Hashes a password with the salt and iterations given, for `dwarpal
/// hash-password` (with a random salt) and tests.
pub fn hash_password_with(password: &str, salt: &[u8], iterations: u32) -> String {
    let mut out = [0u8; 32];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(iterations.max(1)).expect("at least 1"),
        salt,
        password.as_bytes(),
        &mut out,
    );
    let b64 = base64::engine::general_purpose::STANDARD_NO_PAD;
    format!(
        "${PASSWORD_SCHEME}$i={iterations}${}${}",
        b64.encode(salt),
        b64.encode(out)
    )
}

/// What was wrong with a request's Basic credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BasicRefusal {
    /// No `Authorization` header, or one of another scheme.
    Missing,
    /// A Basic header that does not decode to `user:password`.
    Malformed(&'static str),
    /// An unknown user or a wrong password.
    Wrong,
    /// Too many passwords being checked at once.
    Busy,
}

impl BasicRefusal {
    pub fn message(self) -> &'static str {
        match self {
            BasicRefusal::Missing => "this route needs a user name and password (HTTP Basic)",
            BasicRefusal::Malformed(m) => m,
            BasicRefusal::Wrong => "wrong user name or password",
            BasicRefusal::Busy => "too many sign-ins are being checked; try again shortly",
        }
    }
}

/// `user:password` from a Basic `Authorization` header. The decoded bytes
/// are wiped when it is dropped.
pub struct BasicCredential {
    decoded: Vec<u8>,
    colon: usize,
}

impl std::fmt::Debug for BasicCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BasicCredential")
            .field("user", &self.user())
            .finish_non_exhaustive()
    }
}

impl BasicCredential {
    pub fn user(&self) -> &str {
        // Checked to be UTF-8 when parsed; the colon is ASCII.
        std::str::from_utf8(&self.decoded[..self.colon]).unwrap_or("")
    }

    pub fn password(&self) -> &[u8] {
        &self.decoded[self.colon + 1..]
    }
}

impl Drop for BasicCredential {
    fn drop(&mut self) {
        self.decoded.fill(0);
        std::hint::black_box(&self.decoded);
    }
}

/// Reads an `Authorization: Basic <base64(user:password)>` header (RFC
/// 7617). The user is everything before the first colon, so a password may
/// hold colons; both must be UTF-8.
pub fn parse_basic(header: Option<&[u8]>) -> Result<BasicCredential, BasicRefusal> {
    let h = header.map(<[u8]>::trim_ascii).unwrap_or_default();
    let Some(sp) = h.iter().position(|&b| b == b' ' || b == b'\t') else {
        return Err(BasicRefusal::Missing);
    };
    if !h[..sp].eq_ignore_ascii_case(b"basic") {
        return Err(BasicRefusal::Missing);
    }
    let token = h[sp..].trim_ascii();
    if token.is_empty() {
        return Err(BasicRefusal::Malformed("the Basic credentials are empty"));
    }
    if token.len() > MAX_BASIC_HEADER {
        return Err(BasicRefusal::Malformed(
            "the Basic credentials are too long",
        ));
    }
    let decoded = BASIC_B64
        .decode(token)
        .map_err(|_| BasicRefusal::Malformed("the Basic credentials are not valid base64"))?;
    let mut cred = BasicCredential { colon: 0, decoded };
    if std::str::from_utf8(&cred.decoded).is_err() {
        return Err(BasicRefusal::Malformed(
            "the Basic credentials are not UTF-8",
        ));
    }
    let Some(colon) = cred.decoded.iter().position(|&b| b == b':') else {
        return Err(BasicRefusal::Malformed(
            "the Basic credentials have no colon between user and password",
        ));
    };
    if colon == 0 {
        return Err(BasicRefusal::Malformed(
            "the Basic credentials have no user name",
        ));
    }
    cred.colon = colon;
    Ok(cred)
}

/// Outcomes of Basic sign-ins since the gateway started, for
/// `dwarpal_basic_auth_total`.
static BASIC_COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
const BASIC_RESULTS: [&str; 6] = [
    "cached",
    "verified",
    "wrong",
    "missing",
    "malformed",
    "busy",
];

fn count_basic(i: usize) {
    BASIC_COUNTS[i].fetch_add(1, Ordering::Relaxed);
}

/// Basic sign-ins by result: `cached` (a password that checked out
/// recently), `verified` (checked with the slow hash), `wrong`, `missing`,
/// `malformed` and `busy`.
pub fn basic_auth_counts() -> Vec<(&'static str, u64)> {
    BASIC_RESULTS
        .iter()
        .zip(&BASIC_COUNTS)
        .map(|(r, n)| (*r, n.load(Ordering::Relaxed)))
        .collect()
}

/// Bounds how many slow hashes run at once across the whole gateway, so a
/// flood of wrong passwords takes a few cores at most, not all of them.
fn hash_slots() -> &'static tokio::sync::Semaphore {
    static SLOTS: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SLOTS.get_or_init(|| tokio::sync::Semaphore::new(hash_slots_total()))
}

/// Slow hashes under way (or waiting for a slot) per client address. When
/// every slot is busy, a client that already has [`per_client_slots`]
/// checks under way does not join the queue: it takes a slot only when one
/// is free with nobody queued (see [`take_slot`]), so one client
/// flooding wrong passwords can't keep the others waiting.
fn client_checks() -> &'static dashmap::DashMap<String, usize> {
    static CHECKS: std::sync::OnceLock<dashmap::DashMap<String, usize>> =
        std::sync::OnceLock::new();
    CHECKS.get_or_init(dashmap::DashMap::new)
}

/// How many checks one client address may have under way before it must
/// find a slot free: half the slots, at least one.
fn per_client_slots() -> usize {
    (hash_slots_total() / 2).max(1)
}

fn hash_slots_total() -> usize {
    let n = std::thread::available_parallelism().map_or(1, |n| n.get());
    (n / 2).clamp(1, 16)
}

/// How often a client over its share first looks for a free slot; the
/// wait doubles after each miss, up to [`LOW_PRIORITY_POLL_MAX`].
const LOW_PRIORITY_POLL: Duration = Duration::from_millis(5);
const LOW_PRIORITY_POLL_MAX: Duration = Duration::from_millis(50);

/// A slot from `slots` within `wait`. A client under its share queues
/// for one, first come, first served. One over its share (`low`) takes a
/// slot only when it finds one free with nobody queued: tokio's semaphore
/// hands a freed slot to the queue first, so `try_acquire` only succeeds
/// then.
async fn take_slot(
    slots: &tokio::sync::Semaphore,
    low: bool,
    wait: Duration,
) -> Option<tokio::sync::SemaphorePermit<'_>> {
    if let Ok(slot) = slots.try_acquire() {
        return Some(slot);
    }
    if !low {
        return tokio::time::timeout(wait, slots.acquire()).await.ok()?.ok();
    }
    let until = Instant::now() + wait;
    let mut poll = LOW_PRIORITY_POLL;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        tokio::time::sleep(poll.min(left)).await;
        poll = (poll * 2).min(LOW_PRIORITY_POLL_MAX);
        if let Ok(slot) = slots.try_acquire() {
            return Some(slot);
        }
    }
}

/// One client's place in [`client_checks`], given back when dropped.
struct ClientCheck(String);

impl ClientCheck {
    /// Counts a check for `client`; also returns how many it had before.
    fn enter(client: &str) -> (ClientCheck, usize) {
        let mut n = client_checks().entry(client.to_string()).or_insert(0);
        let before = *n;
        *n += 1;
        (ClientCheck(client.to_string()), before)
    }
}

impl Drop for ClientCheck {
    fn drop(&mut self) {
        client_checks().remove_if_mut(&self.0, |_, n| {
            *n = n.saturating_sub(1);
            *n == 0
        });
    }
}

struct BasicUser {
    consumer: Consumer,
    hash: Arc<PasswordHash>,
}

/// The `[[basic_auth_user]]`s, with a short cache of passwords that
/// checked out.
pub struct BasicStore {
    users: HashMap<String, BasicUser>,
    /// Checked for an unknown user, so a wrong name takes as long as a
    /// wrong password and does not show which names exist. It has the
    /// iteration count most users have (the higher on a tie): a user
    /// whose hash has another count takes a different time, so with mixed
    /// counts such a name can be told apart. Hash every password with the
    /// same count (as `dwarpal hash-password` does by default) to avoid it.
    dummy: Option<Arc<PasswordHash>>,
    /// Credentials that checked out, until when, by an HMAC of
    /// `user:password` under a key made for this store: memory never holds
    /// something a password can be guessed from offline.
    cache: dashmap::DashMap<[u8; 32], Instant>,
    cache_key: ring::hmac::Key,
}

impl BasicStore {
    /// Expects users already checked by `Config::validate`; a hash that
    /// does not parse leaves its user out.
    pub fn new(users: &[BasicAuthUserConfig]) -> BasicStore {
        let users: HashMap<String, BasicUser> = users
            .iter()
            .filter_map(|u| {
                let hash = PasswordHash::parse(&u.password_hash).ok()?;
                Some((
                    u.name.clone(),
                    BasicUser {
                        consumer: Consumer {
                            name: u.name.clone(),
                            rate_limit: u.rate_limit,
                            routes: u.routes.clone(),
                            groups: u.groups.clone(),
                        },
                        hash: Arc::new(hash),
                    },
                ))
            })
            .collect();
        let mut secret = [0u8; 64];
        // Without a random source the store still works; the cache key and
        // the dummy salt are just less secret.
        let _ = getrandom::fill(&mut secret);
        let mut counts: HashMap<NonZeroU32, usize> = HashMap::new();
        for u in users.values() {
            *counts.entry(u.hash.iterations).or_default() += 1;
        }
        let dummy = counts
            .into_iter()
            .max_by_key(|&(iterations, n)| (n, iterations))
            .map(|(iterations, _)| {
                Arc::new(PasswordHash {
                    iterations,
                    salt: secret[32..48].to_vec(),
                    hash: secret[48..].to_vec(),
                })
            });
        BasicStore {
            users,
            dummy,
            cache: dashmap::DashMap::new(),
            cache_key: ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &secret[..32]),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.users.is_empty()
    }

    /// Credentials kept as checked now.
    pub fn cached(&self) -> usize {
        self.cache.len()
    }

    /// Reads and checks a request's `Authorization` header. A password
    /// that checked out in the last minute is trusted at once; otherwise
    /// the slow hash runs on a blocking thread, a few at a time. `client`
    /// gives the client's address as rate limits key it, worked out only
    /// on a cache miss: when every slot is busy, a client that already has
    /// its share of checks under way waits behind the other clients.
    pub async fn authenticate(
        &self,
        header: Option<&[u8]>,
        client: &(dyn Fn() -> String + Sync),
    ) -> Result<&Consumer, BasicRefusal> {
        let cred = match parse_basic(header) {
            Ok(c) => c,
            Err(e) => {
                count_basic(if e == BasicRefusal::Missing { 3 } else { 4 });
                return Err(e);
            }
        };
        let r = self.check(cred, client).await;
        count_basic(match r {
            Ok((_, true)) => 0,
            Ok((_, false)) => 1,
            Err(BasicRefusal::Busy) => 5,
            Err(_) => 2,
        });
        r.map(|(c, _)| c)
    }

    /// The consumer, and whether the cache vouched for it.
    async fn check(
        &self,
        cred: BasicCredential,
        client: &(dyn Fn() -> String + Sync),
    ) -> Result<(&Consumer, bool), BasicRefusal> {
        let tag = ring::hmac::sign(&self.cache_key, &cred.decoded);
        let key: [u8; 32] = tag.as_ref().try_into().expect("SHA-256 tag");
        let user = self.users.get(cred.user());
        let now = Instant::now();
        if let Some(u) = user {
            match self.cache.get(&key).map(|e| *e) {
                Some(until) if until > now => return Ok((&u.consumer, true)),
                Some(_) => {
                    self.cache.remove(&key);
                }
                None => {}
            }
        }
        let Some(hash) = user.map(|u| &u.hash).or(self.dummy.as_ref()).cloned() else {
            return Err(BasicRefusal::Wrong);
        };
        // A client that already has its share under way waits behind the
        // others, so one client flooding guesses can't keep them waiting,
        // while a busy client (or many behind one proxy) still gets every
        // slot the others leave.
        let (mine, before) = ClientCheck::enter(&client());
        let slot = take_slot(hash_slots(), before >= per_client_slots(), BASIC_WAIT)
            .await
            .ok_or(BasicRefusal::Busy)?;
        // The slot goes with the hash: if this request is dropped while
        // the hash runs, the slot (and the client's place) stays taken
        // until the hash ends.
        let ok = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            let _mine = mine;
            hash.verify(cred.password())
        })
        .await
        .unwrap_or(false);
        match user {
            Some(u) if ok => {
                self.remember(key, Instant::now());
                Ok((&u.consumer, false))
            }
            _ => Err(BasicRefusal::Wrong),
        }
    }

    fn remember(&self, key: [u8; 32], now: Instant) {
        if self.cache.len() >= BASIC_CACHE_MAX {
            self.cache.retain(|_, until| *until > now);
            if self.cache.len() >= BASIC_CACHE_MAX {
                // Full of live entries: this one is checked again next time.
                return;
            }
        }
        self.cache.insert(key, now + BASIC_CACHE_TTL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> KeyStore {
        KeyStore::new(&[
            ApiKeyConfig {
                name: "alice".into(),
                key_sha256: hash_key_hex("alice-secret").to_ascii_uppercase(),
                rate_limit: None,
                routes: vec![],
                groups: vec![],
            },
            ApiKeyConfig {
                name: "bob".into(),
                key_sha256: hash_key_hex("bob-secret"),
                rate_limit: None,
                routes: vec!["orders".into()],
                groups: vec![],
            },
        ])
    }

    #[test]
    fn accepts_known_keys_only() {
        let s = store();
        assert_eq!(s.authenticate("alice-secret").unwrap().name, "alice");
        assert_eq!(s.authenticate("bob-secret").unwrap().name, "bob");
        assert!(s.authenticate("alice-secreT").is_none());
        assert!(s.authenticate("").is_none());
    }

    #[test]
    fn route_scoping() {
        let s = store();
        assert!(s.authenticate("alice-secret").unwrap().may_call("anything"));
        let bob = s.authenticate("bob-secret").unwrap();
        assert!(bob.may_call("orders"));
        assert!(!bob.may_call("users"));
    }

    #[test]
    fn hash_is_sha256_hex() {
        assert_eq!(
            hash_key_hex("foo"),
            "2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae"
        );
    }

    // ---- groups ----

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn groups_deny_first_then_allow() {
        let none: Vec<String> = Vec::new();
        let staff = names(&["staff", "eu"]);
        // No lists: everyone, even with no groups.
        assert_eq!(group_refusal(&none, &none, &none), None);
        assert!(check_groups(&none, &none, &none).is_ok());
        // Allow lists need one match.
        assert_eq!(group_refusal(&staff, &names(&["eu"]), &none), None);
        assert_eq!(
            group_refusal(&staff, &names(&["us"]), &none),
            Some(NOT_IN_ALLOWED_GROUP)
        );
        assert_eq!(
            group_refusal(&none, &names(&["eu"]), &none),
            Some(NOT_IN_ALLOWED_GROUP)
        );
        // Deny wins over allow.
        assert_eq!(
            group_refusal(&staff, &names(&["staff"]), &names(&["eu"])),
            Some(IN_DENIED_GROUP)
        );
        // A deny list alone lets everyone else in, groupless ones too.
        assert_eq!(group_refusal(&none, &none, &names(&["eu"])), None);
        assert_eq!(
            group_refusal(&staff, &none, &names(&["eu"])),
            Some(IN_DENIED_GROUP)
        );
        // Names match exactly.
        assert_eq!(
            group_refusal(&names(&["Staff"]), &names(&["staff"]), &none),
            Some(NOT_IN_ALLOWED_GROUP)
        );
        let before = group_denied_total();
        assert_eq!(
            check_groups(&staff, &none, &names(&["eu"])),
            Err(IN_DENIED_GROUP)
        );
        assert!(group_denied_total() > before);
    }

    // ---- Basic: header parsing ----

    fn b64(v: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(v)
    }

    fn basic(v: &[u8]) -> String {
        format!("Basic {}", b64(v))
    }

    #[test]
    fn parses_basic_headers() {
        let c = parse_basic(Some(basic(b"alice:s3cret").as_bytes())).unwrap();
        assert_eq!((c.user(), c.password()), ("alice", &b"s3cret"[..]));
        // Any case of the scheme, extra spaces, and no padding.
        let h = format!("bAsIc   {}  ", b64(b"bob:pw").trim_end_matches('='));
        let c = parse_basic(Some(h.as_bytes())).unwrap();
        assert_eq!((c.user(), c.password()), ("bob", &b"pw"[..]));
        // A password may hold colons; the user ends at the first.
        let c = parse_basic(Some(basic(b"carol:a:b::c").as_bytes())).unwrap();
        assert_eq!((c.user(), c.password()), ("carol", &b"a:b::c"[..]));
        // An empty password is a password (it will not match a hash).
        let c = parse_basic(Some(basic(b"dave:").as_bytes())).unwrap();
        assert_eq!((c.user(), c.password()), ("dave", &b""[..]));
        // UTF-8 passwords.
        let c = parse_basic(Some(basic("erin:pässwörd".as_bytes()).as_bytes())).unwrap();
        assert_eq!(c.password(), "pässwörd".as_bytes());
        assert!(!format!("{c:?}").contains("pässwörd"));
    }

    #[test]
    fn refuses_bad_basic_headers() {
        let p = |h: &[u8]| parse_basic(Some(h)).map(|_| ()).unwrap_err();
        assert_eq!(parse_basic(None).unwrap_err(), BasicRefusal::Missing);
        assert_eq!(p(b""), BasicRefusal::Missing);
        assert_eq!(p(b"Basic"), BasicRefusal::Missing);
        assert_eq!(p(b"Bearer abc.def.ghi"), BasicRefusal::Missing);
        assert_eq!(p(b"Basicx YWxpY2U6cHc="), BasicRefusal::Missing);
        assert!(matches!(p(b"Basic    "), BasicRefusal::Missing));
        let malformed = |h: &[u8]| matches!(p(h), BasicRefusal::Malformed(_));
        assert!(malformed(b"Basic not*base64!"));
        assert!(malformed(b"Basic YWxpY2U6cHc=garbage"));
        assert!(malformed(basic(b"no-colon-here").as_bytes()));
        assert!(malformed(basic(b":password-only").as_bytes()));
        assert!(malformed(basic(b"alice:\xff\xfe").as_bytes()));
        assert!(malformed(basic(b"\xc3(:pw").as_bytes()));
        let long = format!("Basic {}", "QUFB".repeat(MAX_BASIC_HEADER));
        assert!(malformed(long.as_bytes()));
        assert_eq!(
            p(basic(b"no-colon").as_bytes()).message(),
            "the Basic credentials have no colon between user and password"
        );
    }

    // ---- Basic: hashes ----

    const SALT: &[u8] = b"0123456789abcdef";

    #[test]
    fn hashes_and_verifies_passwords() {
        let h = hash_password_with("correct horse", SALT, MIN_ITERATIONS);
        assert!(h.starts_with("$pbkdf2-sha256$i=10000$"), "{h}");
        let p = PasswordHash::parse(&h).unwrap();
        assert_eq!(p.iterations(), MIN_ITERATIONS);
        assert!(p.verify(b"correct horse"));
        assert!(!p.verify(b"correct horsE"));
        assert!(!p.verify(b""));
        assert!(!format!("{p:?}").contains("salt"));
        // Another salt, another hash.
        assert_ne!(
            h,
            hash_password_with("correct horse", b"fedcba9876543210", MIN_ITERATIONS)
        );
    }

    #[test]
    fn matches_pbkdf2_test_vectors() {
        // RFC 7914, section 11: PBKDF2-HMAC-SHA256, P = "passwd",
        // S = "salt", c = 1.
        let mut out = [0u8; 64];
        ring::pbkdf2::derive(
            ring::pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(1).unwrap(),
            b"salt",
            b"passwd",
            &mut out,
        );
        assert_eq!(hex::encode(&out[..16]), "55ac046e56e3089fec1691c22544b605");
        // A passlib hash (`passlib.hash.pbkdf2_sha256`, ab64 with `.` for
        // `+`) reads and checks out, with its iterations written bare.
        let h = hash_password_with("pw", b"\xfb\xef\xbe\xfb\xef\xbe\xfb\xef", MIN_ITERATIONS);
        let salt_ab64 = h.split('$').nth(3).unwrap().replace('+', ".");
        let hash_ab64 = h.split('$').nth(4).unwrap().replace('+', ".");
        assert!(salt_ab64.contains('.'), "{salt_ab64}");
        let passlib = format!("$pbkdf2-sha256${MIN_ITERATIONS}${salt_ab64}${hash_ab64}");
        assert!(PasswordHash::parse(&passlib).unwrap().verify(b"pw"));
    }

    #[test]
    fn refuses_bad_hashes() {
        let good = hash_password_with("pw", SALT, MIN_ITERATIONS);
        let parts: Vec<&str> = good.split('$').collect();
        let with = |i: usize, v: &str| {
            let mut p = parts.clone();
            p[i] = v;
            p.join("$")
        };
        for (bad, want) in [
            ("pw".to_string(), "must look like"),
            (format!("{good}$extra"), "must look like"),
            (with(1, "pbkdf2-sha1"), "must be a pbkdf2-sha256 hash"),
            (
                "$2b$12$R9h/cIPz0gi.URNNX3kh2OPST9/PgBkqquzi.Ss7KIUgO2t0jWMUW".to_string(),
                "must look like",
            ),
            (with(2, "i=abc"), "iteration count"),
            (with(2, "i=1000"), "iterations must be"),
            (with(2, "i=99999999"), "iterations must be"),
            (with(3, "%%%"), "salt that is not base64"),
            (with(3, "YWJj"), "salt must be"),
            (with(4, "YWJj"), "hash must be"),
            (with(4, "!!"), "hash that is not base64"),
        ] {
            let e = PasswordHash::parse(&bad).unwrap_err();
            assert!(e.contains(want), "{bad}: {e}");
        }
        // Padding is fine.
        assert!(PasswordHash::parse(&format!("{good}=")).is_ok());
    }

    // ---- Basic: the store and its cache ----

    fn user(name: &str, password: &str, routes: &[&str]) -> BasicAuthUserConfig {
        BasicAuthUserConfig {
            name: name.into(),
            password_hash: hash_password_with(password, SALT, MIN_ITERATIONS),
            routes: names(routes),
            rate_limit: None,
            groups: names(&["staff"]),
        }
    }

    #[tokio::test]
    async fn basic_store_checks_and_caches() {
        let store = BasicStore::new(&[
            user("alice", "a:pw", &[]),
            user("bob", "bob-pw", &["orders"]),
        ]);
        let h = |v: &[u8]| basic(v);
        let ok = store
            .authenticate(Some(h(b"alice:a:pw").as_bytes()), &|| {
                "192.0.2.1".to_string()
            })
            .await
            .unwrap();
        assert_eq!(
            (ok.name.as_str(), ok.groups.clone()),
            ("alice", names(&["staff"]))
        );
        assert_eq!(store.cached(), 1);
        // The second time the cache answers.
        let (c, cached) = store
            .check(
                parse_basic(Some(h(b"alice:a:pw").as_bytes())).unwrap(),
                &|| "192.0.2.2".to_string(),
            )
            .await
            .unwrap();
        assert!(cached && c.name == "alice");
        assert!(
            store
                .authenticate(Some(h(b"alice:a:pw").as_bytes()), &|| "192.0.2.3"
                    .to_string())
                .await
                .is_ok()
        );
        // Wrong passwords, unknown users and another user's password.
        for bad in [&b"alice:a:pW"[..], b"alice:", b"mallory:a:pw", b"bob:a:pw"] {
            assert_eq!(
                store
                    .authenticate(Some(h(bad).as_bytes()), &|| "192.0.2.4".to_string())
                    .await
                    .unwrap_err(),
                BasicRefusal::Wrong,
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
        // Failures are never cached.
        assert_eq!(store.cached(), 1);
        let bob = store
            .authenticate(Some(h(b"bob:bob-pw").as_bytes()), &|| {
                "192.0.2.5".to_string()
            })
            .await
            .unwrap();
        assert!(bob.may_call("orders") && !bob.may_call("users"));
        assert_eq!(store.cached(), 2);
        assert_eq!(
            store
                .authenticate(None, &|| "192.0.2.6".to_string())
                .await
                .unwrap_err(),
            BasicRefusal::Missing
        );
        let counts: HashMap<_, _> = basic_auth_counts().into_iter().collect();
        assert!(counts["cached"] >= 1 && counts["verified"] >= 2 && counts["wrong"] >= 4);
    }

    #[tokio::test]
    async fn basic_cache_expires_and_is_bounded() {
        let store = BasicStore::new(&[user("alice", "pw", &[])]);
        let cred = || parse_basic(Some(basic(b"alice:pw").as_bytes())).unwrap();
        assert!(
            !store
                .check(cred(), &|| "192.0.2.7".to_string())
                .await
                .unwrap()
                .1
        );
        assert!(
            store
                .check(cred(), &|| "192.0.2.8".to_string())
                .await
                .unwrap()
                .1
        );
        // An expired entry is checked with the hash again, and replaced.
        for mut e in store.cache.iter_mut() {
            *e = Instant::now() - Duration::from_secs(1);
        }
        assert!(
            !store
                .check(cred(), &|| "192.0.2.9".to_string())
                .await
                .unwrap()
                .1
        );
        assert!(
            store
                .check(cred(), &|| "192.0.2.10".to_string())
                .await
                .unwrap()
                .1
        );
        // Full of live entries, a new one is not kept; expired ones make
        // room.
        let later = Instant::now() + BASIC_CACHE_TTL;
        for i in 0..BASIC_CACHE_MAX {
            let mut k = [0u8; 32];
            k[..8].copy_from_slice(&(i as u64).to_le_bytes());
            k[31] = 1;
            store.cache.insert(k, later);
        }
        let full = store.cached();
        assert!(full >= BASIC_CACHE_MAX);
        store.remember([9; 32], Instant::now());
        assert_eq!(store.cached(), full);
        store.remember([9; 32], later + Duration::from_secs(1));
        assert_eq!(store.cached(), 1);
    }

    #[test]
    fn the_dummy_hash_has_the_most_common_iteration_count() {
        let at = |name: &str, iterations: u32| BasicAuthUserConfig {
            password_hash: hash_password_with("pw", SALT, iterations),
            ..user(name, "pw", &[])
        };
        let dummy = |users: &[BasicAuthUserConfig]| {
            BasicStore::new(users)
                .dummy
                .as_ref()
                .map(|d| d.iterations())
        };
        assert_eq!(dummy(&[]), None);
        assert_eq!(
            dummy(&[at("a", 20_000), at("b", 10_000), at("c", 10_000)]),
            Some(10_000)
        );
        // On a tie, the higher count.
        assert_eq!(dummy(&[at("a", 10_000), at("b", 20_000)]), Some(20_000));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn parallel_sign_ins_from_one_address_succeed() {
        let store = BasicStore::new(&[user("erin", "erin-pw", &[])]);
        let right = basic(b"erin:erin-pw");
        // Each sign-in its own fresh store, so none is answered from the
        // cache and each runs the slow hash.
        let sign_in = |client: &'static str| {
            let right = right.clone();
            async move {
                let store = BasicStore::new(&[user("erin", "erin-pw", &[])]);
                store
                    .check(parse_basic(Some(right.as_bytes())).unwrap(), &|| {
                        client.to_string()
                    })
                    .await
                    .map(|(c, cached)| (c.name.clone(), cached))
            }
        };
        // Several sign-ins at once from one address (one app, or many
        // users behind one proxy) all succeed, busy slots or not.
        let (a, b, c, d) = tokio::join!(
            sign_in("198.51.100.70"),
            sign_in("198.51.100.70"),
            sign_in("198.51.100.70"),
            sign_in("198.51.100.70")
        );
        for r in [a, b, c, d] {
            assert_eq!(r, Ok(("erin".to_string(), false)));
        }
        drop(store);

        assert!(!client_checks().contains_key("198.51.100.70"));
    }

    #[tokio::test]
    async fn a_client_over_its_share_waits_behind_the_others() {
        // A pool of its own, so no other test's checks take its slots.
        let slots = tokio::sync::Semaphore::new(2);
        let mut held = slots.acquire_many(2).await.unwrap();
        let wait = Duration::from_secs(30);
        // The client over its share asks first, another client after.
        let mut low = std::pin::pin!(take_slot(&slots, true, wait));
        let mut high = std::pin::pin!(take_slot(&slots, false, wait));
        assert!(poll_once(low.as_mut()).is_none());
        assert!(poll_once(high.as_mut()).is_none());
        // One slot frees: it goes to the queued client, however long the
        // other keeps looking.
        drop(held.split(1));
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert!(
            poll_once(low.as_mut()).is_none(),
            "the client over its share took the slot"
        );
        let other = poll_once(high.as_mut())
            .flatten()
            .expect("the queued client got the freed slot");
        // With a slot free and nobody queued, it gets one.
        drop(other);
        assert!(low.await.is_some());
        // Within its wait, or refused.
        drop(held);
        let _all = slots.acquire_many(2).await.unwrap();
        assert!(
            take_slot(&slots, true, Duration::from_millis(20))
                .await
                .is_none()
        );
    }

    /// Polls a future once: its output if it is ready.
    fn poll_once<F: std::future::Future>(f: std::pin::Pin<&mut F>) -> Option<F::Output> {
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        match f.poll(&mut cx) {
            std::task::Poll::Ready(v) => Some(v),
            std::task::Poll::Pending => None,
        }
    }

    #[test]
    fn an_empty_store_refuses_everyone() {
        let store = BasicStore::new(&[]);
        assert!(store.is_empty());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let r = rt.block_on(
            store.authenticate(Some(basic(b"a:b").as_bytes()), &|| "192.0.2.11".to_string()),
        );
        assert_eq!(r.unwrap_err(), BasicRefusal::Wrong);
    }
}
