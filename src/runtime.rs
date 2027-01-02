// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Live gateway state that can be swapped without a restart.
//!
//! A `Runtime` is everything built from one config: the router, the key
//! store and a load balancer per upstream. Each request takes one `Arc` to
//! the current runtime when it starts, so a reload never changes the rules
//! halfway through a request.

use crate::auth::KeyStore;
use crate::balance::Balancer;
use crate::config::{Config, ConfigError};
use crate::llm::Llm;
use crate::plugins::Plugins;
use crate::ratelimit::RateLimiter;
use crate::router::Router;
use crate::stats::Stats;
use arc_swap::ArcSwap;
use async_trait::async_trait;
use pingora::lb::health_check::{HttpHealthCheck, TcpHealthCheck};
use pingora::server::ShutdownWatch;
use pingora::services::background::BackgroundService;
use std::collections::HashMap;
use std::collections::HashSet;
use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Most distinct rate-limit buckets kept in memory before idle ones are dropped.
const MAX_BUCKETS: usize = 100_000;

pub struct Runtime {
    pub cfg: Config,
    pub router: Router,
    pub keys: KeyStore,
    /// JWT checks for `auth = "jwt"` routes.
    pub jwt: crate::jwt::Verifier,
    /// Clients known by certificate, for `auth = "mtls"` routes.
    pub client_certs: crate::auth::CertStore,
    /// Users and passwords for `auth = "basic"` routes. Shared with the
    /// previous runtime while the users are unchanged, so a reload (DNS
    /// refresh, key edit, certificate renewal, cluster sync) keeps the
    /// cache of checked passwords.
    pub basic: Arc<crate::auth::BasicStore>,
    /// Key ids and secrets for `auth = "hmac"` routes. The replay cache is
    /// in [`Shared`], so it outlives reloads.
    pub hmac: crate::hmacauth::Store,
    /// What terminates each route (its `[route.terminate]` or
    /// `[maintenance]`), by route index; `None` for a route that passes.
    pub terminate: Vec<Option<Arc<crate::terminate::Terminator>>>,
    /// The bypass header names kept from every upstream (every route's
    /// and `[maintenance]`'s), whether or not a route is terminated now.
    pub bypass_headers: Box<[String]>,
    /// Each route's bot rules, by route index; `None` for a route without
    /// any.
    pub bots: Vec<Option<crate::bots::Bots>>,
    /// Every `[[ext_auth]]` service, in config order.
    pub ext_auth: Vec<Arc<crate::extauth::Service>>,
    /// Each route's ext_auth service, by route index; `None` for a route
    /// without `auth = "ext"`.
    pub route_ext_auth: Vec<Option<Arc<crate::extauth::Service>>>,
    /// Every `[[oauth_introspection]]` endpoint, in config order.
    pub oauth_introspection: Vec<Arc<crate::introspect::Service>>,
    /// Each route's introspection endpoint, by route index; `None` for a
    /// route without `auth = "oauth"`.
    pub route_oauth: Vec<Option<Arc<crate::introspect::Service>>>,
    /// Signing secrets, by upstream name.
    pub signers: HashMap<String, Arc<Vec<u8>>>,
    pub balancers: HashMap<String, Arc<Balancer>>,
    /// LLM token limits and provider routing, when `[llm]` is set. Token
    /// buckets and counts carry over from the previous runtime on reload.
    pub llm: Option<Llm>,
    /// WebAssembly plugins, compiled from their files when this runtime
    /// was built.
    pub plugins: Arc<Plugins>,
    /// Each route's client address lists, by route index; `None` for a
    /// route without lists.
    pub ip_rules: Vec<Option<crate::iplist::IpRules>>,
    /// Each route's request shaping, by route index; `None` for a route
    /// without any.
    pub shapes: Vec<Option<crate::shaping::Shape>>,
    /// Each route's query and JSON body transforms (`None`: it has none).
    pub transforms: Vec<Option<crate::transform::Transform>>,
    /// Each route's OpenAPI check, by route index; `None` for a route
    /// without one.
    pub openapi: Vec<Option<crate::openapi::Validator>>,
    /// Every `[[openapi]]` spec, compiled.
    pub openapi_specs: Vec<Arc<crate::openapi::Spec>>,
    /// Each route's JSON to gRPC transcoding, by route index.
    pub grpc_json: Vec<Option<Arc<crate::grpc_json::Transcoder>>>,
    /// Clients that attack detection never reports.
    pub attack_ignore: Vec<crate::iplist::Block>,
    /// The global and project policies, with templates applied.
    pub policy: crate::policy::Resolved,
    /// Each route's rate limit, its own or its policy's, by route index.
    pub route_limits: Vec<Option<crate::config::RateLimitConfig>>,
    /// Attack detection settings outside any project; `None` when off.
    attacks_global: Option<crate::config::AttacksConfig>,
    /// Attack detection settings by project index; `None` when off.
    attacks_projects: Vec<Option<crate::config::AttacksConfig>>,
    /// `server.trusted_proxies`, parsed. Empty: the peer is the client.
    pub trusted_proxies: Vec<crate::iplist::Block>,
    /// `[[log_sink]]`s, each with its queue and sender thread. A sink whose
    /// settings are unchanged keeps its thread across reloads; the others
    /// end when the last runtime holding them is dropped.
    pub log_sinks: crate::logship::Sinks,
}

impl fmt::Debug for Runtime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Runtime")
            .field("cfg", &self.cfg)
            .finish_non_exhaustive()
    }
}

impl Runtime {
    /// The attack detection settings for a request on this route, or on
    /// no route; `None` when detection is off there.
    pub fn attacks_for(&self, route: Option<usize>) -> Option<&crate::config::AttacksConfig> {
        match route.and_then(|r| self.policy.project_of(r)) {
            Some(p) => self.attacks_projects.get(p).and_then(|a| a.as_ref()),
            None => self.attacks_global.as_ref(),
        }
    }

    /// Whether attack detection is on for any route.
    pub fn attacks_anywhere(&self) -> bool {
        self.policy.attacks_anywhere()
    }

    /// Builds a runtime from a validated config. Resolves upstream host
    /// names, so it can fail on DNS.
    pub fn build(cfg: Config) -> std::io::Result<Runtime> {
        Runtime::build_reusing(cfg, None).map(|(rt, _)| rt)
    }

    /// Builds a runtime, reusing `previous`'s load balancer for every
    /// upstream whose config is unchanged: it keeps its health state and
    /// needs no DNS lookup or new check. Returns the runtime and the load
    /// balancers that are new and have health checks turned on.
    ///
    /// Name lookups block, so call this off the async threads.
    pub fn build_reusing(
        cfg: Config,
        previous: Option<&Runtime>,
    ) -> std::io::Result<(Runtime, Vec<Arc<Balancer>>)> {
        Runtime::build_renewing(cfg, previous, &HashSet::new())
    }

    /// Like [`Runtime::build_reusing`], but the upstreams named in `renew`
    /// get a new balancer, with their names looked up again, even if their
    /// config is unchanged.
    pub fn build_renewing(
        cfg: Config,
        previous: Option<&Runtime>,
        renew: &HashSet<String>,
    ) -> std::io::Result<(Runtime, Vec<Arc<Balancer>>)> {
        crate::discovery::set_kubernetes(cfg.kubernetes.clone());
        let mut balancers = HashMap::new();
        let mut fresh = Vec::new();
        for u in &cfg.upstreams {
            let reused = previous.filter(|_| !renew.contains(&u.name)).and_then(|p| {
                (p.cfg.upstream(&u.name) == Some(u))
                    .then(|| p.balancers.get(&u.name).cloned())
                    .flatten()
            });
            let lb = match reused {
                Some(lb) => lb,
                None => {
                    let check = (u.health_check_interval_secs > 0).then(|| health_check(u));
                    let lb = Balancer::new(u, check)?;
                    let lb = Arc::new(lb);
                    if u.health_check_interval_secs > 0 {
                        fresh.push(Arc::clone(&lb));
                    }
                    lb
                }
            };
            balancers.insert(u.name.clone(), lb);
        }
        let llm = (cfg.llm.is_some() || cfg.mcp.is_some()).then(|| {
            Llm::build(
                cfg.llm.as_ref(),
                cfg.mcp.as_ref(),
                previous.and_then(|p| p.llm.as_ref()),
            )
        });
        let mut signers = HashMap::new();
        for u in &cfg.upstreams {
            if let Some(path) = &u.sign_secret_file {
                signers.insert(u.name.clone(), Arc::new(crate::signing::load_secret(path)?));
            }
        }
        let plugins = Arc::new(Plugins::load(&cfg.plugins).map_err(std::io::Error::other)?);
        let policy = crate::policy::Resolved::new(&cfg);
        let ip_rules = (0..cfg.routes.len())
            .map(|i| {
                let p = policy.for_route(i);
                crate::iplist::IpRules::new(&p.allow_ips, &p.deny_ips)
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(std::io::Error::other)?;
        let shapes = cfg
            .routes
            .iter()
            .map(crate::shaping::Shape::build)
            .collect::<Result<Vec<_>, _>>()
            .map_err(std::io::Error::other)?;
        let transforms = cfg
            .routes
            .iter()
            .map(crate::transform::Transform::build)
            .collect::<Result<Vec<_>, _>>()
            .map_err(std::io::Error::other)?;
        let crate::openapi::Built {
            specs: openapi_specs,
            routes: openapi,
        } = crate::openapi::build(&cfg.openapi, &cfg.routes).map_err(std::io::Error::other)?;
        let grpc_json = crate::grpc_json::build_all(&cfg.routes).map_err(std::io::Error::other)?;
        let (ext_auth, route_ext_auth) =
            crate::extauth::build_all(&cfg, previous.map_or(&[][..], |p| &p.ext_auth))?;
        let (oauth_introspection, route_oauth) = crate::introspect::build_all(
            &cfg,
            previous.map_or(&[][..], |p| &p.oauth_introspection),
        )?;
        let route_limits = (0..cfg.routes.len())
            .map(|i| policy.for_route(i).rate_limit)
            .collect();
        let detector =
            |e: &crate::policy::Effective| e.attacks.enabled.then(|| e.detector_config(&cfg));
        let attacks_global = detector(&policy.global);
        let attacks_projects = policy.projects.iter().map(detector).collect();
        let attack_ignore = cfg
            .policy
            .as_ref()
            .map(|p| {
                p.attacks
                    .ignore_ips
                    .iter()
                    .map(|b| crate::iplist::Block::parse(b))
                    .collect()
            })
            .unwrap_or(Ok(Vec::new()))
            .map_err(std::io::Error::other)?;
        let trusted_proxies = cfg
            .server
            .trusted_proxies
            .iter()
            .map(|p| crate::iplist::Block::parse(p))
            .collect::<Result<Vec<_>, _>>()
            .map_err(std::io::Error::other)?;
        let hmac = crate::hmacauth::Store::new(&cfg.hmac_credentials, cfg.hmac_auth.as_ref())?;
        let terminate = crate::terminate::build_all(&cfg.routes, cfg.maintenance.as_ref())?;
        let bypass_headers =
            crate::terminate::bypass_headers(&cfg.routes, cfg.maintenance.as_ref());
        let bots = cfg
            .routes
            .iter()
            .map(|r| match &r.bots {
                Some(b) => crate::bots::Bots::build(b)
                    .map_err(|e| std::io::Error::other(format!("route '{}' {e}", r.name))),
                None => Ok(None),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let log_sinks = crate::logship::Sinks::build(
            &cfg.log_sinks,
            &cfg.routes,
            previous.map(|p| &p.log_sinks),
        )?;
        let rt = Runtime {
            hmac,
            terminate,
            bypass_headers,
            bots,
            ext_auth,
            route_ext_auth,
            oauth_introspection,
            route_oauth,
            log_sinks,
            ip_rules,
            shapes,
            transforms,
            openapi,
            openapi_specs,
            grpc_json,
            attack_ignore,
            policy,
            route_limits,
            attacks_global,
            attacks_projects,
            trusted_proxies,
            llm,
            plugins,
            router: Router::new(&cfg.routes),
            keys: KeyStore::new(&cfg.api_keys),
            jwt: crate::jwt::Verifier::new(&cfg.jwt_issuers)?,
            client_certs: crate::auth::CertStore::new(&cfg.client_certs),
            basic: previous
                .filter(|p| p.cfg.basic_auth_users == cfg.basic_auth_users)
                .map_or_else(
                    || Arc::new(crate::auth::BasicStore::new(&cfg.basic_auth_users)),
                    |p| Arc::clone(&p.basic),
                ),
            signers,
            balancers,
            cfg,
        };
        Ok((rt, fresh))
    }

    /// Target health per upstream, for the dashboard.
    pub fn health(&self) -> Vec<UpstreamHealth> {
        self.cfg
            .upstreams
            .iter()
            .map(|u| {
                let targets = self
                    .balancers
                    .get(&u.name)
                    .map(|lb| {
                        let open = lb.open_targets();
                        lb.backends()
                            .get_backend()
                            .iter()
                            .map(|b| TargetHealth {
                                address: b.addr.to_string(),
                                healthy: lb.backends().ready(b),
                                circuit_open: b.addr.as_inet().is_some_and(|a| open.contains(a)),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                UpstreamHealth {
                    upstream: u.name.clone(),
                    checks_enabled: u.health_check_interval_secs > 0,
                    targets,
                }
            })
            .collect()
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TargetHealth {
    pub address: String,
    pub healthy: bool,
    /// The circuit breaker has the target out for now.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub circuit_open: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct UpstreamHealth {
    pub upstream: String,
    pub checks_enabled: bool,
    pub targets: Vec<TargetHealth>,
}

/// Why a config change was not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyError {
    /// The new config is not valid.
    Invalid(String),
    /// The change needs a restart (listen addresses).
    NeedsRestart(String),
    /// Reading, writing or resolving failed.
    Io(String),
    /// The config file was edited since the gateway last read or wrote it;
    /// saving would overwrite those edits.
    FileChanged(String),
    /// The caller's `If-Match` names an older config: someone else changed
    /// it since the caller read it.
    Conflict(String),
    /// The fleet refused the change: this site is a standby, another
    /// gateway changed the config first, or the store can't be reached.
    /// Carries the HTTP status and error code to answer with.
    Cluster(u16, &'static str, String),
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApplyError::Invalid(m)
            | ApplyError::NeedsRestart(m)
            | ApplyError::Io(m)
            | ApplyError::FileChanged(m)
            | ApplyError::Conflict(m)
            | ApplyError::Cluster(_, _, m) => f.write_str(m),
        }
    }
}

impl From<ConfigError> for ApplyError {
    fn from(e: ConfigError) -> Self {
        ApplyError::Invalid(e.0)
    }
}

/// An upstream's health check: HTTP when it names a path, TCP otherwise.
fn health_check(
    u: &crate::config::UpstreamConfig,
) -> Box<dyn pingora::lb::health_check::HealthCheck + Send + Sync> {
    let within = Duration::from_millis(u.health_check_timeout_ms);
    let (fail, pass) = (
        usize::from(u.health_check_failures),
        usize::from(u.health_check_successes),
    );
    if let Some(service) = &u.health_check_grpc_service {
        let host = u.health_check_host();
        let port = u
            .targets
            .first()
            .and_then(|t| t.rsplit_once(':'))
            .map(|(_, p)| p.to_string());
        return Box::new(crate::grpc::GrpcHealthCheck {
            service: service.clone(),
            tls: u.tls,
            sni: if u.sni.is_empty() {
                host.clone()
            } else {
                u.sni.clone()
            },
            authority: match port {
                Some(p) if u.health_check_host.is_none() && !host.contains(':') => {
                    format!("{host}:{p}")
                }
                _ => host,
            },
            timeout: within,
            consecutive_failure: fail,
            consecutive_success: pass,
        });
    }
    let Some(path) = &u.health_check_path else {
        let mut c = TcpHealthCheck::new();
        c.peer_template.options.connection_timeout = Some(within);
        c.consecutive_failure = fail;
        c.consecutive_success = pass;
        return c;
    };
    let host = u.health_check_host();
    let mut c = HttpHealthCheck::new(&host, u.tls);
    if u.tls {
        c.peer_template.sni = u.sni.clone();
    }
    c.peer_template.options.connection_timeout = Some(within);
    c.peer_template.options.total_connection_timeout = Some(within);
    c.peer_template.options.read_timeout = Some(within);
    if u.http2 {
        // HTTP/2 only, cleartext or by ALPN, as the proxy connects.
        c.peer_template.options.set_http_version(2, 2);
    }
    c.consecutive_failure = fail;
    c.consecutive_success = pass;
    // The path and host were checked when the config loaded.
    if let Ok(req) = pingora::http::RequestHeader::build("GET", path.as_bytes(), None) {
        c.req = req;
        let _ = c.req.insert_header("host", host.as_str());
        let _ = c.req.insert_header("user-agent", "dwarpal-health-check");
    }
    c.validator = Some(Box::new(|resp| {
        if (200..400).contains(&resp.status.as_u16()) {
            Ok(())
        } else {
            pingora::Error::e_explain(
                pingora::ErrorType::CustomCode("health check status", resp.status.as_u16()),
                "the health check did not answer 2xx or 3xx",
            )
        }
    }));
    Box::new(c)
}

/// Longest wait for the first health check of new upstreams before a change
/// goes live anyway; targets not yet checked count as healthy.
const FIRST_CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// Runs one health check on each load balancer, all at once.
async fn check_now(lbs: Vec<Arc<Balancer>>) {
    if lbs.is_empty() {
        return;
    }
    let mut set = tokio::task::JoinSet::new();
    for lb in lbs {
        set.spawn(async move { lb.backends().run_health_check(true).await });
    }
    let all = async { while set.join_next().await.is_some() {} };
    // On a timeout the set is dropped, which cancels the checks still going.
    let _ = tokio::time::timeout(FIRST_CHECK_TIMEOUT, all).await;
}

pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).into()
}

/// State shared by the proxy, the admin API and the health checker.
pub struct Shared {
    runtime: ArcSwap<Runtime>,
    pub limiter: RateLimiter,
    pub stats: Stats,
    /// Alert rules' state and recent alerts, for the dashboard.
    pub alerts: crate::alerts::Board,
    /// Reliability targets' budgets and recent warnings, for the dashboard.
    pub slo: crate::slo::Board,
    /// Attacks seen in the traffic, for email and the dashboard.
    pub attacks: crate::attacks::Detector,
    /// Idempotency keys and their answers, kept across reloads.
    pub idempotency: Arc<crate::idempotency::Store>,
    /// Signatures `auth = "hmac"` routes have accepted, against replay;
    /// kept across reloads.
    pub hmac_replay: crate::hmacauth::ReplayCache,
    /// The HTTP response cache, kept across reloads.
    pub cache: crate::cache::Store,
    /// Where admin changes are saved. `None` keeps changes in memory only.
    pub config_path: Option<PathBuf>,
    /// One config change at a time, so no change is lost.
    write_lock: tokio::sync::Mutex<()>,
    /// SHA-256 of the config file as the gateway last read or wrote it, so
    /// an admin change never overwrites edits made to the file by hand.
    /// `None` when there is no file or it could not be read.
    file_hash: std::sync::Mutex<Option<[u8; 32]>>,
    /// This gateway's fleet, when `[cluster]` is set: changes are passed
    /// to it before they go live.
    cluster: std::sync::OnceLock<Arc<crate::cluster::Cluster>>,
}

impl Shared {
    pub fn new(runtime: Runtime, config_path: Option<PathBuf>) -> Shared {
        let file_hash = config_path
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .map(|b| sha256(&b));
        Shared {
            runtime: ArcSwap::from_pointee(runtime),
            limiter: RateLimiter::new(MAX_BUCKETS),
            stats: Stats::new(),
            alerts: crate::alerts::Board::default(),
            slo: crate::slo::Board::default(),
            attacks: crate::attacks::Detector::default(),
            idempotency: Arc::new(crate::idempotency::Store::new()),
            hmac_replay: crate::hmacauth::ReplayCache::new(),
            cache: crate::cache::Store::new(),
            config_path,
            write_lock: tokio::sync::Mutex::new(()),
            file_hash: std::sync::Mutex::new(file_hash),
            cluster: std::sync::OnceLock::new(),
        }
    }

    /// Joins this gateway to a fleet. Only the first call counts.
    /// Idempotency keys are then shared through the site's store too.
    pub fn set_cluster(&self, c: Arc<crate::cluster::Cluster>) {
        if self.cluster.get().is_none() {
            self.idempotency.share_through(c.key_stores(4));
        }
        let _ = self.cluster.set(c);
    }

    pub fn cluster(&self) -> Option<&Arc<crate::cluster::Cluster>> {
        self.cluster.get()
    }

    pub fn current(&self) -> Arc<Runtime> {
        self.runtime.load_full()
    }

    fn known_hash(&self) -> Option<[u8; 32]> {
        *self.file_hash.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_known_hash(&self, h: Option<[u8; 32]>) {
        *self.file_hash.lock().unwrap_or_else(|e| e.into_inner()) = h;
    }

    /// Applies `change` to a copy of the current config. The result must
    /// validate, keep the same listen addresses and build; then it is saved
    /// to the config file and swapped in. On any error nothing changes.
    ///
    /// If the file was edited since the gateway last read or wrote it, the
    /// change is refused, so those edits are not lost: reload them first.
    pub async fn apply<F>(&self, change: F) -> Result<Arc<Runtime>, ApplyError>
    where
        F: FnOnce(&mut Config) -> Result<(), ApplyError>,
    {
        let _guard = self.write_lock.lock().await;
        if let Some(c) = self.cluster() {
            c.may_change()?;
        }
        if let Some(path) = &self.config_path {
            let on_disk = std::fs::read(path).ok().map(|b| sha256(&b));
            if on_disk.is_none() || on_disk != self.known_hash() {
                return Err(ApplyError::FileChanged(format!(
                    "{} was changed or removed outside the dashboard since it was \
                     last loaded; reload it first so those edits are not overwritten",
                    path.display()
                )));
            }
        }
        let mut cfg = self.current().cfg.clone();
        change(&mut cfg)?;
        let rt = self.prepare(cfg).await?;
        if let Some(c) = self.cluster() {
            c.publish(&rt.cfg).await?;
        }
        if let Some(path) = &self.config_path {
            let text = rt.cfg.to_toml()?;
            write_atomically(path, &text)
                .map_err(|e| ApplyError::Io(format!("cannot save {}: {e}", path.display())))?;
            self.set_known_hash(Some(sha256(text.as_bytes())));
        }
        Ok(self.go_live(rt))
    }

    /// Replaces the routes and upstreams made from Kubernetes objects with
    /// these. They are not written to the config file or shared with the
    /// fleet: each gateway makes its own from its cluster, so this works on
    /// a standby site too.
    pub async fn apply_kubernetes(
        &self,
        routes: Vec<crate::config::RouteConfig>,
        upstreams: Vec<crate::config::UpstreamConfig>,
    ) -> Result<Arc<Runtime>, ApplyError> {
        let _guard = self.write_lock.lock().await;
        let mut cfg = self.current().cfg.clone();
        cfg.routes.retain(|r| r.kubernetes.is_none());
        cfg.upstreams.retain(|u| u.kubernetes.is_none());
        cfg.upstreams.extend(upstreams);
        cfg.routes.extend(routes);
        let rt = self.prepare(cfg).await?;
        Ok(self.go_live(rt))
    }

    /// Builds the live config again, unchanged, so every part reads its
    /// secrets anew: after [`crate::secrets`] fetched changed values.
    pub async fn rebuild(&self) -> Result<Arc<Runtime>, ApplyError> {
        let _guard = self.write_lock.lock().await;
        let cfg = self.current().cfg.clone();
        let rt = self.prepare(cfg).await?;
        Ok(self.go_live(rt))
    }

    /// Re-reads the config file and applies it.
    pub async fn reload_from_file(&self) -> Result<Arc<Runtime>, ApplyError> {
        let _guard = self.write_lock.lock().await;
        if let Some(c) = self.cluster() {
            c.may_change()?;
        }
        let path = self.config_path.as_ref().ok_or_else(|| {
            ApplyError::Io("the gateway was started without a config file".into())
        })?;
        let bytes = std::fs::read(path)
            .map_err(|e| ApplyError::Io(format!("cannot read {}: {e}", path.display())))?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| ApplyError::Invalid(format!("{} is not UTF-8", path.display())))?;
        let mut cfg = Config::from_toml(text).map_err(|e| ApplyError::Invalid(e.0))?;
        // Routes made from Kubernetes are never in the file; keep them.
        let cur = self.current();
        if cur.cfg.has_kubernetes_parts() {
            cfg.upstreams.extend(
                cur.cfg
                    .upstreams
                    .iter()
                    .filter(|u| u.kubernetes.is_some())
                    .cloned(),
            );
            cfg.routes.extend(
                cur.cfg
                    .routes
                    .iter()
                    .filter(|r| r.kubernetes.is_some())
                    .cloned(),
            );
        }
        let rt = self.prepare(cfg).await?;
        if let Some(c) = self.cluster() {
            c.publish(&rt.cfg).await?;
        }
        self.set_known_hash(Some(sha256(&bytes)));
        Ok(self.go_live(rt))
    }

    /// Runs a config that came from the fleet, already merged with this
    /// gateway's own parts. `still_wanted` is asked under the write lock,
    /// so a config older than a change made here meanwhile is dropped.
    ///
    /// The config file is rewritten so the gateway starts with the fleet's
    /// config when the store is down, unless it was edited by hand since it
    /// was last read: then those edits are kept and the error says so,
    /// while the new config still goes live.
    pub async fn apply_from_fleet(
        &self,
        cfg: Config,
        still_wanted: impl FnOnce() -> bool,
    ) -> Result<Option<Arc<Runtime>>, ApplyError> {
        let _guard = self.write_lock.lock().await;
        if !still_wanted() {
            return Ok(None);
        }
        let rt = self.prepare(cfg).await?;
        let mut kept = None;
        if let Some(path) = &self.config_path {
            let on_disk = std::fs::read(path).ok().map(|b| sha256(&b));
            if on_disk.is_some() && on_disk == self.known_hash() {
                let text = rt.cfg.to_toml()?;
                write_atomically(path, &text)
                    .map_err(|e| ApplyError::Io(format!("cannot save {}: {e}", path.display())))?;
                self.set_known_hash(Some(sha256(text.as_bytes())));
            } else {
                kept = Some(path.display().to_string());
            }
        }
        let rt = self.go_live(rt);
        match kept {
            None => Ok(Some(rt)),
            Some(p) => Err(ApplyError::FileChanged(format!(
                "the fleet's config is live, but {p} was edited by hand, so it was not \
                 saved there; restart or reload to settle it"
            ))),
        }
    }

    /// Looks up again the target names of the upstreams `due` picks, and
    /// gives each whose addresses changed a new balancer, checked before it
    /// takes traffic. Returns the upstreams that changed, with their old
    /// and new addresses. A failed lookup keeps the addresses it had.
    pub async fn refresh_dns(
        &self,
        due: impl Fn(&crate::config::UpstreamConfig) -> bool,
    ) -> Vec<(String, Vec<SocketAddr>, Vec<SocketAddr>)> {
        let rt = self.current();
        let wanted: Vec<_> = rt
            .cfg
            .upstreams
            .iter()
            .filter(|u| refresh_every(u).is_some() && crate::balance::has_names(u) && due(u))
            .cloned()
            .collect();
        if wanted.is_empty() {
            return Vec::new();
        }
        let looked_up = {
            let rt = Arc::clone(&rt);
            tokio::task::spawn_blocking(move || {
                wanted
                    .into_iter()
                    .filter_map(|u| {
                        let now = match crate::balance::resolve(&u) {
                            Ok(t) if !t.is_empty() => t,
                            Ok(_) => return None,
                            Err(e) => {
                                log::warn!("upstream '{}': name lookup failed, keeping the addresses it had: {e}", u.name);
                                return None;
                            }
                        };
                        let before = rt.balancers.get(&u.name)?.addrs();
                        (before != now).then(|| {
                            let addrs = |v: &[(SocketAddr, u32)]| v.iter().map(|a| a.0).collect();
                            (u.name.clone(), addrs(&before), addrs(&now))
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default()
        };
        if looked_up.is_empty() {
            return Vec::new();
        }
        let _guard = self.write_lock.lock().await;
        let cur = self.current();
        if !Arc::ptr_eq(&cur, &rt) {
            // The config changed meanwhile; the next round looks again.
            return Vec::new();
        }
        let renew: HashSet<String> = looked_up.iter().map(|c| c.0.clone()).collect();
        let cfg = cur.cfg.clone();
        let built =
            tokio::task::spawn_blocking(move || Runtime::build_renewing(cfg, Some(&cur), &renew))
                .await;
        match built {
            Ok(Ok((new, fresh))) => {
                check_now(fresh).await;
                self.go_live(new);
                looked_up
            }
            Ok(Err(e)) => {
                log::warn!("cannot apply new upstream addresses: {e}");
                Vec::new()
            }
            Err(_) => Vec::new(),
        }
    }

    /// Checks and builds a new runtime without making it live.
    async fn prepare(&self, cfg: Config) -> Result<Runtime, ApplyError> {
        cfg.validate()?;
        let old = self.current();
        if cfg.server.listen != old.cfg.server.listen
            || cfg.admin.as_ref().map(|a| (&a.listen, &a.tls))
                != old.cfg.admin.as_ref().map(|a| (&a.listen, &a.tls))
            || cfg.metrics != old.cfg.metrics
            || cfg.portal.as_ref().map(|p| (&p.listen, &p.tls))
                != old.cfg.portal.as_ref().map(|p| (&p.listen, &p.tls))
        {
            return Err(ApplyError::NeedsRestart(
                "listen addresses changed; restart the gateway to apply them".into(),
            ));
        }
        if cfg.rate_limit_store != old.cfg.rate_limit_store {
            return Err(ApplyError::NeedsRestart(
                "rate_limit_store applies at start; restart the gateway to change it".into(),
            ));
        }
        if cfg.cluster != old.cfg.cluster {
            return Err(ApplyError::NeedsRestart(
                "cluster settings apply at start; restart the gateway to change them".into(),
            ));
        }
        if cfg.tracing != old.cfg.tracing {
            return Err(ApplyError::NeedsRestart(
                "tracing settings changed; restart the gateway to apply them".into(),
            ));
        }
        if cfg.server.threads != old.cfg.server.threads
            || cfg.server.work_stealing != old.cfg.server.work_stealing
            || cfg.server.engine != old.cfg.server.engine
            || cfg.server.tls != old.cfg.server.tls
        {
            return Err(ApplyError::NeedsRestart(
                "server.threads, server.work_stealing, server.engine and server.tls apply at start; restart the gateway to change them".into(),
            ));
        }
        // New or changed [secrets]: fetch them before the build that reads
        // them. If the build fails, the ones in use are put back.
        let undo = if cfg.secrets != old.cfg.secrets {
            let want = cfg.secrets.clone();
            let p = tokio::task::spawn_blocking(move || crate::secrets::load(want.as_ref()))
                .await
                .map_err(|e| ApplyError::Io(format!("secrets: {e}")))?
                .map_err(ApplyError::Invalid)?;
            Some(p)
        } else {
            None
        };
        // Name lookups block, so they run on a blocking thread.
        let built = tokio::task::spawn_blocking(move || Runtime::build_reusing(cfg, Some(&old)))
            .await
            .map_err(|e| ApplyError::Io(format!("build failed: {e}")))
            .and_then(|r| {
                r.map_err(|e| ApplyError::Io(format!("cannot build the new config: {e}")))
            });
        let (rt, fresh) = match built {
            Ok(b) => b,
            Err(e) => {
                if let Some(p) = undo {
                    crate::secrets::restore(p);
                }
                return Err(e);
            }
        };
        // Check new upstreams before going live, so a dead target is skipped
        // from the first request. Unchanged upstreams keep their health.
        check_now(fresh).await;
        Ok(rt)
    }

    fn go_live(&self, rt: Runtime) -> Arc<Runtime> {
        let rt = Arc::new(rt);
        self.runtime.store(Arc::clone(&rt));
        rt
    }
}

/// Writes a sibling temp file, then renames it over the target, so a crash
/// never leaves a half-written config.
///
/// The config holds the admin token hash and key hashes, so the new file
/// keeps the old file's permissions (owner-only, 0600, for a new file), and
/// a symlinked config is written through to its real file instead of being
/// replaced by a plain one. The data and the rename are flushed to disk.
fn write_atomically(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;

    let path = match std::fs::canonicalize(path) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => path.to_path_buf(),
        Err(e) => return Err(e),
    };
    let old_perms = std::fs::metadata(&path).ok().map(|m| m.permissions());

    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    // A stale temp file (or something planted at its name) is never reused.
    match std::fs::remove_file(&tmp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let result = (|| {
        let mut f = opts.open(&tmp)?;
        f.write_all(text.as_bytes())?;
        if let Some(p) = old_perms {
            f.set_permissions(p)?;
        }
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &path)?;
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            // Flush the rename itself; not every platform can open a directory.
            if let Ok(d) = std::fs::File::open(dir) {
                let _ = d.sync_all();
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Background service that runs each upstream's health check on its own
/// interval, against whichever runtime is current.
pub struct HealthChecker {
    pub shared: Arc<Shared>,
}

/// Health of each `(upstream, target)` as last reported, so only changes
/// are logged.
#[derive(Default)]
pub struct HealthLog {
    known: HashMap<(String, String), bool>,
}

impl HealthLog {
    /// Returns the targets whose health changed since the last call, as
    /// `(upstream, target, healthy)`. A target seen for the first time is
    /// reported only if it is down.
    pub fn changes(&mut self, health: &[UpstreamHealth]) -> Vec<(String, String, bool)> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for u in health.iter().filter(|u| u.checks_enabled) {
            for t in &u.targets {
                let key = (u.upstream.clone(), t.address.clone());
                let before = self.known.insert(key.clone(), t.healthy);
                if before.map_or(!t.healthy, |b| b != t.healthy) {
                    out.push((key.0.clone(), key.1.clone(), t.healthy));
                }
                seen.insert(key);
            }
        }
        self.known.retain(|k, _| seen.contains(k));
        out
    }
}

/// One JSON line on stdout, beside the access log.
fn log_health_change(upstream: &str, target: &str, healthy: bool) {
    use std::io::Write;
    let line = serde_json::json!({
        "ts": crate::access_log::now_rfc3339(),
        "kind": "upstream_health",
        "upstream": upstream,
        "target": target,
        "healthy": healthy,
    });
    let _ = writeln!(std::io::stdout().lock(), "{line}");
}

#[async_trait]
impl BackgroundService for HealthChecker {
    async fn start(&self, mut shutdown: ShutdownWatch) {
        let mut last: HashMap<String, Instant> = HashMap::new();
        let mut health_log = HealthLog::default();
        loop {
            let rt = self.shared.current();
            let now = Instant::now();
            for u in &rt.cfg.upstreams {
                if u.health_check_interval_secs == 0 {
                    continue;
                }
                let due = last.get(&u.name).is_none_or(|t| {
                    now.duration_since(*t) >= Duration::from_secs(u.health_check_interval_secs)
                });
                if due && let Some(lb) = rt.balancers.get(&u.name) {
                    lb.backends().run_health_check(true).await;
                    last.insert(u.name.clone(), Instant::now());
                }
            }
            for (upstream, target, healthy) in health_log.changes(&rt.health()) {
                log_health_change(&upstream, &target, healthy);
            }
            tokio::select! {
                _ = shutdown.changed() => return,
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
    }
}

/// How often an upstream's targets are looked up again: its discovery's
/// `refresh_secs`, else `dns_refresh_secs`; `None` for never.
fn refresh_every(u: &crate::config::UpstreamConfig) -> Option<Duration> {
    match &u.discovery {
        Some(d) => Some(Duration::from_secs(d.refresh_secs)),
        None => (u.dns_refresh_secs > 0).then(|| Duration::from_secs(u.dns_refresh_secs)),
    }
}

/// Background service that looks up upstream target names again every
/// `dns_refresh_secs`, so a backend that moves to a new address is followed
/// without a config change.
pub struct DnsRefresher {
    pub shared: Arc<Shared>,
}

/// One JSON line on stdout when an upstream's addresses change.
fn log_dns_change(upstream: &str, before: &[SocketAddr], after: &[SocketAddr]) {
    use std::io::Write;
    let s = |v: &[SocketAddr]| v.iter().map(|a| a.to_string()).collect::<Vec<_>>();
    let line = serde_json::json!({
        "ts": crate::access_log::now_rfc3339(),
        "kind": "upstream_dns",
        "upstream": upstream,
        "before": s(before),
        "after": s(after),
    });
    let _ = writeln!(std::io::stdout().lock(), "{line}");
}

#[async_trait]
impl BackgroundService for DnsRefresher {
    async fn start(&self, mut shutdown: ShutdownWatch) {
        let mut last: HashMap<String, Instant> = HashMap::new();
        loop {
            tokio::select! {
                _ = shutdown.changed() => return,
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
            let now = Instant::now();
            let due: HashSet<String> = self
                .shared
                .current()
                .cfg
                .upstreams
                .iter()
                .filter(|u| {
                    refresh_every(u).is_some_and(|every| {
                        last.get(&u.name)
                            .is_none_or(|t| now.duration_since(*t) >= every)
                    })
                })
                .map(|u| u.name.clone())
                .collect();
            if due.is_empty() {
                continue;
            }
            for name in &due {
                last.insert(name.clone(), now);
            }
            for (upstream, before, after) in
                self.shared.refresh_dns(|u| due.contains(&u.name)).await
            {
                log_dns_change(&upstream, &before, &after);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(listen: &str, prefix: &str) -> Config {
        Config::from_toml(&format!(
            r#"
[server]
listen = "{listen}"
[[upstream]]
name = "u"
targets = ["127.0.0.1:9"]
health_check_interval_secs = 0
[[route]]
name = "r"
path_prefix = "{prefix}"
upstream = "u"
"#
        ))
        .unwrap()
    }

    fn temp_path(tag: &str) -> PathBuf {
        let mut b = [0u8; 8];
        getrandom::fill(&mut b).unwrap();
        std::env::temp_dir().join(format!("dwarpal-{tag}-{}.toml", hex::encode(b)))
    }

    #[tokio::test]
    async fn basic_password_cache_survives_reloads_until_users_change() {
        use base64::Engine as _;
        let mut c = cfg("127.0.0.1:1", "/a");
        c.routes[0].auth = crate::config::AuthMode::Basic;
        let hash = |pw: &str| {
            crate::auth::hash_password_with(pw, b"0123456789abcdef", crate::auth::MIN_ITERATIONS)
        };
        c.basic_auth_users.push(crate::config::BasicAuthUserConfig {
            name: "ann".into(),
            password_hash: hash("pw"),
            routes: Vec::new(),
            rate_limit: None,
            groups: Vec::new(),
        });
        c.validate().unwrap();
        let header = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("ann:pw")
        );
        let first = Runtime::build(c.clone()).unwrap();
        assert!(
            first
                .basic
                .authenticate(Some(header.as_bytes()), &|| "192.0.2.51".to_string())
                .await
                .is_ok()
        );
        assert_eq!(first.basic.cached(), 1);

        // Another change (a route's prefix here; DNS, keys or certificates
        // alike) keeps the store and its cache.
        let mut other = c.clone();
        other.routes[0].path_prefix = "/b".into();
        let (second, _) = Runtime::build_reusing(other, Some(&first)).unwrap();
        assert!(Arc::ptr_eq(&first.basic, &second.basic));
        assert_eq!(second.basic.cached(), 1);
        let (renewed, _) =
            Runtime::build_renewing(c.clone(), Some(&second), &HashSet::from(["u".to_string()]))
                .unwrap();
        assert_eq!(renewed.basic.cached(), 1);

        // A changed hash starts afresh, so the old password stops at once.
        let mut changed = c.clone();
        changed.basic_auth_users[0].password_hash = hash("new-pw");
        let (third, _) = Runtime::build_reusing(changed, Some(&renewed)).unwrap();
        assert!(!Arc::ptr_eq(&renewed.basic, &third.basic));
        assert_eq!(third.basic.cached(), 0);
        assert!(
            third
                .basic
                .authenticate(Some(header.as_bytes()), &|| "192.0.2.52".to_string())
                .await
                .is_err()
        );
        // So does a change to a user's scope or groups.
        let mut scoped = c.clone();
        scoped.basic_auth_users[0].groups = vec!["staff".into()];
        let (fourth, _) = Runtime::build_reusing(scoped, Some(&first)).unwrap();
        assert_eq!(fourth.basic.cached(), 0);
    }

    #[tokio::test]
    async fn apply_swaps_and_saves() {
        let path = temp_path("apply");
        let c = cfg("127.0.0.1:1", "/a");
        std::fs::write(&path, c.to_toml().unwrap()).unwrap();
        let shared = Shared::new(Runtime::build(c).unwrap(), Some(path.clone()));
        shared
            .apply(|c| {
                c.routes[0].path_prefix = "/b".into();
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(shared.current().cfg.routes[0].path_prefix, "/b");
        let saved = Config::from_file(&path).unwrap();
        assert_eq!(saved.routes[0].path_prefix, "/b");
        std::fs::remove_file(&path).ok();
    }

    #[tokio::test]
    async fn invalid_changes_leave_everything_alone() {
        let shared = Shared::new(Runtime::build(cfg("127.0.0.1:1", "/a")).unwrap(), None);
        let e = shared
            .apply(|c| {
                c.routes[0].upstream = "missing".into();
                Ok(())
            })
            .await
            .unwrap_err();
        assert!(matches!(e, ApplyError::Invalid(_)));
        let e = shared
            .apply(|c| {
                c.server.listen = "127.0.0.1:2".into();
                Ok(())
            })
            .await
            .unwrap_err();
        assert!(matches!(e, ApplyError::NeedsRestart(_)));
        assert_eq!(shared.current().cfg.routes[0].upstream, "u");
    }

    #[cfg(unix)]
    #[test]
    fn saving_keeps_permissions_and_symlinks() {
        use std::os::unix::fs::PermissionsExt;

        let real = temp_path("perms");
        std::fs::write(&real, "old").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = temp_path("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        write_atomically(&link, "new").unwrap();

        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
        let mode = std::fs::metadata(&real).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let mut tmp = real.as_os_str().to_owned();
        tmp.push(".tmp");
        assert!(!PathBuf::from(tmp).exists());

        // A new file is owner-only.
        let fresh = temp_path("fresh");
        write_atomically(&fresh, "x").unwrap();
        let mode = std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        for p in [&real, &link, &fresh] {
            std::fs::remove_file(p).ok();
        }
    }

    #[tokio::test]
    async fn hand_edits_are_never_overwritten() {
        let path = temp_path("edited");
        let c = cfg("127.0.0.1:1", "/a");
        std::fs::write(&path, c.to_toml().unwrap()).unwrap();
        let shared = Shared::new(Runtime::build(c).unwrap(), Some(path.clone()));

        // Someone edits the file by hand, then an admin change comes in.
        let edited = cfg("127.0.0.1:1", "/edited").to_toml().unwrap();
        std::fs::write(&path, &edited).unwrap();
        let e = shared
            .apply(|c| {
                c.routes[0].path_prefix = "/admin".into();
                Ok(())
            })
            .await
            .unwrap_err();
        assert!(matches!(e, ApplyError::FileChanged(_)), "{e:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
        assert_eq!(shared.current().cfg.routes[0].path_prefix, "/a");

        // After a reload the edit is live and admin changes work again,
        // including one after another.
        shared.reload_from_file().await.unwrap();
        assert_eq!(shared.current().cfg.routes[0].path_prefix, "/edited");
        for prefix in ["/admin", "/admin2"] {
            shared
                .apply(|c| {
                    c.routes[0].path_prefix = prefix.into();
                    Ok(())
                })
                .await
                .unwrap();
        }
        let saved = Config::from_file(&path).unwrap();
        assert_eq!(saved.routes[0].path_prefix, "/admin2");

        // A deleted file is a change too.
        std::fs::remove_file(&path).unwrap();
        let e = shared.apply(|_| Ok(())).await.unwrap_err();
        assert!(matches!(e, ApplyError::FileChanged(_)), "{e:?}");
    }

    #[tokio::test]
    async fn unchanged_upstreams_keep_their_balancer() {
        let mut c = cfg("127.0.0.1:1", "/a");
        let mut second = c.upstreams[0].clone();
        second.name = "w".into();
        second.health_check_interval_secs = 5;
        c.upstreams.push(second);
        let shared = Shared::new(Runtime::build(c).unwrap(), None);
        let before = shared.current();

        let after = shared
            .apply(|c| {
                c.upstreams[1].targets = vec!["127.0.0.1:10".into()];
                Ok(())
            })
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&before.balancers["u"], &after.balancers["u"]));
        assert!(!Arc::ptr_eq(&before.balancers["w"], &after.balancers["w"]));

        let (_, fresh) = Runtime::build_reusing(after.cfg.clone(), Some(&after)).unwrap();
        assert!(fresh.is_empty(), "nothing changed, nothing to check");
    }

    #[test]
    fn health_log_reports_only_changes() {
        let h = |a: bool, b: bool| {
            vec![UpstreamHealth {
                upstream: "u".into(),
                checks_enabled: true,
                targets: vec![
                    TargetHealth {
                        address: "a".into(),
                        healthy: a,
                        circuit_open: false,
                    },
                    TargetHealth {
                        address: "b".into(),
                        healthy: b,
                        circuit_open: false,
                    },
                ],
            }]
        };
        let mut log = HealthLog::default();
        // First sight: only the target that is down.
        assert_eq!(
            log.changes(&h(true, false)),
            [("u".into(), "b".into(), false)]
        );
        assert!(log.changes(&h(true, false)).is_empty());
        assert_eq!(
            log.changes(&h(false, true)),
            [
                ("u".into(), "a".into(), false),
                ("u".into(), "b".into(), true)
            ]
        );
    }

    #[tokio::test]
    async fn reload_reads_the_file() {
        let path = temp_path("reload");
        let c = cfg("127.0.0.1:1", "/a");
        std::fs::write(&path, c.to_toml().unwrap()).unwrap();
        let shared = Shared::new(Runtime::build(c).unwrap(), Some(path.clone()));
        std::fs::write(&path, cfg("127.0.0.1:1", "/c").to_toml().unwrap()).unwrap();
        shared.reload_from_file().await.unwrap();
        assert_eq!(shared.current().cfg.routes[0].path_prefix, "/c");
        std::fs::write(&path, "not toml").unwrap();
        assert!(shared.reload_from_file().await.is_err());
        assert_eq!(shared.current().cfg.routes[0].path_prefix, "/c");
        std::fs::remove_file(&path).ok();
    }
}
