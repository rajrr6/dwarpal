// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Secrets from HashiCorp Vault and cloud key services, in place of
//! environment variables.
//!
//! Every setting that names a secret names an environment variable
//! (`key_env`, `password_env`, `secret_env`, ...) or a file
//! (`sign_secret_file`, `hmac_secret_file`, ...). `[secrets.env]` says
//! where such a variable's value really comes from:
//!
//! ```toml
//! [secrets.env]
//! OPENAI_KEY     = "vault:secret/data/dwarpal#openai"
//! SMTP_PASSWORD  = "aws-sm:prod/smtp#password"
//! CLUSTER_SECRET = "aws-kms:AQICAHh..."          # ciphertext, decrypted at start
//! REDIS_PASSWORD = "gcp-sm:projects/p/secrets/redis"
//! JWT_HMAC       = "azure-kv:my-vault/jwt-hmac"
//! ```
//!
//! and a file setting takes `secret:NAME` to read one of them:
//! `hmac_secret_file = "secret:JWT_HMAC"`.
//!
//! Values are fetched before the gateway starts (a failure stops it, so it
//! never runs with a missing secret), again on each reload that changes
//! `[secrets]`, and every `refresh_secs`. A failed refresh keeps the last
//! good value. When a value changes, the live config is built again so
//! LLM keys, upstream signing secrets and JWT secrets take the new one.
//!
//! Values live only in this process's memory: never in the config file,
//! the fleet's store, logs, the dashboard or the admin API, which show
//! where each comes from, its version and when it was fetched.

mod aws;
mod azure;
mod gcp;
mod vault;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::Duration;

// ---- config --------------------------------------------------------------

/// `[secrets]`: where variables named by `*_env` settings come from.
/// Belongs to each machine: it is never shared with the fleet, because
/// each gateway signs in to Vault or its cloud with its own identity.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SecretsConfig {
    /// Seconds between fetches, so rotated secrets are picked up. 0: only
    /// at start and on a reload that changes `[secrets]`.
    #[serde(
        default = "default_refresh",
        skip_serializing_if = "is_default_refresh"
    )]
    pub refresh_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault: Option<VaultConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aws: Option<AwsConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gcp: Option<GcpConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub azure: Option<AzureConfig>,
    /// Variable name = where its value comes from. See [`Reference`].
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

fn default_refresh() -> u64 {
    300
}

fn is_default_refresh(n: &u64) -> bool {
    *n == default_refresh()
}

/// `[secrets.vault]`: a HashiCorp Vault (or OpenBao) server.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct VaultConfig {
    /// Such as `https://vault.internal:8200`. Empty: `VAULT_ADDR`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
    /// Vault Enterprise namespace. Empty: `VAULT_NAMESPACE`, else none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub namespace: String,
    /// The server's certificate authority, PEM. Empty: the system's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ca_file: String,
    #[serde(default)]
    pub auth: VaultAuth,
    /// `token`: the variable holding the token (default `VAULT_TOKEN`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token_env: String,
    /// `approle`: variables holding the role id and secret id (default
    /// `VAULT_ROLE_ID` and `VAULT_SECRET_ID`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role_id_env: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub secret_id_env: String,
    /// `kubernetes`: the Vault role to sign in as.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role: String,
    /// `kubernetes`: the service account token (default the pod's own).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub jwt_file: String,
    /// Where the auth method is mounted. Empty: `approle` or `kubernetes`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mount: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VaultAuth {
    /// A token from the environment.
    #[default]
    Token,
    /// Role id and secret id, signed in again on each fetch.
    Approle,
    /// The pod's service account token.
    Kubernetes,
}

/// `[secrets.aws]`: AWS Secrets Manager and KMS. Credentials come from the
/// usual places, in this order: `AWS_ACCESS_KEY_ID` and
/// `AWS_SECRET_ACCESS_KEY` (and `AWS_SESSION_TOKEN`); a web identity token
/// (`AWS_WEB_IDENTITY_TOKEN_FILE` and `AWS_ROLE_ARN`, as EKS sets); the
/// ECS or EKS Pod Identity agent; the EC2 instance's role.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct AwsConfig {
    /// Such as `eu-west-1`. Empty: `AWS_REGION`, else `AWS_DEFAULT_REGION`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub region: String,
    /// One URL for Secrets Manager, KMS and STS, for a VPC endpoint or
    /// LocalStack. Empty: AWS's regional endpoints.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub endpoint: String,
}

/// `[secrets.gcp]`: Google Secret Manager and Cloud KMS. The token comes
/// from `credentials_file` (a service account key or `gcloud auth
/// application-default login`'s file), else `GOOGLE_APPLICATION_CREDENTIALS`,
/// else the metadata server (GKE, Cloud Run, Compute Engine).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct GcpConfig {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub credentials_file: String,
    /// One URL for both APIs, for a private endpoint or a test server.
    /// Empty: Google's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub endpoint: String,
}

/// `[secrets.azure]`: Azure Key Vault. With `tenant_id`, `client_id` and
/// `client_secret_env` the gateway signs in as that app; with
/// `AZURE_FEDERATED_TOKEN_FILE` set (AKS workload identity) it uses that
/// token; otherwise the machine's managed identity.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct AzureConfig {
    /// Empty: `AZURE_TENANT_ID`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tenant_id: String,
    /// The app, or the user-assigned managed identity. Empty:
    /// `AZURE_CLIENT_ID`, else the system-assigned identity.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_id: String,
    /// The variable holding the app's client secret.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_secret_env: String,
    /// Replaces `https://<vault>.vault.azure.net`, for a private endpoint,
    /// another Azure cloud or a test server.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub endpoint: String,
}

fn env_name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !n.as_bytes()[0].is_ascii_digit()
}

fn url_ok(what: &str, url: &str) -> Result<(), String> {
    let u = crate::http_client::Url::parse(url).map_err(|e| format!("{what}: {e}"))?;
    if !u.tls && !u.is_loopback() {
        return Err(format!(
            "{what} must be https:// (http:// only to this machine), or secrets would cross the network in clear text"
        ));
    }
    Ok(())
}

/// Checks `[secrets]` without fetching anything.
pub fn validate(c: &SecretsConfig) -> Result<(), String> {
    if c.refresh_secs != 0 && !(10..=86_400).contains(&c.refresh_secs) {
        return Err("secrets.refresh_secs must be 0 (off) or 10 to 86400".into());
    }
    for (name, r) in &c.env {
        if !env_name_ok(name) {
            return Err(format!(
                "secrets.env: '{name}' is not an environment variable name"
            ));
        }
        let r = Reference::parse(r).map_err(|e| format!("secrets.env.{name}: {e}"))?;
        if let Reference::Env(other) = &r
            && c.env.contains_key(other)
        {
            return Err(format!(
                "secrets.env.{name}: env:{other} names another entry; name where its value comes from instead"
            ));
        }
        if matches!(r, Reference::Vault { .. })
            && c.vault.as_ref().is_none_or(|v| v.address.is_empty())
            && std::env::var_os("VAULT_ADDR").is_none()
        {
            return Err(format!(
                "secrets.env.{name} reads from Vault: set secrets.vault.address or VAULT_ADDR"
            ));
        }
    }
    if let Some(v) = &c.vault {
        if !v.address.is_empty() {
            url_ok("secrets.vault.address", &v.address)?;
        }
        for (k, n) in [
            ("token_env", &v.token_env),
            ("role_id_env", &v.role_id_env),
            ("secret_id_env", &v.secret_id_env),
        ] {
            if !n.is_empty() && !env_name_ok(n) {
                return Err(format!(
                    "secrets.vault.{k} must be an environment variable name"
                ));
            }
        }
        if v.auth == VaultAuth::Kubernetes && v.role.is_empty() {
            return Err("secrets.vault.auth = \"kubernetes\" needs role".into());
        }
        if !v.mount.is_empty()
            && !v
                .mount
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'/'))
        {
            return Err("secrets.vault.mount is not a mount path".into());
        }
    }
    if let Some(a) = &c.aws
        && !a.endpoint.is_empty()
    {
        url_ok("secrets.aws.endpoint", &a.endpoint)?;
    }
    if let Some(g) = &c.gcp
        && !g.endpoint.is_empty()
    {
        url_ok("secrets.gcp.endpoint", &g.endpoint)?;
    }
    if let Some(a) = &c.azure {
        if !a.endpoint.is_empty() {
            url_ok("secrets.azure.endpoint", &a.endpoint)?;
        }
        if !a.client_secret_env.is_empty() && !env_name_ok(&a.client_secret_env) {
            return Err(
                "secrets.azure.client_secret_env must be an environment variable name".into(),
            );
        }
    }
    Ok(())
}

/// Checks that each `secret:NAME` a file setting gives is in
/// `[secrets.env]`. `settings` are (setting, value) pairs.
pub fn validate_file_refs<'a>(
    c: Option<&SecretsConfig>,
    settings: impl IntoIterator<Item = (String, &'a str)>,
) -> Result<(), String> {
    for (setting, value) in settings {
        let Some(name) = value.strip_prefix(SECRET_FILE_PREFIX) else {
            continue;
        };
        if !c.is_some_and(|c| c.env.contains_key(name)) {
            return Err(format!(
                "{setting} = \"{value}\": add {name} to [secrets.env], saying where it comes from"
            ));
        }
    }
    Ok(())
}

// ---- references ----------------------------------------------------------

/// Where one value comes from: the text after a variable's name in
/// `[secrets.env]`. `#field` picks one field of a JSON value (Vault always
/// holds one; it may be left out when there is only one field).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reference {
    /// `env:NAME`: another environment variable.
    Env(String),
    /// `file:/path`: a file's contents, such as a mounted secret.
    File(String),
    /// `vault:secret/data/app#field`: a Vault path under `/v1/`, KV
    /// version 1 or 2.
    Vault { path: String, field: Option<String> },
    /// `aws-sm:name-or-arn#field`: AWS Secrets Manager.
    AwsSecret { id: String, field: Option<String> },
    /// `aws-kms:<base64 ciphertext>`: decrypted with AWS KMS.
    AwsKms { ciphertext: String },
    /// `gcp-sm:projects/p/secrets/s[/versions/v]#field`: Google Secret
    /// Manager, version `latest` when none is given.
    GcpSecret { name: String, field: Option<String> },
    /// `gcp-kms:projects/p/locations/l/keyRings/r/cryptoKeys/k:<base64>`:
    /// decrypted with Cloud KMS.
    GcpKms { key: String, ciphertext: String },
    /// `azure-kv:vault-name/secret-name[/version]#field`: Azure Key Vault.
    AzureSecret {
        vault: String,
        name: String,
        version: Option<String>,
        field: Option<String>,
    },
}

const SECRET_FILE_PREFIX: &str = "secret:";

fn split_field(s: &str) -> (&str, Option<String>) {
    match s.split_once('#') {
        Some((a, f)) => (a, Some(f.to_string())),
        None => (s, None),
    }
}

fn base64_ok(s: &str) -> bool {
    use base64::Engine;
    !s.is_empty() && base64::engine::general_purpose::STANDARD.decode(s).is_ok()
}

fn path_ok(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('/')
        && !s.split('/').any(|p| p.is_empty() || p == "." || p == "..")
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/' | b'@' | b'+' | b'=')
        })
}

impl Reference {
    pub fn parse(s: &str) -> Result<Reference, String> {
        let (scheme, rest) = s.split_once(':').ok_or_else(|| {
            format!("'{s}' needs a source, such as vault:, aws-sm:, aws-kms:, gcp-sm:, gcp-kms:, azure-kv:, env: or file:")
        })?;
        let field_ok = |f: &Option<String>| f.as_deref().is_none_or(|f| !f.is_empty());
        let r = match scheme {
            "env" => {
                if !env_name_ok(rest) {
                    return Err(format!("env:{rest}: not an environment variable name"));
                }
                Reference::Env(rest.to_string())
            }
            "file" => {
                if !rest.starts_with('/') {
                    return Err(format!("file:{rest}: give an absolute path"));
                }
                Reference::File(rest.to_string())
            }
            "vault" => {
                let (path, field) = split_field(rest);
                if !path_ok(path) || !field_ok(&field) {
                    return Err(format!(
                        "vault:{rest}: give the path under /v1/ and the field, such as vault:secret/data/app#password"
                    ));
                }
                Reference::Vault {
                    path: path.to_string(),
                    field,
                }
            }
            "aws-sm" => {
                let (id, field) = split_field(rest);
                if id.is_empty() || id.len() > 2048 || !field_ok(&field) {
                    return Err(format!("aws-sm:{rest}: give the secret's name or ARN"));
                }
                Reference::AwsSecret {
                    id: id.to_string(),
                    field,
                }
            }
            "aws-kms" => {
                if !base64_ok(rest) {
                    return Err(
                        "aws-kms: give the ciphertext, base64, as `aws kms encrypt` prints it"
                            .into(),
                    );
                }
                Reference::AwsKms {
                    ciphertext: rest.to_string(),
                }
            }
            "gcp-sm" => {
                let (name, field) = split_field(rest);
                let parts: Vec<&str> = name.split('/').collect();
                let shape = matches!(parts.as_slice(), ["projects", _, "secrets", _])
                    || matches!(
                        parts.as_slice(),
                        ["projects", _, "secrets", _, "versions", _]
                    );
                if !shape || !path_ok(name) || !field_ok(&field) {
                    return Err(format!(
                        "gcp-sm:{rest}: give projects/<project>/secrets/<name>, and /versions/<n> for a version other than the latest"
                    ));
                }
                let name = if parts.len() == 4 {
                    format!("{name}/versions/latest")
                } else {
                    name.to_string()
                };
                Reference::GcpSecret { name, field }
            }
            "gcp-kms" => {
                let bad = || {
                    format!(
                        "gcp-kms:{rest}: give projects/<p>/locations/<l>/keyRings/<r>/cryptoKeys/<k>:<base64 ciphertext>"
                    )
                };
                let (key, ct) = rest.rsplit_once(':').ok_or_else(bad)?;
                let parts: Vec<&str> = key.split('/').collect();
                if !matches!(
                    parts.as_slice(),
                    [
                        "projects",
                        _,
                        "locations",
                        _,
                        "keyRings",
                        _,
                        "cryptoKeys",
                        _
                    ]
                ) || !path_ok(key)
                    || !base64_ok(ct)
                {
                    return Err(bad());
                }
                Reference::GcpKms {
                    key: key.to_string(),
                    ciphertext: ct.to_string(),
                }
            }
            "azure-kv" => {
                let (p, field) = split_field(rest);
                let parts: Vec<&str> = p.split('/').collect();
                let name_ok = |n: &str| {
                    !n.is_empty()
                        && n.len() <= 127
                        && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                };
                let (vault, name, version) = match parts.as_slice() {
                    [v, n] => (*v, *n, None),
                    [v, n, ver] => (*v, *n, Some(ver.to_string())),
                    _ => ("", "", None),
                };
                if !name_ok(vault)
                    || !name_ok(name)
                    || version.as_deref().is_some_and(|v| !name_ok(v))
                    || !field_ok(&field)
                {
                    return Err(format!(
                        "azure-kv:{rest}: give <vault name>/<secret name>, and /<version> for one other than the latest"
                    ));
                }
                Reference::AzureSecret {
                    vault: vault.to_string(),
                    name: name.to_string(),
                    version,
                    field,
                }
            }
            other => {
                return Err(format!(
                    "'{other}:' is not a source; use vault:, aws-sm:, aws-kms:, gcp-sm:, gcp-kms:, azure-kv:, env: or file:"
                ));
            }
        };
        Ok(r)
    }

    /// The source's short name, for the dashboard.
    pub fn kind(&self) -> &'static str {
        match self {
            Reference::Env(_) => "env",
            Reference::File(_) => "file",
            Reference::Vault { .. } => "vault",
            Reference::AwsSecret { .. } => "aws-sm",
            Reference::AwsKms { .. } => "aws-kms",
            Reference::GcpSecret { .. } => "gcp-sm",
            Reference::GcpKms { .. } => "gcp-kms",
            Reference::AzureSecret { .. } => "azure-kv",
        }
    }

    /// Where it comes from, short enough to show: ciphertexts are cut.
    pub fn display(&self) -> String {
        let cut = |c: &str| {
            if c.len() > 16 {
                format!("{}…", &c[..12])
            } else {
                c.to_string()
            }
        };
        let f = |f: &Option<String>| f.as_ref().map(|f| format!("#{f}")).unwrap_or_default();
        match self {
            Reference::Env(n) => format!("env:{n}"),
            Reference::File(p) => format!("file:{p}"),
            Reference::Vault { path, field } => format!("vault:{path}{}", f(field)),
            Reference::AwsSecret { id, field } => format!("aws-sm:{id}{}", f(field)),
            Reference::AwsKms { ciphertext } => format!("aws-kms:{}", cut(ciphertext)),
            Reference::GcpSecret { name, field } => format!("gcp-sm:{name}{}", f(field)),
            Reference::GcpKms { key, ciphertext } => format!("gcp-kms:{key}:{}", cut(ciphertext)),
            Reference::AzureSecret {
                vault,
                name,
                version,
                field,
            } => format!(
                "azure-kv:{vault}/{name}{}{}",
                version
                    .as_ref()
                    .map(|v| format!("/{v}"))
                    .unwrap_or_default(),
                f(field)
            ),
        }
    }
}

// ---- fetching ------------------------------------------------------------

/// One fetched value, and its version where the source has one.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Fetched {
    pub(crate) value: String,
    pub(crate) version: Option<String>,
}

/// Reads an environment variable of the real environment.
pub(crate) type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Timeout for each call to a secret store.
pub(crate) const CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// Picks `field` out of a JSON object's text, or gives the text as it is.
pub(crate) fn pick_field(text: &str, field: Option<&str>) -> Result<String, String> {
    let Some(field) = field else {
        return Ok(text.to_string());
    };
    let v: Value = serde_json::from_str(text)
        .map_err(|_| format!("#{field} was asked for, but the value is not a JSON object"))?;
    pick(&v, Some(field))
}

/// A field of a JSON object; with no field, the only one it has.
pub(crate) fn pick(v: &Value, field: Option<&str>) -> Result<String, String> {
    let obj = v
        .as_object()
        .ok_or_else(|| "the value is not a JSON object".to_string())?;
    let x = match field {
        Some(f) => obj
            .get(f)
            .ok_or_else(|| format!("it has no field '{f}' (it has: {})", keys(obj)))?,
        None if obj.len() == 1 => obj.values().next().expect("one"),
        None => {
            return Err(format!(
                "it has several fields ({}); add #<field> to say which",
                keys(obj)
            ));
        }
    };
    Ok(match x {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    })
}

fn keys(obj: &serde_json::Map<String, Value>) -> String {
    obj.keys().cloned().collect::<Vec<_>>().join(", ")
}

/// A store's error answer, short: its own message where one is found.
pub(crate) fn store_error(service: &str, status: u16, body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let msg = v["errors"][0]
        .as_str()
        .or(v["error"]["message"].as_str())
        .or(v["message"].as_str())
        .or(v["Message"].as_str())
        .or(v["error_description"].as_str())
        .or(v["error"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| match status {
            404 => "nothing is stored there".to_string(),
            403 => "permission denied".to_string(),
            _ => text.chars().take(200).collect(),
        });
    format!("{service} answered {status}: {msg}")
}

pub(crate) fn b64(s: &str) -> Result<Vec<u8>, String> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .map_err(|_| "the answer's value is not base64".to_string())
}

pub(crate) fn utf8(b: Vec<u8>) -> Result<String, String> {
    String::from_utf8(b).map_err(|_| "the value is not UTF-8 text".to_string())
}

/// Percent-encoding for form bodies and query values.
pub(crate) fn enc(s: &str) -> String {
    crate::kube::query_escape(s)
}

/// Sign-ins made during one round of fetches, so each store is signed in
/// to once per round.
struct Round<'a> {
    cfg: &'a SecretsConfig,
    env: Env<'a>,
    vault: Option<Result<vault::Client, String>>,
    aws: Option<Result<aws::Client, String>>,
    gcp: Option<Result<gcp::Client, String>>,
    azure: Option<Result<azure::Client, String>>,
}

impl<'a> Round<'a> {
    fn new(cfg: &'a SecretsConfig, env: Env<'a>) -> Round<'a> {
        Round {
            cfg,
            env,
            vault: None,
            aws: None,
            gcp: None,
            azure: None,
        }
    }

    fn fetch(&mut self, r: &Reference) -> Result<Fetched, String> {
        let (cfg, env) = (self.cfg, self.env);
        let got = match r {
            Reference::Env(n) => Fetched {
                value: env(n).ok_or_else(|| format!("environment variable {n} is not set"))?,
                version: None,
            },
            Reference::File(p) => Fetched {
                value: utf8(std::fs::read(p).map_err(|e| format!("cannot read {p}: {e}"))?)?,
                version: None,
            },
            Reference::Vault { path, field } => {
                let c = self
                    .vault
                    .get_or_insert_with(|| vault::Client::login(cfg.vault.as_ref(), env))
                    .as_ref()
                    .map_err(String::clone)?;
                c.read(path, field.as_deref())?
            }
            Reference::AwsSecret { id, field } => {
                let c = self
                    .aws
                    .get_or_insert_with(|| aws::Client::new(cfg.aws.as_ref(), env))
                    .as_ref()
                    .map_err(String::clone)?;
                c.secret(id, field.as_deref())?
            }
            Reference::AwsKms { ciphertext } => {
                let c = self
                    .aws
                    .get_or_insert_with(|| aws::Client::new(cfg.aws.as_ref(), env))
                    .as_ref()
                    .map_err(String::clone)?;
                c.decrypt(ciphertext)?
            }
            Reference::GcpSecret { name, field } => {
                let c = self
                    .gcp
                    .get_or_insert_with(|| gcp::Client::new(cfg.gcp.as_ref(), env))
                    .as_ref()
                    .map_err(String::clone)?;
                c.secret(name, field.as_deref())?
            }
            Reference::GcpKms { key, ciphertext } => {
                let c = self
                    .gcp
                    .get_or_insert_with(|| gcp::Client::new(cfg.gcp.as_ref(), env))
                    .as_ref()
                    .map_err(String::clone)?;
                c.decrypt(key, ciphertext)?
            }
            Reference::AzureSecret {
                vault,
                name,
                version,
                field,
            } => {
                let c = self
                    .azure
                    .get_or_insert_with(|| azure::Client::new(cfg.azure.as_ref(), env))
                    .as_ref()
                    .map_err(String::clone)?;
                c.secret(vault, name, version.as_deref(), field.as_deref())?
            }
        };
        // A trailing newline, as `echo` or an editor leaves, is never part
        // of a key or password.
        let value = got.value.trim_end_matches(['\r', '\n']).to_string();
        if value.is_empty() {
            return Err("the value is empty".into());
        }
        Ok(Fetched { value, ..got })
    }

    /// Ends the round: tokens made by signing in are given back.
    fn finish(self) {
        if let Some(Ok(v)) = self.vault {
            v.logout();
        }
    }
}

// ---- the store -----------------------------------------------------------

/// What the dashboard and `dwarpal secrets check` show of one entry.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    pub name: String,
    pub kind: String,
    pub source: String,
    /// The source's version of the value in use, where it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// When the value in use was fetched, RFC 3339.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<String>,
    /// When the value last changed from one fetch to the next.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed_at: Option<String>,
    /// The last fetch's error; the last good value is still used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Default, Clone)]
struct State {
    cfg: Option<SecretsConfig>,
    values: HashMap<String, Arc<str>>,
    status: BTreeMap<String, Status>,
}

static STATE: LazyLock<RwLock<State>> = LazyLock::new(|| RwLock::new(State::default()));

fn state() -> std::sync::RwLockReadGuard<'static, State> {
    STATE.read().unwrap_or_else(|e| e.into_inner())
}

fn state_mut() -> std::sync::RwLockWriteGuard<'static, State> {
    STATE.write().unwrap_or_else(|e| e.into_inner())
}

fn real_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The value of the variable `name`: from `[secrets.env]` when it is
/// listed there, else the process environment. Use this wherever a
/// setting names a variable that holds a secret.
pub fn var(name: &str) -> Option<String> {
    let s = state();
    if s.cfg.as_ref().is_some_and(|c| c.env.contains_key(name)) {
        return s.values.get(name).map(|v| v.to_string());
    }
    drop(s);
    real_env(name)
}

/// Whether [`var`] has a value for `name`.
pub fn is_set(name: &str) -> bool {
    var(name).is_some()
}

/// Reads a file setting: `secret:NAME` reads `NAME` from `[secrets.env]`,
/// anything else is a path.
pub fn read_file(path: &str) -> std::io::Result<Vec<u8>> {
    match path.strip_prefix(SECRET_FILE_PREFIX) {
        Some(name) => var(name).map(String::into_bytes).ok_or_else(|| {
            std::io::Error::other(format!("{name} is not in [secrets.env] or has no value"))
        }),
        None => std::fs::read(path),
    }
}

/// Fetches every entry of `cfg` now. All must succeed.
fn fetch_all(cfg: &SecretsConfig, env: Env) -> Result<State, String> {
    let mut round = Round::new(cfg, env);
    let mut out = State {
        cfg: Some(cfg.clone()),
        ..State::default()
    };
    let mut errors = Vec::new();
    let now = crate::access_log::now_rfc3339();
    for (name, text) in &cfg.env {
        let r = Reference::parse(text)?;
        match round.fetch(&r) {
            Ok(f) => {
                out.values.insert(name.clone(), f.value.into());
                out.status.insert(
                    name.clone(),
                    Status {
                        name: name.clone(),
                        kind: r.kind().into(),
                        source: r.display(),
                        version: f.version,
                        fetched_at: Some(now.clone()),
                        changed_at: Some(now.clone()),
                        error: None,
                    },
                );
            }
            Err(e) => errors.push(format!("{name} ({}): {e}", r.display())),
        }
    }
    round.finish();
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(format!("cannot fetch secrets: {}", errors.join("; ")))
    }
}

/// What [`load`] replaced, to put back with [`restore`] when the config
/// that needed the new secrets is refused.
pub struct Previous(State);

/// Fetches every secret `cfg` lists and makes them the ones in use.
/// Nothing changes on an error, which names each entry that failed (never
/// a value). `None` clears `[secrets]`: variables come from the
/// environment again.
pub fn load(cfg: Option<&SecretsConfig>) -> Result<Previous, String> {
    load_with(cfg, &real_env)
}

fn load_with(cfg: Option<&SecretsConfig>, env: Env) -> Result<Previous, String> {
    let new = match cfg {
        Some(c) => {
            validate(c)?;
            fetch_all(c, env)?
        }
        None => State::default(),
    };
    Ok(Previous(std::mem::replace(&mut *state_mut(), new)))
}

pub fn restore(p: Previous) {
    *state_mut() = p.0;
}

/// The `[secrets]` the values in use came from.
pub fn loaded() -> Option<SecretsConfig> {
    state().cfg.clone()
}

/// Fetches every entry again. A failure keeps that entry's last good
/// value and records the error. Returns the names whose value changed.
pub fn refresh() -> Vec<String> {
    refresh_with(&real_env)
}

fn refresh_with(env: Env) -> Vec<String> {
    let Some(cfg) = loaded() else {
        return Vec::new();
    };
    let mut round = Round::new(&cfg, env);
    let mut fetched = Vec::new();
    for (name, text) in &cfg.env {
        let Ok(r) = Reference::parse(text) else {
            continue;
        };
        fetched.push((name.clone(), r.clone(), round.fetch(&r)));
    }
    round.finish();
    let now = crate::access_log::now_rfc3339();
    let mut s = state_mut();
    if s.cfg.as_ref() != Some(&cfg) {
        // A reload replaced [secrets] meanwhile; its values are newer.
        return Vec::new();
    }
    let mut changed = Vec::new();
    for (name, r, got) in fetched {
        let st = s.status.entry(name.clone()).or_insert_with(|| Status {
            name: name.clone(),
            kind: r.kind().into(),
            source: r.display(),
            ..Status::default()
        });
        match got {
            Ok(f) => {
                st.error = None;
                st.fetched_at = Some(now.clone());
                st.version = f.version;
                if s.values.get(&name).map(|v| &**v) != Some(f.value.as_str()) {
                    let st = s.status.get_mut(&name).expect("inserted");
                    st.changed_at = Some(now.clone());
                    s.values.insert(name.clone(), f.value.into());
                    changed.push(name);
                }
            }
            Err(e) => {
                log::warn!(
                    "secret {name} ({}): {e}; keeping the value it had",
                    r.display()
                );
                st.error = Some(e);
            }
        }
    }
    changed
}

/// Each entry's source, version and last fetch, for the admin API.
pub fn status_json() -> Value {
    let s = state();
    json!({
        "configured": s.cfg.is_some(),
        "refresh_secs": s.cfg.as_ref().map(|c| c.refresh_secs),
        "secrets": s.status.values().collect::<Vec<_>>(),
    })
}

/// Fetches `cfg` once, without putting the values in use, and reports
/// each entry: for `dwarpal secrets check`. True when all were fetched.
pub fn check(cfg: &SecretsConfig) -> (bool, Vec<Status>) {
    let mut round = Round::new(cfg, &real_env);
    let mut out = Vec::new();
    let mut ok = true;
    let now = crate::access_log::now_rfc3339();
    for (name, text) in &cfg.env {
        let mut st = Status {
            name: name.clone(),
            ..Status::default()
        };
        match Reference::parse(text) {
            Err(e) => {
                st.error = Some(e);
            }
            Ok(r) => {
                st.kind = r.kind().into();
                st.source = r.display();
                match round.fetch(&r) {
                    Ok(f) => {
                        st.version = f.version;
                        st.fetched_at = Some(now.clone());
                    }
                    Err(e) => st.error = Some(e),
                }
            }
        }
        ok &= st.error.is_none();
        out.push(st);
    }
    round.finish();
    (ok, out)
}

/// One JSON line on stdout when secrets change, naming them (never their
/// values).
pub fn log_rotation(names: &[String]) {
    use std::io::Write;
    let line = json!({
        "ts": crate::access_log::now_rfc3339(),
        "kind": "secrets_rotated",
        "names": names,
    });
    let _ = writeln!(std::io::stdout().lock(), "{line}");
}

/// Fetches the secrets again every `refresh_secs` and, when any changed,
/// builds the live config again so every part takes the new values.
pub struct Refresher {
    pub shared: Arc<crate::runtime::Shared>,
}

#[async_trait::async_trait]
impl pingora::services::background::BackgroundService for Refresher {
    async fn start(&self, mut shutdown: pingora::server::ShutdownWatch) {
        let mut waited = 0u64;
        loop {
            tokio::select! {
                _ = shutdown.changed() => return,
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
            waited += 1;
            let every = loaded().map_or(0, |c| c.refresh_secs);
            if every == 0 || waited < every {
                continue;
            }
            waited = 0;
            let changed = tokio::task::spawn_blocking(refresh)
                .await
                .unwrap_or_default();
            if !changed.is_empty() {
                log_rotation(&changed);
                if let Err(e) = self.shared.rebuild().await {
                    log::warn!("secrets changed, but the config could not be built with them: {e}");
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;

    /// The store is one per process; tests that use it take turns.
    pub(crate) static LOCK: Mutex<()> = Mutex::new(());

    /// A request as a fake server saw it.
    #[derive(Debug, Clone)]
    pub(crate) struct Seen {
        pub(crate) line: String,
        pub(crate) head: String,
        pub(crate) body: String,
    }

    /// A local HTTP server answering each request with `answer`'s
    /// (status, body). Returns its base URL and what it saw.
    pub(crate) fn fake(
        answer: impl Fn(&Seen) -> (u16, String) + Send + 'static,
    ) -> (String, Arc<Mutex<Vec<Seen>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let keep = Arc::clone(&seen);
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut all = Vec::new();
                let mut buf = [0u8; 8192];
                // Read the head, then the body by content-length.
                loop {
                    let n = s.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    all.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&all).to_string();
                    if let Some(p) = text.find("\r\n\r\n") {
                        let len = text[..p]
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length: "))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if all.len() >= p + 4 + len {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&all).to_string();
                let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
                let seen = Seen {
                    line: head.lines().next().unwrap_or("").to_string(),
                    head: head.to_string(),
                    body: body.to_string(),
                };
                let (status, body) = answer(&seen);
                keep.lock().unwrap().push(seen);
                let _ = write!(
                    s,
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (format!("http://127.0.0.1:{port}"), seen)
    }

    pub(crate) fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| m.get(k).cloned()
    }

    fn parse_cfg(text: &str) -> SecretsConfig {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn parses_references() {
        use Reference::*;
        let ok = |s: &str| Reference::parse(s).unwrap();
        assert_eq!(ok("env:OTHER_KEY"), Env("OTHER_KEY".into()));
        assert_eq!(ok("file:/run/secrets/k"), File("/run/secrets/k".into()));
        assert_eq!(
            ok("vault:secret/data/app#password"),
            Vault {
                path: "secret/data/app".into(),
                field: Some("password".into())
            }
        );
        assert_eq!(
            ok("aws-sm:arn:aws:secretsmanager:eu-west-1:1:secret:db-AbC#pw"),
            AwsSecret {
                id: "arn:aws:secretsmanager:eu-west-1:1:secret:db-AbC".into(),
                field: Some("pw".into())
            }
        );
        assert_eq!(
            ok("gcp-sm:projects/p/secrets/s"),
            GcpSecret {
                name: "projects/p/secrets/s/versions/latest".into(),
                field: None
            }
        );
        assert_eq!(
            ok("gcp-kms:projects/p/locations/global/keyRings/r/cryptoKeys/k:aGk="),
            GcpKms {
                key: "projects/p/locations/global/keyRings/r/cryptoKeys/k".into(),
                ciphertext: "aGk=".into()
            }
        );
        assert_eq!(
            ok("azure-kv:my-vault/db-pass/abc123#user"),
            AzureSecret {
                vault: "my-vault".into(),
                name: "db-pass".into(),
                version: Some("abc123".into()),
                field: Some("user".into())
            }
        );
        for bad in [
            "plain-text",
            "nope:x",
            "env:1BAD",
            "file:relative",
            "vault:/abs#f",
            "vault:a/../b",
            "vault:a#",
            "aws-kms:not base64!",
            "gcp-sm:projects/p/s",
            "gcp-kms:projects/p/keys/k:aGk=",
            "azure-kv:vault",
            "azure-kv:va_lt/x",
        ] {
            assert!(Reference::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(
            ok("aws-kms:AQICAHhAAAAAAAAAAAAAAAAAAAAAAAA=").display(),
            "aws-kms:AQICAHhAAAAA…"
        );
    }

    #[test]
    fn checks_the_section() {
        let good = parse_cfg(
            "[vault]\naddress = \"https://v:8200\"\n[env]\nA = \"vault:kv/a#x\"\nB = \"env:C\"",
        );
        validate(&good).unwrap();
        for (text, want) in [
            ("refresh_secs = 3", "refresh_secs"),
            (
                "[env]\n\"A-B\" = \"env:C\"",
                "not an environment variable name",
            ),
            ("[env]\nA = \"env:B\"\nB = \"env:C\"", "names another entry"),
            ("[vault]\naddress = \"http://vault.example\"", "https://"),
            (
                "[vault]\naddress = \"https://v\"\nauth = \"kubernetes\"",
                "needs role",
            ),
            (
                "[vault]\naddress = \"https://v\"\ntoken_env = \"a b\"",
                "token_env",
            ),
            ("[aws]\nendpoint = \"http://aws.example\"", "https://"),
        ] {
            let e = validate(&parse_cfg(text)).unwrap_err();
            assert!(e.contains(want), "{text}: {e}");
        }
        let c = parse_cfg("[env]\nK = \"env:X\"");
        validate_file_refs(
            Some(&c),
            [("a".to_string(), "secret:K"), ("b".into(), "/etc/k")],
        )
        .unwrap();
        let e = validate_file_refs(Some(&c), [("hmac_secret_file".to_string(), "secret:Q")])
            .unwrap_err();
        assert!(e.contains("add Q to [secrets.env]"), "{e}");
        assert!(validate_file_refs(None, [("x".to_string(), "secret:K")]).is_err());
    }

    #[test]
    fn picks_fields() {
        assert_eq!(pick_field("plain", None).unwrap(), "plain");
        assert_eq!(pick_field(r#"{"a":"1","b":2}"#, Some("b")).unwrap(), "2");
        assert_eq!(pick(&json!({"only": "x"}), None).unwrap(), "x");
        assert!(
            pick(&json!({"a": 1, "b": 2}), None)
                .unwrap_err()
                .contains("add #<field>")
        );
        assert!(
            pick_field("plain", Some("a"))
                .unwrap_err()
                .contains("not a JSON object")
        );
        assert!(
            pick_field(r#"{"a":1}"#, Some("z"))
                .unwrap_err()
                .contains("has: a")
        );
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn a_config_change_fetches_new_secrets_or_is_refused() {
        use crate::config::Config;
        use crate::runtime::{Runtime, Shared};
        let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let base = "[server]\nlisten = \"127.0.0.1:1\"\n";
        let cfg = Config::from_toml(base).unwrap();
        let before = load(None).unwrap();
        let shared = Shared::new(Runtime::build(cfg).unwrap(), None);
        let with = |r: &str| {
            toml::from_str::<SecretsConfig>(&format!("[env]\nGW_SECRET_TEST = \"{r}\"")).unwrap()
        };
        shared
            .apply(|c| {
                c.secrets = Some(with("env:PATH"));
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(var("GW_SECRET_TEST"), std::env::var("PATH").ok());
        let e = shared
            .apply(|c| {
                c.secrets = Some(with("env:SURELY_NOT_SET_ANYWHERE_42"));
                Ok(())
            })
            .await
            .unwrap_err();
        assert!(e.to_string().contains("GW_SECRET_TEST"), "{e}");
        assert_eq!(
            var("GW_SECRET_TEST"),
            std::env::var("PATH").ok(),
            "unchanged"
        );
        assert_eq!(shared.current().cfg.secrets, Some(with("env:PATH")));
        restore(before);
    }

    #[test]
    fn loads_refreshes_and_keeps_good_values() {
        let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("dwarpal-secrets-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("k");
        std::fs::write(&file, "from-file-0123456789-0123456789-xx\n").unwrap();
        let cfg = parse_cfg(&format!(
            "refresh_secs = 60\n[env]\nMAPPED = \"env:REAL_NAME\"\nFILED = \"file:{}\"",
            file.display()
        ));
        let env = env_of(&[("REAL_NAME", "v1")]);
        let before = load_with(Some(&cfg), &env).unwrap();
        assert_eq!(var("MAPPED").as_deref(), Some("v1"));
        // The trailing newline is dropped.
        assert_eq!(
            var("FILED").as_deref(),
            Some("from-file-0123456789-0123456789-xx")
        );
        assert_eq!(
            read_file("secret:FILED").unwrap(),
            b"from-file-0123456789-0123456789-xx"
        );
        assert!(read_file("secret:NOPE").is_err());
        // A variable not listed comes from the real environment.
        assert_eq!(var("PATH"), std::env::var("PATH").ok());

        // Rotation: the file changes, the variable goes away.
        std::fs::write(&file, "rotated").unwrap();
        let changed = refresh_with(&env_of(&[]));
        assert_eq!(changed, ["FILED"]);
        assert_eq!(var("FILED").as_deref(), Some("rotated"));
        assert_eq!(var("MAPPED").as_deref(), Some("v1"), "kept on failure");
        let st = status_json();
        let mapped = st["secrets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "MAPPED")
            .unwrap()
            .clone();
        assert!(
            mapped["error"]
                .as_str()
                .unwrap()
                .contains("REAL_NAME is not set")
        );
        assert_eq!(mapped["source"], "env:REAL_NAME");
        assert!(!st.to_string().contains("rotated"), "values never shown");

        // A start with a missing secret fails and changes nothing.
        let bad = parse_cfg("[env]\nX = \"env:MISSING\"");
        let e = load_with(Some(&bad), &env_of(&[])).err().unwrap();
        assert!(e.contains("X (env:MISSING)"), "{e}");
        assert_eq!(var("FILED").as_deref(), Some("rotated"));

        restore(before);
        assert!(loaded().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
