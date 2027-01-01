// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! HashiCorp Vault (and OpenBao): KV version 1 and 2 reads, signed in with
//! a token, AppRole or the pod's Kubernetes service account.

use super::{CALL_TIMEOUT, Env, Fetched, VaultAuth, VaultConfig, pick, store_error};
use crate::http_client::{Url, request_with};
use serde_json::{Value, json};
use std::sync::Arc;

pub(crate) struct Client {
    base: String,
    namespace: String,
    token: String,
    /// The token came from signing in, so it is given back at the end.
    own_token: bool,
    tls: Option<Arc<rustls::ClientConfig>>,
}

impl Client {
    pub(crate) fn login(cfg: Option<&VaultConfig>, env: Env) -> Result<Client, String> {
        let def = VaultConfig::default();
        let cfg = cfg.unwrap_or(&def);
        let address = if cfg.address.is_empty() {
            env("VAULT_ADDR").ok_or("set secrets.vault.address or VAULT_ADDR")?
        } else {
            cfg.address.clone()
        };
        super::url_ok("Vault address", &address)?;
        let namespace = if cfg.namespace.is_empty() {
            env("VAULT_NAMESPACE").unwrap_or_default()
        } else {
            cfg.namespace.clone()
        };
        let tls = if cfg.ca_file.is_empty() {
            None
        } else {
            let pem = std::fs::read(&cfg.ca_file)
                .map_err(|e| format!("cannot read secrets.vault.ca_file: {e}"))?;
            Some(crate::kube::tls_trusting(&pem, "secrets.vault.ca_file")?)
        };
        let mut c = Client {
            base: address.trim_end_matches('/').to_string(),
            namespace,
            token: String::new(),
            own_token: false,
            tls,
        };
        let var = |n: &str, default: &str| {
            let n = if n.is_empty() { default } else { n };
            env(n)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .ok_or_else(|| format!("Vault sign-in: environment variable {n} is not set"))
        };
        match cfg.auth {
            VaultAuth::Token => c.token = var(&cfg.token_env, "VAULT_TOKEN")?,
            VaultAuth::Approle => {
                let body = json!({
                    "role_id": var(&cfg.role_id_env, "VAULT_ROLE_ID")?,
                    "secret_id": var(&cfg.secret_id_env, "VAULT_SECRET_ID")?,
                });
                c.sign_in(mount(cfg, "approle"), &body)?;
            }
            VaultAuth::Kubernetes => {
                let file = if cfg.jwt_file.is_empty() {
                    format!("{}/token", crate::config::SERVICE_ACCOUNT_DIR)
                } else {
                    cfg.jwt_file.clone()
                };
                let jwt = std::fs::read_to_string(&file)
                    .map_err(|e| format!("Vault sign-in: cannot read {file}: {e}"))?;
                let body = json!({ "role": cfg.role, "jwt": jwt.trim() });
                c.sign_in(mount(cfg, "kubernetes"), &body)?;
            }
        }
        Ok(c)
    }

    fn sign_in(&mut self, mount: &str, body: &Value) -> Result<(), String> {
        let v = self.call("POST", &format!("auth/{mount}/login"), Some(body))?;
        self.token = v["auth"]["client_token"]
            .as_str()
            .filter(|t| !t.is_empty())
            .ok_or("Vault's sign-in answer holds no token")?
            .to_string();
        self.own_token = true;
        Ok(())
    }

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let url = Url::parse(&format!("{}/v1/{path}", self.base))?;
        let mut headers: Vec<(&str, &str)> = Vec::new();
        if !self.token.is_empty() {
            headers.push(("x-vault-token", &self.token));
        }
        if !self.namespace.is_empty() {
            headers.push(("x-vault-namespace", &self.namespace));
        }
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        if !body.is_empty() {
            headers.push(("content-type", "application/json"));
        }
        let r = request_with(
            method,
            &url,
            &headers,
            body.as_bytes(),
            CALL_TIMEOUT,
            self.tls.clone(),
            crate::http_client::MAX_BODY,
        )
        .map_err(|e| format!("cannot reach Vault at {}: {e}", self.base))?;
        if !(200..300).contains(&r.status) {
            return Err(store_error("Vault", r.status, &r.body));
        }
        if r.body.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&r.body).map_err(|_| "Vault's answer is not JSON".into())
    }

    /// Reads `path`; a KV version 2 answer's inner data is used.
    pub(crate) fn read(&self, path: &str, field: Option<&str>) -> Result<Fetched, String> {
        let v = self.call("GET", path, None)?;
        let data = &v["data"];
        let kv2 = data["data"].is_object() && data["metadata"].is_object();
        if kv2 {
            let version = data["metadata"]["version"].as_u64().map(|n| n.to_string());
            Ok(Fetched {
                value: pick(&data["data"], field)?,
                version,
            })
        } else if data.is_object() {
            Ok(Fetched {
                value: pick(data, field)?,
                version: None,
            })
        } else {
            Err(format!(
                "Vault has no data at {path} (for KV version 2, the path has /data/ after the mount)"
            ))
        }
    }

    /// Gives back a token made by signing in, so none pile up.
    pub(crate) fn logout(self) {
        if self.own_token
            && let Err(e) = self.call("POST", "auth/token/revoke-self", None)
        {
            log::debug!("Vault token revoke: {e}");
        }
    }
}

fn mount<'a>(cfg: &'a VaultConfig, default: &'a str) -> &'a str {
    if cfg.mount.is_empty() {
        default
    } else {
        cfg.mount.trim_matches('/')
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{env_of, fake};
    use super::*;

    fn cfg(base: &str, extra: &str) -> VaultConfig {
        toml::from_str(&format!("address = \"{base}\"\n{extra}")).unwrap()
    }

    #[test]
    fn reads_kv2_and_kv1_with_a_token() {
        let (base, seen) = fake(|s| {
            if !s.head.contains("x-vault-token: t0k") {
                return (403, r#"{"errors":["permission denied"]}"#.into());
            }
            match s.line.as_str() {
                l if l.starts_with("GET /v1/secret/data/app ") => (
                    200,
                    r#"{"data":{"data":{"pw":"hunter2","user":"gw"},"metadata":{"version":7}}}"#
                        .into(),
                ),
                l if l.starts_with("GET /v1/kv1/app ") => (200, r#"{"data":{"key":"k1"}}"#.into()),
                _ => (404, r#"{"errors":[]}"#.into()),
            }
        });
        let c = Client::login(
            Some(&cfg(&base, "namespace = \"team\"")),
            &env_of(&[("VAULT_TOKEN", "t0k")]),
        )
        .unwrap();
        let f = c.read("secret/data/app", Some("pw")).unwrap();
        assert_eq!(
            (f.value.as_str(), f.version.as_deref()),
            ("hunter2", Some("7"))
        );
        assert!(
            c.read("secret/data/app", None)
                .unwrap_err()
                .contains("several fields")
        );
        assert_eq!(c.read("kv1/app", None).unwrap().value, "k1");
        assert!(
            c.read("secret/data/none", None)
                .unwrap_err()
                .contains("404")
        );
        assert!(
            seen.lock().unwrap()[0]
                .head
                .contains("x-vault-namespace: team")
        );
        c.logout();
        // A token given by the operator is never revoked.
        assert!(
            !seen
                .lock()
                .unwrap()
                .iter()
                .any(|s| s.line.contains("revoke"))
        );

        let bad =
            Client::login(Some(&cfg(&base, "")), &env_of(&[("VAULT_TOKEN", "nope")])).unwrap();
        assert!(
            bad.read("secret/data/app", None)
                .unwrap_err()
                .contains("403: permission denied")
        );
        assert!(
            Client::login(Some(&cfg(&base, "")), &env_of(&[]))
                .err()
                .unwrap()
                .contains("VAULT_TOKEN")
        );
    }

    #[test]
    fn signs_in_with_approle_and_kubernetes_and_gives_the_token_back() {
        let (base, seen) = fake(|s| match s.line.as_str() {
            l if l.starts_with("POST /v1/auth/approle/login ") => {
                assert!(
                    s.body.contains(r#""role_id":"r""#) && s.body.contains(r#""secret_id":"s""#)
                );
                (200, r#"{"auth":{"client_token":"fromlogin"}}"#.into())
            }
            l if l.starts_with("POST /v1/auth/k8s-east/login ") => {
                assert!(s.body.contains(r#""role":"gw""#) && s.body.contains(r#""jwt":"sa-jwt""#));
                (200, r#"{"auth":{"client_token":"fromk8s"}}"#.into())
            }
            l if l.starts_with("POST /v1/auth/token/revoke-self ") => (204, String::new()),
            l if l.starts_with("GET /v1/kv/x ") && s.head.contains("x-vault-token: from") => {
                (200, r#"{"data":{"v":"ok"}}"#.into())
            }
            _ => (403, r#"{"errors":["denied"]}"#.into()),
        });
        let c = Client::login(
            Some(&cfg(&base, "auth = \"approle\"")),
            &env_of(&[("VAULT_ROLE_ID", "r"), ("VAULT_SECRET_ID", "s")]),
        )
        .unwrap();
        assert_eq!(c.read("kv/x", None).unwrap().value, "ok");
        c.logout();
        let jwt = std::env::temp_dir().join(format!("dwarpal-vault-jwt-{}", std::process::id()));
        std::fs::write(&jwt, "sa-jwt\n").unwrap();
        let k = Client::login(
            Some(&cfg(
                &base,
                &format!(
                    "auth = \"kubernetes\"\nrole = \"gw\"\nmount = \"k8s-east\"\njwt_file = \"{}\"",
                    jwt.display()
                ),
            )),
            &env_of(&[]),
        )
        .unwrap();
        assert_eq!(k.read("kv/x", None).unwrap().value, "ok");
        k.logout();
        let _ = std::fs::remove_file(&jwt);
        let revokes = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.line.contains("revoke-self"))
            .count();
        assert_eq!(revokes, 2);
    }
}
