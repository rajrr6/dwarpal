// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! JWT bearer tokens for routes with `auth = "jwt"`.
//!
//! A token is checked against the `[[jwt_issuer]]` whose `issuer` equals
//! its `iss` claim. The signing algorithm comes from the issuer's key, not
//! from the token, so a token cannot pick a weaker check (no `none`, no
//! HMAC with a public key). Supported: RS256/384/512, PS256/384/512,
//! ES256, ES384, EdDSA (Ed25519) from a JWKS, and HS256/384/512 with a
//! shared secret. `exp` is required; `nbf`, `iss` and `aud` are checked.
//! The token's `sub` becomes the consumer name.

use crate::config::{JwtIssuerConfig, RateLimitConfig};
use crate::http_client::{self, Url};
use arc_swap::ArcSwap;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use dashmap::DashMap;
use ring::signature::{self, UnparsedPublicKey};
use serde_json::Value;
use std::io;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Longest token accepted, against huge headers' parse cost.
const MAX_TOKEN: usize = 16 * 1024;
/// How often a JWKS URL is fetched again.
const JWKS_REFRESH: Duration = Duration::from_secs(600);
/// After a failed fetch, the next try.
const JWKS_RETRY: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Alg {
    Rs256,
    Rs384,
    Rs512,
    Ps256,
    Ps384,
    Ps512,
    Es256,
    Es384,
    EdDsa,
    Hs256,
    Hs384,
    Hs512,
}

impl Alg {
    fn from_name(name: &str) -> Option<Alg> {
        Some(match name {
            "RS256" => Alg::Rs256,
            "RS384" => Alg::Rs384,
            "RS512" => Alg::Rs512,
            "PS256" => Alg::Ps256,
            "PS384" => Alg::Ps384,
            "PS512" => Alg::Ps512,
            "ES256" => Alg::Es256,
            "ES384" => Alg::Es384,
            "EdDSA" => Alg::EdDsa,
            "HS256" => Alg::Hs256,
            "HS384" => Alg::Hs384,
            "HS512" => Alg::Hs512,
            _ => return None,
        })
    }
}

/// One verification key and the algorithms it may check.
#[derive(Debug, Clone)]
enum Key {
    Rsa {
        n: Vec<u8>,
        e: Vec<u8>,
    },
    /// Uncompressed point, 0x04 || x || y.
    Ec {
        p384: bool,
        point: Vec<u8>,
    },
    Ed25519(Vec<u8>),
    Hmac(Vec<u8>),
}

#[derive(Debug, Clone)]
struct Jwk {
    kid: Option<String>,
    /// The key's own `alg`, when the JWKS gives one.
    alg: Option<Alg>,
    key: Key,
}

impl Jwk {
    /// Whether this key may check a token signed with `alg`.
    fn allows(&self, alg: Alg) -> bool {
        if self.alg.is_some_and(|a| a != alg) {
            return false;
        }
        matches!(
            (&self.key, alg),
            (
                Key::Rsa { .. },
                Alg::Rs256 | Alg::Rs384 | Alg::Rs512 | Alg::Ps256 | Alg::Ps384 | Alg::Ps512
            ) | (Key::Ec { p384: false, .. }, Alg::Es256)
                | (Key::Ec { p384: true, .. }, Alg::Es384)
                | (Key::Ed25519(_), Alg::EdDsa)
                | (Key::Hmac(_), Alg::Hs256 | Alg::Hs384 | Alg::Hs512)
        )
    }

    fn verify(&self, alg: Alg, msg: &[u8], sig: &[u8]) -> bool {
        match &self.key {
            Key::Rsa { n, e } => {
                let params: &signature::RsaParameters = match alg {
                    Alg::Rs256 => &signature::RSA_PKCS1_2048_8192_SHA256,
                    Alg::Rs384 => &signature::RSA_PKCS1_2048_8192_SHA384,
                    Alg::Rs512 => &signature::RSA_PKCS1_2048_8192_SHA512,
                    Alg::Ps256 => &signature::RSA_PSS_2048_8192_SHA256,
                    Alg::Ps384 => &signature::RSA_PSS_2048_8192_SHA384,
                    Alg::Ps512 => &signature::RSA_PSS_2048_8192_SHA512,
                    _ => return false,
                };
                signature::RsaPublicKeyComponents { n, e }
                    .verify(params, msg, sig)
                    .is_ok()
            }
            Key::Ec { p384, point } => {
                let a: &dyn signature::VerificationAlgorithm = if *p384 {
                    &signature::ECDSA_P384_SHA384_FIXED
                } else {
                    &signature::ECDSA_P256_SHA256_FIXED
                };
                UnparsedPublicKey::new(a, point).verify(msg, sig).is_ok()
            }
            Key::Ed25519(x) => UnparsedPublicKey::new(&signature::ED25519, x)
                .verify(msg, sig)
                .is_ok(),
            Key::Hmac(secret) => {
                let a = match alg {
                    Alg::Hs256 => ring::hmac::HMAC_SHA256,
                    Alg::Hs384 => ring::hmac::HMAC_SHA384,
                    Alg::Hs512 => ring::hmac::HMAC_SHA512,
                    _ => return false,
                };
                ring::hmac::verify(&ring::hmac::Key::new(a, secret), msg, sig).is_ok()
            }
        }
    }
}

fn b64(v: &Value, field: &str) -> io::Result<Vec<u8>> {
    let s = v[field]
        .as_str()
        .ok_or_else(|| io::Error::other(format!("a JWK has no {field}")))?;
    URL_SAFE_NO_PAD
        .decode(s.trim_end_matches('='))
        .map_err(|_| io::Error::other(format!("a JWK's {field} is not base64url")))
}

/// Reads a JWKS document. Keys of unknown types, and keys meant only for
/// encryption, are skipped.
fn parse_jwks(text: &[u8]) -> io::Result<Vec<Jwk>> {
    let doc: Value = serde_json::from_slice(text)
        .map_err(|e| io::Error::other(format!("the JWKS is not JSON: {e}")))?;
    let keys = doc["keys"]
        .as_array()
        .ok_or_else(|| io::Error::other("the JWKS has no keys list"))?;
    let mut out = Vec::new();
    for k in keys {
        if k["use"].as_str().is_some_and(|u| u != "sig") {
            continue;
        }
        let alg = match k["alg"].as_str() {
            Some(a) => match Alg::from_name(a) {
                Some(a) => Some(a),
                None => continue,
            },
            None => None,
        };
        let key = match (k["kty"].as_str(), k["crv"].as_str()) {
            (Some("RSA"), _) => Key::Rsa {
                n: b64(k, "n")?,
                e: b64(k, "e")?,
            },
            (Some("EC"), Some(crv @ ("P-256" | "P-384"))) => {
                let (x, y) = (b64(k, "x")?, b64(k, "y")?);
                let len = if crv == "P-256" { 32 } else { 48 };
                if x.len() != len || y.len() != len {
                    return Err(io::Error::other("an EC JWK has the wrong coordinate size"));
                }
                let mut point = vec![4u8];
                point.extend_from_slice(&x);
                point.extend_from_slice(&y);
                Key::Ec {
                    p384: crv == "P-384",
                    point,
                }
            }
            (Some("OKP"), Some("Ed25519")) => Key::Ed25519(b64(k, "x")?),
            _ => continue,
        };
        // A symmetric key is never taken from a JWKS: the secret would be
        // in a document that is often public.
        if matches!(alg, Some(Alg::Hs256 | Alg::Hs384 | Alg::Hs512)) {
            continue;
        }
        out.push(Jwk {
            kid: k["kid"].as_str().map(str::to_string),
            alg,
            key,
        });
    }
    Ok(out)
}

/// Keys fetched from JWKS URLs, shared across config reloads; each URL is
/// refreshed by a thread of its own.
fn remote_keys(url: &str) -> Arc<ArcSwap<Vec<Jwk>>> {
    static CACHE: OnceLock<DashMap<String, Arc<ArcSwap<Vec<Jwk>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(DashMap::new);
    if let Some(k) = cache.get(url) {
        return Arc::clone(&k);
    }
    let keys = Arc::new(ArcSwap::from_pointee(Vec::new()));
    cache.insert(url.to_string(), Arc::clone(&keys));
    let (url, store) = (url.to_string(), Arc::clone(&keys));
    let _ = std::thread::Builder::new()
        .name("dwarpal-jwks".into())
        .spawn(move || {
            loop {
                let wait = match fetch_jwks(&url) {
                    Ok(keys) => {
                        store.store(Arc::new(keys));
                        JWKS_REFRESH
                    }
                    Err(e) => {
                        log::warn!("could not fetch the JWKS {url}: {e}");
                        JWKS_RETRY
                    }
                };
                std::thread::sleep(wait);
            }
        });
    keys
}

fn fetch_jwks(url: &str) -> io::Result<Vec<Jwk>> {
    let u = Url::parse(url).map_err(io::Error::other)?;
    let r = http_client::request(
        "GET",
        &u,
        &[("accept", "application/json")],
        b"",
        Duration::from_secs(15),
    )?;
    if r.status != 200 {
        return Err(io::Error::other(format!("status {}", r.status)));
    }
    parse_jwks(&r.body)
}

enum Keys {
    Fixed(Vec<Jwk>),
    Remote(Arc<ArcSwap<Vec<Jwk>>>),
}

struct Issuer {
    name: String,
    issuer: String,
    audience: Vec<String>,
    leeway: i64,
    keys: Keys,
    routes: Vec<String>,
    rate_limit: Option<RateLimitConfig>,
    groups: Vec<String>,
    groups_claim: Option<String>,
}

/// Most groups read from a token's claim.
const MAX_CLAIM_GROUPS: usize = 64;

/// A caller whose token checked out.
#[derive(Debug, Clone, PartialEq)]
pub struct Subject {
    /// The token's `sub`.
    pub name: String,
    /// The `[[jwt_issuer]]` that vouched for it.
    pub issuer: String,
    pub rate_limit: Option<RateLimitConfig>,
    routes: Vec<String>,
    /// The issuer's `groups` and those in its `groups_claim`.
    pub groups: Vec<String>,
}

impl Subject {
    pub fn may_call(&self, route: &str) -> bool {
        self.routes.is_empty() || self.routes.iter().any(|r| r == route)
    }
}

/// Every configured issuer, built when the config goes live.
#[derive(Default)]
pub struct Verifier {
    issuers: Vec<Issuer>,
}

impl std::fmt::Debug for Verifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Verifier")
            .field("issuers", &self.issuers.len())
            .finish()
    }
}

impl Verifier {
    /// Loads key files and secrets now; JWKS URLs are fetched in the
    /// background (a token is refused until its keys are in).
    pub fn new(cfg: &[JwtIssuerConfig]) -> io::Result<Verifier> {
        let mut issuers = Vec::new();
        for c in cfg {
            let keys = if let Some(path) = &c.jwks_file {
                let text = std::fs::read(path)
                    .map_err(|e| io::Error::other(format!("cannot read {path}: {e}")))?;
                Keys::Fixed(parse_jwks(&text)?)
            } else if let Some(path) = &c.hmac_secret_file {
                let secret = crate::secrets::read_file(path)
                    .map_err(|e| io::Error::other(format!("cannot read {path}: {e}")))?;
                let secret = secret.trim_ascii().to_vec();
                if secret.len() < 32 {
                    return Err(io::Error::other(format!(
                        "the HMAC secret in {path} is under 32 bytes"
                    )));
                }
                Keys::Fixed(vec![Jwk {
                    kid: None,
                    alg: None,
                    key: Key::Hmac(secret),
                }])
            } else if let Some(url) = &c.jwks_url {
                Keys::Remote(remote_keys(url))
            } else {
                return Err(io::Error::other(format!(
                    "jwt_issuer {} has no keys",
                    c.name
                )));
            };
            issuers.push(Issuer {
                name: c.name.clone(),
                issuer: c.issuer.clone(),
                audience: c.audience.clone(),
                leeway: c.leeway_secs as i64,
                keys,
                routes: c.routes.clone(),
                rate_limit: c.rate_limit,
                groups: c.groups.clone(),
                groups_claim: c.groups_claim.clone(),
            });
        }
        Ok(Verifier { issuers })
    }

    /// Checks a token for a route that takes the issuers in `allowed`
    /// (empty: any issuer). The error says why, for the 401 response.
    pub fn verify(&self, token: &str, allowed: &[String]) -> Result<Subject, &'static str> {
        self.verify_at(token, allowed, now())
    }

    /// One issuer with a JWKS already fetched, such as a sign-in
    /// provider's. `aud` must hold `audience`.
    pub fn from_jwks(issuer: &str, audience: &str, jwks: &[u8]) -> io::Result<Verifier> {
        Ok(Verifier {
            issuers: vec![Issuer {
                name: "sso".into(),
                issuer: issuer.to_string(),
                audience: vec![audience.to_string()],
                leeway: 60,
                keys: Keys::Fixed(parse_jwks(jwks)?),
                routes: Vec::new(),
                rate_limit: None,
                groups: Vec::new(),
                groups_claim: None,
            }],
        })
    }

    /// Checks a token's signature, issuer, audience and times, and gives
    /// back all of its claims.
    pub fn verify_claims(&self, token: &str) -> Result<Value, &'static str> {
        self.claims_at(token, &[], now()).map(|(_, c)| c)
    }

    fn verify_at(
        &self,
        token: &str,
        allowed: &[String],
        now: i64,
    ) -> Result<Subject, &'static str> {
        let (issuer, claims) = self.claims_at(token, allowed, now)?;
        let sub = claims["sub"].as_str().ok_or("the token has no subject")?;
        // The subject goes into a header and logs, so keep it plain.
        if sub.is_empty()
            || sub.len() > 256
            || !sub.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
        {
            return Err("the token's subject cannot be passed on");
        }
        let mut groups = issuer.groups.clone();
        if let Some(claim) = &issuer.groups_claim {
            claim_groups(&claims[claim.as_str()], &mut groups);
        }
        Ok(Subject {
            name: sub.to_string(),
            issuer: issuer.name.clone(),
            rate_limit: issuer.rate_limit,
            routes: issuer.routes.clone(),
            groups,
        })
    }

    fn claims_at(
        &self,
        token: &str,
        allowed: &[String],
        now: i64,
    ) -> Result<(&Issuer, Value), &'static str> {
        const BAD: &str = "the token is not a valid JWT";
        if token.is_empty() {
            return Err("missing bearer token");
        }
        if token.len() > MAX_TOKEN {
            return Err("the token is too long");
        }
        let mut parts = token.split('.');
        let (Some(h64), Some(p64), Some(s64), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(BAD);
        };
        let decode = |s: &str| URL_SAFE_NO_PAD.decode(s).map_err(|_| BAD);
        let header: Value = serde_json::from_slice(&decode(h64)?).map_err(|_| BAD)?;
        let claims: Value = serde_json::from_slice(&decode(p64)?).map_err(|_| BAD)?;
        let sig = decode(s64)?;
        // Extensions the gateway does not understand must not be ignored.
        if header.get("crit").is_some() {
            return Err("the token uses a critical extension");
        }
        let alg = header["alg"]
            .as_str()
            .and_then(Alg::from_name)
            .ok_or("the token's algorithm is not accepted")?;
        let iss = claims["iss"].as_str().ok_or("the token has no issuer")?;
        let issuer = self
            .issuers
            .iter()
            .find(|i| i.issuer == iss && (allowed.is_empty() || allowed.contains(&i.name)))
            .ok_or("the token's issuer is not accepted here")?;
        let kid = header["kid"].as_str();
        let msg = &token.as_bytes()[..h64.len() + 1 + p64.len()];
        let remote;
        let keys: &[Jwk] = match &issuer.keys {
            Keys::Fixed(k) => k,
            Keys::Remote(k) => {
                remote = k.load();
                &remote
            }
        };
        let good = keys
            .iter()
            .filter(|k| kid.is_none() || k.kid.is_none() || k.kid.as_deref() == kid)
            .filter(|k| k.allows(alg))
            .any(|k| k.verify(alg, msg, &sig));
        if !good {
            return Err("the token's signature does not check out");
        }
        let exp = claims["exp"].as_i64().ok_or("the token has no expiry")?;
        if now > exp + issuer.leeway {
            return Err("the token has expired");
        }
        if let Some(nbf) = claims.get("nbf") {
            let nbf = nbf.as_i64().ok_or(BAD)?;
            if now + issuer.leeway < nbf {
                return Err("the token is not valid yet");
            }
        }
        if !issuer.audience.is_empty() {
            let ok = match &claims["aud"] {
                Value::String(a) => issuer.audience.contains(a),
                Value::Array(list) => list
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|a| issuer.audience.iter().any(|w| w == a)),
                _ => false,
            };
            if !ok {
                return Err("the token is not meant for this audience");
            }
        }
        Ok((issuer, claims))
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Adds the groups in a claim: a list of strings, or one string of names
/// separated by spaces (as OAuth's `scope`). Anything else adds none.
pub(crate) fn claim_groups(v: &Value, into: &mut Vec<String>) {
    let mut add = |g: &str| {
        if !g.is_empty() && g.len() <= 256 && into.len() < MAX_CLAIM_GROUPS {
            into.push(g.to_string());
        }
    };
    match v {
        Value::String(s) => s.split_ascii_whitespace().for_each(&mut add),
        Value::Array(a) => a.iter().filter_map(Value::as_str).for_each(&mut add),
        _ => {}
    }
}

/// The token in an `Authorization: Bearer` header value.
pub fn bearer(header: &str) -> &str {
    let h = header.trim();
    match h.split_once(' ') {
        Some((scheme, token)) if scheme.eq_ignore_ascii_case("bearer") => token.trim(),
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{EcdsaKeyPair, Ed25519KeyPair, KeyPair};

    fn enc(v: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(v)
    }

    fn token(header: Value, claims: Value, sign: impl Fn(&[u8]) -> Vec<u8>) -> String {
        let msg = format!(
            "{}.{}",
            enc(header.to_string().as_bytes()),
            enc(claims.to_string().as_bytes())
        );
        format!("{msg}.{}", enc(&sign(msg.as_bytes())))
    }

    fn issuer(keys: Vec<Jwk>) -> Verifier {
        Verifier {
            issuers: vec![Issuer {
                name: "idp".into(),
                issuer: "https://idp.example".into(),
                audience: vec!["api".into()],
                leeway: 60,
                keys: Keys::Fixed(keys),
                routes: vec!["orders".into()],
                rate_limit: None,
                groups: vec!["staff".into()],
                groups_claim: Some("roles".into()),
            }],
        }
    }

    fn claims(exp: i64) -> Value {
        serde_json::json!({ "iss": "https://idp.example", "aud": "api", "sub": "user-1", "exp": exp })
    }

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn checks_es256_tokens() {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
            .unwrap();
        let kp = EcdsaKeyPair::from_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            pkcs8.as_ref(),
            &rng,
        )
        .unwrap();
        let point = kp.public_key().as_ref().to_vec();
        let jwks = serde_json::json!({ "keys": [{
            "kty": "EC", "crv": "P-256", "kid": "k1", "use": "sig",
            "x": enc(&point[1..33]), "y": enc(&point[33..]),
        }]});
        let v = issuer(parse_jwks(jwks.to_string().as_bytes()).unwrap());
        let sign = |m: &[u8]| kp.sign(&rng, m).unwrap().as_ref().to_vec();
        let good = token(
            serde_json::json!({ "alg": "ES256", "kid": "k1" }),
            claims(NOW + 300),
            sign,
        );
        let s = v.verify_at(&good, &[], NOW).unwrap();
        assert_eq!((s.name.as_str(), s.issuer.as_str()), ("user-1", "idp"));
        assert!(s.may_call("orders") && !s.may_call("admin"));
        // Restricted to another issuer, the same token is refused.
        assert!(v.verify_at(&good, &["other".into()], NOW).is_err());
        // A changed claim breaks the signature.
        let mut parts: Vec<&str> = good.split('.').collect();
        let forged = enc(claims(NOW + 99_999).to_string().as_bytes());
        parts[1] = &forged;
        assert_eq!(
            v.verify_at(&parts.join("."), &[], NOW),
            Err("the token's signature does not check out")
        );
        // Expiry, with a minute's leeway.
        let old = token(
            serde_json::json!({ "alg": "ES256" }),
            claims(NOW - 30),
            sign,
        );
        assert!(v.verify_at(&old, &[], NOW).is_ok());
        let old = token(
            serde_json::json!({ "alg": "ES256" }),
            claims(NOW - 120),
            sign,
        );
        assert_eq!(v.verify_at(&old, &[], NOW), Err("the token has expired"));
        // Wrong audience.
        let mut c = claims(NOW + 300);
        c["aud"] = serde_json::json!(["web", "mobile"]);
        let t = token(serde_json::json!({ "alg": "ES256" }), c, sign);
        assert_eq!(
            v.verify_at(&t, &[], NOW),
            Err("the token is not meant for this audience")
        );
    }

    #[test]
    fn groups_from_the_issuer_and_a_claim() {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let x = kp.public_key().as_ref().to_vec();
        let jwks = serde_json::json!({ "keys": [{ "kty": "OKP", "crv": "Ed25519", "x": enc(&x) }]});
        let v = issuer(parse_jwks(jwks.to_string().as_bytes()).unwrap());
        let groups = |roles: Value| {
            let mut c = claims(NOW + 60);
            if !roles.is_null() {
                c["roles"] = roles;
            }
            let t = token(serde_json::json!({ "alg": "EdDSA" }), c, |m| {
                kp.sign(m).as_ref().to_vec()
            });
            v.verify_at(&t, &[], NOW).unwrap().groups
        };
        // The issuer's own groups, then the claim's: a list or a string.
        assert_eq!(groups(Value::Null), ["staff"]);
        assert_eq!(
            groups(serde_json::json!(["admins", 7, "ops"])),
            ["staff", "admins", "ops"]
        );
        assert_eq!(
            groups(serde_json::json!("read  write")),
            ["staff", "read", "write"]
        );
        assert_eq!(groups(serde_json::json!({ "a": 1 })), ["staff"]);
        // A huge claim adds a bounded number.
        let many: Vec<String> = (0..500).map(|i| format!("g{i}")).collect();
        assert_eq!(groups(serde_json::json!(many)).len(), MAX_CLAIM_GROUPS);
    }

    #[test]
    fn refuses_algorithm_tricks() {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let x = kp.public_key().as_ref().to_vec();
        let jwks = serde_json::json!({ "keys": [{ "kty": "OKP", "crv": "Ed25519", "x": enc(&x) }]});
        let v = issuer(parse_jwks(jwks.to_string().as_bytes()).unwrap());
        let good = token(
            serde_json::json!({ "alg": "EdDSA" }),
            claims(NOW + 60),
            |m| kp.sign(m).as_ref().to_vec(),
        );
        assert!(v.verify_at(&good, &[], NOW).is_ok());
        // alg none, with no signature.
        let none = format!(
            "{}.{}.",
            enc(br#"{"alg":"none"}"#),
            enc(claims(NOW + 60).to_string().as_bytes())
        );
        assert!(v.verify_at(&none, &[], NOW).is_err());
        // HS256 signed with the public key as the secret.
        let hs = token(
            serde_json::json!({ "alg": "HS256" }),
            claims(NOW + 60),
            |m| {
                ring::hmac::sign(&ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &x), m)
                    .as_ref()
                    .to_vec()
            },
        );
        assert_eq!(
            v.verify_at(&hs, &[], NOW),
            Err("the token's signature does not check out")
        );
        // crit, missing exp, bad subject, garbage.
        let crit = token(
            serde_json::json!({ "alg": "EdDSA", "crit": ["x"] }),
            claims(NOW + 60),
            |m| kp.sign(m).as_ref().to_vec(),
        );
        assert!(v.verify_at(&crit, &[], NOW).is_err());
        let mut c = claims(NOW + 60);
        c.as_object_mut().unwrap().remove("exp");
        let t = token(serde_json::json!({ "alg": "EdDSA" }), c, |m| {
            kp.sign(m).as_ref().to_vec()
        });
        assert_eq!(v.verify_at(&t, &[], NOW), Err("the token has no expiry"));
        let mut c = claims(NOW + 60);
        c["sub"] = serde_json::json!("a\r\nx-consumer-name: admin");
        let t = token(serde_json::json!({ "alg": "EdDSA" }), c, |m| {
            kp.sign(m).as_ref().to_vec()
        });
        assert_eq!(
            v.verify_at(&t, &[], NOW),
            Err("the token's subject cannot be passed on")
        );
        for bad in ["", "a.b", "a.b.c.d", "!!.??.**"] {
            assert!(v.verify_at(bad, &[], NOW).is_err(), "{bad}");
        }
    }

    #[test]
    fn checks_hmac_and_rsa_and_skips_symmetric_jwks() {
        let secret = b"0123456789abcdef0123456789abcdef".to_vec();
        let v = issuer(vec![Jwk {
            kid: None,
            alg: None,
            key: Key::Hmac(secret.clone()),
        }]);
        let t = token(
            serde_json::json!({ "alg": "HS256" }),
            claims(NOW + 60),
            |m| {
                ring::hmac::sign(&ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &secret), m)
                    .as_ref()
                    .to_vec()
            },
        );
        assert!(v.verify_at(&t, &[], NOW).is_ok());
        // An RS256 token cannot be checked by an HMAC key.
        let rs = token(
            serde_json::json!({ "alg": "RS256" }),
            claims(NOW + 60),
            |_| vec![0; 256],
        );
        assert!(v.verify_at(&rs, &[], NOW).is_err());
        // An "oct" key or an HS alg in a JWKS is never loaded.
        let jwks = br#"{"keys":[{"kty":"oct","k":"c2VjcmV0"},{"kty":"RSA","alg":"HS256","n":"AQAB","e":"AQAB"}]}"#;
        assert!(parse_jwks(jwks).unwrap().is_empty());
        // An RSA JWK reads.
        let jwks = br#"{"keys":[{"kty":"RSA","kid":"r","n":"sXch","e":"AQAB","alg":"RS256"}]}"#;
        let k = parse_jwks(jwks).unwrap();
        assert!(k[0].allows(Alg::Rs256) && !k[0].allows(Alg::Ps256));
    }

    #[test]
    fn reads_bearer_headers() {
        assert_eq!(bearer("Bearer abc.def.ghi"), "abc.def.ghi");
        assert_eq!(bearer("bearer  x "), "x");
        assert_eq!(bearer("Basic dXNlcg=="), "");
        assert_eq!(bearer(""), "");
    }
}
