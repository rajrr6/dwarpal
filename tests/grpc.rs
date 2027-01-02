// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! gRPC end to end: a small gRPC-shaped backend (HTTP/2, status in
//! trailers), the real `dwarpal` binary in front of it with cleartext
//! HTTP/2 on, and an HTTP/2 client. Both engines.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use bytes::Bytes;

const KEY: &str = "grpc-key-123";

/// A port below the OS's ephemeral range, as `tests/gateway.rs` does.
fn free_port() -> u16 {
    const FIRST: u16 = 30_000;
    const COUNT: u16 = 2_000;
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let start = (std::process::id() % u32::from(COUNT)) as u16;
    for _ in 0..COUNT {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let port = FIRST + (start.wrapping_add(n) % COUNT);
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    panic!("no free port");
}

/// One gRPC message: not compressed, its length, its bytes.
fn frame(msg: &[u8]) -> Bytes {
    let mut b = vec![0];
    b.extend_from_slice(&(msg.len() as u32).to_be_bytes());
    b.extend_from_slice(msg);
    Bytes::from(b)
}

struct Backend {
    port: u16,
    /// Health checks seen.
    checks: Arc<AtomicUsize>,
}

/// A gRPC-shaped backend over HTTP/2: h2c, or TLS with `h2` by ALPN.
///
/// - `/test.Echo/Unary`: the request body back, with `grpc-status: 0` in
///   trailers, and the `te` and `:authority` it got as headers.
/// - `/test.Echo/Sized`: one message with a `content-length`, then
///   `grpc-status: 0` in trailers.
/// - `/test.Echo/Bidi`: each piece of the body back as soon as it comes.
/// - `/test.Echo/Missing`: a trailers-only `grpc-status: 5`.
/// - Any call with `x-want-status`: a trailers-only answer with that
///   status.
/// - `/grpc.health.v1.Health/Check`: `SERVING`, or `NOT_SERVING` when
///   `sick`.
fn start_backend(tls: bool, sick: bool) -> Backend {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let checks = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&checks);
    thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            listener.set_nonblocking(true).unwrap();
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            let acceptor = tls.then(|| tokio_rustls::TlsAcceptor::from(server_tls()));
            loop {
                let (tcp, _) = listener.accept().await.unwrap();
                let (acceptor, seen) = (acceptor.clone(), Arc::clone(&seen));
                tokio::spawn(async move {
                    match acceptor {
                        Some(a) => {
                            if let Ok(s) = a.accept(tcp).await {
                                serve(s, seen, sick).await;
                            }
                        }
                        None => serve(tcp, seen, sick).await,
                    }
                });
            }
        });
    });
    Backend { port, checks }
}

fn server_tls() -> Arc<rustls::ServerConfig> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/");
    let certs: Vec<CertificateDer<'static>> =
        CertificateDer::pem_file_iter(format!("{dir}server.pem"))
            .unwrap()
            .map(Result::unwrap)
            .collect();
    let key = PrivateKeyDer::from_pem_file(format!("{dir}server.key")).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
    config.alpn_protocols = vec![b"h2".to_vec()];
    Arc::new(config)
}

async fn serve<T>(io: T, checks: Arc<AtomicUsize>, sick: bool)
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let Ok(mut conn) = h2::server::handshake(io).await else {
        return;
    };
    while let Some(Ok((req, respond))) = conn.accept().await {
        let checks = Arc::clone(&checks);
        tokio::spawn(async move {
            let _ = answer(req, respond, &checks, sick).await;
        });
    }
}

async fn answer(
    req: http::Request<h2::RecvStream>,
    mut respond: h2::server::SendResponse<Bytes>,
    checks: &AtomicUsize,
    sick: bool,
) -> Result<(), h2::Error> {
    let path = req.uri().path().to_string();
    let te = req
        .headers()
        .get("te")
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default();
    let authority = req
        .uri()
        .authority()
        .map(|a| a.to_string())
        .unwrap_or_default();
    let want = req
        .headers()
        .get("x-want-status")
        .map(|v| v.to_str().unwrap().to_string());
    // Any maintenance bypass header that reached this service, under
    // either spelling; the gateway must keep it.
    let bypass: Vec<String> = req
        .headers()
        .iter()
        .filter(|(n, _)| n.as_str().replace('_', "-") == "x-maintenance-bypass")
        .map(|(_, v)| v.to_str().unwrap().to_string())
        .collect();
    let bypass = if bypass.is_empty() {
        "none".to_string()
    } else {
        bypass.join(",")
    };
    let mut body = req.into_body();
    let ok = |extra: &[(&str, String)]| {
        let mut r = http::Response::builder()
            .status(200)
            .header("content-type", "application/grpc");
        for (k, v) in extra {
            r = r.header(*k, v.as_str());
        }
        r.body(()).unwrap()
    };
    let status = |code: &str| {
        let mut t = http::HeaderMap::new();
        t.insert("grpc-status", code.parse().unwrap());
        t.insert("grpc-message", "done".parse().unwrap());
        t
    };
    if let Some(code) = want {
        respond.send_response(ok(&[("grpc-status", code)]), true)?;
        return Ok(());
    }
    match path.as_str() {
        "/grpc.health.v1.Health/Check" => {
            checks.fetch_add(1, Ordering::SeqCst);
            while let Some(d) = body.data().await {
                let d = d?;
                let _ = body.flow_control().release_capacity(d.len());
            }
            let mut send = respond.send_response(ok(&[]), false)?;
            // HealthCheckResponse { status: SERVING (1) or NOT_SERVING (2) }
            send.send_data(frame(&[0x08, if sick { 2 } else { 1 }]), false)?;
            send.send_trailers(status("0"))?;
        }
        "/test.Echo/Unary" => {
            let mut all = Vec::new();
            while let Some(d) = body.data().await {
                let d = d?;
                let _ = body.flow_control().release_capacity(d.len());
                all.extend_from_slice(&d);
            }
            let mut send = respond.send_response(
                ok(&[
                    ("x-got-te", te),
                    ("x-got-authority", authority),
                    ("x-got-bypass", bypass),
                ]),
                false,
            )?;
            send.send_data(Bytes::from(all), false)?;
            send.send_trailers(status("0"))?;
        }
        "/test.Echo/Sized" => {
            // As NGINX serves a file: a content-length, then trailers.
            while let Some(d) = body.data().await {
                let d = d?;
                let _ = body.flow_control().release_capacity(d.len());
            }
            let msg = frame(b"sized");
            let mut send =
                respond.send_response(ok(&[("content-length", msg.len().to_string())]), false)?;
            send.send_data(msg, false)?;
            send.send_trailers(status("0"))?;
        }
        "/test.Echo/Bidi" => {
            let mut send = respond.send_response(ok(&[]), false)?;
            while let Some(d) = body.data().await {
                let d = d?;
                let _ = body.flow_control().release_capacity(d.len());
                send.send_data(d, false)?;
            }
            send.send_trailers(status("0"))?;
        }
        _ => {
            // Trailers-only: the status in the head, nothing after.
            respond.send_response(ok(&[("grpc-status", "5".into())]), true)?;
        }
    }
    Ok(())
}

struct Gateway {
    child: Child,
    port: u16,
    _dir: std::path::PathBuf,
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self._dir);
    }
}

/// The maintenance bypass value testers send; it must never reach a
/// gRPC service.
const BYPASS: &str = "a-maintenance-bypass-value-of-32-bytes-or-more";

fn start_gateway(engine: &str, plain: u16, tls: u16, sick: u16) -> Gateway {
    let port = free_port();
    let admin = free_port();
    let hash = dwarpal::auth::hash_key_hex(KEY);
    let admin_hash = dwarpal::auth::hash_key_hex("grpc-admin-token");
    let descriptors = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/grpc/echo.pb");
    let dir = std::env::temp_dir().join(format!("dwarpal-grpc-test-{port}"));
    std::fs::create_dir_all(&dir).unwrap();
    let bypass = dir.join("bypass");
    std::fs::write(&bypass, BYPASS).unwrap();
    let bypass = bypass.display();
    let cfg = format!(
        r#"
[server]
listen = "127.0.0.1:{port}"
threads = 2
engine = "{engine}"
h2c = true

[admin]
listen = "127.0.0.1:{admin}"
token_sha256 = "{admin_hash}"

[[upstream]]
name = "grpc"
targets = ["127.0.0.1:{plain}"]
http2 = true
health_check_interval_secs = 1
health_check_grpc_service = ""

[[upstream]]
name = "grpc_tls"
targets = ["127.0.0.1:{tls}"]
http2 = true
tls = true
sni = "localhost"
health_check_interval_secs = 1
health_check_grpc_service = "test.Echo"

[[upstream]]
name = "sick"
targets = ["127.0.0.1:{sick}"]
http2 = true
health_check_interval_secs = 1
health_check_grpc_service = ""

[[route]]
name = "echo"
path_prefix = "/test.Echo/"
upstream = "grpc"
grpc_web = true

[[route]]
name = "secure"
path_prefix = "/secure.Echo/"
upstream = "grpc"
auth = "api_key"

[[route]]
name = "json"
path_prefix = "/v1/"
upstream = "grpc"
grpc_json = {{ descriptors = "{descriptors}" }}

[[route]]
name = "tls"
path_prefix = "/tls.Echo/"
upstream = "grpc_tls"

[[route]]
name = "sick"
path_prefix = "/sick.Echo/"
upstream = "sick"

[[api_key]]
name = "alice"
key_sha256 = "{hash}"

[maintenance]
enabled = false
allow_header = {{ name = "x-maintenance-bypass", value_file = "{bypass}" }}
"#
    );
    let path = dir.join("gateway.toml");
    std::fs::write(&path, cfg).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_dwarpal"))
        .args(["run", "--config"])
        .arg(&path)
        .env(
            "SSL_CERT_FILE",
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ca.pem"),
        )
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let gw = Gateway {
        child,
        port,
        _dir: dir,
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = s.write_all(
                b"GET /__dwarpal/health HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n",
            );
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            if out.starts_with("HTTP/1.1 200") {
                return gw;
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
    panic!("gateway did not start");
}

struct Reply {
    headers: http::HeaderMap,
    body: Vec<u8>,
    trailers: Option<http::HeaderMap>,
}

impl Reply {
    /// `grpc-status` from the trailers, or the head of a trailers-only
    /// answer.
    fn grpc_status(&self) -> Option<String> {
        self.trailers
            .as_ref()
            .and_then(|t| t.get("grpc-status"))
            .or_else(|| self.headers.get("grpc-status"))
            .map(|v| v.to_str().unwrap().to_string())
    }
}

async fn h2c(port: u16) -> h2::client::SendRequest<Bytes> {
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let (client, conn) = h2::client::handshake(tcp).await.unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    client
}

fn grpc_request(port: u16, path: &str, extra: &[(&str, &str)]) -> http::Request<()> {
    let mut r = http::Request::builder()
        .method("POST")
        .uri(format!("http://127.0.0.1:{port}{path}"))
        .header("content-type", "application/grpc")
        .header("te", "trailers");
    for (k, v) in extra {
        r = r.header(*k, *v);
    }
    r.body(()).unwrap()
}

async fn unary(
    client: &h2::client::SendRequest<Bytes>,
    port: u16,
    path: &str,
    extra: &[(&str, &str)],
    msg: &[u8],
) -> Reply {
    let mut client = client.clone().ready().await.unwrap();
    let (resp, mut send) = client
        .send_request(grpc_request(port, path, extra), false)
        .unwrap();
    send.send_data(frame(msg), true).unwrap();
    let resp = tokio::time::timeout(Duration::from_secs(10), resp)
        .await
        .unwrap_or_else(|_| panic!("{path}: no answer"))
        .unwrap_or_else(|e| panic!("{path}: {e}"));
    assert_eq!(resp.status(), 200, "{path}");
    let headers = resp.headers().clone();
    let mut recv = resp.into_body();
    let mut body = Vec::new();
    if headers.contains_key("grpc-status") {
        // Trailers-only: the head was the whole answer, as a gRPC client
        // reads it. (The server may reset the rest of the request.)
        assert!(recv.is_end_stream(), "{path}: trailers-only with a body");
        return Reply {
            headers,
            body,
            trailers: None,
        };
    }
    while let Some(d) = recv.data().await {
        let d = d.unwrap();
        let _ = recv.flow_control().release_capacity(d.len());
        body.extend_from_slice(&d);
    }
    let trailers = recv.trailers().await.unwrap();
    Reply {
        headers,
        body,
        trailers,
    }
}

fn run<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(f)
}

#[test]
fn grpc_core() {
    grpc("core");
}

#[test]
fn grpc_pingora() {
    grpc("pingora");
}

fn grpc(engine: &str) {
    let plain = start_backend(false, false);
    let tls = start_backend(true, false);
    let sick = start_backend(false, true);
    let gw = start_gateway(engine, plain.port, tls.port, sick.port);
    let port = gw.port;
    run(async move {
        let client = h2c(port).await;

        // Unary over h2c both ways: the message back, the status in
        // trailers, `te: trailers` passed on.
        let r = unary(&client, port, "/test.Echo/Unary", &[], b"hello").await;
        assert_eq!(r.body, &frame(b"hello")[..]);
        assert_eq!(r.grpc_status().as_deref(), Some("0"));
        let t = r.trailers.as_ref().expect("trailers");
        assert_eq!(t["grpc-message"], "done");
        assert_eq!(r.headers["x-got-te"], "trailers");
        assert_eq!(r.headers["x-got-authority"], format!("127.0.0.1:{port}"));
        assert!(r.headers.contains_key("x-request-id"));

        // Many calls at once on one client connection.
        let mut calls = Vec::new();
        for i in 0..20u8 {
            let client = client.clone();
            calls.push(tokio::spawn(async move {
                unary(&client, port, "/test.Echo/Unary", &[], &[i; 100]).await
            }));
        }
        for (i, c) in calls.into_iter().enumerate() {
            let r = c.await.unwrap();
            assert_eq!(r.body, &frame(&[i as u8; 100])[..]);
            assert_eq!(r.grpc_status().as_deref(), Some("0"));
        }

        // A large message, past the flow-control windows both ways.
        let big = vec![7u8; 3 * 1024 * 1024];
        let r = unary(&client, port, "/test.Echo/Unary", &[], &big).await;
        assert_eq!(r.body.len(), big.len() + 5);
        assert_eq!(r.grpc_status().as_deref(), Some("0"));

        // An answer with a content-length still has its trailers. (The
        // core engine framed it by length and dropped them.)
        let r = unary(&client, port, "/test.Echo/Sized", &[], b"").await;
        assert_eq!(r.body, &frame(b"sized")[..]);
        assert_eq!(r.grpc_status().as_deref(), Some("0"), "{:?}", r.headers);

        // A trailers-only answer from the upstream stays one.
        let r = unary(&client, port, "/test.Echo/Missing", &[], b"").await;
        assert_eq!(r.grpc_status().as_deref(), Some("5"));
        assert!(r.body.is_empty());

        // HTTP/2 over TLS to the upstream.
        let r = unary(&client, port, "/tls.Echo/Unary", &[], b"tls").await;
        assert_eq!(r.grpc_status().as_deref(), Some("5"));
        // (The TLS backend has no /tls.Echo/ method; reaching it is the
        // point.) Its health check names a service and is answered.
        assert!(tls.checks.load(Ordering::SeqCst) > 0);
        assert!(plain.checks.load(Ordering::SeqCst) > 0);

        // The gateway's own refusals are gRPC statuses, trailers-only.
        let r = unary(&client, port, "/secure.Echo/Unary", &[], b"x").await;
        assert_eq!(r.grpc_status().as_deref(), Some("16"), "{:?}", r.headers);
        assert_eq!(r.headers["content-type"], "application/grpc");
        assert!(r.body.is_empty());
        let r = unary(
            &client,
            port,
            "/secure.Echo/Unary",
            &[("x-api-key", KEY)],
            b"x",
        )
        .await;
        assert_eq!(r.grpc_status().as_deref(), Some("5"));
        let r = unary(&client, port, "/nowhere.Svc/Call", &[], b"x").await;
        assert_eq!(r.grpc_status().as_deref(), Some("12"));

        // An upstream whose health service says NOT_SERVING is taken out:
        // UNAVAILABLE.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let r = unary(&client, port, "/sick.Echo/Unary", &[], b"x").await;
            if r.grpc_status().as_deref() == Some("14") {
                break;
            }
            assert!(Instant::now() < deadline, "sick upstream still used");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert!(sick.checks.load(Ordering::SeqCst) > 0);

        // A bidirectional stream: each message comes back before the next
        // is sent, and the request is still open.
        let mut c = client.clone().ready().await.unwrap();
        let (resp, mut send) = c
            .send_request(grpc_request(port, "/test.Echo/Bidi", &[]), false)
            .unwrap();
        send.send_data(frame(b"one"), false).unwrap();
        let resp = tokio::time::timeout(Duration::from_secs(10), resp)
            .await
            .expect("bidi head")
            .unwrap();
        let mut recv = resp.into_body();
        for msg in [&b"one"[..], b"two", b"three"] {
            if msg != b"one" {
                send.send_data(frame(msg), false).unwrap();
            }
            let mut got = Vec::new();
            while got.len() < msg.len() + 5 {
                let d = tokio::time::timeout(Duration::from_secs(10), recv.data())
                    .await
                    .expect("bidi echo")
                    .unwrap()
                    .unwrap();
                let _ = recv.flow_control().release_capacity(d.len());
                got.extend_from_slice(&d);
            }
            assert_eq!(got, &frame(msg)[..]);
        }
        send.send_data(Bytes::new(), true).unwrap();
        while let Some(d) = recv.data().await {
            d.unwrap();
        }
        let t = recv.trailers().await.unwrap().expect("bidi trailers");
        assert_eq!(t["grpc-status"], "0");
    });
}

/// An HTTP/1.1 client still reaches an HTTP/2 upstream: the answer comes
/// chunked, with its trailers.
#[test]
fn http1_clients_reach_http2_upstreams_core() {
    let plain = start_backend(false, false);
    let gw = start_gateway("core", plain.port, free_port(), free_port());
    let mut s = TcpStream::connect(("127.0.0.1", gw.port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let msg = frame(b"over h1");
    let head = format!(
        "POST /test.Echo/Unary HTTP/1.1\r\nhost: api\r\ncontent-type: application/grpc\r\n\
         te: trailers\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        msg.len()
    );
    s.write_all(head.as_bytes()).unwrap();
    s.write_all(&msg).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8_lossy(&raw).to_ascii_lowercase();
    assert!(text.starts_with("http/1.1 200"), "{text}");
    assert!(text.contains("transfer-encoding: chunked"), "{text}");
    assert!(text.contains("x-got-te: trailers"), "{text}");
    assert!(text.contains("over h1"), "{text}");
    assert!(text.contains("\r\n0\r\ngrpc-status: 0\r\n"), "{text}");
}

/// One HTTP/1.1 exchange on a new connection: the status, the head (in
/// lower case) and the body, de-chunked.
fn http1(port: u16, head: &str, body: &[u8]) -> (u16, String, Vec<u8>) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut req = head.replace('\n', "\r\n");
    req.push_str(&format!(
        "host: api\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    ));
    s.write_all(req.as_bytes()).unwrap();
    s.write_all(body).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a whole head")
        + 4;
    let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
    let status = head[9..12].parse().unwrap();
    let mut rest = &raw[end..];
    if !head.contains("transfer-encoding: chunked") {
        return (status, head, rest.to_vec());
    }
    let mut out = Vec::new();
    loop {
        let line_end = rest.windows(2).position(|w| w == b"\r\n").unwrap();
        let size =
            usize::from_str_radix(std::str::from_utf8(&rest[..line_end]).unwrap().trim(), 16)
                .unwrap();
        rest = &rest[line_end + 2..];
        if size == 0 {
            assert_eq!(rest, b"\r\n", "no trailer section after a gRPC-Web body");
            return (status, head, out);
        }
        out.extend_from_slice(&rest[..size]);
        rest = &rest[size + 2..];
    }
}

fn b64(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(b)
}

fn unb64(b: &[u8]) -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(b).unwrap()
}

/// gRPC-Web's last message: the trailers.
fn trailer_frame(block: &str) -> Vec<u8> {
    let mut b = vec![0x80];
    b.extend_from_slice(&(block.len() as u32).to_be_bytes());
    b.extend_from_slice(block.as_bytes());
    b
}

#[test]
fn grpc_web_and_json_core() {
    grpc_web_and_json("core");
}

#[test]
fn grpc_web_and_json_pingora() {
    grpc_web_and_json("pingora");
}

fn grpc_web_and_json(engine: &str) {
    let plain = start_backend(false, false);
    let gw = start_gateway(engine, plain.port, free_port(), free_port());
    let port = gw.port;

    // gRPC-Web, binary, over HTTP/1.1: the same message back, then the
    // trailers as a message of their own; no HTTP trailers.
    let (status, head, body) = http1(
        port,
        &format!(
            "POST /test.Echo/Unary HTTP/1.1\ncontent-type: application/grpc-web+proto\nx-grpc-web: 1\nx-maintenance-bypass: {BYPASS}\n"
        ),
        &frame(b"from a browser"),
    );
    assert_eq!(status, 200, "{head}");
    // With maintenance off, the bypass header still stays here.
    assert!(head.contains("x-got-bypass: none"), "{engine}: {head}");
    assert!(
        head.contains("content-type: application/grpc-web+proto"),
        "{head}"
    );
    assert!(head.contains("x-got-te: trailers"), "{head}");
    let mut want = frame(b"from a browser").to_vec();
    want.extend(trailer_frame("grpc-status:0\r\ngrpc-message:done\r\n"));
    assert_eq!(body, want);

    // gRPC-Web text: base64 both ways, the request in two padded pieces.
    let req = format!("{}{}", b64(&frame(b"one")), b64(&frame(b"two!")));
    let (status, head, body) = http1(
        port,
        "POST /test.Echo/Unary HTTP/1.1\ncontent-type: application/grpc-web-text\n",
        req.as_bytes(),
    );
    assert_eq!(status, 200, "{head}");
    assert!(
        head.contains("content-type: application/grpc-web-text+proto"),
        "{head}"
    );
    let mut want = frame(b"one").to_vec();
    want.extend_from_slice(&frame(b"two!"));
    want.extend(trailer_frame("grpc-status:0\r\ngrpc-message:done\r\n"));
    assert_eq!(unb64(&body), want);

    // A trailers-only answer keeps its status in the head.
    let (status, head, body) = http1(
        port,
        "POST /test.Echo/Missing HTTP/1.1\ncontent-type: application/grpc-web\n",
        &frame(b""),
    );
    assert_eq!(status, 200, "{head}");
    assert!(head.contains("grpc-status: 5"), "{head}");
    assert!(
        head.contains("content-type: application/grpc-web+proto"),
        "{head}"
    );
    assert!(body.is_empty());

    // The gateway's refusals, as gRPC-Web reads them.
    let (status, head, _) = http1(
        port,
        "POST /secure.Echo/Unary HTTP/1.1\ncontent-type: application/grpc-web-text\n",
        b64(&frame(b"x")).as_bytes(),
    );
    assert_eq!(status, 200, "{head}");
    assert!(head.contains("grpc-status: 16"), "{head}");
    assert!(
        head.contains("content-type: application/grpc-web-text+proto"),
        "{head}"
    );

    // gRPC-Web over HTTP/2.
    run(async move {
        let client = h2c(port).await;
        let mut c = client.ready().await.unwrap();
        let req = http::Request::builder()
            .method("POST")
            .uri(format!("http://127.0.0.1:{port}/test.Echo/Unary"))
            .header("content-type", "application/grpc-web")
            .body(())
            .unwrap();
        let (resp, mut send) = c.send_request(req, false).unwrap();
        send.send_data(frame(b"h2 web"), true).unwrap();
        let resp = tokio::time::timeout(Duration::from_secs(10), resp)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(resp.headers()["content-type"], "application/grpc-web+proto");
        let mut recv = resp.into_body();
        let mut got = Vec::new();
        while let Some(d) = recv.data().await {
            let d = d.unwrap();
            let _ = recv.flow_control().release_capacity(d.len());
            got.extend_from_slice(&d);
        }
        let mut want = frame(b"h2 web").to_vec();
        want.extend(trailer_frame("grpc-status:0\r\ngrpc-message:done\r\n"));
        assert_eq!(got, want);
    });

    // JSON to gRPC: path and query fill the message; the (echoed) reply
    // comes back as JSON.
    let json = |method: &str, path: &str, extra: &str, body: &str| {
        let (status, head, body) = http1(
            port,
            &format!("{method} {path} HTTP/1.1\ncontent-type: application/json\n{extra}"),
            body.as_bytes(),
        );
        let v: serde_json::Value = serde_json::from_slice(&body)
            .unwrap_or_else(|_| panic!("{path}: {}", String::from_utf8_lossy(&body)));
        (status, head, v)
    };
    let (status, head, v) = json("GET", "/v1/echo/bob?count=3&tags=a&tags=b", "", "");
    assert_eq!(status, 200, "{head} {v}");
    assert!(head.contains("content-type: application/json"), "{head}");
    assert!(head.contains("x-got-te: trailers"), "{head}");
    assert!(head.contains("x-request-id: "), "{head}");
    // A JSON call's gRPC metadata never carries a bypass header either,
    // under either spelling.
    let (status, head, _) = json(
        "GET",
        "/v1/echo/bob",
        &format!("x-maintenance-bypass: {BYPASS}\nx_maintenance_bypass: {BYPASS}\n"),
        "",
    );
    assert_eq!(status, 200, "{head}");
    assert!(head.contains("x-got-bypass: none"), "{engine}: {head}");
    assert_eq!(
        v,
        serde_json::json!({ "name": "bob", "count": "3", "tags": ["a", "b"] })
    );
    let (status, _, v) = json(
        "POST",
        "/v1/echo",
        "",
        r#"{"name":"al","displayName":"Al","flag":true}"#,
    );
    assert_eq!(status, 200, "{v}");
    assert_eq!(
        v,
        serde_json::json!({ "name": "al", "displayName": "Al", "flag": true })
    );
    let (status, _, v) = json("POST", "/v1/stream", "", r#"{"name":"s"}"#);
    assert_eq!(status, 200, "{v}");
    assert_eq!(v, serde_json::json!([{ "name": "s" }]));

    // A gRPC error keeps its meaning as an HTTP status.
    let (status, _, v) = json("GET", "/v1/echo/x", "x-want-status: 7\n", "");
    assert_eq!(status, 403, "{v}");
    assert_eq!(v["code"], 7);
    // Refusals before any call.
    let (status, _, v) = json("GET", "/v1/nothing/here", "", "");
    assert_eq!(status, 404, "{v}");
    assert_eq!(v["error"], "not_found");
    let (status, head, _) = json("DELETE", "/v1/echo/bob", "", "");
    assert_eq!(status, 405);
    assert!(head.contains("allow: get"), "{head}");
    let (status, _, v) = json("POST", "/v1/echo", "", "{bad");
    assert_eq!(status, 400, "{v}");
    assert_eq!(v["error"], "bad_request");
    assert!(v["request_id"].is_string(), "{v}");
}
