// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

use dwarpal::{auth, config::Config, proxy};
use pingora::prelude::*;
use pingora::proxy::http_proxy_service;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
dwarpal: a config-driven API gateway built on Pingora

USAGE:
    dwarpal run --config <file>        Start the gateway
    dwarpal validate --config <file>   Check a config file and exit
    dwarpal hash-key                   Read an API key on stdin, print its SHA-256
";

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
                Ok(cfg) => run(cfg),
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
            match Config::from_file(&path) {
                Ok(cfg) => {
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
        _ => {
            eprint!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn run(cfg: Config) -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let listen = cfg.server.listen.clone();
    let threads = cfg.server.threads;

    let mut server = match Server::new(None) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("dwarpal: cannot create server: {e}");
            return ExitCode::from(1);
        }
    };
    server.bootstrap();

    let (gateway, health_checks) = match proxy::build(cfg) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("dwarpal: cannot resolve upstream targets: {e}");
            return ExitCode::from(1);
        }
    };
    let mut svc = http_proxy_service(&server.configuration, gateway);
    svc.add_tcp(&listen);
    if let Some(t) = threads {
        svc.threads = Some(t);
    }
    server.add_service(svc);
    for hc in health_checks {
        server.add_service(hc);
    }
    eprintln!("dwarpal listening on {listen}");
    server.run_forever()
}
