// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! TXT records for ACME's `dns-01` challenge, through a DNS provider:
//! Cloudflare's API, or a program of the operator's own for any other
//! service. Runs on the ACME thread; every call blocks.

use crate::config::{DnsConfig, DnsProvider};
use crate::http_client::{self, Url};
use serde_json::Value;
use std::io;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const API_TIMEOUT: Duration = Duration::from_secs(30);
/// Longest a provider program may run.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

/// A TXT record that was added, so it can be removed again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub name: String,
    pub value: String,
    /// The provider's own ids, when it has them (Cloudflare: zone, record).
    ids: Option<(String, String)>,
}

/// The `_acme-challenge` name for a domain (a wildcard's is its base's).
pub fn challenge_name(domain: &str) -> String {
    format!(
        "_acme-challenge.{}",
        domain.trim_start_matches("*.").trim_end_matches('.')
    )
}

pub fn add(cfg: &DnsConfig, name: &str, value: &str) -> io::Result<Record> {
    match cfg.provider {
        DnsProvider::Command => {
            run(&cfg.command, "add", name, value)?;
            Ok(Record {
                name: name.to_string(),
                value: value.to_string(),
                ids: None,
            })
        }
        DnsProvider::Cloudflare => {
            let cf = Cloudflare::new(cfg)?;
            let zone = cf.zone_for(name)?;
            let created = cf.call(
                "POST",
                &format!("/zones/{zone}/dns_records"),
                Some(serde_json::json!({
                    "type": "TXT",
                    "name": name,
                    "content": value,
                    "ttl": 60,
                    "comment": "ACME challenge, added by Dwarpal",
                })),
            )?;
            let id = created["result"]["id"]
                .as_str()
                .ok_or_else(|| io::Error::other("Cloudflare returned no record id"))?;
            Ok(Record {
                name: name.to_string(),
                value: value.to_string(),
                ids: Some((zone, id.to_string())),
            })
        }
    }
}

pub fn remove(cfg: &DnsConfig, record: &Record) -> io::Result<()> {
    match (cfg.provider, &record.ids) {
        (DnsProvider::Command, _) => run(&cfg.command, "remove", &record.name, &record.value),
        (DnsProvider::Cloudflare, Some((zone, id))) => Cloudflare::new(cfg)?
            .call("DELETE", &format!("/zones/{zone}/dns_records/{id}"), None)
            .map(|_| ()),
        (DnsProvider::Cloudflare, None) => Ok(()),
    }
}

/// Runs the operator's program with `action name value` appended.
fn run(command: &[String], action: &str, name: &str, value: &str) -> io::Result<()> {
    let (program, args) = command
        .split_first()
        .ok_or_else(|| io::Error::other("no DNS command set"))?;
    let mut child = Command::new(program)
        .args(args)
        .args([action, name, value])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| io::Error::other(format!("cannot start the DNS command {program}: {e}")))?;
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!(
                    "the DNS command {program} {action} failed ({status})"
                )))
            };
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other(format!(
                "the DNS command {program} {action} ran past {} seconds",
                COMMAND_TIMEOUT.as_secs()
            )));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

struct Cloudflare {
    base: Url,
    token: String,
}

impl Cloudflare {
    fn new(cfg: &DnsConfig) -> io::Result<Cloudflare> {
        let path = cfg.api_token_file.as_deref().unwrap_or("");
        let token = std::fs::read_to_string(path)
            .map_err(|e| {
                io::Error::other(format!("cannot read the Cloudflare token file {path}: {e}"))
            })?
            .trim()
            .to_string();
        if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(io::Error::other(format!(
                "the Cloudflare token file {path} holds no usable token"
            )));
        }
        Ok(Cloudflare {
            base: Url::parse(&cfg.api_url).map_err(io::Error::other)?,
            token,
        })
    }

    /// One API call; fails unless Cloudflare reports success.
    fn call(&self, method: &str, path: &str, body: Option<Value>) -> io::Result<Value> {
        let mut url = self.base.clone();
        url.path = format!("{}{path}", self.base.path.trim_end_matches('/'));
        let auth = format!("Bearer {}", self.token);
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let r = http_client::request(
            method,
            &url,
            &[
                ("authorization", &auth),
                ("content-type", "application/json"),
            ],
            body.as_bytes(),
            API_TIMEOUT,
        )?;
        let v: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
        if !(200..300).contains(&r.status) || v["success"] != Value::Bool(true) {
            let why = v["errors"][0]["message"]
                .as_str()
                .map(|m| m.to_string())
                .unwrap_or_else(|| format!("status {}", r.status));
            return Err(io::Error::other(format!(
                "Cloudflare refused {method} {path}: {why}"
            )));
        }
        Ok(v)
    }

    /// The id of the zone that holds `name`: the longest suffix of it that
    /// is a zone in the account.
    fn zone_for(&self, name: &str) -> io::Result<String> {
        let labels: Vec<&str> = name.split('.').collect();
        for i in 0..labels.len().saturating_sub(1) {
            let candidate = labels[i..].join(".");
            let v = self.call("GET", &format!("/zones?name={candidate}"), None)?;
            if let Some(id) = v["result"][0]["id"].as_str() {
                return Ok(id.to_string());
            }
        }
        Err(io::Error::other(format!(
            "no Cloudflare zone this token can see holds {name}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn names_challenges() {
        assert_eq!(
            challenge_name("api.example.com"),
            "_acme-challenge.api.example.com"
        );
        assert_eq!(
            challenge_name("*.example.com"),
            "_acme-challenge.example.com"
        );
    }

    fn cfg(provider: DnsProvider) -> DnsConfig {
        DnsConfig {
            provider,
            api_token_file: None,
            api_url: crate::config::CLOUDFLARE_API.to_string(),
            command: Vec::new(),
            propagation_secs: 0,
        }
    }

    #[test]
    fn runs_the_operators_command() {
        let dir = std::env::temp_dir().join(format!("dwarpal-dns-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("log");
        let mut c = cfg(DnsProvider::Command);
        c.command = vec![
            "sh".into(),
            "-c".into(),
            format!("echo \"$0 $1 $2\" >> {}", log.display()),
        ];
        let r = add(&c, "_acme-challenge.a.example", "v1").unwrap();
        remove(&c, &r).unwrap();
        let text = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            text,
            "add _acme-challenge.a.example v1\nremove _acme-challenge.a.example v1\n"
        );
        c.command = vec!["sh".into(), "-c".into(), "exit 3".into()];
        assert!(add(&c, "n", "v").is_err());
        c.command = vec!["/no/such/program".into()];
        assert!(add(&c, "n", "v").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A stand-in for Cloudflare's API that keeps each request line.
    fn fake_cloudflare() -> (u16, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let keep = Arc::clone(&seen);
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut buf = vec![0u8; 16384];
                let n = s.read(&mut buf).unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                let line = text.lines().next().unwrap_or("").to_string();
                let authed = text.contains("authorization: Bearer tok-123\r\n");
                keep.lock().unwrap().push(line.clone());
                let body = if !authed {
                    r#"{"success":false,"errors":[{"message":"bad token"}]}"#.to_string()
                } else if line.starts_with("GET /client/v4/zones?name=example.com ") {
                    r#"{"success":true,"result":[{"id":"z1"}]}"#.to_string()
                } else if line.starts_with("GET /client/v4/zones?name=") {
                    r#"{"success":true,"result":[]}"#.to_string()
                } else if line.starts_with("POST /client/v4/zones/z1/dns_records ") {
                    assert!(text.contains(r#""type":"TXT""#), "{text}");
                    r#"{"success":true,"result":{"id":"r9"}}"#.to_string()
                } else if line.starts_with("DELETE /client/v4/zones/z1/dns_records/r9 ") {
                    r#"{"success":true,"result":{"id":"r9"}}"#.to_string()
                } else {
                    r#"{"success":false,"errors":[{"message":"unexpected"}]}"#.to_string()
                };
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (port, seen)
    }

    #[test]
    fn adds_and_removes_cloudflare_records() {
        let (port, seen) = fake_cloudflare();
        let dir = std::env::temp_dir().join(format!("dwarpal-cf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let token = dir.join("token");
        std::fs::write(&token, "tok-123\n").unwrap();
        let mut c = cfg(DnsProvider::Cloudflare);
        c.api_url = format!("http://127.0.0.1:{port}/client/v4");
        c.api_token_file = Some(token.display().to_string());
        let r = add(&c, "_acme-challenge.a.example.com", "abc").unwrap();
        assert_eq!(r.ids, Some(("z1".into(), "r9".into())));
        remove(&c, &r).unwrap();
        let lines = seen.lock().unwrap().clone();
        assert_eq!(
            lines
                .iter()
                .map(|l| l.split(' ').take(2).collect::<Vec<_>>().join(" "))
                .collect::<Vec<_>>(),
            [
                "GET /client/v4/zones?name=_acme-challenge.a.example.com",
                "GET /client/v4/zones?name=a.example.com",
                "GET /client/v4/zones?name=example.com",
                "POST /client/v4/zones/z1/dns_records",
                "DELETE /client/v4/zones/z1/dns_records/r9",
            ]
        );
        // A wrong token is refused with Cloudflare's own message.
        std::fs::write(&token, "wrong").unwrap();
        let e = add(&c, "_acme-challenge.a.example.com", "abc").unwrap_err();
        assert!(e.to_string().contains("bad token"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
