// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! The developer portal end to end, against the real binary: an admin makes
//! an invite, the user opens it, calls the gateway with the new key, and
//! sees that call on the portal.

use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const ADMIN_TOKEN: &str = "portal-admin-token";
const OPS_KEY: &str = "ops-key-123";

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Answers every request with 200 and a small body.
fn start_backend() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            thread::spawn(move || {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match s.read(&mut chunk) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let end = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                    buf.drain(..end);
                    if s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok")
                        .is_err()
                    {
                        return;
                    }
                }
            });
        }
    });
    port
}

struct Gateway {
    child: Child,
    port: u16,
    admin: u16,
    portal: u16,
    config: PathBuf,
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.config);
    }
}

struct Reply {
    status: u16,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

fn call(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Option<Reply> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\ncontent-length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).ok()?;
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).to_string();
    let status = text.get(9..12)?.parse().ok()?;
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string())?;
    Some(Reply { status, body })
}

fn start(engine: &str) -> Gateway {
    // A port picked here can be taken by another test before the gateway
    // binds it, so try a few times.
    for attempt in 0..3 {
        if let Some(gw) = try_start(engine, attempt) {
            return gw;
        }
    }
    panic!("gateway did not start");
}

fn try_start(engine: &str, attempt: u32) -> Option<Gateway> {
    let (port, admin, portal) = (free_port(), free_port(), free_port());
    let backend = start_backend();
    let config = std::env::temp_dir().join(format!(
        "dwarpal-portal-{engine}-{}-{attempt}.toml",
        std::process::id()
    ));
    let admin_hash = dwarpal::auth::hash_key_hex(ADMIN_TOKEN);
    let ops_hash = dwarpal::auth::hash_key_hex(OPS_KEY);
    std::fs::write(
        &config,
        format!(
            r#"
[server]
listen = "127.0.0.1:{port}"
threads = 1
engine = "{engine}"

[admin]
listen = "127.0.0.1:{admin}"
token_sha256 = "{admin_hash}"

[portal]
listen = "127.0.0.1:{portal}"
title = "Acme APIs"
gateway_url = "http://127.0.0.1:{port}"

[portal.docs]
orders = "GET /orders/{{id}} returns one order."

[[upstream]]
name = "app"
targets = ["127.0.0.1:{backend}"]
health_check_interval_secs = 0

[[route]]
name = "orders"
path_prefix = "/orders"
upstream = "app"
auth = "api_key"

[[route]]
name = "billing"
path_prefix = "/billing"
upstream = "app"
auth = "api_key"

[[api_key]]
name = "ops"
key_sha256 = "{ops_hash}"
"#
        ),
    )
    .unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_dwarpal"))
        .args(["run", "--config"])
        .arg(&config)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut gw = Gateway {
        child,
        port,
        admin,
        portal,
        config,
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(Some(_)) = gw.child.try_wait() {
            return None;
        }
        let up = |p: u16| call(p, "GET", "/", &[], "").is_some_and(|r| r.status == 200);
        if up(gw.portal)
            && up(gw.admin)
            && call(gw.port, "GET", "/__dwarpal/health", &[], "").is_some()
        {
            return Some(gw);
        }
        thread::sleep(Duration::from_millis(100));
    }
    None
}

fn admin_call(gw: &Gateway, method: &str, path: &str, body: &str) -> Reply {
    let auth = format!("Bearer {ADMIN_TOKEN}");
    call(gw.admin, method, path, &[("authorization", &auth)], body).unwrap()
}

#[test]
fn portal_invite_to_usage_core() {
    invite_to_usage("core");
}

#[test]
fn portal_invite_to_usage_pingora() {
    invite_to_usage("pingora");
}

fn invite_to_usage(engine: &str) {
    let gw = start(engine);

    // The admin makes an invite for one route.
    let r = admin_call(
        &gw,
        "POST",
        "/api/invites",
        r#"{"name":"carol","routes":["orders"],"expires_in_hours":24}"#,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let link = r.json()["link"].as_str().unwrap().to_string();
    let token = link.split_once("#invite=").unwrap().1.to_string();
    let saved = std::fs::read_to_string(&gw.config).unwrap();
    assert!(saved.contains("[[portal.invite]]"), "{saved}");
    assert!(!saved.contains(&token), "invite token saved in clear");
    let list = admin_call(&gw, "GET", "/api/invites", "").json();
    assert_eq!(list[0]["name"], "carol");
    assert_eq!(list[0]["expired"], false);

    // The user opens the link: the page sends the token, gets a key once.
    let body = format!(r#"{{"invite":"{token}"}}"#);
    let r = call(gw.portal, "POST", "/api/redeem", &[], &body).unwrap();
    assert_eq!(r.status, 200, "{}", r.body);
    let key = r.json()["key"].as_str().unwrap().to_string();
    let r = call(gw.portal, "POST", "/api/redeem", &[], &body).unwrap();
    assert_eq!(r.status, 401, "an invite works once");
    let saved = std::fs::read_to_string(&gw.config).unwrap();
    assert!(!saved.contains("[[portal.invite]]"), "{saved}");
    assert!(saved.contains("name = \"carol\""), "{saved}");

    // The key works on its route only, at once, without a restart.
    let r = call(gw.port, "GET", "/orders/1", &[("x-api-key", &key)], "").unwrap();
    assert_eq!(r.status, 200, "{}", r.body);
    let r = call(gw.port, "GET", "/billing/1", &[("x-api-key", &key)], "").unwrap();
    assert_eq!(r.status, 403, "{}", r.body);

    // The portal shows the user's routes, docs and usage, and no one else's.
    call(gw.port, "GET", "/orders/2", &[("x-api-key", OPS_KEY)], "").unwrap();
    let auth = format!("Bearer {key}");
    let r = call(gw.portal, "GET", "/api/me", &[("authorization", &auth)], "").unwrap();
    assert_eq!(r.status, 200, "{}", r.body);
    let me = r.json();
    assert_eq!(me["name"], "carol");
    assert_eq!(me["routes"].as_array().unwrap().len(), 1);
    assert_eq!(
        me["routes"][0]["docs"],
        "GET /orders/{id} returns one order."
    );
    assert_eq!(me["usage"]["requests"], 2, "{me}");
    assert_eq!(me["usage"]["status_2xx"], 1);
    assert_eq!(me["usage"]["status_4xx"], 1);
    assert_eq!(me["recent"].as_array().unwrap().len(), 2);

    // The page loads.
    let r = call(gw.portal, "GET", "/", &[], "").unwrap();
    assert!(r.body.contains("/portal.js"));

    // Cancelled invites go away.
    admin_call(&gw, "POST", "/api/invites", r#"{"name":"dave"}"#);
    let r = admin_call(&gw, "DELETE", "/api/invites/dave", "");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        admin_call(&gw, "GET", "/api/invites", "").json(),
        serde_json::json!([])
    );
}
