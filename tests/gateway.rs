// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! End-to-end tests: start a small echo backend and the real `dwarpal`
//! binary, then send raw HTTP/1.1 requests through the gateway.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const KEY: &str = "test-key-123";

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Answers every request with its own request head as the body.
fn start_echo_backend() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || serve_echo(stream));
        }
    });
    port
}

fn serve_echo(mut s: TcpStream) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        // Keep-alive: answer each request head on this connection.
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            match s.read(&mut chunk) {
                Ok(0) | Err(_) => return,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
        let end = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        let head: Vec<u8> = buf.drain(..end).collect();
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n",
            head.len()
        );
        if s.write_all(resp.as_bytes())
            .and_then(|_| s.write_all(&head))
            .is_err()
        {
            return;
        }
    }
}

struct Gateway {
    child: Child,
    port: u16,
    _dir: TempDir,
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct TempDir(std::path::PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn start_gateway(backend: u16, dead: u16) -> Gateway {
    let port = free_port();
    let hash = dwarpal::auth::hash_key_hex(KEY);
    let cfg = format!(
        r#"
[server]
listen = "127.0.0.1:{port}"
threads = 2

[[upstream]]
name = "echo"
targets = ["127.0.0.1:{backend}"]
health_check_interval_secs = 1

[[upstream]]
name = "dead"
targets = ["127.0.0.1:{dead}"]
health_check_interval_secs = 0

[[route]]
name = "public"
path_prefix = "/public"
upstream = "echo"
methods = ["GET"]

[[route]]
name = "orders"
path_prefix = "/orders"
upstream = "echo"
strip_prefix = true
auth = "api_key"
rate_limit = {{ requests_per_second = 0.2, burst = 3 }}

[[route]]
name = "dead"
path_prefix = "/dead"
upstream = "dead"

[[api_key]]
name = "alice"
key_sha256 = "{hash}"
"#
    );
    let dir = std::env::temp_dir().join(format!("dwarpal-test-{port}"));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("gateway.toml");
    std::fs::write(&path, cfg).unwrap();

    let child = Command::new(env!("CARGO_BIN_EXE_dwarpal"))
        .args(["run", "--config"])
        .arg(&path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let gw = Gateway {
        child,
        port,
        _dir: TempDir(dir),
    };

    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Ok(r) = request(port, "GET", "/__dwarpal/health", &[])
            && r.status == 200
        {
            return gw;
        }
        thread::sleep(Duration::from_millis(100));
    }
    panic!("gateway did not start");
}

struct Response {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Response {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> std::io::Result<Response> {
    let mut s = TcpStream::connect(("127.0.0.1", port))?;
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes())?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw)?;
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| std::io::Error::other("no response head"))?;
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .ok_or_else(|| std::io::Error::other("bad status line"))?;
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    Ok(Response {
        status,
        headers,
        body: body.to_string(),
    })
}

#[test]
fn end_to_end() {
    let backend = start_echo_backend();
    let dead = free_port();
    let gw = start_gateway(backend, dead);
    let p = gw.port;

    // Health endpoint answered by the gateway itself.
    let r = request(p, "GET", "/__dwarpal/health", &[]).unwrap();
    assert_eq!(r.status, 200);
    assert!(r.header("x-request-id").is_some());

    // Unknown path and wrong method.
    let r = request(p, "GET", "/nothing", &[]).unwrap();
    assert_eq!(r.status, 404);
    assert!(r.body.contains("no_route"));
    let r = request(p, "POST", "/public", &[]).unwrap();
    assert_eq!(r.status, 405);

    // Public route proxies; client request id is kept; forged consumer
    // header is removed before the upstream sees it.
    let r = request(
        p,
        "GET",
        "/public/hello?x=1",
        &[("x-request-id", "abc-123"), ("x-consumer-name", "admin")],
    )
    .unwrap();
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(
        r.body.starts_with("GET /public/hello?x=1 HTTP/1.1"),
        "{}",
        r.body
    );
    assert!(
        r.body
            .to_ascii_lowercase()
            .contains("x-request-id: abc-123")
    );
    assert!(!r.body.to_ascii_lowercase().contains("x-consumer-name"));
    assert!(
        r.body
            .to_ascii_lowercase()
            .contains("x-forwarded-for: 127.0.0.1")
    );
    assert_eq!(r.header("x-request-id"), Some("abc-123"));

    // Unsafe request ids are replaced.
    let r = request(p, "GET", "/public", &[("x-request-id", "a b")]).unwrap();
    assert_ne!(r.header("x-request-id"), Some("a b"));

    // Key-protected route.
    let r = request(p, "GET", "/orders/7", &[]).unwrap();
    assert_eq!(r.status, 401);
    let r = request(p, "GET", "/orders/7", &[("x-api-key", "wrong")]).unwrap();
    assert_eq!(r.status, 401);

    // Good key: prefix stripped, key not forwarded, consumer header set.
    let r = request(p, "GET", "/orders/7?y=2", &[("x-api-key", KEY)]).unwrap();
    assert_eq!(r.status, 200, "{}", r.body);
    let body = r.body.to_ascii_lowercase();
    assert!(r.body.starts_with("GET /7?y=2 HTTP/1.1"), "{}", r.body);
    assert!(!body.contains(KEY), "key leaked upstream: {}", r.body);
    assert!(body.contains("x-consumer-name: alice"));
    assert_eq!(r.header("ratelimit-limit"), Some("3"));
    assert_eq!(r.header("ratelimit-remaining"), Some("2"));

    // Burst of 3: two more pass, the fourth is refused.
    assert_eq!(
        request(p, "GET", "/orders", &[("x-api-key", KEY)])
            .unwrap()
            .status,
        200
    );
    assert_eq!(
        request(p, "GET", "/orders", &[("x-api-key", KEY)])
            .unwrap()
            .status,
        200
    );
    let r = request(p, "GET", "/orders", &[("x-api-key", KEY)]).unwrap();
    assert_eq!(r.status, 429);
    assert_eq!(r.header("retry-after"), Some("5"));

    // An upstream that refuses connections gives a 5xx, not a hang.
    let r = request(p, "GET", "/dead", &[]).unwrap();
    assert!(r.status == 502 || r.status == 503, "got {}", r.status);
}
