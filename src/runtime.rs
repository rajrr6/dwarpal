// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Live gateway state that can be swapped without a restart.
//!
//! A `Runtime` is everything built from one config: the router, the key
//! store and a load balancer per upstream. Each request takes one `Arc` to
//! the current runtime when it starts, so a reload never changes the rules
//! halfway through a request.

use crate::auth::KeyStore;
use crate::config::{Config, ConfigError};
use crate::ratelimit::RateLimiter;
use crate::router::Router;
use crate::stats::Stats;
use arc_swap::ArcSwap;
use async_trait::async_trait;
use pingora::lb::LoadBalancer;
use pingora::lb::health_check::TcpHealthCheck;
use pingora::lb::selection::RoundRobin;
use pingora::server::ShutdownWatch;
use pingora::services::background::BackgroundService;
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Most distinct rate-limit buckets kept in memory before idle ones are dropped.
const MAX_BUCKETS: usize = 100_000;

pub struct Runtime {
    pub cfg: Config,
    pub router: Router,
    pub keys: KeyStore,
    pub balancers: HashMap<String, Arc<LoadBalancer<RoundRobin>>>,
}

impl fmt::Debug for Runtime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Runtime")
            .field("cfg", &self.cfg)
            .finish_non_exhaustive()
    }
}

impl Runtime {
    /// Builds a runtime from a validated config. Resolves upstream host
    /// names, so it can fail on DNS.
    pub fn build(cfg: Config) -> std::io::Result<Runtime> {
        let mut balancers = HashMap::new();
        for u in &cfg.upstreams {
            let mut lb =
                LoadBalancer::<RoundRobin>::try_from_iter(u.targets.iter().map(String::as_str))?;
            if u.health_check_interval_secs > 0 {
                lb.set_health_check(TcpHealthCheck::new());
            }
            balancers.insert(u.name.clone(), Arc::new(lb));
        }
        Ok(Runtime {
            router: Router::new(&cfg.routes),
            keys: KeyStore::new(&cfg.api_keys),
            balancers,
            cfg,
        })
    }

    /// Runs one health check on every upstream that has checks turned on.
    pub async fn check_health(&self) {
        for u in &self.cfg.upstreams {
            if u.health_check_interval_secs > 0
                && let Some(lb) = self.balancers.get(&u.name)
            {
                lb.backends().run_health_check(true).await;
            }
        }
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
                        lb.backends()
                            .get_backend()
                            .iter()
                            .map(|b| TargetHealth {
                                address: b.addr.to_string(),
                                healthy: lb.backends().ready(b),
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
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApplyError::Invalid(m) | ApplyError::NeedsRestart(m) | ApplyError::Io(m) => {
                f.write_str(m)
            }
        }
    }
}

impl From<ConfigError> for ApplyError {
    fn from(e: ConfigError) -> Self {
        ApplyError::Invalid(e.0)
    }
}

/// State shared by the proxy, the admin API and the health checker.
pub struct Shared {
    runtime: ArcSwap<Runtime>,
    pub limiter: RateLimiter,
    pub stats: Stats,
    /// Where admin changes are saved. `None` keeps changes in memory only.
    pub config_path: Option<PathBuf>,
    /// One config change at a time, so no change is lost.
    write_lock: tokio::sync::Mutex<()>,
}

impl Shared {
    pub fn new(runtime: Runtime, config_path: Option<PathBuf>) -> Shared {
        Shared {
            runtime: ArcSwap::from_pointee(runtime),
            limiter: RateLimiter::new(MAX_BUCKETS),
            stats: Stats::new(),
            config_path,
            write_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn current(&self) -> Arc<Runtime> {
        self.runtime.load_full()
    }

    /// Applies `change` to a copy of the current config. The result must
    /// validate, keep the same listen addresses and build; then it is saved
    /// to the config file and swapped in. On any error nothing changes.
    pub async fn apply<F>(&self, change: F) -> Result<Arc<Runtime>, ApplyError>
    where
        F: FnOnce(&mut Config) -> Result<(), ApplyError>,
    {
        let _guard = self.write_lock.lock().await;
        let mut cfg = self.current().cfg.clone();
        change(&mut cfg)?;
        self.install(cfg, true).await
    }

    /// Re-reads the config file and applies it.
    pub async fn reload_from_file(&self) -> Result<Arc<Runtime>, ApplyError> {
        let _guard = self.write_lock.lock().await;
        let path = self.config_path.as_ref().ok_or_else(|| {
            ApplyError::Io("the gateway was started without a config file".into())
        })?;
        let cfg = Config::from_file(path).map_err(|e| ApplyError::Invalid(e.0))?;
        self.install(cfg, false).await
    }

    async fn install(&self, cfg: Config, persist: bool) -> Result<Arc<Runtime>, ApplyError> {
        cfg.validate()?;
        let old = self.current();
        if cfg.server.listen != old.cfg.server.listen
            || cfg.admin.as_ref().map(|a| &a.listen) != old.cfg.admin.as_ref().map(|a| &a.listen)
        {
            return Err(ApplyError::NeedsRestart(
                "listen addresses changed; restart the gateway to apply them".into(),
            ));
        }
        let rt = Runtime::build(cfg)
            .map_err(|e| ApplyError::Io(format!("cannot resolve upstream targets: {e}")))?;
        // Check health before going live, so a dead target is skipped from
        // the first request.
        rt.check_health().await;
        if persist && let Some(path) = &self.config_path {
            write_atomically(path, &rt.cfg.to_toml()?)
                .map_err(|e| ApplyError::Io(format!("cannot save {}: {e}", path.display())))?;
        }
        let rt = Arc::new(rt);
        self.runtime.store(Arc::clone(&rt));
        Ok(rt)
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

#[async_trait]
impl BackgroundService for HealthChecker {
    async fn start(&self, mut shutdown: ShutdownWatch) {
        let mut last: HashMap<String, Instant> = HashMap::new();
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
            tokio::select! {
                _ = shutdown.changed() => return,
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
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
