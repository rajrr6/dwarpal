// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Any admin API call, with a valid token, against a small gateway. The
//! API must never panic, and after any call the live config must still be
//! valid and save and load back the same.
//!
//! Upstream targets that are not IP addresses are skipped: building the new
//! runtime would look the names up in DNS.

#![no_main]
use dwarpal::admin::{AdminApp, AdminRequest};
use dwarpal::config::Config;
use dwarpal::runtime::{Runtime, Shared};
use libfuzzer_sys::fuzz_target;
use std::sync::Arc;

const TOKEN: &str = "fuzz-admin-token";

const CONFIG: &str = r#"
[server]
listen = "127.0.0.1:8080"

[admin]
listen = "127.0.0.1:9901"
token_sha256 = "TOKEN_HASH"

[[upstream]]
name = "app"
targets = ["127.0.0.1:3000"]
health_check_interval_secs = 0

[[route]]
name = "orders"
path_prefix = "/orders"
upstream = "app"
auth = "api_key"

[[route]]
name = "public"
path_prefix = "/public"
upstream = "app"

[[api_key]]
name = "alice"
key_sha256 = "2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae"
routes = ["orders"]
"#;

const METHODS: [&str; 5] = ["GET", "POST", "PUT", "DELETE", "PATCH"];

/// True if the body names an upstream target that is not `ip:port`.
fn needs_dns(body: &[u8]) -> bool {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    let Some(targets) = v.get("targets").and_then(|t| t.as_array()) else {
        return false;
    };
    targets.iter().any(|t| {
        t.as_str()
            .is_none_or(|t| t.parse::<std::net::SocketAddr>().is_err())
    })
}

fuzz_target!(|input: (u8, String, Vec<u8>)| {
    let (method, path, body) = input;
    if needs_dns(&body) {
        return;
    }
    let cfg = Config::from_toml(&CONFIG.replace("TOKEN_HASH", &dwarpal::auth::hash_key_hex(TOKEN)))
        .unwrap();
    let shared = Arc::new(Shared::new(Runtime::build(cfg).unwrap(), None));
    let app = AdminApp::new(Arc::clone(&shared));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let resp = app
            .handle(AdminRequest {
                method: METHODS[method as usize % METHODS.len()].to_string(),
                path: format!("/api/{path}"),
                authorization: Some(format!("Bearer {TOKEN}")),
                if_match: None,
                client_ip: "127.0.0.1".into(),
                body,
            })
            .await;
        assert!((200..600).contains(&resp.status));
    });
    let live = shared.current().cfg.clone();
    live.validate().expect("live config is valid");
    let saved = live.to_toml().expect("live config saves");
    assert_eq!(Config::from_toml(&saved).expect("saved config loads"), live);
});
