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
//! The body is not covered. A service should check the time is recent
//! (say within 5 minutes) and compare the tag in constant time.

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
    let msg = format!("v1\n{t}\n{method}\n{target}\n{host}\n{request_id}\n{consumer}");
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
    let tag = ring::hmac::sign(&key, msg.as_bytes());
    format!("t={t},v1={}", hex::encode(tag.as_ref()))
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
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    sign_at(secret, t, method, target, host, request_id, consumer)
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
