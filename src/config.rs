// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Gateway configuration: parsed from TOML and checked before the server starts.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::net::SocketAddr;
use std::path::Path;

/// The whole gateway configuration file.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub server: ServerConfig,
    /// Admin API and dashboard. Off when this section is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin: Option<AdminConfig>,
    /// Prometheus metrics endpoint. Off when this section is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<MetricsConfig>,
    /// OpenTelemetry tracing. Off when this section is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracing: Option<TracingConfig>,
    /// Developer portal for API users. Off when this section is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portal: Option<PortalConfig>,
    /// Token limits and provider routing for LLM APIs. Off when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm: Option<LlmConfig>,
    /// Tool rules and limits for routes that front MCP servers. Off when
    /// missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<McpConfig>,
    #[serde(default, rename = "upstream")]
    pub upstreams: Vec<UpstreamConfig>,
    #[serde(default, rename = "route")]
    pub routes: Vec<RouteConfig>,
    /// WebAssembly plugins, run in this order.
    #[serde(default, rename = "plugin", skip_serializing_if = "Vec::is_empty")]
    pub plugins: Vec<PluginConfig>,
    #[serde(default, rename = "api_key")]
    pub api_keys: Vec<ApiKeyConfig>,
    #[serde(default, rename = "jwt_issuer", skip_serializing_if = "Vec::is_empty")]
    pub jwt_issuers: Vec<JwtIssuerConfig>,
    #[serde(default, rename = "client_cert", skip_serializing_if = "Vec::is_empty")]
    pub client_certs: Vec<ClientCertConfig>,
    #[serde(
        default,
        rename = "basic_auth_user",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub basic_auth_users: Vec<BasicAuthUserConfig>,
    /// Key ids and shared secrets for routes with `auth = "hmac"` (signed
    /// requests). Config file only, like Basic users. See
    /// [`crate::hmacauth`].
    #[serde(
        default,
        rename = "hmac_credential",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub hmac_credentials: Vec<crate::hmacauth::HmacCredentialConfig>,
    /// Gateway-wide settings for `auth = "hmac"` routes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hmac_auth: Option<crate::hmacauth::HmacAuthConfig>,
    /// Maintenance mode for the whole gateway, or some routes: requests are
    /// answered without calling upstreams. See [`crate::terminate`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance: Option<crate::terminate::MaintenanceConfig>,
    /// External authorization services that routes with `auth = "ext"`
    /// ask about each request. See [`crate::extauth`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ext_auth: Vec<ExtAuthConfig>,
    /// OAuth 2.0 token introspection endpoints (RFC 7662) that routes with
    /// `auth = "oauth"` ask about each bearer token. See
    /// [`crate::introspect`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub oauth_introspection: Vec<OAuthIntrospectionConfig>,
    /// Rate limits shared across gateway instances through Redis. Off (each
    /// instance limits on its own) when this section is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_store: Option<RateLimitStoreConfig>,
    /// Alert rules on the gateway's traffic, sent by email. Off when this
    /// section is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alerts: Option<AlertsConfig>,
    /// Projects (modules) that routes belong to. The dashboard shows and
    /// manages each one on its own or all of them together.
    #[serde(default, rename = "project", skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<ProjectConfig>,
    /// Reliability targets (SLOs): error budgets and burn-rate warnings.
    /// Off when this section is missing. See [`crate::slo`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slo: Option<SloConfig>,
    /// The global policy: settings for every route. See [`crate::policy`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<crate::policy::PolicyConfig>,
    /// Policy templates of your own, next to the built-in ones.
    #[serde(
        default,
        rename = "policy_template",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub policy_templates: Vec<crate::policy::PolicyTemplate>,
    /// Several gateways sharing one config through a store, and a standby
    /// site for disaster recovery. Off (this gateway stands alone) when
    /// this section is missing. See [`crate::cluster`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster: Option<ClusterConfig>,
    /// The HTTP response cache's gateway-wide settings. Routes cache with
    /// their own `cache`; this only sizes the store. See [`crate::cache`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<crate::cache::CacheConfig>,
    /// Access to the Kubernetes API, for upstreams found from Kubernetes
    /// services and for routes from Gateway API objects. See
    /// [`crate::kube`] and [`crate::gateway_api`]. Belongs to this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubernetes: Option<KubernetesConfig>,
    /// OpenAPI specs routes check requests against. See
    /// [`crate::openapi`].
    #[serde(default, rename = "openapi", skip_serializing_if = "Vec::is_empty")]
    pub openapi: Vec<crate::openapi::SpecConfig>,
    /// Where variables named by `*_env` settings come from: Vault, AWS,
    /// Google Cloud or Azure instead of the environment. Belongs to this
    /// machine. See [`crate::secrets`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets: Option<crate::secrets::SecretsConfig>,
    /// Places each access log entry is also sent to: an HTTP collector,
    /// syslog, or a plain TCP or UDP listener. See [`crate::logship`].
    #[serde(default, rename = "log_sink", skip_serializing_if = "Vec::is_empty")]
    pub log_sinks: Vec<LogSinkConfig>,
}

/// What a `[[log_sink]]` sends to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LogSinkKind {
    /// Batches of entries POSTed to `url`.
    Http,
    /// RFC 5424 syslog messages to `address`, over UDP or TCP.
    Syslog,
    /// One JSON line per entry on a TCP connection to `address`.
    Tcp,
    /// One JSON line per entry, one datagram each, to `address`.
    Udp,
}

impl LogSinkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LogSinkKind::Http => "http",
            LogSinkKind::Syslog => "syslog",
            LogSinkKind::Tcp => "tcp",
            LogSinkKind::Udp => "udp",
        }
    }
}

/// The body of one request to an HTTP log sink.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LogSinkFormat {
    /// One JSON object per line (`application/x-ndjson`).
    #[default]
    Ndjson,
    /// One JSON array of the entries (`application/json`).
    JsonArray,
}

/// How syslog messages travel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyslogTransport {
    /// One message per datagram (RFC 5426).
    #[default]
    Udp,
    /// Octet-counted messages on one connection (RFC 6587).
    Tcp,
}

/// `[[log_sink]]`: one place access log entries are shipped to, from a
/// bounded queue drained by a background thread, so a slow or dead sink
/// never slows a request. Entries are the JSON the stdout access log
/// writes, whether or not `server.access_log` is on.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LogSinkConfig {
    /// Names the sink in metrics and errors. Letters, digits, `-`, `_`, `.`.
    pub name: String,
    pub kind: LogSinkKind,
    /// `http`: where batches are POSTed, `http://` or `https://`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// `http`: extra request headers, such as a tenant id. Not for
    /// secrets: put those in `header_files`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// `http`: headers whose value is read from a file, or from
    /// `[secrets.env]` with `secret:NAME`, such as an `authorization`
    /// token. Read when the config is built, and again when secrets change.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub header_files: BTreeMap<String, String>,
    /// `http`: most entries in one request. Default 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_max: Option<usize>,
    /// `http`: longest an entry waits for others before its batch is sent,
    /// in milliseconds. Default 1000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flush_ms: Option<u64>,
    /// `http`: `"ndjson"` (default) or `"json_array"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<LogSinkFormat>,
    /// `syslog`, `tcp` and `udp`: `host:port` to send to.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
    /// `syslog`: `"udp"` (default) or `"tcp"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<SyslogTransport>,
    /// `syslog`: the facility, such as `local0` (default), `user` or
    /// `daemon`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facility: Option<String>,
    /// Routes whose requests are shipped; empty means all, including
    /// requests that matched no route.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<String>,
    /// Share of entries shipped, 0 to 1. Default 1.
    #[serde(default = "default_sample", skip_serializing_if = "is_one")]
    pub sample: f64,
    /// Entries waiting to be sent, at most; past it, new entries are
    /// dropped and counted. Default 10000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_max: Option<usize>,
}

fn default_sample() -> f64 {
    1.0
}

fn is_one(v: &f64) -> bool {
    *v == 1.0
}

/// Most `[[log_sink]]` entries.
pub const MAX_LOG_SINKS: usize = 16;

/// The syslog facility numbers (RFC 5424, section 6.2.1) by name.
pub const SYSLOG_FACILITIES: [(&str, u8); 24] = [
    ("kern", 0),
    ("user", 1),
    ("mail", 2),
    ("daemon", 3),
    ("auth", 4),
    ("syslog", 5),
    ("lpr", 6),
    ("news", 7),
    ("uucp", 8),
    ("cron", 9),
    ("authpriv", 10),
    ("ftp", 11),
    ("ntp", 12),
    ("audit", 13),
    ("alert", 14),
    ("clock", 15),
    ("local0", 16),
    ("local1", 17),
    ("local2", 18),
    ("local3", 19),
    ("local4", 20),
    ("local5", 21),
    ("local6", 22),
    ("local7", 23),
];

impl LogSinkConfig {
    pub fn batch_max(&self) -> usize {
        self.batch_max.unwrap_or(100)
    }

    pub fn flush_ms(&self) -> u64 {
        self.flush_ms.unwrap_or(1000)
    }

    pub fn format(&self) -> LogSinkFormat {
        self.format.unwrap_or_default()
    }

    pub fn transport(&self) -> SyslogTransport {
        self.transport.unwrap_or_default()
    }

    pub fn queue_max(&self) -> usize {
        self.queue_max.unwrap_or(10_000)
    }

    /// The syslog facility's number; `local0` when unset or unknown.
    pub fn facility_code(&self) -> u8 {
        let name = self.facility.as_deref().unwrap_or("local0");
        SYSLOG_FACILITIES
            .iter()
            .find(|(n, _)| *n == name)
            .map_or(16, |(_, c)| *c)
    }
}

fn validate_log_sinks(cfg: &Config) -> Result<(), ConfigError> {
    if cfg.log_sinks.len() > MAX_LOG_SINKS {
        return err(format!("at most {MAX_LOG_SINKS} [[log_sink]] entries"));
    }
    let mut names = HashSet::new();
    let routes: HashSet<&str> = cfg.routes.iter().map(|r| r.name.as_str()).collect();
    for s in &cfg.log_sinks {
        let name_ok = !s.name.is_empty()
            && s.name.len() <= 64
            && s.name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        if !name_ok {
            return err(format!(
                "log_sink '{}': name must be 1 to 64 letters, digits, - _ .",
                s.name
            ));
        }
        if !names.insert(s.name.as_str()) {
            return err(format!("log_sink '{}' is listed twice", s.name));
        }
        let at = format!("log_sink '{}'", s.name);
        let kind = s.kind.as_str();
        let only = |field: &str, set: bool, for_kind: &str| -> Result<(), ConfigError> {
            if set {
                return err(format!(
                    "{at}: {field} is only for kind = \"{for_kind}\", not \"{kind}\""
                ));
            }
            Ok(())
        };
        let http = s.kind == LogSinkKind::Http;
        only("url", !http && !s.url.is_empty(), "http")?;
        only("headers", !http && !s.headers.is_empty(), "http")?;
        only("header_files", !http && !s.header_files.is_empty(), "http")?;
        only("batch_max", !http && s.batch_max.is_some(), "http")?;
        only("flush_ms", !http && s.flush_ms.is_some(), "http")?;
        only("format", !http && s.format.is_some(), "http")?;
        let syslog = s.kind == LogSinkKind::Syslog;
        only("transport", !syslog && s.transport.is_some(), "syslog")?;
        only("facility", !syslog && s.facility.is_some(), "syslog")?;
        if http {
            if !s.address.is_empty() {
                return err(format!(
                    "{at}: address is for kinds syslog, tcp and udp; kind = \"http\" takes url"
                ));
            }
            if s.url.is_empty() {
                return err(format!("{at}: kind = \"http\" needs url"));
            }
            crate::http_client::Url::parse(&s.url)
                .map_err(|e| ConfigError(format!("{at}: url {e}")))?;
            for (k, v) in &s.headers {
                check_header(&format!("{at} headers"), k, v)?;
            }
            for (k, path) in &s.header_files {
                check_header(&format!("{at} header_files"), k, "")?;
                if s.headers.keys().any(|h| h.eq_ignore_ascii_case(k)) {
                    return err(format!("{at}: '{k}' is in both headers and header_files"));
                }
                if path.is_empty() || path.len() > 4096 || path.bytes().any(|b| b < 0x20) {
                    return err(format!("{at}: header_files '{k}' must be a file path"));
                }
            }
            if !(1..=10_000).contains(&s.batch_max()) {
                return err(format!("{at}: batch_max must be 1 to 10000"));
            }
            if !(10..=60_000).contains(&s.flush_ms()) {
                return err(format!("{at}: flush_ms must be 10 to 60000"));
            }
        } else {
            if s.address.is_empty() {
                return err(format!("{at}: kind = \"{kind}\" needs address (host:port)"));
            }
            if !valid_target(&s.address)
                || s.address
                    .bytes()
                    .any(|b| b <= b' ' || b == b'/' || b >= 0x7f)
            {
                return err(format!("{at}: address '{}' must be host:port", s.address));
            }
        }
        if let Some(f) = &s.facility
            && !SYSLOG_FACILITIES.iter().any(|(n, _)| n == f)
        {
            return err(format!(
                "{at}: facility '{f}' is not a syslog facility (kern, user, mail, daemon, auth, syslog, lpr, news, uucp, cron, authpriv, ftp, ntp, audit, alert, clock, local0 to local7)"
            ));
        }
        if !(0.0..=1.0).contains(&s.sample) {
            return err(format!("{at}: sample must be between 0 and 1"));
        }
        if !(1..=100_000).contains(&s.queue_max()) {
            return err(format!("{at}: queue_max must be 1 to 100000"));
        }
        for r in &s.routes {
            if !routes.contains(r.as_str()) {
                return err(format!("{at} names unknown route '{r}'"));
            }
        }
    }
    Ok(())
}

/// Checks one extra request header: a token name the gateway does not set
/// itself, and a value a header can hold.
fn check_header(at: &str, k: &str, v: &str) -> Result<(), ConfigError> {
    let token = !k.is_empty()
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
    if !token {
        return err(format!("{at}: '{k}' is not a header name"));
    }
    let reserved = [
        "host",
        "content-length",
        "content-type",
        "connection",
        "transfer-encoding",
    ];
    if reserved.iter().any(|r| k.eq_ignore_ascii_case(r)) {
        return err(format!("{at}: '{k}' is set by the gateway"));
    }
    if !v.bytes().all(|b| b == b'\t' || (0x20..0x7f).contains(&b)) {
        return err(format!(
            "{at}: the value of '{k}' has a byte a header cannot hold"
        ));
    }
    Ok(())
}

/// `[kubernetes]`: where the Kubernetes API is and what to take from it.
/// Inside a pod every field can be left out: the API address, token,
/// certificate authority and namespace come from the pod's service
/// account.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct KubernetesConfig {
    /// The API server, such as `https://10.0.0.1:443`. Empty: from
    /// `KUBERNETES_SERVICE_HOST` and `KUBERNETES_SERVICE_PORT`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_url: String,
    /// A file holding the bearer token. It is read again on each call, so
    /// a rotated service account token is picked up.
    #[serde(
        default = "default_kube_token",
        skip_serializing_if = "is_default_kube_token"
    )]
    pub token_file: String,
    /// The API server's certificate authority, PEM. Empty or missing file:
    /// the system's trusted certificates.
    #[serde(
        default = "default_kube_ca",
        skip_serializing_if = "is_default_kube_ca"
    )]
    pub ca_file: String,
    /// The namespace upstreams look in when they name none. Empty: the
    /// pod's own namespace, else `default`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub namespace: String,
    /// Serve the Gateway API: take routes from HTTPRoutes attached to
    /// Gateways of this GatewayClass. Empty: off.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub gateway_class: String,
    /// The `controllerName` a GatewayClass must give to be served.
    #[serde(
        default = "default_controller_name",
        skip_serializing_if = "is_default_controller_name"
    )]
    pub controller_name: String,
    /// Seconds between reads of Gateway API objects, 1 to 300.
    #[serde(
        default = "default_kube_sync",
        skip_serializing_if = "is_default_kube_sync"
    )]
    pub sync_secs: u64,
    /// Write `status` on GatewayClasses, Gateways and HTTPRoutes, so
    /// `kubectl` shows whether each was accepted and why not.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub write_status: bool,
}

pub const SERVICE_ACCOUNT_DIR: &str = "/var/run/secrets/kubernetes.io/serviceaccount";

fn default_kube_token() -> String {
    format!("{SERVICE_ACCOUNT_DIR}/token")
}
fn is_default_kube_token(s: &str) -> bool {
    s == default_kube_token()
}
fn default_kube_ca() -> String {
    format!("{SERVICE_ACCOUNT_DIR}/ca.crt")
}
fn is_default_kube_ca(s: &str) -> bool {
    s == default_kube_ca()
}
fn default_controller_name() -> String {
    "dwarpal.dev/gateway-controller".to_string()
}
fn is_default_controller_name(s: &str) -> bool {
    s == default_controller_name()
}
fn default_kube_sync() -> u64 {
    5
}
fn is_default_kube_sync(s: &u64) -> bool {
    *s == default_kube_sync()
}
fn is_yes(b: &bool) -> bool {
    *b
}

impl Default for KubernetesConfig {
    fn default() -> Self {
        KubernetesConfig {
            api_url: String::new(),
            token_file: default_kube_token(),
            ca_file: default_kube_ca(),
            namespace: String::new(),
            gateway_class: String::new(),
            controller_name: default_controller_name(),
            sync_secs: default_kube_sync(),
            write_status: true,
        }
    }
}

/// Where an upstream finds more targets, on top of `targets`, looked up
/// again every `refresh_secs`. A lookup that fails, or finds nothing,
/// keeps the targets the last good one found.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryConfig {
    pub kind: DiscoveryKind,
    /// `kubernetes`: the Service's name. `consul`: the service's name.
    /// `dns_srv`: the SRV name, such as `_http._tcp.api.example.com`.
    pub service: String,
    /// `kubernetes`: the Service's namespace. Empty: `[kubernetes]
    /// namespace`, else the pod's own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub namespace: String,
    /// `kubernetes`: the Service port, by name or number. Empty: the
    /// Service's only port.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub port: String,
    /// `consul`: the agent's address. Default `http://127.0.0.1:8500`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
    /// `consul`: only instances with this tag.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tag: String,
    /// `consul`: the datacenter. Empty: the agent's own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub datacenter: String,
    /// `consul`: the environment variable holding an ACL token.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token_env: String,
    /// Seconds between lookups, 1 to 3600.
    #[serde(
        default = "default_discovery_refresh",
        skip_serializing_if = "is_default_discovery_refresh"
    )]
    pub refresh_secs: u64,
}

fn default_discovery_refresh() -> u64 {
    10
}
fn is_default_discovery_refresh(s: &u64) -> bool {
    *s == default_discovery_refresh()
}

/// Where [`DiscoveryConfig`] looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryKind {
    /// The ready endpoints of a Kubernetes Service, from its
    /// EndpointSlices.
    Kubernetes,
    /// The instances of a Consul service that pass their health checks.
    Consul,
    /// DNS SRV records: each target's host, port and weight, lowest
    /// priority only.
    DnsSrv,
}

/// Names of routes and upstreams made from Kubernetes objects start with
/// this; others may not.
pub const KUBERNETES_PREFIX: &str = "k8s.";

/// Which Kubernetes object a route or upstream was made from, such as
/// `HTTPRoute shop/orders`. Such routes and upstreams belong to this
/// gateway alone: they are never written to the config file or shared with
/// a fleet, and are made again from the cluster after each change there.
pub type KubernetesSource = Option<String>;

/// Which part a site plays when its store is first set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SiteRole {
    /// Takes config changes and passes them to every gateway of the site,
    /// and to the standby site.
    #[default]
    Primary,
    /// Follows the primary site's config, takes no changes of its own, and
    /// can be promoted to primary when that site is lost.
    Standby,
}

/// `[cluster]`: this gateway's place in a fleet.
///
/// Everything in the config is shared by the gateways of a fleet except
/// what belongs to one machine: `[server]`, `[metrics]`, `[tracing]`,
/// `[rate_limit_store]`, `[cluster]` itself, and the `listen`, `tls` and
/// `allow_remote` settings of `[admin]` and `[portal]`. Those always come
/// from this gateway's own file.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClusterConfig {
    /// This gateway's name in the fleet view. Default: the host name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub node: String,
    /// Name of this gateway's site (data centre or region), such as
    /// `mumbai`. Every gateway of a site shares its store.
    pub site: String,
    /// `host:port` of this site's Redis (or Valkey) server, where the
    /// site's config and its gateways' heartbeats are kept. Plain TCP:
    /// keep it on a private network.
    pub store: String,
    /// Environment variable holding the store's password, sent with AUTH.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password_env: String,
    /// For disaster recovery: `host:port` of the other site's store. A
    /// standby site copies the primary's config from it; a primary uses it
    /// to notice that the other site was promoted while it was away.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub peer_store: String,
    /// Environment variable holding the peer store's password.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub peer_password_env: String,
    /// The part this site plays when its store is empty: `primary` (the
    /// default) or `standby`. After that the store remembers the site's
    /// role, and only a promotion changes it.
    #[serde(default, skip_serializing_if = "is_default_role")]
    pub role: SiteRole,
    /// Environment variable holding the fleet's secret, 32 bytes or more,
    /// the same on every gateway of both sites. Every config put in a
    /// store is signed with it, and one with a wrong signature is never
    /// applied, so write access to the store alone can't change the
    /// gateways.
    pub secret_env: String,
    /// Start of every key the gateway writes.
    #[serde(default = "default_cluster_prefix")]
    pub key_prefix: String,
    /// How often, in seconds, each gateway looks for a new config and
    /// reports that it is alive.
    #[serde(default = "default_cluster_sync")]
    pub sync_secs: u64,
    /// Address of this gateway's dashboard, linked from the fleet view.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub admin_url: String,
}

fn is_default_role(r: &SiteRole) -> bool {
    *r == SiteRole::Primary
}

fn default_cluster_prefix() -> String {
    "dwarpal:cluster:".to_string()
}

fn default_cluster_sync() -> u64 {
    2
}

fn validate_cluster(c: &ClusterConfig) -> Result<(), ConfigError> {
    let node_ok = c.node.is_empty() || valid_name(&c.node);
    if !node_ok {
        return err("cluster.node may use only letters, digits, - _ .");
    }
    if !valid_name(&c.site) {
        return err("cluster.site must be a name of letters, digits, - _ .");
    }
    let addr_ok = |a: &str| {
        a.rsplit_once(':')
            .is_some_and(|(h, p)| !h.is_empty() && p.parse::<u16>().is_ok_and(|p| p != 0))
    };
    if !addr_ok(&c.store) {
        return err(format!("cluster.store '{}' must be host:port", c.store));
    }
    if !c.peer_store.is_empty() && !addr_ok(&c.peer_store) {
        return err(format!(
            "cluster.peer_store '{}' must be host:port",
            c.peer_store
        ));
    }
    if c.peer_store.is_empty() && c.role == SiteRole::Standby {
        return err(
            "cluster.role = \"standby\" needs cluster.peer_store, the primary site's store",
        );
    }
    if c.secret_env.is_empty() {
        return err("cluster.secret_env must name the variable holding the fleet's secret");
    }
    if c.key_prefix.is_empty() || c.key_prefix.len() > 64 {
        return err("cluster.key_prefix must be 1 to 64 characters");
    }
    if !(1..=60).contains(&c.sync_secs) {
        return err("cluster.sync_secs must be 1 to 60");
    }
    if !c.admin_url.is_empty()
        && !(c.admin_url.starts_with("https://") || c.admin_url.starts_with("http://"))
    {
        return err("cluster.admin_url must start with http:// or https://");
    }
    Ok(())
}

impl Config {
    /// This config with everything that belongs to one machine taken from
    /// `local`: what a gateway runs when its fleet shares `self`.
    pub fn with_local_parts(mut self, local: &Config) -> Config {
        self.server = local.server.clone();
        self.metrics = local.metrics.clone();
        self.tracing = local.tracing.clone();
        self.rate_limit_store = local.rate_limit_store.clone();
        self.cluster = local.cluster.clone();
        self.kubernetes = local.kubernetes.clone();
        self.secrets = local.secrets.clone();
        // Where a gateway keeps its own traffic counts is its own business.
        if let Some(slo) = self.slo.as_mut() {
            slo.state_file = local
                .slo
                .as_ref()
                .map(|l| l.state_file.clone())
                .unwrap_or_default();
        }
        // Routes and upstreams made from Kubernetes come from this
        // gateway's own cluster, never the fleet's file.
        self.routes.retain(|r| r.kubernetes.is_none());
        self.upstreams.retain(|u| u.kubernetes.is_none());
        self.upstreams.extend(
            local
                .upstreams
                .iter()
                .filter(|u| u.kubernetes.is_some())
                .cloned(),
        );
        self.routes.extend(
            local
                .routes
                .iter()
                .filter(|r| r.kubernetes.is_some())
                .cloned(),
        );
        self.admin = match (self.admin.take(), &local.admin) {
            (_, None) => None,
            (None, Some(l)) => Some(l.clone()),
            (Some(mut s), Some(l)) => {
                s.listen = l.listen.clone();
                s.tls = l.tls.clone();
                s.allow_remote = l.allow_remote;
                Some(s)
            }
        };
        self.portal = match (self.portal.take(), &local.portal) {
            (_, None) => None,
            (None, Some(l)) => Some(l.clone()),
            (Some(mut s), Some(l)) => {
                s.listen = l.listen.clone();
                s.tls = l.tls.clone();
                s.allow_remote = l.allow_remote;
                Some(s)
            }
        };
        self
    }
}

/// A project: a named group of routes, such as one module of a product.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectConfig {
    pub name: String,
    /// What the project is, for people reading the dashboard.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Settings for this project's routes, over the global policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<crate::policy::PolicyConfig>,
}

/// `[slo]`: reliability targets, each with an error budget over a window
/// of days and emails when the budget burns too fast.
#[derive(Debug, Clone, PartialEq, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SloConfig {
    /// A file where each target's request counts are kept, so budgets
    /// survive a restart. Empty: in memory only. Belongs to this machine.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub state_file: String,
    #[serde(default, rename = "target", skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<SloTarget>,
}

/// One reliability target: `objective` percent of requests must be good
/// over the last `window_days`. A request is bad when it is answered 5xx
/// or, with `latency_ms`, takes longer than that.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SloTarget {
    pub name: String,
    /// Only this route's traffic. Not with `project`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub route: String,
    /// Only the routes of this project. Empty with no route: every route.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project: String,
    /// Percent of requests that must be good, such as 99.9.
    pub objective: f64,
    /// A request slower than this many milliseconds is bad. Missing: only
    /// 5xx answers are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    /// The span the objective is measured over, in days.
    #[serde(default = "default_slo_window")]
    pub window_days: u64,
    /// Burn-rate warnings need at least this many requests in their longer
    /// window, so a handful of requests can't set one off.
    #[serde(default = "default_min_requests")]
    pub min_requests: u64,
    /// Email warnings (with `[alerts.email]`). Off: only shown and logged.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub email: bool,
}

fn default_slo_window() -> u64 {
    30
}

/// Most reliability targets in one config.
pub const MAX_SLO_TARGETS: usize = 50;

/// Most different `latency_ms` values across all targets: each is counted
/// on every request.
pub const MAX_SLO_LATENCIES: usize = 8;

fn validate_slo(s: &SloConfig, cfg: &Config) -> Result<(), ConfigError> {
    if s.state_file.len() > 4096 || s.state_file.bytes().any(|b| b < 0x20) {
        return err("slo.state_file must be a file path");
    }
    if s.targets.len() > MAX_SLO_TARGETS {
        return err(format!("slo may have at most {MAX_SLO_TARGETS} targets"));
    }
    let mut names = HashSet::new();
    let mut latencies = HashSet::new();
    for t in &s.targets {
        validate_slo_target(t, cfg)?;
        if !names.insert(t.name.as_str()) {
            return err(format!("slo target '{}' is defined twice", t.name));
        }
        latencies.extend(t.latency_ms);
    }
    if latencies.len() > MAX_SLO_LATENCIES {
        return err(format!(
            "slo targets may use at most {MAX_SLO_LATENCIES} different latency_ms values"
        ));
    }
    Ok(())
}

/// Checks one reliability target against the routes and projects of `cfg`.
pub fn validate_slo_target(t: &SloTarget, cfg: &Config) -> Result<(), ConfigError> {
    if !valid_name(&t.name) {
        return err(format!(
            "slo target name '{}' may use only letters, digits, - _ .",
            t.name
        ));
    }
    let what = format!("slo target '{}'", t.name);
    if !(t.objective.is_finite() && t.objective >= 50.0 && t.objective <= 99.999) {
        return err(format!(
            "{what}: objective must be a percent from 50 to 99.999"
        ));
    }
    if !(7..=90).contains(&t.window_days) {
        return err(format!("{what}: window_days must be 7 to 90"));
    }
    if t.latency_ms.is_some_and(|l| !(1..=60_000).contains(&l)) {
        return err(format!("{what}: latency_ms must be 1 to 60000"));
    }
    if t.min_requests > 1_000_000 {
        return err(format!("{what}: min_requests must be at most 1000000"));
    }
    match (t.route.is_empty(), t.project.is_empty()) {
        (false, false) => return err(format!("{what} takes route or project, not both")),
        (false, true) if !cfg.routes.iter().any(|r| r.name == t.route) => {
            return err(format!("{what}: no route named '{}'", t.route));
        }
        (true, false) if !cfg.projects.iter().any(|p| p.name == t.project) => {
            return err(format!("{what}: no project named '{}'", t.project));
        }
        _ => {}
    }
    Ok(())
}

/// Longest project description accepted.
pub const MAX_PROJECT_DESCRIPTION: usize = 300;

/// Alert rules, checked against the gateway's own counters, and where a
/// firing or resolved alert is sent.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AlertsConfig {
    /// How often, in seconds, the rules are checked.
    #[serde(default = "default_alert_interval")]
    pub check_interval_secs: u64,
    /// Email delivery. Without it alerts are only logged and shown on the
    /// dashboard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<AlertEmailConfig>,
    #[serde(default, rename = "rule", skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<AlertRule>,
    /// How often attacks are emailed. What is detected, and where, is set
    /// in `[policy.attacks]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attacks: Option<AttackEmailConfig>,
}

/// How often attack detection emails.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AttackEmailConfig {
    /// After the first attack email, wait at least this many seconds
    /// before the next.
    #[serde(default = "default_attack_batch")]
    pub email_every_secs: u64,
    /// Report an attack from the same client again every this many
    /// minutes while it goes on.
    #[serde(default = "default_attack_repeat")]
    pub repeat_minutes: u64,
    // Older configs set detection here. They move to `[policy.attacks]`
    // when the config is read, and are never written back.
    #[serde(default, skip_serializing)]
    signatures: Option<bool>,
    #[serde(default, skip_serializing)]
    brute_force: Option<u64>,
    #[serde(default, skip_serializing)]
    scan: Option<u64>,
    #[serde(default, skip_serializing)]
    flood: Option<u64>,
    #[serde(default, skip_serializing)]
    window_secs: Option<u64>,
    #[serde(default, skip_serializing)]
    ignore_ips: Option<Vec<String>>,
}

impl Default for AttackEmailConfig {
    fn default() -> Self {
        AttackEmailConfig {
            email_every_secs: default_attack_batch(),
            repeat_minutes: default_attack_repeat(),
            signatures: None,
            brute_force: None,
            scan: None,
            flood: None,
            window_secs: None,
            ignore_ips: None,
        }
    }
}

impl AttackEmailConfig {
    /// Email pacing taken from full detection settings.
    pub fn pacing_of(a: &AttacksConfig) -> AttackEmailConfig {
        AttackEmailConfig {
            email_every_secs: a.email_every_secs,
            repeat_minutes: a.repeat_minutes,
            ..AttackEmailConfig::default()
        }
    }
}

impl Config {
    /// Moves detection settings an older `[alerts.attacks]` held into the
    /// global policy. Such a section turned detection on, so it still does
    /// unless the global policy says otherwise.
    fn move_old_attack_settings(&mut self) {
        let Some(old) = self.alerts.as_mut().and_then(|a| a.attacks.as_mut()) else {
            return;
        };
        let taken = AttackEmailConfig {
            email_every_secs: old.email_every_secs,
            repeat_minutes: old.repeat_minutes,
            ..AttackEmailConfig::default()
        };
        let old = std::mem::replace(old, taken);
        let p = self.policy.get_or_insert_with(Default::default);
        let a = &mut p.attacks;
        if a.enabled.is_none() && p.template.is_none() {
            a.enabled = Some(true);
        }
        a.signatures = a.signatures.or(old.signatures);
        a.brute_force = a.brute_force.or(old.brute_force);
        a.scan = a.scan.or(old.scan);
        a.flood = a.flood.or(old.flood);
        a.window_secs = a.window_secs.or(old.window_secs);
        if a.ignore_ips.is_empty()
            && let Some(ips) = old.ignore_ips
        {
            a.ignore_ips = ips;
        }
    }
}

/// What attack detection looks for and how often it emails. Detection only
/// watches: every request still goes where it would have gone.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AttacksConfig {
    /// Look inside each request (path, query, `user-agent`, `referer`)
    /// for SQL injection, cross-site scripting, path traversal, command
    /// injection, Log4Shell, SSRF, probes for secret files and attack
    /// tools.
    #[serde(default = "yes")]
    pub signatures: bool,
    /// Report a client that fails auth (401 or 403) this many times in a
    /// window: password or key guessing. 0 turns it off.
    #[serde(default = "default_brute_force")]
    pub brute_force: u64,
    /// Report a client that gets this many 404s in a window: someone
    /// mapping the API. 0 turns it off.
    #[serde(default = "default_scan")]
    pub scan: u64,
    /// Report a client that sends this many requests in a window. 0 turns
    /// it off.
    #[serde(default = "default_flood")]
    pub flood: u64,
    /// The span, in seconds, that the counts above are taken over.
    #[serde(default = "default_attack_window")]
    pub window_secs: u64,
    /// After the first attack email, wait at least this many seconds
    /// before the next, so a big attack sends a few summaries, not
    /// thousands of emails.
    #[serde(default = "default_attack_batch")]
    pub email_every_secs: u64,
    /// Report an attack from the same client again every this many
    /// minutes while it goes on. 0 reports each client and attack once
    /// until it has been quiet for a day.
    #[serde(default = "default_attack_repeat")]
    pub repeat_minutes: u64,
    /// Addresses or CIDR blocks never reported, such as your own
    /// security scanner or monitoring.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignore_ips: Vec<String>,
}

impl Default for AttacksConfig {
    fn default() -> Self {
        AttacksConfig {
            signatures: true,
            brute_force: default_brute_force(),
            scan: default_scan(),
            flood: default_flood(),
            window_secs: default_attack_window(),
            email_every_secs: default_attack_batch(),
            repeat_minutes: default_attack_repeat(),
            ignore_ips: Vec::new(),
        }
    }
}

fn yes() -> bool {
    true
}

fn default_brute_force() -> u64 {
    20
}

fn default_scan() -> u64 {
    50
}

fn default_flood() -> u64 {
    3000
}

fn default_attack_window() -> u64 {
    60
}

fn default_attack_batch() -> u64 {
    300
}

fn default_attack_repeat() -> u64 {
    60
}

/// Checks the `[alerts.attacks]` email pacing.
pub fn validate_attack_email(a: &AttackEmailConfig) -> Result<(), ConfigError> {
    if !(10..=86_400).contains(&a.email_every_secs) {
        return err("alerts.attacks.email_every_secs must be 10 to 86400");
    }
    if a.repeat_minutes > 7 * 24 * 60 {
        return err("alerts.attacks.repeat_minutes must be at most 10080 (a week)");
    }
    Ok(())
}

/// Checks full detection settings, as the dashboard sends them.
pub fn validate_attacks(a: &AttacksConfig) -> Result<(), ConfigError> {
    if !(10..=3600).contains(&a.window_secs) {
        return err("alerts.attacks.window_secs must be 10 to 3600");
    }
    if !(10..=86_400).contains(&a.email_every_secs) {
        return err("alerts.attacks.email_every_secs must be 10 to 86400");
    }
    if a.repeat_minutes > 7 * 24 * 60 {
        return err("alerts.attacks.repeat_minutes must be at most 10080 (a week)");
    }
    for (name, n) in [
        ("brute_force", a.brute_force),
        ("scan", a.scan),
        ("flood", a.flood),
    ] {
        if n > 10_000_000 {
            return err(format!("alerts.attacks.{name} must be at most 10000000"));
        }
    }
    if a.ignore_ips.len() > 1000 {
        return err("alerts.attacks.ignore_ips may list at most 1000 blocks");
    }
    for b in &a.ignore_ips {
        crate::iplist::Block::parse(b)
            .map_err(|e| ConfigError(format!("alerts.attacks.ignore_ips: {e}")))?;
    }
    Ok(())
}

impl Default for AlertsConfig {
    fn default() -> Self {
        AlertsConfig {
            check_interval_secs: default_alert_interval(),
            email: None,
            rules: Vec::new(),
            attacks: None,
        }
    }
}

fn default_alert_interval() -> u64 {
    15
}

/// An SMTP server that alert emails go through.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AlertEmailConfig {
    /// Host name of the SMTP server, also the name its certificate must hold.
    pub smtp_host: String,
    /// Port: usually 587 with `starttls`, 465 with `tls`.
    #[serde(default = "default_smtp_port")]
    pub smtp_port: u16,
    #[serde(default, skip_serializing_if = "SmtpSecurity::is_default")]
    pub security: SmtpSecurity,
    /// User name for SMTP AUTH. Empty sends no AUTH.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    /// Environment variable that holds the SMTP password, so the password
    /// is never in the config file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password_env: String,
    /// The sender: `alerts@example.com` or `Dwarpal <alerts@example.com>`.
    pub from: String,
    /// Who gets every alert.
    pub to: Vec<String>,
    /// Subject line prefix.
    #[serde(default = "default_subject_prefix")]
    pub subject_prefix: String,
    /// Seconds to wait for the SMTP server at each step.
    #[serde(default = "default_smtp_timeout")]
    pub timeout_secs: u64,
}

fn default_smtp_port() -> u16 {
    587
}

fn default_subject_prefix() -> String {
    "[dwarpal]".to_string()
}

fn default_smtp_timeout() -> u64 {
    10
}

/// How the connection to the SMTP server is protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SmtpSecurity {
    /// Plain connection upgraded with STARTTLS, which must succeed.
    #[default]
    Starttls,
    /// TLS from the first byte (SMTPS, usually port 465).
    Tls,
    /// No encryption. Only for an SMTP server on loopback.
    None,
}

impl SmtpSecurity {
    fn is_default(&self) -> bool {
        *self == SmtpSecurity::default()
    }
}

/// What an alert rule watches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertMetric {
    /// Percent of requests in the window that got a 5xx answer.
    ErrorRate,
    /// Percent of requests in the window that got a 4xx answer.
    ClientErrorRate,
    /// Estimated 95th percentile latency in the window, in milliseconds.
    LatencyP95Ms,
    /// Estimated 99th percentile latency in the window, in milliseconds.
    LatencyP99Ms,
    /// Requests per second over the window.
    RequestsPerSecond,
    /// Requests refused by a rate limit in the window.
    RateLimited,
    /// Requests refused for a missing or bad credential in the window.
    AuthFailed,
    /// Requests that failed because no upstream answered, in the window.
    UpstreamErrors,
    /// Upstream targets the health checks mark down, right now.
    UnhealthyTargets,
}

impl AlertMetric {
    pub fn as_str(&self) -> &'static str {
        match self {
            AlertMetric::ErrorRate => "error_rate",
            AlertMetric::ClientErrorRate => "client_error_rate",
            AlertMetric::LatencyP95Ms => "latency_p95_ms",
            AlertMetric::LatencyP99Ms => "latency_p99_ms",
            AlertMetric::RequestsPerSecond => "requests_per_second",
            AlertMetric::RateLimited => "rate_limited",
            AlertMetric::AuthFailed => "auth_failed",
            AlertMetric::UpstreamErrors => "upstream_errors",
            AlertMetric::UnhealthyTargets => "unhealthy_targets",
        }
    }

    /// Rates and percentiles mean little over a handful of requests.
    pub fn needs_min_requests(&self) -> bool {
        matches!(
            self,
            AlertMetric::ErrorRate
                | AlertMetric::ClientErrorRate
                | AlertMetric::LatencyP95Ms
                | AlertMetric::LatencyP99Ms
        )
    }
}

/// One alert: fires when `metric` goes above `above` (or below `below`),
/// and resolves when it comes back.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AlertRule {
    pub name: String,
    pub metric: AlertMetric,
    /// Only this route's traffic. Empty means every route together.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub route: String,
    /// For `unhealthy_targets`: only this upstream. Empty means all.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub upstream: String,
    /// Fire when the value is greater than this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub above: Option<f64>,
    /// Fire when the value is less than this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub below: Option<f64>,
    /// The span, in seconds, that counts and rates are taken over.
    #[serde(default = "default_alert_window")]
    pub window_secs: u64,
    /// For rates and latency: fewer requests than this in the window
    /// count as no data, and the rule does not fire.
    #[serde(default = "default_min_requests")]
    pub min_requests: u64,
    /// Send the alert again every this many minutes while it fires. 0
    /// sends it once when it fires and once when it resolves.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub repeat_minutes: u64,
}

fn default_alert_window() -> u64 {
    300
}

fn default_min_requests() -> u64 {
    20
}

/// Most alert rules in one config.
pub const MAX_ALERT_RULES: usize = 100;

/// Longest alert window, in seconds.
pub const MAX_ALERT_WINDOW: u64 = 3600;

/// True for a plain email address: one `@`, no spaces, brackets or
/// control characters, so it can go in an SMTP command and a header.
pub fn valid_email(a: &str) -> bool {
    let Some((local, domain)) = a.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && a.len() <= 254
        && !domain.contains('@')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && a.bytes()
            .all(|b| b.is_ascii_graphic() && !b"<>()[]\\,;:\"".contains(&b))
}

/// The address in a sender like `Name <addr>`, or the whole text.
pub fn email_address(sender: &str) -> &str {
    match (sender.rfind('<'), sender.rfind('>')) {
        (Some(a), Some(b)) if a < b && b == sender.len() - 1 => &sender[a + 1..b],
        _ => sender,
    }
}

fn validate_alerts(a: &AlertsConfig, cfg: &Config) -> Result<(), ConfigError> {
    if !(5..=300).contains(&a.check_interval_secs) {
        return err("alerts.check_interval_secs must be 5 to 300");
    }
    if let Some(e) = &a.email {
        if e.smtp_host.is_empty()
            || e.smtp_host.len() > 253
            || !e
                .smtp_host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b':'))
        {
            return err("alerts.email.smtp_host must be a host name or IP address");
        }
        if e.smtp_port == 0 {
            return err("alerts.email.smtp_port must not be 0");
        }
        let loopback = e.smtp_host.eq_ignore_ascii_case("localhost")
            || e.smtp_host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback());
        if e.security == SmtpSecurity::None && !loopback {
            return err(
                "alerts.email.security = \"none\" is only for an SMTP server on loopback; \
                 use \"starttls\" or \"tls\"",
            );
        }
        if !e.password_env.is_empty()
            && !e
                .password_env
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return err("alerts.email.password_env must be an environment variable name");
        }
        if !e.password_env.is_empty() && e.username.is_empty() {
            return err("alerts.email.password_env needs a username");
        }
        if e.username.len() > 256 || e.username.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return err("alerts.email.username must be at most 256 visible characters");
        }
        let display = e.from.trim_end();
        if display.bytes().any(|b| b < 0x20 || b == 0x7f) || display.len() > 320 {
            return err("alerts.email.from must be one line");
        }
        if !valid_email(email_address(&e.from)) {
            return err(format!(
                "alerts.email.from '{}' needs an email address, like alerts@example.com",
                e.from
            ));
        }
        if e.to.is_empty() || e.to.len() > 50 {
            return err("alerts.email.to must list 1 to 50 addresses");
        }
        if let Some(bad) = e.to.iter().find(|t| !valid_email(t)) {
            return err(format!("alerts.email.to: '{bad}' is not an email address"));
        }
        if e.subject_prefix.len() > 64 || e.subject_prefix.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return err("alerts.email.subject_prefix must be at most 64 visible characters");
        }
        if !(1..=120).contains(&e.timeout_secs) {
            return err("alerts.email.timeout_secs must be 1 to 120");
        }
    }
    if let Some(at) = &a.attacks {
        validate_attack_email(at)?;
    }
    if a.rules.len() > MAX_ALERT_RULES {
        return err(format!("alerts may have at most {MAX_ALERT_RULES} rules"));
    }
    let mut names = HashSet::new();
    for r in &a.rules {
        validate_alert_rule(r, cfg)?;
        if r.window_secs < a.check_interval_secs {
            return err(format!(
                "alert rule '{}': window_secs must be at least alerts.check_interval_secs ({})",
                r.name, a.check_interval_secs
            ));
        }
        if !names.insert(r.name.as_str()) {
            return err(format!("alert rule '{}' is defined twice", r.name));
        }
    }
    Ok(())
}

/// Checks one rule against the routes and upstreams of `cfg`.
pub fn validate_alert_rule(r: &AlertRule, cfg: &Config) -> Result<(), ConfigError> {
    if !valid_name(&r.name) {
        return err(format!(
            "alert rule name '{}' may use only letters, digits, - _ .",
            r.name
        ));
    }
    let what = format!("alert rule '{}'", r.name);
    match (r.above, r.below) {
        (Some(_), Some(_)) => return err(format!("{what} takes above or below, not both")),
        (None, None) => return err(format!("{what} needs above or below")),
        (Some(v), None) | (None, Some(v)) if !v.is_finite() || v < 0.0 => {
            return err(format!("{what}: the threshold must be a number 0 or more"));
        }
        _ => {}
    }
    if !(30..=MAX_ALERT_WINDOW).contains(&r.window_secs) {
        return err(format!(
            "{what}: window_secs must be 30 to {MAX_ALERT_WINDOW}"
        ));
    }
    if r.repeat_minutes > 7 * 24 * 60 {
        return err(format!("{what}: repeat_minutes must be at most 10080"));
    }
    if matches!(
        r.metric,
        AlertMetric::LatencyP95Ms | AlertMetric::LatencyP99Ms
    ) && r.above.is_some_and(|v| v >= 10_000.0)
    {
        return err(format!(
            "{what}: latency is measured up to 10000 ms, so above must be less"
        ));
    }
    if r.metric == AlertMetric::UnhealthyTargets {
        if !r.route.is_empty() {
            return err(format!(
                "{what}: unhealthy_targets is per upstream; use upstream, not route"
            ));
        }
        if !r.upstream.is_empty() && cfg.upstream(&r.upstream).is_none() {
            return err(format!("{what}: no upstream named '{}'", r.upstream));
        }
    } else {
        if !r.upstream.is_empty() {
            return err(format!(
                "{what}: upstream is only for unhealthy_targets; use route"
            ));
        }
        if !r.route.is_empty() && !cfg.routes.iter().any(|x| x.name == r.route) {
            return err(format!("{what}: no route named '{}'", r.route));
        }
    }
    Ok(())
}

/// Where gateway instances add up what each spent of a rate limit.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RateLimitStoreConfig {
    /// `host:port` of a Redis server (or one that speaks its protocol, such
    /// as Valkey). The connection is plain TCP: keep it on a private network.
    pub redis: String,
    /// Environment variable holding the server's password, sent with AUTH.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password_env: String,
    /// Start of every key the gateway writes.
    #[serde(default = "default_store_prefix")]
    pub key_prefix: String,
    /// How often, in milliseconds, each instance reports what it spent and
    /// learns what the others did. Between reports each instance can let
    /// through up to its own share of a burst.
    #[serde(default = "default_sync_ms")]
    pub sync_ms: u64,
}

fn default_store_prefix() -> String {
    "dwarpal:rl:".to_string()
}

fn default_sync_ms() -> u64 {
    100
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    /// Address the gateway listens on, for example `0.0.0.0:8080`.
    pub listen: String,
    /// Worker threads for the proxy service. Defaults to the Pingora default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threads: Option<usize>,
    /// Path the gateway answers itself, for load balancer liveness checks.
    #[serde(default = "default_health_path")]
    pub health_path: String,
    /// Header that carries the client's API key.
    #[serde(default = "default_api_key_header")]
    pub api_key_header: String,
    /// Header the gateway sets on upstream requests with the authenticated
    /// consumer's name. Any copy sent by the client is removed first.
    #[serde(default = "default_consumer_header")]
    pub consumer_header: String,
    /// Load balancers and proxies in front of the gateway, as addresses or
    /// CIDR blocks. For a connection from one of them, the client's
    /// address (for rate limits and `allow_ips`/`deny_ips`) is read from
    /// `X-Forwarded-For`: its rightmost entry that is not itself listed
    /// here. Empty (the default): the connection's peer is the client.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trusted_proxies: Vec<String>,
    /// After SIGTERM, seconds to keep accepting new connections so a load
    /// balancer in front can stop sending traffic. Default 0.
    #[serde(default)]
    pub grace_period_secs: u64,
    /// After the grace period, seconds in-flight requests get to finish
    /// before the process exits. Default 5.
    #[serde(default = "default_shutdown_timeout")]
    pub shutdown_timeout_secs: u64,
    /// Write one JSON access log line per request to stdout. Default true.
    /// The dashboard's counters work either way.
    #[serde(default = "default_true")]
    pub access_log: bool,
    /// Let idle worker threads take tasks queued on busy ones. Default true.
    /// Turning it off gave about 20% more requests per second in our
    /// benchmark, but load can then sit unevenly on the threads, so measure
    /// on your own traffic first. Read at start only.
    #[serde(default = "default_true")]
    pub work_stealing: bool,
    /// Also accept cleartext HTTP/2 on `listen` (h2c with prior knowledge,
    /// as gRPC clients without TLS speak it). Default `false`. Read at
    /// start only.
    #[serde(default, skip_serializing_if = "is_false")]
    pub h2c: bool,
    /// Which proxy engine serves traffic: `core`, Dwarpal's own (default),
    /// or `pingora`. Read at start only.
    #[serde(default)]
    pub engine: Engine,
    /// An HTTPS listener, alongside `listen`. Read at start only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<ServerTls>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServerTls {
    /// Address for HTTPS, for example `0.0.0.0:8443`.
    pub listen: String,
    /// PEM file with the certificate chain, server certificate first.
    /// Checked every 10 seconds; a changed pair is used from the next
    /// connection on. Leave out with `acme`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cert_file: String,
    /// PEM file with the private key (PKCS#8, PKCS#1 or SEC1).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key_file: String,
    /// Offer HTTP/2 to clients as well as HTTP/1.1 (default `true`).
    #[serde(default = "default_true")]
    pub http2: bool,
    /// Also serve HTTP/3 over QUIC on the same address, over UDP (default
    /// `false`). Core engine only.
    #[serde(default)]
    pub http3: bool,
    /// Key exchanges offered to clients, from `x25519`, `p256` and `p384`.
    /// Default `["x25519", "p256"]`, which every current browser and HTTP
    /// library speaks. Adding `p384` makes the TLS library choose it
    /// whenever a client lists it, which costs about five times the CPU of
    /// X25519 per new connection: add it only for clients that need it.
    #[serde(
        default = "default_key_exchange",
        skip_serializing_if = "is_default_key_exchange"
    )]
    pub key_exchange: Vec<KeyExchange>,
    /// Get the certificate over ACME instead of from files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acme: Option<AcmeConfig>,
    /// Ask clients for a certificate (mutual TLS), for routes with
    /// `auth = "mtls"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_auth: Option<ClientAuthConfig>,
}

/// A TLS key exchange group, for `[server.tls] key_exchange`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyExchange {
    X25519,
    P256,
    P384,
}

fn default_key_exchange() -> Vec<KeyExchange> {
    vec![KeyExchange::X25519, KeyExchange::P256]
}

fn is_default_key_exchange(k: &[KeyExchange]) -> bool {
    k == default_key_exchange().as_slice()
}

/// Client certificates on the HTTPS listener.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClientAuthConfig {
    /// PEM file of the certificate authorities whose client certificates
    /// are accepted.
    pub ca_file: String,
    /// Refuse the TLS handshake without a client certificate. Off by
    /// default: the handshake asks for one, and only `mtls` routes need it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub required: bool,
}

/// A client known by its certificate, for routes with `auth = "mtls"`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClientCertConfig {
    /// Consumer name, used in logs, limits and the consumer header.
    pub name: String,
    /// Hex SHA-256 of the client's leaf certificate (DER), as
    /// `openssl x509 -in client.pem -outform der | sha256sum` prints it.
    pub cert_sha256: String,
    /// Routes this client may call. Empty means every `mtls` route.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit: Option<RateLimitConfig>,
    /// Consumer groups, for routes' `allow_groups` and `deny_groups`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
}

/// A user name and password for routes with `auth = "basic"` (HTTP Basic,
/// RFC 7617).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BasicAuthUserConfig {
    /// The user name, which is also the consumer name in logs, limits and
    /// the consumer header.
    pub name: String,
    /// A salted PBKDF2-SHA256 hash of the password, never the password:
    /// `$pbkdf2-sha256$i=<iterations>$<salt>$<hash>`. Make one with
    /// `dwarpal hash-password`.
    pub password_hash: String,
    /// Routes this user may call. Empty means every `basic` route.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<String>,
    /// A limit for this user, replacing the route's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit: Option<RateLimitConfig>,
    /// Consumer groups, for routes' `allow_groups` and `deny_groups`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
}

/// The default ACME directory: Let's Encrypt's production service.
pub const LETS_ENCRYPT: &str = "https://acme-v02.api.letsencrypt.org/directory";

fn default_acme_directory() -> String {
    LETS_ENCRYPT.to_string()
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AcmeConfig {
    /// The names on the certificate, for example `["api.example.com"]`.
    /// Each must resolve to this gateway, whose plain HTTP listener must be
    /// reachable on port 80 for the HTTP-01 challenge.
    pub domains: Vec<String>,
    /// Email addresses the certificate authority may write to about the
    /// account, such as expiry warnings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contact: Vec<String>,
    /// The ACME directory URL (default: Let's Encrypt). Let's Encrypt's
    /// staging service, for trying things out, is
    /// `https://acme-staging-v02.api.letsencrypt.org/directory`.
    #[serde(default = "default_acme_directory")]
    pub directory: String,
    /// Folder for the account key and the certificate, so restarts reuse
    /// them. Keep it private: it holds private keys.
    pub cache_dir: String,
    /// Must be `true`: you agree to the certificate authority's terms of
    /// service (for Let's Encrypt, its Subscriber Agreement).
    #[serde(default)]
    pub terms_agreed: bool,
    /// A PEM file of extra roots to trust for the ACME directory itself,
    /// for a private certificate authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_file: Option<String>,
    /// How to prove control of the names: `http-01` (default; the plain
    /// listener on port 80), `tls-alpn-01` (the HTTPS listener on port
    /// 443, core engine) or `dns-01` (a TXT record, needed for wildcards).
    #[serde(default, skip_serializing_if = "AcmeChallenge::is_default")]
    pub challenge: AcmeChallenge,
    /// The DNS provider for `dns-01`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns: Option<DnsConfig>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
pub enum AcmeChallenge {
    #[default]
    #[serde(rename = "http-01")]
    Http01,
    #[serde(rename = "tls-alpn-01")]
    TlsAlpn01,
    #[serde(rename = "dns-01")]
    Dns01,
}

impl AcmeChallenge {
    fn is_default(&self) -> bool {
        *self == AcmeChallenge::Http01
    }
}

/// Where `dns-01` puts its TXT records.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DnsConfig {
    pub provider: DnsProvider,
    /// `cloudflare` and `digitalocean`: a file holding an API token with
    /// DNS edit rights on the zone. A file, so the token stays out of the
    /// config. (`route53` reads the usual AWS environment variables.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_token_file: Option<String>,
    /// The provider's API base URL, for tests. Empty: the provider's own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_url: String,
    /// `route53`: the hosted zone to use. Empty: the public zone whose
    /// name is the longest suffix of the record's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosted_zone_id: Option<String>,
    /// `command`: a program and its arguments. It is run with `add` or
    /// `remove`, the record name and its value appended, and must exit 0.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// Seconds to wait after adding the records before the certificate
    /// authority looks them up (default 30).
    #[serde(default = "default_propagation_secs")]
    pub propagation_secs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DnsProvider {
    /// Cloudflare's DNS API.
    Cloudflare,
    /// AWS Route 53.
    Route53,
    /// DigitalOcean's DNS API.
    Digitalocean,
    /// Any DNS service, through a program of your own.
    Command,
}

impl DnsProvider {
    fn as_str(self) -> &'static str {
        match self {
            DnsProvider::Cloudflare => "cloudflare",
            DnsProvider::Route53 => "route53",
            DnsProvider::Digitalocean => "digitalocean",
            DnsProvider::Command => "command",
        }
    }
}

pub const CLOUDFLARE_API: &str = "https://api.cloudflare.com/client/v4";
pub const ROUTE53_API: &str = "https://route53.amazonaws.com";
pub const DIGITALOCEAN_API: &str = "https://api.digitalocean.com/v2";

impl DnsConfig {
    /// `api_url`, or the provider's own API when it is empty.
    pub fn api_base(&self) -> &str {
        match (self.api_url.as_str(), self.provider) {
            ("", DnsProvider::Cloudflare) => CLOUDFLARE_API,
            ("", DnsProvider::Route53) => ROUTE53_API,
            ("", DnsProvider::Digitalocean) => DIGITALOCEAN_API,
            (url, _) => url,
        }
    }
}

fn default_propagation_secs() -> u64 {
    30
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    /// One worker per CPU core, NGINX style.
    #[default]
    Core,
    /// Cloudflare's Pingora framework.
    Pingora,
}

fn default_true() -> bool {
    true
}

fn default_shutdown_timeout() -> u64 {
    5
}

/// Longest shutdown wait allowed for either setting.
pub const MAX_SHUTDOWN_SECS: u64 = 3600;

fn default_health_path() -> String {
    "/__dwarpal/health".to_string()
}
fn default_api_key_header() -> String {
    "x-api-key".to_string()
}
fn default_consumer_header() -> String {
    "x-consumer-name".to_string()
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpstreamConfig {
    pub name: String,
    /// `host:port` targets.
    pub targets: Vec<String>,
    /// How a target is picked for each request: `round_robin` (the
    /// default), `least_connections` or `hash`.
    #[serde(default, skip_serializing_if = "Balance::is_default")]
    pub balance: Balance,
    /// For `balance = "hash"`, what requests are keyed on: `client_ip` (the
    /// default), `path`, `consumer`, `header:<name>` or `cookie:<name>`. A
    /// request without the header or cookie is sent round robin.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hash_on: String,
    /// Each target's share of the traffic, in the order of `targets`, 1 to
    /// 1000. Empty: all the same.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weights: Vec<u16>,
    /// Takes a target out for a while after it fails requests in a row,
    /// before the health checks would notice. Off when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub circuit_breaker: Option<CircuitBreaker>,
    /// Connect to the targets over TLS.
    #[serde(default)]
    pub tls: bool,
    /// SNI and certificate name to use when `tls` is true.
    #[serde(default)]
    pub sni: String,
    /// Speak HTTP/2 to the targets: over TLS (ALPN `h2`) when `tls` is
    /// true, cleartext (h2c, prior knowledge) otherwise. Requests share a
    /// few connections as streams, and response trailers are passed on, as
    /// gRPC services need.
    #[serde(default, skip_serializing_if = "is_false")]
    pub http2: bool,
    /// Seconds between TCP health checks. 0 turns health checks off.
    #[serde(default = "default_health_interval")]
    pub health_check_interval_secs: u64,
    /// A file holding a shared secret (32 bytes or more). With it, every
    /// request to this upstream carries `x-dwarpal-signature`, an
    /// HMAC-SHA256 over the request line, host, request id and consumer,
    /// so the service can tell the request came through the gateway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_secret_file: Option<String>,
    /// With `sign_secret_file`: read each request body whole, send it with
    /// `content-digest`, and sign the digest too (`v2` in the signature).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sign_body: bool,
    /// Largest request body read for `sign_body`; past it the gateway
    /// answers 413. Default 1 MiB (the Pingora engine reads at most 64 KiB).
    #[serde(default = "default_sign_body_max")]
    pub sign_body_max_bytes: usize,
    /// Longest wait, in milliseconds, to open a connection to a target
    /// (TCP, and the TLS handshake when `tls` is true).
    #[serde(default = "default_connect_timeout")]
    pub connect_timeout_ms: u64,
    /// Longest wait, in seconds, for the response head and between reads of
    /// the response body.
    #[serde(default = "default_read_timeout")]
    pub read_timeout_secs: u64,
    /// How many other targets to try when one fails. A target that can't be
    /// connected to is always skipped this way; a target that fails before
    /// answering is skipped only for GET, HEAD and OPTIONS requests with no
    /// body, which are safe to send twice.
    #[serde(default = "default_retries")]
    pub retries: u8,
    /// With a path, health checks are HTTP: a GET to it (over TLS when
    /// `tls` is true) passes on any 2xx or 3xx answer. Without, they only
    /// open a TCP connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_check_path: Option<String>,
    /// Host header of the HTTP check. Default: `sni`, or the first
    /// target's host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_check_host: Option<String>,
    /// With `http2`: health checks call the standard gRPC health service
    /// (`grpc.health.v1.Health/Check`) for this service name, and pass
    /// when it answers `SERVING`. An empty name asks about the whole
    /// server. Not with `health_check_path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_check_grpc_service: Option<String>,
    /// Longest wait for one check, in milliseconds.
    #[serde(default = "default_check_timeout")]
    pub health_check_timeout_ms: u64,
    /// Checks in a row that must fail before a target is taken out, and
    /// pass before it is put back.
    #[serde(default = "default_check_count")]
    pub health_check_failures: u8,
    #[serde(default = "default_check_count")]
    pub health_check_successes: u8,
    /// How often, in seconds, target host names are looked up again, so a
    /// backend that moves to a new address is followed. 0 looks them up
    /// only when the upstream is created or changed. Targets given as IP
    /// addresses are never looked up.
    #[serde(
        default = "default_dns_refresh",
        skip_serializing_if = "is_default_dns_refresh"
    )]
    pub dns_refresh_secs: u64,
    /// More targets found by a service registry: Kubernetes, Consul or
    /// DNS SRV records. With it, `targets` may be empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery: Option<DiscoveryConfig>,
    /// Set on upstreams made from Kubernetes objects; see
    /// [`KubernetesSource`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubernetes: KubernetesSource,
}

fn default_dns_refresh() -> u64 {
    30
}

fn is_default_dns_refresh(s: &u64) -> bool {
    *s == default_dns_refresh()
}

/// Most addresses and blocks a route's allow and deny lists may hold
/// together: each request checks them in turn.
const MAX_IP_BLOCKS: usize = 1_000;

fn default_health_interval() -> u64 {
    5
}

fn default_sign_body_max() -> usize {
    1024 * 1024
}

fn default_connect_timeout() -> u64 {
    5_000
}

fn default_read_timeout() -> u64 {
    60
}

fn default_retries() -> u8 {
    1
}

fn default_check_timeout() -> u64 {
    1_000
}

fn default_check_count() -> u8 {
    1
}

/// How an upstream picks a target for a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Balance {
    /// In turn, by weight.
    #[default]
    RoundRobin,
    /// The target with the fewest requests in flight for its weight.
    LeastConnections,
    /// The same key to the same target, on a consistent hash ring.
    Hash,
}

impl Balance {
    fn is_default(&self) -> bool {
        *self == Balance::RoundRobin
    }
}

/// When to take a failing target out of an upstream, and for how long.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CircuitBreaker {
    /// Failed requests in a row that open the circuit: connection errors,
    /// timeouts, and answers with one of `failure_statuses`.
    #[serde(default = "default_breaker_failures")]
    pub failures: u32,
    /// Seconds the target stays out. Each time it fails again straight
    /// after coming back, the wait grows by this much, up to ten times.
    #[serde(default = "default_breaker_open")]
    pub open_secs: u64,
    /// Answers that count as failures.
    #[serde(default = "default_breaker_statuses")]
    pub failure_statuses: Vec<u16>,
    /// Most of the targets, in percent, the breaker may have out at once.
    /// Past it, open targets are used rather than none.
    #[serde(default = "default_breaker_max_open")]
    pub max_open_percent: u8,
}

fn default_breaker_failures() -> u32 {
    5
}

fn default_breaker_open() -> u64 {
    30
}

fn default_breaker_statuses() -> Vec<u16> {
    vec![502, 503, 504]
}

fn default_breaker_max_open() -> u8 {
    50
}

/// Largest weight a target may have.
pub const MAX_WEIGHT: u16 = 1000;

/// Most checks in a row an upstream may ask for before a change.
const MAX_CHECK_COUNT: u8 = 10;

/// Longest connect timeout an upstream may set: one minute.
const MAX_CONNECT_MS: u64 = 60_000;
/// Longest read timeout an upstream may set: one hour.
const MAX_READ_SECS: u64 = 3_600;
/// Most other targets an upstream may try.
const MAX_RETRIES: u8 = 5;

impl UpstreamConfig {
    pub fn connect_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.connect_timeout_ms)
    }

    pub fn read_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.read_timeout_secs)
    }

    /// Host header of the HTTP health check.
    pub fn health_check_host(&self) -> String {
        if let Some(h) = &self.health_check_host {
            return h.clone();
        }
        if !self.sni.is_empty() {
            return self.sni.clone();
        }
        let t = self.targets.first().map(String::as_str).unwrap_or("");
        match t.rsplit_once(':') {
            Some((host, _)) => host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_string(),
            None => t.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    #[default]
    None,
    ApiKey,
    /// A bearer token from one of the `[[jwt_issuer]]`s.
    Jwt,
    /// A client certificate from one of the `[[client_cert]]`s, over the
    /// HTTPS listener with `[server.tls.client_auth]`.
    Mtls,
    /// A user name and password (HTTP Basic) from one of the
    /// `[[basic_auth_user]]`s.
    Basic,
    /// The answer of an external authorization service, one of the
    /// `[[ext_auth]]`s, named by the route's `ext_auth`.
    Ext,
    /// An opaque bearer token checked with one of the
    /// `[[oauth_introspection]]` endpoints, named by the route's
    /// `oauth_introspection`.
    #[serde(rename = "oauth")]
    OAuth,
    /// A request signed with a shared secret (draft-cavage HTTP
    /// Signatures, as Kong's hmac-auth) from one of the
    /// `[[hmac_credential]]`s.
    Hmac,
}

impl AuthMode {
    /// Whether the gateway reads the `Authorization` header itself. Such a
    /// route takes one `Authorization` header: with two, the gateway would
    /// check one and the upstream (which may read the other) could act on
    /// a credential nobody checked.
    pub fn reads_authorization(self) -> bool {
        matches!(
            self,
            AuthMode::Jwt | AuthMode::Basic | AuthMode::OAuth | AuthMode::Hmac
        )
    }
}

/// The answer to a request with more than one `Authorization` header on
/// a route that reads it.
pub const TWO_AUTHORIZATION: &str = "send one Authorization header, not several";

/// An OAuth 2.0 token introspection endpoint (RFC 7662,
/// `[[oauth_introspection]]`): routes with `auth = "oauth"` send it each
/// request's bearer token and let the request through when it says the
/// token is active and the checks here pass.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthIntrospectionConfig {
    /// Name used in logs, metrics and a route's `oauth_introspection`.
    pub name: String,
    /// The introspection endpoint, `http://` or `https://`.
    pub url: String,
    /// The gateway's client id at the authorization server.
    pub client_id: String,
    /// A file holding the client secret, or `secret:NAME`. Never inline.
    pub client_secret_file: String,
    /// How the gateway proves who it is to the endpoint.
    #[serde(default, skip_serializing_if = "is_default")]
    pub auth_method: IntrospectionAuthMethod,
    /// Longest wait for an answer, connecting included (default 500).
    #[serde(default = "default_ext_timeout")]
    pub timeout_ms: u64,
    /// Audiences accepted: the answer's `aud` must hold one of them.
    /// Empty: any (or none).
    #[serde(
        default,
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub audience: Vec<String>,
    /// Scopes the token must all have, in the answer's `scope`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_scopes: Vec<String>,
    /// The claim naming the consumer (default `sub`); `client_id` and then
    /// `username` when the answer has none.
    #[serde(default = "default_consumer_claim")]
    pub consumer_claim: String,
    /// Claims set on the upstream request, claim name to header name. A
    /// client's own headers of these names are always removed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub forward_claims: BTreeMap<String, String>,
    /// A claim whose value (a list of strings, or one string of names
    /// separated by spaces) gives the consumer's groups, for routes'
    /// `allow_groups` and `deny_groups`, as a `[[jwt_issuer]]`'s does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups_claim: Option<String>,
    /// Seconds an answer is kept (default 60; never past the token's
    /// `exp`; inactive answers at most 10). 0: off.
    #[serde(default = "default_introspection_cache")]
    pub cache_secs: u64,
}

/// `auth_method` of an `[[oauth_introspection]]` (RFC 6749 section 2.3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum IntrospectionAuthMethod {
    /// HTTP Basic with the client id and secret.
    #[default]
    ClientSecretBasic,
    /// `client_id` and `client_secret` in the form body.
    ClientSecretPost,
}

fn default_consumer_claim() -> String {
    "sub".to_string()
}

fn default_introspection_cache() -> u64 {
    60
}

/// A string or a list of strings, as a list.
fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::One(s) => vec![s],
        OneOrMany::Many(v) => v,
    })
}

/// An external authorization service (`[[ext_auth]]`): routes with
/// `auth = "ext"` send it each request's method, path and chosen headers,
/// never the body, and let the request through on a 2xx answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExtAuthConfig {
    /// Name used in logs, metrics and a route's `ext_auth`.
    pub name: String,
    /// Where the checks go, `http://` or `https://`. The request's path is
    /// added to this URL's path.
    pub url: String,
    /// Longest wait for an answer, connecting included (default 500).
    #[serde(default = "default_ext_timeout")]
    pub timeout_ms: u64,
    /// Request headers sent to the service (default `authorization` and
    /// `cookie`). The gateway always adds its own `x-forwarded-*` headers.
    #[serde(default = "default_ext_forward")]
    pub forward_headers: Vec<String>,
    /// Headers of a 2xx answer copied onto the upstream request. A
    /// client's own headers of these names are always removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub response_headers: Vec<String>,
    /// A header of a 2xx answer naming the consumer, for logs, rate limits
    /// and metrics. Empty: none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub consumer_header: String,
    /// What happens when the service can't be reached, times out or sends
    /// an answer the gateway can't read.
    #[serde(default, skip_serializing_if = "is_default")]
    pub failure_mode: ExtAuthFailure,
    /// Seconds an answer is kept for the same request, so the service is
    /// asked once (default 0: off).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_secs: u64,
    /// Headers sent to the service with values read from files (or
    /// `secret:NAME`), such as a token the service checks.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub header_files: BTreeMap<String, String>,
}

/// `failure_mode` of an `[[ext_auth]]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExtAuthFailure {
    /// Answer 503.
    #[default]
    Deny,
    /// Let the request through, with no consumer and none of the
    /// `response_headers`.
    Allow,
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

fn default_ext_timeout() -> u64 {
    500
}

fn default_ext_forward() -> Vec<String> {
    vec!["authorization".to_string(), "cookie".to_string()]
}

/// An identity provider whose JWT bearer tokens routes with
/// `auth = "jwt"` accept.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct JwtIssuerConfig {
    /// Name used in logs and in a route's `jwt_issuers`.
    pub name: String,
    /// The token's `iss` must equal this.
    pub issuer: String,
    /// When set, the token's `aud` must hold one of these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub audience: Vec<String>,
    /// The provider's JWKS URL, fetched in the background and every 10
    /// minutes. One of `jwks_url`, `jwks_file` or `hmac_secret_file`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jwks_url: Option<String>,
    /// A JWKS document on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jwks_file: Option<String>,
    /// A shared secret (32 bytes or more) for HS256, HS384 and HS512.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hmac_secret_file: Option<String>,
    /// Seconds of clock difference allowed on `exp` and `nbf` (default 60).
    #[serde(default = "default_leeway")]
    pub leeway_secs: u64,
    /// Routes this issuer's subjects may call. Empty means every `jwt`
    /// route.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<String>,
    /// A limit for each subject, replacing the route's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit: Option<RateLimitConfig>,
    /// Consumer groups every subject of this issuer is in, for routes'
    /// `allow_groups` and `deny_groups`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    /// A claim whose value (a list of strings, or one string of names
    /// separated by spaces) adds groups to the subject's, such as
    /// `groups` or `roles`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups_claim: Option<String>,
}

fn default_leeway() -> u64 {
    60
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteConfig {
    pub name: String,
    /// Path prefix, matched on whole segments: `/users` matches `/users` and
    /// `/users/42`, but not `/usersx`.
    pub path_prefix: String,
    /// Match the path exactly (ignoring ASCII case) instead of as a prefix.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub path_exact: bool,
    /// Optional host to match: exact (`api.example.com`) or a leading
    /// wildcard (`*.example.com`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Allowed methods. Empty means any method.
    #[serde(default)]
    pub methods: Vec<String>,
    pub upstream: String,
    /// Remove `path_prefix` from the path before forwarding.
    #[serde(default)]
    pub strip_prefix: bool,
    #[serde(default)]
    pub auth: AuthMode,
    /// With `auth = "jwt"`: the issuers accepted here. Empty means all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jwt_issuers: Vec<String>,
    /// With `auth = "ext"`: the `[[ext_auth]]` service that decides.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ext_auth: String,
    /// With `auth = "oauth"`: the `[[oauth_introspection]]` endpoint that
    /// checks the bearer token.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oauth_introspection: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit: Option<RateLimitConfig>,
    /// A limit for each client address (IPv6 by /64), checked before any
    /// API key, token or certificate, so failed sign-ins are limited too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip_rate_limit: Option<RateLimitConfig>,
    /// One limit for the whole route, shared by every caller, on top of
    /// each caller's own (`rate_limit` or the consumer's). Protects the
    /// upstream when consumers have generous limits of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_rate_limit: Option<RateLimitConfig>,
    /// Client addresses or CIDR blocks allowed on this route. Empty means
    /// any client not in `deny_ips`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_ips: Vec<String>,
    /// Client addresses or CIDR blocks refused on this route, checked first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny_ips: Vec<String>,
    /// Consumer groups allowed on this route, after sign-in. Empty means
    /// any consumer not in `deny_groups`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_groups: Vec<String>,
    /// Consumer groups refused on this route, checked first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny_groups: Vec<String>,
    /// With `auth = "basic"` or `"hmac"`: the realm in the
    /// `WWW-Authenticate` challenge. Empty means the route's name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub realm: String,
    /// With `auth = "basic"` or `"hmac"`: pass the client's
    /// `Authorization` header on to the upstream. Off by default, so the
    /// upstream never sees the password or signature.
    #[serde(default, skip_serializing_if = "is_false")]
    pub forward_credentials: bool,
    /// With `auth = "hmac"`: the signature must cover a `digest:
    /// SHA-256=<base64>` header, and the body (read whole, up to
    /// `max_body_bytes`) must match it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hmac_validate_body: bool,
    /// With `auth = "hmac"`: seconds a signed date may be off, either
    /// way. Unset: `[hmac_auth]`'s, or 300.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_skew_secs: Option<u64>,
    /// Answer every request without calling the upstream (maintenance),
    /// except for listed addresses or a secret header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminate: Option<crate::terminate::TerminateConfig>,
    /// Refuse requests by `user-agent`, before sign-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bots: Option<crate::bots::BotsConfig>,
    /// The project this route belongs to, a label the dashboard groups and
    /// filters by. Empty means no project.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project: String,
    /// Request shaping (see `shaping`): browser cross-origin access.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cors: Option<crate::shaping::CorsConfig>,
    /// Headers to set, remove or rename on the way to the upstream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_headers: Option<crate::shaping::HeaderRules>,
    /// Headers to set, remove or rename on the way back to the client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_headers: Option<crate::shaping::HeaderRules>,
    /// A regex rewrite of the path sent upstream, after `strip_prefix`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rewrite: Option<crate::shaping::RewriteConfig>,
    /// Answer every request with a redirect instead of forwarding it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect: Option<crate::shaping::RedirectConfig>,
    /// Redirect plain HTTP requests to HTTPS (308, which keeps the method).
    #[serde(default, skip_serializing_if = "is_false")]
    pub https_only: bool,
    /// The largest request body this route takes; past it, 413.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_body_bytes: Option<u64>,
    /// Compress answers (brotli or gzip) for clients that accept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compress: Option<crate::shaping::CompressConfig>,
    /// Query parameter and JSON body changes on the way to the upstream.
    /// See [`crate::transform`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_transform: Option<crate::transform::RequestTransform>,
    /// JSON body changes on the way back to the client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_transform: Option<crate::transform::ResponseTransform>,
    /// Sends a share of the route's requests to another upstream, such as
    /// a new release, instead of `upstream`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canary: Option<Canary>,
    /// Sends a copy of a share of the route's requests to another upstream
    /// and ignores its answers, to try a new release on real traffic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<Mirror>,
    /// Answers a retried request from the first one's answer, by the
    /// client's idempotency key, so a payment is never made twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency: Option<Idempotency>,
    /// Checks requests against an OpenAPI spec (see `openapi`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openapi: Option<crate::openapi::RouteOpenApi>,
    /// Answers repeated `GET` requests from the gateway's memory. See
    /// [`crate::cache`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<crate::cache::RouteCache>,
    /// Turns gRPC-Web calls (browsers) into gRPC for the route's `http2`
    /// upstream, and the answers back. See [`crate::grpc`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub grpc_web: bool,
    /// Answers JSON/REST calls by calling the gRPC methods a descriptor
    /// set describes. See [`crate::grpc_json`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grpc_json: Option<crate::grpc_json::RouteGrpcJson>,
    /// Set on routes made from Kubernetes objects; see
    /// [`KubernetesSource`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubernetes: KubernetesSource,
}

impl RouteConfig {
    /// The `WWW-Authenticate` challenge an `auth = "basic"` route answers a
    /// missing or wrong password with.
    pub fn basic_challenge(&self) -> String {
        format!("Basic realm=\"{}\", charset=\"UTF-8\"", self.realm_name())
    }

    /// The `WWW-Authenticate` challenge an `auth = "hmac"` route answers a
    /// missing or bad signature with: the headers it must cover.
    pub fn hmac_challenge(&self) -> String {
        format!(
            "Signature realm=\"{}\",headers=\"(request-target) date{}\"",
            self.realm_name(),
            if self.hmac_validate_body {
                " digest"
            } else {
                ""
            }
        )
    }

    fn realm_name(&self) -> &str {
        if self.realm.is_empty() {
            &self.name
        } else {
            &self.realm
        }
    }

    /// Whether the client's `Authorization` header is kept from the
    /// upstream (and from plugins): on `basic` and `hmac` routes, unless
    /// `forward_credentials` is set.
    pub fn strips_authorization(&self) -> bool {
        matches!(self.auth, AuthMode::Basic | AuthMode::Hmac) && !self.forward_credentials
    }

    /// With `auth = "hmac"`: seconds a signed date may be off.
    pub fn hmac_skew(&self, global: Option<&crate::hmacauth::HmacAuthConfig>) -> u64 {
        self.clock_skew_secs.unwrap_or_else(|| {
            global.map_or(crate::hmacauth::DEFAULT_CLOCK_SKEW_SECS, |g| {
                g.clock_skew_secs
            })
        })
    }
}

/// Idempotency keys on a route.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Idempotency {
    /// The request header with the key.
    #[serde(default = "default_idem_header")]
    pub header: String,
    /// Methods keys apply to.
    #[serde(default = "default_idem_methods")]
    pub methods: Vec<String>,
    /// Seconds a key and its answer are kept.
    #[serde(default = "default_idem_ttl")]
    pub ttl_secs: u64,
    /// Refuse requests of these methods that have no key, with 400.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// Largest request body, and largest answer kept. A larger request is
    /// refused with 413; a larger answer is passed on but not kept, so the
    /// key's outcome is unknown and a retry gets 409.
    #[serde(default = "default_idem_max")]
    pub max_body_bytes: usize,
    /// Most keys one caller (an API key or consumer, or a client address
    /// on a route without sign-in) may hold on this route at once. Past
    /// it a new key gets 429 until older ones expire, so one caller can't
    /// fill the gateway's store and leave no room for others' keys.
    #[serde(default = "default_idem_per_caller")]
    pub max_keys_per_caller: usize,
}

fn default_idem_per_caller() -> usize {
    10_000
}

fn default_idem_header() -> String {
    "idempotency-key".to_string()
}

fn default_idem_methods() -> Vec<String> {
    vec!["POST".to_string(), "PATCH".to_string()]
}

fn default_idem_ttl() -> u64 {
    86_400
}

fn default_idem_max() -> usize {
    1024 * 1024
}

/// A canary release: part of a route's traffic to another upstream.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Canary {
    pub upstream: String,
    /// Share of requests, 0 to 100.
    pub percent: u8,
    /// A request header that picks for itself: `1`, `true`, `yes` or
    /// `always` to the canary, `0`, `false`, `no` or `never` to the main
    /// upstream. Empty: none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub header: String,
    /// Keep each client on one side, by the same keys as an upstream's
    /// `hash_on`: `client_ip`, `path`, `consumer`, `header:<name>` or
    /// `cookie:<name>`. Empty: requests are split one by one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sticky_on: String,
}

/// Request mirroring: copies of part of a route's traffic to an upstream
/// whose answers are dropped.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Mirror {
    pub upstream: String,
    /// Share of requests copied, 1 to 100.
    #[serde(default = "default_mirror_percent")]
    pub percent: u8,
}

fn default_mirror_percent() -> u8 {
    100
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RateLimitConfig {
    /// Tokens added per second.
    pub requests_per_second: f64,
    /// Bucket size: the largest burst allowed after a quiet period.
    pub burst: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ApiKeyConfig {
    /// Consumer name, used in logs, limits and the consumer header.
    pub name: String,
    /// Hex SHA-256 of the key. Plain keys are never stored in config.
    /// Make one with `dwarpal hash-key`.
    pub key_sha256: String,
    /// Optional per-consumer limit that replaces the route's limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit: Option<RateLimitConfig>,
    /// Routes this key may call. Empty means every `api_key` route.
    #[serde(default)]
    pub routes: Vec<String>,
    /// Consumer groups, for routes' `allow_groups` and `deny_groups`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AdminConfig {
    /// Address for the admin API and dashboard. Keep it on a private
    /// network or loopback, for example `127.0.0.1:9901`.
    pub listen: String,
    /// Hex SHA-256 of the admin token. Make one with `dwarpal new-key`.
    pub token_sha256: String,
    /// Allow a plain HTTP listen address other than loopback. Without
    /// `tls` the token would cross the network in clear text: only turn
    /// this on behind a trusted private network or a TLS proxy.
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_remote: bool,
    /// Serve the admin API and dashboard over HTTPS. With it, the listen
    /// address need not be loopback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<ListenerTls>,
    /// People who may use the dashboard and admin API, each with a role on
    /// all projects or per project. The admin token above always acts as
    /// an Owner, so there is a way in when sign-in is down.
    #[serde(default, rename = "user", skip_serializing_if = "Vec::is_empty")]
    pub users: Vec<AdminUserConfig>,
    /// Sign-in through an OpenID Connect provider such as Google, Microsoft
    /// Entra ID, Okta, Keycloak or Auth0. Off when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sso: Option<SsoConfig>,
    /// A file the change history (who changed what, sign-ins, refusals) is
    /// appended to, one JSON line each, so it outlives a restart; the
    /// History tab reads its last 2,000 lines at start. Each entry is hash-chained to
    /// the one before, so an edited, deleted or reordered line is found
    /// (History tab, `GET /api/audit/verify`, `dwarpal audit verify`).
    /// Read at start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_file: Option<String>,
    /// Environment variable holding a secret of 32 bytes or more: the
    /// history's hashes become HMACs with it, so someone who can write the
    /// file can't recompute a valid chain after changing it. Keep the
    /// secret away from the machine's disk, the same on every restart.
    /// Read at start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_key_env: Option<String>,
    /// How long a dashboard sign-in lasts, in hours.
    #[serde(
        default = "default_session_hours",
        skip_serializing_if = "is_default_session_hours"
    )]
    pub session_hours: u64,
}

fn default_session_hours() -> u64 {
    8
}

fn is_default_session_hours(h: &u64) -> bool {
    *h == default_session_hours()
}

/// What a person may do in the dashboard and admin API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AdminRole {
    /// Everything, including users, sign-in and gateway-wide settings.
    /// Only on all projects.
    Owner,
    /// Everything in their projects: routes, upstreams, alerts, policies,
    /// API keys, invites and who has access.
    Admin,
    /// Policies, attack detection and blocked addresses; no routes or
    /// upstreams.
    Security,
    /// Routes, upstreams and alerts; not policies, keys or users.
    Editor,
    /// Read only, plus the history of who changed what.
    Auditor,
    /// Read only.
    Viewer,
}

impl AdminRole {
    pub fn as_str(self) -> &'static str {
        match self {
            AdminRole::Owner => "owner",
            AdminRole::Admin => "admin",
            AdminRole::Security => "security",
            AdminRole::Editor => "editor",
            AdminRole::Auditor => "auditor",
            AdminRole::Viewer => "viewer",
        }
    }
}

/// One person with access to the dashboard.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AdminUserConfig {
    /// The email address their sign-in provider vouches for. It names the
    /// user in the API and the audit history.
    pub email: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Role on every project, and on routes that belong to none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<AdminRole>,
    /// Roles on single projects, by project name. Where both are set, the
    /// user gets what either role allows.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub projects: BTreeMap<String, AdminRole>,
    /// Hex SHA-256 of a personal API token, for scripts acting as this
    /// user. Make one with `dwarpal new-key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_sha256: Option<String>,
}

/// An OpenID Connect provider for dashboard sign-in. The provider proves
/// who someone is; their role comes from `[[admin.user]]`, so a person who
/// is not listed there cannot get in.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SsoConfig {
    /// Shown on the sign-in button, such as "Google".
    #[serde(default = "default_sso_label")]
    pub label: String,
    /// The provider's issuer URL, such as `https://accounts.google.com`.
    /// Its `/.well-known/openid-configuration` is read for the endpoints.
    pub issuer: String,
    pub client_id: String,
    /// File holding the client secret.
    pub client_secret_file: String,
    /// The dashboard's callback as the browser reaches it, ending in
    /// `/auth/callback`, such as `https://admin.example.com/auth/callback`.
    /// Register the same URL with the provider.
    pub redirect_url: String,
    /// When set, only email addresses in these domains may sign in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_domains: Vec<String>,
    /// Accept an ID token that does not say the email is verified. Off:
    /// some providers let people set their own email, so without the
    /// claim anyone signed in there could claim an Owner's address. Turn
    /// on only for a provider whose emails you trust, with
    /// `allowed_domains` set.
    #[serde(default, skip_serializing_if = "is_false")]
    pub trust_unverified_email: bool,
}

fn default_sso_label() -> String {
    "single sign-on".to_string()
}

/// The developer portal: a page where API users see the routes they may
/// call, their docs, limits and usage. Access is by invite only.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PortalConfig {
    /// Address for the portal. Loopback unless `tls` is set or
    /// `allow_remote` is on, as for `[admin]`.
    pub listen: String,
    /// Allow a plain HTTP listen address other than loopback: API keys
    /// would cross the network in clear text.
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_remote: bool,
    /// The portal's own address as users reach it, such as
    /// `https://developers.example.com`, for invite links.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub public_url: String,
    /// The gateway's address as users reach it, shown in examples.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub gateway_url: String,
    /// Page title. Default "API portal".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// Serve the portal over HTTPS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<ListenerTls>,
    /// Docs for each route, by route name, as plain text.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub docs: BTreeMap<String, String>,
    /// Open invites. Each one turns into an `[[api_key]]` when used.
    #[serde(default, rename = "invite", skip_serializing_if = "Vec::is_empty")]
    pub invites: Vec<InviteConfig>,
}

/// An invite to the portal. The token itself is shown once, in the link.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InviteConfig {
    /// Name the new key gets.
    pub name: String,
    /// Hex SHA-256 of the invite token.
    pub token_sha256: String,
    /// Unix time (seconds) after which the invite no longer works.
    pub expires: u64,
    /// Routes the new key may call; empty means every `api_key` route.
    #[serde(default)]
    pub routes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit: Option<RateLimitConfig>,
}

/// Token limits and provider routing for routes that front LLM APIs.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LlmConfig {
    /// Largest request body read on an LLM route; past it the gateway
    /// answers 413. Default 1 MiB.
    #[serde(default = "default_llm_body")]
    pub max_body_bytes: usize,
    /// Most memory all LLM requests in progress may hold for their bodies
    /// together, counted as `max_body_bytes` each. Past it a request gets
    /// 503 until others finish. Default 256 MiB.
    #[serde(default = "default_llm_buffered")]
    pub max_buffered_bytes: usize,
    #[serde(default, rename = "route", skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<LlmRouteConfig>,
    /// What each model costs, for spend budgets and the cost shown in the
    /// dashboard. The first entry whose `model` matches is used.
    #[serde(default, rename = "price", skip_serializing_if = "Vec::is_empty")]
    pub prices: Vec<LlmPriceConfig>,
}

/// The price of one model, or of every model a `*` pattern matches, in US
/// dollars per million tokens.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LlmPriceConfig {
    /// A model name, with `*` matching any text (`gpt-4o*`).
    pub model: String,
    /// Prompt tokens.
    pub input: f64,
    /// Completion tokens.
    pub output: f64,
    /// Prompt tokens the provider served from its own prompt cache. Default:
    /// the `input` price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input: Option<f64>,
}

/// Spend limits in US dollars, per UTC calendar day and month. Spend is
/// counted from the token counts the provider reports and `[[llm.price]]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LlmBudgetConfig {
    /// Each key (each client IP on an open route), per day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_per_day: Option<f64>,
    /// Each key (each client IP on an open route), per month.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_per_month: Option<f64>,
    /// Everyone on the route together, per day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_per_day: Option<f64>,
    /// Everyone on the route together, per month.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_per_month: Option<f64>,
}

impl LlmBudgetConfig {
    pub fn limits(&self) -> [Option<f64>; 4] {
        [
            self.key_per_day,
            self.key_per_month,
            self.route_per_day,
            self.route_per_month,
        ]
    }
}

/// Answers kept for repeated prompts: the same body on the same route gets
/// the first answer again, without going to the provider or using budget.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LlmCacheConfig {
    /// How long an answer is kept. Default 300.
    #[serde(default = "default_cache_ttl")]
    pub ttl_secs: u64,
    /// Most answers kept for the route. Default 1000.
    #[serde(default = "default_cache_entries")]
    pub max_entries: usize,
    /// Most bytes kept for the route. Default 64 MiB.
    #[serde(default = "default_cache_bytes")]
    pub max_bytes: usize,
    /// Share answers between keys. Off: each key (or client IP) only gets
    /// answers to its own prompts back.
    #[serde(default)]
    pub shared: bool,
}

fn default_cache_ttl() -> u64 {
    300
}

fn default_cache_entries() -> usize {
    1000
}

fn default_cache_bytes() -> usize {
    64 * 1024 * 1024
}

/// Checks on what a prompt says, run before anything is redacted or sent.
/// They read the text the user sends: messages other than the `system` and
/// `developer` ones, or `prompt` / `input`, or the whole body when it isn't
/// a chat request.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LlmGuardConfig {
    /// Refuse a prompt that matches any of these regular expressions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny: Vec<String>,
    /// When set, refuse a prompt that matches none of these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    /// Refuse a prompt holding personal data of these kinds, instead of
    /// redacting it: any of `email`, `card`, `phone`, `ipv4`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub block: Vec<String>,
    /// Refuse common prompt-injection phrases ("ignore previous
    /// instructions", "reveal your system prompt", ...).
    #[serde(default)]
    pub injection: bool,
}

/// Tool rules for routes that front MCP (Model Context Protocol) servers.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct McpConfig {
    #[serde(default, rename = "route", skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<McpRouteConfig>,
}

/// What callers may do on one MCP route. JSON-RPC requests posted to it are
/// read whole (up to `llm.max_body_bytes`, 1 MiB by default) and each
/// `tools/call` is checked before it goes on.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct McpRouteConfig {
    /// The `[[route]]` this applies to.
    pub route: String,
    /// Tools anyone may call, with `*` matching any text. Empty: every tool.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_tools: Vec<String>,
    /// Tools nobody may call. Wins over `allow_tools` and `keys`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny_tools: Vec<String>,
    /// Per key: the only tools it may call (within `allow_tools`). Keys not
    /// listed follow `allow_tools` alone.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub keys: std::collections::BTreeMap<String, Vec<String>>,
    /// Tool calls each key (each client IP on an open route) may make per
    /// minute. 0: no limit.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub calls_per_minute: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn default_llm_body() -> usize {
    1024 * 1024
}

fn default_llm_buffered() -> usize {
    256 * 1024 * 1024
}

/// LLM limits for one route.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LlmRouteConfig {
    /// The `[[route]]` this applies to.
    pub route: String,
    /// Tokens each key may use per minute (each client IP on an open
    /// route), counting prompt and completion. 0 or left out: no token
    /// limit (a `budget` may still limit spend).
    #[serde(default)]
    pub tokens_per_minute: u64,
    /// Refuse a request that asks for more output tokens than this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens_per_request: Option<u64>,
    /// Where to send each model. Empty: the route's own upstream. When
    /// several providers serve a model, the first one that is set up and has
    /// a healthy target gets the request.
    #[serde(default, rename = "provider", skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<LlmProviderConfig>,
    /// Personal data taken out of request bodies before they go to the
    /// provider: any of `email`, `card`, `phone`, `ipv4`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redact: Vec<String>,
    /// Regular expressions of the route's own to redact, as `[redacted]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redact_patterns: Vec<String>,
    /// Spend limits in US dollars. Needs a `[[llm.price]]` for every model
    /// the route serves; a request for a model with no price is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<LlmBudgetConfig>,
    /// Answer repeated prompts from a cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<LlmCacheConfig>,
    /// Refuse prompts by what they say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<LlmGuardConfig>,
}

/// One LLM provider: which models go to it and how to sign in.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LlmProviderConfig {
    /// The `[[upstream]]` to send these models to.
    pub upstream: String,
    /// Model names this provider takes, with `*` matching any text
    /// (`gpt-*`). Empty: any model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    /// Environment variable holding the provider's API key. Keys are never
    /// written in the config file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key_env: String,
    /// Header the key goes in. Default `authorization`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key_header: String,
    /// Text before the key. Default `Bearer ` for `authorization`, else none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_prefix: Option<String>,
}

/// A WebAssembly plugin. See `src/plugins.rs` for what it may do.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginConfig {
    pub name: String,
    /// Path of the `.wasm` file, read when the config loads or reloads.
    pub file: String,
    /// Routes it runs on, by name. Empty: every route.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<String>,
    /// When the plugin traps or runs out of fuel or memory: `false` (the
    /// default) answers 500; `true` goes on as if it had changed nothing.
    #[serde(default, skip_serializing_if = "is_false")]
    pub fail_open: bool,
    /// Work allowed per call, in fuel units (about one per instruction).
    #[serde(default = "default_plugin_fuel")]
    pub fuel: u64,
    /// Memory allowed per call, in MiB.
    #[serde(default = "default_plugin_memory")]
    pub max_memory_mb: u32,
    /// Longest wait for one call, in milliseconds. A call that needs more
    /// than a little fuel (`plugins::INLINE_FUEL`) runs on a thread of its
    /// own, not the one serving connections, so a slow plugin holds only its
    /// own request; past this the call counts as failed.
    #[serde(default = "default_plugin_timeout")]
    pub timeout_ms: u64,
}

fn default_plugin_fuel() -> u64 {
    10_000_000
}

fn default_plugin_timeout() -> u64 {
    1_000
}

fn default_plugin_memory() -> u32 {
    16
}

/// HTTPS for the admin or metrics listener.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ListenerTls {
    /// PEM certificate chain, reloaded when it changes. Leave out with
    /// `server_certificate`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cert_file: String,
    /// PEM private key.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key_file: String,
    /// Use the certificate of `[server.tls]` (its files or its ACME
    /// certificate) instead of files of its own.
    #[serde(default, skip_serializing_if = "is_false")]
    pub server_certificate: bool,
}

/// Most dashboard users accepted, against a config that is slow to check.
pub const MAX_ADMIN_USERS: usize = 1000;

fn validate_admin_users(a: &AdminConfig, projects: &[ProjectConfig]) -> Result<(), ConfigError> {
    if a.users.len() > MAX_ADMIN_USERS {
        return err(format!("at most {MAX_ADMIN_USERS} [[admin.user]] entries"));
    }
    let mut emails = HashSet::new();
    let mut tokens = HashSet::new();
    tokens.insert(a.token_sha256.to_ascii_lowercase());
    for u in &a.users {
        if !valid_email(&u.email) {
            return err(format!("admin.user '{}' is not an email address", u.email));
        }
        if !emails.insert(u.email.to_ascii_lowercase()) {
            return err(format!("admin.user '{}' is listed twice", u.email));
        }
        if u.name.len() > 100 || u.name.chars().any(char::is_control) {
            return err(format!("admin.user '{}' has a bad name", u.email));
        }
        if u.role.is_none() && u.projects.is_empty() {
            return err(format!(
                "admin.user '{}' needs a role or at least one project role",
                u.email
            ));
        }
        for (p, role) in &u.projects {
            if !projects.iter().any(|x| &x.name == p) {
                return err(format!(
                    "admin.user '{}' has a role on project '{p}', which does not exist",
                    u.email
                ));
            }
            if *role == AdminRole::Owner {
                return err(format!(
                    "admin.user '{}': owner is a role on all projects, not on one",
                    u.email
                ));
            }
        }
        if let Some(t) = &u.token_sha256 {
            if !is_sha256_hex(t) {
                return err(format!(
                    "admin.user '{}': token_sha256 must be 64 hex characters",
                    u.email
                ));
            }
            if !tokens.insert(t.to_ascii_lowercase()) {
                return err(format!(
                    "admin.user '{}': token_sha256 is already in use",
                    u.email
                ));
            }
        }
    }
    Ok(())
}

/// An `https://` URL, or `http://` to a loopback host for local testing.
fn secure_url(url: &str) -> bool {
    match crate::http_client::Url::parse(url) {
        Ok(u) => u.tls || u.is_loopback(),
        Err(_) => false,
    }
}

fn validate_sso(s: &SsoConfig) -> Result<(), ConfigError> {
    if !secure_url(&s.issuer) {
        return err("admin.sso.issuer must be an https:// URL");
    }
    if !secure_url(&s.redirect_url) || !s.redirect_url.ends_with("/auth/callback") {
        return err("admin.sso.redirect_url must be an https:// URL ending in /auth/callback");
    }
    if s.client_id.is_empty() || s.client_id.len() > 512 {
        return err("admin.sso.client_id is missing");
    }
    if s.client_secret_file.is_empty() {
        return err("admin.sso.client_secret_file is missing");
    }
    if s.label.is_empty() || s.label.len() > 40 {
        return err("admin.sso.label must be 1 to 40 characters");
    }
    for d in &s.allowed_domains {
        if d.is_empty() || d.contains('@') || !d.contains('.') {
            return err(format!("admin.sso.allowed_domains: '{d}' is not a domain"));
        }
    }
    Ok(())
}

fn validate_listener_tls(
    section: &str,
    t: &ListenerTls,
    server_tls: bool,
) -> Result<(), ConfigError> {
    let files = !t.cert_file.is_empty() || !t.key_file.is_empty();
    if t.server_certificate {
        if files {
            return err(format!(
                "{section}.tls takes cert_file and key_file or server_certificate, not both"
            ));
        }
        if !server_tls {
            return err(format!(
                "{section}.tls.server_certificate needs a [server.tls] section"
            ));
        }
    } else if t.cert_file.is_empty() || t.key_file.is_empty() {
        return err(format!(
            "{section}.tls needs cert_file and key_file, or server_certificate = true"
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MetricsConfig {
    /// Address for `GET /metrics` in Prometheus's text format, for example
    /// `127.0.0.1:9464`. Read at start only.
    pub listen: String,
    /// Allow a listen address other than loopback. The endpoint needs no
    /// token, so anyone who can reach it can read route names and traffic.
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_remote: bool,
    /// Serve metrics over HTTPS. It adds no token, so a non-loopback
    /// address still needs `allow_remote`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<ListenerTls>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TracingConfig {
    /// OTLP/HTTP traces URL of a collector, for example
    /// `http://127.0.0.1:4318/v1/traces`. Spans are sent as JSON. A URL
    /// with no path gets `/v1/traces`. Read at start only.
    pub endpoint: String,
    /// `service.name` on every span.
    #[serde(default = "default_service_name")]
    pub service_name: String,
    /// Share of new traces to record, from 0 to 1. A request that carries
    /// a `traceparent` keeps its caller's decision instead.
    #[serde(default = "default_sample_ratio")]
    pub sample_ratio: f64,
    /// Extra headers on each request to the collector, such as an API key
    /// for a hosted tracing service.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
}

fn default_service_name() -> String {
    "dwarpal".to_string()
}

fn default_sample_ratio() -> f64 {
    1.0
}

fn validate_tracing(t: &TracingConfig) -> Result<(), ConfigError> {
    crate::otel::check_endpoint(&t.endpoint).map_err(ConfigError)?;
    if t.service_name.trim().is_empty() {
        return err("tracing.service_name must not be empty");
    }
    if !(0.0..=1.0).contains(&t.sample_ratio) {
        return err("tracing.sample_ratio must be between 0 and 1");
    }
    for (k, v) in &t.headers {
        check_header("tracing.headers", k, v)?;
    }
    Ok(())
}

fn validate_dns(d: &DnsConfig) -> Result<(), ConfigError> {
    let p = d.provider.as_str();
    let token_file = matches!(
        d.provider,
        DnsProvider::Cloudflare | DnsProvider::Digitalocean
    );
    if token_file && d.api_token_file.as_deref().is_none_or(str::is_empty) {
        return err(format!(
            "server.tls.acme.dns: provider \"{p}\" needs api_token_file"
        ));
    }
    if !token_file && d.api_token_file.is_some() {
        return err(
            "server.tls.acme.dns.api_token_file is only for providers \"cloudflare\" and \"digitalocean\"",
        );
    }
    if d.hosted_zone_id.is_some() && d.provider != DnsProvider::Route53 {
        return err("server.tls.acme.dns.hosted_zone_id is only for provider \"route53\"");
    }
    if let Some(z) = &d.hosted_zone_id
        && (z.is_empty() || z.len() > 64 || !z.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return err(
            "server.tls.acme.dns.hosted_zone_id must be letters and digits, like Z0123456789ABC",
        );
    }
    if d.provider == DnsProvider::Command {
        if d.command.first().is_none_or(|c| c.is_empty()) {
            return err("server.tls.acme.dns: provider \"command\" needs command");
        }
        if !d.api_url.is_empty() {
            return err("server.tls.acme.dns.api_url is not for provider \"command\"");
        }
    } else {
        if !d.command.is_empty() {
            return err("server.tls.acme.dns.command is only for provider \"command\"");
        }
        let url = crate::http_client::Url::parse(d.api_base())
            .map_err(|e| ConfigError(format!("server.tls.acme.dns.api_url: {e}")))?;
        if !url.tls && !url.is_loopback() {
            return err("server.tls.acme.dns.api_url must be https://, except on loopback");
        }
    }
    if d.propagation_secs > 600 {
        return err("server.tls.acme.dns.propagation_secs must be at most 600");
    }
    Ok(())
}

fn validate_acme(a: &AcmeConfig, engine: Engine) -> Result<(), ConfigError> {
    if a.domains.is_empty() {
        return err("server.tls.acme.domains needs at least one name");
    }
    for d in &a.domains {
        // A wildcard is one leading "*." on a name of at least two labels.
        let (wildcard, d) = match d.strip_prefix("*.") {
            Some(rest) => (true, rest),
            None => (false, d.as_str()),
        };
        if wildcard && a.challenge != AcmeChallenge::Dns01 {
            return err(format!(
                "server.tls.acme.domains: '*.{d}' is a wildcard, which needs challenge = \"dns-01\""
            ));
        }
        let ok = !d.is_empty()
            && d.len() <= 253
            && d.contains('.')
            && d.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            });
        if !ok {
            return err(format!("server.tls.acme.domains: '{d}' is not a DNS name"));
        }
    }
    match (a.challenge, &a.dns) {
        (AcmeChallenge::Dns01, None) => {
            return err(
                "server.tls.acme: challenge = \"dns-01\" needs a [server.tls.acme.dns] section",
            );
        }
        (AcmeChallenge::Dns01, Some(dns)) => validate_dns(dns)?,
        (_, Some(_)) => {
            return err("server.tls.acme.dns is only for challenge = \"dns-01\"");
        }
        (AcmeChallenge::TlsAlpn01, None) if engine == Engine::Pingora => {
            return err("server.tls.acme: challenge = \"tls-alpn-01\" needs the core engine");
        }
        _ => {}
    }
    for c in &a.contact {
        if !c.contains('@') || c.contains(char::is_whitespace) || c.starts_with("mailto:") {
            return err(format!(
                "server.tls.acme.contact: '{c}' is not an email address"
            ));
        }
    }
    if !a.directory.starts_with("https://") {
        return err("server.tls.acme.directory must be an https:// URL");
    }
    if a.cache_dir.is_empty() {
        return err("server.tls.acme needs cache_dir");
    }
    if !a.terms_agreed {
        return err(
            "server.tls.acme.terms_agreed must be true: read the certificate authority's terms of \
             service (for Let's Encrypt, https://letsencrypt.org/repository/) and set it if you agree",
        );
    }
    Ok(())
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// A configuration problem, with enough context to fix it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

fn err<T>(msg: impl Into<String>) -> Result<T, ConfigError> {
    Err(ConfigError(msg.into()))
}

impl Config {
    pub fn from_toml(text: &str) -> Result<Config, ConfigError> {
        let mut cfg: Config =
            toml::from_str(text).map_err(|e| ConfigError(format!("invalid config: {e}")))?;
        cfg.move_old_attack_settings();
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn from_file(path: &Path) -> Result<Config, ConfigError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| ConfigError(format!("cannot read {}: {e}", path.display())))?;
        Config::from_toml(&text)
    }

    /// TOML text for this config. Comments in the original file are not kept.
    /// Routes and upstreams made from Kubernetes are left out: they are
    /// made again from the cluster.
    pub fn to_toml(&self) -> Result<String, ConfigError> {
        let out = |c: &Config| {
            toml::to_string_pretty(c).map_err(|e| ConfigError(format!("cannot write config: {e}")))
        };
        if !self.has_kubernetes_parts() {
            return out(self);
        }
        let mut c = self.clone();
        c.routes.retain(|r| r.kubernetes.is_none());
        c.upstreams.retain(|u| u.kubernetes.is_none());
        out(&c)
    }

    /// Whether any route or upstream was made from Kubernetes objects.
    pub fn has_kubernetes_parts(&self) -> bool {
        self.routes.iter().any(|r| r.kubernetes.is_some())
            || self.upstreams.iter().any(|u| u.kubernetes.is_some())
    }

    /// The settings that read a secret from a file, with their values, so
    /// `secret:NAME` in any of them can be checked.
    fn secret_file_settings(&self) -> Vec<(String, &str)> {
        let mut v = Vec::new();
        for u in &self.upstreams {
            if let Some(f) = &u.sign_secret_file {
                v.push((
                    format!("upstream '{}' sign_secret_file", u.name),
                    f.as_str(),
                ));
            }
        }
        for j in &self.jwt_issuers {
            if let Some(f) = &j.hmac_secret_file {
                v.push((
                    format!("jwt_issuer '{}' hmac_secret_file", j.name),
                    f.as_str(),
                ));
            }
        }
        for e in &self.ext_auth {
            for (h, f) in &e.header_files {
                v.push((
                    format!("ext_auth '{}' header_files.{h}", e.name),
                    f.as_str(),
                ));
            }
        }
        for o in &self.oauth_introspection {
            v.push((
                format!("oauth_introspection '{}' client_secret_file", o.name),
                o.client_secret_file.as_str(),
            ));
        }
        for c in &self.hmac_credentials {
            v.push((
                format!("hmac_credential '{}' secret_file", c.name),
                c.secret_file.as_str(),
            ));
        }
        for r in &self.routes {
            if let Some(h) = r.terminate.as_ref().and_then(|t| t.allow_header.as_ref()) {
                v.push((
                    format!("route '{}' terminate.allow_header.value_file", r.name),
                    h.value_file.as_str(),
                ));
            }
        }
        if let Some(h) = self
            .maintenance
            .as_ref()
            .and_then(|m| m.allow_header.as_ref())
        {
            v.push((
                "maintenance.allow_header.value_file".into(),
                h.value_file.as_str(),
            ));
        }
        if let Some(s) = self.admin.as_ref().and_then(|a| a.sso.as_ref()) {
            v.push((
                "admin.sso.client_secret_file".into(),
                s.client_secret_file.as_str(),
            ));
        }
        if let Some(f) = self
            .server
            .tls
            .as_ref()
            .and_then(|t| t.acme.as_ref())
            .and_then(|a| a.dns.as_ref())
            .and_then(|d| d.api_token_file.as_deref())
        {
            v.push(("server.tls.acme.dns.api_token_file".into(), f));
        }
        for s in &self.log_sinks {
            for (h, f) in &s.header_files {
                v.push((
                    format!("log_sink '{}' header_files.{h}", s.name),
                    f.as_str(),
                ));
            }
        }
        v
    }

    pub fn upstream(&self, name: &str) -> Option<&UpstreamConfig> {
        self.upstreams.iter().find(|u| u.name == name)
    }

    /// Check everything that would otherwise fail at request time.
    pub fn validate(&self) -> Result<(), ConfigError> {
        crate::openapi::check_config(&self.openapi, &self.routes).map_err(ConfigError)?;
        crate::grpc_json::check_config(&self.routes, &self.upstreams).map_err(ConfigError)?;
        if let Some(s) = &self.secrets {
            crate::secrets::validate(s).map_err(ConfigError)?;
        }
        crate::secrets::validate_file_refs(self.secrets.as_ref(), self.secret_file_settings())
            .map_err(ConfigError)?;
        if let Some(k) = &self.kubernetes {
            if !(1..=300).contains(&k.sync_secs) {
                return err("kubernetes.sync_secs must be 1 to 300");
            }
            if !k.api_url.is_empty() {
                crate::http_client::Url::parse(&k.api_url)
                    .map_err(|e| ConfigError(format!("kubernetes.api_url: {e}")))?;
            }
            if k.gateway_class.len() > 253
                || !k.gateway_class.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.')
                })
            {
                return err("kubernetes.gateway_class is not a GatewayClass name");
            }
        }
        if self.server.listen.parse::<SocketAddr>().is_err() {
            return err(format!(
                "server.listen '{}' is not ip:port",
                self.server.listen
            ));
        }
        if let Some(a) = &self.admin {
            match a.listen.parse::<SocketAddr>() {
                Err(_) => return err(format!("admin.listen '{}' is not ip:port", a.listen)),
                Ok(addr) if Some(addr) == self.server.listen.parse::<SocketAddr>().ok() => {
                    return err("admin.listen must differ from server.listen");
                }
                Ok(addr) if !addr.ip().is_loopback() && !a.allow_remote && a.tls.is_none() => {
                    return err(format!(
                        "admin.listen '{}' is not a loopback address; without [admin.tls] \
                         the token would cross the network in clear text, so add an \
                         [admin.tls] section, keep it on 127.0.0.1 or ::1, or set \
                         admin.allow_remote = true to accept the risk",
                        a.listen
                    ));
                }
                Ok(_) => {}
            }
            if let Some(t) = &a.tls {
                validate_listener_tls("admin", t, self.server.tls.is_some())?;
            }
            if !is_sha256_hex(&a.token_sha256) {
                return err("admin.token_sha256 must be 64 hex characters");
            }
            validate_admin_users(a, &self.projects)?;
            if let Some(sso) = &a.sso {
                validate_sso(sso)?;
            }
            if a.session_hours == 0 || a.session_hours > 24 * 30 {
                return err("admin.session_hours must be from 1 to 720");
            }
            if let Some(v) = &a.audit_key_env
                && (v.is_empty() || !v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
            {
                return err("admin.audit_key_env must be an environment variable name");
            }
        }
        if let Some(t) = &self.tracing {
            validate_tracing(t)?;
        }
        validate_log_sinks(self)?;
        if let Some(c) = &self.cache
            && let Err(m) = crate::cache::check_global(c)
        {
            return err(m);
        }
        if let Some(c) = &self.cluster {
            validate_cluster(c)?;
        }
        if let Some(m) = &self.metrics {
            let taken = |addr: SocketAddr| {
                [
                    Some(self.server.listen.as_str()),
                    self.admin.as_ref().map(|a| a.listen.as_str()),
                ]
                .into_iter()
                .chain([self.server.tls.as_ref().map(|t| t.listen.as_str())])
                .flatten()
                .any(|l| l.parse::<SocketAddr>().ok() == Some(addr))
            };
            match m.listen.parse::<SocketAddr>() {
                Err(_) => return err(format!("metrics.listen '{}' is not ip:port", m.listen)),
                Ok(addr) if taken(addr) => {
                    return err("metrics.listen must differ from the other listen addresses");
                }
                Ok(addr) if !addr.ip().is_loopback() && !m.allow_remote => {
                    return err(format!(
                        "metrics.listen '{}' is not a loopback address; the metrics endpoint \
                         needs no token, so keep it on 127.0.0.1 or ::1, or set \
                         metrics.allow_remote = true for a private network",
                        m.listen
                    ));
                }
                Ok(_) => {}
            }
            if let Some(t) = &m.tls {
                validate_listener_tls("metrics", t, self.server.tls.is_some())?;
            }
        }
        if let Some(t) = &self.server.tls {
            match t.listen.parse::<SocketAddr>() {
                Err(_) => return err(format!("server.tls.listen '{}' is not ip:port", t.listen)),
                Ok(addr)
                    if Some(addr) == self.server.listen.parse::<SocketAddr>().ok()
                        || self
                            .admin
                            .as_ref()
                            .is_some_and(|a| a.listen.parse::<SocketAddr>().ok() == Some(addr)) =>
                {
                    return err(
                        "server.tls.listen must differ from server.listen and admin.listen",
                    );
                }
                Ok(_) => {}
            }
            match &t.acme {
                None if t.cert_file.is_empty() || t.key_file.is_empty() => {
                    return err("server.tls needs cert_file and key_file, or an acme section");
                }
                None => {}
                Some(_) if !t.cert_file.is_empty() || !t.key_file.is_empty() => {
                    return err("server.tls takes cert_file and key_file or acme, not both");
                }
                Some(a) => validate_acme(a, self.server.engine)?,
            }
            if t.http3 && self.server.engine == Engine::Pingora {
                return err("server.tls.http3 needs the core engine");
            }
            if t.key_exchange.is_empty() {
                return err("server.tls.key_exchange needs at least one of x25519, p256, p384");
            }
        }
        if self.server.grace_period_secs > MAX_SHUTDOWN_SECS
            || self.server.shutdown_timeout_secs > MAX_SHUTDOWN_SECS
        {
            return err(format!(
                "server.grace_period_secs and server.shutdown_timeout_secs must be at most {MAX_SHUTDOWN_SECS}"
            ));
        }
        if !self.server.health_path.starts_with('/') {
            return err("server.health_path must start with '/'");
        }
        for h in [&self.server.api_key_header, &self.server.consumer_header] {
            if h.is_empty() || !h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                return err(format!("header name '{h}' is not valid"));
            }
        }

        let mut names = HashSet::new();
        for u in &self.upstreams {
            if !valid_name(&u.name) {
                return err(format!(
                    "upstream name '{}' may use only letters, digits, - _ .",
                    u.name
                ));
            }
            if !names.insert(u.name.as_str()) {
                return err(format!("upstream '{}' is defined twice", u.name));
            }
            if u.targets.is_empty() && u.discovery.is_none() {
                return err(format!("upstream '{}' has no targets", u.name));
            }
            if u.name.starts_with(KUBERNETES_PREFIX) != u.kubernetes.is_some() {
                return err(format!(
                    "upstream '{}': names starting with '{KUBERNETES_PREFIX}' are kept for upstreams made from Kubernetes",
                    u.name
                ));
            }
            if let Some(d) = &u.discovery {
                validate_discovery(&u.name, d)?;
            }
            if u.dns_refresh_secs > 86_400 {
                return err(format!(
                    "upstream '{}': dns_refresh_secs must be at most 86400 (a day)",
                    u.name
                ));
            }
            for t in &u.targets {
                if !valid_target(t) {
                    return err(format!(
                        "upstream '{}' target '{t}' is not host:port",
                        u.name
                    ));
                }
            }
            if !u.weights.is_empty() && u.weights.len() != u.targets.len() {
                return err(format!(
                    "upstream '{}' has {} weights for {} targets; give one per target or none",
                    u.name,
                    u.weights.len(),
                    u.targets.len()
                ));
            }
            if u.weights.iter().any(|w| !(1..=MAX_WEIGHT).contains(w)) {
                return err(format!(
                    "upstream '{}' weights must be 1 to {MAX_WEIGHT}",
                    u.name
                ));
            }
            if let Some(cb) = &u.circuit_breaker {
                if !(1..=1000).contains(&cb.failures) {
                    return err(format!(
                        "upstream '{}' circuit_breaker.failures must be 1 to 1000",
                        u.name
                    ));
                }
                if !(1..=3600).contains(&cb.open_secs) {
                    return err(format!(
                        "upstream '{}' circuit_breaker.open_secs must be 1 to 3600",
                        u.name
                    ));
                }
                if cb.failure_statuses.len() > 100
                    || cb.failure_statuses.iter().any(|s| !(100..=599).contains(s))
                {
                    return err(format!(
                        "upstream '{}' circuit_breaker.failure_statuses must be HTTP statuses, 100 to 599",
                        u.name
                    ));
                }
                if !(1..=100).contains(&cb.max_open_percent) {
                    return err(format!(
                        "upstream '{}' circuit_breaker.max_open_percent must be 1 to 100",
                        u.name
                    ));
                }
            }
            if !u.hash_on.is_empty() && u.balance != Balance::Hash {
                return err(format!(
                    "upstream '{}' hash_on is only for balance = \"hash\"",
                    u.name
                ));
            }
            if let Err(e) = crate::balance::HashOn::parse(&u.hash_on) {
                return err(format!("upstream '{}' {e}", u.name));
            }
            if u.tls && u.sni.is_empty() {
                return err(format!("upstream '{}' uses tls, so it needs sni", u.name));
            }
            if u.sign_secret_file.as_deref().is_some_and(str::is_empty) {
                return err(format!("upstream '{}' sign_secret_file is empty", u.name));
            }
            if u.sign_body && u.sign_secret_file.is_none() {
                return err(format!(
                    "upstream '{}' sign_body needs sign_secret_file",
                    u.name
                ));
            }
            if u.sign_body_max_bytes == 0 || u.sign_body_max_bytes > 64 * 1024 * 1024 {
                return err(format!(
                    "upstream '{}' sign_body_max_bytes must be between 1 and 67108864 (64 MiB)",
                    u.name
                ));
            }
            if u.connect_timeout_ms == 0 || u.connect_timeout_ms > MAX_CONNECT_MS {
                return err(format!(
                    "upstream '{}' connect_timeout_ms must be 1 to {MAX_CONNECT_MS}",
                    u.name
                ));
            }
            if u.read_timeout_secs == 0 || u.read_timeout_secs > MAX_READ_SECS {
                return err(format!(
                    "upstream '{}' read_timeout_secs must be 1 to {MAX_READ_SECS}",
                    u.name
                ));
            }
            if let Some(svc) = &u.health_check_grpc_service {
                if !u.http2 {
                    return err(format!(
                        "upstream '{}' health_check_grpc_service needs http2 = true",
                        u.name
                    ));
                }
                if u.health_check_path.is_some() {
                    return err(format!(
                        "upstream '{}' takes health_check_path or health_check_grpc_service, not both",
                        u.name
                    ));
                }
                if svc.len() > 256 || svc.bytes().any(|b| b <= b' ' || b == 0x7f) {
                    return err(format!(
                        "upstream '{}' health_check_grpc_service must be a service name of at most 256 characters, with no spaces",
                        u.name
                    ));
                }
            }
            if let Some(p) = &u.health_check_path
                && (!p.starts_with('/') || p.bytes().any(|b| b <= b' ' || b == 0x7f))
            {
                return err(format!(
                    "upstream '{}' health_check_path must start with '/' and have no spaces",
                    u.name
                ));
            }
            if u.health_check_host
                .as_deref()
                .is_some_and(|h| h.is_empty() || http::HeaderValue::from_str(h).is_err())
            {
                return err(format!(
                    "upstream '{}' health_check_host is not a valid host",
                    u.name
                ));
            }
            if u.health_check_timeout_ms == 0 || u.health_check_timeout_ms > MAX_CONNECT_MS {
                return err(format!(
                    "upstream '{}' health_check_timeout_ms must be 1 to {MAX_CONNECT_MS}",
                    u.name
                ));
            }
            for (n, what) in [
                (u.health_check_failures, "health_check_failures"),
                (u.health_check_successes, "health_check_successes"),
            ] {
                if n == 0 || n > MAX_CHECK_COUNT {
                    return err(format!(
                        "upstream '{}' {what} must be 1 to {MAX_CHECK_COUNT}",
                        u.name
                    ));
                }
            }
            if u.retries > MAX_RETRIES {
                return err(format!(
                    "upstream '{}' retries must be at most {MAX_RETRIES}",
                    u.name
                ));
            }
        }

        if self.server.trusted_proxies.len() > MAX_IP_BLOCKS {
            return err(format!(
                "server.trusted_proxies lists more than {MAX_IP_BLOCKS} addresses"
            ));
        }
        for p in &self.server.trusted_proxies {
            if let Err(e) = crate::iplist::Block::parse(p) {
                return err(format!("server.trusted_proxies: {e}"));
            }
        }

        if let Some(st) = &self.rate_limit_store {
            if !valid_target(&st.redis) {
                return err("rate_limit_store.redis must be host:port");
            }
            if !(20..=5_000).contains(&st.sync_ms) {
                return err("rate_limit_store.sync_ms must be 20 to 5000");
            }
            if st.key_prefix.is_empty()
                || st.key_prefix.len() > 64
                || st.key_prefix.bytes().any(|b| b <= b' ' || b == 0x7f)
            {
                return err("rate_limit_store.key_prefix must be 1 to 64 visible characters");
            }
            if !st.password_env.is_empty()
                && !st
                    .password_env
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return err("rate_limit_store.password_env must be an environment variable name");
            }
        }

        if let Some(a) = &self.alerts {
            validate_alerts(a, self)?;
        }
        if let Some(s) = &self.slo {
            validate_slo(s, self)?;
        }

        let mut project_names = HashSet::new();
        for p in &self.projects {
            if !valid_name(&p.name) {
                return err(format!(
                    "project name '{}' may use only letters, digits, - _ . (at most 64)",
                    p.name
                ));
            }
            if !project_names.insert(p.name.as_str()) {
                return err(format!("project '{}' is defined twice", p.name));
            }
            if p.description.chars().count() > MAX_PROJECT_DESCRIPTION {
                return err(format!(
                    "project '{}' description is longer than {MAX_PROJECT_DESCRIPTION} characters",
                    p.name
                ));
            }
        }

        let mut route_names = HashSet::new();
        let mut needs_keys = false;
        for r in &self.routes {
            if !valid_name(&r.name) {
                return err(format!(
                    "route name '{}' may use only letters, digits, - _ .",
                    r.name
                ));
            }
            if r.name.starts_with(KUBERNETES_PREFIX) != r.kubernetes.is_some() {
                return err(format!(
                    "route '{}': names starting with '{KUBERNETES_PREFIX}' are kept for routes made from Kubernetes",
                    r.name
                ));
            }
            if r.kubernetes.is_none() {
                // The file must stand on its own once these are left out.
                let uses = std::iter::once(r.upstream.as_str())
                    .chain(r.canary.as_ref().map(|c| c.upstream.as_str()))
                    .chain(r.mirror.as_ref().map(|m| m.upstream.as_str()));
                for name in uses {
                    if self.upstream(name).is_some_and(|u| u.kubernetes.is_some()) {
                        return err(format!(
                            "route '{}' uses upstream '{name}', which was made from Kubernetes; use an upstream with kind = \"kubernetes\" discovery instead",
                            r.name
                        ));
                    }
                }
            }
            if r.allow_ips.len() + r.deny_ips.len() > MAX_IP_BLOCKS {
                return err(format!(
                    "route '{}' lists more than {MAX_IP_BLOCKS} addresses",
                    r.name
                ));
            }
            if let Err(e) = crate::iplist::IpRules::new(&r.allow_ips, &r.deny_ips) {
                return err(format!("route '{}': {e}", r.name));
            }
            if !route_names.insert(r.name.as_str()) {
                return err(format!("route '{}' is defined twice", r.name));
            }
            if !r.project.is_empty() && !project_names.contains(r.project.as_str()) {
                return err(format!(
                    "route '{}' belongs to project '{}', which is not defined",
                    r.name, r.project
                ));
            }
            if !r.path_prefix.starts_with('/') {
                return err(format!(
                    "route '{}' path_prefix must start with '/'",
                    r.name
                ));
            }
            if let Some(problem) = crate::router::path_problem(&r.path_prefix) {
                return err(format!(
                    "route '{}' path_prefix can never match: {problem}",
                    r.name
                ));
            }
            // Prefixes match whatever the case, so /Api and /api would both
            // claim the same requests and which one wins would be unclear.
            if let Some(other) = self.routes.iter().find(|o| {
                o.path_prefix != r.path_prefix && o.path_prefix.eq_ignore_ascii_case(&r.path_prefix)
            }) {
                return err(format!(
                    "routes '{}' and '{}' have prefixes that differ only by case \
                     ('{}' and '{}'); prefixes match whatever the case, so use one spelling",
                    other.name, r.name, other.path_prefix, r.path_prefix
                ));
            }
            if r.path_prefix
                .get(..self.server.health_path.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(&self.server.health_path))
            {
                return err(format!("route '{}' overlaps server.health_path", r.name));
            }
            if self.upstream(&r.upstream).is_none() {
                return err(format!(
                    "route '{}' uses unknown upstream '{}'",
                    r.name, r.upstream
                ));
            }
            let llm_route = self
                .llm
                .as_ref()
                .is_some_and(|l| l.routes.iter().any(|lr| lr.route == r.name));
            // The Pingora engine transcodes a grpc_json request before the
            // LLM and MCP rules read its body, so it would skip them.
            if r.grpc_json.is_some()
                && (llm_route
                    || self
                        .mcp
                        .as_ref()
                        .is_some_and(|m| m.routes.iter().any(|mr| mr.route == r.name)))
            {
                return err(format!(
                    "route '{}' is an LLM or MCP route; it can't have grpc_json",
                    r.name
                ));
            }
            if let Some(c) = &r.canary {
                if self.upstream(&c.upstream).is_none() {
                    return err(format!(
                        "route '{}' canary uses unknown upstream '{}'",
                        r.name, c.upstream
                    ));
                }
                if c.upstream == r.upstream {
                    return err(format!(
                        "route '{}' canary upstream is the route's own upstream",
                        r.name
                    ));
                }
                if c.percent > 100 {
                    return err(format!(
                        "route '{}' canary percent must be 0 to 100",
                        r.name
                    ));
                }
                if !c.header.is_empty()
                    && http::HeaderName::from_bytes(c.header.as_bytes()).is_err()
                {
                    return err(format!(
                        "route '{}' canary header '{}' is not a header name",
                        r.name, c.header
                    ));
                }
                if crate::balance::HashOn::parse(&c.sticky_on).is_err() {
                    return err(format!(
                        "route '{}' canary sticky_on '{}' must be client_ip, path, consumer, \
                         header:<name> or cookie:<name>",
                        r.name, c.sticky_on
                    ));
                }
                if llm_route {
                    return err(format!(
                        "route '{}' is an LLM route, which picks upstreams by model; it can't have a canary",
                        r.name
                    ));
                }
            }
            if let Some(i) = &r.idempotency {
                if http::HeaderName::from_bytes(i.header.as_bytes()).is_err() {
                    return err(format!(
                        "route '{}' idempotency header '{}' is not a header name",
                        r.name, i.header
                    ));
                }
                if i.methods.is_empty()
                    || i.methods
                        .iter()
                        .any(|m| m.is_empty() || !m.bytes().all(|b| b.is_ascii_uppercase()))
                {
                    return err(format!(
                        "route '{}' idempotency methods must be upper-case method names, like POST",
                        r.name
                    ));
                }
                if !(1..=7 * 86_400).contains(&i.ttl_secs) {
                    return err(format!(
                        "route '{}' idempotency ttl_secs must be 1 to 604800 (7 days)",
                        r.name
                    ));
                }
                if !(1..=16 * 1024 * 1024).contains(&i.max_body_bytes) {
                    return err(format!(
                        "route '{}' idempotency max_body_bytes must be 1 to 16777216 (16 MiB)",
                        r.name
                    ));
                }
                if !(1..=crate::idempotency::MAX_KEYS).contains(&i.max_keys_per_caller) {
                    return err(format!(
                        "route '{}' idempotency max_keys_per_caller must be 1 to {}",
                        r.name,
                        crate::idempotency::MAX_KEYS
                    ));
                }
                if llm_route {
                    return err(format!(
                        "route '{}' is an LLM route; idempotency keys are not supported there",
                        r.name
                    ));
                }
                // The Pingora engine answers a request with a key before the
                // MCP tool rules read its body, so a key would skip them.
                if self
                    .mcp
                    .as_ref()
                    .is_some_and(|m| m.routes.iter().any(|mr| mr.route == r.name))
                {
                    return err(format!(
                        "route '{}' is an MCP route; idempotency keys are not supported there",
                        r.name
                    ));
                }
            }
            if let Some(c) = &r.cache {
                if let Err(m) = crate::cache::check(c) {
                    return err(format!("route '{}' {m}", r.name));
                }
                if llm_route {
                    return err(format!(
                        "route '{}' is an LLM route, which has its own prompt cache; it can't have cache",
                        r.name
                    ));
                }
                if r.redirect.is_some() {
                    return err(format!(
                        "route '{}' answers every request with a redirect; it can't have cache",
                        r.name
                    ));
                }
            }
            if let Some(m) = &r.mirror {
                if self.upstream(&m.upstream).is_none() {
                    return err(format!(
                        "route '{}' mirror uses unknown upstream '{}'",
                        r.name, m.upstream
                    ));
                }
                if m.upstream == r.upstream
                    || r.canary.as_ref().is_some_and(|c| c.upstream == m.upstream)
                {
                    return err(format!(
                        "route '{}' mirror upstream must not take the route's real traffic",
                        r.name
                    ));
                }
                if !(1..=100).contains(&m.percent) {
                    return err(format!(
                        "route '{}' mirror percent must be 1 to 100",
                        r.name
                    ));
                }
                if llm_route {
                    return err(format!(
                        "route '{}' is an LLM route; its requests are not mirrored",
                        r.name
                    ));
                }
            }
            if let Some(h) = &r.host
                && (h.is_empty() || h.contains('/') || (h.contains('*') && !h.starts_with("*.")))
            {
                return err(format!("route '{}' host '{h}' is not valid", r.name));
            }
            for m in &r.methods {
                if m.is_empty() || !m.bytes().all(|b| b.is_ascii_uppercase()) {
                    return err(format!(
                        "route '{}' method '{m}' must be upper case",
                        r.name
                    ));
                }
            }
            if let Some(rl) = &r.rate_limit {
                check_limit(rl, &format!("route '{}'", r.name))?;
            }
            if let Err(e) =
                crate::shaping::check(r, &self.server.api_key_header, &self.server.consumer_header)
            {
                return err(format!("route '{}': {e}", r.name));
            }
            if let Err(e) = crate::transform::check(r) {
                return err(format!("route '{}': {e}", r.name));
            }
            if r.request_transform.is_some() || r.response_transform.is_some() {
                // LLM and MCP routes read and check bodies by their own rules.
                if llm_route
                    || self
                        .mcp
                        .as_ref()
                        .is_some_and(|m| m.routes.iter().any(|mr| mr.route == r.name))
                {
                    return err(format!(
                        "route '{}' is an LLM or MCP route; it can't have request_transform or \
                         response_transform",
                        r.name
                    ));
                }
            }
            // Pingora hands an HTTP/2 upstream's body on without an end
            // mark when trailers follow, so an answer held whole there
            // could be lost.
            if r.response_transform.is_some()
                && self.server.engine == Engine::Pingora
                && [
                    Some(r.upstream.as_str()),
                    r.canary.as_ref().map(|c| c.upstream.as_str()),
                ]
                .into_iter()
                .flatten()
                .any(|u| self.upstream(u).is_some_and(|u| u.http2))
            {
                return err(format!(
                    "route '{}': response_transform needs an HTTP/1.1 upstream on the Pingora \
                     engine (this one has http2 = true); use engine = \"core\"",
                    r.name
                ));
            }
            if let Some(rl) = &r.ip_rate_limit {
                check_limit(rl, &format!("route '{}' ip_rate_limit", r.name))?;
            }
            if let Some(rl) = &r.total_rate_limit {
                check_limit(rl, &format!("route '{}' total_rate_limit", r.name))?;
            }
            needs_keys |= r.auth == AuthMode::ApiKey;
            if r.auth == AuthMode::Jwt && self.jwt_issuers.is_empty() {
                return err(format!(
                    "route '{}' uses auth = \"jwt\" but no [[jwt_issuer]] is defined",
                    r.name
                ));
            }
            if !r.jwt_issuers.is_empty() && r.auth != AuthMode::Jwt {
                return err(format!(
                    "route '{}' lists jwt_issuers but does not use auth = \"jwt\"",
                    r.name
                ));
            }
            for i in &r.jwt_issuers {
                if !self.jwt_issuers.iter().any(|j| &j.name == i) {
                    return err(format!("route '{}' names unknown jwt_issuer '{i}'", r.name));
                }
            }
            validate_route_basic_and_groups(r, self.basic_auth_users.is_empty())?;
            self.validate_route_hmac_terminate_bots(r, llm_route)?;
            if r.auth == AuthMode::Ext && r.ext_auth.is_empty() {
                return err(format!(
                    "route '{}' uses auth = \"ext\" but names no ext_auth service",
                    r.name
                ));
            }
            if !r.ext_auth.is_empty() && r.auth != AuthMode::Ext {
                return err(format!(
                    "route '{}' names ext_auth but does not use auth = \"ext\"",
                    r.name
                ));
            }
            if !r.ext_auth.is_empty() && !self.ext_auth.iter().any(|e| e.name == r.ext_auth) {
                return err(format!(
                    "route '{}' names unknown ext_auth '{}'",
                    r.name, r.ext_auth
                ));
            }
            check_route_oauth(r, &self.oauth_introspection)?;
        }
        let mut cert_names = HashSet::new();
        let mut prints = HashSet::new();
        for c in &self.client_certs {
            if !valid_name(&c.name) {
                return err(format!(
                    "client_cert name '{}' may use only letters, digits, - _ .",
                    c.name
                ));
            }
            if !cert_names.insert(c.name.as_str()) {
                return err(format!("client_cert '{}' is defined twice", c.name));
            }
            let h = c.cert_sha256.to_ascii_lowercase().replace(':', "");
            if !is_sha256_hex(&h) {
                return err(format!(
                    "client_cert '{}' cert_sha256 must be 64 hex characters",
                    c.name
                ));
            }
            if !prints.insert(h) {
                return err(format!(
                    "client_cert '{}' reuses another's certificate",
                    c.name
                ));
            }
            if let Some(rl) = &c.rate_limit {
                check_limit(rl, &format!("client_cert '{}'", c.name))?;
            }
            for r in &c.routes {
                if !route_names.contains(r.as_str()) {
                    return err(format!(
                        "client_cert '{}' names unknown route '{r}'",
                        c.name
                    ));
                }
            }
        }
        if self.routes.iter().any(|r| r.auth == AuthMode::Mtls) {
            if self
                .server
                .tls
                .as_ref()
                .is_none_or(|t| t.client_auth.is_none())
            {
                return err("a route uses auth = \"mtls\" but [server.tls.client_auth] is not set");
            }
            if self.client_certs.is_empty() {
                return err("a route uses auth = \"mtls\" but no [[client_cert]] is defined");
            }
        }
        if let Some(ca) = self
            .server
            .tls
            .as_ref()
            .and_then(|t| t.client_auth.as_ref())
            && ca.ca_file.is_empty()
        {
            return err("server.tls.client_auth needs ca_file");
        }
        let mut oauth_names = HashSet::new();
        for o in &self.oauth_introspection {
            if !oauth_names.insert(o.name.as_str()) {
                return err(format!("oauth_introspection '{}' is defined twice", o.name));
            }
            crate::introspect::check_config(o, &self.server).map_err(ConfigError)?;
        }
        let mut ext_names = HashSet::new();
        for e in &self.ext_auth {
            if !ext_names.insert(e.name.as_str()) {
                return err(format!("ext_auth '{}' is defined twice", e.name));
            }
            crate::extauth::check_config(e, &self.server).map_err(ConfigError)?;
        }
        let mut issuer_names = HashSet::new();
        for j in &self.jwt_issuers {
            if !valid_name(&j.name) {
                return err(format!(
                    "jwt_issuer name '{}' may use only letters, digits, - _ .",
                    j.name
                ));
            }
            if !issuer_names.insert(j.name.as_str()) {
                return err(format!("jwt_issuer '{}' is defined twice", j.name));
            }
            if j.issuer.is_empty() {
                return err(format!("jwt_issuer '{}' needs issuer", j.name));
            }
            let sources = [&j.jwks_url, &j.jwks_file, &j.hmac_secret_file]
                .iter()
                .filter(|s| s.is_some())
                .count();
            if sources != 1 {
                return err(format!(
                    "jwt_issuer '{}' needs exactly one of jwks_url, jwks_file or hmac_secret_file",
                    j.name
                ));
            }
            if let Some(url) = &j.jwks_url {
                let u = crate::http_client::Url::parse(url)
                    .map_err(|e| ConfigError(format!("jwt_issuer '{}' jwks_url: {e}", j.name)))?;
                if !u.tls && !u.is_loopback() {
                    return err(format!(
                        "jwt_issuer '{}' jwks_url must be https://, except on loopback",
                        j.name
                    ));
                }
            }
            if j.leeway_secs > 600 {
                return err(format!(
                    "jwt_issuer '{}' leeway_secs must be at most 600",
                    j.name
                ));
            }
            if let Some(rl) = &j.rate_limit {
                check_limit(rl, &format!("jwt_issuer '{}'", j.name))?;
            }
            for r in &j.routes {
                if !route_names.contains(r.as_str()) {
                    return err(format!("jwt_issuer '{}' names unknown route '{r}'", j.name));
                }
            }
        }

        let mut basic_names = HashSet::new();
        for u in &self.basic_auth_users {
            if !valid_name(&u.name) {
                return err(format!(
                    "basic_auth_user name '{}' may use only letters, digits, - _ .",
                    u.name
                ));
            }
            if !basic_names.insert(u.name.as_str()) {
                return err(format!("basic_auth_user '{}' is defined twice", u.name));
            }
            if let Err(e) = crate::auth::PasswordHash::parse(&u.password_hash) {
                return err(format!("basic_auth_user '{}' password_hash {e}", u.name));
            }
            if let Some(rl) = &u.rate_limit {
                check_limit(rl, &format!("basic_auth_user '{}'", u.name))?;
            }
            for r in &u.routes {
                if !route_names.contains(r.as_str()) {
                    return err(format!(
                        "basic_auth_user '{}' names unknown route '{r}'",
                        u.name
                    ));
                }
            }
            check_groups(&u.groups, &format!("basic_auth_user '{}'", u.name))?;
        }
        crate::hmacauth::check_config(
            &self.hmac_credentials,
            self.hmac_auth.as_ref(),
            &route_names,
        )
        .map_err(ConfigError)?;
        for c in &self.hmac_credentials {
            if let Some(rl) = &c.rate_limit {
                check_limit(rl, &format!("hmac_credential '{}'", c.name))?;
            }
            check_groups(&c.groups, &format!("hmac_credential '{}'", c.name))?;
        }
        // A bypass header may not be the server's API key or consumer
        // header: it is kept from the upstream.
        let gateway_header = |h: Option<&crate::terminate::AllowHeader>, what: &str| {
            let server = &self.server;
            match h {
                Some(h)
                    if [&server.api_key_header, &server.consumer_header]
                        .iter()
                        .any(|n| crate::fastcore::eq_hdr(h.name.as_bytes(), n)) =>
                {
                    err(format!(
                        "{what} allow_header may not be {}: the gateway relies on it",
                        h.name.to_ascii_lowercase()
                    ))
                }
                _ => Ok(()),
            }
        };
        for r in &self.routes {
            gateway_header(
                r.terminate.as_ref().and_then(|t| t.allow_header.as_ref()),
                &format!("route '{}' terminate", r.name),
            )?;
        }
        if let Some(m) = &self.maintenance {
            crate::terminate::check_config(&m.rules(), "maintenance").map_err(ConfigError)?;
            gateway_header(m.allow_header.as_ref(), "maintenance")?;
            for r in &m.routes {
                if !route_names.contains(r.as_str()) {
                    return err(format!("maintenance names unknown route '{r}'"));
                }
            }
        }
        // Nor may an ext_auth service be sent one, nor a route's request
        // shaping copy one to another name (or write one): its value would
        // leave the gateway.
        let bypass = crate::terminate::bypass_headers(&self.routes, self.maintenance.as_ref());
        let is_bypass = |n: &str| {
            bypass
                .iter()
                .any(|b| crate::fastcore::eq_hdr(n.as_bytes(), b))
        };
        for e in &self.ext_auth {
            if let Some(h) = e.forward_headers.iter().find(|f| is_bypass(f)) {
                return err(format!(
                    "ext_auth '{}' forward_headers lists '{h}', a maintenance bypass header, \
                     which never leaves the gateway",
                    e.name
                ));
            }
        }
        for r in &self.routes {
            let Some(h) = &r.request_headers else {
                continue;
            };
            if let Some(n) = h
                .set
                .keys()
                .chain(h.rename.keys())
                .chain(h.rename.values())
                .find(|n| is_bypass(n))
            {
                return err(format!(
                    "route '{}' request_headers names '{n}', a maintenance bypass header, \
                     which never leaves the gateway",
                    r.name
                ));
            }
        }
        for k in &self.api_keys {
            check_groups(&k.groups, &format!("api_key '{}'", k.name))?;
        }
        for c in &self.client_certs {
            check_groups(&c.groups, &format!("client_cert '{}'", c.name))?;
        }
        for j in &self.jwt_issuers {
            check_groups(&j.groups, &format!("jwt_issuer '{}'", j.name))?;
            if let Some(claim) = &j.groups_claim
                && (claim.is_empty() || claim.len() > 64)
            {
                return err(format!(
                    "jwt_issuer '{}' groups_claim must be 1 to 64 characters",
                    j.name
                ));
            }
        }

        let mut key_names = HashSet::new();
        let mut hashes = HashSet::new();
        for k in &self.api_keys {
            if !valid_name(&k.name) {
                return err(format!(
                    "api_key name '{}' may use only letters, digits, - _ .",
                    k.name
                ));
            }
            if !key_names.insert(k.name.as_str()) {
                return err(format!("api_key '{}' is defined twice", k.name));
            }
            let h = k.key_sha256.to_ascii_lowercase();
            if !is_sha256_hex(&h) {
                return err(format!(
                    "api_key '{}' key_sha256 must be 64 hex characters",
                    k.name
                ));
            }
            if !hashes.insert(h) {
                return err(format!("api_key '{}' reuses another key's hash", k.name));
            }
            if let Some(rl) = &k.rate_limit {
                check_limit(rl, &format!("api_key '{}'", k.name))?;
            }
            for r in &k.routes {
                if !route_names.contains(r.as_str()) {
                    return err(format!("api_key '{}' names unknown route '{r}'", k.name));
                }
            }
        }
        let invites = self.portal.as_ref().map_or(0, |p| p.invites.len());
        if needs_keys && self.api_keys.is_empty() && invites == 0 {
            return err("a route uses auth = \"api_key\" but no [[api_key]] is defined");
        }
        let mut plugin_names = HashSet::new();
        for p in &self.plugins {
            if !valid_name(&p.name) {
                return err(format!(
                    "plugin name '{}' may use only letters, digits, - _ .",
                    p.name
                ));
            }
            if !plugin_names.insert(p.name.as_str()) {
                return err(format!("plugin '{}' is defined twice", p.name));
            }
            if p.file.is_empty() {
                return err(format!("plugin '{}' needs a file", p.name));
            }
            for r in &p.routes {
                if !route_names.contains(r.as_str()) {
                    return err(format!("plugin '{}' names unknown route '{r}'", p.name));
                }
            }
            // A call runs on the worker thread, so its fuel is capped at about
            // a second of work: every connection on that worker waits for it.
            if p.fuel == 0 || p.fuel > 1_000_000_000 {
                return err(format!(
                    "plugin '{}' fuel must be between 1 and 1000000000",
                    p.name
                ));
            }
            if p.timeout_ms == 0 || p.timeout_ms > 10_000 {
                return err(format!(
                    "plugin '{}' timeout_ms must be between 1 and 10000",
                    p.name
                ));
            }
            if p.max_memory_mb == 0 || p.max_memory_mb > 1024 {
                return err(format!(
                    "plugin '{}' max_memory_mb must be between 1 and 1024",
                    p.name
                ));
            }
        }
        if let Some(l) = &self.llm {
            self.validate_llm(l, &route_names)?;
        }
        if let Some(m) = &self.mcp {
            self.validate_mcp(m, &route_names)?;
        }
        if let Some(p) = &self.portal {
            self.validate_portal(p, &route_names, &key_names, &hashes)?;
        }
        crate::policy::validate_all(self)?;
        Ok(())
    }

    fn validate_portal(
        &self,
        p: &PortalConfig,
        route_names: &HashSet<&str>,
        key_names: &HashSet<&str>,
        key_hashes: &HashSet<String>,
    ) -> Result<(), ConfigError> {
        let others = [
            Some(self.server.listen.as_str()),
            self.server.tls.as_ref().map(|t| t.listen.as_str()),
            self.admin.as_ref().map(|a| a.listen.as_str()),
            self.metrics.as_ref().map(|m| m.listen.as_str()),
        ];
        match p.listen.parse::<SocketAddr>() {
            Err(_) => return err(format!("portal.listen '{}' is not ip:port", p.listen)),
            Ok(addr)
                if others
                    .iter()
                    .flatten()
                    .any(|l| l.parse::<SocketAddr>().ok() == Some(addr)) =>
            {
                return err("portal.listen must differ from the other listen addresses");
            }
            Ok(addr) if !addr.ip().is_loopback() && !p.allow_remote && p.tls.is_none() => {
                return err(format!(
                    "portal.listen '{}' is not a loopback address; without [portal.tls] \
                     API keys would cross the network in clear text, so add a \
                     [portal.tls] section, keep it on 127.0.0.1 or ::1, or set \
                     portal.allow_remote = true to accept the risk",
                    p.listen
                ));
            }
            Ok(_) => {}
        }
        if let Some(t) = &p.tls {
            validate_listener_tls("portal", t, self.server.tls.is_some())?;
        }
        for (what, url) in [
            ("public_url", &p.public_url),
            ("gateway_url", &p.gateway_url),
        ] {
            if !url.is_empty() && !(url.starts_with("https://") || url.starts_with("http://")) {
                return err(format!("portal.{what} must start with https:// or http://"));
            }
        }
        for route in p.docs.keys() {
            if !route_names.contains(route.as_str()) {
                return err(format!("portal.docs names unknown route '{route}'"));
            }
        }
        let mut names = HashSet::new();
        let mut hashes = HashSet::new();
        for i in &p.invites {
            if !valid_name(&i.name) {
                return err(format!(
                    "portal invite name '{}' may use only letters, digits, - _ .",
                    i.name
                ));
            }
            if key_names.contains(i.name.as_str()) {
                return err(format!(
                    "portal invite '{}' has the name of an existing api_key",
                    i.name
                ));
            }
            if !names.insert(i.name.as_str()) {
                return err(format!("portal invite '{}' is defined twice", i.name));
            }
            let h = i.token_sha256.to_ascii_lowercase();
            if !is_sha256_hex(&h) {
                return err(format!(
                    "portal invite '{}' token_sha256 must be 64 hex characters",
                    i.name
                ));
            }
            if key_hashes.contains(&h) || !hashes.insert(h) {
                return err(format!("portal invite '{}' reuses another hash", i.name));
            }
            if let Some(rl) = &i.rate_limit {
                check_limit(rl, &format!("portal invite '{}'", i.name))?;
            }
            for r in &i.routes {
                if !route_names.contains(r.as_str()) {
                    return err(format!(
                        "portal invite '{}' names unknown route '{r}'",
                        i.name
                    ));
                }
            }
        }
        Ok(())
    }

    fn validate_llm(&self, l: &LlmConfig, route_names: &HashSet<&str>) -> Result<(), ConfigError> {
        if l.max_body_bytes == 0 || l.max_body_bytes > 64 * 1024 * 1024 {
            return err("llm.max_body_bytes must be between 1 and 67108864 (64 MiB)");
        }
        if l.max_buffered_bytes < l.max_body_bytes {
            return err("llm.max_buffered_bytes must be at least llm.max_body_bytes");
        }
        let mut seen = HashSet::new();
        for r in &l.routes {
            if !route_names.contains(r.route.as_str()) {
                return err(format!("llm route '{}' is not a [[route]]", r.route));
            }
            if !seen.insert(r.route.as_str()) {
                return err(format!("llm route '{}' is set twice", r.route));
            }
            if let Some(b) = &r.budget {
                if b.limits().iter().all(Option::is_none) {
                    return err(format!("llm route '{}' budget sets no limit", r.route));
                }
                if b.limits()
                    .iter()
                    .flatten()
                    .any(|v| !v.is_finite() || *v <= 0.0)
                {
                    return err(format!(
                        "llm route '{}' budget limits must be more than 0",
                        r.route
                    ));
                }
            }
            if let Some(c) = &r.cache
                && (c.ttl_secs == 0 || c.max_entries == 0 || c.max_bytes == 0)
            {
                return err(format!(
                    "llm route '{}' cache ttl_secs, max_entries and max_bytes must be at least 1",
                    r.route
                ));
            }
            if let Some(g) = &r.guard
                && let Err(e) = crate::llm::Guard::new(g)
            {
                return err(format!("llm route '{}' guard: {e}", r.route));
            }
            if r.max_tokens_per_request == Some(0) {
                return err(format!(
                    "llm route '{}' max_tokens_per_request must be at least 1",
                    r.route
                ));
            }
            if let Err(e) = crate::redact::Redactor::new(&r.redact, &r.redact_patterns) {
                return err(format!("llm route '{}': {e}", r.route));
            }
            for p in &r.providers {
                if self.upstream(&p.upstream).is_none() {
                    return err(format!(
                        "llm route '{}' provider uses unknown upstream '{}'",
                        r.route, p.upstream
                    ));
                }
                if p.models.iter().any(|m| m.is_empty()) {
                    return err(format!(
                        "llm route '{}' provider '{}' has an empty model name",
                        r.route, p.upstream
                    ));
                }
                if !p.key_env.is_empty()
                    && !p
                        .key_env
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    return err(format!(
                        "llm route '{}' provider '{}' key_env must be an environment variable name",
                        r.route, p.upstream
                    ));
                }
                if !p.key_header.is_empty()
                    && (http::HeaderName::from_bytes(p.key_header.as_bytes()).is_err()
                        || p.key_header.contains('_'))
                {
                    return err(format!(
                        "llm route '{}' provider '{}' key_header is not a header name",
                        r.route, p.upstream
                    ));
                }
            }
        }
        for p in &l.prices {
            if p.model.is_empty() {
                return err("llm price has an empty model name");
            }
            let prices = [Some(p.input), Some(p.output), p.cached_input];
            if prices.iter().flatten().any(|v| !v.is_finite() || *v < 0.0) {
                return err(format!(
                    "llm price for '{}' must be 0 or more dollars per million tokens",
                    p.model
                ));
            }
        }
        Ok(())
    }

    fn validate_mcp(&self, m: &McpConfig, route_names: &HashSet<&str>) -> Result<(), ConfigError> {
        let mut seen = HashSet::new();
        for r in &m.routes {
            if !route_names.contains(r.route.as_str()) {
                return err(format!("mcp route '{}' is not a [[route]]", r.route));
            }
            if !seen.insert(r.route.as_str()) {
                return err(format!("mcp route '{}' is set twice", r.route));
            }
            if self
                .llm
                .as_ref()
                .is_some_and(|l| l.routes.iter().any(|x| x.route == r.route))
            {
                return err(format!(
                    "route '{}' can't be both an llm and an mcp route",
                    r.route
                ));
            }
            let names = r
                .allow_tools
                .iter()
                .chain(&r.deny_tools)
                .chain(r.keys.values().flatten());
            for t in names {
                if t.is_empty() {
                    return err(format!("mcp route '{}' has an empty tool name", r.route));
                }
            }
        }
        Ok(())
    }
}

fn is_sha256_hex(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A route's `auth = "oauth"` and `oauth_introspection` go together and
/// name a known endpoint.
fn check_route_oauth(
    r: &RouteConfig,
    known: &[OAuthIntrospectionConfig],
) -> Result<(), ConfigError> {
    if r.auth == AuthMode::OAuth && r.oauth_introspection.is_empty() {
        return err(format!(
            "route '{}' uses auth = \"oauth\" but names no oauth_introspection endpoint",
            r.name
        ));
    }
    if !r.oauth_introspection.is_empty() && r.auth != AuthMode::OAuth {
        return err(format!(
            "route '{}' names oauth_introspection but does not use auth = \"oauth\"",
            r.name
        ));
    }
    if !r.oauth_introspection.is_empty() && !known.iter().any(|o| o.name == r.oauth_introspection) {
        return err(format!(
            "route '{}' names unknown oauth_introspection '{}'",
            r.name, r.oauth_introspection
        ));
    }
    // Groups come only from the answer's groups_claim: without one every
    // consumer has none, and a group list could only refuse everyone.
    if r.auth == AuthMode::OAuth
        && !(r.allow_groups.is_empty() && r.deny_groups.is_empty())
        && known
            .iter()
            .any(|o| o.name == r.oauth_introspection && o.groups_claim.is_none())
    {
        return err(format!(
            "route '{}' lists allow_groups or deny_groups but its oauth_introspection '{}' \
             has no groups_claim to read groups from",
            r.name, r.oauth_introspection
        ));
    }
    Ok(())
}

/// Names of routes, upstreams and keys: short and URL-safe, because the
/// admin API uses them in paths.
pub fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Consumer group names: as route and key names.
fn check_groups(groups: &[String], what: &str) -> Result<(), ConfigError> {
    if groups.len() > 64 {
        return err(format!("{what} may be in at most 64 groups"));
    }
    for g in groups {
        if !valid_name(g) {
            return err(format!(
                "{what} group '{g}' may use only letters, digits, - _ ."
            ));
        }
    }
    Ok(())
}

/// A route's Basic settings and group lists.
fn validate_route_basic_and_groups(r: &RouteConfig, no_users: bool) -> Result<(), ConfigError> {
    if r.auth == AuthMode::Basic && no_users {
        return err(format!(
            "route '{}' uses auth = \"basic\" but no [[basic_auth_user]] is defined",
            r.name
        ));
    }
    if !matches!(r.auth, AuthMode::Basic | AuthMode::Hmac) {
        if r.forward_credentials {
            return err(format!(
                "route '{}' sets forward_credentials but does not use auth = \"basic\" or \"hmac\"",
                r.name
            ));
        }
        if !r.realm.is_empty() {
            return err(format!(
                "route '{}' sets realm but does not use auth = \"basic\" or \"hmac\"",
                r.name
            ));
        }
    }
    // The realm goes into a quoted header value, so no quotes, backslashes
    // or control characters.
    if r.realm.len() > 128
        || !r
            .realm
            .bytes()
            .all(|b| (b' '..=b'~').contains(&b) && b != b'"' && b != b'\\')
    {
        return err(format!(
            "route '{}' realm may use up to 128 printable ASCII characters, without \" or \\",
            r.name
        ));
    }
    if r.auth == AuthMode::None && !(r.allow_groups.is_empty() && r.deny_groups.is_empty()) {
        return err(format!(
            "route '{}' lists allow_groups or deny_groups but has auth = \"none\": \
             groups need a signed-in consumer",
            r.name
        ));
    }
    // An ext_auth service names a consumer but no groups, so a group list
    // there would refuse everyone (allow) or no one (deny).
    if r.auth == AuthMode::Ext && !(r.allow_groups.is_empty() && r.deny_groups.is_empty()) {
        return err(format!(
            "route '{}' lists allow_groups or deny_groups but uses auth = \"ext\": \
             consumers an ext_auth service names carry no groups; let the service decide",
            r.name
        ));
    }
    let what = format!("route '{}'", r.name);
    check_groups(&r.allow_groups, &what)?;
    check_groups(&r.deny_groups, &what)?;
    if let Some(g) = r.allow_groups.iter().find(|g| r.deny_groups.contains(g)) {
        return err(format!(
            "route '{}' both allows and denies group '{g}'",
            r.name
        ));
    }
    Ok(())
}

impl Config {
    /// Settings that load but may not do what they say, for
    /// `dwarpal validate` and startup to print.
    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.server.engine == Engine::Pingora {
            let max = crate::hmacauth::PINGORA_MAX_BODY;
            for r in &self.routes {
                if r.hmac_validate_body && r.max_body_bytes.is_some_and(|m| m > max as u64) {
                    out.push(format!(
                        "route '{}' has hmac_validate_body with max_body_bytes {}, but the Pingora \
                         engine checks bodies of at most {max} bytes: larger ones get 413",
                        r.name,
                        r.max_body_bytes.unwrap_or_default()
                    ));
                }
            }
        }
        // Auth services get the client's credentials (ext_auth) or the
        // gateway's client secret and the token (introspection).
        let clear = |url: &str| {
            crate::http_client::Url::parse(url).is_ok_and(|u| {
                !u.tls
                    && !u.host.eq_ignore_ascii_case("localhost")
                    && !u
                        .host
                        .trim_matches(|c| c == '[' || c == ']')
                        .parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback())
            })
        };
        for e in &self.ext_auth {
            if clear(&e.url) {
                out.push(format!(
                    "ext_auth '{}' uses plain http to another host: the credentials it is sent \
                     cross the network unencrypted",
                    e.name
                ));
            }
        }
        for o in &self.oauth_introspection {
            if clear(&o.url) {
                out.push(format!(
                    "oauth_introspection '{}' uses plain http to another host: the client secret \
                     and every token cross the network unencrypted",
                    o.name
                ));
            }
            if o.audience.is_empty() {
                out.push(format!(
                    "oauth_introspection '{}' sets no audience: any active token the server \
                     issued passes, including ones meant for other APIs",
                    o.name
                ));
            }
        }
        out
    }

    /// A route's HMAC settings, `[route.terminate]` and `[route.bots]`.
    fn validate_route_hmac_terminate_bots(
        &self,
        r: &RouteConfig,
        llm_route: bool,
    ) -> Result<(), ConfigError> {
        if r.auth == AuthMode::Hmac {
            if self.hmac_credentials.is_empty() {
                return err(format!(
                    "route '{}' uses auth = \"hmac\" but no [[hmac_credential]] is defined",
                    r.name
                ));
            }
            if let Some(s) = r.clock_skew_secs {
                crate::hmacauth::check_skew(s, &format!("route '{}' clock_skew_secs", r.name))
                    .map_err(ConfigError)?;
            }
            // An LLM or MCP route reads its body on its own path, which
            // would skip the digest check.
            let mcp = self
                .mcp
                .as_ref()
                .is_some_and(|m| m.routes.iter().any(|mr| mr.route == r.name));
            if r.hmac_validate_body && (llm_route || mcp) {
                return err(format!(
                    "route '{}' is an LLM or MCP route; hmac_validate_body is not supported there",
                    r.name
                ));
            }
        } else {
            if r.hmac_validate_body {
                return err(format!(
                    "route '{}' sets hmac_validate_body but does not use auth = \"hmac\"",
                    r.name
                ));
            }
            if r.clock_skew_secs.is_some() {
                return err(format!(
                    "route '{}' sets clock_skew_secs but does not use auth = \"hmac\"",
                    r.name
                ));
            }
        }
        if let Some(t) = &r.terminate {
            crate::terminate::check_config(t, &format!("route '{}' terminate", r.name))
                .map_err(ConfigError)?;
        }
        if let Some(b) = &r.bots {
            crate::bots::check_config(b)
                .map_err(|e| ConfigError(format!("route '{}' {e}", r.name)))?;
        }
        Ok(())
    }
}

fn check_limit(rl: &RateLimitConfig, what: &str) -> Result<(), ConfigError> {
    if !(rl.requests_per_second.is_finite() && rl.requests_per_second > 0.0) {
        return err(format!("{what} requests_per_second must be above 0"));
    }
    if rl.burst == 0 {
        return err(format!("{what} burst must be at least 1"));
    }
    Ok(())
}

fn validate_discovery(upstream: &str, d: &DiscoveryConfig) -> Result<(), ConfigError> {
    let what = format!("upstream '{upstream}' discovery");
    if !(1..=3600).contains(&d.refresh_secs) {
        return err(format!("{what}: refresh_secs must be 1 to 3600"));
    }
    if d.service.is_empty() || d.service.len() > 253 {
        return err(format!("{what}: service is needed"));
    }
    let dns_label = |s: &str| {
        !s.is_empty()
            && s.len() <= 63
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    match d.kind {
        DiscoveryKind::Kubernetes => {
            if !dns_label(&d.service) {
                return err(format!(
                    "{what}: '{}' is not a Kubernetes Service name",
                    d.service
                ));
            }
            if !d.namespace.is_empty() && !dns_label(&d.namespace) {
                return err(format!("{what}: '{}' is not a namespace", d.namespace));
            }
            if !d.port.is_empty() && d.port.parse::<u16>().is_err() && !dns_label(&d.port) {
                return err(format!("{what}: port must be a port number or name"));
            }
        }
        DiscoveryKind::Consul => {
            if !d
                .service
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return err(format!(
                    "{what}: '{}' is not a Consul service name",
                    d.service
                ));
            }
            if !d.address.is_empty() {
                crate::http_client::Url::parse(&d.address)
                    .map_err(|e| ConfigError(format!("{what}: address: {e}")))?;
            }
            for (name, v) in [("tag", &d.tag), ("datacenter", &d.datacenter)] {
                if v.len() > 128
                    || !v.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':')
                    })
                {
                    return err(format!(
                        "{what}: {name} may use only letters, digits, - _ . :"
                    ));
                }
            }
        }
        DiscoveryKind::DnsSrv => {
            if !d
                .service
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return err(format!("{what}: '{}' is not a DNS name", d.service));
            }
        }
    }
    Ok(())
}

fn valid_target(t: &str) -> bool {
    match t.rsplit_once(':') {
        Some((host, port)) => !host.is_empty() && port.parse::<u16>().is_ok_and(|p| p > 0),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae";

    fn base() -> String {
        format!(
            r#"
[server]
listen = "127.0.0.1:8080"

[[upstream]]
name = "users"
targets = ["127.0.0.1:3000"]

[[route]]
name = "users"
path_prefix = "/users"
upstream = "users"
auth = "api_key"
rate_limit = {{ requests_per_second = 5, burst = 10 }}

[[api_key]]
name = "alice"
key_sha256 = "{HASH}"
"#
        )
    }

    #[test]
    fn routes_belong_to_defined_projects() {
        let with = |extra: &str, project: &str| {
            let text = base().replace(
                "upstream = \"users\"\nauth",
                &format!("upstream = \"users\"\nproject = \"{project}\"\nauth"),
            );
            Config::from_toml(&format!("{text}\n{extra}"))
        };
        let ok = with(
            "[[project]]\nname = \"accounts\"\ndescription = \"Sign-up and profiles\"",
            "accounts",
        )
        .unwrap();
        assert_eq!(ok.routes[0].project, "accounts");
        assert_eq!(ok.projects[0].description, "Sign-up and profiles");
        // Saving and loading again keeps both.
        let again = Config::from_toml(&ok.to_toml().unwrap()).unwrap();
        assert_eq!(again, ok);

        let e = with("", "accounts").unwrap_err();
        assert!(e.0.contains("not defined"), "{e}");
        let e = with("[[project]]\nname = \"a\"\n[[project]]\nname = \"a\"", "a").unwrap_err();
        assert!(e.0.contains("defined twice"), "{e}");
        let e = with("[[project]]\nname = \"no spaces\"", "accounts").unwrap_err();
        assert!(e.0.contains("project name"), "{e}");
        // No project at all is fine, as before.
        assert!(Config::from_toml(&base()).unwrap().projects.is_empty());
    }

    #[test]
    fn parses_a_valid_config() {
        let cfg = Config::from_toml(&base()).unwrap();
        assert_eq!(cfg.routes[0].auth, AuthMode::ApiKey);
        assert_eq!(cfg.server.api_key_header, "x-api-key");
        assert_eq!(cfg.upstreams[0].health_check_interval_secs, 5);
        assert_eq!(cfg.upstreams[0].connect_timeout_ms, 5_000);
        assert_eq!(cfg.upstreams[0].read_timeout_secs, 60);
        assert_eq!(cfg.upstreams[0].retries, 1);
        assert_eq!(cfg.upstreams[0].health_check_path, None);
        assert_eq!(cfg.upstreams[0].health_check_host(), "127.0.0.1");
    }

    #[test]
    fn http_health_check_settings_are_checked() {
        let with = |line: &str| {
            base().replace(
                "targets = [\"127.0.0.1:3000\"]",
                &format!("targets = [\"127.0.0.1:3000\"]\n{line}"),
            )
        };
        let ok = Config::from_toml(&with(
            "health_check_path = \"/healthz\"\nhealth_check_failures = 3\nhealth_check_host = \"svc.internal\"",
        ))
        .unwrap();
        assert_eq!(
            ok.upstreams[0].health_check_path.as_deref(),
            Some("/healthz")
        );
        assert_eq!(ok.upstreams[0].health_check_host(), "svc.internal");
        for (line, word) in [
            ("health_check_path = \"healthz\"", "health_check_path"),
            ("health_check_path = \"/a b\"", "health_check_path"),
            ("health_check_host = \"\"", "health_check_host"),
            ("health_check_timeout_ms = 0", "health_check_timeout_ms"),
            ("health_check_failures = 0", "health_check_failures"),
            ("health_check_successes = 11", "health_check_successes"),
        ] {
            let e = Config::from_toml(&with(line)).unwrap_err();
            assert!(e.0.contains(word), "{line}: {e}");
        }
    }

    #[test]
    fn grpc_health_checks_need_http2() {
        let with = |line: &str| {
            base().replace(
                "targets = [\"127.0.0.1:3000\"]",
                &format!("targets = [\"127.0.0.1:3000\"]\n{line}"),
            )
        };
        let ok = Config::from_toml(&with(
            "http2 = true\nhealth_check_grpc_service = \"helloworld.Greeter\"",
        ))
        .unwrap();
        assert!(ok.upstreams[0].http2);
        assert_eq!(
            ok.upstreams[0].health_check_grpc_service.as_deref(),
            Some("helloworld.Greeter")
        );
        // Off by default, and left out of a saved config then.
        let plain = Config::from_toml(&base()).unwrap();
        assert!(!plain.upstreams[0].http2);
        assert!(!plain.to_toml().unwrap().contains("http2"));
        for (line, word) in [
            ("health_check_grpc_service = \"\"", "needs http2"),
            (
                "http2 = true\nhealth_check_grpc_service = \"\"\nhealth_check_path = \"/h\"",
                "not both",
            ),
            (
                "http2 = true\nhealth_check_grpc_service = \"a b\"",
                "no spaces",
            ),
        ] {
            let e = Config::from_toml(&with(line)).unwrap_err();
            assert!(e.0.contains(word), "{line}: {e}");
        }
    }

    #[test]
    fn signing_bodies_needs_a_secret() {
        let with = |line: &str| {
            base().replace(
                "targets = [\"127.0.0.1:3000\"]",
                &format!("targets = [\"127.0.0.1:3000\"]\n{line}"),
            )
        };
        let e = Config::from_toml(&with("sign_body = true")).unwrap_err();
        assert!(e.0.contains("sign_body needs sign_secret_file"), "{e}");
        let e = Config::from_toml(&with("sign_body_max_bytes = 0")).unwrap_err();
        assert!(e.0.contains("sign_body_max_bytes"), "{e}");
    }

    #[test]
    fn attack_detection_is_checked() {
        let parse = |body: &str| {
            Config::from_toml(&format!(
                "[server]\nlisten = \"127.0.0.1:1\"\n[alerts.attacks]\n{body}"
            ))
        };
        // An older section that also held detection settings: they move to
        // the global policy, and detection stays on.
        let ok = parse("ignore_ips = [\"10.0.0.0/8\", \"2001:db8::1\"]\nscan = 7").unwrap();
        let p = ok.policy.as_ref().unwrap();
        assert_eq!(p.attacks.enabled, Some(true));
        assert_eq!(p.attacks.scan, Some(7));
        assert_eq!(p.attacks.ignore_ips.len(), 2);
        let r = crate::policy::Resolved::new(&ok);
        let a = r.global.detector_config(&ok);
        assert_eq!(
            (a.brute_force, a.scan, a.window_secs, a.signatures),
            (20, 7, 60, true)
        );
        let text = ok.to_toml().unwrap();
        assert!(
            text.contains("[policy.attacks]") && !text.contains("scan = 7\nemail"),
            "{text}"
        );
        assert_eq!(Config::from_toml(&text).unwrap(), ok);
        for bad in [
            "window_secs = 5",
            "email_every_secs = 1",
            "repeat_minutes = 20000",
            "ignore_ips = [\"10.0.0.1/8\"]",
            "ignore_ips = [\"nope\"]",
            "brute = 3",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn slo_targets_are_checked() {
        let parse = |slo: &str| {
            Config::from_toml(&format!(
                r#"
[server]
listen = "127.0.0.1:1"
[[upstream]]
name = "u"
targets = ["127.0.0.1:9"]
[[project]]
name = "shop"
[[route]]
name = "r"
path_prefix = "/"
upstream = "u"
project = "shop"
[slo]
{slo}
"#
            ))
        };
        let target = |body: &str| parse(&format!("[[slo.target]]\nname = \"x\"\n{body}"));
        let ok = target("route = \"r\"\nobjective = 99.9\nlatency_ms = 300").unwrap();
        let t = &ok.slo.as_ref().unwrap().targets[0];
        assert_eq!((t.window_days, t.min_requests, t.email), (30, 20, true));
        assert_eq!(Config::from_toml(&ok.to_toml().unwrap()).unwrap(), ok);
        assert!(target("project = \"shop\"\nobjective = 99").is_ok());
        assert!(target("objective = 95\nwindow_days = 7").is_ok());
        for bad in [
            "objective = 100",
            "objective = 10",
            "objective = nan",
            "objective = 99\nwindow_days = 3",
            "objective = 99\nlatency_ms = 0",
            "objective = 99\nroute = \"nope\"",
            "objective = 99\nproject = \"nope\"",
            "objective = 99\nroute = \"r\"\nproject = \"shop\"",
            "route = \"r\"",
        ] {
            assert!(target(bad).is_err(), "{bad}");
        }
        let many: String = (1..=9)
            .map(|i| format!("[[slo.target]]\nname = \"t{i}\"\nobjective = 99\nlatency_ms = {i}\n"))
            .collect();
        assert!(parse(&many).is_err());
        // The state file stays with each machine when a fleet shares config.
        let mut fleet = target("objective = 99").unwrap();
        fleet.slo.as_mut().unwrap().state_file = "/fleet.json".into();
        let mut local = fleet.clone();
        local.slo.as_mut().unwrap().state_file = "/var/lib/dwarpal/slo.json".into();
        let run = fleet.with_local_parts(&local);
        assert_eq!(run.slo.unwrap().state_file, "/var/lib/dwarpal/slo.json");
    }

    #[test]
    fn alerts_are_checked() {
        let parse = |alerts: &str| {
            Config::from_toml(&format!(
                r#"
[server]
listen = "127.0.0.1:1"
[[upstream]]
name = "u"
targets = ["127.0.0.1:9"]
[[route]]
name = "r"
path_prefix = "/"
upstream = "u"
[alerts]
{alerts}
"#
            ))
        };
        let email = |extra: &str| {
            parse(&format!(
                "[alerts.email]\nsmtp_host = \"smtp.example.com\"\n\
                 from = \"Gateway <gw@example.com>\"\nto = [\"ops@example.com\"]\n{extra}"
            ))
        };
        let ok = email("username = \"gw\"\npassword_env = \"SMTP_PASSWORD\"").unwrap();
        let e = ok.alerts.as_ref().unwrap().email.as_ref().unwrap();
        assert_eq!((e.smtp_port, e.security), (587, SmtpSecurity::Starttls));
        assert_eq!(Config::from_toml(&ok.to_toml().unwrap()).unwrap(), ok);
        for bad in [
            "security = \"none\"",
            "password_env = \"SMTP_PASSWORD\"",
            "username = \"gw\"\npassword_env = \"not a name\"",
            "timeout_secs = 0",
        ] {
            assert!(email(bad).is_err(), "{bad}");
        }
        let rule = |body: &str| parse(&format!("[[alerts.rule]]\nname = \"x\"\n{body}"));
        let ok = rule("metric = \"error_rate\"\nroute = \"r\"\nabove = 5").unwrap();
        assert_eq!(Config::from_toml(&ok.to_toml().unwrap()).unwrap(), ok);
        assert!(rule("metric = \"unhealthy_targets\"\nupstream = \"u\"\nabove = 0").is_ok());
        for bad in [
            "metric = \"error_rate\"",
            "metric = \"error_rate\"\nabove = 5\nbelow = 1",
            "metric = \"error_rate\"\nabove = nan",
            "metric = \"error_rate\"\nabove = 5\nroute = \"nope\"",
            "metric = \"error_rate\"\nabove = 5\nupstream = \"u\"",
            "metric = \"error_rate\"\nabove = 5\nwindow_secs = 10",
            "metric = \"unhealthy_targets\"\nabove = 0\nroute = \"r\"",
            "metric = \"latency_p95_ms\"\nabove = 10000",
            "metric = \"nope\"\nabove = 5",
        ] {
            assert!(rule(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn email_addresses() {
        for ok in ["a@b", "ops+x@example.com"] {
            assert!(valid_email(ok), "{ok}");
        }
        for bad in [
            "",
            "a",
            "@b",
            "a@",
            "a@b@c",
            "a b@c",
            "a@b\r\nX: y",
            "a@b>",
            "a,b@c",
        ] {
            assert!(!valid_email(bad), "{bad:?}");
        }
        assert_eq!(email_address("Ops <a@b.c>"), "a@b.c");
        assert_eq!(email_address("a@b.c"), "a@b.c");
    }

    #[test]
    fn the_rate_limit_store_is_checked() {
        let with = |section: &str| format!("{}\n{section}", base());
        let ok = Config::from_toml(&with(
            "[rate_limit_store]\nredis = \"10.0.0.5:6379\"\npassword_env = \"REDIS_PASSWORD\"",
        ))
        .unwrap();
        let st = ok.rate_limit_store.unwrap();
        assert_eq!((st.sync_ms, st.key_prefix.as_str()), (100, "dwarpal:rl:"));
        for (section, word) in [
            ("[rate_limit_store]\nredis = \"redis\"", "host:port"),
            (
                "[rate_limit_store]\nredis = \"a:1\"\nsync_ms = 10",
                "sync_ms",
            ),
            (
                "[rate_limit_store]\nredis = \"a:1\"\nkey_prefix = \"a b\"",
                "key_prefix",
            ),
            (
                "[rate_limit_store]\nredis = \"a:1\"\npassword_env = \"A-B\"",
                "password_env",
            ),
        ] {
            let e = Config::from_toml(&with(section)).unwrap_err();
            assert!(e.0.contains(word), "{section}: {e}");
        }
    }

    #[test]
    fn upstream_timeouts_and_retries_have_bounds() {
        let with = |line: &str| {
            base().replace(
                "targets = [\"127.0.0.1:3000\"]",
                &format!("targets = [\"127.0.0.1:3000\"]\n{line}"),
            )
        };
        let ok = Config::from_toml(&with(
            "connect_timeout_ms = 250\nread_timeout_secs = 5\nretries = 2",
        ))
        .unwrap();
        assert_eq!(ok.upstreams[0].connect_timeout().as_millis(), 250);
        assert_eq!(ok.upstreams[0].read_timeout().as_secs(), 5);
        assert_eq!(ok.upstreams[0].retries, 2);
        for (line, word) in [
            ("connect_timeout_ms = 0", "connect_timeout_ms"),
            ("connect_timeout_ms = 60001", "connect_timeout_ms"),
            ("read_timeout_secs = 0", "read_timeout_secs"),
            ("read_timeout_secs = 3601", "read_timeout_secs"),
            ("retries = 6", "retries"),
        ] {
            let e = Config::from_toml(&with(line)).unwrap_err();
            assert!(e.0.contains(word), "{line}: {e}");
        }
    }

    #[test]
    fn route_prefixes_must_be_canonical_and_unique_by_case() {
        let with_route = |prefix: &str| {
            format!(
                "{}\n[[route]]\nname = \"other\"\npath_prefix = \"{prefix}\"\nupstream = \"users\"\n",
                base()
            )
        };
        // The same spelling twice is fine: hosts or methods can tell them apart.
        assert!(Config::from_toml(&with_route("/users")).is_ok());
        assert!(Config::from_toml(&with_route("/orders")).is_ok());
        let e = Config::from_toml(&with_route("/Users")).unwrap_err();
        assert!(e.0.contains("differ only by case"), "{e}");
        for bad in ["/a/../users", "/a//b", "/a;b", "/%75sers"] {
            let e = Config::from_toml(&with_route(bad)).unwrap_err();
            assert!(e.0.contains("can never match"), "{bad}: {e}");
        }
        let e = Config::from_toml(&with_route("/__DWARPAL/Health")).unwrap_err();
        assert!(e.0.contains("overlaps server.health_path"), "{e}");
    }

    #[test]
    fn checks_the_https_listener() {
        let with = |tls: &str| {
            base().replace(
                "listen = \"127.0.0.1:8080\"\n",
                &format!("listen = \"127.0.0.1:8080\"\n\n[server.tls]\n{tls}\n"),
            )
        };
        let ok = with("listen = \"127.0.0.1:8443\"\ncert_file = \"c.pem\"\nkey_file = \"k.pem\"");
        let cfg = Config::from_toml(&ok).unwrap();
        let tls = cfg.server.tls.unwrap();
        assert_eq!(tls.listen, "127.0.0.1:8443");
        assert!(tls.http2, "HTTP/2 is on unless turned off");
        assert!(!tls.http3, "HTTP/3 is off unless turned on");
        assert_eq!(tls.key_exchange, [KeyExchange::X25519, KeyExchange::P256]);
        let p384 = ok.replace(
            "key_file = \"k.pem\"",
            "key_file = \"k.pem\"\nkey_exchange = [\"p384\"]",
        );
        assert_eq!(
            Config::from_toml(&p384)
                .unwrap()
                .server
                .tls
                .unwrap()
                .key_exchange,
            [KeyExchange::P384]
        );
        let none = ok.replace(
            "key_file = \"k.pem\"",
            "key_file = \"k.pem\"\nkey_exchange = []",
        );
        assert!(
            Config::from_toml(&none)
                .unwrap_err()
                .0
                .contains("key_exchange")
        );
        let bad = ok.replace(
            "key_file = \"k.pem\"",
            "key_file = \"k.pem\"\nkey_exchange = [\"p521\"]",
        );
        assert!(Config::from_toml(&bad).is_err());
        let h3 = |engine: &str| {
            with("listen = \"127.0.0.1:8443\"\ncert_file = \"c\"\nkey_file = \"k\"\nhttp3 = true")
                .replace(
                    "[server.tls]",
                    &format!("engine = \"{engine}\"\n\n[server.tls]"),
                )
        };
        assert!(Config::from_toml(&h3("core")).is_ok());
        let e = Config::from_toml(&h3("pingora")).unwrap_err();
        assert!(e.0.contains("needs the core engine"), "{e}");
        for (tls, want) in [
            (
                "listen = \"8443\"\ncert_file = \"c\"\nkey_file = \"k\"",
                "not ip:port",
            ),
            (
                "listen = \"127.0.0.1:8080\"\ncert_file = \"c\"\nkey_file = \"k\"",
                "must differ",
            ),
            (
                "listen = \"127.0.0.1:8443\"\ncert_file = \"\"\nkey_file = \"k\"",
                "cert_file and key_file",
            ),
        ] {
            let e = Config::from_toml(&with(tls)).unwrap_err();
            assert!(e.0.contains(want), "{e}");
        }
    }

    #[test]
    fn checks_hmac_terminate_and_bot_settings() {
        let base = "[server]\nlisten = \"127.0.0.1:8080\"\n[[upstream]]\nname = \"u\"\ntargets = [\"127.0.0.1:9\"]\n";
        let route = |auth: &str, more: &str| {
            format!(
                "[[route]]\nname = \"r\"\npath_prefix = \"/r\"\nupstream = \"u\"\nauth = \"{auth}\"\n{more}\n"
            )
        };
        let cred = |key: &str, more: &str| {
            format!(
                "[[hmac_credential]]\nname = \"ci\"\nkey_id = \"{key}\"\nsecret_file = \"secret:CI\"\n{more}\n"
            )
        };
        let secrets = "[secrets.env]\nCI = \"env:DWARPAL_TEST_CI\"\n";
        let ok = |t: String| match Config::from_toml(&t) {
            Ok(c) => c,
            Err(e) => panic!("{t}\n{e}"),
        };
        let bad = |t: String, want: &str| {
            let e = Config::from_toml(&t).unwrap_err();
            assert!(e.0.contains(want), "{want}: {e}");
        };

        // HMAC.
        let c = ok(format!(
            "{base}{}{}{secrets}",
            route(
                "hmac",
                "hmac_validate_body = true\nclock_skew_secs = 60\nrealm = \"Deploys\"\nforward_credentials = true\nallow_groups = [\"deploy\"]"
            ),
            cred(
                "ci-1",
                "groups = [\"deploy\"]\nroutes = [\"r\"]\nrate_limit = { requests_per_second = 1.0, burst = 2 }"
            )
        ));
        assert_eq!(c.routes[0].auth, AuthMode::Hmac);
        assert_eq!(
            c.routes[0].hmac_challenge(),
            "Signature realm=\"Deploys\",headers=\"(request-target) date digest\""
        );
        assert!(!c.routes[0].strips_authorization());
        assert_eq!(c.routes[0].hmac_skew(None), 60);
        assert!(c.warnings().is_empty());
        // A larger body limit than the Pingora engine can check: a warning
        // there, nothing on core.
        let big = |engine: &str| {
            ok(format!(
                "{}engine = \"{engine}\"\n{}{}{}{secrets}",
                &base[..base.find("[[upstream]]").unwrap()],
                &base[base.find("[[upstream]]").unwrap()..],
                route(
                    "hmac",
                    "hmac_validate_body = true\nmax_body_bytes = 1000000"
                ),
                cred("k", "")
            ))
        };
        let w = big("pingora").warnings();
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("65536"), "{w:?}");
        assert!(big("core").warnings().is_empty());
        let c = ok(format!(
            "{base}{}{}{secrets}[hmac_auth]\nclock_skew_secs = 30\n",
            route("hmac", ""),
            cred("k", "")
        ));
        assert!(c.routes[0].strips_authorization());
        assert_eq!(c.routes[0].hmac_skew(c.hmac_auth.as_ref()), 30);
        assert_eq!(
            c.routes[0].hmac_challenge(),
            "Signature realm=\"r\",headers=\"(request-target) date\""
        );
        bad(
            format!("{base}{}", route("hmac", "")),
            "no [[hmac_credential]]",
        );
        bad(
            format!(
                "{base}{}{}{}{secrets}",
                route("hmac", ""),
                cred("k", ""),
                cred("k", "")
            ),
            "key_id 'k' is used twice",
        );
        bad(
            format!(
                "{base}{}{}",
                route("hmac", ""),
                cred("k", "").replace("secret:CI", "")
            ),
            "needs secret_file",
        );
        bad(
            format!("{base}{}{}", route("hmac", ""), cred("k", "")),
            "CI",
        );
        bad(
            format!(
                "{base}{}{}{secrets}",
                route("hmac", ""),
                cred("k", "secret = \"inline\"")
            ),
            "unknown field",
        );
        bad(
            format!(
                "{base}{}{}{secrets}",
                route("hmac", "clock_skew_secs = 0"),
                cred("k", "")
            ),
            "clock_skew_secs must be 1 to 3600",
        );
        bad(
            format!("{base}{}", route("none", "hmac_validate_body = true")),
            "hmac_validate_body",
        );
        bad(
            format!("{base}{}", route("none", "clock_skew_secs = 10")),
            "clock_skew_secs",
        );
        bad(
            format!(
                "{base}{}{}{secrets}",
                route("hmac", ""),
                cred("k", "routes = [\"nope\"]")
            ),
            "unknown route 'nope'",
        );

        // Terminate and maintenance.
        let term = |t: &str| route("none", &format!("[route.terminate]\n{t}"));
        let c = ok(format!(
            "{base}{}[secrets.env]\nBYPASS = \"env:X\"\n",
            term(
                "status = 503\nretry_after_secs = 60\nallow_ips = [\"10.0.0.0/8\"]\nallow_header = { name = \"x-bypass\", value_file = \"secret:BYPASS\" }"
            )
        ));
        assert_eq!(c.routes[0].terminate.as_ref().unwrap().status, 503);
        bad(
            format!("{base}{}", term("allow_ips = [\"10.0.0.0/33\"]")),
            "allow_ips",
        );
        bad(
            format!("{base}{}", term("allow_header = { name = \"x-bypass\" }")),
            "needs value_file",
        );
        bad(
            format!(
                "{base}{}",
                term("allow_header = { name = \"x-bypass\", value = \"v\" }")
            ),
            "unknown field",
        );
        // Not the server's API key header, which the gateway reads.
        bad(
            format!(
                "{base}{}[secrets.env]\nBYPASS = \"env:X\"\n",
                term("allow_header = { name = \"X-Api-Key\", value_file = \"secret:BYPASS\" }")
            ),
            "the gateway relies on it",
        );
        bad(
            format!(
                "{base}{}[maintenance]\nallow_header = {{ name = \"x_api_key\", value_file = \"secret:BYPASS\" }}\n[secrets.env]\nBYPASS = \"env:X\"\n",
                route("none", "")
            ),
            "maintenance allow_header may not be x_api_key",
        );
        // Nor may an ext_auth service be sent it.
        bad(
            format!(
                "{base}{}[maintenance]\nallow_header = {{ name = \"X-Maintenance-Bypass\", value_file = \"secret:BYPASS\" }}\n[[ext_auth]]\nname = \"authz\"\nurl = \"http://127.0.0.1:9/check\"\nforward_headers = [\"x_maintenance_bypass\"]\n[secrets.env]\nBYPASS = \"env:X\"\n",
                route("none", "")
            ),
            "ext_auth 'authz' forward_headers lists 'x_maintenance_bypass'",
        );
        // Nor may request shaping copy one to another name, or write one;
        // removing one is fine. Another route's own header counts too.
        let shaped = |rules: &str| {
            format!(
                "{base}{}{}[secrets.env]\nBYPASS = \"env:X\"\n",
                term(
                    "allow_header = { name = \"X-Maintenance-Bypass\", value_file = \"secret:BYPASS\" }"
                ),
                route("none", &format!("[route.request_headers]\n{rules}"))
                    .replace("\"r\"", "\"s\"")
                    .replace("\"/r\"", "\"/s\"")
            )
        };
        bad(
            shaped("rename = { \"x-maintenance-bypass\" = \"x-copied\" }"),
            "route 's' request_headers names 'x-maintenance-bypass'",
        );
        bad(
            shaped("rename = { \"x-a\" = \"X_Maintenance_Bypass\" }"),
            "a maintenance bypass header",
        );
        bad(
            shaped("set = { \"x-maintenance-bypass\" = \"v\" }"),
            "a maintenance bypass header",
        );
        ok(shaped("remove = [\"x-maintenance-bypass\"]"));
        bad(format!("{base}{}", term("status = 42")), "status must be");
        bad(
            format!("{base}{}", term("content_type = \"text/plain\"")),
            "no body",
        );
        let m = ok(format!(
            "{base}{}[maintenance]\nenabled = true\nroutes = [\"r\"]\nbody = \"back soon\"\ncontent_type = \"text/plain\"\n",
            route("none", "")
        ));
        assert!(m.maintenance.unwrap().enabled);
        bad(
            format!(
                "{base}{}[maintenance]\nroutes = [\"nope\"]\n",
                route("none", "")
            ),
            "maintenance names unknown route 'nope'",
        );
        bad(
            format!(
                "{base}{}[maintenance]\nallow_ips = [\"x\"]\n",
                route("none", "")
            ),
            "maintenance allow_ips",
        );

        // Bots.
        let bots = |b: &str| route("none", &format!("[route.bots]\n{b}"));
        let c = ok(format!(
            "{base}{}",
            bots(
                "deny = [\"(?i)bot\"]\nallow = [\"^GoodBot/\"]\nblock_known = true\ndeny_empty = true"
            )
        ));
        assert!(c.routes[0].bots.as_ref().unwrap().block_known);
        bad(
            format!("{base}{}", bots("deny = [\"(unclosed\"]")),
            "route 'r' bots.deny has a regex that is not valid",
        );
        bad(format!("{base}{}", bots("block = true")), "unknown field");
    }

    #[test]
    fn checks_basic_auth_and_group_settings() {
        let base = "[server]\nlisten = \"127.0.0.1:8080\"\n[[upstream]]\nname = \"u\"\ntargets = [\"127.0.0.1:9\"]\n";
        let route = |auth: &str, more: &str| {
            format!(
                "[[route]]\nname = \"r\"\npath_prefix = \"/r\"\nupstream = \"u\"\nauth = \"{auth}\"\n{more}\n"
            )
        };
        let hash = crate::auth::hash_password_with("pw", b"0123456789abcdef", 10_000);
        let user = |name: &str, more: &str| {
            format!("[[basic_auth_user]]\nname = \"{name}\"\npassword_hash = \"{hash}\"\n{more}\n")
        };
        let key = format!(
            "[[api_key]]\nname = \"k\"\nkey_sha256 = \"{}\"\ngroups = [\"staff\"]\n",
            "ab".repeat(32)
        );
        let ok = |t: String| {
            if let Err(e) = Config::from_toml(&t) {
                panic!("{t}\n{e}");
            }
        };
        let bad = |t: String, want: &str| {
            let e = Config::from_toml(&t).unwrap_err();
            assert!(e.0.contains(want), "{want}: {e}");
        };
        let alice = user(
            "alice",
            "groups = [\"staff\"]\nroutes = [\"r\"]\nrate_limit = { requests_per_second = 1.0, burst = 2 }",
        );
        ok(format!(
            "{base}{}{alice}",
            route(
                "basic",
                "realm = \"Orders API\"\nforward_credentials = true\nallow_groups = [\"staff\"]\ndeny_groups = [\"banned\"]"
            )
        ));
        let cfg = Config::from_toml(&format!("{base}{}{alice}", route("basic", ""))).unwrap();
        assert_eq!(cfg.routes[0].auth, AuthMode::Basic);
        assert_eq!(
            cfg.routes[0].basic_challenge(),
            "Basic realm=\"r\", charset=\"UTF-8\""
        );
        assert!(cfg.routes[0].strips_authorization());
        assert_eq!(cfg.basic_auth_users[0].groups, ["staff"]);
        bad(
            format!("{base}{}", route("basic", "")),
            "no [[basic_auth_user]]",
        );
        bad(
            format!(
                "{base}{}{}{}",
                route("basic", ""),
                user("alice", ""),
                user("alice", "")
            ),
            "defined twice",
        );
        bad(
            format!("{base}{}{}", route("basic", ""), user("a:b", "")),
            "may use only letters",
        );
        bad(
            format!(
                "{base}{}[[basic_auth_user]]\nname = \"x\"\npassword_hash = \"hunter2\"\n",
                route("basic", "")
            ),
            "password_hash must look like",
        );
        bad(
            format!(
                "{base}{}{}",
                route("basic", ""),
                user("x", "").replace("i=10000", "i=10")
            ),
            "iterations must be",
        );
        bad(
            format!(
                "{base}{}{}",
                route("basic", ""),
                user("x", "password = \"pw\"")
            ),
            "unknown field",
        );
        bad(
            format!(
                "{base}{}{}",
                route("basic", ""),
                user("x", "routes = [\"nope\"]")
            ),
            "unknown route 'nope'",
        );
        bad(
            format!(
                "{base}{}{}",
                route("basic", "realm = \"a\\\"b\""),
                user("x", "")
            ),
            "realm may use",
        );
        bad(
            format!("{base}{}", route("none", "realm = \"x\"")),
            "sets realm",
        );
        bad(
            format!(
                "{base}{}{key}",
                route("api_key", "forward_credentials = true")
            ),
            "forward_credentials",
        );
        bad(format!("{base}{}", route("magic", "")), "unknown variant");
        // Groups need a signed-in consumer, valid names and no overlap.
        bad(
            format!("{base}{}", route("none", "allow_groups = [\"staff\"]")),
            "auth = \"none\"",
        );
        bad(
            format!("{base}{}", route("none", "deny_groups = [\"staff\"]")),
            "auth = \"none\"",
        );
        ok(format!(
            "{base}{}{key}",
            route("api_key", "deny_groups = [\"banned\"]")
        ));
        bad(
            format!(
                "{base}{}{key}",
                route("api_key", "allow_groups = [\"a b\"]")
            ),
            "group 'a b'",
        );
        bad(
            format!(
                "{base}{}{key}",
                route("api_key", "allow_groups = [\"x\"]\ndeny_groups = [\"x\"]")
            ),
            "both allows and denies group 'x'",
        );
        bad(
            format!(
                "{base}{}{}",
                route("api_key", ""),
                key.replace("staff", "st/aff")
            ),
            "api_key 'k' group",
        );
        let issuer = "[[jwt_issuer]]\nname = \"idp\"\nissuer = \"https://idp.example\"\njwks_url = \"https://idp.example/jwks\"\n";
        ok(format!(
            "{base}{}{issuer}groups = [\"partners\"]\ngroups_claim = \"roles\"\n",
            route("jwt", "allow_groups = [\"partners\"]")
        ));
        bad(
            format!("{base}{}{issuer}groups_claim = \"\"\n", route("jwt", "")),
            "groups_claim",
        );
    }

    #[test]
    fn checks_ext_auth_settings() {
        let base = "[server]\nlisten = \"127.0.0.1:8080\"\n";
        let up = "[[upstream]]\nname = \"u\"\ntargets = [\"127.0.0.1:9\"]\n";
        let route = |extra: &str| {
            format!("[[route]]\nname = \"r\"\npath_prefix = \"/r\"\nupstream = \"u\"\n{extra}\n")
        };
        let svc =
            |name: &str, url: &str| format!("[[ext_auth]]\nname = \"{name}\"\nurl = \"{url}\"\n");
        let idp = svc("idp", "http://127.0.0.1:9001/check");
        let bad = |t: String, want: &str| {
            let e = Config::from_toml(&t).unwrap_err();
            assert!(e.0.contains(want), "{want}: {e}");
        };
        let c = Config::from_toml(&format!(
            "{base}{up}{}{idp}",
            route("auth = \"ext\"\next_auth = \"idp\"")
        ))
        .unwrap();
        assert_eq!(c.routes[0].auth, AuthMode::Ext);
        assert_eq!(c.ext_auth[0].timeout_ms, 500);
        assert_eq!(c.ext_auth[0].forward_headers, ["authorization", "cookie"]);
        assert_eq!(c.ext_auth[0].failure_mode, ExtAuthFailure::Deny);
        // It survives a round trip, as the admin API saves it.
        let again = Config::from_toml(&c.to_toml().unwrap()).unwrap();
        assert_eq!(again.ext_auth, c.ext_auth);
        assert_eq!(again.routes[0].ext_auth, "idp");
        bad(
            format!("{base}{up}{}{idp}", route("auth = \"ext\"")),
            "names no ext_auth service",
        );
        // Ext consumers carry no groups.
        bad(
            format!(
                "{base}{up}{}{idp}",
                route("auth = \"ext\"\next_auth = \"idp\"\nallow_groups = [\"staff\"]")
            ),
            "consumers an ext_auth service names carry no groups",
        );
        bad(
            format!(
                "{base}{up}{}{idp}",
                route("auth = \"ext\"\next_auth = \"idp\"\ndeny_groups = [\"staff\"]")
            ),
            "carry no groups",
        );
        // Basic-only settings are refused on ext routes.
        bad(
            format!(
                "{base}{up}{}{idp}",
                route("auth = \"ext\"\next_auth = \"idp\"\nforward_credentials = true")
            ),
            "forward_credentials",
        );
        bad(
            format!(
                "{base}{up}{}{idp}",
                route("auth = \"ext\"\next_auth = \"nope\"")
            ),
            "unknown ext_auth 'nope'",
        );
        bad(
            format!("{base}{up}{}{idp}", route("ext_auth = \"idp\"")),
            "does not use auth = \"ext\"",
        );
        bad(
            format!("{base}{up}{}{idp}{idp}", route("")),
            "ext_auth 'idp' is defined twice",
        );
        bad(
            format!("{base}{up}{}{}", route(""), svc("idp", "ftp://x")),
            "ext_auth 'idp' url",
        );
        bad(
            format!("{base}{up}{}{idp}failure_mode = \"maybe\"\n", route("")),
            "failure_mode",
        );
        bad(
            format!(
                "{base}{up}{}{idp}header_files = {{ x-token = \"secret:NOPE\" }}\n",
                route("")
            ),
            "add NOPE to [secrets.env]",
        );
    }

    #[test]
    fn checks_oauth_introspection_settings() {
        let base = "[server]\nlisten = \"127.0.0.1:8080\"\n";
        let up = "[[upstream]]\nname = \"u\"\ntargets = [\"127.0.0.1:9\"]\n";
        let route = |extra: &str| {
            format!("[[route]]\nname = \"r\"\npath_prefix = \"/r\"\nupstream = \"u\"\n{extra}\n")
        };
        let svc = |name: &str, url: &str, extra: &str| {
            format!(
                "[[oauth_introspection]]\nname = \"{name}\"\nurl = \"{url}\"\nclient_id = \"gw\"\nclient_secret_file = \"/run/secrets/kc\"\n{extra}\n"
            )
        };
        let kc = svc("kc", "https://auth.example.com/introspect", "");
        let bad = |t: String, want: &str| {
            let e = Config::from_toml(&t).unwrap_err();
            assert!(e.0.contains(want), "{want}: {e}");
        };
        let on = "auth = \"oauth\"\noauth_introspection = \"kc\"";
        let c = Config::from_toml(&format!(
            "{base}{up}{}{}",
            route(on),
            svc(
                "kc",
                "https://auth.example.com/introspect",
                "audience = \"orders\"\nforward_claims = { sub = \"x-user-id\" }"
            )
        ))
        .unwrap();
        assert_eq!(c.routes[0].auth, AuthMode::OAuth);
        let o = &c.oauth_introspection[0];
        assert_eq!(o.timeout_ms, 500);
        assert_eq!(o.cache_secs, 60);
        assert_eq!(o.consumer_claim, "sub");
        assert_eq!(o.auth_method, IntrospectionAuthMethod::ClientSecretBasic);
        assert_eq!(o.audience, ["orders"]);
        // https with an audience: nothing to warn about.
        assert!(c.warnings().is_empty(), "{:?}", c.warnings());
        let warned = |url: &str, extra: &str| {
            Config::from_toml(&format!("{base}{up}{}{}", route(on), svc("kc", url, extra)))
                .unwrap()
                .warnings()
        };
        let w = warned(
            "http://auth.example.com/introspect",
            "audience = \"orders\"",
        );
        assert!(w.len() == 1 && w[0].contains("unencrypted"), "{w:?}");
        for local in [
            "http://127.0.0.1:8081/i",
            "http://localhost/i",
            "http://[::1]:9/i",
        ] {
            assert!(warned(local, "audience = \"orders\"").is_empty(), "{local}");
        }
        let w = warned("https://auth.example.com/introspect", "");
        assert!(w.len() == 1 && w[0].contains("sets no audience"), "{w:?}");
        // It survives a round trip, as the admin API saves it.
        let text = c.to_toml().unwrap();
        assert!(text.contains("auth = \"oauth\""), "{text}");
        let again = Config::from_toml(&text).unwrap();
        assert_eq!(again.oauth_introspection, c.oauth_introspection);
        assert_eq!(again.routes[0].oauth_introspection, "kc");
        bad(
            format!("{base}{up}{}{kc}", route("auth = \"oauth\"")),
            "names no oauth_introspection endpoint",
        );
        bad(
            format!(
                "{base}{up}{}{kc}",
                route("auth = \"oauth\"\noauth_introspection = \"nope\"")
            ),
            "unknown oauth_introspection 'nope'",
        );
        bad(
            format!("{base}{up}{}{kc}", route("oauth_introspection = \"kc\"")),
            "does not use auth = \"oauth\"",
        );
        bad(
            format!("{base}{up}{}{kc}{kc}", route("")),
            "oauth_introspection 'kc' is defined twice",
        );
        bad(
            format!("{base}{up}{}{}", route(""), svc("kc", "ftp://x", "")),
            "oauth_introspection 'kc' url",
        );
        bad(
            format!("{base}{up}{}{}", route(""), svc("kc", "not a url", "")),
            "oauth_introspection 'kc' url",
        );
        bad(
            format!(
                "{base}{up}{}{}",
                route(""),
                svc("kc", "https://a.example.com/i", "")
                    .replace("client_id = \"gw\"", "client_id = \"\"")
            ),
            "needs a client_id",
        );
        bad(
            format!(
                "{base}{up}{}{}",
                route(""),
                svc("kc", "https://a.example.com/i", "").replace(
                    "client_secret_file = \"/run/secrets/kc\"",
                    "client_secret_file = \"\""
                )
            ),
            "needs client_secret_file",
        );
        bad(
            format!(
                "{base}{up}{}{}",
                route(""),
                svc("kc", "https://a.example.com/i", "").replace("/run/secrets/kc", "secret:NOPE")
            ),
            "add NOPE to [secrets.env]",
        );
        // No inline secret, and no "allow" on failure.
        bad(
            format!(
                "{base}{up}{}{}",
                route(""),
                svc("kc", "https://a.example.com/i", "client_secret = \"x\"")
            ),
            "client_secret",
        );
        bad(
            format!(
                "{base}{up}{}{}",
                route(""),
                svc("kc", "https://a.example.com/i", "failure_mode = \"allow\"")
            ),
            "failure_mode",
        );
        bad(
            format!(
                "{base}{up}{}{}",
                route(""),
                svc("kc", "https://a.example.com/i", "auth_method = \"none\"")
            ),
            "auth_method",
        );
        // Group lists need a groups_claim to read groups from.
        bad(
            format!(
                "{base}{up}{}{kc}",
                route(&format!("{on}\nallow_groups = [\"staff\"]"))
            ),
            "has no groups_claim",
        );
        bad(
            format!(
                "{base}{up}{}{kc}",
                route(&format!("{on}\ndeny_groups = [\"banned\"]"))
            ),
            "has no groups_claim",
        );
        let c = Config::from_toml(&format!(
            "{base}{up}{}{}",
            route(&format!("{on}\nallow_groups = [\"staff\"]")),
            svc("kc", "https://a.example.com/i", "groups_claim = \"roles\"")
        ))
        .unwrap();
        assert_eq!(
            c.oauth_introspection[0].groups_claim.as_deref(),
            Some("roles")
        );
    }

    #[test]
    fn checks_jwt_mtls_and_signing_settings() {
        let base = "[server]\nlisten = \"127.0.0.1:8080\"\n";
        let tls =
            "[server.tls]\nlisten = \"127.0.0.1:8443\"\ncert_file = \"c\"\nkey_file = \"k\"\n";
        let up = "[[upstream]]\nname = \"u\"\ntargets = [\"127.0.0.1:9\"]\n";
        let route = |auth: &str| {
            format!(
                "[[route]]\nname = \"r\"\npath_prefix = \"/r\"\nupstream = \"u\"\nauth = \"{auth}\"\n"
            )
        };
        let issuer = "[[jwt_issuer]]\nname = \"idp\"\nissuer = \"https://idp.example\"\njwks_url = \"https://idp.example/jwks\"\n";
        let cert = format!(
            "[[client_cert]]\nname = \"bank\"\ncert_sha256 = \"{}\"\n",
            "ab".repeat(32)
        );
        let ca = "[server.tls.client_auth]\nca_file = \"/ca.pem\"\n";
        let ok = |t: String| assert!(Config::from_toml(&t).is_ok(), "{t}");
        let bad = |t: String, want: &str| {
            let e = Config::from_toml(&t).unwrap_err();
            assert!(e.0.contains(want), "{want}: {e}");
        };
        ok(format!("{base}{up}{}{issuer}", route("jwt")));
        bad(format!("{base}{up}{}", route("jwt")), "no [[jwt_issuer]]");
        bad(
            format!(
                "{base}{up}{}{}",
                route("jwt"),
                issuer.replace("https://idp.example/jwks", "http://idp.example/jwks")
            ),
            "must be https://",
        );
        bad(
            format!("{base}{up}{}{issuer}jwks_file = \"/j\"\n", route("jwt")),
            "exactly one of",
        );
        bad(
            format!(
                "{base}{up}{}jwt_issuers = [\"nope\"]\n{issuer}",
                route("jwt")
            ),
            "unknown jwt_issuer",
        );
        ok(format!("{base}{tls}{ca}{up}{}{cert}", route("mtls")));
        bad(
            format!("{base}{tls}{up}{}{cert}", route("mtls")),
            "client_auth",
        );
        bad(
            format!("{base}{tls}{ca}{up}{}", route("mtls")),
            "no [[client_cert]]",
        );
        bad(
            format!(
                "{base}{tls}{ca}{up}{}{}",
                route("mtls"),
                cert.replace(&"ab".repeat(32), "xyz")
            ),
            "64 hex",
        );
        ok(format!("{base}{up}sign_secret_file = \"/s\"\n"));
        bad(
            format!("{base}{up}sign_secret_file = \"\"\n"),
            "sign_secret_file is empty",
        );
    }

    #[test]
    fn checks_acme_challenges() {
        let cfg = |engine: &str, acme: &str| {
            Config::from_toml(&format!(
                "[server]\nlisten = \"127.0.0.1:8080\"\nengine = \"{engine}\"\n\n[server.tls]\nlisten = \"127.0.0.1:8443\"\n\n[server.tls.acme]\ncache_dir = \"/x\"\nterms_agreed = true\n{acme}\n"
            ))
        };
        let dns_cf = "[server.tls.acme.dns]\nprovider = \"cloudflare\"\napi_token_file = \"/t\"";
        let dns_cmd = "[server.tls.acme.dns]\nprovider = \"command\"\ncommand = [\"/hook\"]";
        // Wildcards with dns-01, on both engines.
        for engine in ["core", "pingora"] {
            let ok = format!(
                "domains = [\"*.example.com\", \"example.com\"]\nchallenge = \"dns-01\"\n{dns_cf}"
            );
            assert!(cfg(engine, &ok).is_ok(), "{engine}");
        }
        let ok = format!("domains = [\"a.example\"]\nchallenge = \"dns-01\"\n{dns_cmd}");
        assert!(cfg("core", &ok).is_ok());
        // Route 53 and DigitalOcean, and a config written back reads the same.
        let d01 = "domains = [\"*.example.com\"]\nchallenge = \"dns-01\"\n[server.tls.acme.dns]";
        for dns in [
            "provider = \"route53\"",
            "provider = \"route53\"\nhosted_zone_id = \"Z0123456789ABC\"",
            "provider = \"digitalocean\"\napi_token_file = \"/t\"",
        ] {
            let c = cfg("core", &format!("{d01}\n{dns}")).unwrap();
            assert_eq!(
                Config::from_toml(&c.to_toml().unwrap()).unwrap(),
                c,
                "{dns}"
            );
        }
        for (acme, want) in [
            (
                "provider = \"digitalocean\"",
                "\"digitalocean\" needs api_token_file",
            ),
            (
                "provider = \"route53\"\napi_token_file = \"/t\"",
                "only for providers",
            ),
            (
                "provider = \"command\"\ncommand = [\"/h\"]\napi_token_file = \"/t\"",
                "only for providers",
            ),
            (
                "provider = \"cloudflare\"\napi_token_file = \"/t\"\nhosted_zone_id = \"Z1\"",
                "only for provider \"route53\"",
            ),
            (
                "provider = \"route53\"\nhosted_zone_id = \"/hostedzone/Z1\"",
                "letters and digits",
            ),
            (
                "provider = \"route53\"\ncommand = [\"/h\"]",
                "only for provider \"command\"",
            ),
            (
                "provider = \"command\"\ncommand = [\"/h\"]\napi_url = \"https://x.example\"",
                "not for provider",
            ),
            (
                "provider = \"route53\"\napi_url = \"http://dns.example\"",
                "https://",
            ),
        ] {
            let e = cfg("core", &format!("{d01}\n{acme}")).unwrap_err();
            assert!(e.0.contains(want), "{want}: {e}");
        }
        assert!(
            cfg(
                "core",
                "domains = [\"a.example\"]\nchallenge = \"tls-alpn-01\""
            )
            .is_ok()
        );
        for (engine, acme, want) in [
            ("pingora", "domains = [\"a.example\"]\nchallenge = \"tls-alpn-01\"".to_string(), "core engine"),
            ("core", "domains = [\"a.example\"]\nchallenge = \"dns-01\"".to_string(), "needs a [server.tls.acme.dns]"),
            ("core", format!("domains = [\"a.example\"]\n{dns_cf}"), "only for challenge"),
            ("core", "domains = [\"*.*.example\"]\nchallenge = \"dns-01\"\n[server.tls.acme.dns]\nprovider = \"command\"\ncommand = [\"/h\"]".to_string(), "not a DNS name"),
            ("core", "domains = [\"a.example\"]\nchallenge = \"dns-01\"\n[server.tls.acme.dns]\nprovider = \"cloudflare\"".to_string(), "api_token_file"),
            ("core", "domains = [\"a.example\"]\nchallenge = \"dns-01\"\n[server.tls.acme.dns]\nprovider = \"command\"".to_string(), "needs command"),
            ("core", "domains = [\"a.example\"]\nchallenge = \"dns-01\"\n[server.tls.acme.dns]\nprovider = \"cloudflare\"\napi_token_file = \"/t\"\napi_url = \"http://dns.example\"".to_string(), "https://"),
            ("core", "domains = [\"a.example\"]\nchallenge = \"dns-01\"\n[server.tls.acme.dns]\nprovider = \"command\"\ncommand = [\"/h\"]\npropagation_secs = 9999".to_string(), "at most 600"),
        ] {
            let e = cfg(engine, &acme).unwrap_err();
            assert!(e.0.contains(want), "{want}: {e}");
        }
    }

    #[test]
    fn checks_admin_and_metrics_tls() {
        let hash = "a".repeat(64);
        let cfg = |server_tls: bool, admin: &str, metrics: &str| {
            let tls = if server_tls {
                "[server.tls]\nlisten = \"127.0.0.1:8443\"\ncert_file = \"c\"\nkey_file = \"k\"\n"
            } else {
                ""
            };
            Config::from_toml(&format!(
                "[server]\nlisten = \"127.0.0.1:8080\"\n{tls}\n[admin]\n{admin}\ntoken_sha256 = \"{hash}\"\n\n[metrics]\n{metrics}\n"
            ))
        };
        let admin_files =
            "listen = \"0.0.0.0:9901\"\ntls = { cert_file = \"c\", key_file = \"k\" }";
        let metrics_plain = "listen = \"127.0.0.1:9464\"";
        // HTTPS lets the admin listener leave loopback.
        assert!(cfg(false, admin_files, metrics_plain).is_ok());
        assert!(cfg(false, "listen = \"0.0.0.0:9901\"", metrics_plain).is_err());
        // The server's certificate needs a server certificate.
        let shared = "listen = \"0.0.0.0:9901\"\ntls = { server_certificate = true }";
        assert!(cfg(true, shared, metrics_plain).is_ok());
        assert!(
            cfg(false, shared, metrics_plain)
                .unwrap_err()
                .0
                .contains("[server.tls]")
        );
        for bad in [
            "listen = \"0.0.0.0:9901\"\ntls = { cert_file = \"c\" }",
            "listen = \"0.0.0.0:9901\"\ntls = { cert_file = \"c\", key_file = \"k\", server_certificate = true }",
        ] {
            assert!(cfg(true, bad, metrics_plain).is_err(), "{bad}");
        }
        // HTTPS adds no token to metrics, so it stays on loopback.
        let metrics_tls =
            "listen = \"0.0.0.0:9464\"\ntls = { cert_file = \"c\", key_file = \"k\" }";
        assert!(cfg(false, "listen = \"127.0.0.1:9901\"", metrics_tls).is_err());
        let metrics_ok = "listen = \"0.0.0.0:9464\"\nallow_remote = true\ntls = { cert_file = \"c\", key_file = \"k\" }";
        assert!(cfg(false, "listen = \"127.0.0.1:9901\"", metrics_ok).is_ok());
    }

    #[test]
    fn checks_tracing_settings() {
        let base = r#"
[server]
listen = "127.0.0.1:8080"
"#;
        let with = |t: &str| Config::from_toml(&format!("{base}\n[tracing]\n{t}"));
        let ok = with("endpoint = \"http://127.0.0.1:4318/v1/traces\"").unwrap();
        let t = ok.tracing.unwrap();
        assert_eq!((t.service_name.as_str(), t.sample_ratio), ("dwarpal", 1.0));
        assert!(with("endpoint = \"https://otel.example.com\"\nsample_ratio = 0.1\nheaders = { x-api-key = \"abc\" }").is_ok());
        for bad in [
            "endpoint = \"127.0.0.1:4318\"",
            "endpoint = \"http://u:p@otel.example.com\"",
            "endpoint = \"http://x.example\"\nsample_ratio = 1.5",
            "endpoint = \"http://x.example\"\nservice_name = \" \"",
            "endpoint = \"http://x.example\"\nheaders = { \"bad name\" = \"v\" }",
            "endpoint = \"http://x.example\"\nheaders = { host = \"v\" }",
            "endpoint = \"http://x.example\"\nheaders = { x-a = \"line\\nbreak\" }",
        ] {
            assert!(with(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn checks_log_sink_settings() {
        let with = |t: &str| Config::from_toml(&format!("{}\n{t}", base()));
        let ok = with(
            r#"
[[log_sink]]
name = "collector"
kind = "http"
url = "https://logs.example.com/ingest"
headers = { x-tenant = "blue" }
header_files = { authorization = "/run/secrets/logs-token" }
format = "json_array"
batch_max = 50
flush_ms = 250
routes = ["users"]
sample = 0.25

[[log_sink]]
name = "syslog"
kind = "syslog"
address = "logs.example.com:514"
transport = "tcp"
facility = "local3"

[[log_sink]]
name = "lines"
kind = "tcp"
address = "[::1]:5170"

[[log_sink]]
name = "dgrams"
kind = "udp"
address = "127.0.0.1:5170"
"#,
        )
        .unwrap();
        let s = &ok.log_sinks;
        assert_eq!(s.len(), 4);
        assert_eq!(
            (s[0].batch_max(), s[0].flush_ms(), s[0].format()),
            (50, 250, LogSinkFormat::JsonArray)
        );
        assert_eq!(
            (s[1].transport(), s[1].facility_code()),
            (SyslogTransport::Tcp, 19)
        );
        // Defaults.
        let d = with("[[log_sink]]\nname = \"d\"\nkind = \"http\"\nurl = \"http://127.0.0.1:9/\"")
            .unwrap();
        let d = &d.log_sinks[0];
        assert_eq!(
            (
                d.batch_max(),
                d.flush_ms(),
                d.format(),
                d.sample,
                d.queue_max()
            ),
            (100, 1000, LogSinkFormat::Ndjson, 1.0, 10_000)
        );
        let sy =
            with("[[log_sink]]\nname = \"s\"\nkind = \"syslog\"\naddress = \"h:514\"").unwrap();
        assert_eq!(
            (sy.log_sinks[0].transport(), sy.log_sinks[0].facility_code()),
            (SyslogTransport::Udp, 16)
        );
        // The config written back reads the same.
        assert_eq!(
            Config::from_toml(&ok.to_toml().unwrap()).unwrap().log_sinks,
            ok.log_sinks
        );
        let sink = |body: &str| format!("[[log_sink]]\nname = \"x\"\n{body}");
        for (bad, says) in [
            (
                sink("kind = \"kafka\"\naddress = \"h:1\""),
                "unknown variant",
            ),
            (sink("kind = \"http\""), "needs url"),
            (sink("kind = \"http\"\nurl = \"logs.example.com\""), "url"),
            (
                sink("kind = \"http\"\nurl = \"ftp://logs.example.com\""),
                "url",
            ),
            (
                sink("kind = \"http\"\nurl = \"http://u:p@logs.example.com\""),
                "user name",
            ),
            (sink("kind = \"tcp\""), "needs address"),
            (sink("kind = \"udp\"\naddress = \"nohost\""), "host:port"),
            (sink("kind = \"udp\"\naddress = \"h:0\""), "host:port"),
            (sink("kind = \"tcp\"\naddress = \"h:99999\""), "host:port"),
            (
                sink("kind = \"syslog\"\naddress = \"h:514\"\nfacility = \"local9\""),
                "facility",
            ),
            (
                sink("kind = \"tcp\"\naddress = \"h:1\"\nurl = \"http://x/\""),
                "url is only for",
            ),
            (
                sink("kind = \"udp\"\naddress = \"h:1\"\nformat = \"ndjson\""),
                "format is only for",
            ),
            (
                sink("kind = \"tcp\"\naddress = \"h:1\"\ntransport = \"tcp\""),
                "transport is only for",
            ),
            (
                sink("kind = \"http\"\nurl = \"http://x/\"\naddress = \"h:1\""),
                "takes url",
            ),
            (
                sink("kind = \"http\"\nurl = \"http://x/\"\nformat = \"xml\""),
                "unknown variant",
            ),
            (
                sink("kind = \"udp\"\naddress = \"h:1\"\nsample = 1.5"),
                "sample",
            ),
            (
                sink("kind = \"udp\"\naddress = \"h:1\"\nsample = -0.1"),
                "sample",
            ),
            (
                sink("kind = \"udp\"\naddress = \"h:1\"\nsample = nan"),
                "sample",
            ),
            (
                sink("kind = \"udp\"\naddress = \"h:1\"\nroutes = [\"nope\"]"),
                "names unknown route",
            ),
            (
                sink("kind = \"udp\"\naddress = \"h:1\"\nqueue_max = 0"),
                "queue_max",
            ),
            (
                sink("kind = \"http\"\nurl = \"http://x/\"\nbatch_max = 0"),
                "batch_max",
            ),
            (
                sink("kind = \"http\"\nurl = \"http://x/\"\nflush_ms = 1"),
                "flush_ms",
            ),
            (
                sink("kind = \"http\"\nurl = \"http://x/\"\nheaders = { host = \"v\" }"),
                "set by the gateway",
            ),
            (
                sink("kind = \"http\"\nurl = \"http://x/\"\nheaders = { \"a b\" = \"v\" }"),
                "not a header name",
            ),
            (
                sink(
                    "kind = \"http\"\nurl = \"http://x/\"\nheaders = { a = \"v\" }\nheader_files = { A = \"/f\" }",
                ),
                "both headers and header_files",
            ),
            (
                sink(
                    "kind = \"http\"\nurl = \"http://x/\"\nheader_files = { authorization = \"secret:LOGS\" }",
                ),
                "add LOGS to [secrets.env]",
            ),
            (
                "[[log_sink]]\nname = \"bad name\"\nkind = \"udp\"\naddress = \"h:1\"".into(),
                "name must be",
            ),
            (
                format!("{0}\n{0}", sink("kind = \"udp\"\naddress = \"h:1\"")),
                "listed twice",
            ),
        ] {
            let e = with(&bad).unwrap_err().0;
            assert!(e.contains(says), "{bad}\n=> {e}");
        }
        let many: String = (0..=MAX_LOG_SINKS)
            .map(|i| format!("[[log_sink]]\nname = \"s{i}\"\nkind = \"udp\"\naddress = \"h:1\"\n"))
            .collect();
        assert!(with(&many).unwrap_err().0.contains("at most"));
    }

    #[test]
    fn checks_acme_settings() {
        let with = |acme: &str| {
            base().replace(
                "listen = \"127.0.0.1:8080\"\n",
                &format!(
                    "listen = \"127.0.0.1:8080\"\n\n[server.tls]\nlisten = \"127.0.0.1:8443\"\n\n[server.tls.acme]\n{acme}\n"
                ),
            )
        };
        let good = "domains = [\"api.example.com\"]\ncache_dir = \"/var/lib/dwarpal\"\nterms_agreed = true";
        let cfg = Config::from_toml(&with(good)).unwrap();
        let acme = cfg.server.tls.unwrap().acme.unwrap();
        assert_eq!(acme.directory, LETS_ENCRYPT);
        for (acme, want) in [
            (
                "domains = [\"api.example.com\"]\ncache_dir = \"/x\"",
                "terms_agreed must be true",
            ),
            (
                "domains = []\ncache_dir = \"/x\"\nterms_agreed = true",
                "at least one name",
            ),
            (
                "domains = [\"*.example.com\"]\ncache_dir = \"/x\"\nterms_agreed = true",
                "needs challenge = \"dns-01\"",
            ),
            (
                "domains = [\"localhost\"]\ncache_dir = \"/x\"\nterms_agreed = true",
                "not a DNS name",
            ),
            (
                "domains = [\"a.example\"]\ncache_dir = \"\"\nterms_agreed = true",
                "needs cache_dir",
            ),
            (
                "domains = [\"a.example\"]\ncache_dir = \"/x\"\nterms_agreed = true\ndirectory = \"http://ca\"",
                "https://",
            ),
            (
                "domains = [\"a.example\"]\ncache_dir = \"/x\"\nterms_agreed = true\ncontact = [\"mailto:a@b.c\"]",
                "not an email",
            ),
        ] {
            let e = Config::from_toml(&with(acme)).unwrap_err();
            assert!(e.0.contains(want), "{want}: {e}");
        }
        // Files and ACME together are refused; both engines take ACME.
        let both = with(good).replace(
            "listen = \"127.0.0.1:8443\"\n",
            "listen = \"127.0.0.1:8443\"\ncert_file = \"c\"\nkey_file = \"k\"\n",
        );
        assert!(Config::from_toml(&both).unwrap_err().0.contains("not both"));
        let pingora = with(good).replace("[server.tls]", "engine = \"pingora\"\n\n[server.tls]");
        assert!(Config::from_toml(&pingora).is_ok());
        // Neither is refused too.
        let neither = with(good).replace("[server.tls.acme]", "[unused]");
        assert!(Config::from_toml(&neither).is_err());
    }

    #[test]
    fn rejects_unknown_upstream() {
        let text = base().replace("upstream = \"users\"\nauth", "upstream = \"nope\"\nauth");
        let e = Config::from_toml(&text).unwrap_err();
        assert!(e.0.contains("unknown upstream"), "{e}");
    }

    #[test]
    fn rejects_plain_key_instead_of_hash() {
        let text = base().replace(HASH, "secret");
        assert!(Config::from_toml(&text).unwrap_err().0.contains("64 hex"));
    }

    #[test]
    fn rejects_api_key_route_without_keys() {
        let text = base().split("[[api_key]]").next().unwrap().to_string();
        assert!(
            Config::from_toml(&text)
                .unwrap_err()
                .0
                .contains("no [[api_key]]")
        );
    }

    #[test]
    fn rejects_unknown_fields() {
        let text = base().replace("[server]", "[server]\nlisten_port = 1");
        assert!(Config::from_toml(&text).is_err());
    }

    #[test]
    fn rejects_bad_targets_and_limits() {
        let t = base().replace("127.0.0.1:3000", "localhost");
        assert!(Config::from_toml(&t).unwrap_err().0.contains("host:port"));
        let t = base().replace("burst = 10", "burst = 0");
        assert!(Config::from_toml(&t).unwrap_err().0.contains("burst"));
    }

    #[test]
    fn balance_settings_are_checked() {
        let up = |extra: &str| {
            base().replace(
                "targets = [\"127.0.0.1:3000\"]",
                &format!("targets = [\"127.0.0.1:3000\", \"127.0.0.1:3001\"]\n{extra}"),
            )
        };
        let cfg = Config::from_toml(&up(
            "balance = \"hash\"\nhash_on = \"cookie:sid\"\nweights = [3, 1]",
        ))
        .unwrap();
        assert_eq!(cfg.upstreams[0].balance, Balance::Hash);
        assert_eq!(cfg.upstreams[0].weights, vec![3, 1]);
        let again = Config::from_toml(&cfg.to_toml().unwrap()).unwrap();
        assert_eq!(cfg, again);
        assert!(Config::from_toml(&up("balance = \"least_connections\"")).is_ok());
        let cb = Config::from_toml(&up("circuit_breaker = { failures = 3 }")).unwrap();
        let cb = cb.upstreams[0].circuit_breaker.clone().unwrap();
        assert_eq!(
            (cb.failures, cb.open_secs, cb.max_open_percent),
            (3, 30, 50)
        );
        assert_eq!(cb.failure_statuses, vec![502, 503, 504]);
        for (extra, says) in [
            ("weights = [1]", "one per target"),
            ("weights = [0, 1]", "1 to 1000"),
            ("weights = [1, 1001]", "1 to 1000"),
            ("hash_on = \"path\"", "only for balance"),
            ("balance = \"hash\"\nhash_on = \"ip\"", "hash_on 'ip'"),
            ("balance = \"random\"", "balance"),
            ("circuit_breaker = { failures = 0 }", "failures must be"),
            ("circuit_breaker = { open_secs = 0 }", "open_secs must be"),
            (
                "circuit_breaker = { failure_statuses = [99] }",
                "failure_statuses",
            ),
            (
                "circuit_breaker = { max_open_percent = 0 }",
                "max_open_percent",
            ),
            ("circuit_breaker = { trips = 1 }", "unknown field"),
        ] {
            let e = Config::from_toml(&up(extra)).unwrap_err().0;
            assert!(e.contains(says), "{extra}: {e}");
        }
    }

    #[test]
    fn canary_and_mirror_are_checked() {
        let with = |route_extra: &str| {
            format!(
                "{}\n[[upstream]]\nname = \"v2\"\ntargets = [\"127.0.0.1:3001\"]\n",
                base()
            )
            .replacen(
                "upstream = \"users\"\n",
                &format!("upstream = \"users\"\n{route_extra}\n"),
                1,
            )
        };
        let ok = with(
            "canary = { upstream = \"v2\", percent = 10, header = \"x-canary\", sticky_on = \"cookie:sid\" }",
        );
        let cfg = Config::from_toml(&ok).unwrap();
        assert!(cfg.routes.iter().any(|r| r.canary.is_some()), "{ok}");
        assert_eq!(Config::from_toml(&cfg.to_toml().unwrap()).unwrap(), cfg);
        let i = Config::from_toml(&with("idempotency = {}")).unwrap();
        let i = i
            .routes
            .iter()
            .find_map(|r| r.idempotency.as_ref())
            .unwrap();
        assert_eq!(i.header, "idempotency-key");
        assert_eq!(i.methods, ["POST", "PATCH"]);
        assert_eq!(
            (i.ttl_secs, i.required, i.max_body_bytes),
            (86_400, false, 1 << 20)
        );
        let m = Config::from_toml(&with("mirror = { upstream = \"v2\" }")).unwrap();
        assert_eq!(
            m.routes
                .iter()
                .find_map(|r| r.mirror.as_ref())
                .unwrap()
                .percent,
            100
        );
        for (extra, says) in [
            (
                "canary = { upstream = \"nope\", percent = 1 }",
                "unknown upstream 'nope'",
            ),
            (
                "canary = { upstream = \"users\", percent = 1 }",
                "own upstream",
            ),
            ("canary = { upstream = \"v2\", percent = 101 }", "0 to 100"),
            (
                "canary = { upstream = \"v2\", percent = 1, header = \"a b\" }",
                "not a header name",
            ),
            (
                "canary = { upstream = \"v2\", percent = 1, sticky_on = \"ip\" }",
                "sticky_on 'ip'",
            ),
            (
                "mirror = { upstream = \"nope\" }",
                "unknown upstream 'nope'",
            ),
            ("mirror = { upstream = \"users\" }", "real traffic"),
            ("mirror = { upstream = \"v2\", percent = 0 }", "1 to 100"),
            ("idempotency = { header = \"a b\" }", "not a header name"),
            ("idempotency = { methods = [] }", "upper-case"),
            ("idempotency = { methods = [\"post\"] }", "upper-case"),
            ("idempotency = { ttl_secs = 0 }", "ttl_secs"),
            ("idempotency = { max_body_bytes = 0 }", "max_body_bytes"),
        ] {
            let e = Config::from_toml(&with(extra)).unwrap_err().0;
            assert!(e.contains(says), "{extra}: {e}");
        }
    }

    #[test]
    fn shutdown_settings_have_short_defaults() {
        let cfg = Config::from_toml(&base()).unwrap();
        assert_eq!(cfg.server.grace_period_secs, 0);
        assert_eq!(cfg.server.shutdown_timeout_secs, 5);
        assert!(cfg.server.access_log);
        assert!(cfg.server.work_stealing);
        let t = base().replace(
            "[server]\n",
            "[server]\ngrace_period_secs = 3\nshutdown_timeout_secs = 20\n",
        );
        let cfg = Config::from_toml(&t).unwrap();
        assert_eq!(cfg.server.grace_period_secs, 3);
        assert_eq!(cfg.server.shutdown_timeout_secs, 20);
        let t = base().replace("[server]\n", "[server]\ngrace_period_secs = 99999\n");
        assert!(Config::from_toml(&t).unwrap_err().0.contains("at most"));
    }

    #[test]
    fn round_trips_through_toml() {
        let cfg = Config::from_toml(&base()).unwrap();
        let again = Config::from_toml(&cfg.to_toml().unwrap()).unwrap();
        assert_eq!(cfg, again);
    }

    #[test]
    fn admin_section_is_checked() {
        let ok = format!(
            "{}\n[admin]\nlisten = \"127.0.0.1:9901\"\ntoken_sha256 = \"{HASH}\"\n",
            base()
        );
        assert!(Config::from_toml(&ok).unwrap().admin.is_some());
        let remote = ok.replace("127.0.0.1:9901", "0.0.0.0:9901");
        assert!(
            Config::from_toml(&remote)
                .unwrap_err()
                .0
                .contains("loopback")
        );
        let allowed = remote.replace("[admin]\n", "[admin]\nallow_remote = true\n");
        let cfg = Config::from_toml(&allowed).unwrap();
        assert!(cfg.admin.as_ref().unwrap().allow_remote);
        assert_eq!(Config::from_toml(&cfg.to_toml().unwrap()).unwrap(), cfg);
        let v6 = ok.replace("127.0.0.1:9901", "[::1]:9901");
        assert!(Config::from_toml(&v6).is_ok());
        let same = ok.replace("127.0.0.1:9901", "127.0.0.1:8080");
        assert!(Config::from_toml(&same).unwrap_err().0.contains("differ"));
        let bad = ok.replace(
            &format!("token_sha256 = \"{HASH}\""),
            "token_sha256 = \"x\"",
        );
        assert!(
            Config::from_toml(&bad)
                .unwrap_err()
                .0
                .contains("admin.token_sha256")
        );
    }

    #[test]
    fn names_must_be_url_safe() {
        let t = base().replace("name = \"alice\"", "name = \"al ice\"");
        assert!(
            Config::from_toml(&t)
                .unwrap_err()
                .0
                .contains("letters, digits")
        );
    }

    #[test]
    fn tls_needs_sni() {
        let t = base().replace(
            "targets = [\"127.0.0.1:3000\"]",
            "targets = [\"127.0.0.1:3000\"]\ntls = true",
        );
        assert!(Config::from_toml(&t).unwrap_err().0.contains("sni"));
    }

    #[test]
    fn discovery_and_kubernetes_parts() {
        let disc = |extra: &str| {
            Config::from_toml(&format!(
                "[server]\nlisten = \"127.0.0.1:8080\"\n[[upstream]]\nname = \"u\"\ntargets = []\n{extra}\n[[route]]\nname = \"r\"\npath_prefix = \"/\"\nupstream = \"u\"\n"
            ))
        };
        assert!(disc("").is_err(), "no targets and no discovery");
        disc("[upstream.discovery]\nkind = \"kubernetes\"\nservice = \"orders\"\nport = \"http\"")
            .unwrap();
        disc("[upstream.discovery]\nkind = \"consul\"\nservice = \"orders\"\ntag = \"v2\"")
            .unwrap();
        disc(
            "[upstream.discovery]\nkind = \"dns_srv\"\nservice = \"_http._tcp.orders.example.com\"",
        )
        .unwrap();
        assert!(disc("[upstream.discovery]\nkind = \"kubernetes\"\nservice = \"Orders\"").is_err());
        assert!(
            disc("[upstream.discovery]\nkind = \"consul\"\nservice = \"a\"\naddress = \"ftp://x\"")
                .is_err()
        );
        assert!(
            disc("[upstream.discovery]\nkind = \"dns_srv\"\nservice = \"a\"\nrefresh_secs = 0")
                .is_err()
        );
        assert!(disc("[upstream.discovery]\nkind = \"etcd\"\nservice = \"a\"").is_err());

        // The k8s. prefix is kept for parts made from Kubernetes.
        let text = base().replace(
            "name = \"users\"\npath_prefix",
            "name = \"k8s.users\"\npath_prefix",
        );
        assert!(Config::from_toml(&text).is_err());

        let mut cfg = Config::from_toml(&base()).unwrap();
        let mut u = cfg.upstreams[0].clone();
        u.name = "k8s.svc".into();
        u.kubernetes = Some("Service a/b".into());
        cfg.upstreams.push(u);
        let mut r = cfg.routes[0].clone();
        r.name = "k8s.r".into();
        r.path_prefix = "/k".into();
        r.upstream = "k8s.svc".into();
        r.kubernetes = Some("HTTPRoute a/b".into());
        cfg.routes.push(r);
        cfg.validate().unwrap();
        let text = cfg.to_toml().unwrap();
        assert!(!text.contains("k8s."), "made parts stay out of the file");
        // A file route may not lean on a made upstream.
        let mut bad = cfg.clone();
        bad.routes[0].upstream = "k8s.svc".into();
        assert!(bad.validate().is_err());
        // A fleet's config keeps this gateway's made parts.
        let fleet = Config::from_toml(&base()).unwrap().with_local_parts(&cfg);
        assert_eq!(fleet.routes.len(), 2);
        assert_eq!(fleet.upstreams.len(), 2);

        let k = |extra: &str| Config::from_toml(&format!("{}\n[kubernetes]\n{extra}\n", base()));
        k("gateway_class = \"dwarpal\"").unwrap();
        assert!(k("sync_secs = 0").is_err());
        assert!(k("gateway_class = \"Bad Name\"").is_err());
        assert!(k("api_url = \"not a url\"").is_err());
    }
}
