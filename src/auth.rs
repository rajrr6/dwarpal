// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! API key authentication. Keys are kept only as SHA-256 hashes and compared
//! in constant time, so the config file and memory never hold a usable key.

use crate::config::{ApiKeyConfig, RateLimitConfig};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// A caller that presented a valid key.
#[derive(Debug, Clone, PartialEq)]
pub struct Consumer {
    pub name: String,
    pub rate_limit: Option<RateLimitConfig>,
    /// Route names this consumer may call; empty means all.
    pub routes: Vec<String>,
}

impl Consumer {
    pub fn may_call(&self, route: &str) -> bool {
        self.routes.is_empty() || self.routes.iter().any(|r| r == route)
    }
}

struct Entry {
    hash: [u8; 32],
    consumer: Consumer,
}

pub struct KeyStore {
    entries: Vec<Entry>,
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
        let entries = keys
            .iter()
            .filter_map(|k| {
                let bytes = hex::decode(k.key_sha256.to_ascii_lowercase()).ok()?;
                let hash: [u8; 32] = bytes.try_into().ok()?;
                Some(Entry {
                    hash,
                    consumer: Consumer {
                        name: k.name.clone(),
                        rate_limit: k.rate_limit,
                        routes: k.routes.clone(),
                    },
                })
            })
            .collect();
        KeyStore { entries }
    }

    /// Looks a presented key up. Every entry is compared, so the time taken
    /// does not depend on which entry (if any) matched.
    pub fn authenticate(&self, presented: &str) -> Option<&Consumer> {
        if presented.is_empty() {
            return None;
        }
        let h = hash_key(presented);
        let mut found = None;
        for e in &self.entries {
            if bool::from(e.hash.ct_eq(&h)) {
                found = Some(&e.consumer);
            }
        }
        found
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
            },
            ApiKeyConfig {
                name: "bob".into(),
                key_sha256: hash_key_hex("bob-secret"),
                rate_limit: None,
                routes: vec!["orders".into()],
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
}
