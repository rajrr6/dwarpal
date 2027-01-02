// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Dwarpal's own proxy core, the `core` engine.
//!
//! The design follows NGINX's: one worker thread per CPU core, each with its
//! own listening socket (`SO_REUSEPORT`, so the kernel spreads connections
//! across workers), its own single-threaded async runtime and its own pool of
//! upstream connections. Workers share only the live config (read through
//! [`Shared`], so admin changes apply at once), the rate limiter and stats.
//!
//! It speaks HTTP/1.0 and 1.1 over plain TCP with keep-alive and pipelining,
//! `Content-Length` and chunked bodies in both directions, and rejects the
//! header combinations used for request smuggling. It connects to
//! upstreams over plain TCP or TLS (rustls, with the system's trusted
//! certificates) and passes WebSocket and other upgrades through. On the
//! HTTPS listener it also speaks HTTP/2 to clients (negotiated with ALPN)
//! and, when turned on, HTTP/3 over QUIC; upstreams are always spoken to
//! over HTTP/1.1.

use crate::access_log::{self, AccessLog};
use crate::balance::{HashOn, InFlight};
use crate::config::{AuthMode, UpstreamConfig};
use crate::otel;
use crate::ratelimit::Decision;
use crate::router::{self, RouteMatch};
use crate::runtime::{Runtime, Shared};
use crate::stats::Event;
use bytes::{Buf, Bytes, BytesMut};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_rustls::client::TlsStream;

pub(crate) mod authcall;
mod h2up;

/// Largest request or response head accepted.
const MAX_HEAD: usize = 64 * 1024;
/// Most headers in one head.
const MAX_HEADERS: usize = 100;
/// Idle upstream connections kept per target, per worker.
const POOL_PER_TARGET: usize = 256;
/// Bodies up to this size that are already read go out in one write with
/// their head.
const COALESCE: u64 = 64 * 1024;
const CLIENT_IDLE: Duration = Duration::from_secs(60);
/// Once a request head has begun, all of it must arrive within this,
/// however slowly it trickles in. Without it a client sending one byte
/// every few seconds (slowloris) kept a connection for ever: 2,000 such
/// connections all stayed open in bench/load/extra.py. NGINX's
/// client_header_timeout is the same idea (60 s there).
const HEAD_DEADLINE: Duration = Duration::from_secs(20);
/// Connect and read timeouts for an upstream the config doesn't name, as
/// its defaults are.
const UPSTREAM_CONNECT: Duration = Duration::from_secs(5);
const UPSTREAM_READ: Duration = Duration::from_secs(60);

/// The connect and read timeouts of an upstream.
fn up_times(up: Option<&UpstreamConfig>) -> (Duration, Duration) {
    up.map_or((UPSTREAM_CONNECT, UPSTREAM_READ), |u| {
        (u.connect_timeout(), u.read_timeout())
    })
}

/// What one worker owns: idle upstream connections, by target. Plain and
/// TLS connections are kept apart, and TLS ones by server name too.
struct Worker {
    plain: RefCell<HashMap<SocketAddr, Vec<Up>>>,
    tls: RefCell<HashMap<(SocketAddr, String), Vec<Up>>>,
    /// HTTP/2 connections to `http2` upstreams, shared by requests as
    /// streams.
    h2: h2up::Pool,
}

impl Worker {
    fn take(&self, addr: SocketAddr, sni: Option<&str>) -> Option<Up> {
        match sni {
            None => self.plain.borrow_mut().get_mut(&addr).and_then(Vec::pop),
            Some(name) => self
                .tls
                .borrow_mut()
                .get_mut(&(addr, name.to_string()))
                .and_then(Vec::pop),
        }
    }

    fn give_back(&self, addr: SocketAddr, sni: Option<&str>, conn: Up) {
        if let Up::H2(_) = conn {
            // A finished HTTP/2 stream; its connection stays in `h2`.
            return;
        }
        let mut plain = self.plain.borrow_mut();
        let mut tls = self.tls.borrow_mut();
        let pool = match sni {
            None => plain.entry(addr).or_default(),
            Some(name) => tls.entry((addr, name.to_string())).or_default(),
        };
        if pool.len() < POOL_PER_TARGET {
            pool.push(conn);
        }
    }
}

/// A connection to an upstream, plain or TLS, or the answer side of one
/// HTTP/2 stream, which reads as an HTTP/1.1 response.
enum Up {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
    H2(Box<h2up::H2Recv>),
}

impl AsyncRead for Up {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Up::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Up::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
            Up::H2(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Up {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Up::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Up::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
            // The request body goes through `h2up::H2Send`.
            Up::H2(_) => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "an HTTP/2 stream's answer side is not written to",
            ))),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Up::Plain(s) => Pin::new(s).poll_flush(cx),
            Up::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
            Up::H2(_) => Poll::Ready(Ok(())),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Up::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Up::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
            Up::H2(_) => Poll::Ready(Ok(())),
        }
    }
}

/// TLS settings for upstream connections: the system's trusted
/// certificates (or `SSL_CERT_FILE`), HTTP/1.1 offered by ALPN.
pub(crate) fn tls_config() -> io::Result<Arc<rustls::ClientConfig>> {
    static CONFIG: OnceLock<Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| client_tls(b"http/1.1"))
        .clone()
        .map_err(io::Error::other)
}

/// As `tls_config`, offering HTTP/2 (`h2`) instead, for `http2` upstreams.
pub(crate) fn tls_config_h2() -> io::Result<Arc<rustls::ClientConfig>> {
    static CONFIG: OnceLock<Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| client_tls(b"h2"))
        .clone()
        .map_err(io::Error::other)
}

fn client_tls(alpn: &[u8]) -> Result<Arc<rustls::ClientConfig>, String> {
    let mut roots = rustls::RootCertStore::empty();
    let found = rustls_native_certs::load_native_certs()
        .map_err(|e| format!("cannot load trusted certificates: {e}"))?;
    for cert in found {
        let _ = roots.add(cert);
    }
    if roots.is_empty() {
        return Err("no trusted certificates found".to_string());
    }
    // ring, as Pingora's rustls build uses, with the fast key exchanges
    // first (see `certs::crypto_provider`). It lacks post-quantum key
    // exchange; that needs aws-lc-rs, a larger C dependency.
    let provider = Arc::new(crate::certs::crypto_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![alpn.to_vec()];
    Ok(Arc::new(config))
}

/// Set when the process starts shutting down: workers stop accepting and
/// close connections when their current request ends.
static STOPPING: AtomicBool = AtomicBool::new(false);
/// Requests being handled right now, across all workers.
static IN_FLIGHT: AtomicU64 = AtomicU64::new(0);

/// Asks the workers to stop: they accept nothing new and close each
/// connection after its current request.
pub fn begin_shutdown() {
    STOPPING.store(true, Ordering::SeqCst);
}

/// Requests in progress, for graceful shutdown.
pub fn in_flight() -> u64 {
    IN_FLIGHT.load(Ordering::SeqCst)
}

/// Runs alongside Pingora's server, which still handles signals, the admin
/// API and health checks. On SIGTERM it waits out the grace period (workers
/// keep accepting), then stops the workers taking new requests and waits for
/// the ones in progress, up to `timeout`.
pub struct Drain {
    pub grace: Duration,
    pub timeout: Duration,
}

#[async_trait::async_trait]
impl pingora::services::background::BackgroundService for Drain {
    async fn start(&self, shutdown: pingora::server::ShutdownWatch) {
        let (grace, timeout) = (self.grace, self.timeout);
        // Pingora drops async tasks the moment it shuts its runtimes down,
        // but waits up to the shutdown timeout for blocking ones. So the
        // watcher is a blocking task from the start: one started only after
        // the signal could lose the race and never run.
        let _ = tokio::task::spawn_blocking(move || {
            while !*shutdown.borrow() {
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(grace);
            begin_shutdown();
            let deadline = Instant::now() + timeout;
            while in_flight() > 0 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
        })
        .await;
    }
}

/// Starts one worker thread per configured thread (default: one per CPU)
/// on `listen`. The threads run until the process exits.
/// The HTTPS side of the core engine: TCP with TLS (HTTP/1.1 and HTTP/2)
/// and, when `quic` is set, HTTP/3 over QUIC on the same address.
pub struct Https {
    pub addr: SocketAddr,
    pub tls: Arc<rustls::ServerConfig>,
    pub quic: Option<quinn::ServerConfig>,
}

pub fn start(
    shared: Arc<Shared>,
    listen: SocketAddr,
    https: Option<Https>,
    threads: Option<usize>,
) -> io::Result<Vec<std::thread::JoinHandle<()>>> {
    if let Some(h) = &https
        && h.quic.is_some()
    {
        let _ = ALT_SVC.set(format!("h3=\":{}\"; ma=86400", h.addr.port()));
    }
    let threads = threads.unwrap_or_else(|| {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
    });
    let mut handles = Vec::new();
    for i in 0..threads {
        let shared = Arc::clone(&shared);
        // One socket per worker: the kernel spreads new connections across
        // them. A single shared socket measured slower, with most
        // connections landing on one worker.
        let listener = bind(listen)?;
        let tls_listener = match &https {
            Some(h) => Some((bind(h.addr)?, Arc::clone(&h.tls))),
            None => None,
        };
        // QUIC too gets one UDP socket per worker. The kernel sends all
        // packets from one client address to the same socket, so a
        // connection stays on one worker (connection migration is off).
        let quic = match &https {
            Some(Https {
                addr,
                quic: Some(q),
                ..
            }) => Some((bind_udp(*addr)?, q.clone())),
            _ => None,
        };
        handles.push(
            std::thread::Builder::new()
                .name(format!("dwarpal-core-{i}"))
                .spawn(move || worker_main(shared, listener, tls_listener, quic))?,
        );
    }
    Ok(handles)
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

fn bind_udp(addr: SocketAddr) -> io::Result<std::net::UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::for_address(addr), Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    Ok(socket.into())
}

/// The TLS side of the HTTPS listener, with its certificate from `certs`.
/// With `http2`, clients may pick HTTP/2 as well as HTTP/1.1. Only the key
/// exchanges in `key_exchange` are offered; see
/// `certs::server_crypto_provider`.
pub fn server_tls_config(
    certs: Arc<crate::certs::CertResolver>,
    http2: bool,
    client_auth: Option<Arc<dyn rustls::server::danger::ClientCertVerifier>>,
    key_exchange: &[crate::config::KeyExchange],
) -> io::Result<Arc<rustls::ServerConfig>> {
    let provider = Arc::new(crate::certs::server_crypto_provider(key_exchange));
    let alpn_challenges = certs.takes_alpn_challenges();
    let builder = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?;
    let builder = match client_auth {
        Some(v) => builder.with_client_cert_verifier(v),
        None => builder.with_no_client_auth(),
    };
    let mut config = builder.with_cert_resolver(certs);
    config.alpn_protocols = if http2 {
        vec![b"h2".to_vec(), b"http/1.1".to_vec()]
    } else {
        vec![b"http/1.1".to_vec()]
    };
    if alpn_challenges {
        // Last, so a browser never picks it.
        config
            .alpn_protocols
            .push(crate::certs::ACME_TLS_ALPN.to_vec());
    }
    Ok(Arc::new(config))
}

/// The QUIC side of the HTTPS listener, for HTTP/3: TLS 1.3 only, as QUIC
/// requires.
pub fn quic_server_config(
    certs: Arc<crate::certs::CertResolver>,
    client_auth: Option<Arc<dyn rustls::server::danger::ClientCertVerifier>>,
    key_exchange: &[crate::config::KeyExchange],
) -> io::Result<quinn::ServerConfig> {
    let provider = Arc::new(crate::certs::server_crypto_provider(key_exchange));
    let builder = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?;
    let builder = match client_auth {
        Some(v) => builder.with_client_cert_verifier(v),
        None => builder.with_no_client_auth(),
    };
    let mut tls = builder.with_cert_resolver(certs);
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let crypto =
        quinn::crypto::rustls::QuicServerConfig::try_from(tls).map_err(io::Error::other)?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_concurrent_bidi_streams(quinn::VarInt::from_u32(H2_STREAMS))
        .max_concurrent_uni_streams(quinn::VarInt::from_u32(8))
        .max_idle_timeout(Some(
            quinn::IdleTimeout::try_from(CLIENT_IDLE).map_err(io::Error::other)?,
        ));
    config.transport_config(Arc::new(transport));
    config.migration(false);
    Ok(config)
}

/// How long a client gets to finish the TLS handshake.
const TLS_HANDSHAKE: Duration = Duration::from_secs(10);

/// What a cleartext HTTP/2 client sends first (RFC 9113, section 3.4).
const H2_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

/// Whether a cleartext connection starts with the HTTP/2 preface (h2c
/// with prior knowledge). It only looks; the bytes stay to be read.
async fn h2_preface(stream: &TcpStream) -> bool {
    let deadline = Instant::now() + TLS_HANDSHAKE;
    let mut buf = [0u8; 24];
    loop {
        let n = match tokio::time::timeout_at(deadline.into(), stream.peek(&mut buf)).await {
            Ok(Ok(n)) => n,
            _ => return false,
        };
        if n == 0 || buf[..n] != H2_PREFACE[..n] {
            return false;
        }
        if n == H2_PREFACE.len() {
            return true;
        }
        // Only part of it so far.
        tokio::time::sleep(Duration::from_millis(2)).await;
        if Instant::now() >= deadline {
            return false;
        }
    }
}

fn worker_main(
    shared: Arc<Shared>,
    listener: std::net::TcpListener,
    tls: Option<(std::net::TcpListener, Arc<rustls::ServerConfig>)>,
    quic: Option<(std::net::UdpSocket, quinn::ServerConfig)>,
) {
    // Checking for I/O every 31 tasks instead of tokio's default 61
    // measured 5 to 10% faster here.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .event_interval(31)
        .build()
        .expect("worker runtime");
    let local = tokio::task::LocalSet::new();
    let worker = Rc::new(Worker {
        plain: RefCell::new(HashMap::new()),
        tls: RefCell::new(HashMap::new()),
        h2: RefCell::new(HashMap::new()),
    });
    local.block_on(&rt, async move {
        let listener = TcpListener::from_std(listener).expect("listener");
        if let Some((socket, config)) = quic {
            match quinn::Endpoint::new(
                quinn::EndpointConfig::default(),
                Some(config),
                socket,
                Arc::new(quinn::TokioRuntime),
            ) {
                Ok(endpoint) => {
                    tokio::task::spawn_local(serve_quic(
                        endpoint,
                        Arc::clone(&shared),
                        Rc::clone(&worker),
                    ));
                }
                Err(e) => log::error!("cannot start HTTP/3: {e}"),
            }
        }
        let (tls_listener, acceptor) = match tls {
            Some((l, config)) => (
                Some(TcpListener::from_std(l).expect("TLS listener")),
                Some(tokio_rustls::TlsAcceptor::from(config)),
            ),
            None => (None, None),
        };
        // Read at start only, as the listeners are.
        let h2c = shared.current().cfg.server.h2c;
        let mut tick = tokio::time::interval(Duration::from_millis(200));
        while !STOPPING.load(Ordering::Relaxed) {
            let (accepted, https) = tokio::select! {
                a = listener.accept() => (a, false),
                a = async {
                    match &tls_listener {
                        Some(l) => l.accept().await,
                        None => std::future::pending().await,
                    }
                } => (a, true),
                _ = tick.tick() => continue,
            };
            let (stream, peer) = match accepted {
                Ok(c) => c,
                Err(e) => {
                    // Out of file descriptors and the like: back off briefly.
                    log::warn!("accept failed: {e}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            };
            let _ = stream.set_nodelay(true);
            let shared = Arc::clone(&shared);
            let worker = Rc::clone(&worker);
            if https {
                let acceptor = acceptor.clone().expect("acceptor with TLS listener");
                tokio::task::spawn_local(async move {
                    if let Ok(Ok(mut tls)) = timeout(TLS_HANDSHAKE, acceptor.accept(stream)).await {
                        let session = tls.get_ref().1;
                        let alpn = session.alpn_protocol();
                        // The verified client certificate, if one was sent.
                        let client_cert = session
                            .peer_certificates()
                            .and_then(|c| c.first())
                            .map(|c| crate::auth::cert_print(c));
                        if alpn == Some(crate::certs::ACME_TLS_ALPN) {
                            // The certificate authority's TLS-ALPN-01 check:
                            // the handshake was the whole answer.
                            let _ = tls.shutdown().await;
                        } else if alpn == Some(b"h2") {
                            let _ = serve_h2(tls, peer, true, client_cert, shared, worker).await;
                        } else {
                            let _ = serve(tls, peer, true, client_cert, &shared, &worker).await;
                        }
                    }
                });
            } else {
                tokio::task::spawn_local(async move {
                    if h2c && h2_preface(&stream).await {
                        let _ = serve_h2(stream, peer, false, None, shared, worker).await;
                    } else {
                        let _ = serve(stream, peer, false, None, &shared, &worker).await;
                    }
                });
            }
        }
        // Close the sockets so the kernel stops queueing connections for this
        // worker, and let the connections still open finish.
        drop(listener);
        drop(tls_listener);
        std::future::pending::<()>().await;
    });
}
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

impl Framing {
    /// The body's size, when the head said it.
    fn length(self) -> Option<u64> {
        match self {
            Framing::Length(n) => Some(n),
            _ => None,
        }
    }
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

/// Like `eq_ic`, but `_` and `-` count as the same. Many upstreams (CGI,
/// PHP, Django, Rails) read `x_consumer_name` as `x-consumer-name`, so a
/// header the gateway sets must not get through under either spelling.
pub(crate) fn eq_hdr(a: &[u8], b: &str) -> bool {
    let fold = |c: u8| {
        if c == b'_' {
            b'-'
        } else {
            c.to_ascii_lowercase()
        }
    };
    a.len() == b.len() && a.iter().zip(b.bytes()).all(|(&x, y)| fold(x) == fold(y))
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
            // Repeats are refused even when they agree, as NGINX does: two
            // servers may read "0" and "0000" differently.
            if length.is_some() {
                return Err("repeated content-length");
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
    /// Where the trailer section starts in the bytes of the last `decode`
    /// call: 0 when it started earlier, `usize::MAX` when not reached yet.
    trailer_at: usize,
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
        self.decode(data, &mut |_| {})
    }

    /// Like `advance`, and hands each piece of chunk data to `on_data`.
    fn decode(
        &mut self,
        data: &[u8],
        on_data: &mut dyn FnMut(&[u8]),
    ) -> Result<usize, &'static str> {
        use ChunkState::*;
        self.trailer_at = match self.state {
            TrailerStart | TrailerLine | TrailerLf | EndLf | Done => 0,
            _ => usize::MAX,
        };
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
                    if self.size == 0 {
                        self.state = TrailerStart;
                        self.trailer_at = i + 1;
                    } else {
                        self.state = Data;
                    }
                }
                Data => {
                    let take = (self.size.min((data.len() - i) as u64)) as usize;
                    on_data(&data[i..i + take]);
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

/// Sees each piece of a body as it passes, without its chunk framing.
type Tap<'a> = Option<&'a mut dyn FnMut(&[u8])>;

/// Forwards one body from `src` (with `buf` holding bytes already read) to
/// `dst`. On return `buf` holds any bytes past the body. With `rechunk`, a
/// body that ends when `src` closes is sent to `dst` chunked, so the client
/// connection can stay open. With `drop_trailers`, a chunked body's trailer
/// fields are not passed on: a client must not be able to add header fields
/// after the gateway has checked and rewritten the head.
#[allow(clippy::too_many_arguments)]
async fn copy_body<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    framing: Framing,
    src: &mut R,
    buf: &mut BytesMut,
    dst: &mut W,
    read_timeout: Duration,
    rechunk: bool,
    drop_trailers: bool,
    mut tap: Tap<'_>,
) -> io::Result<()> {
    match framing {
        Framing::None => Ok(()),
        Framing::Length(mut left) => loop {
            if !buf.is_empty() {
                let take = left.min(buf.len() as u64) as usize;
                if let Some(t) = tap.as_mut() {
                    t(&buf[..take]);
                }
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
                    let n = match tap.as_mut() {
                        Some(t) => c.decode(buf, &mut **t),
                        None => c.advance(buf),
                    }
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                    let keep = if drop_trailers {
                        n.min(c.trailer_at)
                    } else {
                        n
                    };
                    dst.write_all(&buf[..keep]).await?;
                    buf.advance(n);
                }
                if c.done() {
                    if drop_trailers {
                        // The last chunk went out; end the empty trailer.
                        dst.write_all(b"\r\n").await?;
                    }
                    return Ok(());
                }
                read_more(src, buf, read_timeout).await?;
            }
        }
        Framing::UntilClose => loop {
            if !buf.is_empty() {
                if let Some(t) = tap.as_mut() {
                    t(buf);
                }
                if rechunk {
                    let size = format!("{:x}\r\n", buf.len());
                    dst.write_all(size.as_bytes()).await?;
                    dst.write_all(buf).await?;
                    dst.write_all(b"\r\n").await?;
                } else {
                    dst.write_all(buf).await?;
                }
                buf.clear();
            }
            buf.reserve(16 * 1024);
            let n = timeout(read_timeout, src.read_buf(buf))
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "read timed out"))??;
            if n == 0 {
                if rechunk {
                    dst.write_all(b"0\r\n\r\n").await?;
                }
                return Ok(());
            }
        },
    }
}

async fn read_more<R: AsyncRead + Unpin>(
    src: &mut R,
    buf: &mut BytesMut,
    t: Duration,
) -> io::Result<()> {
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

/// Whether an error means the peer closed or reset the connection, as an
/// upstream does to a pooled connection it timed out while idle.
fn closed_by_peer(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::NotConnected
    )
}

fn valid_request_id(v: &[u8]) -> bool {
    !v.is_empty()
        && v.len() <= 128
        && v.iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// What one request did, for stats and the access log.
struct ReqLog {
    start: Instant,
    method: String,
    path: String,
    /// The query, user-agent and referer, kept only for attack detection.
    query: String,
    user_agent: String,
    referer: String,
    /// `X-Forwarded-For`, kept for attack detection behind trusted proxies.
    forwarded_for: String,
    /// The browser marked the request as sent by another site.
    cross_site: bool,
    request_id: String,
    route: Option<usize>,
    consumer: Option<String>,
    /// How the consumer proved who it is: `api_key`, `jwt:<issuer>`,
    /// `mtls` or `basic`. Names from different sources can be the same.
    consumer_auth: Option<String>,
    status: u16,
    outcome: &'static str,
    error: Option<String>,
    /// HTTP version the client spoke: `1.0`, `1.1`, `2` or `3`.
    proto: &'static str,
    https: bool,
    /// The request's trace, when tracing is on.
    trace: Option<otel::TraceContext>,
    /// The host header, kept only when tracing is on.
    host: String,
    target: Option<SocketAddr>,
    /// CORS headers for the gateway's own answers to an allowed origin.
    cors: Vec<(String, String)>,
    /// A gRPC request: the gateway's own refusals go out as gRPC status.
    grpc: bool,
    /// The `grpc-status` of the answer, from its trailers or head.
    grpc_status: Option<u32>,
    /// A gRPC-Web request: refusals go out trailers-only in its flavour.
    web: Option<crate::grpc::Web>,
}

impl ReqLog {
    fn new() -> ReqLog {
        ReqLog {
            start: Instant::now(),
            method: String::with_capacity(8),
            path: String::with_capacity(64),
            query: String::new(),
            user_agent: String::new(),
            referer: String::new(),
            forwarded_for: String::new(),
            cross_site: false,
            request_id: String::with_capacity(32),
            route: None,
            consumer: None,
            consumer_auth: None,
            status: 0,
            outcome: "proxied",
            error: None,
            proto: "1.1",
            https: false,
            trace: None,
            host: String::new(),
            target: None,
            cors: Vec::new(),
            grpc: false,
            grpc_status: None,
            web: None,
        }
    }

    fn reset(&mut self) {
        self.start = Instant::now();
        self.method.clear();
        self.path.clear();
        self.query.clear();
        self.user_agent.clear();
        self.referer.clear();
        self.forwarded_for.clear();
        self.cross_site = false;
        self.request_id.clear();
        self.route = None;
        self.consumer = None;
        self.consumer_auth = None;
        self.cors.clear();
        self.status = 0;
        self.outcome = "proxied";
        self.error = None;
        self.proto = "1.1";
        self.trace = None;
        self.host.clear();
        self.target = None;
        self.grpc = false;
        self.grpc_status = None;
        self.web = None;
    }

    fn record(&mut self, shared: &Shared, rt: &Runtime, client_ip: &str) {
        let route = self.route.map(|i| &rt.cfg.routes[i]);
        if let Some(ctx) = self.trace.take()
            && let Some(tracer) = otel::tracer()
            && !matches!(self.outcome, "health" | "acme_challenge")
        {
            tracer.finish(
                ctx,
                &otel::RequestSpan {
                    method: &self.method,
                    path: &self.path,
                    https: self.https,
                    protocol: self.proto,
                    host: &self.host,
                    client_ip,
                    request_id: &self.request_id,
                    route: route.map(|r| r.name.as_str()),
                    route_prefix: route.map(|r| r.path_prefix.as_str()),
                    upstream: route.map(|r| r.upstream.as_str()),
                    target: self.target,
                    consumer: self.consumer.as_deref(),
                    status: self.status,
                    outcome: self.outcome,
                    error: self.error.as_deref(),
                    duration: self.start.elapsed(),
                },
            );
        }
        let ts_ms = access_log::now_ms();
        let duration_ms = self.start.elapsed().as_secs_f64() * 1000.0;
        access_log::emit(rt.cfg.server.access_log, &rt.log_sinks, self.route, || {
            AccessLog {
                ts: access_log::format_unix_millis(ts_ms as i64),
                request_id: &self.request_id,
                client_ip: Some(client_ip.to_string()),
                method: &self.method,
                path: &self.path,
                route: route.map(|r| r.name.as_str()),
                upstream: route.map(|r| r.upstream.as_str()),
                consumer: self.consumer.as_deref(),
                status: self.status,
                duration_ms,
                outcome: self.outcome,
                error: self.error.clone(),
                grpc_status: self.grpc_status,
            }
        });
        if rt.attacks_for(self.route).is_some()
            && !matches!(self.outcome, "health" | "acme_challenge")
            && let Ok(peer) = client_ip.parse::<std::net::IpAddr>()
        {
            let ip = crate::iplist::client_ip(
                peer,
                std::iter::once(self.forwarded_for.as_bytes()).filter(|v| !v.is_empty()),
                &rt.trusted_proxies,
            );
            let project = self.route.and_then(|i| rt.policy.project_of(i));
            shared.attacks.observe(
                &rt.policy.for_project(project).attacks,
                project,
                &rt.attack_ignore,
                &rt.trusted_proxies,
                &crate::attacks::Seen {
                    ts_ms,
                    ip,
                    method: &self.method,
                    path: &self.path,
                    query: &self.query,
                    user_agent: &self.user_agent,
                    referer: &self.referer,
                    route: route.map(|r| r.name.as_str()),
                    status: self.status,
                    outcome: self.outcome,
                    cross_site: self.cross_site,
                    block_in: crate::attacks::block_scope(&rt.cfg, project),
                },
            );
        }
        if self.outcome != "health" {
            shared.stats.record(Event {
                ts_ms,
                request_id: &self.request_id,
                method: &self.method,
                path: &self.path,
                route: route.map(|r| r.name.as_str()),
                consumer: self.consumer.as_deref(),
                by_key: self.consumer_auth.as_deref() == Some("api_key"),
                status: self.status,
                duration_ms,
                outcome: self.outcome,
            });
        }
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Error",
    }
}

/// Writes a JSON error response, like the Pingora engine's, and notes it
/// in the request's log.
#[allow(clippy::too_many_arguments)]
async fn respond_error<C: AsyncWrite + Unpin>(
    client: &mut C,
    log: &mut ReqLog,
    status: u16,
    error: &'static str,
    message: &str,
    extra: &[(&str, String)],
    keepalive: bool,
) -> io::Result<()> {
    log.status = status;
    log.outcome = error;
    if log.grpc
        && let Some(web) = log.web
    {
        // gRPC-Web reads a refusal from the head, as gRPC does.
        log.grpc_status = Some(crate::grpc::status_for_http(status));
        let mut out = Vec::with_capacity(256);
        out.extend_from_slice(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n");
        for (k, v) in crate::grpc::trailers_only(status, message, Some(web)) {
            let _ = write!(out, "{k}: {v}\r\n");
        }
        let _ = write!(out, "x-request-id: {}\r\n", log.request_id);
        for (k, v) in extra
            .iter()
            .map(|(k, v)| (*k, v))
            .chain(log.cors.iter().map(|(k, v)| (k.as_str(), v)))
        {
            let _ = write!(out, "{k}: {v}\r\n");
        }
        if !keepalive {
            out.extend_from_slice(b"connection: close\r\n");
        }
        out.extend_from_slice(b"\r\n");
        return client.write_all(&out).await;
    }
    let body = error_body(error, message, &log.request_id);
    let mut out = Vec::with_capacity(256 + body.len());
    let _ = write!(
        out,
        "HTTP/1.1 {status} {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nx-request-id: {}\r\n",
        reason(status),
        body.len(),
        log.request_id
    );
    for (k, v) in extra
        .iter()
        .map(|(k, v)| (*k, v))
        .chain(log.cors.iter().map(|(k, v)| (k.as_str(), v)))
    {
        let _ = write!(out, "{k}: {v}\r\n");
    }
    if !keepalive {
        out.extend_from_slice(b"connection: close\r\n");
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(body.as_bytes());
    client.write_all(&out).await
}

/// A request id unique to this process: a random prefix and a counter.
fn new_request_id(into: &mut String) {
    static PREFIX: OnceLock<String> = OnceLock::new();
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let prefix = PREFIX.get_or_init(|| {
        let mut b = [0u8; 6];
        let _ = getrandom::fill(&mut b);
        hex::encode(b)
    });
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let _ = std::fmt::Write::write_fmt(into, format_args!("{prefix}-{n:010x}"));
}

/// What one request left the connection fit for.
#[derive(PartialEq, Eq)]
enum Next {
    KeepAlive,
    Close,
}

/// Per-connection buffers, reused for every request on it.
struct Conn {
    buf: BytesMut,
    ubuf: BytesMut,
    out: Vec<u8>,
    hdrs: Vec<Hdr>,
    client_ip: String,
    /// The client came in over TLS.
    https: bool,
    /// SHA-256 of the client's verified certificate (mutual TLS).
    client_cert: Option<[u8; 32]>,
}

async fn serve<C: AsyncRead + AsyncWrite + Unpin>(
    mut client: C,
    peer: SocketAddr,
    https: bool,
    client_cert: Option<[u8; 32]>,
    shared: &Shared,
    worker: &Worker,
) -> io::Result<()> {
    let mut c = Conn {
        buf: BytesMut::with_capacity(8 * 1024),
        ubuf: BytesMut::with_capacity(8 * 1024),
        out: Vec::with_capacity(1024),
        hdrs: Vec::with_capacity(32),
        client_ip: peer.ip().to_string(),
        https,
        client_cert,
    };
    let mut log = ReqLog::new();
    loop {
        // Read until a whole request head is in the buffer.
        let mut head_started = (!c.buf.is_empty()).then(std::time::Instant::now);
        let head = loop {
            if !c.buf.is_empty() {
                match parse_request(&c.buf, &mut c.hdrs) {
                    Ok(Parsed::Done(h)) => break h,
                    Ok(Parsed::Partial) if c.buf.len() >= MAX_HEAD => {
                        log.reset();
                        new_request_id(&mut log.request_id);
                        let _ = respond_error(
                            &mut client,
                            &mut log,
                            431,
                            "bad_request",
                            "request head too large",
                            &[],
                            false,
                        )
                        .await;
                        return Ok(());
                    }
                    Ok(Parsed::Partial) => {}
                    Err(e) => {
                        log.reset();
                        new_request_id(&mut log.request_id);
                        let _ =
                            respond_error(&mut client, &mut log, 400, "bad_request", e, &[], false)
                                .await;
                        return Ok(());
                    }
                }
            } else if STOPPING.load(Ordering::Relaxed) {
                return Ok(());
            }
            if c.buf.capacity() - c.buf.len() < 2048 {
                c.buf.reserve(8 * 1024);
            }
            let wait = match head_started {
                None => CLIENT_IDLE,
                Some(t) => match HEAD_DEADLINE.checked_sub(t.elapsed()) {
                    Some(left) if !left.is_zero() => left,
                    _ => return Ok(()),
                },
            };
            match timeout(wait, client.read_buf(&mut c.buf)).await {
                Ok(Ok(0)) | Err(_) => return Ok(()),
                Ok(Ok(_)) => {
                    head_started.get_or_insert_with(std::time::Instant::now);
                }
                Ok(Err(e)) => return Err(e),
            }
        };
        IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
        log.reset();
        if head.minor == 0 {
            log.proto = "1.0";
        }
        let rt = shared.current();
        let result = handle(&mut client, &mut c, &head, &mut log, &rt, shared, worker).await;
        if let Err(e) = &result {
            if log.status == 0 {
                log.outcome = "client_closed";
            }
            log.error = Some(e.to_string());
        }
        log.record(shared, &rt, &c.client_ip);
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
        c.hdrs = head.hdrs;
        if result? == Next::Close || STOPPING.load(Ordering::Relaxed) {
            return Ok(());
        }
    }
}

/// Checks one request against the live config: routing, API key, rate
/// limit and a healthy target. Either the gateway answers it itself, or the
/// upstream request head is left in `c.out`. The request is not consumed
/// from `c.buf`.
async fn prepare<'r>(
    c: &mut Conn,
    head: &ReqHead,
    log: &mut ReqLog,
    rt: &'r Runtime,
    shared: &Shared,
) -> Plan<'r> {
    let b: &[u8] = &c.buf;
    let method = slice(b, head.method);
    let target = slice(b, head.target);
    log.method
        .push_str(std::str::from_utf8(method).unwrap_or("?"));
    let target_str = std::str::from_utf8(target).unwrap_or("");
    log.path
        .push_str(target_str.split('?').next().unwrap_or(""));
    let attacks = rt.attacks_anywhere();
    if attacks && let Some((_, q)) = target_str.split_once('?') {
        log.query.push_str(q);
    }

    // Keep-alive, host, request id and body framing from the headers.
    let mut keepalive = head.minor == 1;
    let mut host: &[u8] = b"";
    let mut host_count = 0;
    let mut upgrade = false;
    let mut upgrade_to: Option<(usize, usize)> = None;
    let tracer = otel::tracer();
    let mut incoming = otel::Incoming::default();
    for h in &head.hdrs {
        let name = slice(b, h.name);
        let value = slice(b, h.value);
        if tracer.is_some() && eq_ic(name, "traceparent") {
            incoming.traceparent(value);
        } else if tracer.is_some() && eq_ic(name, "tracestate") {
            incoming.tracestate(value);
        } else if eq_ic(name, "connection") {
            if has_token(value, "close") {
                keepalive = false;
            } else if has_token(value, "keep-alive") {
                keepalive = true;
            }
            if has_token(value, "upgrade") {
                upgrade = true;
            }
        } else if eq_ic(name, "upgrade") {
            upgrade_to = Some(h.value);
        } else if eq_ic(name, "host") {
            host = value;
            host_count += 1;
        } else if attacks && eq_ic(name, "user-agent") {
            log.user_agent
                .push_str(std::str::from_utf8(value).unwrap_or(""));
        } else if attacks && eq_ic(name, "referer") {
            log.referer
                .push_str(std::str::from_utf8(value).unwrap_or(""));
        } else if attacks && eq_ic(name, "sec-fetch-site") {
            log.cross_site = value.trim_ascii().eq_ignore_ascii_case(b"cross-site");
        } else if attacks && !rt.trusted_proxies.is_empty() && eq_ic(name, "x-forwarded-for") {
            // Several headers read as one list, in order.
            if !log.forwarded_for.is_empty() {
                log.forwarded_for.push(',');
            }
            log.forwarded_for
                .push_str(std::str::from_utf8(value).unwrap_or(""));
        } else if eq_ic(name, "x-request-id")
            && log.request_id.is_empty()
            && valid_request_id(value)
        {
            log.request_id
                .push_str(std::str::from_utf8(value).unwrap_or(""));
        }
    }
    if log.request_id.is_empty() {
        new_request_id(&mut log.request_id);
    }
    log.https = c.https;
    if let Some(t) = tracer {
        log.trace = Some(t.start(incoming));
        log.host.push_str(std::str::from_utf8(host).unwrap_or(""));
    }
    let framing = match body_framing(b, &head.hdrs) {
        Ok(f) => f,
        Err(e) => {
            return Plan::Answer(Answer::Error {
                status: 400,
                error: "bad_request",
                message: e,
                extra: Vec::new(),
                reuse: false,
            });
        }
    };
    // HTTP/1.0 has no chunked coding (RFC 9112 6.1): an upstream may read the
    // body another way, so refuse rather than guess.
    if head.minor == 0 && framing == Framing::Chunked {
        return Plan::Answer(Answer::Error {
            status: 400,
            error: "bad_request",
            message: "transfer-encoding is not allowed in HTTP/1.0",
            extra: Vec::new(),
            reuse: false,
        });
    }
    if (head.minor == 1 && host_count != 1) || host_count > 1 {
        return Plan::Answer(Answer::Error {
            status: 400,
            error: "bad_request",
            message: "a request needs exactly one host header",
            extra: Vec::new(),
            reuse: false,
        });
    }
    // An upgrade (WebSocket and the like) needs both headers.
    let upgrade_to = if upgrade { upgrade_to } else { None };
    if !target_str.starts_with('/') || std::str::from_utf8(method).is_err() {
        return Plan::Answer(Answer::Error {
            status: 400,
            error: "bad_request",
            message: "the request could not be read",
            extra: Vec::new(),
            reuse: false,
        });
    }
    let method_str = std::str::from_utf8(method).unwrap_or("");
    let path = target_str.split('?').next().unwrap_or("/");
    let host_str = std::str::from_utf8(host).unwrap_or("");

    // When the gateway answers itself, the request's body (if any) has not
    // been read, so the connection stays open only without one.
    let can_reuse = keepalive && framing == Framing::None;

    // Route only on a path the upstream cannot read another way.
    if let Some(message) = router::path_problem(path) {
        return Plan::Answer(Answer::Error {
            status: 400,
            error: "bad_request",
            message,
            extra: Vec::new(),
            reuse: can_reuse,
        });
    }

    if path == rt.cfg.server.health_path {
        return Plan::Answer(Answer::Health { reuse: can_reuse });
    }
    if let Some(body) = crate::certs::challenge_answer(path) {
        // The certificate authority checking that this gateway serves the
        // domain (ACME HTTP-01).
        return Plan::Answer(Answer::Challenge {
            body,
            reuse: can_reuse,
        });
    }
    let find_header = |n: &str| {
        head.hdrs
            .iter()
            .find(|h| eq_ic(slice(b, h.name), n))
            .and_then(|h| std::str::from_utf8(slice(b, h.value)).ok())
    };
    log.web = find_header("content-type").and_then(|v| crate::grpc::web_kind(v.as_bytes()));
    if log.web.is_some() {
        log.grpc = true;
    }
    let route_idx = match rt.router.find(host_str, method_str, path) {
        RouteMatch::Found(i) => i,
        // A CORS preflight asks about another method: it belongs to the
        // route that method would reach.
        RouteMatch::MethodNotAllowed
            if let Some(m) = find_header("access-control-request-method")
                .filter(|_| method_str == "OPTIONS")
                && let RouteMatch::Found(i) = rt.router.find(host_str, m.trim(), path)
                && rt.shapes[i].as_ref().is_some_and(|s| s.has_cors()) =>
        {
            i
        }
        RouteMatch::MethodNotAllowed => {
            return Plan::Answer(Answer::Error {
                status: 405,
                error: "method_not_allowed",
                message: "method not allowed on this route",
                extra: Vec::new(),
                reuse: can_reuse,
            });
        }
        RouteMatch::NotFound => {
            return Plan::Answer(Answer::Error {
                status: 404,
                error: "no_route",
                message: "no route matches this request",
                extra: Vec::new(),
                reuse: can_reuse,
            });
        }
    };
    log.route = Some(route_idx);
    let route = &rt.cfg.routes[route_idx];
    // The client's address: the peer, or read past trusted proxies.
    let client_addr = || {
        let peer: std::net::IpAddr = c.client_ip.parse().ok()?;
        Some(crate::iplist::client_ip(
            peer,
            head.hdrs
                .iter()
                .filter(|h| eq_ic(slice(b, h.name), "x-forwarded-for"))
                .map(|h| slice(b, h.value)),
            &rt.trusted_proxies,
        ))
    };
    let limit_ip = || {
        client_addr()
            .map(crate::iplist::limit_ip)
            .unwrap_or_default()
    };
    // A client blocked after an attack, on this route's project or on
    // every route. Health checks and ACME still pass.
    // With nothing blocked, skip finding the client address.
    if shared.attacks.blocked_now() > 0
        && let Some(ip) = client_addr()
        && let Some(secs) = shared
            .attacks
            .blocked_for(ip, &route.project, access_log::now_ms())
    {
        return Plan::Answer(Answer::Error {
            status: 403,
            error: "blocked",
            message: "this address is blocked after an attack; try again later",
            extra: vec![("retry-after", secs.to_string())],
            reuse: can_reuse,
        });
    }
    if let Some(rules) = &rt.ip_rules[route_idx]
        && !rules.admits(client_addr())
    {
        return Plan::Answer(Answer::Error {
            status: 403,
            error: "forbidden",
            message: "this address may not use this route",
            extra: Vec::new(),
            reuse: can_reuse,
        });
    }
    // A limit per address before any sign-in, so failed ones count too.
    if let Some(limit) = &route.ip_rate_limit {
        let d = shared
            .limiter
            .check(&format!("{}|pre-ip:{}", route.name, limit_ip()), limit);
        if !d.allowed {
            return Plan::Answer(Answer::Error {
                status: 429,
                error: "rate_limited",
                message: "too many requests",
                extra: d.refusal_headers().to_vec(),
                reuse: can_reuse,
            });
        }
    }

    // Request shaping that needs no sign-in: redirects, CORS preflights
    // and the body size limit.
    let shape = rt.shapes[route_idx].as_ref();
    let origin = shape
        .filter(|s| s.has_cors())
        .and_then(|_| find_header("origin"));
    if let Some(s) = shape {
        if let Some(a) = s.early(&crate::shaping::Incoming {
            method: method_str,
            path,
            query: target_str.split_once('?').map(|(_, q)| q),
            host: host_str,
            https: c.https,
            origin,
            preflight_method: find_header("access-control-request-method"),
            preflight_headers: find_header("access-control-request-headers"),
        }) {
            return Plan::Answer(Answer::Plugin {
                outcome: if a.status == 204 || a.status == 403 {
                    "cors_preflight"
                } else {
                    "redirect"
                },
                status: a.status,
                headers: a.headers,
                body: a.body,
                reuse: can_reuse,
            });
        }
        // From here on, the gateway's own answers to an allowed origin
        // carry CORS headers, so the browser's script can read them.
        if let Some(o) = origin {
            log.cors = s.cors_headers(o);
        }
        if let (Some(max), Framing::Length(n)) = (s.max_body(), framing)
            && n > max
        {
            return Plan::Answer(Answer::Refused {
                status: 413,
                error: "body_too_large",
                message: format!("the request body is larger than {max} bytes"),
                extra: Vec::new(),
                reuse: false,
            });
        }
    }
    let origin = origin.map(str::to_string);
    let accept_encoding = shape
        .filter(|s| s.has_compress())
        .and_then(|_| find_header("accept-encoding"))
        .map(str::to_string);
    let header_bytes = |n: &str| {
        head.hdrs
            .iter()
            .find(|h| eq_ic(slice(b, h.name), n))
            .map(|h| slice(b, h.value))
    };

    // A terminated route (maintenance) answers here, without its upstream,
    // unless the client is one let through by address or secret header.
    let terminate = rt.terminate[route_idx].as_deref();
    if let Some(t) = terminate {
        let client = if t.checks_ip() { client_addr() } else { None };
        if t.stops(client, t.header_name().and_then(header_bytes)) {
            return Plan::Answer(terminated(t, can_reuse, method == b"HEAD"));
        }
    }
    // Bot rules, before any sign-in.
    if let Some(bots) = rt.bots[route_idx].as_ref()
        && bots.refuses(header_bytes("user-agent")).is_some()
    {
        return Plan::Answer(Answer::Error {
            status: 403,
            error: crate::bots::ERROR,
            message: crate::bots::MESSAGE,
            extra: Vec::new(),
            reuse: can_reuse,
        });
    }

    // API key or token, and rate limit, as in the Pingora engine.
    let mut consumer_limit = None;
    // Who the rate limit counts: the consumer, under its kind of identity.
    let mut rate_who: Option<String> = None;
    // The signed-in consumer's groups, for the route's group lists.
    let mut consumer_groups: &[String] = &[];
    let mut jwt_groups = Vec::new();
    if route.auth.reads_authorization()
        && head
            .hdrs
            .iter()
            .filter(|h| eq_ic(slice(b, h.name), "authorization"))
            .nth(1)
            .is_some()
    {
        return Plan::Answer(Answer::Error {
            status: 400,
            error: "bad_request",
            message: crate::config::TWO_AUTHORIZATION,
            extra: Vec::new(),
            reuse: can_reuse,
        });
    }
    if route.auth == AuthMode::ApiKey {
        let key_header = rt.cfg.server.api_key_header.as_str();
        let presented = head
            .hdrs
            .iter()
            .find(|h| eq_ic(slice(b, h.name), key_header))
            .and_then(|h| std::str::from_utf8(slice(b, h.value)).ok())
            .unwrap_or("");
        match rt.keys.authenticate(presented) {
            None => {
                return Plan::Answer(Answer::Error {
                    status: 401,
                    error: "unauthorized",
                    message: "missing or invalid API key",
                    extra: Vec::new(),
                    reuse: can_reuse,
                });
            }
            Some(k) if !k.may_call(&route.name) => {
                log.consumer = Some(k.name.clone());
                log.consumer_auth = Some("api_key".into());
                return Plan::Answer(Answer::Error {
                    status: 403,
                    error: "forbidden",
                    message: "this key may not call this route",
                    extra: Vec::new(),
                    reuse: can_reuse,
                });
            }
            Some(k) => {
                log.consumer = Some(k.name.clone());
                log.consumer_auth = Some("api_key".into());
                consumer_limit = k.rate_limit;
                consumer_groups = &k.groups;
            }
        }
    } else if route.auth == AuthMode::Jwt {
        let header = head
            .hdrs
            .iter()
            .find(|h| eq_ic(slice(b, h.name), "authorization"))
            .and_then(|h| std::str::from_utf8(slice(b, h.value)).ok())
            .unwrap_or("");
        match rt
            .jwt
            .verify(crate::jwt::bearer(header), &route.jwt_issuers)
        {
            Err(why) => {
                return Plan::Answer(Answer::Error {
                    status: 401,
                    error: "unauthorized",
                    message: why,
                    extra: vec![(
                        "www-authenticate",
                        "Bearer error=\"invalid_token\"".to_string(),
                    )],
                    reuse: can_reuse,
                });
            }
            Ok(s) if !s.may_call(&route.name) => {
                log.consumer = Some(s.name);
                log.consumer_auth = Some(format!("jwt:{}", s.issuer));
                return Plan::Answer(Answer::Error {
                    status: 403,
                    error: "forbidden",
                    message: "this token's issuer may not call this route",
                    extra: Vec::new(),
                    reuse: can_reuse,
                });
            }
            Ok(s) => {
                rate_who = Some(format!("jwt:{}:{}", s.issuer, s.name));
                log.consumer_auth = Some(format!("jwt:{}", s.issuer));
                log.consumer = Some(s.name);
                consumer_limit = s.rate_limit;
                jwt_groups = s.groups;
            }
        }
    } else if route.auth == AuthMode::Mtls {
        match rt.client_certs.find(c.client_cert.as_ref().map(|p| &p[..])) {
            None => {
                return Plan::Answer(Answer::Error {
                    status: 401,
                    error: "unauthorized",
                    message: "this route needs a known client certificate",
                    extra: Vec::new(),
                    reuse: can_reuse,
                });
            }
            Some(k) if !k.may_call(&route.name) => {
                log.consumer = Some(k.name.clone());
                log.consumer_auth = Some("mtls".into());
                return Plan::Answer(Answer::Error {
                    status: 403,
                    error: "forbidden",
                    message: "this client certificate may not call this route",
                    extra: Vec::new(),
                    reuse: can_reuse,
                });
            }
            Some(k) => {
                rate_who = Some(format!("cert:{}", k.name));
                log.consumer = Some(k.name.clone());
                log.consumer_auth = Some("mtls".into());
                consumer_limit = k.rate_limit;
                consumer_groups = &k.groups;
            }
        }
    } else if route.auth == AuthMode::Basic {
        let header = head
            .hdrs
            .iter()
            .find(|h| eq_ic(slice(b, h.name), "authorization"))
            .map(|h| slice(b, h.value));
        match rt.basic.authenticate(header, &limit_ip()).await {
            Err(crate::auth::BasicRefusal::Busy) => {
                return Plan::Answer(Answer::Error {
                    status: 503,
                    error: "busy",
                    message: crate::auth::BasicRefusal::Busy.message(),
                    extra: vec![("retry-after", "1".to_string())],
                    reuse: can_reuse,
                });
            }
            Err(why) => {
                return Plan::Answer(Answer::Error {
                    status: 401,
                    error: "unauthorized",
                    message: why.message(),
                    extra: vec![("www-authenticate", route.basic_challenge())],
                    reuse: can_reuse,
                });
            }
            Ok(k) if !k.may_call(&route.name) => {
                log.consumer = Some(k.name.clone());
                log.consumer_auth = Some("basic".into());
                return Plan::Answer(Answer::Error {
                    status: 403,
                    error: "forbidden",
                    message: "this user may not call this route",
                    extra: Vec::new(),
                    reuse: can_reuse,
                });
            }
            Ok(k) => {
                rate_who = Some(format!("basic:{}", k.name));
                log.consumer = Some(k.name.clone());
                log.consumer_auth = Some("basic".into());
                consumer_limit = k.rate_limit;
                consumer_groups = &k.groups;
            }
        }
    }
    // With `hmac_validate_body`: the SHA-256 the body must have, checked
    // once it is read whole.
    let mut hmac_digest = None;
    if route.auth == AuthMode::Hmac {
        let value_of = |n: &str| -> Option<String> {
            // HTTP/2's `:authority` is the host here, as routing sees it.
            if n == "host" {
                return Some(host_str.to_string());
            }
            let mut out: Option<String> = None;
            for h in head.hdrs.iter().filter(|h| eq_ic(slice(b, h.name), n)) {
                // A value that is not UTF-8 is not signed text: with a
                // lossy decode, two different values would sign the same.
                let v = std::str::from_utf8(slice(b, h.value)).ok()?;
                match &mut out {
                    Some(o) => {
                        o.push_str(", ");
                        o.push_str(v.trim());
                    }
                    None => out = Some(v.trim().to_string()),
                }
            }
            out
        };
        let checked = rt.hmac.verify(
            &crate::hmacauth::Request {
                authorization: header_bytes("authorization"),
                method: method_str,
                target: target_str,
                value_of: &value_of,
                clock_skew_secs: route.hmac_skew(rt.cfg.hmac_auth.as_ref()),
                validate_body: route.hmac_validate_body,
                now: crate::hmacauth::now_secs(),
            },
            &shared.hmac_replay,
        );
        match checked {
            Err(crate::hmacauth::Refusal::Busy) => {
                return Plan::Answer(Answer::Error {
                    status: 503,
                    error: "busy",
                    message: crate::hmacauth::Refusal::Busy.message(),
                    extra: vec![("retry-after", "1".to_string())],
                    reuse: can_reuse,
                });
            }
            Err(why) => {
                return Plan::Answer(Answer::Error {
                    status: 401,
                    error: "unauthorized",
                    message: why.message(),
                    extra: vec![("www-authenticate", route.hmac_challenge())],
                    reuse: can_reuse,
                });
            }
            Ok(v) => {
                log.consumer = Some(v.consumer.name.clone());
                log.consumer_auth = Some("hmac".into());
                if !v.consumer.may_call(&route.name) {
                    return Plan::Answer(Answer::Error {
                        status: 403,
                        error: "forbidden",
                        message: "this credential may not call this route",
                        extra: Vec::new(),
                        reuse: can_reuse,
                    });
                }
                rate_who = Some(format!("hmac:{}", v.consumer.name));
                consumer_limit = v.consumer.rate_limit;
                consumer_groups = &v.consumer.groups;
                hmac_digest = v.digest;
            }
        }
        // A request without a body is checked now; an upgrade's body is
        // the tunnel, which can't be read whole.
        if let Some(d) = hmac_digest
            && (framing == Framing::None || upgrade_to.is_some())
        {
            if framing != Framing::None || d != crate::hmacauth::body_digest(b"") {
                crate::hmacauth::count_refusal(crate::hmacauth::Refusal::BadDigest);
                return Plan::Answer(Answer::Error {
                    status: 401,
                    error: "unauthorized",
                    message: crate::hmacauth::Refusal::BadDigest.message(),
                    extra: vec![("www-authenticate", route.hmac_challenge())],
                    reuse: can_reuse,
                });
            }
            hmac_digest = None;
        }
    }
    // What the ext_auth answer adds to the upstream request; plugins and
    // request shaping build on it.
    let mut plugin: Option<crate::plugins::RequestAction> = None;
    if route.auth == AuthMode::Ext {
        let Some(svc) = rt.route_ext_auth[route_idx].as_deref() else {
            return Plan::Answer(Answer::Error {
                status: 500,
                error: "internal_error",
                message: "the route's ext_auth service is missing",
                extra: Vec::new(),
                reuse: can_reuse,
            });
        };
        // The last x-forwarded-for, as the upstream head below extends.
        let forwarded_for = crate::extauth::forwarded_for(
            head.hdrs
                .iter()
                .rfind(|h| eq_ic(slice(b, h.name), "x-forwarded-for"))
                .map(|h| slice(b, h.value)),
            &c.client_ip,
        );
        let client = client_addr().map_or_else(|| c.client_ip.clone(), |a| a.to_string());
        let req = crate::extauth::Request {
            method: method_str,
            target: target_str,
            host: host_str,
            https: c.https,
            forwarded_for: &forwarded_for,
            client: &client,
            request_id: &log.request_id,
            headers: head
                .hdrs
                .iter()
                .map(|h| (slice(b, h.name), slice(b, h.value)))
                .filter(|(n, _)| svc.forwards(n))
                .collect(),
        };
        let (verdict, error) = svc.check(&req).await;
        if error.is_some() {
            log.error = error;
        }
        match verdict {
            crate::extauth::Verdict::Allow(a) => {
                if let Some(name) = &a.consumer {
                    rate_who = Some(format!("ext:{}:{name}", svc.name()));
                    log.consumer = Some(name.clone());
                    log.consumer_auth = Some(format!("ext:{}", svc.name()));
                }
                plugin = Some(svc.action(&a));
            }
            crate::extauth::Verdict::Deny(d) => {
                return Plan::Answer(Answer::Plugin {
                    outcome: d.outcome(),
                    status: d.status,
                    headers: d.headers.clone(),
                    // A HEAD answer has no body (the service's HEAD answer
                    // had none either; this holds for any verdict).
                    body: if method == b"HEAD" {
                        Vec::new()
                    } else {
                        d.body.clone()
                    },
                    reuse: can_reuse,
                });
            }
            crate::extauth::Verdict::Unavailable => {
                return Plan::Answer(Answer::Error {
                    status: 503,
                    error: "auth_unavailable",
                    message: "the authorization service could not be reached",
                    extra: Vec::new(),
                    reuse: can_reuse,
                });
            }
        }
    }
    if route.auth == AuthMode::OAuth {
        let Some(svc) = rt.route_oauth[route_idx].as_deref() else {
            return Plan::Answer(Answer::Error {
                status: 500,
                error: "internal_error",
                message: "the route's oauth_introspection endpoint is missing",
                extra: Vec::new(),
                reuse: can_reuse,
            });
        };
        let header = find_header("authorization").unwrap_or("");
        match svc.check(crate::jwt::bearer(header)).await {
            crate::introspect::Outcome::Allow(t) => {
                rate_who = Some(format!("oauth:{}:{}", svc.name(), t.consumer));
                log.consumer = Some(t.consumer.clone());
                log.consumer_auth = Some(format!("oauth:{}", svc.name()));
                // Groups from the answer's groups_claim, as for a JWT.
                jwt_groups = t.groups.clone();
                plugin = Some(svc.action(&t));
            }
            crate::introspect::Outcome::Refuse(r) => {
                if r.consumer.is_some() {
                    log.consumer = r.consumer;
                    log.consumer_auth = Some(format!("oauth:{}", svc.name()));
                }
                return Plan::Answer(Answer::Error {
                    status: r.status,
                    error: r.error,
                    message: r.message,
                    extra: vec![("www-authenticate", r.challenge)],
                    reuse: can_reuse,
                });
            }
            crate::introspect::Outcome::Unavailable(why) => {
                log.error = Some(why);
                return Plan::Answer(Answer::Error {
                    status: 503,
                    error: "auth_unavailable",
                    message: "the token introspection endpoint could not be reached",
                    extra: Vec::new(),
                    reuse: can_reuse,
                });
            }
        }
    }
    // The route's consumer groups, once someone signed in: deny first.
    if !jwt_groups.is_empty() {
        consumer_groups = &jwt_groups;
    }
    if let Err(why) =
        crate::auth::check_groups(consumer_groups, &route.allow_groups, &route.deny_groups)
    {
        return Plan::Answer(Answer::Error {
            status: 403,
            error: "forbidden",
            message: why,
            extra: Vec::new(),
            reuse: can_reuse,
        });
    }
    let mut rate: Option<Decision> = None;
    let caller_limit = consumer_limit.or(rt.route_limits[route_idx]);
    if caller_limit.is_some() || route.total_rate_limit.is_some() {
        let key = caller_limit.map(|_| match (&rate_who, &log.consumer) {
            (Some(who), _) => format!("{}|{who}", route.name),
            (None, Some(name)) => format!("{}|key:{name}", route.name),
            (None, None) => format!("{}|ip:{}", route.name, limit_ip()),
        });
        match crate::ratelimit::check_route(
            &shared.limiter,
            key.as_deref().zip(caller_limit.as_ref()),
            &route.name,
            route.total_rate_limit.as_ref(),
        ) {
            Ok(d) => rate = d,
            Err(d) => {
                return Plan::Answer(Answer::Error {
                    status: 429,
                    error: "rate_limited",
                    message: "too many requests",
                    extra: d.refusal_headers().to_vec(),
                    reuse: can_reuse,
                });
            }
        }
    }

    // The route's OpenAPI spec, after sign-in and rate limits and before
    // plugins: it describes the API as clients call it.
    let mut openapi = None;
    let mut openapi_resp = None;
    if let Some(v) = rt.openapi[route_idx].as_ref() {
        openapi_resp = v.response_check(method_str, path);
        let content_length = match framing {
            Framing::None => Some(0),
            Framing::Length(n) => Some(n),
            _ => None,
        };
        let verdict = v.head(
            &crate::openapi::Head {
                method: method_str,
                path,
                query: target_str.split_once('?').map(|(_, q)| q),
                headers: &find_header,
                has_body: framing != Framing::None,
            },
            content_length,
        );
        match verdict {
            crate::openapi::Verdict::Pass => {}
            crate::openapi::Verdict::Body { check, max } => {
                openapi = Some(Box::new(OpenApiBody {
                    v,
                    check,
                    max,
                    content_type: find_header("content-type").map(str::to_string),
                }));
            }
            crate::openapi::Verdict::Refuse(x) => {
                return Plan::Answer(Answer::Refused {
                    status: x.status,
                    error: x.error,
                    message: x.message,
                    extra: x.allow.map(|a| ("allow", a)).into_iter().collect(),
                    reuse: can_reuse,
                });
            }
        }
    }

    // Plugins, after auth and rate limits: they may change the request
    // head or answer it themselves. They never see the gateway's API key,
    // nor a maintenance bypass header.
    let plugins = rt.plugins.applies_to(&route.name);
    if plugins {
        let key_header = rt.cfg.server.api_key_header.as_str();
        let strip_auth = route.strips_authorization();
        let bypass = &rt.bypass_headers;
        let headers: Vec<(String, String)> = head
            .hdrs
            .iter()
            .filter(|h| !eq_hdr(slice(b, h.name), key_header))
            .filter(|h| !bypass.iter().any(|n| eq_hdr(slice(b, h.name), n)))
            .filter(|h| !(strip_auth && eq_ic(slice(b, h.name), "authorization")))
            .filter_map(|h| {
                Some((
                    std::str::from_utf8(slice(b, h.name)).ok()?.to_string(),
                    std::str::from_utf8(slice(b, h.value)).ok()?.to_string(),
                ))
            })
            .collect();
        let action = Arc::clone(&rt.plugins)
            .on_request_away(crate::plugins::OwnedRequest {
                method: method_str.to_string(),
                path: path.to_string(),
                query: target_str.split_once('?').map(|(_, q)| q.to_string()),
                headers,
                route: route.name.clone(),
                consumer: log.consumer.clone(),
                client_ip: c.client_ip.clone(),
            })
            .await;
        if let Some(a) = action.respond {
            return Plan::Answer(Answer::Plugin {
                outcome: "plugin",
                status: a.status,
                headers: a.headers,
                body: a.body,
                reuse: can_reuse,
            });
        }
        // The plugin ran after ext_auth: where both set a header, its
        // value goes.
        plugin = Some(match plugin {
            Some(ext) => crate::shaping::merge_request(ext, Some(action)),
            None => action,
        });
    }
    if let Some(s) = shape.filter(|s| s.has_request_rules()) {
        // Shaping never sees a maintenance bypass header, so no rule can
        // copy its value to another name.
        let bypass = &rt.bypass_headers;
        let headers = head
            .hdrs
            .iter()
            .filter(|h| !bypass.iter().any(|n| eq_hdr(slice(b, h.name), n)))
            .filter_map(|h| {
                Some((
                    std::str::from_utf8(slice(b, h.name)).ok()?,
                    std::str::from_utf8(slice(b, h.value)).ok()?,
                ))
            })
            .collect::<Vec<_>>();
        let a = s.request(
            &headers,
            &crate::shaping::Vars {
                consumer: log.consumer.as_deref(),
                client_ip: &c.client_ip,
                request_id: &log.request_id,
                route: &route.name,
            },
        );
        plugin = Some(crate::shaping::merge_request(a, plugin));
    }
    // A plugin's path replaces the request's, before the route's own
    // prefix is stripped; the query stays.
    let plugin_target =
        plugin
            .as_ref()
            .and_then(|a| a.path.as_ref())
            .map(|p| match target_str.split_once('?') {
                Some((_, q)) => format!("{p}?{q}"),
                None => p.clone(),
            });
    let target_str = plugin_target.as_deref().unwrap_or(target_str);
    // The path sent upstream: the prefix stripped, then any rewrite.
    let mut upstream_target: std::borrow::Cow<'_, str> = if route.strip_prefix {
        router::strip_path_prefix(&route.path_prefix, target_str).into()
    } else {
        target_str.into()
    };
    if let Some(s) = shape {
        let (p, q) = match upstream_target.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (upstream_target.as_ref(), None),
        };
        match s.rewrite(p) {
            None => {}
            Some(Ok(new)) => {
                upstream_target = match q {
                    Some(q) => format!("{new}?{q}"),
                    None => new,
                }
                .into();
            }
            Some(Err(message)) => {
                return Plan::Answer(Answer::Error {
                    status: 400,
                    error: "bad_request",
                    message,
                    extra: Vec::new(),
                    reuse: can_reuse,
                });
            }
        }
    }

    // The route's query and JSON body transforms, after sign-in, the
    // OpenAPI check and plugins. Routes without any skip this.
    let mut xform = None;
    if let Some(t) = rt.transforms[route_idx].as_ref()
        && upgrade_to.is_none()
    {
        let query = target_str.split_once('?').map(|(_, q)| q);
        // A rule's `$header.<name>` never reads a maintenance bypass header,
        // which would put its value in what goes upstream.
        let bypass = &rt.bypass_headers;
        let env = t.env(
            &crate::shaping::Vars {
                consumer: log.consumer.as_deref(),
                client_ip: &c.client_ip,
                request_id: &log.request_id,
                route: &route.name,
            },
            |n: &str| {
                if bypass.iter().any(|b| eq_hdr(n.as_bytes(), b)) {
                    None
                } else {
                    find_header(n)
                }
            },
            query,
        );
        let mut client_target = None;
        if t.has_query() {
            client_target = Some(upstream_target.to_string());
            let (p, q) = match upstream_target.split_once('?') {
                Some((p, q)) => (p, Some(q)),
                None => (upstream_target.as_ref(), None),
            };
            let q = t.query(q, &env);
            upstream_target = if q.is_empty() {
                p.to_string()
            } else {
                format!("{p}?{q}")
            }
            .into();
        }
        let body = framing != Framing::None && t.request_wanted(find_header("content-type"));
        let answer = t.has_response_json() && method != b"HEAD";
        if body || answer || client_target.is_some() {
            xform = Some(Box::new(Xform {
                t,
                env,
                body,
                client_target,
            }));
        }
    }
    // An answer the route's transform rewrites must come back unencoded.
    let identity = xform.as_ref().is_some_and(|x| x.t.has_response_json());

    // An idempotency key, on a route that takes them.
    let mut idem_key = None;
    let mut idem_client = String::new();
    if let Some(i) = &route.idempotency
        && i.methods.iter().any(|m| m.as_bytes() == method)
        && upgrade_to.is_none()
    {
        let sent = head
            .hdrs
            .iter()
            .find(|h| eq_ic(slice(b, h.name), &i.header))
            .map(|h| slice(b, h.value).trim_ascii());
        match sent {
            Some(k) if crate::idempotency::valid_key(k) => {
                idem_key = Some(String::from_utf8_lossy(k).into_owned());
                idem_client = client_addr().map(|a| a.to_string()).unwrap_or_default();
            }
            Some(_) => {
                return Plan::Answer(Answer::Refused {
                    status: 400,
                    error: "bad_idempotency_key",
                    message: format!("{} must be 1 to 255 visible ASCII characters", i.header),
                    extra: Vec::new(),
                    reuse: false,
                });
            }
            None if i.required => {
                return Plan::Answer(Answer::Refused {
                    status: 400,
                    error: "idempotency_key_required",
                    message: format!("this route needs an {} header", i.header),
                    extra: Vec::new(),
                    reuse: false,
                });
            }
            None => {}
        }
    }
    // The response cache, on a route that has one: a fresh kept answer is
    // sent now; otherwise the request goes on, and its answer may be kept.
    let mut cache = None;
    if let Some(rule) = &route.cache
        && method == b"GET"
        && upgrade_to.is_none()
    {
        let headers = owned_headers(b, &head.hdrs);
        let target = std::str::from_utf8(slice(b, head.target)).unwrap_or("/");
        let caller = crate::cache::Caller {
            consumer: log.consumer.as_deref(),
            auth: log.consumer_auth.as_deref(),
            unnamed: route.auth == AuthMode::Ext && log.consumer.is_none(),
        };
        match crate::cache::fill(rule, &route.name, host_str, target, &caller, headers) {
            None => shared.cache.bypassed(&route.name),
            Some(mut fill) => match shared.cache.lookup(&fill, Instant::now()) {
                crate::cache::Lookup::Hit(e) => {
                    return Plan::Answer(cache_answer(
                        &e,
                        false,
                        shape,
                        accept_encoding.as_deref(),
                        can_reuse,
                    ));
                }
                crate::cache::Lookup::Miss(stale) => {
                    fill.stale = stale;
                    cache = Some(Box::new(fill));
                }
            },
        }
    }
    // What a hash upstream or a sticky canary keys this request on.
    let key_for = |on: Option<&HashOn>| -> Vec<u8> {
        match on {
            None => Vec::new(),
            Some(HashOn::ClientIp) => client_addr()
                .map(|a| a.to_string().into_bytes())
                .unwrap_or_default(),
            Some(HashOn::Path) => log.path.as_bytes().to_vec(),
            Some(HashOn::Consumer) => log.consumer.as_deref().unwrap_or("").as_bytes().to_vec(),
            Some(HashOn::Header(n)) => head
                .hdrs
                .iter()
                .find(|h| eq_ic(slice(b, h.name), n))
                .map(|h| slice(b, h.value).to_vec())
                .unwrap_or_default(),
            Some(HashOn::Cookie(n)) => head
                .hdrs
                .iter()
                .filter(|h| eq_ic(slice(b, h.name), "cookie"))
                .find_map(|h| crate::balance::cookie(slice(b, h.value), n))
                .map(<[u8]>::to_vec)
                .unwrap_or_default(),
        }
    };
    // The route's upstream, or its canary's for this request.
    let up_name: &'r str = match &route.canary {
        Some(c) if crate::fastcore::upstream_available(rt, &c.upstream) => {
            let header = (!c.header.is_empty())
                .then(|| {
                    head.hdrs
                        .iter()
                        .find(|h| eq_ic(slice(b, h.name), &c.header))
                        .map(|h| slice(b, h.value))
                })
                .flatten();
            let sticky = (!c.sticky_on.is_empty())
                .then(|| HashOn::parse(&c.sticky_on).ok())
                .flatten();
            if crate::balance::to_canary(c, header, &key_for(sticky.as_ref())) {
                &c.upstream
            } else {
                &route.upstream
            }
        }
        _ => &route.upstream,
    };
    // Pick a healthy target.
    let up_cfg = rt.cfg.upstream(up_name);
    let sni: Option<&str> = up_cfg.filter(|u| u.tls).map(|u| u.sni.as_str());
    // An LLM route's answer is read for its token counts, so it must come
    // back unencoded.
    let llm = rt
        .llm
        .as_ref()
        .is_some_and(|l| l.applies(&route.name, method));
    let picked = rt
        .balancers
        .get(up_name)
        .and_then(|lb| lb.pick(&key_for(lb.hash_on())));
    let target_addr = match picked {
        Some(a) => a,
        // An LLM route may send the request to another provider's upstream:
        // the LLM check picks the target then.
        None if llm => NO_TARGET,
        None if cache.as_ref().is_some_and(|f| f.stale.is_some()) => {
            let fill = cache.expect("checked");
            shared.cache.served_stale(&fill.route);
            return Plan::Answer(cache_answer(
                fill.stale.as_ref().expect("checked"),
                true,
                shape,
                accept_encoding.as_deref(),
                can_reuse,
            ));
        }
        None => {
            return Plan::Answer(Answer::Error {
                status: 503,
                error: "no_healthy_upstream",
                message: "no healthy upstream target",
                extra: Vec::new(),
                reuse: false,
            });
        }
    };
    log.target = (target_addr != NO_TARGET).then_some(target_addr);

    // gRPC-Web goes up as gRPC, on a route that turns it.
    let web = log
        .web
        .filter(|_| route.grpc_web && up_cfg.is_some_and(|u| u.http2))
        .map(|w| {
            Box::new(h2up::WebCall {
                web: w,
                content_type: find_header("content-type").unwrap_or("").to_string(),
            })
        });
    // A JSON call to a gRPC method: which method, before the body is read.
    let grpc_json = match rt.grpc_json[route_idx].as_ref() {
        Some(t) if upgrade_to.is_none() => match t.find(method_str, path) {
            Ok(call) => Some(Box::new(JsonCall {
                t: Arc::clone(t),
                call,
                query: target_str.split_once('?').map(|(_, q)| q.to_string()),
                key: rt
                    .balancers
                    .get(up_name)
                    .map(|lb| key_for(lb.hash_on()))
                    .unwrap_or_default(),
                body: Vec::new(),
            })),
            Err(m) => {
                let (status, error, message, allow) = crate::grpc_json::refusal(&m);
                return Plan::Answer(Answer::Refused {
                    status,
                    error,
                    message,
                    extra: allow.map(|a| ("allow", a)).into_iter().collect(),
                    reuse: can_reuse,
                });
            }
        },
        _ => None,
    };

    // Build the upstream request head. An HTTP/1.0 client's request goes
    // out as HTTP/1.0 too, so the upstream never answers it chunked.
    let api_key_header = rt.cfg.server.api_key_header.as_str();
    let consumer_header = rt.cfg.server.consumer_header.as_str();
    // A Basic route's password stays here unless the route passes it on.
    let strip_auth = route.strips_authorization();
    // So do the maintenance bypass headers (every route's and
    // `[maintenance]`'s), under any spelling, whether or not a route is
    // terminated now.
    let bypass_headers = &rt.bypass_headers;
    let out = &mut c.out;
    out.clear();
    out.extend_from_slice(method);
    out.push(b' ');
    let target_at = out.len();
    out.extend_from_slice(upstream_target.as_bytes());
    let target_end = out.len();
    out.extend_from_slice(if head.minor == 1 {
        b" HTTP/1.1\r\n"
    } else {
        b" HTTP/1.0\r\n"
    });
    let mut prev_xff: Option<&[u8]> = None;
    for h in &head.hdrs {
        let name = slice(b, h.name);
        if hop_by_hop(name)
            || eq_hdr(name, api_key_header)
            || eq_hdr(name, consumer_header)
            || eq_hdr(name, "x-request-id")
            || eq_hdr(name, "x-forwarded-proto")
            || (log.trace.is_some() && (eq_hdr(name, "traceparent") || eq_hdr(name, "tracestate")))
            || eq_hdr(name, crate::signing::HEADER)
            || eq_hdr(name, CONSUMER_AUTH_HEADER)
            || (strip_auth && eq_ic(name, "authorization"))
            || bypass_headers.iter().any(|n| eq_hdr(name, n))
            || ((llm || identity) && eq_hdr(name, "accept-encoding"))
            || plugin.as_ref().is_some_and(|a| {
                a.remove_headers.iter().any(|n| eq_hdr(name, n))
                    || a.set_headers.iter().any(|(n, _)| eq_hdr(name, n))
            })
        {
            continue;
        }
        if eq_hdr(name, "x-forwarded-for") {
            // Only the real spelling joins the chain; `x_forwarded_for` is
            // dropped so it can't pose as the gateway's own.
            if eq_ic(name, "x-forwarded-for") {
                prev_xff = Some(slice(b, h.value));
            }
            continue;
        }
        if eq_ic(name, "content-length") {
            // One canonical value: `body_framing` has checked there is one
            // and that it is all digits.
            let n: u64 = std::str::from_utf8(slice(b, h.value).trim_ascii())
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let _ = write!(out, "content-length: {n}\r\n");
            continue;
        }
        out.extend_from_slice(name);
        out.extend_from_slice(b": ");
        out.extend_from_slice(slice(b, h.value));
        out.extend_from_slice(b"\r\n");
    }
    if let Some(a) = &plugin {
        for (n, v) in &a.set_headers {
            if !gateway_sets(n, api_key_header, consumer_header) {
                let _ = write!(out, "{n}: {v}\r\n");
            }
        }
    }
    if let Some(name) = &log.consumer {
        let _ = write!(out, "{consumer_header}: {name}\r\n");
        if let Some(auth) = &log.consumer_auth {
            let _ = write!(out, "{CONSUMER_AUTH_HEADER}: {auth}\r\n");
        }
    }
    if let Some(to) = upgrade_to {
        out.extend_from_slice(b"connection: upgrade\r\nupgrade: ");
        out.extend_from_slice(slice(b, to));
        out.extend_from_slice(b"\r\n");
    }
    let _ = write!(out, "x-request-id: {}\r\n", log.request_id);
    if let Some(t) = &log.trace {
        t.write_headers(out);
    }
    // A route whose upstream signs bodies is signed once the body is read.
    // So is a request with an idempotency key, to tell it apart from
    // another with the same key, and a chunked body on a route with a size
    // limit, to count it before any of it goes upstream.
    let whole_body = !llm
        && upgrade_to.is_none()
        && (up_cfg.is_some_and(|u| u.sign_body)
            || idem_key.is_some()
            || openapi.is_some()
            || grpc_json.is_some()
            || hmac_digest.is_some()
            || xform.as_ref().is_some_and(|x| x.body)
            || (framing == Framing::Chunked && shape.is_some_and(|s| s.max_body().is_some())));
    if let Some(secret) = rt.signers.get(up_name)
        && !whole_body
    {
        let sent = String::from_utf8_lossy(&out[target_at..target_end]).into_owned();
        let sig = crate::signing::sign(
            secret,
            method_str,
            &sent,
            host_str,
            &log.request_id,
            log.consumer.as_deref().unwrap_or(""),
        );
        let _ = write!(out, "{}: {sig}\r\n", crate::signing::HEADER);
    }
    match prev_xff {
        Some(p) if !p.is_empty() => {
            out.extend_from_slice(b"x-forwarded-for: ");
            out.extend_from_slice(p);
            let _ = write!(out, ", {}\r\n", c.client_ip);
        }
        _ => {
            let _ = write!(out, "x-forwarded-for: {}\r\n", c.client_ip);
        }
    }
    out.extend_from_slice(if c.https {
        b"x-forwarded-proto: https\r\n\r\n"
    } else {
        b"x-forwarded-proto: http\r\n\r\n"
    });
    Plan::Forward(Forward {
        rate,
        target: target_addr,
        sni,
        up: up_cfg,
        idempotent: matches!(method, b"GET" | b"HEAD" | b"OPTIONS"),
        upgrade_to,
        keepalive,
        framing,
        is_head: method == b"HEAD",
        llm,
        whole_body,
        plugins,
        shape,
        origin,
        accept_encoding,
        idem_key,
        idem_client,
        openapi,
        openapi_resp,
        cache,
        web,
        grpc_json,
        hmac_digest,
        xform,
    })
}

/// Request headers only the gateway writes: a plugin's values for them
/// are dropped.
pub(crate) fn gateway_sets(name: &str, api_key_header: &str, consumer_header: &str) -> bool {
    let n = name.as_bytes();
    [
        api_key_header,
        consumer_header,
        "x-request-id",
        "x-forwarded-for",
        "x-forwarded-proto",
        "traceparent",
        "tracestate",
        crate::signing::HEADER,
        CONSUMER_AUTH_HEADER,
    ]
    .iter()
    .any(|h| eq_hdr(n, h))
}

/// Says how the consumer named in the consumer header was identified:
/// `api_key`, `jwt:<issuer>`, `mtls` or `basic`. The same name can come from an API
/// key, a token's subject and a client certificate, so an upstream that
/// authorizes by consumer should check this too.
pub const CONSUMER_AUTH_HEADER: &str = "x-consumer-auth";

/// The consumer as LLM token budgets count it: one name space per way of
/// proving who you are, so a token's subject never shares an API key's
/// budget.
fn llm_consumer(log: &ReqLog) -> Option<String> {
    let name = log.consumer.as_ref()?;
    Some(match log.consumer_auth.as_deref() {
        Some("api_key") | None => name.clone(),
        Some(auth) => format!("{auth}:{name}"),
    })
}

/// Response headers only the gateway writes.
pub(crate) fn gateway_sets_response(name: &str) -> bool {
    let n = name.as_bytes();
    [
        "x-request-id",
        "ratelimit-limit",
        "ratelimit-remaining",
        "ratelimit-reset",
        "alt-svc",
    ]
    .iter()
    .any(|h| eq_hdr(n, h))
}

/// Runs the response plugins on an upstream head. `None`: one failed
/// closed, and the client gets a 500 instead.
async fn plugin_response(
    rt: &Runtime,
    log: &ReqLog,
    status: u16,
    buf: &[u8],
    hdrs: &[Hdr],
) -> Option<crate::plugins::ResponseAction> {
    let route = &rt.cfg.routes[log.route?];
    let headers: Vec<(String, String)> = hdrs
        .iter()
        .filter(|h| !hop_by_hop(slice(buf, h.name)))
        .filter_map(|h| {
            Some((
                std::str::from_utf8(slice(buf, h.name)).ok()?.to_string(),
                std::str::from_utf8(slice(buf, h.value)).ok()?.to_string(),
            ))
        })
        .collect();
    let a = Arc::clone(&rt.plugins)
        .on_response_away(crate::plugins::OwnedResponse {
            route: route.name.clone(),
            consumer: log.consumer.clone(),
            status,
            headers,
        })
        .await;
    (!a.fail).then_some(a)
}

/// The route's response header changes and CORS headers, with the
/// plugins' (which win where both set one).
///
/// With `accept` (the request's `accept-encoding`, `None` when the answer
/// can't be compressed here), also the coding to compress the body with;
/// the header changes that needs are in the action then.
fn shape_response(
    shape: Option<&crate::shaping::Shape>,
    origin: Option<&str>,
    accept: Option<&str>,
    status: u16,
    buf: &[u8],
    hdrs: &[Hdr],
    plugin: Option<crate::plugins::ResponseAction>,
) -> (
    Option<crate::plugins::ResponseAction>,
    Option<crate::shaping::Encoding>,
) {
    let Some(s) = shape.filter(|s| s.has_response_rules() || s.has_compress()) else {
        return (plugin, None);
    };
    let headers = hdrs
        .iter()
        .filter_map(|h| {
            Some((
                std::str::from_utf8(slice(buf, h.name)).ok()?,
                std::str::from_utf8(slice(buf, h.value)).ok()?,
            ))
        })
        .collect::<Vec<_>>();
    let mut action = if s.has_response_rules() {
        Some(crate::shaping::merge_response(
            s.response(origin, &headers),
            plugin,
        ))
    } else {
        plugin
    };
    let enc = accept.and_then(|_| s.compression(accept, status, &headers));
    if let Some(e) = enc {
        crate::shaping::compressed_headers(e, &headers, action.get_or_insert_default());
    }
    (action, enc)
}

/// Reads a body piece by piece, framing taken off.
struct Pieces {
    framing: Framing,
    chunked: Chunked,
    done: bool,
}

impl Pieces {
    fn new(framing: Framing) -> Pieces {
        Pieces {
            framing,
            chunked: Chunked::default(),
            done: matches!(framing, Framing::None | Framing::Length(0)),
        }
    }

    /// The next piece of the body, or `None` at its end. Bytes past the
    /// body stay in `buf`.
    async fn next<R: AsyncRead + Unpin>(
        &mut self,
        src: &mut R,
        buf: &mut BytesMut,
        read_in: Duration,
    ) -> io::Result<Option<Bytes>> {
        loop {
            if self.done {
                return Ok(None);
            }
            match &mut self.framing {
                Framing::None => self.done = true,
                Framing::Length(left) => {
                    if !buf.is_empty() {
                        let take = (*left).min(buf.len() as u64) as usize;
                        *left -= take as u64;
                        self.done = *left == 0;
                        return Ok(Some(buf.split_to(take).freeze()));
                    }
                    read_more(src, buf, read_in).await?;
                }
                Framing::Chunked => {
                    if !buf.is_empty() {
                        let mut data = BytesMut::new();
                        let n = self
                            .chunked
                            .decode(buf, &mut |d| data.extend_from_slice(d))
                            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                        buf.advance(n);
                        self.done = self.chunked.done();
                        if !data.is_empty() {
                            return Ok(Some(data.freeze()));
                        }
                        if self.done {
                            return Ok(None);
                        }
                    }
                    read_more(src, buf, read_in).await?;
                }
                Framing::UntilClose => {
                    if !buf.is_empty() {
                        return Ok(Some(buf.split().freeze()));
                    }
                    buf.reserve(16 * 1024);
                    let n = timeout(read_in, src.read_buf(buf))
                        .await
                        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "read timed out"))??;
                    if n == 0 {
                        self.done = true;
                    }
                }
            }
        }
    }
}

/// Sends an upstream body to an HTTP/1.1 client compressed, chunked.
async fn compressed_h1<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    enc: crate::shaping::Encoding,
    framing: Framing,
    src: &mut R,
    buf: &mut BytesMut,
    dst: &mut W,
    read_in: Duration,
    mut tap: Tap<'_>,
) -> io::Result<()> {
    let mut e = crate::shaping::Encoder::sized(enc, framing.length());
    let mut pieces = Pieces::new(framing);
    let mut out = Vec::new();
    while let Some(p) = pieces.next(src, buf, read_in).await? {
        if let Some(t) = tap.as_mut() {
            t(&p);
        }
        let z = e.feed(&p)?;
        if !z.is_empty() {
            out.clear();
            let _ = write!(out, "{:x}\r\n", z.len());
            out.extend_from_slice(&z);
            out.extend_from_slice(b"\r\n");
            dst.write_all(&out).await?;
        }
    }
    let z = e.finish()?;
    out.clear();
    if !z.is_empty() {
        let _ = write!(out, "{:x}\r\n", z.len());
        out.extend_from_slice(&z);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"0\r\n\r\n");
    dst.write_all(&out).await
}

/// Sends an upstream body to an HTTP/2 or HTTP/3 stream compressed.
async fn compressed_mux<R: Responder>(
    enc: crate::shaping::Encoding,
    framing: Framing,
    upstream: &mut Up,
    ubuf: &mut BytesMut,
    out: &mut R,
    mut tap: Tap<'_>,
    read_in: Duration,
) -> io::Result<()> {
    let mut e = crate::shaping::Encoder::sized(enc, framing.length());
    let mut pieces = Pieces::new(framing);
    while let Some(p) = pieces.next(upstream, ubuf, read_in).await? {
        if let Some(t) = tap.as_mut() {
            t(&p);
        }
        let z = e.feed(&p)?;
        if !z.is_empty() {
            out.data(Bytes::from(z)).await?;
        }
    }
    let z = e.finish()?;
    if !z.is_empty() {
        out.data(Bytes::from(z)).await?;
    }
    out.finish().await
}

fn plugin_failed() -> Answer {
    Answer::Error {
        status: 500,
        error: "plugin_failed",
        message: "a gateway plugin failed",
        extra: Vec::new(),
        reuse: false,
    }
}

/// What `prepare` decided for one request.
// Made once per request and taken apart at once: boxing `Forward` would
// only add an allocation.
#[allow(clippy::large_enum_variant)]
enum Plan<'r> {
    Answer(Answer),
    Forward(Forward<'r>),
}

/// A request the gateway answers itself.
enum Answer {
    Health {
        reuse: bool,
    },
    Challenge {
        body: String,
        reuse: bool,
    },
    Error {
        status: u16,
        error: &'static str,
        message: &'static str,
        extra: Vec<(&'static str, String)>,
        reuse: bool,
    },
    /// A plugin's own answer, request shaping's (a redirect, a CORS
    /// preflight) or a kept idempotent answer, as `outcome` says.
    Plugin {
        outcome: &'static str,
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        reuse: bool,
    },
    /// An error whose message is made for this request, such as an LLM
    /// token limit's.
    Refused {
        status: u16,
        error: &'static str,
        message: String,
        extra: Vec<(&'static str, String)>,
        reuse: bool,
    },
}

impl Answer {
    fn upstream_failure(e: &io::Error) -> Answer {
        let message = if e.kind() == io::ErrorKind::TimedOut {
            "the upstream service did not answer in time"
        } else {
            "the upstream service failed to answer"
        };
        Answer::Error {
            status: if e.kind() == io::ErrorKind::TimedOut {
                504
            } else {
                502
            },
            error: "upstream_error",
            message,
            extra: Vec::new(),
            reuse: false,
        }
    }

    fn bad_upstream() -> Answer {
        Answer::Error {
            status: 502,
            error: "upstream_error",
            message: "the upstream service failed to answer",
            extra: Vec::new(),
            reuse: false,
        }
    }

    fn reuse(&self) -> bool {
        match self {
            Answer::Health { reuse }
            | Answer::Challenge { reuse, .. }
            | Answer::Error { reuse, .. }
            | Answer::Plugin { reuse, .. }
            | Answer::Refused { reuse, .. } => *reuse,
        }
    }
}

/// A request to send upstream; its head is in `Conn::out`.
struct Forward<'r> {
    rate: Option<Decision>,
    target: SocketAddr,
    sni: Option<&'r str>,
    /// The upstream's settings: timeouts, and how many other targets to try.
    up: Option<&'r UpstreamConfig>,
    /// GET, HEAD or OPTIONS: safe to send to another target if one fails
    /// before answering.
    idempotent: bool,
    upgrade_to: Option<(usize, usize)>,
    keepalive: bool,
    framing: Framing,
    is_head: bool,
    /// The route has LLM token limits: the body is read whole and checked
    /// before anything goes upstream.
    llm: bool,
    /// The upstream signs bodies: the body is read whole, and the head
    /// gets its digest and signature then.
    whole_body: bool,
    /// Plugins run on this route's responses.
    plugins: bool,
    /// The route's request shaping, and the request's `origin` header when
    /// its CORS settings need it.
    shape: Option<&'r crate::shaping::Shape>,
    origin: Option<String>,
    /// The request's `accept-encoding`, when the route compresses.
    accept_encoding: Option<String>,
    /// The request's idempotency key, on a route that takes them.
    idem_key: Option<String>,
    /// The client's address past trusted proxies, which keys are kept
    /// under on a route without sign-in.
    idem_client: String,
    /// A body to check against the route's OpenAPI spec once read.
    openapi: Option<Box<OpenApiBody<'r>>>,
    /// The answer to check against the route's OpenAPI spec.
    openapi_resp: Option<Box<crate::openapi::ResponseCheck>>,
    /// A request the response cache looked up and missed: its answer may
    /// be kept.
    cache: Option<Box<crate::cache::Fill>>,
    /// A gRPC-Web call, turned into gRPC on its way up.
    web: Option<Box<h2up::WebCall>>,
    /// A JSON call the gateway makes to a gRPC method itself.
    grpc_json: Option<Box<JsonCall>>,
    /// The SHA-256 an `auth = "hmac"` route's signature gives for the
    /// body, checked once the body is read whole.
    hmac_digest: Option<[u8; 32]>,
    /// The route's body transforms, for this request's body or answer.
    xform: Option<Box<Xform<'r>>>,
}

/// A route's JSON body transforms for one request: `body` when the request
/// body is read whole and rewritten, and the variables the rules use, for
/// the answer too.
struct Xform<'r> {
    t: &'r crate::transform::Transform,
    env: crate::transform::Env,
    body: bool,
    /// The target before the query rules, which an idempotency key is
    /// matched on.
    client_target: Option<String>,
}

/// A JSON request matched to a gRPC method; its body is read whole first.
struct JsonCall {
    t: Arc<crate::grpc_json::Transcoder>,
    call: crate::grpc_json::Call,
    query: Option<String>,
    /// What the upstream's `hash_on` picks a target by.
    key: Vec<u8>,
    body: Vec<u8>,
}

/// Makes a JSON call's gRPC call and answers with the result. The
/// metadata is the upstream head `prepare` wrote, with what the gateway
/// adds to every request.
async fn grpc_json_answer(
    j: &JsonCall,
    f: &Forward<'_>,
    head: &[u8],
    log: &mut ReqLog,
    rt: &Runtime,
) -> Answer {
    let Some(up) = f.up else {
        return Answer::bad_upstream();
    };
    let mut raw = [httparse::EMPTY_HEADER; MAX_HEADERS + 16];
    let mut req = httparse::Request::new(&mut raw);
    if !matches!(req.parse(head), Ok(httparse::Status::Complete(_))) {
        return Answer::bad_upstream();
    }
    let mut authority = String::new();
    let headers: Vec<(String, String)> = req
        .headers
        .iter()
        .filter_map(|h| {
            let v = std::str::from_utf8(h.value).ok()?;
            if h.name.eq_ignore_ascii_case("host") {
                authority = v.to_string();
            }
            Some((h.name.to_string(), v.to_string()))
        })
        .collect();
    let to = crate::grpc_json::Target {
        up,
        lb: rt.balancers.get(&up.name).map(|b| &**b),
        key: j.key.clone(),
        first: f.target,
    };
    let (reply, target, error) = crate::grpc_json::run(
        &j.t,
        &j.call,
        &to,
        &authority,
        &headers,
        &j.body,
        j.query.as_deref(),
    )
    .await;
    if target.is_some() {
        log.target = target;
    }
    log.error = error;
    log.grpc_status = reply.grpc_status;
    let reply = reply.with_request_id(&log.request_id);
    let mut headers = reply.headers;
    headers.push(("content-type".into(), "application/json".into()));
    Answer::Plugin {
        outcome: reply.outcome,
        status: reply.status,
        headers,
        body: reply.body,
        reuse: f.keepalive,
    }
}

/// A request body the route's OpenAPI spec checks once it is read whole.
struct OpenApiBody<'r> {
    v: &'r crate::openapi::Validator,
    check: crate::openapi::BodyCheck,
    /// The most the spec check reads.
    max: usize,
    content_type: Option<String>,
}

/// A kept answer: fresh (`x-cache: HIT`), or expired and sent because the
/// upstream failed (`STALE`).
fn cache_answer(
    e: &crate::cache::Entry,
    stale: bool,
    shape: Option<&crate::shaping::Shape>,
    accept: Option<&str>,
    reuse: bool,
) -> Answer {
    let (headers, body) =
        crate::cache::answer(e, if stale { "STALE" } else { "HIT" }, shape, accept);
    Answer::Plugin {
        outcome: if stale { "cache_stale" } else { "cache_hit" },
        status: e.status,
        headers,
        body,
        reuse,
    }
}

/// The stale answer of a request whose upstream failed, if it has one.
fn stale_answer(
    shared: &Shared,
    cache: &mut Option<Box<crate::cache::Fill>>,
    shape: Option<&crate::shaping::Shape>,
    accept: Option<&str>,
) -> Option<Answer> {
    let fill = cache.take()?;
    let e = fill.stale.as_ref()?;
    shared.cache.served_stale(&fill.route);
    Some(cache_answer(e, true, shape, accept, false))
}

/// Starts keeping an upstream answer, and marks it `x-cache: MISS`.
fn cache_record(
    cache: Option<Box<crate::cache::Fill>>,
    status: u16,
    buf: &[u8],
    hdrs: &[Hdr],
    plugin: &mut Option<crate::plugins::ResponseAction>,
) -> Option<crate::cache::Recorder> {
    let fill = cache?;
    let a = plugin.get_or_insert_default();
    a.set_headers
        .retain(|(n, _)| !n.eq_ignore_ascii_case(crate::cache::HEADER));
    a.set_headers
        .push((crate::cache::HEADER.to_string(), "MISS".to_string()));
    (*fill).record(status, owned_headers(buf, hdrs))
}

/// Checks an upstream answer's head against the route's OpenAPI spec:
/// `Ok` with the tap its body goes through, if that is checked too, or
/// `Err` when the answer is to be replaced by a 502.
fn openapi_answer(
    check: Option<Box<crate::openapi::ResponseCheck>>,
    status: u16,
    buf: &[u8],
    hdrs: &[Hdr],
    framing: Framing,
    log: &mut ReqLog,
) -> Result<Option<Box<crate::openapi::ResponseTap>>, ()> {
    let Some(check) = check else {
        return Ok(None);
    };
    let find = |n: &str| {
        hdrs.iter()
            .find(|h| eq_ic(slice(buf, h.name), n))
            .and_then(|h| std::str::from_utf8(slice(buf, h.value)).ok())
    };
    let length = match framing {
        Framing::None => Some(0),
        Framing::Length(n) => Some(n),
        _ => None,
    };
    match check.head(status, &find, length != Some(0), length) {
        crate::openapi::RespVerdict::Pass => Ok(None),
        crate::openapi::RespVerdict::Body(t) => Ok(Some(t)),
        crate::openapi::RespVerdict::Refuse(v) => {
            log.error = Some(format!("upstream answered {status}: {}", v.message));
            Err(())
        }
    }
}

fn openapi_refused() -> Answer {
    Answer::Error {
        status: 502,
        error: "response_not_in_spec",
        message: crate::openapi::RESPONSE_REFUSED,
        extra: Vec::new(),
        reuse: false,
    }
}

fn cache_max(rt: &Runtime) -> usize {
    rt.cfg
        .cache
        .as_ref()
        .map_or(crate::cache::DEFAULT_MAX_BYTES, |c| c.max_bytes)
}

const HEALTH_BODY: &[u8] = b"{\"status\":\"ok\"}";

/// A terminated route's answer: its own body, or the gateway's JSON error.
/// A HEAD answer has the status and headers but no body, so the next
/// request on the connection is not read as part of it.
fn terminated(t: &crate::terminate::Terminator, reuse: bool, head: bool) -> Answer {
    match &t.body {
        _ if head => Answer::Plugin {
            outcome: crate::terminate::OUTCOME,
            status: t.status,
            headers: t.headers(),
            body: Vec::new(),
            reuse,
        },
        Some((body, _)) => Answer::Plugin {
            outcome: crate::terminate::OUTCOME,
            status: t.status,
            headers: t.headers(),
            body: body.clone(),
            reuse,
        },
        None => Answer::Error {
            status: t.status,
            error: crate::terminate::OUTCOME,
            message: crate::terminate::MESSAGE,
            extra: t.extra(),
            reuse,
        },
    }
}

async fn answer_h1<C: AsyncWrite + Unpin>(
    client: &mut C,
    log: &mut ReqLog,
    a: &Answer,
) -> io::Result<()> {
    match a {
        Answer::Health { reuse } => {
            log.status = 200;
            log.outcome = "health";
            let mut out = Vec::with_capacity(160);
            let _ = write!(
                out,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nx-request-id: {}\r\n{}\r\n",
                HEALTH_BODY.len(),
                log.request_id,
                if *reuse { "" } else { "connection: close\r\n" }
            );
            out.extend_from_slice(HEALTH_BODY);
            client.write_all(&out).await
        }
        Answer::Challenge { body, reuse } => {
            log.status = 200;
            log.outcome = "acme_challenge";
            let mut out = Vec::with_capacity(160 + body.len());
            let _ = write!(
                out,
                "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nx-request-id: {}\r\n{}\r\n{body}",
                body.len(),
                log.request_id,
                if *reuse { "" } else { "connection: close\r\n" }
            );
            client.write_all(&out).await
        }
        Answer::Error {
            status,
            error,
            message,
            extra,
            reuse,
        } => respond_error(client, log, *status, error, message, extra, *reuse).await,
        Answer::Refused {
            status,
            error,
            message,
            extra,
            reuse,
        } => respond_error(client, log, *status, error, message, extra, *reuse).await,
        Answer::Plugin {
            outcome,
            status,
            headers,
            body,
            reuse,
        } => {
            log.status = *status;
            log.outcome = outcome;
            let mut out = Vec::with_capacity(256 + body.len());
            let _ = write!(
                out,
                "HTTP/1.1 {status} {}\r\n",
                http::StatusCode::from_u16(*status)
                    .ok()
                    .and_then(|c| c.canonical_reason())
                    .unwrap_or("")
            );
            for (k, v) in headers.iter().chain(&log.cors) {
                if k != "x-request-id" {
                    let _ = write!(out, "{k}: {v}\r\n");
                }
            }
            let _ = write!(
                out,
                "content-length: {}\r\nx-request-id: {}\r\n{}\r\n",
                body.len(),
                log.request_id,
                if *reuse { "" } else { "connection: close\r\n" }
            );
            out.extend_from_slice(body);
            client.write_all(&out).await
        }
    }
}

/// Sends one request upstream: a pooled connection first, a fresh one if a
/// pooled one fails before any response byte arrives. Only requests sent
/// whole are retried. When a target can't be connected to, or an idempotent
/// request fails before any answer, another target of the same upstream is
/// tried, up to the upstream's `retries`. Returns the connection, the
/// response head, which is in `ubuf`, the target that answered, and its
/// count of requests in flight, for `least_connections` upstreams.
#[allow(clippy::too_many_arguments)]
async fn exchange<R: AsyncRead + Unpin>(
    worker: &Worker,
    rt: &Runtime,
    up: Option<&UpstreamConfig>,
    idempotent: bool,
    mut target: SocketAddr,
    sni: Option<&str>,
    head: &[u8],
    body: Framing,
    src: &mut R,
    buf: &mut BytesMut,
    ubuf: &mut BytesMut,
) -> io::Result<(Up, RespHead, SocketAddr, Option<InFlight>)> {
    let (connect_in, read_in) = up_times(up);
    let mut retries = up.map_or(0, |u| u.retries);
    let mut tried: Vec<SocketAddr> = Vec::new();
    let mut stale = 0;
    let balancer = up.and_then(|u| rt.balancers.get(&u.name));
    loop {
        // Counted from the first byte sent until the caller drops it, once
        // the answer is through.
        let in_flight = balancer.and_then(|b| b.start(target));
        // After a pooled connection turned out closed, the next try opens a
        // fresh one: the others in the pool sat idle as long or longer
        // (it is last in, first out), so under a burst they are likely
        // closed too, and trying them in turn can use up the retries.
        let pooled_conn = if stale == 0 {
            worker.take(target, sni)
        } else {
            None
        };
        let (mut conn, pooled) = match pooled_conn {
            Some(s) => (s, true),
            None => match connect(target, sni, connect_in).await {
                Ok(c) => (c, false),
                Err(e) => {
                    if let Some(b) = balancer {
                        b.record(target, false);
                    }
                    match next_target(rt, up, &mut tried, target, &mut retries) {
                        Some(next) => {
                            target = next;
                            continue;
                        }
                        None => return Err(e),
                    }
                }
            },
        };
        ubuf.clear();
        let sent = async {
            conn.write_all(head).await?;
            copy_body(body, src, buf, &mut conn, CLIENT_IDLE, false, true, None).await?;
            read_response_head(&mut conn, ubuf, read_in).await
        }
        .await;
        match sent {
            Ok(r) => {
                if let Some(b) = balancer {
                    b.record(target, !b.failed_status(r.status));
                }
                return Ok((conn, r, target, in_flight));
            }
            // A pooled connection the upstream closed while it sat idle
            // fails at once with a close; try a fresh one. A timeout is
            // not that: the upstream has the request and may be acting on
            // it, so sending it again could run it twice.
            Err(e)
                if pooled
                    && stale == 0
                    && body == Framing::None
                    && ubuf.is_empty()
                    && closed_by_peer(&e) =>
            {
                stale += 1;
            }
            Err(e) => {
                if let Some(b) = balancer {
                    b.record(target, false);
                }
                if idempotent
                    && body == Framing::None
                    && ubuf.is_empty()
                    && let Some(next) = next_target(rt, up, &mut tried, target, &mut retries)
                {
                    target = next;
                    continue;
                }
                return Err(e);
            }
        }
    }
}

/// Another healthy target of the upstream, not tried yet for this request,
/// while retries are left.
fn next_target(
    rt: &Runtime,
    up: Option<&UpstreamConfig>,
    tried: &mut Vec<SocketAddr>,
    failed: SocketAddr,
    retries: &mut u8,
) -> Option<SocketAddr> {
    if *retries == 0 {
        return None;
    }
    let up = up?;
    tried.push(failed);
    let next = rt.balancers.get(&up.name)?.pick_except(b"", tried)?;
    *retries -= 1;
    Some(next)
}

// ---------------------------------------------------------------------------
// LLM routes
//
// A route with `[[llm.route]]` limits has its request body read whole and
// passed to `Llm::check` before anything goes upstream. The check may refuse
// it, send it to another upstream by model, and add the provider's key. The
// answer's body is then watched for the token counts the provider reports.

/// Rewrites the upstream head `prepare` built for a body the gateway holds
/// whole, and puts the body after it: the length, the host, any headers to
/// set and the signature change, with the body's digest when the signing
/// upstream has `sign_body`; everything else stays.
#[allow(clippy::too_many_arguments)]
fn write_whole_head(
    c: &mut Conn,
    method: &str,
    log: &ReqLog,
    rt: &Runtime,
    sign_with: &str,
    new_host: Option<&str>,
    set_headers: &[(String, String)],
    body: &[u8],
    had_body: bool,
) {
    let old = std::mem::take(&mut c.out);
    let mut lines = old.split(|&b| b == b'\n');
    let request_line = lines.next().unwrap_or(b"");
    let out = &mut c.out;
    out.extend_from_slice(request_line);
    out.push(b'\n');
    let mut host = String::new();
    for line in lines {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            break;
        }
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            continue;
        };
        let name = &line[..colon];
        if eq_ic(name, "host") {
            if new_host.is_some() {
                continue;
            }
            host = String::from_utf8_lossy(line[colon + 1..].trim_ascii()).into_owned();
        }
        if eq_ic(name, "content-length")
            || eq_ic(name, "transfer-encoding")
            || eq_ic(name, "content-digest")
            || eq_hdr(name, crate::signing::HEADER)
            || set_headers.iter().any(|(n, _)| eq_hdr(name, n))
        {
            continue;
        }
        out.extend_from_slice(line);
        out.extend_from_slice(b"\r\n");
    }
    if let Some(h) = new_host {
        let _ = write!(out, "host: {h}\r\n");
        host = h.to_string();
    }
    for (n, v) in set_headers {
        let _ = write!(out, "{n}: {v}\r\n");
    }
    if let Some(secret) = rt.signers.get(sign_with) {
        let digest = rt
            .cfg
            .upstream(sign_with)
            .is_some_and(|u| u.sign_body)
            .then(|| crate::signing::content_digest(body));
        if let Some(d) = &digest {
            let _ = write!(out, "content-digest: {d}\r\n");
        }
        let line = String::from_utf8_lossy(request_line);
        let target = line.split(' ').nth(1).unwrap_or("/");
        let sig = crate::signing::sign_body(
            secret,
            method,
            target,
            &host,
            &log.request_id,
            log.consumer.as_deref().unwrap_or(""),
            digest.as_deref(),
        );
        let _ = write!(out, "{}: {sig}\r\n", crate::signing::HEADER);
    }
    if !body.is_empty() || had_body {
        let _ = write!(out, "content-length: {}\r\n", body.len());
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(body);
}

/// For an upstream with `sign_body`: reads the body whole and writes the
/// head with its digest and signature. Also checks an `auth = "hmac"`
/// route's signed digest. The permit holds room for the body
/// under the gateway-wide cap; keep it until the request is sent.
async fn body_gate<R: AsyncRead + Unpin>(
    c: &mut Conn,
    f: &mut Forward<'_>,
    method: &str,
    src: &mut R,
    log: &mut ReqLog,
    rt: &Runtime,
    shared: &Shared,
) -> Result<
    (
        crate::signing::BodyPermit,
        Option<crate::idempotency::Recorder>,
    ),
    Answer,
> {
    let route = &rt.cfg.routes[log.route.expect("a forwarded request has a route")];
    let idem = route.idempotency.as_ref().filter(|_| f.idem_key.is_some());
    let max = match (f.up.filter(|u| u.sign_body), idem) {
        (Some(u), Some(i)) => u.sign_body_max_bytes.min(i.max_body_bytes),
        (Some(u), None) => u.sign_body_max_bytes,
        (None, Some(i)) => i.max_body_bytes,
        // Only an `hmac_validate_body` route with no other reason to read
        // the body whole, nor a `max_body_bytes`, keeps this.
        (None, None) => crate::hmacauth::DEFAULT_MAX_BODY,
    };
    // The route's own body limit, when it has one.
    let route_max = f
        .shape
        .and_then(|s| s.max_body())
        .map(|m| usize::try_from(m).unwrap_or(usize::MAX));
    let signs = f.up.is_some_and(|u| u.sign_body);
    // The OpenAPI check's own limit.
    let max = match &f.openapi {
        Some(o) if signs || idem.is_some() => max.min(o.max),
        Some(o) => o.max,
        None => max,
    };
    let max = match route_max {
        Some(r) if signs || idem.is_some() || f.openapi.is_some() => max.min(r),
        Some(r) => r,
        None => max,
    };
    let max = match &f.grpc_json {
        Some(j) if signs || idem.is_some() || f.openapi.is_some() || route_max.is_some() => {
            max.min(j.t.max_body)
        }
        Some(j) => j.t.max_body,
        None => max,
    };
    // The JSON transform's own cap, at most the route's limit already.
    let transform = f.xform.as_ref().filter(|x| x.body);
    let max = match transform {
        Some(x) if signs || idem.is_some() || f.openapi.is_some() || route_max.is_some() => {
            max.min(x.t.request_max())
        }
        Some(x) => x.t.request_max(),
        None => max,
    };
    let room = match f.framing {
        Framing::None => 0,
        Framing::Length(n) => usize::try_from(n).unwrap_or(usize::MAX).min(max),
        _ => max,
    };
    let Some(permit) = crate::signing::reserve_body(room) else {
        return Err(Answer::Refused {
            status: 503,
            error: "busy",
            message: "too many large requests are in progress; try again shortly".into(),
            extra: vec![("retry-after", "1".into())],
            reuse: false,
        });
    };
    let body = match read_whole(f.framing, src, &mut c.buf, max).await {
        Ok(Some(b))
            if f.hmac_digest
                .is_some_and(|d| d != crate::hmacauth::body_digest(&b)) =>
        {
            crate::hmacauth::count_refusal(crate::hmacauth::Refusal::BadDigest);
            return Err(Answer::Error {
                status: 401,
                error: "unauthorized",
                message: crate::hmacauth::Refusal::BadDigest.message(),
                extra: vec![("www-authenticate", route.hmac_challenge())],
                reuse: false,
            });
        }
        Ok(Some(b)) => b,
        Ok(None) => {
            if let Some(x) = transform {
                x.t.request_too_big();
            }
            return Err(Answer::Refused {
                status: 413,
                error: "body_too_large",
                message: format!("the request body is larger than {max} bytes"),
                extra: Vec::new(),
                reuse: false,
            });
        }
        Err(e) => {
            log.error = Some(e.to_string());
            return Err(Answer::Error {
                status: 400,
                error: "bad_request",
                message: "the request body could not be read",
                extra: Vec::new(),
                reuse: false,
            });
        }
    };
    if let Some(o) = &f.openapi
        && let Some(x) = o.v.body(
            method,
            &log.path,
            &o.check,
            o.content_type.as_deref(),
            &body,
        )
    {
        return Err(Answer::Refused {
            status: x.status,
            error: x.error,
            message: x.message,
            extra: Vec::new(),
            reuse: false,
        });
    }
    // The route's JSON transform, after the OpenAPI check: what goes
    // upstream (and is signed) is its result. An idempotency key is matched
    // on the client's own body, as a rule may put a value in that differs
    // each time, such as `$request_id`.
    let client_body = transform.filter(|_| idem.is_some()).map(|_| body.clone());
    let body = match transform.map(|x| x.t.request_body(&body, &x.env)) {
        None => body,
        Some(Ok(b)) => b,
        Some(Err(crate::transform::BodyError::Invalid(message))) => {
            return Err(Answer::Refused {
                status: 400,
                error: "invalid_json",
                message,
                extra: Vec::new(),
                reuse: false,
            });
        }
        Some(Err(crate::transform::BodyError::Busy)) => {
            return Err(Answer::Refused {
                status: 503,
                error: "busy",
                message: "too many large requests are in progress; try again shortly".into(),
                extra: vec![("retry-after", "1".into())],
                reuse: false,
            });
        }
    };
    write_whole_head(
        c,
        method,
        log,
        rt,
        f.up.map_or(route.upstream.as_str(), |u| u.name.as_str()),
        None,
        &[],
        &body,
        f.framing != Framing::None,
    );
    f.framing = Framing::None;
    if let Some(j) = &mut f.grpc_json {
        j.body = body;
        return Ok((permit, None));
    }
    let (Some(i), Some(key)) = (idem, f.idem_key.as_deref()) else {
        return Ok((permit, None));
    };
    // The request as the upstream gets it: method, path and query, body,
    // before the route's transform.
    let line = c.out.split(|&b| b == b'\r').next().unwrap_or(b"");
    let target = match f.xform.as_ref().and_then(|x| x.client_target.as_deref()) {
        Some(t) => std::borrow::Cow::Borrowed(t),
        None => String::from_utf8_lossy(line.split(|&b| b == b' ').nth(1).unwrap_or(b"/")),
    };
    let fp =
        crate::idempotency::fingerprint(method, &target, client_body.as_deref().unwrap_or(&body));
    let scope = idem_scope(&route.name, log, &f.idem_client);
    idem_begin(shared, &scope, key, fp, i)
        .await
        .map(|r| (permit, r))
}

/// An idempotent request whose exchange failed: a key whose request never
/// reached a target (every connection refused or timed out) is free again;
/// any other failure leaves its outcome unknown.
fn idem_failed(idem: Option<crate::idempotency::Recorder>, e: &io::Error) {
    if let Some(mut r) = idem
        && let Some(t) = r.ticket.take()
        && (e.kind() == io::ErrorKind::ConnectionRefused || e.to_string() == "connect timed out")
    {
        t.release();
    }
}

/// Whose keys a request's key is among: the route and the consumer, or the
/// client address on a route without sign-in.
fn idem_scope(route: &str, log: &ReqLog, client_ip: &str) -> String {
    match (&log.consumer, &log.consumer_auth) {
        (Some(c), Some(how)) => format!("{route}|{how}:{c}"),
        (Some(c), None) => format!("{route}|{c}"),
        _ => format!("{route}|ip:{client_ip}"),
    }
}

/// Looks a key up: a recorder for a first request, or the answer for one
/// seen before.
async fn idem_begin(
    shared: &Shared,
    scope: &str,
    key: &str,
    fp: [u8; 32],
    i: &crate::config::Idempotency,
) -> Result<Option<crate::idempotency::Recorder>, Answer> {
    use crate::idempotency::Begin;
    let ttl = Duration::from_secs(i.ttl_secs);
    let conflict = |status, error, message: &str| Answer::Refused {
        status,
        error,
        message: message.to_string(),
        extra: Vec::new(),
        reuse: false,
    };
    match shared
        .idempotency
        .begin_fleet(scope, key, fp, ttl, i.max_keys_per_caller)
        .await
    {
        Begin::Go(t) => Ok(Some(crate::idempotency::Recorder::new(t, i.max_body_bytes))),
        Begin::Replay(a) => {
            let mut headers = a.headers.clone();
            headers.push((crate::idempotency::REPLAYED.to_string(), "true".to_string()));
            Err(Answer::Plugin {
                status: a.status,
                headers,
                body: a.body.clone(),
                reuse: false,
                outcome: "idempotent_replay",
            })
        }
        Begin::InProgress => Err(conflict(
            409,
            "idempotency_key_in_use",
            "a request with this idempotency key is still in progress; retry later",
        )),
        Begin::Unknown => Err(conflict(
            409,
            "idempotency_outcome_unknown",
            "a request with this idempotency key reached the upstream but its answer was lost, \
             so it may have been carried out; check before retrying with a new key",
        )),
        Begin::Mismatch => Err(conflict(
            422,
            "idempotency_key_reused",
            "this idempotency key was used for a different request",
        )),
        Begin::CallerFull => Err(Answer::Refused {
            status: 429,
            error: "idempotency_keys_exhausted",
            message:
                "you hold the most idempotency keys this route allows; retry once older ones expire"
                    .into(),
            extra: vec![("retry-after", "60".into())],
            reuse: false,
        }),
        Begin::Full => Err(Answer::Refused {
            status: 503,
            error: "idempotency_store_full",
            message: "the gateway holds the most idempotency keys it can; retry shortly".into(),
            extra: vec![("retry-after", "60".into())],
            reuse: false,
        }),
    }
}

/// The target of an LLM request whose route's own upstream had no healthy
/// one: the LLM check picks it.
const NO_TARGET: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 0);

/// Whether an upstream has a healthy target now.
pub(crate) fn upstream_available(rt: &Runtime, name: &str) -> bool {
    rt.balancers.get(name).is_some_and(|lb| lb.any_healthy())
}

/// Most mirrored requests in flight at once, over the whole gateway. Past
/// it, requests are not copied: a slow mirror never holds up real traffic.
const MAX_MIRRORS: usize = 256;

/// Longest a mirrored request may take, whatever its upstream's timeouts.
const MIRROR_TIMEOUT: Duration = Duration::from_secs(30);

static MIRRORS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Copies a request, sent whole as `request` (head and body), to route
/// `route`'s mirror, when it has one and this request is in its share. The
/// copy goes on its own connection, marked `x-dwarpal-mirror: 1`; its
/// answer is read and dropped.
pub(crate) fn mirror(rt: &Runtime, route: usize, request: &[u8]) {
    let Some(m) = &rt.cfg.routes[route].mirror else {
        return;
    };
    if !crate::balance::to_mirror(m) {
        return;
    }
    let (Some(u), Some(addr)) = (
        rt.cfg.upstream(&m.upstream),
        rt.balancers.get(&m.upstream).and_then(|b| b.pick(b"")),
    ) else {
        return;
    };
    // Copies go out over HTTP/1.1 only.
    if u.http2 {
        return;
    }
    let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else {
        return;
    };
    // Only requests that change nothing are copied, as on both engines: a
    // copied POST would be carried out twice if the mirror shares data.
    let safe = [&b"GET "[..], b"HEAD ", b"OPTIONS "]
        .iter()
        .any(|m| request.starts_with(m));
    if !safe || end + 4 != request.len() {
        return;
    }
    if MIRRORS.fetch_add(1, Ordering::Relaxed) >= MAX_MIRRORS {
        MIRRORS.fetch_sub(1, Ordering::Relaxed);
        return;
    }
    // The same head, but this connection closes after one answer. The
    // signature was made for the route's own upstream: a mirror (often a
    // less trusted test system) must not get a request it could replay
    // there, so it goes. A TLS mirror is asked for by its own name.
    let tls_host = u.tls.then_some(u.sni.as_str()).filter(|h| !h.is_empty());
    let mut bytes = Vec::with_capacity(request.len() + 48);
    for line in request[..end + 2].split_inclusive(|&b| b == b'\n') {
        let name = line.split(|&b| b == b':').next().unwrap_or(b"");
        if eq_ic(name, "connection")
            || eq_ic(name, "x-dwarpal-mirror")
            || eq_hdr(name, crate::signing::HEADER)
            || (tls_host.is_some() && eq_ic(name, "host"))
        {
            continue;
        }
        bytes.extend_from_slice(line);
    }
    if let Some(h) = tls_host {
        bytes.extend_from_slice(format!("host: {h}\r\n").as_bytes());
    }
    bytes.extend_from_slice(b"connection: close\r\nx-dwarpal-mirror: 1\r\n\r\n");
    bytes.extend_from_slice(&request[end + 4..]);
    let sni = u.tls.then(|| u.sni.clone());
    let within = u.connect_timeout();
    tokio::spawn(async move {
        let _ = timeout(MIRROR_TIMEOUT, async {
            let mut conn = connect(addr, sni.as_deref(), within).await?;
            conn.write_all(&bytes).await?;
            let mut sink = [0u8; 4096];
            while conn.read(&mut sink).await? > 0 {}
            Ok::<_, io::Error>(())
        })
        .await;
        MIRRORS.fetch_sub(1, Ordering::Relaxed);
    });
}

/// Reads a request body whole. `None` when it is larger than `max`.
async fn read_whole<R: AsyncRead + Unpin>(
    framing: Framing,
    src: &mut R,
    buf: &mut BytesMut,
    max: usize,
) -> io::Result<Option<Vec<u8>>> {
    match framing {
        Framing::None => Ok(Some(Vec::new())),
        Framing::Length(n) => {
            if n > max as u64 {
                return Ok(None);
            }
            let n = n as usize;
            while buf.len() < n {
                read_more(src, buf, CLIENT_IDLE).await?;
            }
            let body = buf[..n].to_vec();
            buf.advance(n);
            Ok(Some(body))
        }
        Framing::Chunked => {
            let mut c = Chunked::default();
            let mut body = Vec::new();
            loop {
                if !buf.is_empty() {
                    let n = c
                        .decode(buf, &mut |d| body.extend_from_slice(d))
                        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                    buf.advance(n);
                    if body.len() > max {
                        return Ok(None);
                    }
                }
                if c.done() {
                    return Ok(Some(body));
                }
                read_more(src, buf, CLIENT_IDLE).await?;
            }
        }
        Framing::UntilClose => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a request body must have a length",
        )),
    }
}

/// One LLM request's token accounting. Dropping it charges what was used,
/// so a client that goes away mid-answer is still counted.
struct LlmGuard<'r> {
    llm: &'r crate::llm::Llm,
    ticket: Option<crate::llm::Ticket>,
    /// The room this request's body holds, given back at the end.
    _permit: crate::llm::BodyPermit,
}

impl LlmGuard<'_> {
    fn observe(&mut self, status: u16, buf: &[u8], hdrs: &[Hdr]) {
        if let Some(t) = &mut self.ticket {
            let headers: Vec<(&str, &str)> = hdrs
                .iter()
                .filter_map(|h| {
                    Some((
                        std::str::from_utf8(slice(buf, h.name)).ok()?,
                        std::str::from_utf8(slice(buf, h.value)).ok()?,
                    ))
                })
                .collect();
            self.llm.observe(t, status, &headers);
        }
    }

    fn feed(&mut self, chunk: &[u8]) {
        if let Some(t) = &mut self.ticket {
            self.llm.feed(t, chunk);
        }
    }
}

impl Drop for LlmGuard<'_> {
    fn drop(&mut self) {
        if let Some(t) = self.ticket.take() {
            self.llm.finish(t);
        }
    }
}

/// The request's headers as text, for `Llm::check`.
fn owned_headers(buf: &[u8], hdrs: &[Hdr]) -> Vec<(String, String)> {
    hdrs.iter()
        .map(|h| {
            (
                String::from_utf8_lossy(slice(buf, h.name)).into_owned(),
                String::from_utf8_lossy(slice(buf, h.value)).into_owned(),
            )
        })
        .collect()
}

/// Reads an LLM route's body and checks it. On success the upstream head in
/// `c.out` carries the body, its length, the provider's key, and the
/// signature for the upstream it now goes to; `f` points at that upstream.
#[allow(clippy::too_many_arguments)]
async fn llm_gate<'r, R: AsyncRead + Unpin>(
    c: &mut Conn,
    f: &mut Forward<'r>,
    headers: &[(String, String)],
    method: &str,
    path: &str,
    src: &mut R,
    log: &mut ReqLog,
    rt: &'r Runtime,
) -> Result<LlmGuard<'r>, Answer> {
    let llm = rt.llm.as_ref().expect("an LLM route needs [llm]");
    let route = &rt.cfg.routes[log.route.expect("an LLM route was matched")];
    let Some(permit) = llm.reserve_body() else {
        return Err(Answer::Refused {
            status: 503,
            error: "busy",
            message: "too many large requests are in progress; try again shortly".into(),
            extra: vec![("retry-after", "1".into())],
            reuse: false,
        });
    };
    let max = f
        .shape
        .and_then(|s| s.max_body())
        .map_or(llm.max_body_bytes(), |m| {
            usize::try_from(m)
                .unwrap_or(usize::MAX)
                .min(llm.max_body_bytes())
        });
    let body = match read_whole(f.framing, src, &mut c.buf, max).await {
        Ok(Some(b)) => b,
        Ok(None) => {
            return Err(Answer::Refused {
                status: 413,
                error: "body_too_large",
                message: format!("the request body is larger than {max} bytes"),
                extra: Vec::new(),
                reuse: false,
            });
        }
        Err(e) => {
            log.error = Some(e.to_string());
            return Err(Answer::Error {
                status: 400,
                error: "bad_request",
                message: "the request body could not be read",
                extra: Vec::new(),
                reuse: false,
            });
        }
    };
    let refs: Vec<(&str, &str)> = headers
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    let who = llm_consumer(log);
    let available = |name: &str| upstream_available(rt, name);
    let decision = llm.check(&crate::llm::LlmRequest {
        route: &route.name,
        consumer: who.as_deref(),
        client_ip: &c.client_ip,
        method,
        path,
        headers: &refs,
        body: &body,
        available: &available,
    });
    let (upstream, set_headers, body, ticket) = match decision {
        crate::llm::Decision::Refuse {
            status,
            error,
            message,
            retry_after,
        } => {
            let extra = retry_after
                .map(|s| vec![("retry-after", s.to_string())])
                .unwrap_or_default();
            return Err(Answer::Refused {
                status,
                error,
                message,
                extra,
                reuse: f.keepalive,
            });
        }
        crate::llm::Decision::Respond {
            status,
            headers,
            body,
            outcome,
        } => {
            return Err(Answer::Plugin {
                status,
                headers,
                body,
                reuse: f.keepalive,
                outcome,
            });
        }
        crate::llm::Decision::Allow {
            upstream,
            set_headers,
            body: redacted,
            ticket,
        } => (upstream, set_headers, redacted.unwrap_or(body), ticket),
    };
    let guard = LlmGuard {
        llm,
        ticket: Some(ticket),
        _permit: permit,
    };

    // Another upstream for this model: its target, its TLS name as the
    // host it is asked for, and its signing secret.
    let mut sign_with = route.upstream.as_str();
    let mut new_host: Option<&str> = None;
    let name = upstream.as_deref().unwrap_or(&route.upstream);
    if name != route.upstream || f.target == NO_TARGET {
        let Some(u) = rt.cfg.upstream(name) else {
            return Err(Answer::bad_upstream());
        };
        let Some(addr) = rt.balancers.get(name).and_then(|lb| lb.pick(b"")) else {
            return Err(Answer::Error {
                status: 503,
                error: "no_healthy_upstream",
                message: "no healthy upstream target",
                extra: Vec::new(),
                reuse: false,
            });
        };
        f.target = addr;
        f.sni = if u.tls { Some(u.sni.as_str()) } else { None };
        f.up = Some(u);
        new_host = f.sni;
        sign_with = u.name.as_str();
        log.target = Some(addr);
    }

    write_whole_head(
        c,
        method,
        log,
        rt,
        sign_with,
        new_host,
        &set_headers,
        &body,
        f.framing != Framing::None,
    );
    f.framing = Framing::None;
    Ok(guard)
}

async fn handle<C: AsyncRead + AsyncWrite + Unpin>(
    client: &mut C,
    c: &mut Conn,
    head: &ReqHead,
    log: &mut ReqLog,
    rt: &Runtime,
    shared: &Shared,
    worker: &Worker,
) -> io::Result<Next> {
    let mut f = match prepare(c, head, log, rt, shared).await {
        Plan::Forward(f) => f,
        Plan::Answer(a) => {
            answer_h1(client, log, &a).await?;
            return Ok(if a.reuse() {
                c.buf.advance(head.len);
                Next::KeepAlive
            } else {
                Next::Close
            });
        }
    };
    let client_minor = head.minor;
    let mut llm_guard = None;
    let mut idem = None;
    // Room held for a signed body until the request is done.
    let mut _sign_permit = None;
    if f.llm {
        let headers = owned_headers(&c.buf, &head.hdrs);
        let method = std::str::from_utf8(slice(&c.buf, head.method))
            .unwrap_or("")
            .to_string();
        let path = log.path.clone();
        c.buf.advance(head.len);
        match llm_gate(c, &mut f, &headers, &method, &path, client, log, rt).await {
            Ok(g) => llm_guard = Some(g),
            Err(a) => {
                answer_h1(client, log, &a).await?;
                return Ok(if a.reuse() {
                    Next::KeepAlive
                } else {
                    Next::Close
                });
            }
        }
    } else if f.whole_body {
        let method = std::str::from_utf8(slice(&c.buf, head.method))
            .unwrap_or("")
            .to_string();
        c.buf.advance(head.len);
        match body_gate(c, &mut f, &method, client, log, rt, shared).await {
            Ok((p, r)) => {
                _sign_permit = Some(p);
                idem = r;
            }
            Err(a) => {
                answer_h1(client, log, &a).await?;
                return Ok(Next::Close);
            }
        }
    } else {
        c.buf.advance(head.len);
    }
    if let Some(j) = f.grpc_json.take() {
        let a = grpc_json_answer(&j, &f, &c.out, log, rt).await;
        answer_h1(client, log, &a).await?;
        return Ok(if a.reuse() {
            Next::KeepAlive
        } else {
            Next::Close
        });
    }
    let Forward {
        rate,
        target: target_addr,
        sni,
        up,
        idempotent,
        upgrade_to,
        mut keepalive,
        framing,
        is_head,
        llm: f_llm,
        plugins,
        shape,
        origin,
        accept_encoding,
        mut cache,
        web,
        openapi_resp,
        xform,
        ..
    } = f;
    // A request body already read in full goes out with the head.
    let body_now = match framing {
        Framing::Length(n) if n <= COALESCE && n as usize <= c.buf.len() => {
            c.out.extend_from_slice(&c.buf[..n as usize]);
            c.buf.advance(n as usize);
            Framing::None
        }
        f => f,
    };
    // Only a request held whole is mirrored: a streamed body can't be read
    // twice.
    if body_now == Framing::None
        && upgrade_to.is_none()
        && let Some(i) = log.route
    {
        mirror(rt, i, &c.out);
    }

    let sent = if up.is_some_and(|u| u.http2) {
        h2up::exchange_h2(
            worker,
            rt,
            up,
            target_addr,
            sni,
            &c.out,
            body_now,
            client,
            &mut c.buf,
            &mut c.ubuf,
            web.as_deref(),
        )
        .await
    } else {
        exchange(
            worker,
            rt,
            up,
            idempotent,
            target_addr,
            sni,
            &c.out,
            body_now,
            client,
            &mut c.buf,
            &mut c.ubuf,
        )
        .await
    };
    let (mut upstream, resp, target_addr, _in_flight) = match sent {
        Ok(x) => {
            log.target = Some(x.2);
            x
        }
        Err(e) => {
            log.error = Some(e.to_string());
            idem_failed(idem, &e);
            let a = stale_answer(shared, &mut cache, shape, accept_encoding.as_deref())
                .unwrap_or_else(|| Answer::upstream_failure(&e));
            answer_h1(client, log, &a).await?;
            return Ok(Next::Close);
        }
    };

    // Response framing, and whether the upstream connection can be reused.
    let ub: &[u8] = &c.ubuf;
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
            Err(e) => {
                log.error = Some(e.to_string());
                respond_error(
                    client,
                    log,
                    502,
                    "upstream_error",
                    "the upstream service failed to answer",
                    &[],
                    false,
                )
                .await?;
                return Ok(Next::Close);
            }
        }
    };
    // A body that ends when the upstream closes is re-sent chunked to an
    // HTTP/1.1 client, which keeps its connection; an HTTP/1.0 client gets
    // it as is and the connection closes.
    let rechunk = rframing == Framing::UntilClose && client_minor == 1;
    if rframing == Framing::UntilClose {
        up_keepalive = false;
        if !rechunk {
            keepalive = false;
        }
    }
    if upgrade_to.is_some() {
        // Whatever the answer, this connection was offered a protocol
        // switch: neither side is reused afterwards.
        keepalive = false;
        up_keepalive = false;
    }
    if resp.status >= 500
        && let Some(a) = stale_answer(shared, &mut cache, shape, accept_encoding.as_deref())
    {
        log.error = Some(format!("upstream answered {}", resp.status));
        answer_h1(client, log, &a).await?;
        return Ok(Next::Close);
    }
    // The route's JSON transform, before the OpenAPI check of the answer,
    // the cache and compression, which all see what the client gets.
    let (mut resp, mut rframing, mut rechunk) = (resp, rframing, rechunk);
    if let Some(x) = xform
        .as_deref()
        .filter(|_| upgrade_to.is_none() && resp.status != 101)
    {
        match transform_answer(
            x,
            &mut upstream,
            &mut c.ubuf,
            &resp,
            rframing,
            up_times(up).1,
        )
        .await
        {
            Ok(Some((head, framing))) => {
                (resp, rframing, rechunk) = (head, framing, false);
            }
            Ok(None) => {}
            Err(e) => {
                log.error = Some(e.to_string());
                respond_error(
                    client,
                    log,
                    502,
                    "upstream_error",
                    "the upstream service failed to answer",
                    &[],
                    false,
                )
                .await?;
                return Ok(Next::Close);
            }
        }
    }
    let ub: &[u8] = &c.ubuf;
    let mut oa_tap = if resp.status == 101 {
        None
    } else {
        match openapi_answer(openapi_resp, resp.status, ub, &resp.hdrs, rframing, log) {
            Ok(t) => t,
            Err(()) => {
                answer_h1(client, log, &openapi_refused()).await?;
                return Ok(Next::Close);
            }
        }
    };
    log.status = resp.status;
    if let Some(g) = &mut llm_guard {
        g.observe(resp.status, ub, &resp.hdrs);
    }
    if let Some(r) = &mut idem {
        r.head(resp.status, owned_headers(ub, &resp.hdrs).into_iter());
    }
    let mut plugin = None;
    if plugins && resp.status != 101 {
        match plugin_response(rt, log, resp.status, ub, &resp.hdrs).await {
            Some(a) => plugin = Some(a),
            None => {
                answer_h1(client, log, &plugin_failed()).await?;
                return Ok(Next::Close);
            }
        }
    }
    let mut compress = None;
    if resp.status != 101 {
        // Compressed bodies go chunked, which HTTP/1.0 lacks.
        let can_compress = client_minor == 1 && rframing != Framing::None && upgrade_to.is_none();
        (plugin, compress) = shape_response(
            shape,
            origin.as_deref(),
            accept_encoding.as_deref().filter(|_| can_compress),
            resp.status,
            ub,
            &resp.hdrs,
            plugin,
        );
    }
    let mut cache_rec = if resp.status == 101 {
        None
    } else {
        cache_record(cache, resp.status, ub, &resp.hdrs, &mut plugin)
    };
    let rechunk = rechunk && compress.is_none();

    if resp.status == 101 && upgrade_to.is_some() {
        // Switched: send the 101 on, then pass bytes both ways until one
        // side closes.
        let out = &mut c.out;
        out.clear();
        out.extend_from_slice(b"HTTP/1.1 101 ");
        out.extend_from_slice(slice(ub, resp.reason));
        out.extend_from_slice(b"\r\n");
        for h in &resp.hdrs {
            let name = slice(ub, h.name);
            if (hop_by_hop(name) && !eq_ic(name, "upgrade")) || eq_ic(name, "x-request-id") {
                continue;
            }
            out.extend_from_slice(name);
            out.extend_from_slice(b": ");
            out.extend_from_slice(slice(ub, h.value));
            out.extend_from_slice(b"\r\n");
        }
        let _ = write!(
            out,
            "connection: upgrade\r\nx-request-id: {}\r\n\r\n",
            log.request_id
        );
        c.ubuf.advance(resp.len);
        client.write_all(&c.out).await?;
        if !c.ubuf.is_empty() {
            client.write_all(&c.ubuf).await?;
            c.ubuf.clear();
        }
        if !c.buf.is_empty() {
            upstream.write_all(&c.buf).await?;
            c.buf.clear();
        }
        log.outcome = "upgraded";
        tokio::io::copy_bidirectional(client, &mut upstream).await?;
        return Ok(Next::Close);
    }

    let out = &mut c.out;
    out.clear();
    let _ = write!(out, "HTTP/1.1 {} ", resp.status);
    out.extend_from_slice(slice(ub, resp.reason));
    out.extend_from_slice(b"\r\n");
    for h in &resp.hdrs {
        let name = slice(ub, h.name);
        if hop_by_hop(name)
            || eq_ic(name, "x-request-id")
            || plugin.as_ref().is_some_and(|a| {
                a.remove_headers.iter().any(|n| eq_ic(name, n))
                    || a.set_headers.iter().any(|(n, _)| eq_ic(name, n))
            })
        {
            continue;
        }
        out.extend_from_slice(name);
        out.extend_from_slice(b": ");
        out.extend_from_slice(slice(ub, h.value));
        out.extend_from_slice(b"\r\n");
    }
    if let Some(a) = &plugin {
        for (n, v) in &a.set_headers {
            if !gateway_sets_response(n) {
                let _ = write!(out, "{n}: {v}\r\n");
            }
        }
    }
    if rechunk || compress.is_some() {
        out.extend_from_slice(b"transfer-encoding: chunked\r\n");
    }
    let _ = write!(out, "x-request-id: {}\r\n", log.request_id);
    if c.https
        && let Some(alt) = ALT_SVC.get()
    {
        let _ = write!(out, "alt-svc: {alt}\r\n");
    }
    if let Some(d) = rate {
        let _ = write!(
            out,
            "ratelimit-limit: {}\r\nratelimit-remaining: {}\r\nratelimit-reset: {}\r\n",
            d.limit,
            d.remaining,
            d.reset_secs()
        );
    }
    if !keepalive || STOPPING.load(Ordering::Relaxed) {
        out.extend_from_slice(b"connection: close\r\n");
    }
    out.extend_from_slice(b"\r\n");
    c.ubuf.advance(resp.len);
    if let Some(enc) = compress {
        client.write_all(&c.out).await?;
        let tap = f_llm || idem.is_some() || cache_rec.is_some() || oa_tap.is_some();
        let mut feed = |d: &[u8]| {
            if let Some(g) = &mut llm_guard {
                g.feed(d);
            }
            if let Some(r) = &mut idem {
                r.feed(d);
            }
            if let Some(r) = &mut cache_rec {
                r.feed(d);
            }
            if let Some(t) = &mut oa_tap {
                t.feed(d);
            }
        };
        compressed_h1(
            enc,
            rframing,
            &mut upstream,
            &mut c.ubuf,
            client,
            up_times(up).1,
            if tap { Some(&mut feed) } else { None },
        )
        .await?;
        if let Some(r) = idem {
            r.finish();
        }
        if let Some(r) = cache_rec {
            r.finish(&shared.cache, cache_max(rt));
        }
        if let Some(t) = oa_tap {
            t.finish(true);
        }
        if up_keepalive && c.ubuf.is_empty() {
            worker.give_back(target_addr, sni, upstream);
        }
        return Ok(if keepalive {
            Next::KeepAlive
        } else {
            Next::Close
        });
    }
    // A body already read in full goes out in the same write as the head.
    let rframing = match rframing {
        Framing::Length(n) if n <= COALESCE && n as usize <= c.ubuf.len() => {
            if let Some(g) = &mut llm_guard {
                g.feed(&c.ubuf[..n as usize]);
            }
            if let Some(r) = &mut idem {
                r.feed(&c.ubuf[..n as usize]);
            }
            if let Some(r) = &mut cache_rec {
                r.feed(&c.ubuf[..n as usize]);
            }
            if let Some(t) = &mut oa_tap {
                t.feed(&c.ubuf[..n as usize]);
            }
            c.out.extend_from_slice(&c.ubuf[..n as usize]);
            c.ubuf.advance(n as usize);
            Framing::None
        }
        f => f,
    };
    client.write_all(&c.out).await?;
    let tap = f_llm || idem.is_some() || cache_rec.is_some() || oa_tap.is_some();
    let mut feed = |d: &[u8]| {
        if let Some(g) = &mut llm_guard {
            g.feed(d);
        }
        if let Some(r) = &mut idem {
            r.feed(d);
        }
        if let Some(r) = &mut cache_rec {
            r.feed(d);
        }
        if let Some(t) = &mut oa_tap {
            t.feed(d);
        }
    };
    copy_body(
        rframing,
        &mut upstream,
        &mut c.ubuf,
        client,
        up_times(up).1,
        rechunk,
        false,
        if tap { Some(&mut feed) } else { None },
    )
    .await?;
    if let Some(r) = idem {
        r.finish();
    }
    if let Some(r) = cache_rec {
        r.finish(&shared.cache, cache_max(rt));
    }
    if let Some(t) = oa_tap {
        t.finish(true);
    }

    // Return the upstream connection only when it is clean.
    if up_keepalive && c.ubuf.is_empty() {
        worker.give_back(target_addr, sni, upstream);
    }
    Ok(if keepalive {
        Next::KeepAlive
    } else {
        Next::Close
    })
}

// ---------------------------------------------------------------------------
// HTTP/2 from clients
//
// Each HTTP/2 stream is written out as an HTTP/1.1 request head and goes
// through `prepare`, the same checks as HTTP/1 (routing, API keys, rate
// limits, the smuggling checks), then to the upstream over HTTP/1.1 from
// the same connection pool.

/// Streams one client may have open at once.
const H2_STREAMS: u32 = 128;
/// Flow-control windows for request bodies.
const H2_STREAM_WINDOW: u32 = 256 * 1024;
const H2_CONN_WINDOW: u32 = 1024 * 1024;

type H2Stream = (
    http::Request<h2::RecvStream>,
    h2::server::SendResponse<Bytes>,
);

enum H2Event {
    Stream(Option<Result<Box<H2Stream>, h2::Error>>),
    Tick,
}

/// Serves one HTTP/2 connection until the client closes it, it sits idle,
/// or the gateway shuts down.
async fn serve_h2<C: AsyncRead + AsyncWrite + Unpin + 'static>(
    io: C,
    peer: SocketAddr,
    https: bool,
    client_cert: Option<[u8; 32]>,
    shared: Arc<Shared>,
    worker: Rc<Worker>,
) -> Result<(), h2::Error> {
    let handshake = h2::server::Builder::new()
        .max_concurrent_streams(H2_STREAMS)
        .initial_window_size(H2_STREAM_WINDOW)
        .initial_connection_window_size(H2_CONN_WINDOW)
        .max_header_list_size(MAX_HEAD as u32)
        .handshake::<_, Bytes>(io);
    let Ok(conn) = timeout(TLS_HANDSHAKE, handshake).await else {
        return Ok(());
    };
    let mut conn = conn?;
    let client_ip: Rc<str> = peer.ip().to_string().into();
    let active = Rc::new(std::cell::Cell::new(0usize));
    let mut idle_since = Instant::now();
    let mut stopping = false;
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    loop {
        let event = tokio::select! {
            next = conn.accept() => H2Event::Stream(next.map(|r| r.map(Box::new))),
            _ = tick.tick() => H2Event::Tick,
        };
        match event {
            H2Event::Stream(None) => return Ok(()),
            H2Event::Stream(Some(Err(e))) => return Err(e),
            H2Event::Stream(Some(Ok(stream))) => {
                let (req, respond) = *stream;
                active.set(active.get() + 1);
                let (shared, worker, ip, active) = (
                    Arc::clone(&shared),
                    Rc::clone(&worker),
                    Rc::clone(&client_ip),
                    Rc::clone(&active),
                );
                tokio::task::spawn_local(async move {
                    IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
                    let mut log = ReqLog::new();
                    log.proto = "2";
                    let rt = shared.current();
                    // Boxed: the request's state machine is large, and
                    // held in the task itself it was copied whole as the
                    // task was spawned and as it finished (7% of the CPU
                    // time of gRPC calls, perf).
                    let result = Box::pin(handle_h2(
                        req,
                        respond,
                        &ip,
                        https,
                        client_cert,
                        &mut log,
                        &rt,
                        &shared,
                        &worker,
                    ))
                    .await;
                    if let Err(e) = &result {
                        if log.status == 0 {
                            log.outcome = "client_closed";
                        }
                        log.error = Some(e.to_string());
                    }
                    log.record(&shared, &rt, &ip);
                    IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
                    active.set(active.get() - 1);
                });
            }
            H2Event::Tick => {
                if !stopping && STOPPING.load(Ordering::Relaxed) {
                    // Tell the client to open no new streams; the connection
                    // ends once the open ones finish.
                    conn.graceful_shutdown();
                    stopping = true;
                }
                if active.get() > 0 {
                    idle_since = Instant::now();
                } else if idle_since.elapsed() >= CLIENT_IDLE {
                    return Ok(());
                }
            }
        }
    }
}

/// A source of request body pieces from an HTTP/2 or HTTP/3 stream.
trait BodySource {
    /// The next piece, or `None` at the end of the body.
    fn poll_piece(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<Option<Bytes>>>;
}

impl BodySource for h2::RecvStream {
    fn poll_piece(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<Option<Bytes>>> {
        match std::task::ready!(self.poll_data(cx)) {
            Some(Ok(data)) => {
                let _ = self.flow_control().release_capacity(data.len());
                Poll::Ready(Ok(Some(data)))
            }
            Some(Err(e)) => Poll::Ready(Err(io::Error::other(e))),
            None => Poll::Ready(Ok(None)),
        }
    }
}

/// A request body from an HTTP/2 or HTTP/3 stream, read as HTTP/1.1 body
/// bytes: as is, or chunked when the client sent no `content-length`.
struct MuxBody<S> {
    src: S,
    chunked: bool,
    pending: Bytes,
    finished: bool,
}

impl<S: BodySource + Unpin> AsyncRead for MuxBody<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        loop {
            if !this.pending.is_empty() {
                let n = out.remaining().min(this.pending.len());
                out.put_slice(&this.pending.split_to(n));
                return Poll::Ready(Ok(()));
            }
            if this.finished {
                return Poll::Ready(Ok(()));
            }
            match std::task::ready!(this.src.poll_piece(cx))? {
                Some(data) if data.is_empty() => {}
                Some(data) => {
                    this.pending = if this.chunked {
                        let mut b = Vec::with_capacity(data.len() + 16);
                        let _ = write!(b, "{:x}\r\n", data.len());
                        b.extend_from_slice(&data);
                        b.extend_from_slice(b"\r\n");
                        Bytes::from(b)
                    } else {
                        data
                    };
                }
                None => {
                    this.finished = true;
                    if this.chunked {
                        this.pending = Bytes::from_static(b"0\r\n\r\n");
                    }
                }
            }
        }
    }
}

fn error_body(error: &str, message: &str, request_id: &str) -> String {
    serde_json::json!({
        "error": error,
        "message": message,
        "request_id": request_id,
    })
    .to_string()
}

/// The response side of an HTTP/2 or HTTP/3 stream.
trait Responder {
    /// Sends the response head; with `end`, there is no body.
    async fn head(&mut self, resp: http::Response<()>, end: bool) -> io::Result<()>;
    /// Sends a piece of the body, as fast as the client takes it.
    async fn data(&mut self, data: Bytes) -> io::Result<()>;
    /// Ends the body.
    async fn finish(&mut self) -> io::Result<()>;
    /// Ends the body with trailer fields.
    async fn trailers(&mut self, fields: http::HeaderMap) -> io::Result<()>;
    /// Cuts the stream off after a failure partway through the body.
    fn abort(&mut self);
}

struct H2Responder {
    respond: h2::server::SendResponse<Bytes>,
    send: Option<h2::SendStream<Bytes>>,
}

impl Responder for H2Responder {
    async fn head(&mut self, resp: http::Response<()>, end: bool) -> io::Result<()> {
        let send = self
            .respond
            .send_response(resp, end)
            .map_err(io::Error::other)?;
        self.send = Some(send);
        Ok(())
    }

    async fn data(&mut self, mut data: Bytes) -> io::Result<()> {
        let send = self
            .send
            .as_mut()
            .ok_or_else(|| io::Error::other("no head"))?;
        while !data.is_empty() {
            send.reserve_capacity(data.len());
            let cap = timeout(
                CLIENT_IDLE,
                std::future::poll_fn(|cx| send.poll_capacity(cx)),
            )
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "client stopped reading"))?;
            match cap {
                Some(Ok(0)) => continue,
                Some(Ok(n)) => {
                    let part = data.split_to(n.min(data.len()));
                    send.send_data(part, false).map_err(io::Error::other)?;
                }
                Some(Err(e)) => return Err(io::Error::other(e)),
                None => return Err(io::Error::new(io::ErrorKind::BrokenPipe, "stream closed")),
            }
        }
        Ok(())
    }

    async fn finish(&mut self) -> io::Result<()> {
        let send = self
            .send
            .as_mut()
            .ok_or_else(|| io::Error::other("no head"))?;
        send.send_data(Bytes::new(), true).map_err(io::Error::other)
    }

    async fn trailers(&mut self, fields: http::HeaderMap) -> io::Result<()> {
        let send = self
            .send
            .as_mut()
            .ok_or_else(|| io::Error::other("no head"))?;
        send.send_trailers(fields).map_err(io::Error::other)
    }

    fn abort(&mut self) {
        match &mut self.send {
            Some(s) => s.send_reset(h2::Reason::INTERNAL_ERROR),
            None => self.respond.send_reset(h2::Reason::INTERNAL_ERROR),
        }
    }
}

/// Sends a response the gateway makes itself.
async fn answer_mux<R: Responder>(out: &mut R, log: &mut ReqLog, a: &Answer) -> io::Result<()> {
    let refusal = match a {
        Answer::Error {
            status,
            error,
            message,
            extra,
            ..
        } => Some((*status, *error, *message, extra)),
        Answer::Refused {
            status,
            error,
            message,
            extra,
            ..
        } => Some((*status, *error, message.as_str(), extra)),
        _ => None,
    };
    if log.grpc
        && let Some((status, error, message, extra)) = refusal
    {
        // A gRPC client reads `grpc-status`, so the refusal goes out as
        // gRPC's "Trailers-Only" answer: HTTP 200, the status in the head,
        // no body. The log keeps the HTTP status it stands for.
        log.status = status;
        log.outcome = error;
        log.grpc_status = Some(crate::grpc::status_for_http(status));
        let mut resp = http::Response::builder().status(200);
        for (k, v) in crate::grpc::trailers_only(status, message, log.web) {
            resp = resp.header(k, v);
        }
        resp = resp.header("x-request-id", log.request_id.as_str());
        for (k, v) in extra {
            resp = resp.header(*k, v.as_str());
        }
        for (k, v) in &log.cors {
            resp = resp.header(k.as_str(), v.as_str());
        }
        let resp = resp.body(()).map_err(io::Error::other)?;
        return out.head(resp, true).await;
    }
    if let Answer::Plugin {
        outcome,
        status,
        headers,
        body,
        ..
    } = a
    {
        log.status = *status;
        log.outcome = outcome;
        let mut resp = http::Response::builder().status(*status);
        for (k, v) in headers.iter().chain(&log.cors) {
            if k != "x-request-id" {
                resp = resp.header(k.as_str(), v.as_str());
            }
        }
        let resp = resp
            .header("content-length", body.len())
            .header("x-request-id", log.request_id.as_str())
            .body(())
            .map_err(io::Error::other)?;
        out.head(resp, body.is_empty()).await?;
        if !body.is_empty() {
            out.data(Bytes::copy_from_slice(body)).await?;
            out.finish().await?;
        }
        return Ok(());
    }
    let mut ctype = "application/json";
    let (status, body, extra): (u16, Bytes, &[(&'static str, String)]) = match a {
        Answer::Health { .. } => {
            log.status = 200;
            log.outcome = "health";
            (200, Bytes::from_static(HEALTH_BODY), &[])
        }
        Answer::Challenge { body, .. } => {
            log.status = 200;
            log.outcome = "acme_challenge";
            ctype = "text/plain";
            (200, Bytes::from(body.clone()), &[])
        }
        Answer::Error {
            status,
            error,
            message,
            extra,
            ..
        } => {
            log.status = *status;
            log.outcome = error;
            let body = error_body(error, message, &log.request_id);
            (*status, Bytes::from(body), extra)
        }
        Answer::Refused {
            status,
            error,
            message,
            extra,
            ..
        } => {
            log.status = *status;
            log.outcome = error;
            let body = error_body(error, message, &log.request_id);
            (*status, Bytes::from(body), extra)
        }
        Answer::Plugin { .. } => unreachable!("answered above"),
    };
    let mut resp = http::Response::builder()
        .status(status)
        .header("content-type", ctype)
        .header("content-length", body.len())
        .header("x-request-id", log.request_id.as_str());
    for (k, v) in extra {
        resp = resp.header(*k, v.as_str());
    }
    for (k, v) in &log.cors {
        resp = resp.header(k.as_str(), v.as_str());
    }
    let resp = resp.body(()).map_err(io::Error::other)?;
    out.head(resp, false).await?;
    out.data(body).await?;
    out.finish().await
}

/// Forwards one response body from the upstream to an HTTP/2 or HTTP/3
/// stream.
async fn mux_body<R: Responder>(
    framing: Framing,
    upstream: &mut Up,
    ubuf: &mut BytesMut,
    out: &mut R,
    mut tap: Tap<'_>,
    read_in: Duration,
    grpc_status: &mut Option<u32>,
) -> io::Result<()> {
    let mut feed = |d: &[u8]| {
        if let Some(t) = tap.as_mut() {
            t(d);
        }
    };
    match framing {
        Framing::None => return Ok(()),
        Framing::Length(mut left) => loop {
            if !ubuf.is_empty() {
                let take = left.min(ubuf.len() as u64) as usize;
                feed(&ubuf[..take]);
                out.data(ubuf.split_to(take).freeze()).await?;
                left -= take as u64;
            }
            if left == 0 {
                break;
            }
            read_more(upstream, ubuf, read_in).await?;
        },
        Framing::Chunked => {
            let mut c = Chunked::default();
            let mut data = BytesMut::new();
            let mut trailer = Vec::new();
            loop {
                if !ubuf.is_empty() {
                    let n = c
                        .decode(ubuf, &mut |d| data.extend_from_slice(d))
                        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                    if c.trailer_at != usize::MAX {
                        trailer.extend_from_slice(&ubuf[c.trailer_at.min(n)..n]);
                        if trailer.len() > MAX_HEAD {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "trailers too large",
                            ));
                        }
                    }
                    ubuf.advance(n);
                    if !data.is_empty() {
                        feed(&data);
                        out.data(data.split().freeze()).await?;
                    }
                }
                if c.done() {
                    break;
                }
                read_more(upstream, ubuf, read_in).await?;
            }
            // Trailers, gRPC's status among them, go on as HTTP/2 or
            // HTTP/3 trailers.
            let fields = trailer_fields(&trailer);
            if !fields.is_empty() {
                if let Some(v) = fields.get("grpc-status") {
                    *grpc_status = crate::grpc::parse_status(v.as_bytes());
                }
                return out.trailers(fields).await;
            }
        }
        Framing::UntilClose => loop {
            if !ubuf.is_empty() {
                feed(ubuf);
                out.data(ubuf.split().freeze()).await?;
            }
            ubuf.reserve(16 * 1024);
            let n = timeout(read_in, upstream.read_buf(ubuf))
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "read timed out"))??;
            if n == 0 {
                break;
            }
        },
    }
    out.finish().await
}

/// The fields of a chunked body's trailer section, without the ones that
/// describe the message or the connection, which a trailer must not set.
fn trailer_fields(section: &[u8]) -> http::HeaderMap {
    let mut fields = http::HeaderMap::new();
    for line in section.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            continue;
        };
        let (name, value) = (&line[..colon], line[colon + 1..].trim_ascii());
        if mux_drops(name)
            || ["content-length", "content-type", "content-encoding", "host"]
                .iter()
                .any(|n| eq_ic(name, n))
        {
            continue;
        }
        if let (Ok(n), Ok(v)) = (
            http::HeaderName::from_bytes(name),
            http::HeaderValue::from_bytes(value),
        ) {
            fields.append(n, v);
        }
    }
    fields
}

/// Response headers that HTTP/2 and HTTP/3 do not carry.
fn mux_drops(name: &[u8]) -> bool {
    hop_by_hop(name) || eq_ic(name, "transfer-encoding") || eq_ic(name, "x-request-id")
}

/// Stops a spawned task when dropped.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The `alt-svc` header that tells clients HTTP/3 is on, when it is.
static ALT_SVC: OnceLock<String> = OnceLock::new();

#[allow(clippy::too_many_arguments)]
async fn handle_h2(
    req: http::Request<h2::RecvStream>,
    respond: h2::server::SendResponse<Bytes>,
    client_ip: &str,
    https: bool,
    client_cert: Option<[u8; 32]>,
    log: &mut ReqLog,
    rt: &Runtime,
    shared: &Shared,
    worker: &Worker,
) -> io::Result<()> {
    let (parts, body) = req.into_parts();
    let has_body = !body.is_end_stream();
    let out = H2Responder {
        respond,
        send: None,
    };
    handle_mux(
        parts,
        body,
        has_body,
        out,
        client_ip,
        https,
        client_cert,
        log,
        rt,
        shared,
        worker,
    )
    .await
}

/// One HTTP/2 or HTTP/3 request. It is written out as an HTTP/1.1 request
/// head and goes through `prepare`, the same checks as HTTP/1, then to the
/// upstream over HTTP/1.1 from the same pool.
#[allow(clippy::too_many_arguments)]
async fn handle_mux<S: BodySource + Unpin + 'static, R: Responder>(
    parts: http::request::Parts,
    body: S,
    has_body: bool,
    mut respond: R,
    client_ip: &str,
    https: bool,
    client_cert: Option<[u8; 32]>,
    log: &mut ReqLog,
    rt: &Runtime,
    shared: &Shared,
    worker: &Worker,
) -> io::Result<()> {
    let mut c = Conn {
        buf: BytesMut::with_capacity(4 * 1024),
        ubuf: BytesMut::with_capacity(8 * 1024),
        out: Vec::with_capacity(1024),
        hdrs: Vec::with_capacity(32),
        client_ip: client_ip.to_string(),
        https,
        client_cert,
    };
    log.grpc = parts
        .headers
        .get(http::header::CONTENT_TYPE)
        .is_some_and(|v| crate::grpc::is_grpc(v.as_bytes()));

    // The request as HTTP/1.1. `:authority` becomes `host`, and split
    // cookies are joined again (RFC 9113, section 8.2.3).
    let authority = parts.uri.authority().map(|a| a.as_str());
    let target = parts.uri.path_and_query().map(|p| p.as_str()).unwrap_or("");
    let mut head = Vec::with_capacity(512);
    head.extend_from_slice(parts.method.as_str().as_bytes());
    head.push(b' ');
    head.extend_from_slice(target.as_bytes());
    head.extend_from_slice(b" HTTP/1.1\r\n");
    if let Some(a) = authority {
        head.extend_from_slice(b"host: ");
        head.extend_from_slice(a.as_bytes());
        head.extend_from_slice(b"\r\n");
    }
    let mut cookie: Vec<u8> = Vec::new();
    let mut has_length = false;
    for (name, value) in &parts.headers {
        if name == http::header::HOST && authority.is_some() {
            continue;
        }
        if name == http::header::COOKIE {
            if !cookie.is_empty() {
                cookie.extend_from_slice(b"; ");
            }
            cookie.extend_from_slice(value.as_bytes());
            continue;
        }
        if name == http::header::CONTENT_LENGTH {
            has_length = true;
        }
        head.extend_from_slice(name.as_str().as_bytes());
        head.extend_from_slice(b": ");
        head.extend_from_slice(value.as_bytes());
        head.extend_from_slice(b"\r\n");
    }
    if !cookie.is_empty() {
        head.extend_from_slice(b"cookie: ");
        head.extend_from_slice(&cookie);
        head.extend_from_slice(b"\r\n");
    }
    let chunked = has_body && !has_length;
    if chunked {
        head.extend_from_slice(b"transfer-encoding: chunked\r\n");
    }
    head.extend_from_slice(b"\r\n");
    c.buf.extend_from_slice(&head);

    let bad_request = |message: &'static str| Answer::Error {
        status: 400,
        error: "bad_request",
        message,
        extra: Vec::new(),
        reuse: false,
    };
    let parsed = if parts.method == http::Method::CONNECT {
        Err("CONNECT is not supported")
    } else if c.buf.len() > MAX_HEAD {
        Err("request head too large")
    } else {
        match parse_request(&c.buf, &mut c.hdrs) {
            Ok(Parsed::Done(h)) => Ok(h),
            Ok(Parsed::Partial) | Err(_) => Err("the request could not be read"),
        }
    };
    let req_head = match parsed {
        Ok(h) => h,
        Err(message) => {
            log.method.push_str(parts.method.as_str());
            log.path.push_str(parts.uri.path());
            new_request_id(&mut log.request_id);
            return answer_mux(&mut respond, log, &bad_request(message)).await;
        }
    };
    let mut f = match prepare(&mut c, &req_head, log, rt, shared).await {
        Plan::Forward(f) => f,
        Plan::Answer(a) => return answer_mux(&mut respond, log, &a).await,
    };
    let headers = if f.llm {
        owned_headers(&c.buf, &req_head.hdrs)
    } else {
        Vec::new()
    };
    c.buf.clear();

    let mut src = MuxBody {
        src: body,
        chunked,
        pending: Bytes::new(),
        finished: false,
    };
    let mut llm_guard = None;
    let mut idem = None;
    let mut _sign_permit = None;
    if f.llm {
        let path = log.path.clone();
        match llm_gate(
            &mut c,
            &mut f,
            &headers,
            parts.method.as_str(),
            &path,
            &mut src,
            log,
            rt,
        )
        .await
        {
            Ok(g) => llm_guard = Some(g),
            Err(a) => return answer_mux(&mut respond, log, &a).await,
        }
    } else if f.whole_body {
        match body_gate(
            &mut c,
            &mut f,
            parts.method.as_str(),
            &mut src,
            log,
            rt,
            shared,
        )
        .await
        {
            Ok((p, r)) => {
                _sign_permit = Some(p);
                idem = r;
            }
            Err(a) => return answer_mux(&mut respond, log, &a).await,
        }
    }
    if let Some(j) = f.grpc_json.take() {
        let a = grpc_json_answer(&j, &f, &c.out, log, rt).await;
        return answer_mux(&mut respond, log, &a).await;
    }
    if f.framing == Framing::None
        && let Some(i) = log.route
    {
        mirror(rt, i, &c.out);
    }
    // The body still being sent to an HTTP/2 upstream; stopped when the
    // answer is through.
    let mut _pump = None;
    let sent = if !f.up.is_some_and(|u| u.http2) {
        exchange(
            worker,
            rt,
            f.up,
            f.idempotent,
            f.target,
            f.sni,
            &c.out,
            f.framing,
            &mut src,
            &mut c.buf,
            &mut c.ubuf,
        )
        .await
    } else if f.framing == Framing::None {
        h2up::exchange_h2(
            worker,
            rt,
            f.up,
            f.target,
            f.sni,
            &c.out,
            f.framing,
            &mut src,
            &mut c.buf,
            &mut c.ubuf,
            f.web.as_deref(),
        )
        .await
    } else {
        // Both ways at once: the body goes up while the answer comes
        // down, as gRPC's bidirectional streams need.
        match h2up::open(
            worker,
            rt,
            f.up,
            f.target,
            f.sni,
            &c.out,
            f.framing,
            f.web.as_deref(),
        )
        .await
        {
            Ok((mut send, mut conn, target, in_flight)) => {
                let framing = f.framing;
                let mut buf = std::mem::take(&mut c.buf);
                let mut body = src;
                _pump = Some(AbortOnDrop(tokio::task::spawn_local(async move {
                    let sent = copy_body(
                        framing,
                        &mut body,
                        &mut buf,
                        &mut send,
                        CLIENT_IDLE,
                        false,
                        true,
                        None,
                    )
                    .await;
                    if sent.is_err() {
                        send.reset();
                    }
                })));
                c.ubuf.clear();
                h2up::read_head(rt, f.up, target, &mut conn, &mut c.ubuf, up_times(f.up).1)
                    .await
                    .map(|r| (conn, r, target, in_flight))
            }
            Err(e) => Err(e),
        }
    };
    let (mut upstream, resp, target, _in_flight) = match sent {
        Ok(x) => {
            log.target = Some(x.2);
            x
        }
        Err(e) => {
            log.error = Some(e.to_string());
            idem_failed(idem, &e);
            let a = stale_answer(shared, &mut f.cache, f.shape, f.accept_encoding.as_deref())
                .unwrap_or_else(|| Answer::upstream_failure(&e));
            return answer_mux(&mut respond, log, &a).await;
        }
    };

    let ub: &[u8] = &c.ubuf;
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
    let no_body = f.is_head || resp.status == 204 || resp.status == 304 || resp.status < 200;
    let rframing = if resp.status < 200 {
        // A protocol switch nobody asked for.
        log.error = Some(format!("unexpected status {}", resp.status));
        return answer_mux(&mut respond, log, &Answer::bad_upstream()).await;
    } else if no_body {
        Framing::None
    } else {
        match body_framing(ub, &resp.hdrs) {
            Ok(Framing::None) if !has_header(ub, &resp.hdrs, "content-length") => {
                Framing::UntilClose
            }
            Ok(f) => f,
            Err(e) => {
                log.error = Some(e.to_string());
                return answer_mux(&mut respond, log, &Answer::bad_upstream()).await;
            }
        }
    };
    if rframing == Framing::UntilClose {
        up_keepalive = false;
    }
    if resp.status >= 500
        && let Some(a) = stale_answer(shared, &mut f.cache, f.shape, f.accept_encoding.as_deref())
    {
        log.error = Some(format!("upstream answered {}", resp.status));
        return answer_mux(&mut respond, log, &a).await;
    }
    // The route's JSON transform, before the OpenAPI check of the answer,
    // the cache and compression, which all see what the client gets.
    let (mut resp, mut rframing) = (resp, rframing);
    if let Some(x) = f.xform.as_deref() {
        match transform_answer(
            x,
            &mut upstream,
            &mut c.ubuf,
            &resp,
            rframing,
            up_times(f.up).1,
        )
        .await
        {
            Ok(Some((head, framing))) => (resp, rframing) = (head, framing),
            Ok(None) => {}
            Err(e) => {
                log.error = Some(e.to_string());
                return answer_mux(&mut respond, log, &Answer::bad_upstream()).await;
            }
        }
    }
    let ub: &[u8] = &c.ubuf;
    let mut oa_tap = match openapi_answer(
        f.openapi_resp.take(),
        resp.status,
        ub,
        &resp.hdrs,
        rframing,
        log,
    ) {
        Ok(t) => t,
        Err(()) => return answer_mux(&mut respond, log, &openapi_refused()).await,
    };
    log.status = resp.status;
    if let Some(h) = resp
        .hdrs
        .iter()
        .find(|h| eq_ic(slice(ub, h.name), "grpc-status"))
    {
        log.grpc_status = crate::grpc::parse_status(slice(ub, h.value));
    }
    if let Some(g) = &mut llm_guard {
        g.observe(resp.status, ub, &resp.hdrs);
    }
    if let Some(r) = &mut idem {
        r.head(resp.status, owned_headers(ub, &resp.hdrs).into_iter());
    }
    let mut plugin = None;
    if f.plugins {
        match plugin_response(rt, log, resp.status, ub, &resp.hdrs).await {
            Some(a) => plugin = Some(a),
            None => return answer_mux(&mut respond, log, &plugin_failed()).await,
        }
    }
    let compress;
    (plugin, compress) = shape_response(
        f.shape,
        f.origin.as_deref(),
        f.accept_encoding
            .as_deref()
            .filter(|_| rframing != Framing::None),
        resp.status,
        ub,
        &resp.hdrs,
        plugin,
    );
    let mut cache_rec = cache_record(f.cache.take(), resp.status, ub, &resp.hdrs, &mut plugin);

    let mut out = http::Response::builder().status(resp.status);
    if let Some(headers) = out.headers_mut() {
        for h in &resp.hdrs {
            let name = slice(ub, h.name);
            if mux_drops(name)
                || plugin.as_ref().is_some_and(|a| {
                    a.remove_headers.iter().any(|n| eq_ic(name, n))
                        || a.set_headers.iter().any(|(n, _)| eq_ic(name, n))
                })
            {
                continue;
            }
            if let (Ok(n), Ok(v)) = (
                http::HeaderName::from_bytes(name),
                http::HeaderValue::from_bytes(slice(ub, h.value)),
            ) {
                headers.append(n, v);
            }
        }
        if let Some(a) = &plugin {
            for (n, v) in &a.set_headers {
                if !gateway_sets_response(n)
                    && let (Ok(n), Ok(v)) = (
                        http::HeaderName::from_bytes(n.as_bytes()),
                        http::HeaderValue::from_str(v),
                    )
                {
                    headers.append(n, v);
                }
            }
        }
        if let Ok(v) = http::HeaderValue::from_str(&log.request_id) {
            headers.insert("x-request-id", v);
        }
        if let Some(alt) = ALT_SVC.get()
            && let Ok(v) = http::HeaderValue::from_str(alt)
        {
            headers.insert("alt-svc", v);
        }
        if let Some(d) = &f.rate {
            headers.insert("ratelimit-limit", d.limit.into());
            headers.insert("ratelimit-remaining", d.remaining.into());
            headers.insert("ratelimit-reset", d.reset_secs().into());
        }
    }
    let out = out.body(()).map_err(io::Error::other)?;
    let end = matches!(rframing, Framing::None | Framing::Length(0));
    respond.head(out, end).await?;
    c.ubuf.advance(resp.len);
    let tap = llm_guard.is_some() || idem.is_some() || cache_rec.is_some() || oa_tap.is_some();
    let mut feed = |d: &[u8]| {
        if let Some(g) = &mut llm_guard {
            g.feed(d);
        }
        if let Some(r) = &mut idem {
            r.feed(d);
        }
        if let Some(r) = &mut cache_rec {
            r.feed(d);
        }
        if let Some(t) = &mut oa_tap {
            t.feed(d);
        }
    };
    if let Some(enc) = compress.filter(|_| !end) {
        if let Err(e) = compressed_mux(
            enc,
            rframing,
            &mut upstream,
            &mut c.ubuf,
            &mut respond,
            if tap { Some(&mut feed) } else { None },
            up_times(f.up).1,
        )
        .await
        {
            respond.abort();
            return Err(e);
        }
    } else if !end
        && let Err(e) = mux_body(
            rframing,
            &mut upstream,
            &mut c.ubuf,
            &mut respond,
            if tap { Some(&mut feed) } else { None },
            up_times(f.up).1,
            &mut log.grpc_status,
        )
        .await
    {
        respond.abort();
        return Err(e);
    }
    if let Some(r) = idem {
        r.finish();
    }
    if let Some(r) = cache_rec {
        r.finish(&shared.cache, cache_max(rt));
    }
    if let Some(t) = oa_tap {
        t.finish(true);
    }
    if up_keepalive && c.ubuf.is_empty() {
        worker.give_back(target, f.sni, upstream);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// HTTP/3 from clients, over QUIC
//
// Each request goes through `handle_mux`, as HTTP/2 does.

type H3Stream<S> = h3::server::RequestStream<S, Bytes>;

/// Accepts QUIC connections on one worker's endpoint until shutdown.
async fn serve_quic(endpoint: quinn::Endpoint, shared: Arc<Shared>, worker: Rc<Worker>) {
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    while !STOPPING.load(Ordering::Relaxed) {
        let incoming = tokio::select! {
            i = endpoint.accept() => i,
            _ = tick.tick() => continue,
        };
        let Some(incoming) = incoming else { break };
        let (shared, worker) = (Arc::clone(&shared), Rc::clone(&worker));
        tokio::task::spawn_local(async move {
            let peer = incoming.remote_address();
            let Ok(Ok(conn)) = timeout(TLS_HANDSHAKE, incoming).await else {
                return;
            };
            if let Err(e) = serve_h3(conn, peer, shared, worker).await {
                log::debug!("HTTP/3 connection from {peer} ended: {e}");
            }
        });
    }
    // Refuse new connections; the open ones finish.
    endpoint.set_server_config(None);
    endpoint.wait_idle().await;
}

enum H3Event<C: h3::quic::Connection<Bytes>> {
    Request(Result<Option<h3::server::RequestResolver<C, Bytes>>, h3::error::ConnectionError>),
    Tick,
}

/// Serves one HTTP/3 connection.
async fn serve_h3(
    conn: quinn::Connection,
    peer: SocketAddr,
    shared: Arc<Shared>,
    worker: Rc<Worker>,
) -> Result<(), h3::error::ConnectionError> {
    let mut h3conn = h3::server::builder()
        .max_field_section_size(MAX_HEAD as u64)
        .build::<_, Bytes>(h3_quinn::Connection::new(conn.clone()))
        .await?;
    let client_ip: Rc<str> = peer.ip().to_string().into();
    let client_cert: Option<[u8; 32]> = conn
        .peer_identity()
        .and_then(|id| {
            id.downcast::<Vec<rustls::pki_types::CertificateDer<'static>>>()
                .ok()
        })
        .and_then(|certs| certs.first().map(|c| crate::auth::cert_print(c)));
    let mut stopping = false;
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    loop {
        let event = tokio::select! {
            r = h3conn.accept() => H3Event::Request(r),
            _ = tick.tick() => H3Event::Tick,
        };
        match event {
            H3Event::Request(Ok(Some(resolver))) => {
                let (shared, worker, ip) = (
                    Arc::clone(&shared),
                    Rc::clone(&worker),
                    Rc::clone(&client_ip),
                );
                tokio::task::spawn_local(async move {
                    let Ok(Ok((req, stream))) =
                        timeout(CLIENT_IDLE, resolver.resolve_request()).await
                    else {
                        return;
                    };
                    IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
                    let mut log = ReqLog::new();
                    log.proto = "3";
                    let rt = shared.current();
                    let result = handle_h3(
                        req,
                        stream,
                        &ip,
                        client_cert,
                        &mut log,
                        &rt,
                        &shared,
                        &worker,
                    )
                    .await;
                    if let Err(e) = &result {
                        if log.status == 0 {
                            log.outcome = "client_closed";
                        }
                        log.error = Some(e.to_string());
                    }
                    log.record(&shared, &rt, &ip);
                    IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
                });
            }
            H3Event::Request(Ok(None)) => return Ok(()),
            H3Event::Request(Err(e)) => {
                return if e.is_h3_no_error() { Ok(()) } else { Err(e) };
            }
            H3Event::Tick => {
                if !stopping && STOPPING.load(Ordering::Relaxed) {
                    // GOAWAY: no new requests; the open ones finish.
                    stopping = true;
                    h3conn.shutdown(0).await?;
                }
            }
        }
    }
}

/// An HTTP/3 request body. `first` holds a piece read early, to learn
/// whether a request without `content-length` has a body at all.
struct H3Body {
    recv: H3Stream<h3_quinn::RecvStream>,
    first: Option<Bytes>,
}

impl BodySource for H3Body {
    fn poll_piece(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<Option<Bytes>>> {
        if let Some(b) = self.first.take() {
            return Poll::Ready(Ok(Some(b)));
        }
        match std::task::ready!(self.recv.poll_recv_data(cx)) {
            Ok(Some(mut data)) => Poll::Ready(Ok(Some(data.copy_to_bytes(data.remaining())))),
            Ok(None) => Poll::Ready(Ok(None)),
            Err(e) => Poll::Ready(Err(io::Error::other(e))),
        }
    }
}

struct H3Responder {
    send: H3Stream<h3_quinn::SendStream<Bytes>>,
}

impl Responder for H3Responder {
    async fn head(&mut self, resp: http::Response<()>, end: bool) -> io::Result<()> {
        self.send
            .send_response(resp)
            .await
            .map_err(io::Error::other)?;
        if end {
            self.finish().await?;
        }
        Ok(())
    }

    async fn data(&mut self, data: Bytes) -> io::Result<()> {
        timeout(CLIENT_IDLE, self.send.send_data(data))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "client stopped reading"))?
            .map_err(io::Error::other)
    }

    async fn finish(&mut self) -> io::Result<()> {
        self.send.finish().await.map_err(io::Error::other)
    }

    async fn trailers(&mut self, fields: http::HeaderMap) -> io::Result<()> {
        self.send
            .send_trailers(fields)
            .await
            .map_err(io::Error::other)?;
        self.finish().await
    }

    fn abort(&mut self) {
        self.send.stop_stream(h3::error::Code::H3_INTERNAL_ERROR);
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_h3(
    req: http::Request<()>,
    stream: H3Stream<h3_quinn::BidiStream<Bytes>>,
    client_ip: &str,
    client_cert: Option<[u8; 32]>,
    log: &mut ReqLog,
    rt: &Runtime,
    shared: &Shared,
    worker: &Worker,
) -> io::Result<()> {
    let (send, mut recv) = stream.split();
    let (parts, ()) = req.into_parts();
    // HTTP/3 has no end-of-stream flag on the request head, so without a
    // length, read once to learn whether a body follows.
    let (has_body, first) = if parts.headers.contains_key(http::header::CONTENT_LENGTH) {
        (true, None)
    } else {
        match timeout(CLIENT_IDLE, recv.recv_data()).await {
            Ok(Ok(Some(mut d))) => (true, Some(d.copy_to_bytes(d.remaining()))),
            Ok(Ok(None)) => (false, None),
            Ok(Err(e)) => return Err(io::Error::other(e)),
            Err(_) => return Err(io::Error::new(io::ErrorKind::TimedOut, "no request body")),
        }
    };
    let body = H3Body { recv, first };
    handle_mux(
        parts,
        body,
        has_body,
        H3Responder { send },
        client_ip,
        true,
        client_cert,
        log,
        rt,
        shared,
        worker,
    )
    .await
}

async fn connect(addr: SocketAddr, sni: Option<&str>, within: Duration) -> io::Result<Up> {
    let tcp = timeout(within, TcpStream::connect(addr))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "connect timed out"))??;
    let _ = tcp.set_nodelay(true);
    let Some(name) = sni else {
        return Ok(Up::Plain(tcp));
    };
    let server_name = rustls::pki_types::ServerName::try_from(name.to_string())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let connector = tokio_rustls::TlsConnector::from(tls_config()?);
    let tls = timeout(within, connector.connect(server_name, tcp))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "TLS handshake timed out"))??;
    Ok(Up::Tls(Box::new(tls)))
}

fn has_header(buf: &[u8], hdrs: &[Hdr], name: &str) -> bool {
    hdrs.iter().any(|h| eq_ic(slice(buf, h.name), name))
}

struct RespHead {
    len: usize,
    status: u16,
    reason: (usize, usize),
    minor: u8,
    hdrs: Vec<Hdr>,
}

/// Reads an answer's body whole into `ubuf`, after its head, without
/// taking any of it: `None` when it grows past `max` bytes, and the bytes
/// read so far stay in `ubuf` to be sent on as they are. Otherwise the
/// body (without chunk framing) and where it ends in `ubuf`.
async fn hold_body<R: AsyncRead + Unpin>(
    src: &mut R,
    ubuf: &mut BytesMut,
    at: usize,
    framing: Framing,
    max: usize,
    read_in: Duration,
) -> io::Result<Option<(Vec<u8>, usize)>> {
    match framing {
        Framing::None => Ok(Some((Vec::new(), at))),
        Framing::Length(n) => {
            let Some(end) = usize::try_from(n)
                .ok()
                .filter(|&n| n <= max)
                .map(|n| at + n)
            else {
                return Ok(None);
            };
            while ubuf.len() < end {
                read_more(src, ubuf, read_in).await?;
            }
            Ok(Some((ubuf[at..end].to_vec(), end)))
        }
        Framing::Chunked => {
            let mut c = Chunked::default();
            let mut body = Vec::new();
            let mut pos = at;
            loop {
                if pos < ubuf.len() {
                    let n = c
                        .decode(&ubuf[pos..], &mut |d| body.extend_from_slice(d))
                        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                    pos += n;
                }
                // Chunk framing is small next to the data, unless the
                // upstream sends the body a byte at a time.
                if body.len() > max || pos - at > max.saturating_mul(2).saturating_add(4096) {
                    return Ok(None);
                }
                if c.done() {
                    return Ok(Some((body, pos)));
                }
                read_more(src, ubuf, read_in).await?;
            }
        }
        Framing::UntilClose => loop {
            if ubuf.len() - at > max {
                return Ok(None);
            }
            ubuf.reserve(16 * 1024);
            let n = timeout(read_in, src.read_buf(ubuf))
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "read timed out"))??;
            if n == 0 {
                if ubuf.len() - at > max {
                    return Ok(None);
                }
                return Ok(Some((ubuf[at..].to_vec(), ubuf.len())));
            }
        },
    }
}

/// Puts the route's JSON transform on an answer: holds its body whole,
/// rewrites it and puts a new head before it in `ubuf`, with the new
/// length, no chunking and a weak ETag. `None`, with `ubuf` as it was
/// (past any body bytes read), when the answer goes as it is: not JSON,
/// compressed, too large or not valid JSON (each counted).
async fn transform_answer<R: AsyncRead + Unpin>(
    x: &Xform<'_>,
    src: &mut R,
    ubuf: &mut BytesMut,
    resp: &RespHead,
    framing: Framing,
    read_in: Duration,
) -> io::Result<Option<(RespHead, Framing)>> {
    if framing == Framing::None {
        return Ok(None);
    }
    let get = |n: &str| {
        resp.hdrs
            .iter()
            .find(|h| eq_ic(slice(ubuf, h.name), n))
            .and_then(|h| std::str::from_utf8(slice(ubuf, h.value)).ok())
    };
    if !x.t.response_wanted(
        resp.status,
        get("content-type"),
        get("content-encoding"),
        framing.length(),
    ) {
        return Ok(None);
    }
    let Some((body, end)) =
        hold_body(src, ubuf, resp.len, framing, x.t.response_max(), read_in).await?
    else {
        x.t.response_too_big();
        return Ok(None);
    };
    let Some(new) = x.t.response_body(&body, &x.env) else {
        return Ok(None);
    };
    let mut out = BytesMut::with_capacity(resp.len + new.len() + 32 + (ubuf.len() - end));
    out.extend_from_slice(format!("HTTP/1.{} {} ", resp.minor.min(1), resp.status).as_bytes());
    out.extend_from_slice(slice(ubuf, resp.reason));
    out.extend_from_slice(b"\r\n");
    for h in &resp.hdrs {
        let name = slice(ubuf, h.name);
        if eq_ic(name, "content-length") || eq_ic(name, "transfer-encoding") {
            continue;
        }
        let value = slice(ubuf, h.value);
        out.extend_from_slice(name);
        out.extend_from_slice(b": ");
        match std::str::from_utf8(value)
            .ok()
            .filter(|_| eq_ic(name, "etag"))
            .and_then(crate::transform::weak_etag)
        {
            Some(weak) => out.extend_from_slice(weak.as_bytes()),
            None => out.extend_from_slice(value),
        }
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("content-length: {}\r\n\r\n", new.len()).as_bytes());
    let head_len = out.len();
    out.extend_from_slice(&new);
    out.extend_from_slice(&ubuf[end..]);
    *ubuf = out;
    let mut raw = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut parsed = httparse::Response::new(&mut raw);
    match parsed.parse(ubuf) {
        Ok(httparse::Status::Complete(len)) if len == head_len => {}
        _ => return Err(io::Error::other("rewritten answer head does not parse")),
    }
    let head = resp_head(ubuf, &parsed, head_len);
    let framing = if new.is_empty() {
        Framing::None
    } else {
        Framing::Length(new.len() as u64)
    };
    Ok(Some((head, framing)))
}

/// A parsed response head, as ranges into `buf`.
fn resp_head(buf: &[u8], resp: &httparse::Response<'_, '_>, len: usize) -> RespHead {
    RespHead {
        len,
        status: resp.code.unwrap_or(502),
        reason: span(buf, resp.reason.unwrap_or("").as_bytes()),
        minor: resp.version.unwrap_or(1),
        hdrs: resp
            .headers
            .iter()
            .map(|h| Hdr {
                name: span(buf, h.name.as_bytes()),
                value: span(buf, h.value),
            })
            .collect(),
    }
}

/// Reads the next final response head, skipping `100 Continue` and other
/// informational responses.
async fn read_response_head<S: AsyncRead + Unpin>(
    conn: &mut S,
    ubuf: &mut BytesMut,
    read_in: Duration,
) -> io::Result<RespHead> {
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
                    return Ok(resp_head(ubuf, &resp, len));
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
        read_more(conn, ubuf, read_in).await?;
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
                Err("repeated content-length"),
            ),
            (
                b"POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 0\r\nContent-Length: 0000\r\n\r\n",
                Err("repeated content-length"),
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

/// Entry points for the fuzz targets in `fuzz/`. Not a stable API.
#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzzing {
    use super::*;

    /// Parses a request head and works out its body framing. Returns `None`
    /// when the head is incomplete or rejected, else whether the framing
    /// was accepted.
    pub fn request_head(data: &[u8]) -> Option<bool> {
        let mut hdrs = Vec::new();
        match parse_request(data, &mut hdrs) {
            Ok(Parsed::Done(h)) => Some(body_framing(data, &h.hdrs).is_ok()),
            _ => None,
        }
    }

    /// Decodes a chunked body: what was consumed (or the error), whether
    /// the body ended, and the data.
    pub fn chunked(data: &[u8]) -> (Result<usize, &'static str>, bool, Vec<u8>) {
        let mut c = Chunked::default();
        let mut out = Vec::new();
        let r = c.decode(data, &mut |d| out.extend_from_slice(d));
        (r, c.done(), out)
    }

    /// Decodes `data` in two calls, split at `at`, the way bodies arrive.
    pub fn chunked_split(data: &[u8], at: usize) -> (Result<usize, &'static str>, bool, Vec<u8>) {
        let at = at.min(data.len());
        let mut c = Chunked::default();
        let mut out = Vec::new();
        let first = match c.decode(&data[..at], &mut |d| out.extend_from_slice(d)) {
            Ok(n) => n,
            Err(e) => return (Err(e), false, out),
        };
        if c.done() {
            return (Ok(first), true, out);
        }
        let r = c
            .decode(&data[at..], &mut |d| out.extend_from_slice(d))
            .map(|n| first + n);
        (r, c.done(), out)
    }

    /// Runs one request through `prepare`. Returns the upstream request
    /// head when the request would be forwarded.
    pub fn prepare_request(data: &[u8], shared: &Shared, https: bool) -> Option<Vec<u8>> {
        let mut c = Conn {
            buf: BytesMut::from(data),
            ubuf: BytesMut::new(),
            out: Vec::new(),
            hdrs: Vec::new(),
            client_ip: "192.0.2.1".to_string(),
            https,
            client_cert: None,
        };
        let head = match parse_request(&c.buf, &mut c.hdrs) {
            Ok(Parsed::Done(h)) => h,
            _ => return None,
        };
        let mut log = ReqLog::new();
        let rt = shared.current();
        // Without plugins or `auth = "basic"` routes (whose password check
        // may wait for a hash slot and a blocking thread), `prepare` never
        // waits, so one poll finishes it. The fuzz configs have neither.
        let plan = {
            let fut = std::pin::pin!(prepare(&mut c, &head, &mut log, &rt, shared));
            let mut cx = Context::from_waker(std::task::Waker::noop());
            match fut.poll(&mut cx) {
                Poll::Ready(p) => p,
                Poll::Pending => {
                    panic!(
                        "prepare waited on plugins or a Basic password, which fuzzing doesn't load"
                    )
                }
            }
        };
        match plan {
            Plan::Forward(_) => Some(c.out),
            Plan::Answer(_) => None,
        }
    }
}
