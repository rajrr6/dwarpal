// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Azure Key Vault secrets. The token comes from an app's client secret,
//! an AKS workload identity token, or the machine's managed identity (App
//! Service's identity endpoint, else the instance metadata service).

use super::{AzureConfig, CALL_TIMEOUT, Env, Fetched, enc, pick_field, store_error};
use crate::http_client::{Url, request};
use serde_json::Value;
use std::time::Duration;

const RESOURCE: &str = "https://vault.azure.net";
const IMDS: &str = "http://169.254.169.254";
const AUTHORITY: &str = "https://login.microsoftonline.com";
const LOCAL_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) struct Client {
    endpoint: Option<String>,
    token: String,
}

impl Client {
    pub(crate) fn new(cfg: Option<&AzureConfig>, env: Env) -> Result<Client, String> {
        Client::with_imds(cfg, env, IMDS)
    }

    fn with_imds(cfg: Option<&AzureConfig>, env: Env, imds: &str) -> Result<Client, String> {
        let def = AzureConfig::default();
        let cfg = cfg.unwrap_or(&def);
        let get = |v: &str, k: &str| {
            if v.is_empty() {
                env(k)
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
            } else {
                Some(v.to_string())
            }
        };
        let tenant = get(&cfg.tenant_id, "AZURE_TENANT_ID");
        let client = get(&cfg.client_id, "AZURE_CLIENT_ID");
        let authority = env("AZURE_AUTHORITY_HOST")
            .filter(|a| !a.trim().is_empty())
            .unwrap_or_else(|| AUTHORITY.to_string());
        let authority = authority.trim_end_matches('/');
        let scope = format!("{RESOURCE}/.default");
        let token = if !cfg.client_secret_env.is_empty() {
            let secret = env(&cfg.client_secret_env)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    format!(
                        "Azure: environment variable {} is not set",
                        cfg.client_secret_env
                    )
                })?;
            let (Some(tenant), Some(client)) = (tenant, client) else {
                return Err("Azure: a client secret needs tenant_id and client_id".into());
            };
            post_form(
                &format!("{authority}/{tenant}/oauth2/v2.0/token"),
                &format!(
                    "grant_type=client_credentials&client_id={}&client_secret={}&scope={}",
                    enc(&client),
                    enc(secret.trim()),
                    enc(&scope)
                ),
            )?
        } else if let Some(file) =
            env("AZURE_FEDERATED_TOKEN_FILE").filter(|f| !f.trim().is_empty())
        {
            let (Some(tenant), Some(client)) = (tenant, client) else {
                return Err(
                    "Azure workload identity needs AZURE_TENANT_ID and AZURE_CLIENT_ID".into(),
                );
            };
            let assertion = std::fs::read_to_string(&file)
                .map_err(|e| format!("Azure: cannot read {file}: {e}"))?;
            post_form(
                &format!("{authority}/{tenant}/oauth2/v2.0/token"),
                &format!(
                    "grant_type=client_credentials&client_id={}&client_assertion_type={}&client_assertion={}&scope={}",
                    enc(&client),
                    enc("urn:ietf:params:oauth:client-assertion-type:jwt-bearer"),
                    enc(assertion.trim()),
                    enc(&scope)
                ),
            )?
        } else {
            managed_identity(env, imds, client.as_deref()).map_err(|e| {
                format!("Azure: no credentials: set tenant_id, client_id and client_secret_env, or run with a managed identity ({e})")
            })?
        };
        Ok(Client {
            endpoint: (!cfg.endpoint.is_empty())
                .then(|| cfg.endpoint.trim_end_matches('/').to_string()),
            token,
        })
    }

    pub(crate) fn secret(
        &self,
        vault: &str,
        name: &str,
        version: Option<&str>,
        field: Option<&str>,
    ) -> Result<Fetched, String> {
        let base = self
            .endpoint
            .clone()
            .unwrap_or_else(|| format!("https://{vault}.vault.azure.net"));
        let url = Url::parse(&format!(
            "{base}/secrets/{name}/{}?api-version=7.4",
            version.unwrap_or("")
        ))?;
        let auth = format!("Bearer {}", self.token);
        let r = request("GET", &url, &[("authorization", &auth)], b"", CALL_TIMEOUT)
            .map_err(|e| format!("cannot reach Azure Key Vault {vault}: {e}"))?;
        if r.status != 200 {
            return Err(store_error("Azure Key Vault", r.status, &r.body));
        }
        let v: Value =
            serde_json::from_slice(&r.body).map_err(|_| "Azure Key Vault's answer is not JSON")?;
        let value = v["value"]
            .as_str()
            .ok_or("Azure Key Vault's answer has no value")?;
        Ok(Fetched {
            value: pick_field(value, field)?,
            // .../secrets/<name>/<version>
            version: v["id"]
                .as_str()
                .and_then(|i| i.rsplit('/').next())
                .map(str::to_string),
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

fn post_form(url: &str, form: &str) -> Result<String, String> {
    super::url_ok("the Azure sign-in URL", url)?;
    let u = Url::parse(url)?;
    let r = request(
        "POST",
        &u,
        &[("content-type", "application/x-www-form-urlencoded")],
        form.as_bytes(),
        CALL_TIMEOUT,
    )
    .map_err(|e| format!("cannot reach Azure sign-in: {e}"))?;
    token_of(r, "Azure sign-in")
}

fn managed_identity(env: Env, imds: &str, client: Option<&str>) -> Result<String, String> {
    let id = client
        .map(|c| format!("&client_id={}", enc(c)))
        .unwrap_or_default();
    // App Service and Functions.
    if let (Some(endpoint), Some(header)) = (env("IDENTITY_ENDPOINT"), env("IDENTITY_HEADER")) {
        let u = Url::parse(&format!(
            "{endpoint}?api-version=2019-08-01&resource={}{id}",
            enc(RESOURCE)
        ))?;
        let r = request(
            "GET",
            &u,
            &[("x-identity-header", &header)],
            b"",
            LOCAL_TIMEOUT,
        )
        .map_err(|e| format!("identity endpoint: {e}"))?;
        return token_of(r, "the identity endpoint");
    }
    let u = Url::parse(&format!(
        "{imds}/metadata/identity/oauth2/token?api-version=2018-02-01&resource={}{id}",
        enc(RESOURCE)
    ))?;
    let r = request("GET", &u, &[("metadata", "true")], b"", LOCAL_TIMEOUT)
        .map_err(|e| format!("no instance metadata: {e}"))?;
    token_of(r, "the instance metadata service")
}

#[cfg(test)]
mod tests {
    use super::super::tests::{env_of, fake};
    use super::*;

    #[test]
    fn reads_with_a_client_secret_and_a_managed_identity() {
        let (base, seen) = fake(|s| {
            let line = s.line.as_str();
            if line.starts_with("POST /tenant-1/oauth2/v2.0/token ") {
                assert!(s.body.contains("client_secret=cs") && s.body.contains("client_id=app"));
                return (200, r#"{"access_token":"app-tok"}"#.into());
            }
            if line.starts_with("GET /metadata/identity/oauth2/token?") {
                assert!(s.head.contains("metadata: true"));
                return (200, r#"{"access_token":"mi-tok"}"#.into());
            }
            if !(s.head.contains("authorization: Bearer app-tok")
                || s.head.contains("authorization: Bearer mi-tok"))
            {
                return (401, r#"{"error":{"message":"bad token"}}"#.into());
            }
            if line.starts_with("GET /secrets/db-pass/?api-version=7.4 ") {
                return (
                    200,
                    r#"{"value":"{\"pw\":\"az1\"}","id":"https://v.vault.azure.net/secrets/db-pass/abc"}"#.into(),
                );
            }
            (404, r#"{"error":{"code":"SecretNotFound","message":"A secret with (name/id) x was not found"}}"#.into())
        });
        let cfg = AzureConfig {
            tenant_id: "tenant-1".into(),
            client_id: "app".into(),
            client_secret_env: "APP_SECRET".into(),
            endpoint: base.clone(),
        };
        let env = env_of(&[("APP_SECRET", "cs"), ("AZURE_AUTHORITY_HOST", &base)]);
        let c = Client::new(Some(&cfg), &env).unwrap();
        let f = c.secret("v", "db-pass", None, Some("pw")).unwrap();
        assert_eq!(
            (f.value.as_str(), f.version.as_deref()),
            ("az1", Some("abc"))
        );
        assert!(
            c.secret("v", "x", None, None)
                .unwrap_err()
                .contains("was not found")
        );

        let mi = AzureConfig {
            endpoint: base.clone(),
            ..AzureConfig::default()
        };
        let c = Client::with_imds(Some(&mi), &env_of(&[]), &base).unwrap();
        assert_eq!(
            c.secret("v", "db-pass", None, None).unwrap().value,
            r#"{"pw":"az1"}"#
        );
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|s| s.line.contains("resource=https%3A%2F%2Fvault.azure.net"))
        );
        let e = Client::new(
            Some(&AzureConfig {
                client_secret_env: "APP_SECRET".into(),
                ..AzureConfig::default()
            }),
            &env,
        )
        .err()
        .unwrap();
        assert!(e.contains("needs tenant_id"), "{e}");
    }
}
