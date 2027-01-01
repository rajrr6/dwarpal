// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! A small client for the Kubernetes API: reads with a bearer token and
//! the cluster's certificate authority, and merge patches of `status`.
//! Inside a pod everything comes from its service account; `[kubernetes]`
//! can point elsewhere. Every call blocks, so call it off the async
//! threads.

use crate::config::{KubernetesConfig, SERVICE_ACCOUNT_DIR};
use crate::http_client::{self, Url};
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use serde_json::Value;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(10);
/// Largest answer read: lists of many objects can be big.
const MAX_BODY: usize = 32 << 20;

/// A connection's settings: where the API is and how to sign in.
pub struct Client {
    base: Url,
    token_file: String,
    tls: Option<Arc<rustls::ClientConfig>>,
    /// The namespace to look in when none is named.
    pub namespace: String,
}

/// What a call failed on.
#[derive(Debug)]
pub enum KubeError {
    /// The object or kind does not exist (404), such as Gateway API
    /// objects in a cluster without their CRDs.
    NotFound,
    /// The service account may not do this (401 or 403).
    Forbidden(String),
    Other(String),
}

impl std::fmt::Display for KubeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KubeError::NotFound => f.write_str("not found"),
            KubeError::Forbidden(m) | KubeError::Other(m) => f.write_str(m),
        }
    }
}

impl From<io::Error> for KubeError {
    fn from(e: io::Error) -> Self {
        KubeError::Other(e.to_string())
    }
}

impl Client {
    /// The client for `cfg`, or the pod's service account when `None`.
    /// Made once per settings and kept.
    pub fn shared(cfg: Option<&KubernetesConfig>) -> Result<Arc<Client>, KubeError> {
        static CACHE: Mutex<Option<(KubernetesConfig, Arc<Client>)>> = Mutex::new(None);
        let cfg = cfg.cloned().unwrap_or_default();
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((c, client)) = cache.as_ref()
            && *c == cfg
        {
            return Ok(Arc::clone(client));
        }
        let client = Arc::new(Client::new(&cfg)?);
        *cache = Some((cfg, Arc::clone(&client)));
        Ok(client)
    }

    pub fn new(cfg: &KubernetesConfig) -> Result<Client, KubeError> {
        let url = if cfg.api_url.is_empty() {
            let host = std::env::var("KUBERNETES_SERVICE_HOST").map_err(|_| {
                KubeError::Other(
                    "not inside a Kubernetes pod (KUBERNETES_SERVICE_HOST is not set); \
                     set [kubernetes] api_url"
                        .into(),
                )
            })?;
            let port = std::env::var("KUBERNETES_SERVICE_PORT").unwrap_or_else(|_| "443".into());
            if host.contains(':') {
                format!("https://[{host}]:{port}")
            } else {
                format!("https://{host}:{port}")
            }
        } else {
            cfg.api_url.trim_end_matches('/').to_string()
        };
        let base = Url::parse(&url).map_err(KubeError::Other)?;
        let tls = match std::fs::read(&cfg.ca_file) {
            Ok(pem) if base.tls => Some(tls_with_ca(&pem).map_err(KubeError::Other)?),
            _ => None,
        };
        let namespace = if !cfg.namespace.is_empty() {
            cfg.namespace.clone()
        } else {
            std::fs::read_to_string(format!("{SERVICE_ACCOUNT_DIR}/namespace"))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "default".to_string())
        };
        Ok(Client {
            base,
            token_file: cfg.token_file.clone(),
            tls,
            namespace,
        })
    }

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, KubeError> {
        let mut url = self.base.clone();
        url.path = format!("{}{path}", self.base.path.trim_end_matches('/'));
        // Read each time: projected service account tokens are rotated.
        let token = std::fs::read_to_string(&self.token_file)
            .map(|t| t.trim().to_string())
            .unwrap_or_default();
        let auth = format!("Bearer {token}");
        let mut headers = vec![("accept", "application/json")];
        if !token.is_empty() {
            headers.push(("authorization", auth.as_str()));
        }
        let bytes = match body {
            Some(b) => {
                headers.push(("content-type", "application/merge-patch+json"));
                serde_json::to_vec(b).unwrap_or_default()
            }
            None => Vec::new(),
        };
        let r = http_client::request_with(
            method,
            &url,
            &headers,
            &bytes,
            TIMEOUT,
            self.tls.clone(),
            MAX_BODY,
        )?;
        match r.status {
            200..=299 => serde_json::from_slice(&r.body)
                .map_err(|e| KubeError::Other(format!("{method} {path}: bad JSON: {e}"))),
            404 => Err(KubeError::NotFound),
            401 | 403 => Err(KubeError::Forbidden(format!(
                "{method} {path}: the service account may not do this ({}): {}",
                r.status,
                message(&r.body)
            ))),
            s => Err(KubeError::Other(format!(
                "{method} {path}: {s}: {}",
                message(&r.body)
            ))),
        }
    }

    pub fn get(&self, path: &str) -> Result<Value, KubeError> {
        self.call("GET", path, None)
    }

    /// The `items` of a list.
    pub fn list(&self, path: &str) -> Result<Vec<Value>, KubeError> {
        let v = self.get(path)?;
        match v.get("items") {
            Some(Value::Array(a)) => Ok(a.clone()),
            Some(Value::Null) | None => Ok(Vec::new()),
            _ => Err(KubeError::Other(format!("GET {path}: no item list"))),
        }
    }

    /// A JSON merge patch, as `kubectl patch --type merge` sends.
    pub fn merge_patch(&self, path: &str, patch: &Value) -> Result<(), KubeError> {
        self.call("PATCH", path, Some(patch)).map(|_| ())
    }
}

/// The `message` of a Kubernetes error answer, cut short.
fn message(body: &[u8]) -> String {
    let m = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| String::from_utf8_lossy(body).to_string());
    m.chars().take(300).collect()
}

/// TLS that trusts only the certificate authorities in `pem`.
fn tls_with_ca(pem: &[u8]) -> Result<Arc<rustls::ClientConfig>, String> {
    tls_trusting(pem, "kubernetes CA file")
}

/// TLS that trusts only the certificate authorities in `pem`; `what`
/// names the file in errors.
pub(crate) fn tls_trusting(pem: &[u8], what: &str) -> Result<Arc<rustls::ClientConfig>, String> {
    let mut roots = rustls::RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(pem) {
        let cert = cert.map_err(|e| format!("{what}: {e}"))?;
        roots.add(cert).map_err(|e| format!("{what}: {e}"))?;
    }
    if roots.is_empty() {
        return Err(format!("{what} holds no certificate"));
    }
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// Percent-encodes a query value.
pub fn query_escape(s: &str) -> String {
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

/// A field as text, or "".
pub fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `metadata.namespace` and `metadata.name`.
pub fn ns_name(v: &Value) -> (&str, &str) {
    let m = v.get("metadata").unwrap_or(&Value::Null);
    (s(m, "namespace"), s(m, "name"))
}
