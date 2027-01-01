// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Google Secret Manager and Cloud KMS. The access token comes from a
//! credentials file (a service account key, signed here with RS256, or
//! `gcloud auth application-default login`'s refresh token), else the
//! metadata server that GKE, Cloud Run and Compute Engine serve.

use super::{CALL_TIMEOUT, Env, Fetched, b64, enc, pick_field, store_error, utf8};
use crate::http_client::{Url, request};
use serde_json::{Value, json};
use std::time::Duration;

const SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";
const METADATA: &str = "http://metadata.google.internal";
const LOCAL_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) struct Client {
    /// Replaces both APIs' URLs.
    endpoint: Option<String>,
    token: String,
}

impl Client {
    pub(crate) fn new(cfg: Option<&super::GcpConfig>, env: Env) -> Result<Client, String> {
        let def = super::GcpConfig::default();
        let cfg = cfg.unwrap_or(&def);
        let file = if cfg.credentials_file.is_empty() {
            env("GOOGLE_APPLICATION_CREDENTIALS").filter(|f| !f.trim().is_empty())
        } else {
            Some(cfg.credentials_file.clone())
        };
        let token = match file {
            Some(f) => from_file(&f)?,
            None => {
                let host = env("GCE_METADATA_HOST")
                    .map(|h| format!("http://{h}"))
                    .unwrap_or_else(|| METADATA.to_string());
                from_metadata(&host).map_err(|e| {
                    format!(
                        "Google Cloud: no credentials: set secrets.gcp.credentials_file or GOOGLE_APPLICATION_CREDENTIALS, or run on Google Cloud ({e})"
                    )
                })?
            }
        };
        Ok(Client {
            endpoint: (!cfg.endpoint.is_empty())
                .then(|| cfg.endpoint.trim_end_matches('/').to_string()),
            token,
        })
    }

    fn call(
        &self,
        api: &str,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, String> {
        let base = self
            .endpoint
            .clone()
            .unwrap_or_else(|| format!("https://{api}.googleapis.com"));
        let url = Url::parse(&format!("{base}/v1/{path}"))?;
        let auth = format!("Bearer {}", self.token);
        let mut headers = vec![("authorization", auth.as_str())];
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        if !body.is_empty() {
            headers.push(("content-type", "application/json"));
        }
        let what = if api == "cloudkms" {
            "Cloud KMS"
        } else {
            "Secret Manager"
        };
        let r = request(method, &url, &headers, body.as_bytes(), CALL_TIMEOUT)
            .map_err(|e| format!("cannot reach {what}: {e}"))?;
        if !(200..300).contains(&r.status) {
            return Err(store_error(what, r.status, &r.body));
        }
        serde_json::from_slice(&r.body).map_err(|_| format!("{what}'s answer is not JSON"))
    }

    pub(crate) fn secret(&self, name: &str, field: Option<&str>) -> Result<Fetched, String> {
        let v = self.call("secretmanager", "GET", &format!("{name}:access"), None)?;
        let data = v["payload"]["data"]
            .as_str()
            .ok_or("Secret Manager's answer has no payload")?;
        Ok(Fetched {
            value: pick_field(&utf8(b64(data)?)?, field)?,
            // projects/<n>/secrets/<s>/versions/<v>: the number in use.
            version: v["name"]
                .as_str()
                .and_then(|n| n.rsplit('/').next())
                .map(str::to_string),
        })
    }

    pub(crate) fn decrypt(&self, key: &str, ciphertext: &str) -> Result<Fetched, String> {
        let v = self.call(
            "cloudkms",
            "POST",
            &format!("{key}:decrypt"),
            Some(&json!({ "ciphertext": ciphertext })),
        )?;
        let plain = v["plaintext"]
            .as_str()
            .ok_or("Cloud KMS's answer has no plaintext")?;
        Ok(Fetched {
            value: utf8(b64(plain)?)?,
            version: None,
        })
    }
}

fn token_of(r: crate::http_client::Response, what: &str) -> Result<String, String> {
    if r.status != 200 {
        return Err(store_error(what, r.status, &r.body));
    }
    let v: Value =
        serde_json::from_slice(&r.body).map_err(|_| format!("{what}'s answer is not JSON"))?;
    v["access_token"]
        .as_str()
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("{what}'s answer holds no access token"))
}

fn from_metadata(host: &str) -> Result<String, String> {
    let url = Url::parse(&format!(
        "{host}/computeMetadata/v1/instance/service-accounts/default/token"
    ))?;
    let r = request(
        "GET",
        &url,
        &[("metadata-flavor", "Google")],
        b"",
        LOCAL_TIMEOUT,
    )
    .map_err(|e| format!("no metadata server: {e}"))?;
    token_of(r, "the metadata server")
}

fn post_form(url: &str, form: &str, what: &str) -> Result<String, String> {
    let u = Url::parse(url)?;
    super::url_ok("the token URL", url)?;
    let r = request(
        "POST",
        &u,
        &[("content-type", "application/x-www-form-urlencoded")],
        form.as_bytes(),
        CALL_TIMEOUT,
    )
    .map_err(|e| format!("cannot reach {what}: {e}"))?;
    token_of(r, what)
}

fn from_file(path: &str) -> Result<String, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("Google Cloud: cannot read {path}: {e}"))?;
    let v: Value = serde_json::from_str(&text)
        .map_err(|_| format!("Google Cloud: {path} is not a credentials JSON file"))?;
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    match v["type"].as_str() {
        Some("service_account") => {
            let token_uri = match s("token_uri") {
                u if u.is_empty() => "https://oauth2.googleapis.com/token".to_string(),
                u => u,
            };
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or_default();
            let assertion = sign_jwt(&s("client_email"), &token_uri, now, &s("private_key"))?;
            post_form(
                &token_uri,
                &format!(
                    "grant_type={}&assertion={}",
                    enc("urn:ietf:params:oauth:grant-type:jwt-bearer"),
                    enc(&assertion)
                ),
                "Google's token service",
            )
        }
        Some("authorized_user") => post_form(
            "https://oauth2.googleapis.com/token",
            &format!(
                "grant_type=refresh_token&client_id={}&client_secret={}&refresh_token={}",
                enc(&s("client_id")),
                enc(&s("client_secret")),
                enc(&s("refresh_token"))
            ),
            "Google's token service",
        ),
        other => Err(format!(
            "Google Cloud: {path} is a {} credentials file; use a service account key or application-default credentials",
            other.unwrap_or("unknown")
        )),
    }
}

/// The claims of a service account's token request.
fn claims(email: &str, aud: &str, now: u64) -> Value {
    json!({ "iss": email, "scope": SCOPE, "aud": aud, "iat": now, "exp": now + 3600 })
}

/// A JWT signed with the service account's RSA key (RS256).
fn sign_jwt(email: &str, aud: &str, now: u64, pem: &str) -> Result<String, String> {
    use base64::Engine;
    let url = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    if email.is_empty() {
        return Err("Google Cloud: the service account key has no client_email".into());
    }
    let der: String = pem
        .lines()
        .filter(|l| !l.starts_with("-----"))
        .map(str::trim)
        .collect();
    let der = base64::engine::general_purpose::STANDARD
        .decode(der)
        .map_err(|_| "Google Cloud: the service account's private_key is not PEM")?;
    let key = ring::signature::RsaKeyPair::from_pkcs8(&der)
        .map_err(|e| format!("Google Cloud: the service account's private_key: {e}"))?;
    let msg = format!(
        "{}.{}",
        url.encode(br#"{"alg":"RS256","typ":"JWT"}"#),
        url.encode(claims(email, aud, now).to_string())
    );
    let mut sig = vec![0u8; key.public().modulus_len()];
    key.sign(
        &ring::signature::RSA_PKCS1_SHA256,
        &ring::rand::SystemRandom::new(),
        msg.as_bytes(),
        &mut sig,
    )
    .map_err(|_| "Google Cloud: cannot sign the token request")?;
    Ok(format!("{msg}.{}", url.encode(sig)))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{env_of, fake};
    use super::*;

    #[test]
    fn reads_secrets_and_decrypts_with_the_metadata_token() {
        let (base, seen) = fake(|s| {
            let line = s.line.as_str();
            if line.starts_with("GET /computeMetadata/v1/instance/service-accounts/default/token ")
            {
                assert!(s.head.contains("metadata-flavor: Google"));
                return (200, r#"{"access_token":"ya29.x","expires_in":3599}"#.into());
            }
            if !s.head.contains("authorization: Bearer ya29.x") {
                return (401, r#"{"error":{"message":"no auth"}}"#.into());
            }
            if line.starts_with("GET /v1/projects/p/secrets/db/versions/latest:access ") {
                // {"pw":"s3"}
                return (
                    200,
                    r#"{"name":"projects/123/secrets/db/versions/4","payload":{"data":"eyJwdyI6InMzIn0="}}"#.into(),
                );
            }
            if line.starts_with(
                "POST /v1/projects/p/locations/global/keyRings/r/cryptoKeys/k:decrypt ",
            ) {
                assert!(s.body.contains(r#""ciphertext":"Y3Q=""#));
                return (200, r#"{"plaintext":"aGVsbG8="}"#.into());
            }
            (
                404,
                r#"{"error":{"message":"Secret [x] not found"}}"#.into(),
            )
        });
        let host = base.trim_start_matches("http://");
        let cfg = super::super::GcpConfig {
            credentials_file: String::new(),
            endpoint: base.clone(),
        };
        let c = Client::new(Some(&cfg), &env_of(&[("GCE_METADATA_HOST", host)])).unwrap();
        let f = c
            .secret("projects/p/secrets/db/versions/latest", Some("pw"))
            .unwrap();
        assert_eq!((f.value.as_str(), f.version.as_deref()), ("s3", Some("4")));
        let k = c
            .decrypt(
                "projects/p/locations/global/keyRings/r/cryptoKeys/k",
                "Y3Q=",
            )
            .unwrap();
        assert_eq!(k.value, "hello");
        let e = c
            .secret("projects/p/secrets/x/versions/latest", None)
            .unwrap_err();
        assert!(e.contains("404: Secret [x] not found"), "{e}");
        assert_eq!(seen.lock().unwrap().len(), 4);
    }

    #[test]
    fn service_account_claims_and_bad_keys() {
        let c = claims(
            "gw@p.iam.gserviceaccount.com",
            "https://oauth2.googleapis.com/token",
            100,
        );
        assert_eq!(c["exp"], 3700);
        assert_eq!(c["scope"], SCOPE);
        let e = sign_jwt(
            "a@b",
            "https://t",
            0,
            "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----",
        )
        .unwrap_err();
        assert!(e.contains("private_key"), "{e}");
        let dir = std::env::temp_dir().join(format!("dwarpal-gcp-{}", std::process::id()));
        std::fs::write(&dir, r#"{"type":"external_account"}"#).unwrap();
        let e = from_file(dir.to_str().unwrap()).unwrap_err();
        assert!(e.contains("external_account"), "{e}");
        let _ = std::fs::remove_file(&dir);
    }
}
