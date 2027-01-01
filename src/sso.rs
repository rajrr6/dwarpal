// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Dashboard sign-in through an OpenID Connect provider, and the sessions
//! it starts.
//!
//! The flow is the authorization code flow with PKCE: `/auth/login` sends
//! the browser to the provider with a random `state`, `nonce` and code
//! challenge; `/auth/callback` trades the code for an ID token at the
//! provider's token endpoint, checks the token's signature, issuer,
//! audience, expiry and nonce, and looks the email up in `[[admin.user]]`.
//! A person who is not listed there gets no session, whatever the provider
//! says. The session token goes back to the page in the URL fragment,
//! which browsers never send to a server, and is then sent as a bearer
//! token like the admin token, so there is no cookie to forge across
//! sites.

use crate::auth;
use crate::config::SsoConfig;
use crate::http_client::{self, Url};
use crate::jwt::Verifier;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use dashmap::DashMap;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a started sign-in may take.
const LOGIN_TTL: Duration = Duration::from_secs(600);
/// Most sign-ins in flight; past it the oldest are dropped.
const MAX_PENDING: usize = 10_000;
/// Most live sessions.
const MAX_SESSIONS: usize = 10_000;
/// How long the provider's endpoints and keys are kept before reading them
/// again.
const DISCOVERY_TTL: Duration = Duration::from_secs(3600);
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

/// Prefix of a dashboard session token.
pub const SESSION_PREFIX: &str = "dws_";

struct Pending {
    created: Instant,
    verifier: String,
    nonce: String,
    issuer: String,
}

struct Session {
    email: String,
    expires: Instant,
}

/// The provider's endpoints and keys, read from its discovery document.
struct Provider {
    issuer: String,
    client_id: String,
    authorize: String,
    token: String,
    verifier: Verifier,
    fetched: Instant,
}

#[derive(Default)]
pub struct Sso {
    pending: DashMap<String, Pending>,
    sessions: DashMap<[u8; 32], Session>,
    provider: Mutex<Option<Arc<Provider>>>,
}

/// A finished sign-in: who the provider says it is.
#[derive(Debug, Clone, PartialEq)]
pub struct SignedIn {
    pub email: String,
    pub name: String,
}

fn random_b64(n: usize) -> Result<String, String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|_| "no random source".to_string())?;
    Ok(URL_SAFE_NO_PAD.encode(b))
}

/// Percent-encodes a value for a URL query or a form body.
pub fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decodes one percent-encoded query value (`+` is a space).
pub fn dec(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let hex = |c: u8| (c as char).to_digit(16);
                match (hex(b[i + 1]), hex(b[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push((h * 16 + l) as u8);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The value of `key` in a query string.
pub fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (k == key).then(|| dec(v))
    })
}

fn get_json(url: &str) -> Result<Value, String> {
    let u = Url::parse(url)?;
    let r = http_client::request(
        "GET",
        &u,
        &[("accept", "application/json")],
        b"",
        HTTP_TIMEOUT,
    )
    .map_err(|e| format!("cannot reach {url}: {e}"))?;
    if r.status != 200 {
        return Err(format!("{url} answered HTTP {}", r.status));
    }
    serde_json::from_slice(&r.body).map_err(|_| format!("{url} did not send JSON"))
}

/// Reads the provider's discovery document and keys. Blocking.
fn discover(cfg: &SsoConfig) -> Result<Provider, String> {
    let base = cfg.issuer.trim_end_matches('/');
    let doc = get_json(&format!("{base}/.well-known/openid-configuration"))?;
    let field = |k: &str| {
        doc[k]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("the provider's discovery document has no {k}"))
    };
    let issuer = field("issuer")?;
    if issuer.trim_end_matches('/') != base {
        return Err(format!(
            "the provider calls itself '{issuer}', not '{}'",
            cfg.issuer
        ));
    }
    let authorize = field("authorization_endpoint")?;
    let token = field("token_endpoint")?;
    let jwks_uri = field("jwks_uri")?;
    for u in [&authorize, &token, &jwks_uri] {
        let p = Url::parse(u)?;
        if !p.tls && !p.is_loopback() {
            return Err(format!("the provider's endpoint {u} is not https"));
        }
    }
    let jwks = get_json(&jwks_uri)?;
    let verifier = Verifier::from_jwks(&issuer, &cfg.client_id, jwks.to_string().as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(Provider {
        issuer,
        client_id: cfg.client_id.clone(),
        authorize,
        token,
        verifier,
        fetched: Instant::now(),
    })
}

impl Sso {
    /// The provider for `cfg`, read again when old, when the config names
    /// another provider, or when `fresh` asks for it (a key may have
    /// rotated).
    async fn provider(&self, cfg: &SsoConfig, fresh: bool) -> Result<Arc<Provider>, String> {
        if !fresh
            && let Some(p) = self.provider.lock().unwrap().as_ref()
            && p.fetched.elapsed() < DISCOVERY_TTL
            && p.client_id == cfg.client_id
            && p.issuer.trim_end_matches('/') == cfg.issuer.trim_end_matches('/')
        {
            return Ok(p.clone());
        }
        let c = cfg.clone();
        let p = tokio::task::spawn_blocking(move || discover(&c))
            .await
            .map_err(|_| "sign-in setup failed".to_string())??;
        let p = Arc::new(p);
        *self.provider.lock().unwrap() = Some(p.clone());
        Ok(p)
    }

    /// Starts a sign-in: the provider URL to send the browser to.
    pub async fn start(&self, cfg: &SsoConfig) -> Result<String, String> {
        let p = self.provider(cfg, false).await?;
        let state = random_b64(24)?;
        let nonce = random_b64(24)?;
        let verifier = random_b64(48)?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        self.pending.retain(|_, v| v.created.elapsed() < LOGIN_TTL);
        if self.pending.len() >= MAX_PENDING {
            return Err("too many sign-ins in progress; try again in a few minutes".into());
        }
        self.pending.insert(
            state.clone(),
            Pending {
                created: Instant::now(),
                verifier,
                nonce: nonce.clone(),
                issuer: p.issuer.clone(),
            },
        );
        let sep = if p.authorize.contains('?') { '&' } else { '?' };
        Ok(format!(
            "{}{sep}response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&nonce={}&code_challenge={}&code_challenge_method=S256",
            p.authorize,
            enc(&cfg.client_id),
            enc(&cfg.redirect_url),
            enc("openid email profile"),
            enc(&state),
            enc(&nonce),
            enc(&challenge),
        ))
    }

    /// Finishes a sign-in from the provider's redirect.
    pub async fn finish(
        &self,
        cfg: &SsoConfig,
        code: &str,
        state: &str,
    ) -> Result<SignedIn, String> {
        let pending = self
            .pending
            .remove(state)
            .map(|(_, v)| v)
            .filter(|p| p.created.elapsed() < LOGIN_TTL)
            .ok_or("this sign-in has expired or was already used; start again")?;
        let p = self.provider(cfg, false).await?;
        if p.issuer != pending.issuer {
            return Err("the sign-in provider changed during sign-in; start again".into());
        }
        let secret = crate::secrets::read_file(&cfg.client_secret_file)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .map_err(|e| format!("cannot read admin.sso.client_secret_file: {e}"))?;
        let form = format!(
            "grant_type=authorization_code&code={}&redirect_uri={}&client_id={}&client_secret={}&code_verifier={}",
            enc(code),
            enc(&cfg.redirect_url),
            enc(&cfg.client_id),
            enc(secret.trim()),
            enc(&pending.verifier),
        );
        let token_url = p.token.clone();
        let answer = tokio::task::spawn_blocking(move || -> Result<Value, String> {
            let u = Url::parse(&token_url)?;
            let r = http_client::request(
                "POST",
                &u,
                &[
                    ("content-type", "application/x-www-form-urlencoded"),
                    ("accept", "application/json"),
                ],
                form.as_bytes(),
                HTTP_TIMEOUT,
            )
            .map_err(|e| format!("cannot reach the token endpoint: {e}"))?;
            let v: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
            if r.status != 200 {
                let why = v["error"].as_str().unwrap_or("no reason given");
                return Err(format!("the provider refused the sign-in ({why})"));
            }
            Ok(v)
        })
        .await
        .map_err(|_| "sign-in failed".to_string())??;
        let id_token = answer["id_token"]
            .as_str()
            .ok_or("the provider sent no ID token")?;
        let claims = match p.verifier.verify_claims(id_token) {
            Ok(c) => c,
            // The provider may have rotated its keys since they were read.
            Err("the token's signature does not check out") => self
                .provider(cfg, true)
                .await?
                .verifier
                .verify_claims(id_token)
                .map_err(str::to_string)?,
            Err(e) => return Err(e.to_string()),
        };
        check_claims(cfg, &claims, &pending.nonce)
    }

    /// Starts a session for a signed-in user; the bearer token to use.
    pub fn open(&self, email: &str, hours: u64) -> Result<String, String> {
        self.sessions.retain(|_, s| s.expires > Instant::now());
        if self.sessions.len() >= MAX_SESSIONS {
            return Err("too many people are signed in".into());
        }
        let mut b = [0u8; 32];
        getrandom::fill(&mut b).map_err(|_| "no random source".to_string())?;
        let token = format!("{SESSION_PREFIX}{}", hex::encode(b));
        self.sessions.insert(
            auth::hash_key(&token),
            Session {
                email: email.to_string(),
                expires: Instant::now() + Duration::from_secs(hours * 3600),
            },
        );
        Ok(token)
    }

    /// The email of a live session.
    pub fn session(&self, token: &str) -> Option<String> {
        let key = auth::hash_key(token);
        let s = self.sessions.get(&key)?;
        if s.expires > Instant::now() {
            Some(s.email.clone())
        } else {
            drop(s);
            self.sessions.remove(&key);
            None
        }
    }

    pub fn close(&self, token: &str) {
        self.sessions.remove(&auth::hash_key(token));
    }

    /// Ends every session of one user, when their access is taken away.
    pub fn close_user(&self, email: &str) {
        self.sessions
            .retain(|_, s| !s.email.eq_ignore_ascii_case(email));
    }
}

fn check_claims(cfg: &SsoConfig, claims: &Value, nonce: &str) -> Result<SignedIn, String> {
    if claims["nonce"].as_str() != Some(nonce) {
        return Err("the ID token is not for this sign-in".into());
    }
    // With several audiences, the token must say it was issued to us.
    if (claims["aud"].is_array() || claims.get("azp").is_some())
        && claims["azp"].as_str() != Some(cfg.client_id.as_str())
    {
        return Err("the ID token was issued to another client".into());
    }
    let email = claims["email"]
        .as_str()
        .ok_or("the provider did not share an email address; ask for the email scope")?;
    let verified = claims["email_verified"] == Value::Bool(true)
        || claims["email_verified"].as_str() == Some("true");
    let unverified = claims["email_verified"] == Value::Bool(false)
        || claims["email_verified"].as_str() == Some("false");
    if unverified || (!verified && !cfg.trust_unverified_email) {
        return Err("the provider has not verified this email address".into());
    }
    if !crate::config::valid_email(email) {
        return Err("the provider sent an email address that is not valid".into());
    }
    if !cfg.allowed_domains.is_empty() {
        let domain = email.rsplit('@').next().unwrap_or("");
        if !cfg
            .allowed_domains
            .iter()
            .any(|d| d.eq_ignore_ascii_case(domain))
        {
            return Err(format!("{email} is not in an allowed domain"));
        }
    }
    Ok(SignedIn {
        email: email.to_string(),
        name: claims["name"].as_str().unwrap_or("").to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cfg() -> SsoConfig {
        SsoConfig {
            label: "Test".into(),
            issuer: "http://127.0.0.1:1".into(),
            client_id: "dash".into(),
            client_secret_file: "/nonexistent".into(),
            redirect_url: "http://127.0.0.1:9901/auth/callback".into(),
            allowed_domains: vec!["example.com".into()],
            trust_unverified_email: false,
        }
    }

    #[test]
    fn query_values_round_trip() {
        let s = "a b&c=d/é";
        assert_eq!(dec(&enc(s)), s);
        assert_eq!(
            query_param("code=x%2By&state=s+1", "code").as_deref(),
            Some("x+y")
        );
        assert_eq!(
            query_param("code=x%2By&state=s+1", "state").as_deref(),
            Some("s 1")
        );
        assert_eq!(query_param("code=1", "state"), None);
        assert_eq!(dec("%zz%4"), "%zz%4");
    }

    #[test]
    fn claims_must_match_the_sign_in() {
        let c = cfg();
        let ok = json!({ "nonce": "n", "aud": "dash", "email": "ana@example.com", "email_verified": true, "name": "Ana" });
        assert_eq!(check_claims(&c, &ok, "n").unwrap().email, "ana@example.com");
        assert!(check_claims(&c, &ok, "other").is_err());
        let mut v = ok.clone();
        v["email_verified"] = json!(false);
        assert!(check_claims(&c, &v, "n").is_err());
        // No claim at all is refused too, unless the config trusts it.
        let mut v = ok.clone();
        v.as_object_mut().unwrap().remove("email_verified");
        assert!(check_claims(&c, &v, "n").is_err());
        let mut trusting = c.clone();
        trusting.trust_unverified_email = true;
        assert!(check_claims(&trusting, &v, "n").is_ok());
        let mut s = ok.clone();
        s["email_verified"] = json!("true");
        assert!(check_claims(&c, &s, "n").is_ok());
        let mut v = ok.clone();
        v["email"] = json!("ana@elsewhere.com");
        assert!(check_claims(&c, &v, "n").is_err());
        let mut v = ok.clone();
        v["aud"] = json!(["dash", "other"]);
        assert!(check_claims(&c, &v, "n").is_err());
        v["azp"] = json!("dash");
        assert!(check_claims(&c, &v, "n").is_ok());
    }

    #[test]
    fn sessions_open_and_close() {
        let s = Sso::default();
        let t = s.open("ana@example.com", 1).unwrap();
        assert!(t.starts_with(SESSION_PREFIX));
        assert_eq!(s.session(&t).as_deref(), Some("ana@example.com"));
        assert_eq!(s.session("dws_nope"), None);
        s.close_user("ANA@example.com");
        assert_eq!(s.session(&t), None);
    }
}
