// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Signs requests to an upstream (`sign_secret_file`), so the service can
//! tell that a request came through the gateway and was not changed on the
//! way: the gateway's own headers (consumer, request id) included.
//!
//! The header is `x-dwarpal-signature: t=<unix seconds>,v1=<hex>`, where
//! the hex is HMAC-SHA256 with the shared secret over these lines, joined
//! with `\n`:
//!
//! ```text
//! v1
//! <t>
//! <method>
//! <request target as sent upstream, path and query>
//! <host header>
//! <x-request-id>
//! <consumer, or empty>
//! ```
//!
//! With `sign_body = true` on the upstream, the gateway reads each request
//! body whole, sends it with `content-digest: sha-256=:<base64>:` (RFC
//! 9530), and adds a second tag, `v2`, over the same lines followed by one
//! more: the `content-digest` value. So the header reads
//! `t=<unix seconds>,v1=<hex>,v2=<hex>`, and a service that checks `v2` and
//! the digest knows the body wasn't changed either. Without it, the body is
//! not covered.
//!
//! A service should check the time is recent (say within 5 minutes) and
//! compare the tag in constant time.

use std::io;
use std::time::{SystemTime, UNIX_EPOCH};

pub const HEADER: &str = "x-dwarpal-signature";

/// Reads a secret file: at least 32 bytes once whitespace is trimmed.
pub fn load_secret(path: &str) -> io::Result<Vec<u8>> {
    let raw =
        std::fs::read(path).map_err(|e| io::Error::other(format!("cannot read {path}: {e}")))?;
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
    sign_parts(secret, t, method, target, host, request_id, consumer, None)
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

/// The header value, with a `v2` tag over the body's digest when there is
/// one.
#[allow(clippy::too_many_arguments)]
pub fn sign_parts(
    secret: &[u8],
    t: i64,
    method: &str,
    target: &str,
    host: &str,
    request_id: &str,
    consumer: &str,
    digest: Option<&str>,
) -> String {
    let msg = format!("v1\n{t}\n{method}\n{target}\n{host}\n{request_id}\n{consumer}");
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
    let tag = ring::hmac::sign(&key, msg.as_bytes());
    let mut out = format!("t={t},v1={}", hex::encode(tag.as_ref()));
    if let Some(d) = digest {
        let msg2 = format!("v2\n{t}\n{method}\n{target}\n{host}\n{request_id}\n{consumer}\n{d}");
        let tag2 = ring::hmac::sign(&key, msg2.as_bytes());
        out.push_str(",v2=");
        out.push_str(&hex::encode(tag2.as_ref()));
    }
    out
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// As `sign_parts`, now.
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
        method,
        target,
        host,
        request_id,
        consumer,
        digest,
    )
}

/// As `sign_at`, now.
pub fn sign(
    secret: &[u8],
    method: &str,
    target: &str,
    host: &str,
    request_id: &str,
    consumer: &str,
) -> String {
    sign_at(secret, now(), method, target, host, request_id, consumer)
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn signs_the_body_digest_as_v2() {
        let d = content_digest(b"hello");
        assert_eq!(d, "sha-256=:LPJNul+wow4m6DsqxbninhsWHlwfp0JecwQzYpOLmCQ=:");
        // Checked with: printf 'v2\n1800000000\nPOST\n/pay\napi.example.com\nreq-1\nalice\n<digest>' |
        //   openssl dgst -sha256 -hmac 0123456789abcdef0123456789abcdef
        let v = sign_parts(
            b"0123456789abcdef0123456789abcdef",
            1_800_000_000,
            "POST",
            "/pay",
            "api.example.com",
            "req-1",
            "alice",
            Some(&d),
        );
        assert_eq!(
            v,
            "t=1800000000,v1=350a288cf99adef793f7a6d77a549ee40fb88f7d020096121fb8124b1bb7b58c,\
             v2=1e6bb9550dff7a4bf8112d123473c94b626864a60ea5e40ae0a34ba72c0459c5"
        );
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
