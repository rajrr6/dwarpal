// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

use dwarpal::admin::AdminApp;
use dwarpal::certs::CertResolver;
use dwarpal::config::{Config, Engine, ListenerTls};
use dwarpal::portal::PortalApp;
use dwarpal::runtime::{HealthChecker, Runtime, Shared};
use dwarpal::{auth, fastcore, proxy};
use pingora::apps::http_app::HttpServer;
use pingora::listeners::tls::TlsSettings;
use pingora::prelude::*;
use pingora::proxy::http_proxy_service;
use pingora::services::listening::Service;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

// glibc's allocator is slow under Pingora's many small, short-lived
// allocations; mimalloc measured clearly faster in bench/.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;
use std::sync::Arc;

const USAGE: &str = "\
dwarpal: a config-driven API gateway

USAGE:
    dwarpal run --config <file>        Start the gateway
    dwarpal validate --config <file>   Check a config file and exit
    dwarpal hash-key                   Read an API key on stdin, print its SHA-256
    dwarpal hash-password [--iterations <n>]
                                       Read a password on stdin, print a salted
                                       PBKDF2-SHA256 hash for [[basic_auth_user]]
    dwarpal new-key                    Make a random key or admin token and its SHA-256
    dwarpal cluster status --config <file>
                                       Show this site's and the other site's store
    dwarpal cluster promote --config <file> --site <name>
                                       Make this site the primary (disaster recovery)
    dwarpal openapi import <spec> --upstream <name> [options]
                                       Print routes for an OpenAPI spec (JSON or YAML)
          --name <name>                  The spec's name in the config (default: file name)
          --layout single|per-path       One route for the API, or one per path (default single)
          --validate report|enforce|off  Check requests against the spec (default report)
          --responses report|enforce|off Check the upstream's answers too (default off)
          --base-path <path>             Path in front of the spec's paths (default: servers[0])
          --project <name>               Put the routes in a project
    dwarpal secrets check --config <file>
                                       Fetch each [secrets.env] entry and show where
                                       it came from (never its value)
    dwarpal audit verify [--config <file>] [--file <history.jsonl>] [--head <hash>]
                                       Check the change history's hash chain; the key
                                       comes from admin.audit_key_env or --key-env <var>
";

/// `dwarpal hash-password`: a password on stdin (one line; the newline is
/// not part of it) to a `password_hash` for `[[basic_auth_user]]`.
fn hash_password_command(args: &[String]) -> ExitCode {
    let iterations = match args.get(1).map(String::as_str) {
        None => auth::DEFAULT_ITERATIONS,
        Some("--iterations") => match args.get(2).and_then(|n| n.parse::<u32>().ok()) {
            Some(n) if (auth::MIN_ITERATIONS..=auth::MAX_ITERATIONS).contains(&n) => n,
            _ => {
                eprintln!(
                    "dwarpal: --iterations must be {} to {}",
                    auth::MIN_ITERATIONS,
                    auth::MAX_ITERATIONS
                );
                return ExitCode::from(2);
            }
        },
        Some(_) => {
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let mut password = String::new();
    if std::io::stdin().read_to_string(&mut password).is_err() {
        eprintln!("dwarpal: could not read the password from stdin (it must be UTF-8)");
        return ExitCode::from(1);
    }
    let password = password.trim_end_matches(['\r', '\n']);
    if password.is_empty() {
        eprintln!("dwarpal: empty password");
        return ExitCode::from(1);
    }
    let mut salt = [0u8; 16];
    if getrandom::fill(&mut salt).is_err() {
        eprintln!("dwarpal: no random source");
        return ExitCode::from(1);
    }
    println!("{}", auth::hash_password_with(password, &salt, iterations));
    ExitCode::SUCCESS
}

/// Pingora TLS settings that take their certificate from `certs`, which
/// reloads changed files and renews ACME certificates.
fn tls_settings(certs: Arc<CertResolver>) -> TlsSettings {
    let mut settings = TlsSettings::intermediate("", "").expect("no files to read");
    settings.set_cert_resolver(certs);
    settings
}

fn config_path(args: &[String]) -> Option<PathBuf> {
    let i = args.iter().position(|a| a == "--config" || a == "-c")?;
    args.get(i + 1).map(PathBuf::from)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("run") => {
            let Some(path) = config_path(&args) else {
                eprint!("{USAGE}");
                return ExitCode::from(2);
            };
            match Config::from_file(&path) {
                Ok(cfg) => {
                    for w in cfg.warnings() {
                        eprintln!("dwarpal: warning: {w}");
                    }
                    run(cfg, path)
                }
                Err(e) => {
                    eprintln!("dwarpal: {e}");
                    ExitCode::from(1)
                }
            }
        }
        Some("validate") => {
            let Some(path) = config_path(&args) else {
                eprint!("{USAGE}");
                return ExitCode::from(2);
            };
            match Config::from_file(&path).and_then(|cfg| {
                dwarpal::openapi::build(&cfg.openapi, &cfg.routes)
                    .map_err(dwarpal::config::ConfigError)?;
                Ok(cfg)
            }) {
                Ok(cfg) => {
                    for w in cfg.warnings() {
                        eprintln!("dwarpal: warning: {w}");
                    }
                    println!(
                        "config ok: {} upstreams, {} routes, {} api keys",
                        cfg.upstreams.len(),
                        cfg.routes.len(),
                        cfg.api_keys.len()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("dwarpal: {e}");
                    ExitCode::from(1)
                }
            }
        }
        Some("cluster") => cluster_command(&args),
        Some("openapi") => openapi_command(&args),
        Some("secrets") => secrets_command(&args),
        Some("audit") => audit_command(&args),
        Some("hash-key") => {
            let mut key = String::new();
            if std::io::stdin().read_to_string(&mut key).is_err() {
                eprintln!("dwarpal: could not read the key from stdin");
                return ExitCode::from(1);
            }
            let key = key.trim_end_matches(['\r', '\n']);
            if key.is_empty() {
                eprintln!("dwarpal: empty key");
                return ExitCode::from(1);
            }
            println!("{}", auth::hash_key_hex(key));
            ExitCode::SUCCESS
        }
        Some("hash-password") => hash_password_command(&args),
        Some("new-key") => match auth::generate_key() {
            Ok(key) => {
                println!("key:    {key}");
                println!("sha256: {}", auth::hash_key_hex(&key));
                eprintln!("Put the sha256 line in the config. The key is not stored anywhere.");
                ExitCode::SUCCESS
            }
            Err(_) => {
                eprintln!("dwarpal: no random source");
                ExitCode::from(1)
            }
        },
        _ => {
            eprint!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// `dwarpal openapi import`: routes for a spec, printed as config.
fn openapi_command(args: &[String]) -> ExitCode {
    use dwarpal::openapi::{ImportOptions, Layout, Mode, Spec, SpecConfig};
    let flag = |n: &str| {
        args.iter()
            .position(|a| a == n)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let (Some("import"), Some(file), Some(upstream)) = (
        args.get(1).map(String::as_str),
        args.get(2).filter(|a| !a.starts_with("--")),
        flag("--upstream"),
    ) else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    let fail = |e: String| {
        eprintln!("dwarpal: {e}");
        ExitCode::from(1)
    };
    let name = flag("--name").unwrap_or_else(|| {
        std::path::Path::new(file)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "api".into())
    });
    let layout = match flag("--layout").as_deref() {
        None | Some("single") => Layout::Single,
        Some("per-path" | "per_path") => Layout::PerPath,
        Some(o) => return fail(format!("--layout {o}: use single or per-path")),
    };
    let validate = match flag("--validate").as_deref() {
        None | Some("report") => Some(Mode::Report),
        Some("enforce") => Some(Mode::Enforce),
        Some("off" | "none") => None,
        Some(o) => return fail(format!("--validate {o}: use report, enforce or off")),
    };
    let responses = match flag("--responses").as_deref() {
        None | Some("off" | "none") => None,
        Some("report") => Some(Mode::Report),
        Some("enforce") => Some(Mode::Enforce),
        Some(o) => return fail(format!("--responses {o}: use report, enforce or off")),
    };
    let base_path = flag("--base-path");
    let entry = SpecConfig {
        name: name.clone(),
        file: file.clone(),
        inline: String::new(),
        base_path: base_path.clone(),
        max_body_bytes: 1024 * 1024,
        reject_unknown_query: false,
    };
    let spec = match Spec::load(&entry) {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    let routes = match dwarpal::openapi::import(
        &spec,
        &ImportOptions {
            spec: name,
            upstream,
            layout,
            project: flag("--project").unwrap_or_default(),
            validate,
            responses,
            base_path,
            auth: None,
        },
    ) {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    #[derive(serde::Serialize)]
    struct Out {
        #[serde(skip_serializing_if = "Vec::is_empty")]
        openapi: Vec<SpecConfig>,
        route: Vec<dwarpal::config::RouteConfig>,
    }
    let out = Out {
        openapi: if validate.is_some() {
            vec![entry]
        } else {
            Vec::new()
        },
        route: routes,
    };
    match toml::to_string(&out) {
        Ok(t) => {
            eprintln!(
                "# {} {} ({} operations): {} routes",
                spec.title,
                spec.version,
                spec.operations().len(),
                out.route.len()
            );
            print!("{t}");
            ExitCode::SUCCESS
        }
        Err(e) => fail(e.to_string()),
    }
}

/// `dwarpal audit verify`: checks a history file offline, for example a
/// copy taken off the machine. Exits 0 when intact, 1 when broken, 3 when
/// entries are signed with a key it wasn't given.
fn audit_command(args: &[String]) -> ExitCode {
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    if args.get(1).map(String::as_str) != Some("verify") {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    }
    let admin = match config_path(args) {
        Some(p) => match Config::from_file(&p) {
            // The key may come from Vault or a cloud key service.
            Ok(cfg) if cfg.secrets.is_some() => {
                if let Err(e) = dwarpal::secrets::load(cfg.secrets.as_ref()) {
                    eprintln!("dwarpal: {e}");
                    return ExitCode::from(3);
                }
                cfg.admin
            }
            Ok(cfg) => cfg.admin,
            Err(e) => {
                eprintln!("dwarpal: {e}");
                return ExitCode::from(1);
            }
        },
        None => None,
    };
    let Some(file) = flag("--file").or_else(|| admin.as_ref().and_then(|a| a.audit_file.clone()))
    else {
        eprintln!("dwarpal: give --file, or --config with admin.audit_file set");
        return ExitCode::from(2);
    };
    let key_env =
        flag("--key-env").or_else(|| admin.as_ref().and_then(|a| a.audit_key_env.clone()));
    let key = match key_env.as_deref().map(dwarpal::audit::ChainKey::from_env) {
        Some(Ok(k)) => Some(k),
        Some(Err(e)) => {
            eprintln!("dwarpal: {e}");
            return ExitCode::from(2);
        }
        None => None,
    };
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("dwarpal: cannot read {file}: {e}");
            return ExitCode::from(1);
        }
    };
    let head = flag("--head");
    let r = dwarpal::audit::verify(text.lines(), key.as_ref(), head.as_deref());
    println!("history: {}", r.status);
    println!(
        "entries: {} chained, {} from before the chain",
        r.entries, r.unchained
    );
    if let (Some(a), Some(b)) = (r.first_seq, r.last_seq) {
        let start = if r.from_start {
            "the start"
        } else {
            "a rotated file"
        };
        println!("range:   {a} to {b}, from {start}");
    }
    if let Some(h) = &r.head {
        println!("head:    {h}");
    }
    if let Some(k) = &r.key_id {
        println!("key:     {k}");
    }
    if let Some(p) = &r.problem {
        println!("problem: {p}");
    }
    match r.status {
        "intact" => ExitCode::SUCCESS,
        "unverified" => ExitCode::from(3),
        _ => ExitCode::from(1),
    }
}

/// `dwarpal cluster status|promote`, for when the dashboard can't be
/// reached: it talks to the stores directly.
fn cluster_command(args: &[String]) -> ExitCode {
    let Some(path) = config_path(args) else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    let cfg = match Config::from_file(&path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("dwarpal: {e}");
            return ExitCode::from(1);
        }
    };
    let Some(cc) = &cfg.cluster else {
        eprintln!("dwarpal: {} has no [cluster] section", path.display());
        return ExitCode::from(1);
    };
    if let Err(e) = dwarpal::secrets::load(cfg.secrets.as_ref()) {
        eprintln!("dwarpal: {e}");
        return ExitCode::from(1);
    }
    let cluster = match dwarpal::cluster::from_config(cc) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("dwarpal: {e}");
            return ExitCode::from(1);
        }
    };
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("dwarpal: {e}");
            return ExitCode::from(1);
        }
    };
    match args.get(1).map(String::as_str) {
        Some("status") => {
            let s = rt.block_on(cluster.status());
            println!("{}", serde_json::to_string_pretty(&s).unwrap_or_default());
            ExitCode::SUCCESS
        }
        Some("promote") => {
            // Naming the site guards against promoting the wrong one.
            let site = args
                .iter()
                .position(|a| a == "--site")
                .and_then(|i| args.get(i + 1));
            if site != Some(&cc.site) {
                eprintln!(
                    "dwarpal: to promote this site, add --site {} (the name in cluster.site)",
                    cc.site
                );
                return ExitCode::from(2);
            }
            match rt.block_on(cluster.promote()) {
                Ok(r) => {
                    println!("{}", serde_json::to_string_pretty(&r).unwrap_or_default());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("dwarpal: {e}");
                    ExitCode::from(1)
                }
            }
        }
        _ => {
            eprint!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// `dwarpal secrets check`: fetches every `[secrets.env]` entry once and
/// prints where each came from, its version or its error. Exit 0 when all
/// were fetched.
fn secrets_command(args: &[String]) -> ExitCode {
    let (Some("check"), Some(path)) = (args.get(1).map(String::as_str), config_path(args)) else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    let cfg = match Config::from_file(&path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("dwarpal: {e}");
            return ExitCode::from(1);
        }
    };
    let Some(sc) = &cfg.secrets else {
        println!(
            "{} has no [secrets] section: every variable comes from the environment",
            path.display()
        );
        return ExitCode::SUCCESS;
    };
    let (ok, all) = dwarpal::secrets::check(sc);
    for s in &all {
        match &s.error {
            None => println!(
                "ok    {:<24} {}{}",
                s.name,
                s.source,
                s.version
                    .as_ref()
                    .map(|v| format!(" (version {v})"))
                    .unwrap_or_default()
            ),
            Some(e) => println!("FAIL  {:<24} {}: {e}", s.name, s.source),
        }
    }
    if all.is_empty() {
        println!("[secrets.env] lists nothing");
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn run(cfg: Config, path: PathBuf) -> ExitCode {
    // Before any TLS setup: every listener Pingora builds (the main one on
    // the Pingora engine; admin, portal and metrics over TLS on both
    // engines) takes the process default, and would otherwise offer P-384,
    // which rustls then picks (see `certs::server_crypto_provider`).
    dwarpal::certs::install_crypto_provider(dwarpal::certs::process_crypto_provider(
        cfg.server.tls.as_ref(),
    ));
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(
        // Pingora's own health-check warnings print its whole connection
        // setup; Dwarpal logs each change as one `upstream_health` line.
        "warn,pingora_load_balancing=error",
    ))
    .init();

    // Before anything reads a secret: the fleet's secret, Redis
    // passwords, LLM keys. A secret that can't be fetched stops the start.
    if let Some(sc) = &cfg.secrets {
        if let Err(e) = dwarpal::secrets::load(Some(sc)) {
            eprintln!("dwarpal: {e}");
            return ExitCode::from(1);
        }
        eprintln!("dwarpal: {} secrets fetched", sc.env.len());
    }

    let listen = cfg.server.listen.clone();
    let threads = cfg.server.threads;
    let engine = cfg.server.engine;
    let shutdown_timeout = cfg.server.shutdown_timeout_secs;
    let grace_period = cfg.server.grace_period_secs;
    let tls = cfg.server.tls.clone();
    let h2c = cfg.server.h2c;
    let admin_listen = cfg.admin.as_ref().map(|a| a.listen.clone());
    let admin_tls = cfg.admin.as_ref().and_then(|a| a.tls.clone());
    let metrics_listen = cfg.metrics.as_ref().map(|m| m.listen.clone());
    let metrics_tls = cfg.metrics.as_ref().and_then(|m| m.tls.clone());
    let portal_listen = cfg.portal.as_ref().map(|p| p.listen.clone());
    let portal_tls = cfg.portal.as_ref().and_then(|p| p.tls.clone());
    let tracing = cfg.tracing.clone();

    let mut server = match Server::new(None) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("dwarpal: cannot create server: {e}");
            return ExitCode::from(1);
        }
    };
    // Pingora otherwise waits 5 minutes after SIGTERM, longer than Docker
    // or systemd wait before killing the process.
    let Some(conf) = Arc::get_mut(&mut server.configuration) else {
        eprintln!("dwarpal: cannot set the server options");
        return ExitCode::from(1);
    };
    conf.grace_period_seconds = Some(cfg.server.grace_period_secs);
    conf.graceful_shutdown_timeout_seconds = Some(cfg.server.shutdown_timeout_secs);
    conf.work_stealing = cfg.server.work_stealing;
    server.bootstrap();

    // After bootstrap, which may fork: the exporter thread must live in
    // the process that serves.
    if let Some(t) = &tracing {
        if let Err(e) = dwarpal::otel::init(t) {
            eprintln!("dwarpal: {e}");
            return ExitCode::from(1);
        }
        eprintln!(
            "dwarpal tracing to {} (sampling {} of new traces)",
            t.endpoint, t.sample_ratio
        );
    }

    // With [cluster], start from the fleet's config when the store has
    // one, so a new or restarted gateway never serves an old config.
    let cluster = match &cfg.cluster {
        Some(cc) => match dwarpal::cluster::from_config(cc) {
            Ok(c) => Some(Arc::new(c)),
            Err(e) => {
                eprintln!("dwarpal: {e}");
                return ExitCode::from(1);
            }
        },
        None => None,
    };
    let mut cfg = cfg;
    if let Some(c) = &cluster {
        let fetched = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
            .and_then(|rt| rt.block_on(dwarpal::cluster::startup_config(c, &cfg)));
        match fetched {
            Ok(Some(fleet)) => {
                eprintln!(
                    "dwarpal: starting with the config from site '{}''s store",
                    c.cfg.site
                );
                cfg = fleet;
            }
            Ok(None) => {}
            Err(e) => eprintln!(
                "dwarpal: cannot read the site's store ({e}); starting from {} and catching up when it can be read",
                path.display()
            ),
        }
    }

    let runtime = match Runtime::build(cfg) {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("dwarpal: cannot start: {e}");
            return ExitCode::from(1);
        }
    };
    let shared = Arc::new(Shared::new(runtime, Some(path)));
    if let Some(c) = cluster {
        shared.set_cluster(c);
    }

    // The HTTPS certificate, from files or ACME: one source for the proxy
    // and for any listener that shares it.
    let server_certs = match &tls {
        Some(t) => match dwarpal::certs::resolver_for(t) {
            Ok(c) => {
                dwarpal::certs::register("proxy", &c);
                Some(c)
            }
            Err(e) => {
                eprintln!("dwarpal: cannot load the HTTPS certificate: {e}");
                return ExitCode::from(1);
            }
        },
        None => None,
    };
    let listener_tls = |section: &str, t: &ListenerTls| -> Result<TlsSettings, String> {
        let certs = if t.server_certificate {
            Arc::clone(server_certs.as_ref().expect("validated"))
        } else {
            let c = dwarpal::certs::from_files(&t.cert_file, &t.key_file)
                .map_err(|e| format!("cannot load the {section} certificate: {e}"))?;
            dwarpal::certs::register(section, &c);
            c
        };
        Ok(tls_settings(certs))
    };

    match engine {
        Engine::Pingora => {
            let mut svc = http_proxy_service(
                &server.configuration,
                proxy::Gateway::new(Arc::clone(&shared)),
            );
            if h2c && let Some(app) = svc.app_logic_mut() {
                // Cleartext HTTP/2 on `listen`, for gRPC clients without TLS.
                let mut options = pingora::apps::HttpServerOptions::default();
                options.h2c = true;
                app.server_options = Some(options);
            }
            svc.add_tcp(&listen);
            if let (Some(t), Some(certs)) = (&tls, &server_certs) {
                // The same certificate source as the core engine, so files
                // are reloaded and ACME works here too.
                let mut settings = tls_settings(Arc::clone(certs));
                if t.http2 {
                    settings.enable_h2();
                }
                if let Some(ca) = &t.client_auth {
                    match dwarpal::certs::client_verifier(ca) {
                        Ok(v) => settings.set_client_cert_verifier(v),
                        Err(e) => {
                            eprintln!("dwarpal: cannot load the client CA: {e}");
                            return ExitCode::from(1);
                        }
                    }
                }
                svc.add_tls_with_settings(&t.listen, None, settings);
            }
            if let Some(t) = threads {
                svc.threads = Some(t);
            }
            server.add_service(svc);
        }
        Engine::Core => {
            let addr = listen.parse().expect("validated");
            let tls = match (&tls, &server_certs) {
                (Some(t), Some(certs)) => {
                    let certs = Arc::clone(certs);
                    let loaded = (|| {
                        let verifier = match &t.client_auth {
                            Some(ca) => Some(dwarpal::certs::client_verifier(ca)?),
                            None => None,
                        };
                        let tls = fastcore::server_tls_config(
                            Arc::clone(&certs),
                            t.http2,
                            verifier.clone(),
                            &t.key_exchange,
                        )?;
                        let quic = if t.http3 {
                            Some(fastcore::quic_server_config(
                                certs,
                                verifier,
                                &t.key_exchange,
                            )?)
                        } else {
                            None
                        };
                        Ok::<_, std::io::Error>(fastcore::Https {
                            addr: t.listen.parse().expect("validated"),
                            tls,
                            quic,
                        })
                    })();
                    match loaded {
                        Ok(h) => Some(h),
                        Err(e) => {
                            eprintln!("dwarpal: cannot load the HTTPS certificate: {e}");
                            return ExitCode::from(1);
                        }
                    }
                }
                _ => None,
            };
            if let Err(e) = fastcore::start(Arc::clone(&shared), addr, tls, threads) {
                eprintln!("dwarpal: cannot listen on {listen}: {e}");
                return ExitCode::from(1);
            }
            server.add_service(background_service(
                "drain",
                fastcore::Drain {
                    grace: std::time::Duration::from_secs(grace_period),
                    timeout: std::time::Duration::from_secs(shutdown_timeout),
                },
            ));
        }
    }
    server.add_service(background_service(
        "dns refresh",
        dwarpal::runtime::DnsRefresher {
            shared: Arc::clone(&shared),
        },
    ));
    // Always runs, so a Gateway API class set later by a reload is served;
    // without one it only waits.
    server.add_service(background_service(
        "gateway api",
        dwarpal::gateway_api::GatewayController {
            shared: Arc::clone(&shared),
        },
    ));
    if shared.cluster().is_some() {
        server.add_service(background_service(
            "cluster sync",
            dwarpal::cluster::ClusterSync {
                shared: Arc::clone(&shared),
            },
        ));
        server.add_service(background_service(
            "cache sharing",
            dwarpal::cacheshare::CacheShare {
                shared: Arc::clone(&shared),
            },
        ));
    }
    // Always runs, so [secrets] added later by a reload is refreshed too.
    server.add_service(background_service(
        "secrets",
        dwarpal::secrets::Refresher {
            shared: Arc::clone(&shared),
        },
    ));
    server.add_service(background_service(
        "health checks",
        HealthChecker {
            shared: Arc::clone(&shared),
        },
    ));
    // Always runs, so alerts added later from the dashboard or a reload
    // are checked too; with no [alerts] section it only waits.
    server.add_service(background_service(
        "alerts",
        dwarpal::alerts::AlertService {
            shared: Arc::clone(&shared),
        },
    ));
    // Always runs, like alerts, so targets added later are checked too.
    server.add_service(background_service(
        "reliability targets",
        dwarpal::slo::SloService {
            shared: Arc::clone(&shared),
        },
    ));
    server.add_service(background_service(
        "attack reports",
        dwarpal::attacks::AttackService {
            shared: Arc::clone(&shared),
        },
    ));
    if shared.current().cfg.rate_limit_store.is_some() {
        server.add_service(background_service(
            "rate limit store",
            dwarpal::sharedlimit::StoreSync {
                shared: Arc::clone(&shared),
            },
        ));
    }

    if let Some(admin_listen) = &admin_listen {
        let mut admin = Service::new(
            "admin".to_string(),
            HttpServer::new_app(AdminApp::new(Arc::clone(&shared))),
        );
        let scheme = match &admin_tls {
            Some(t) => match listener_tls("admin", t) {
                Ok(settings) => {
                    admin.add_tls_with_settings(admin_listen, None, settings);
                    "https"
                }
                Err(e) => {
                    eprintln!("dwarpal: {e}");
                    return ExitCode::from(1);
                }
            },
            None => {
                admin.add_tcp(admin_listen);
                "http"
            }
        };
        admin.threads = Some(1);
        server.add_service(admin);
        eprintln!("dwarpal admin dashboard on {scheme}://{admin_listen}/");
    }

    if let Some(portal_listen) = &portal_listen {
        let mut portal = Service::new(
            "portal".to_string(),
            HttpServer::new_app(PortalApp::new(Arc::clone(&shared))),
        );
        let scheme = match &portal_tls {
            Some(t) => match listener_tls("portal", t) {
                Ok(settings) => {
                    portal.add_tls_with_settings(portal_listen, None, settings);
                    "https"
                }
                Err(e) => {
                    eprintln!("dwarpal: {e}");
                    return ExitCode::from(1);
                }
            },
            None => {
                portal.add_tcp(portal_listen);
                "http"
            }
        };
        portal.threads = Some(1);
        server.add_service(portal);
        eprintln!("dwarpal developer portal on {scheme}://{portal_listen}/");
    }

    if let Some(metrics_listen) = &metrics_listen {
        let (name, in_flight): (&'static str, Option<fn() -> u64>) = match engine {
            Engine::Core => ("core", Some(fastcore::in_flight)),
            Engine::Pingora => ("pingora", None),
        };
        let mut metrics = Service::new(
            "metrics".to_string(),
            HttpServer::new_app(dwarpal::metrics::MetricsApp::new(
                Arc::clone(&shared),
                name,
                in_flight,
            )),
        );
        let scheme = match &metrics_tls {
            Some(t) => match listener_tls("metrics", t) {
                Ok(settings) => {
                    metrics.add_tls_with_settings(metrics_listen, None, settings);
                    "https"
                }
                Err(e) => {
                    eprintln!("dwarpal: {e}");
                    return ExitCode::from(1);
                }
            },
            None => {
                metrics.add_tcp(metrics_listen);
                "http"
            }
        };
        metrics.threads = Some(1);
        server.add_service(metrics);
        eprintln!("dwarpal metrics on {scheme}://{metrics_listen}/metrics");
    }

    let engine_name = match engine {
        Engine::Core => "core",
        Engine::Pingora => "pingora",
    };
    eprintln!("dwarpal listening on {listen} (engine: {engine_name})");
    if let Some(t) = &tls
        && let Some(a) = &t.acme
    {
        eprintln!(
            "dwarpal gets the HTTPS certificate for {} over ACME from {}",
            a.domains.join(", "),
            a.directory
        );
        if !listen.ends_with(":80") {
            eprintln!(
                "dwarpal: note: the certificate authority connects to port 80; forward it to {listen}"
            );
        }
    }
    if let Some(t) = &tls {
        eprintln!(
            "dwarpal listening for HTTPS on {}{}",
            t.listen,
            if t.http3 {
                " (and HTTP/3 over UDP)"
            } else {
                ""
            }
        );
    }
    server.run_forever()
}
