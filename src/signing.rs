// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Signs requests to an upstream (`sign_secret_file`), so the service can
//! tell that a request came through the gateway and was not changed on the
//! way: the gateway's own headers (consumer, request id) included.
//!
//! The header is `x-dwarpal-signature: t=<unix seconds>,n=<nonce>,v1=<hex>,v2=<hex>`.
//! `n` is 32 hex digits the gateway makes at random for each request, so
//! unlike `x-request-id`, which a client may choose, it never repeats. Both
//! tags are HMAC-SHA256 with the shared secret, over lines joined with `\n`:
//!
//! ```text
//! v1                       v2
//! <t>                      <t>
//! <method>                 <n>
//! <request target>         <method>
//! <host header>            <request target>
//! <x-request-id>           <host header>
//! <consumer, or empty>     <x-request-id>
//!                          <consumer, or empty>
//!                          <content-digest, or empty>
//! ```
//!
//! The request target is the path and query as sent upstream. `v1` is the
//! older tag and stays as it was. `v2` adds the nonce, so a service that
//! remembers the nonces it has seen within its time window can refuse a
//! copy of a request. With `sign_body = true` on the upstream, the gateway
//! also reads each body whole, sends it with `content-digest:
//! sha-256=:<base64>:` (RFC 9530), and `v2` covers that too; without it the
//! last line is empty and the body is not covered.
//!
//! A service should check the time is recent (say within 5 minutes) and
//! compare the tag in constant time.

use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const HEADER: &str = "x-dwarpal-signature";

/// Reads a secret file: at least 32 bytes once whitespace is trimmed.
pub fn load_secret(path: &str) -> io::Result<Vec<u8>> {
    let raw = crate::secrets::read_file(path)
        .map_err(|e| io::Error::other(format!("cannot read {path}: {e}")))?;
    let secret = raw.trim_ascii().to_vec();
    if secret.len() < 32 {
        return Err(io::Error::other(format!(
            "the secret in {path} is under 32 bytes"
        )));
    }
    Ok(secret)
}

/// The header value for one request, signed at `t`.
pub fn sign_at(
    secret: &[u8],
    t: i64,
    method: &str,
    target: &str,
    host: &str,
    request_id: &str,
    consumer: &str,
) -> String {
    let msg = format!("v1\n{t}\n{method}\n{target}\n{host}\n{request_id}\n{consumer}");
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
    let tag = ring::hmac::sign(&key, msg.as_bytes());
    format!("t={t},v1={}", hex::encode(tag.as_ref()))
}

/// Most bytes the request bodies read whole for `sign_body` may hold
/// together. Each request takes room for its body before reading it (its
/// length, or `sign_body_max_bytes` when it is chunked); past this, a
/// request gets 503 rather than letting many large bodies use up memory.
pub const MAX_BUFFERED_BYTES: usize = 256 * 1024 * 1024;

static BUFFERED: AtomicUsize = AtomicUsize::new(0);

/// Room for one signed request body, given back when dropped.
#[derive(Debug)]
pub struct BodyPermit(usize);

impl Drop for BodyPermit {
    fn drop(&mut self) {
        BUFFERED.fetch_sub(self.0, Ordering::Relaxed);
    }
}

/// Room for a body of `bytes`, or `None` while the bodies in progress
/// already hold [`MAX_BUFFERED_BYTES`].
pub fn reserve_body(bytes: usize) -> Option<BodyPermit> {
    reserve_in(&BUFFERED, bytes, MAX_BUFFERED_BYTES).map(|()| BodyPermit(bytes))
}

fn reserve_in(held: &AtomicUsize, bytes: usize, cap: usize) -> Option<()> {
    let mut now = held.load(Ordering::Relaxed);
    loop {
        let next = now.checked_add(bytes).filter(|&n| n <= cap)?;
        match held.compare_exchange_weak(now, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return Some(()),
            Err(seen) => now = seen,
        }
    }
}

/// The `content-digest` value of a body: its SHA-256, base64, as RFC 9530
/// writes it.
pub fn content_digest(body: &[u8]) -> String {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(body);
    format!(
        "sha-256=:{}:",
        base64::engine::general_purpose::STANDARD.encode(d)
    )
}

/// A fresh nonce: 16 random bytes as hex.
pub fn nonce() -> String {
    let mut b = [0u8; 16];
    // The system's random source failing is not something to go on from.
    getrandom::fill(&mut b).expect("system random source");
    hex::encode(b)
}

/// The header value, with both tags.
#[allow(clippy::too_many_arguments)]
pub fn sign_parts(
    secret: &[u8],
    t: i64,
    nonce: &str,
    method: &str,
    target: &str,
    host: &str,
    request_id: &str,
    consumer: &str,
    digest: Option<&str>,
) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
    let v1 = format!("v1\n{t}\n{method}\n{target}\n{host}\n{request_id}\n{consumer}");
    let v2 = format!(
        "v2\n{t}\n{nonce}\n{method}\n{target}\n{host}\n{request_id}\n{consumer}\n{}",
        digest.unwrap_or("")
    );
    let tag1 = ring::hmac::sign(&key, v1.as_bytes());
    let tag2 = ring::hmac::sign(&key, v2.as_bytes());
    format!(
        "t={t},n={nonce},v1={},v2={}",
        hex::encode(tag1.as_ref()),
        hex::encode(tag2.as_ref())
    )
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The header value for one request, now, with a fresh nonce, and the
/// body's digest when the upstream signs bodies.
pub fn sign_body(
    secret: &[u8],
    method: &str,
    target: &str,
    host: &str,
    request_id: &str,
    consumer: &str,
    digest: Option<&str>,
) -> String {
    sign_parts(
        secret,
        now(),
        &nonce(),
        method,
        target,
        host,
        request_id,
        consumer,
        digest,
    )
}

/// As `sign_body`, for a request whose body is not signed.
pub fn sign(
    secret: &[u8],
    method: &str,
    target: &str,
    host: &str,
    request_id: &str,
    consumer: &str,
) -> String {
    sign_body(secret, method, target, host, request_id, consumer, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_room_is_capped_and_given_back() {
        let held = AtomicUsize::new(0);
        assert!(reserve_in(&held, 60, 100).is_some());
        assert!(reserve_in(&held, 40, 100).is_some());
        assert!(reserve_in(&held, 1, 100).is_none());
        held.fetch_sub(40, Ordering::Relaxed);
        assert!(reserve_in(&held, 30, 100).is_some());
        assert!(reserve_in(&held, usize::MAX, 100).is_none());
        let p = reserve_body(10).unwrap();
        drop(p);
    }

    #[test]
    fn signs_a_known_vector() {
        // Checked with: printf 'v1\n1800000000\nGET\n/v1/orders?x=1\napi.example.com\nreq-1\nalice' |
        //   openssl dgst -sha256 -hmac 0123456789abcdef0123456789abcdef
        let v = sign_at(
            b"0123456789abcdef0123456789abcdef",
            1_800_000_000,
            "GET",
            "/v1/orders?x=1",
            "api.example.com",
            "req-1",
            "alice",
        );
        assert_eq!(
            v,
            "t=1800000000,v1=b95766db7af33b10c61f20c4c5d0b1f82a195fc66e2670b5f8d4ce0ee628ee95"
        );
        // Any change to a covered field changes the tag.
        let other = sign_at(
            b"0123456789abcdef0123456789abcdef",
            1_800_000_000,
            "GET",
            "/v1/orders?x=2",
            "api.example.com",
            "req-1",
            "alice",
        );
        assert_ne!(v, other);
    }

    #[test]
    fn v2_covers_the_nonce_and_the_body_digest() {
        let d = content_digest(b"hello");
        assert_eq!(d, "sha-256=:LPJNul+wow4m6DsqxbninhsWHlwfp0JecwQzYpOLmCQ=:");
        let n = "00112233445566778899aabbccddeeff";
        // Checked with: printf 'v2\n1800000000\n<n>\nPOST\n/pay\napi.example.com\nreq-1\nalice\n<digest>' |
        //   openssl dgst -sha256 -hmac 0123456789abcdef0123456789abcdef
        let v = sign_parts(
            b"0123456789abcdef0123456789abcdef",
            1_800_000_000,
            n,
            "POST",
            "/pay",
            "api.example.com",
            "req-1",
            "alice",
            Some(&d),
        );
        assert_eq!(
            v,
            "t=1800000000,n=00112233445566778899aabbccddeeff,\
             v1=350a288cf99adef793f7a6d77a549ee40fb88f7d020096121fb8124b1bb7b58c,\
             v2=25f4477f1c8c5f87399ec4c33293f0f654d327d4ae48ce9cdd6af8027d87d5e9"
        );
        // No body digest: the last line is empty. v1 is the same as before.
        let v = sign_parts(
            b"0123456789abcdef0123456789abcdef",
            1_800_000_000,
            n,
            "GET",
            "/v1/orders?x=1",
            "api.example.com",
            "req-1",
            "alice",
            None,
        );
        assert_eq!(
            v,
            "t=1800000000,n=00112233445566778899aabbccddeeff,\
             v1=b95766db7af33b10c61f20c4c5d0b1f82a195fc66e2670b5f8d4ce0ee628ee95,\
             v2=76165b475e55d1c276cf14d29c7b1ea7a7655018d5018fd4aa9f725cc7075b41"
        );
        // Nonces don't repeat.
        assert_ne!(nonce(), nonce());
        assert_eq!(nonce().len(), 32);
    }

    #[test]
    fn needs_a_long_secret() {
        let dir = std::env::temp_dir().join(format!("dwarpal-sign-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("s");
        std::fs::write(&p, "short\n").unwrap();
        assert!(load_secret(p.to_str().unwrap()).is_err());
        std::fs::write(&p, format!("{}\n", "k".repeat(40))).unwrap();
        assert_eq!(load_secret(p.to_str().unwrap()).unwrap().len(), 40);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
