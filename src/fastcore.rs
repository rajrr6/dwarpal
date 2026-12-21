// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Experimental proxy core that does not use Pingora.
//!
//! The design follows NGINX's: one worker thread per CPU core, each with its
//! own listening socket (`SO_REUSEPORT`, so the kernel spreads connections
//! across workers), its own single-threaded async runtime and its own pool of
//! upstream connections. Nothing is shared between workers on the request
//! path except the read-only config and the rate limiter.
//!
//! Scope of this test core: HTTP/1.0 and 1.1 over plain TCP, keep-alive and
//! pipelining, `Content-Length` and chunked bodies in both directions,
//! routing, API keys, rate limits and the same headers the Pingora build
//! adds. Not yet: TLS, HTTP/2, upgrades (WebSocket), health checks, the admin
//! API, stats and access logs. Start it with `dwarpal core-run`.

use crate::auth::KeyStore;
use crate::config::{AuthMode, Config};
use crate::ratelimit::{Decision, RateLimiter};
use crate::router::{self, RouteMatch, Router};
use bytes::{Buf, BytesMut};
use std::cell::{Cell, RefCell};
use std::io::{self, Write};
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

/// Largest request or response head accepted.
const MAX_HEAD: usize = 64 * 1024;
/// Most headers in one head.
const MAX_HEADERS: usize = 100;
/// Idle upstream connections kept per upstream, per worker.
const POOL_PER_UPSTREAM: usize = 256;
const CLIENT_IDLE: Duration = Duration::from_secs(60);
const UPSTREAM_CONNECT: Duration = Duration::from_secs(5);
const UPSTREAM_READ: Duration = Duration::from_secs(60);

/// Read-only state shared by all workers.
struct Shared {
    cfg: Config,
    router: Router,
    keys: KeyStore,
    limiter: RateLimiter,
    /// For each route, the index of its upstream.
    route_upstream: Vec<usize>,
    /// For each upstream, its resolved targets.
    targets: Vec<Vec<SocketAddr>>,
    /// Lowercase header names, compared without allocating.
    api_key_header: String,
    consumer_header: String,
    id_prefix: String,
    id_counter: AtomicU64,
}

/// State one worker owns: its upstream connection pools.
struct Worker {
    pools: Vec<RefCell<Vec<TcpStream>>>,
    next_target: Vec<Cell<usize>>,
}

/// Starts the workers and blocks until they stop.
pub fn run(cfg: Config) -> io::Result<()> {
    cfg.validate()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.0))?;
    let listen: SocketAddr = cfg
        .server
        .listen
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no listen address"))?;
    let mut targets = Vec::new();
    for u in &cfg.upstreams {
        if u.tls {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("upstream {}: the test core has no TLS yet", u.name),
            ));
        }
        let mut addrs = Vec::new();
        for t in &u.targets {
            addrs.push(t.to_socket_addrs()?.next().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, format!("cannot resolve {t}"))
            })?);
        }
        targets.push(addrs);
    }
    let route_upstream = cfg
        .routes
        .iter()
        .map(|r| {
            cfg.upstreams
                .iter()
                .position(|u| u.name == r.upstream)
                .expect("validated")
        })
        .collect();
    let mut prefix = [0u8; 6];
    let _ = getrandom::fill(&mut prefix);
    let threads = cfg.server.threads.unwrap_or_else(|| {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
    });
    let shared = Arc::new(Shared {
        router: Router::new(&cfg.routes),
        keys: KeyStore::new(&cfg.api_keys),
        limiter: RateLimiter::new(100_000),
        route_upstream,
        targets,
        api_key_header: cfg.server.api_key_header.to_ascii_lowercase(),
        consumer_header: cfg.server.consumer_header.to_ascii_lowercase(),
        id_prefix: hex::encode(prefix),
        id_counter: AtomicU64::new(0),
        cfg,
    });
    if shared.cfg.admin.is_some() {
        eprintln!("dwarpal core: the test core has no admin API yet; [admin] is ignored");
    }
    eprintln!("dwarpal core (experimental) listening on {listen} with {threads} workers");

    let mut handles = Vec::new();
    for i in 0..threads {
        let shared = Arc::clone(&shared);
        // One socket per worker: the kernel spreads new connections across
        // them. A single shared socket measured about 5% slower, with most
        // connections landing on one worker.
        let listener = bind(listen)?;
        handles.push(
            std::thread::Builder::new()
                .name(format!("dwarpal-core-{i}"))
                .spawn(move || worker_main(shared, listener))?,
        );
    }
    for h in handles {
        let _ = h.join();
    }
    Ok(())
}

fn bind(addr: SocketAddr) -> io::Result<std::net::TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    socket.set_reuse_address(true)?;
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    socket.listen(4096)?;
    Ok(socket.into())
}

std::thread_local! {
    static ACCEPTED: Cell<u64> = const { Cell::new(0) };
}

fn worker_main(shared: Arc<Shared>, listener: std::net::TcpListener) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("worker runtime");
    let local = tokio::task::LocalSet::new();
    let worker = Rc::new(Worker {
        pools: shared
            .targets
            .iter()
            .map(|_| RefCell::new(Vec::new()))
            .collect(),
        next_target: shared.targets.iter().map(|_| Cell::new(0)).collect(),
    });
    local.block_on(&rt, async move {
        let listener = TcpListener::from_std(listener).expect("listener");
        if std::env::var("XP_DEBUG").is_ok() {
            tokio::task::spawn_local(async {
                loop {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    eprintln!(
                        "{:?} accepted {}",
                        std::thread::current().name(),
                        ACCEPTED.with(|c| c.get())
                    );
                }
            });
        }
        loop {
            let (stream, peer) = match listener.accept().await {
                Ok(c) => c,
                Err(e) => {
                    // Out of file descriptors and the like: back off briefly.
                    eprintln!("dwarpal core: accept failed: {e}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            };
            let _ = stream.set_nodelay(true);
            ACCEPTED.with(|c| c.set(c.get() + 1));
            let shared = Arc::clone(&shared);
            let worker = Rc::clone(&worker);
            tokio::task::spawn_local(async move {
                let _ = serve(stream, peer.ip(), &shared, &worker).await;
            });
        }
    });
}

/// Byte ranges of one header inside the head buffer.
#[derive(Clone, Copy)]
struct Hdr {
    name: (usize, usize),
    value: (usize, usize),
}

fn span(base: &[u8], part: &[u8]) -> (usize, usize) {
    let start = part.as_ptr() as usize - base.as_ptr() as usize;
    (start, start + part.len())
}

fn slice(buf: &[u8], r: (usize, usize)) -> &[u8] {
    &buf[r.0..r.1]
}

/// How a message body is delimited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    None,
    Length(u64),
    Chunked,
    /// Response only: the body ends when the upstream closes.
    UntilClose,
}

/// One parsed request head, as ranges into the client buffer.
struct ReqHead {
    len: usize,
    method: (usize, usize),
    target: (usize, usize),
    minor: u8,
    hdrs: Vec<Hdr>,
}

enum Parsed<T> {
    Done(T),
    Partial,
}

fn parse_request(buf: &[u8], hdrs: &mut Vec<Hdr>) -> Result<Parsed<ReqHead>, &'static str> {
    let mut raw = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut req = httparse::Request::new(&mut raw);
    match req.parse(buf) {
        Ok(httparse::Status::Complete(len)) => {
            hdrs.clear();
            for h in req.headers.iter() {
                hdrs.push(Hdr {
                    name: span(buf, h.name.as_bytes()),
                    value: span(buf, h.value),
                });
            }
            Ok(Parsed::Done(ReqHead {
                len,
                method: span(buf, req.method.unwrap_or("").as_bytes()),
                target: span(buf, req.path.unwrap_or("").as_bytes()),
                minor: req.version.unwrap_or(1),
                hdrs: std::mem::take(hdrs),
            }))
        }
        Ok(httparse::Status::Partial) => Ok(Parsed::Partial),
        Err(httparse::Error::TooManyHeaders) => Err("too many headers"),
        Err(_) => Err("malformed request"),
    }
}

fn eq_ic(a: &[u8], b: &str) -> bool {
    a.eq_ignore_ascii_case(b.as_bytes())
}

/// True for headers that describe one hop and are not forwarded.
fn hop_by_hop(name: &[u8]) -> bool {
    [
        "connection",
        "keep-alive",
        "proxy-connection",
        "te",
        "trailer",
        "upgrade",
    ]
    .iter()
    .any(|h| eq_ic(name, h))
}

fn has_token(value: &[u8], token: &str) -> bool {
    value
        .split(|&b| b == b',')
        .any(|t| t.trim_ascii().eq_ignore_ascii_case(token.as_bytes()))
}

/// Works out a message's body framing from its headers, rejecting the
/// combinations used for request smuggling.
fn body_framing(buf: &[u8], hdrs: &[Hdr]) -> Result<Framing, &'static str> {
    let mut length: Option<u64> = None;
    let mut chunked = false;
    let mut te_seen = false;
    for h in hdrs {
        let name = slice(buf, h.name);
        let value = slice(buf, h.value);
        if eq_ic(name, "content-length") {
            let v = std::str::from_utf8(value.trim_ascii())
                .ok()
                .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|v| v.parse::<u64>().ok())
                .ok_or("invalid content-length")?;
            if length.is_some_and(|l| l != v) {
                return Err("conflicting content-length");
            }
            length = Some(v);
        } else if eq_ic(name, "transfer-encoding") {
            if te_seen {
                return Err("repeated transfer-encoding");
            }
            te_seen = true;
            if !eq_ic(value.trim_ascii(), "chunked") {
                return Err("unsupported transfer-encoding");
            }
            chunked = true;
        }
    }
    match (chunked, length) {
        (true, Some(_)) => Err("both transfer-encoding and content-length"),
        (true, None) => Ok(Framing::Chunked),
        (false, Some(0)) | (false, None) => Ok(Framing::None),
        (false, Some(n)) => Ok(Framing::Length(n)),
    }
}

/// Tracks where a chunked body ends, without changing its bytes.
#[derive(Default)]
struct Chunked {
    state: ChunkState,
    size: u64,
    size_digits: u8,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum ChunkState {
    #[default]
    Size,
    SizeExt,
    SizeLf,
    Data,
    DataCr,
    DataLf,
    TrailerStart,
    TrailerLine,
    TrailerLf,
    EndLf,
    Done,
}

impl Chunked {
    /// Returns how many bytes of `data` belong to the body; the body is
    /// complete when `done()` turns true.
    fn advance(&mut self, data: &[u8]) -> Result<usize, &'static str> {
        use ChunkState::*;
        let mut i = 0;
        while i < data.len() && self.state != Done {
            let b = data[i];
            match self.state {
                Size => match b {
                    b'0'..=b'9' | b'a'..=b'f' | b'A'..=b'F' => {
                        if self.size_digits >= 15 {
                            return Err("chunk too large");
                        }
                        self.size = self.size * 16 + (b as char).to_digit(16).unwrap() as u64;
                        self.size_digits += 1;
                    }
                    b';' | b' ' | b'\t' if self.size_digits > 0 => self.state = SizeExt,
                    b'\r' if self.size_digits > 0 => self.state = SizeLf,
                    _ => return Err("bad chunk size"),
                },
                SizeExt => match b {
                    b'\r' => self.state = SizeLf,
                    b'\n' => return Err("bare LF in chunk"),
                    _ => {}
                },
                SizeLf => {
                    if b != b'\n' {
                        return Err("bad chunk size line");
                    }
                    self.state = if self.size == 0 { TrailerStart } else { Data };
                }
                Data => {
                    let take = (self.size.min((data.len() - i) as u64)) as usize;
                    self.size -= take as u64;
                    i += take;
                    if self.size == 0 {
                        self.state = DataCr;
                    }
                    continue;
                }
                DataCr => {
                    if b != b'\r' {
                        return Err("missing CRLF after chunk");
                    }
                    self.state = DataLf;
                }
                DataLf => {
                    if b != b'\n' {
                        return Err("missing CRLF after chunk");
                    }
                    self.state = Size;
                    self.size = 0;
                    self.size_digits = 0;
                }
                TrailerStart => match b {
                    b'\r' => self.state = EndLf,
                    b'\n' => return Err("bare LF in trailer"),
                    _ => self.state = TrailerLine,
                },
                TrailerLine => match b {
                    b'\r' => self.state = TrailerLf,
                    b'\n' => return Err("bare LF in trailer"),
                    _ => {}
                },
                TrailerLf => {
                    if b != b'\n' {
                        return Err("bad trailer");
                    }
                    self.state = TrailerStart;
                }
                EndLf => {
                    if b != b'\n' {
                        return Err("bad chunked ending");
                    }
                    self.state = Done;
                }
                Done => unreachable!(),
            }
            i += 1;
        }
        Ok(i)
    }

    fn done(&self) -> bool {
        self.state == ChunkState::Done
    }
}

/// Forwards one body from `src` (with `buf` holding bytes already read) to
/// `dst`. On return `buf` holds any bytes past the body.
async fn copy_body(
    framing: Framing,
    src: &mut TcpStream,
    buf: &mut BytesMut,
    dst: &mut TcpStream,
    read_timeout: Duration,
) -> io::Result<()> {
    match framing {
        Framing::None => Ok(()),
        Framing::Length(mut left) => loop {
            if !buf.is_empty() {
                let take = left.min(buf.len() as u64) as usize;
                dst.write_all(&buf[..take]).await?;
                buf.advance(take);
                left -= take as u64;
            }
            if left == 0 {
                return Ok(());
            }
            read_more(src, buf, read_timeout).await?;
        },
        Framing::Chunked => {
            let mut c = Chunked::default();
            loop {
                if !buf.is_empty() {
                    let n = c
                        .advance(buf)
                        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                    dst.write_all(&buf[..n]).await?;
                    buf.advance(n);
                }
                if c.done() {
                    return Ok(());
                }
                read_more(src, buf, read_timeout).await?;
            }
        }
        Framing::UntilClose => loop {
            if !buf.is_empty() {
                dst.write_all(buf).await?;
                buf.clear();
            }
            buf.reserve(16 * 1024);
            let n = timeout(read_timeout, src.read_buf(buf))
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "read timed out"))??;
            if n == 0 {
                return Ok(());
            }
        },
    }
}

async fn read_more(src: &mut TcpStream, buf: &mut BytesMut, t: Duration) -> io::Result<()> {
    if buf.capacity() - buf.len() < 4096 {
        buf.reserve(16 * 1024);
    }
    let n = timeout(t, src.read_buf(buf))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "read timed out"))??;
    if n == 0 {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "peer closed"));
    }
    Ok(())
}

fn valid_request_id(v: &[u8]) -> bool {
    !v.is_empty()
        && v.len() <= 128
        && v.iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Writes a JSON error response, like the Pingora build's.
async fn respond_error(
    client: &mut TcpStream,
    status: u16,
    error: &str,
    message: &str,
    request_id: &str,
    extra: &[(&str, String)],
    keepalive: bool,
) -> io::Result<()> {
    let body = serde_json::json!({ "error": error, "message": message, "request_id": request_id })
        .to_string();
    let mut out = Vec::with_capacity(256 + body.len());
    let reason = match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        504 => "Gateway Timeout",
        _ => "Error",
    };
    let _ = write!(
        out,
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nx-request-id: {request_id}\r\n",
        body.len()
    );
    for (k, v) in extra {
        let _ = write!(out, "{k}: {v}\r\n");
    }
    if !keepalive {
        out.extend_from_slice(b"connection: close\r\n");
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(body.as_bytes());
    client.write_all(&out).await
}

/// What one request ended with, for the connection loop.
enum Next {
    KeepAlive,
    Close,
}

async fn serve(
    mut client: TcpStream,
    client_ip: IpAddr,
    shared: &Shared,
    worker: &Worker,
) -> io::Result<()> {
    let mut buf = BytesMut::with_capacity(8 * 1024);
    let mut ubuf = BytesMut::with_capacity(8 * 1024);
    let mut out: Vec<u8> = Vec::with_capacity(1024);
    let mut hdrs: Vec<Hdr> = Vec::with_capacity(32);
    let mut rid = String::with_capacity(32);
    let ip_text = client_ip.to_string();
    loop {
        // Read until a whole request head is in `buf`.
        let head = loop {
            if !buf.is_empty() {
                match parse_request(&buf, &mut hdrs) {
                    Ok(Parsed::Done(h)) => break h,
                    Ok(Parsed::Partial) if buf.len() >= MAX_HEAD => {
                        let _ = respond_error(
                            &mut client,
                            431,
                            "bad_request",
                            "request head too large",
                            "",
                            &[],
                            false,
                        )
                        .await;
                        return Ok(());
                    }
                    Ok(Parsed::Partial) => {}
                    Err(e) => {
                        let _ =
                            respond_error(&mut client, 400, "bad_request", e, "", &[], false).await;
                        return Ok(());
                    }
                }
            }
            if buf.capacity() - buf.len() < 2048 {
                buf.reserve(8 * 1024);
            }
            match timeout(CLIENT_IDLE, client.read_buf(&mut buf)).await {
                Ok(Ok(0)) | Err(_) => return Ok(()),
                Ok(Ok(_)) => {}
                Ok(Err(e)) => return Err(e),
            }
        };
        let next = handle(
            &mut client,
            &ip_text,
            &mut buf,
            &head,
            &mut ubuf,
            &mut out,
            &mut rid,
            shared,
            worker,
        )
        .await;
        hdrs = head.hdrs;
        match next? {
            Next::KeepAlive => {}
            Next::Close => return Ok(()),
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle(
    client: &mut TcpStream,
    client_ip: &str,
    buf: &mut BytesMut,
    head: &ReqHead,
    ubuf: &mut BytesMut,
    out: &mut Vec<u8>,
    rid: &mut String,
    shared: &Shared,
    worker: &Worker,
) -> io::Result<Next> {
    let b: &[u8] = buf;
    let method = slice(b, head.method);
    let target = slice(b, head.target);

    // Keep-alive, host, request id and framing from the request headers.
    let mut keepalive = head.minor == 1;
    let mut host: &[u8] = b"";
    let mut host_count = 0;
    let mut upgrade = false;
    rid.clear();
    for h in &head.hdrs {
        let name = slice(b, h.name);
        let value = slice(b, h.value);
        if eq_ic(name, "connection") {
            if has_token(value, "close") {
                keepalive = false;
            } else if has_token(value, "keep-alive") {
                keepalive = true;
            }
            if has_token(value, "upgrade") {
                upgrade = true;
            }
        } else if eq_ic(name, "host") {
            host = value;
            host_count += 1;
        } else if eq_ic(name, "x-request-id") && valid_request_id(value) {
            rid.push_str(std::str::from_utf8(value).unwrap_or(""));
        }
    }
    if rid.is_empty() {
        let n = shared.id_counter.fetch_add(1, Ordering::Relaxed);
        let _ = std::fmt::Write::write_fmt(rid, format_args!("{}-{n:010x}", shared.id_prefix));
    }
    let framing = match body_framing(b, &head.hdrs) {
        Ok(f) => f,
        Err(e) => {
            respond_error(client, 400, "bad_request", e, rid, &[], false).await?;
            return Ok(Next::Close);
        }
    };
    if (head.minor == 1 && host_count != 1) || host_count > 1 {
        respond_error(
            client,
            400,
            "bad_request",
            "one host header is required",
            rid,
            &[],
            false,
        )
        .await?;
        return Ok(Next::Close);
    }
    if upgrade {
        respond_error(
            client,
            501,
            "not_implemented",
            "the test core does not support upgrades",
            rid,
            &[],
            false,
        )
        .await?;
        return Ok(Next::Close);
    }
    let Ok(method_str) = std::str::from_utf8(method) else {
        respond_error(client, 400, "bad_request", "bad method", rid, &[], false).await?;
        return Ok(Next::Close);
    };
    let Ok(target_str) = std::str::from_utf8(target) else {
        respond_error(client, 400, "bad_request", "bad path", rid, &[], false).await?;
        return Ok(Next::Close);
    };
    if !target_str.starts_with('/') {
        respond_error(
            client,
            400,
            "bad_request",
            "only origin-form paths",
            rid,
            &[],
            false,
        )
        .await?;
        return Ok(Next::Close);
    }
    let path = target_str.split('?').next().unwrap_or("/");
    let host_str = std::str::from_utf8(host).unwrap_or("");

    // Errors before proxying: answer, then skip the request body so the
    // connection can carry on; a chunked or long body closes it instead.
    let reject_keepalive = keepalive && matches!(framing, Framing::None);

    let health = &shared.cfg.server.health_path;
    if path == health {
        let body = b"ok\n";
        out.clear();
        let _ = write!(
            out,
            "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nx-request-id: {rid}\r\n{}\r\n",
            body.len(),
            if reject_keepalive {
                ""
            } else {
                "connection: close\r\n"
            }
        );
        out.extend_from_slice(body);
        client.write_all(out).await?;
        buf.advance(head.len);
        return Ok(if reject_keepalive {
            Next::KeepAlive
        } else {
            Next::Close
        });
    }

    let route_idx = match shared.router.find(host_str, method_str, path) {
        RouteMatch::Found(i) => i,
        RouteMatch::MethodNotAllowed => {
            respond_error(
                client,
                405,
                "method_not_allowed",
                "this route does not allow this method",
                rid,
                &[],
                reject_keepalive,
            )
            .await?;
            buf.advance(head.len);
            return Ok(if reject_keepalive {
                Next::KeepAlive
            } else {
                Next::Close
            });
        }
        RouteMatch::NotFound => {
            respond_error(
                client,
                404,
                "not_found",
                "no route matches this request",
                rid,
                &[],
                reject_keepalive,
            )
            .await?;
            buf.advance(head.len);
            return Ok(if reject_keepalive {
                Next::KeepAlive
            } else {
                Next::Close
            });
        }
    };
    let route = &shared.cfg.routes[route_idx];

    // API key and rate limit, as in the Pingora build.
    let mut consumer: Option<&str> = None;
    let mut consumer_limit = None;
    if route.auth == AuthMode::ApiKey {
        let presented = head
            .hdrs
            .iter()
            .find(|h| eq_ic(slice(b, h.name), &shared.api_key_header))
            .and_then(|h| std::str::from_utf8(slice(b, h.value)).ok())
            .unwrap_or("");
        match shared.keys.authenticate(presented) {
            None => {
                respond_error(
                    client,
                    401,
                    "unauthorized",
                    "missing or invalid API key",
                    rid,
                    &[],
                    reject_keepalive,
                )
                .await?;
                buf.advance(head.len);
                return Ok(if reject_keepalive {
                    Next::KeepAlive
                } else {
                    Next::Close
                });
            }
            Some(c) if !c.may_call(&route.name) => {
                respond_error(
                    client,
                    403,
                    "forbidden",
                    "this key may not call this route",
                    rid,
                    &[],
                    reject_keepalive,
                )
                .await?;
                buf.advance(head.len);
                return Ok(if reject_keepalive {
                    Next::KeepAlive
                } else {
                    Next::Close
                });
            }
            Some(c) => {
                consumer = Some(c.name.as_str());
                consumer_limit = c.rate_limit;
            }
        }
    }
    let mut rate: Option<Decision> = None;
    if let Some(limit) = consumer_limit.or(route.rate_limit) {
        let key = match consumer {
            Some(c) => format!("{}|key:{c}", route.name),
            None => format!("{}|ip:{client_ip}", route.name),
        };
        let d = shared.limiter.check(&key, &limit);
        if !d.allowed {
            let extra = [
                ("retry-after", d.retry_after_secs.to_string()),
                ("ratelimit-limit", d.limit.to_string()),
                ("ratelimit-remaining", "0".to_string()),
            ];
            respond_error(
                client,
                429,
                "rate_limited",
                "too many requests",
                rid,
                &extra,
                reject_keepalive,
            )
            .await?;
            buf.advance(head.len);
            return Ok(if reject_keepalive {
                Next::KeepAlive
            } else {
                Next::Close
            });
        }
        rate = Some(d);
    }

    // Build the upstream request head.
    out.clear();
    out.extend_from_slice(method);
    out.push(b' ');
    if route.strip_prefix {
        out.extend_from_slice(router::strip_path_prefix(&route.path_prefix, target_str).as_bytes());
    } else {
        out.extend_from_slice(target);
    }
    out.extend_from_slice(b" HTTP/1.1\r\n");
    let mut prev_xff: Option<&[u8]> = None;
    for h in &head.hdrs {
        let name = slice(b, h.name);
        if hop_by_hop(name)
            || eq_ic(name, &shared.api_key_header)
            || eq_ic(name, &shared.consumer_header)
            || eq_ic(name, "x-request-id")
            || eq_ic(name, "x-forwarded-proto")
        {
            continue;
        }
        if eq_ic(name, "x-forwarded-for") {
            prev_xff = Some(slice(b, h.value));
            continue;
        }
        out.extend_from_slice(name);
        out.extend_from_slice(b": ");
        out.extend_from_slice(slice(b, h.value));
        out.extend_from_slice(b"\r\n");
    }
    if let Some(c) = consumer {
        let _ = write!(out, "{}: {c}\r\n", shared.consumer_header);
    }
    let _ = write!(out, "x-request-id: {rid}\r\n");
    match prev_xff {
        Some(p) if !p.is_empty() => {
            out.extend_from_slice(b"x-forwarded-for: ");
            out.extend_from_slice(p);
            let _ = write!(out, ", {client_ip}\r\n");
        }
        _ => {
            let _ = write!(out, "x-forwarded-for: {client_ip}\r\n");
        }
    }
    out.extend_from_slice(b"x-forwarded-proto: http\r\n\r\n");
    let is_head = method == b"HEAD";
    buf.advance(head.len);
    // A request body already read in full goes out with the head.
    let body_now = match framing {
        Framing::Length(n) if n as usize <= buf.len() && n <= 64 * 1024 => {
            out.extend_from_slice(&buf[..n as usize]);
            buf.advance(n as usize);
            Framing::None
        }
        f => f,
    };

    // Send it: a pooled connection first, a fresh one if that fails before
    // any response byte arrives. Only requests without a body are retried.
    let up = shared.route_upstream[route_idx];
    let mut attempt = 0;
    let (mut upstream, resp) = loop {
        attempt += 1;
        // Take the pooled connection in its own statement: the pool must not
        // stay borrowed across the await below, where other requests run.
        let pooled_conn = worker.pools[up].borrow_mut().pop();
        let (mut conn, pooled) = match pooled_conn {
            Some(c) => (c, true),
            None => match connect(shared, worker, up).await {
                Ok(c) => (c, false),
                Err(_) => {
                    respond_error(
                        client,
                        502,
                        "upstream_unavailable",
                        "could not reach the upstream",
                        rid,
                        &[],
                        false,
                    )
                    .await?;
                    return Ok(Next::Close);
                }
            },
        };
        let sent = async {
            conn.write_all(out).await?;
            copy_body(body_now, client, buf, &mut conn, CLIENT_IDLE).await?;
            ubuf.clear();
            read_response_head(&mut conn, ubuf).await
        }
        .await;
        match sent {
            Ok(r) => break (conn, r),
            Err(e) => {
                let retry = pooled && attempt < 3 && body_now == Framing::None && ubuf.is_empty();
                if retry {
                    continue;
                }
                let (status, code, msg) = if e.kind() == io::ErrorKind::TimedOut {
                    (
                        504,
                        "upstream_timeout",
                        "the upstream did not answer in time",
                    )
                } else {
                    (502, "upstream_error", "the upstream connection failed")
                };
                respond_error(client, status, code, msg, rid, &[], false).await?;
                return Ok(Next::Close);
            }
        }
    };

    // Response framing and reuse.
    let ub: &[u8] = ubuf;
    let mut up_keepalive = resp.minor == 1;
    for h in &resp.hdrs {
        if eq_ic(slice(ub, h.name), "connection") {
            let v = slice(ub, h.value);
            if has_token(v, "close") {
                up_keepalive = false;
            } else if has_token(v, "keep-alive") {
                up_keepalive = true;
            }
        }
    }
    let no_body = is_head || resp.status == 204 || resp.status == 304 || resp.status < 200;
    let rframing = if no_body {
        Framing::None
    } else {
        match body_framing(ub, &resp.hdrs) {
            Ok(Framing::None) if !has_header(ub, &resp.hdrs, "content-length") => {
                Framing::UntilClose
            }
            Ok(f) => f,
            Err(_) => {
                respond_error(
                    client,
                    502,
                    "upstream_error",
                    "the upstream sent an invalid response",
                    rid,
                    &[],
                    false,
                )
                .await?;
                return Ok(Next::Close);
            }
        }
    };
    if rframing == Framing::UntilClose {
        keepalive = false;
        up_keepalive = false;
    }

    out.clear();
    let _ = write!(out, "HTTP/1.1 {} ", resp.status);
    out.extend_from_slice(slice(ub, resp.reason));
    out.extend_from_slice(b"\r\n");
    for h in &resp.hdrs {
        let name = slice(ub, h.name);
        if hop_by_hop(name) || eq_ic(name, "x-request-id") {
            continue;
        }
        out.extend_from_slice(name);
        out.extend_from_slice(b": ");
        out.extend_from_slice(slice(ub, h.value));
        out.extend_from_slice(b"\r\n");
    }
    let _ = write!(out, "x-request-id: {rid}\r\n");
    if let Some(d) = rate {
        let _ = write!(
            out,
            "ratelimit-limit: {}\r\nratelimit-remaining: {}\r\n",
            d.limit, d.remaining
        );
    }
    if !keepalive {
        out.extend_from_slice(b"connection: close\r\n");
    }
    out.extend_from_slice(b"\r\n");
    ubuf.advance(resp.len);
    // A body already read in full goes out in the same write as the head.
    let rframing = match rframing {
        Framing::Length(n) if n as usize <= ubuf.len() && n <= 64 * 1024 => {
            out.extend_from_slice(&ubuf[..n as usize]);
            ubuf.advance(n as usize);
            Framing::None
        }
        f => f,
    };
    client.write_all(out).await?;
    copy_body(rframing, &mut upstream, ubuf, client, UPSTREAM_READ).await?;

    // Return the upstream connection only when it is clean.
    if up_keepalive && ubuf.is_empty() {
        let mut pool = worker.pools[up].borrow_mut();
        if pool.len() < POOL_PER_UPSTREAM {
            pool.push(upstream);
        }
    }
    Ok(if keepalive {
        Next::KeepAlive
    } else {
        Next::Close
    })
}

fn has_header(buf: &[u8], hdrs: &[Hdr], name: &str) -> bool {
    hdrs.iter().any(|h| eq_ic(slice(buf, h.name), name))
}

async fn connect(shared: &Shared, worker: &Worker, up: usize) -> io::Result<TcpStream> {
    let targets = &shared.targets[up];
    let i = worker.next_target[up].get();
    worker.next_target[up].set(i.wrapping_add(1));
    let addr = targets[i % targets.len()];
    let s = timeout(UPSTREAM_CONNECT, TcpStream::connect(addr))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "connect timed out"))??;
    let _ = s.set_nodelay(true);
    Ok(s)
}

struct RespHead {
    len: usize,
    status: u16,
    reason: (usize, usize),
    minor: u8,
    hdrs: Vec<Hdr>,
}

/// Reads the next final response head, skipping `100 Continue` and other
/// informational responses.
async fn read_response_head(conn: &mut TcpStream, ubuf: &mut BytesMut) -> io::Result<RespHead> {
    loop {
        if !ubuf.is_empty() {
            let mut raw = [httparse::EMPTY_HEADER; MAX_HEADERS];
            let mut resp = httparse::Response::new(&mut raw);
            match resp.parse(ubuf) {
                Ok(httparse::Status::Complete(len)) => {
                    let status = resp.code.unwrap_or(502);
                    if (100..200).contains(&status) && status != 101 {
                        ubuf.advance(len);
                        continue;
                    }
                    let hdrs = resp
                        .headers
                        .iter()
                        .map(|h| Hdr {
                            name: span(ubuf, h.name.as_bytes()),
                            value: span(ubuf, h.value),
                        })
                        .collect();
                    return Ok(RespHead {
                        len,
                        status,
                        reason: span(ubuf, resp.reason.unwrap_or("").as_bytes()),
                        minor: resp.version.unwrap_or(1),
                        hdrs,
                    });
                }
                Ok(httparse::Status::Partial) if ubuf.len() >= MAX_HEAD => {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "head too large"));
                }
                Ok(httparse::Status::Partial) => {}
                Err(_) => {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "bad response"));
                }
            }
        }
        read_more(conn, ubuf, UPSTREAM_READ).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hdrs_of(raw: &[u8]) -> (Vec<Hdr>, usize) {
        let mut v = Vec::new();
        match parse_request(raw, &mut v).unwrap() {
            Parsed::Done(h) => (h.hdrs, h.len),
            Parsed::Partial => panic!("partial"),
        }
    }

    #[test]
    fn framing_rejects_smuggling_shapes() {
        let cases: &[(&[u8], Result<Framing, &str>)] = &[
            (b"GET / HTTP/1.1\r\nHost: a\r\n\r\n", Ok(Framing::None)),
            (b"POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\n\r\n", Ok(Framing::Length(5))),
            (b"POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n", Ok(Framing::Chunked)),
            (
                b"POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n",
                Err("both transfer-encoding and content-length"),
            ),
            (
                b"POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\n",
                Err("conflicting content-length"),
            ),
            (b"POST / HTTP/1.1\r\nHost: a\r\nContent-Length: +5\r\n\r\n", Err("invalid content-length")),
            (
                b"POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: gzip, chunked\r\n\r\n",
                Err("unsupported transfer-encoding"),
            ),
            (
                b"POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n\r\n",
                Err("repeated transfer-encoding"),
            ),
        ];
        for (raw, want) in cases {
            let (h, _) = hdrs_of(raw);
            assert_eq!(
                body_framing(raw, &h),
                *want,
                "{}",
                String::from_utf8_lossy(raw)
            );
        }
    }

    #[test]
    fn chunked_finds_the_end_across_reads() {
        let body = b"4\r\nWiki\r\n5;ext=1\r\npedia\r\n0\r\nX-Trailer: 1\r\n\r\nNEXT";
        for split in 1..body.len() {
            let mut c = Chunked::default();
            let a = c.advance(&body[..split]).unwrap();
            assert_eq!(a, split.min(body.len() - 4));
            let b = c.advance(&body[a..]).unwrap();
            assert!(c.done(), "split at {split}");
            assert_eq!(a + b, body.len() - 4);
        }
    }

    #[test]
    fn chunked_rejects_bad_framing() {
        for bad in [&b"zz\r\n"[..], b"4\r\nWikiXX", b"\r\n", b"4\nWiki\r\n"] {
            let mut c = Chunked::default();
            assert!(c.advance(bad).is_err(), "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn request_ids_must_be_plain() {
        assert!(valid_request_id(b"abc-123_x.y"));
        assert!(!valid_request_id(b""));
        assert!(!valid_request_id(b"a b"));
    }
}
