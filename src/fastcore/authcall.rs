// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! The wire side of external authorization (see [`crate::extauth`]) and
//! token introspection (see [`crate::introspect`]): one HTTP/1.1 request
//! (a head, or a head and a small body) to the service and its whole
//! answer, over a kept-alive connection.
//!
//! It is built from the core's own upstream pieces (`connect`, the TLS
//! client settings, `read_response_head`, the framing checks and body
//! reader), so it reads answers as strictly as the proxy reads upstreams.
//! Both engines use it. Idle connections are kept per thread, as the core
//! keeps its upstream connections per worker: a connection belongs to the
//! runtime whose thread opened it, and a thread runs one runtime at a time.
//! The pool remembers which runtime filled it; when a thread is found
//! running another (a runtime dropped and a new one built on the same
//! thread), the old connections are closed rather than used.
//! [`crate::http_client`] is not used here: it blocks, opens a connection
//! per request and returns no headers.

use super::{
    Framing, Up, body_framing, closed_by_peer, connect, eq_ic, has_header, has_token,
    read_response_head, read_whole, slice,
};
use arc_swap::ArcSwapOption;
use bytes::{Buf, BytesMut};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Idle connections kept per auth service, per thread.
const POOL_PER_SERVICE: usize = 64;
/// An idle connection older than this is closed rather than used: most
/// servers close idle connections within a minute.
const MAX_IDLE: Duration = Duration::from_secs(30);
/// Seconds a looked-up address is used before it is looked up again.
const DNS_TTL: Duration = Duration::from_secs(30);
/// Most calls one service may have under way at once. Past it a call
/// fails at once with [`Busy`], so a flood of made-up credentials (each a
/// cache miss) can't open connections to the service without bound. Its
/// callers refuse such a request with 503 whatever `failure_mode` says.
pub const MAX_IN_FLIGHT: usize = 1024;

/// The error a call gets when [`MAX_IN_FLIGHT`] calls are under way.
#[derive(Debug)]
pub struct Busy;

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{MAX_IN_FLIGHT} calls are already under way")
    }
}

impl std::error::Error for Busy {}

/// Whether a call failed because too many were under way.
pub fn is_busy(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|i| i.is::<Busy>())
}

/// One thread's idle connections, by service, and the runtime they belong
/// to.
#[derive(Default)]
struct Pool {
    runtime: Option<tokio::runtime::Id>,
    idle: HashMap<String, Vec<(Up, Instant)>>,
}

impl Pool {
    /// The idle connections, emptied first if they belong to another
    /// runtime than the one running now.
    fn idle(&mut self) -> &mut HashMap<String, Vec<(Up, Instant)>> {
        let now = tokio::runtime::Handle::try_current().ok().map(|h| h.id());
        if self.runtime != now {
            self.idle.clear();
            self.runtime = now;
        }
        &mut self.idle
    }
}

thread_local! {
    static POOL: RefCell<Pool> = RefCell::new(Pool::default());
}

/// Where an auth service is.
#[derive(Debug)]
pub struct Target {
    /// The pool key: scheme and authority.
    key: String,
    host: String,
    port: u16,
    /// The TLS server name, for an `https://` service.
    sni: Option<String>,
    /// The address, when the host is an IP address.
    ip: Option<SocketAddr>,
    /// The last address looked up for a host name, and when.
    resolved: ArcSwapOption<(SocketAddr, Instant)>,
    /// Calls that may still start now.
    in_flight: tokio::sync::Semaphore,
}

impl Target {
    pub fn new(url: &crate::http_client::Url) -> Target {
        let ip = url
            .host
            .parse::<std::net::IpAddr>()
            .ok()
            .map(|ip| SocketAddr::new(ip, url.port));
        Target {
            key: format!(
                "{}://{}",
                if url.tls { "https" } else { "http" },
                url.authority
            ),
            host: url.host.clone(),
            port: url.port,
            sni: url.tls.then(|| url.host.clone()),
            ip,
            resolved: ArcSwapOption::empty(),
            in_flight: tokio::sync::Semaphore::new(MAX_IN_FLIGHT),
        }
    }

    /// Takes every call slot, as [`MAX_IN_FLIGHT`] calls under way would.
    #[cfg(test)]
    pub fn hold_all(&self) -> tokio::sync::SemaphorePermit<'_> {
        self.in_flight
            .try_acquire_many(MAX_IN_FLIGHT as u32)
            .expect("no call under way")
    }

    /// The address to connect to: the IP, or the host name looked up (at
    /// most every `DNS_TTL`; an old answer is kept when a lookup fails).
    async fn addr(&self) -> io::Result<SocketAddr> {
        if let Some(ip) = self.ip {
            return Ok(ip);
        }
        let old = self.resolved.load_full();
        if let Some(r) = old.as_deref()
            && r.1.elapsed() < DNS_TTL
        {
            return Ok(r.0);
        }
        match tokio::net::lookup_host((self.host.as_str(), self.port)).await {
            Ok(mut found) => match found.next() {
                Some(a) => {
                    self.resolved.store(Some(Arc::new((a, Instant::now()))));
                    Ok(a)
                }
                None => old
                    .map(|r| r.0)
                    .ok_or_else(|| io::Error::other(format!("{} has no address", self.host))),
            },
            Err(e) => old.map(|r| r.0).ok_or(e),
        }
    }
}

/// An answer from the auth service: status, headers (names in lower case;
/// values that are not UTF-8 are left out) and body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

fn take_pooled(key: &str) -> Option<Up> {
    POOL.with(|p| {
        let mut p = p.borrow_mut();
        let list = p.idle().get_mut(key)?;
        while let Some((conn, since)) = list.pop() {
            if since.elapsed() < MAX_IDLE {
                return Some(conn);
            }
        }
        None
    })
}

fn give_back(key: &str, conn: Up) {
    POOL.with(|p| {
        let mut p = p.borrow_mut();
        let list = p.idle().entry(key.to_string()).or_default();
        // The oldest sit at the bottom, under ones in use; close those idle
        // too long.
        list.retain(|(_, since)| since.elapsed() < MAX_IDLE);
        if list.len() < POOL_PER_SERVICE {
            list.push((conn, Instant::now()));
        }
    });
}

/// Sends `head` (a whole request head, and the body its `content-length`
/// announces, if any) and reads the answer, whose body may be at most
/// `max_body` bytes. `within` bounds connecting and each read; the caller
/// bounds the whole call. A pooled connection that turns out closed before
/// any answer is replaced by a fresh one, once, so only send requests that
/// are safe to repeat (checks and introspection, which change nothing).
pub async fn call(
    target: &Target,
    head: &[u8],
    is_head: bool,
    max_body: usize,
    within: Duration,
) -> io::Result<Reply> {
    let Ok(_slot) = target.in_flight.try_acquire() else {
        return Err(io::Error::other(Busy));
    };
    let mut ubuf = BytesMut::with_capacity(4096);
    let mut fresh_only = false;
    loop {
        let pooled = if fresh_only {
            None
        } else {
            take_pooled(&target.key)
        };
        let was_pooled = pooled.is_some();
        let mut conn = match pooled {
            Some(c) => c,
            None => connect(target.addr().await?, target.sni.as_deref(), within).await?,
        };
        ubuf.clear();
        match exchange(&mut conn, head, is_head, max_body, within, &mut ubuf).await {
            Ok((reply, reuse)) => {
                if reuse {
                    give_back(&target.key, conn);
                }
                return Ok(reply);
            }
            Err(e) if was_pooled && ubuf.is_empty() && closed_by_peer(&e) => {
                fresh_only = true;
            }
            Err(e) => return Err(e),
        }
    }
}

/// One request and its answer on `conn`. Returns the answer and whether
/// the connection can carry another request.
async fn exchange(
    conn: &mut Up,
    head: &[u8],
    is_head: bool,
    max_body: usize,
    within: Duration,
    ubuf: &mut BytesMut,
) -> io::Result<(Reply, bool)> {
    conn.write_all(head).await?;
    conn.flush().await?;
    let resp = read_response_head(conn, ubuf, within).await?;
    let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, m.to_string());
    if resp.status == 101 {
        return Err(bad("the auth service switched protocols"));
    }
    let mut headers = Vec::with_capacity(resp.hdrs.len());
    let mut close = resp.minor == 0;
    for h in &resp.hdrs {
        let name = slice(ubuf, h.name);
        let value = slice(ubuf, h.value);
        if eq_ic(name, "connection") && has_token(value, "close") {
            close = true;
        }
        if let (Ok(n), Ok(v)) = (std::str::from_utf8(name), std::str::from_utf8(value)) {
            headers.push((n.to_ascii_lowercase(), v.to_string()));
        }
    }
    let no_body = is_head || resp.status == 204 || resp.status == 304;
    let framing = if no_body {
        Framing::None
    } else {
        match body_framing(ubuf, &resp.hdrs).map_err(bad)? {
            Framing::None if !has_header(ubuf, &resp.hdrs, "content-length") => Framing::UntilClose,
            f => f,
        }
    };
    ubuf.advance(resp.len);
    let body = match framing {
        Framing::UntilClose => {
            close = true;
            let mut body = ubuf.to_vec();
            ubuf.clear();
            loop {
                if body.len() > max_body {
                    return Err(bad("the auth service's answer is too large"));
                }
                ubuf.reserve(8 * 1024);
                let n = tokio::time::timeout(within, conn.read_buf(ubuf))
                    .await
                    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "read timed out"))??;
                if n == 0 {
                    break body;
                }
                body.extend_from_slice(ubuf);
                ubuf.clear();
            }
        }
        f => read_whole(f, conn, ubuf, max_body)
            .await?
            .ok_or_else(|| bad("the auth service's answer is too large"))?,
    };
    if body.len() > max_body {
        return Err(bad("the auth service's answer is too large"));
    }
    // Bytes past the answer: the connection is out of step, so drop it.
    let reuse = !close && ubuf.is_empty();
    Ok((
        Reply {
            status: resp.status,
            headers,
            body,
        },
        reuse,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    /// A one-shot server: reads a request head, writes `answer` once per
    /// request, `requests` times on one connection.
    async fn serve(
        answer: &'static [u8],
        requests: usize,
    ) -> (SocketAddr, tokio::task::JoinHandle<Vec<Vec<u8>>>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut seen = Vec::new();
            let mut buf = Vec::new();
            for _ in 0..requests {
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    let mut chunk = [0u8; 1024];
                    let n = s.read(&mut chunk).await.unwrap();
                    if n == 0 {
                        return seen;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let end = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                seen.push(buf.drain(..end).collect());
                s.write_all(answer).await.unwrap();
            }
            seen
        });
        (addr, task)
    }

    fn target(addr: SocketAddr) -> Target {
        Target::new(&crate::http_client::Url::parse(&format!("http://{addr}/")).unwrap())
    }

    #[tokio::test]
    async fn reads_answers_and_reuses_the_connection() {
        let (addr, task) = serve(
            b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 4\r\nWWW-Authenticate: Basic\r\n\r\nnope",
            2,
        )
        .await;
        let t = target(addr);
        let head = b"GET / HTTP/1.1\r\nhost: x\r\n\r\n";
        let w = Duration::from_secs(2);
        let r = call(&t, head, false, 1024, w).await.unwrap();
        assert_eq!(r.status, 401);
        assert_eq!(r.body, b"nope");
        assert!(
            r.headers
                .contains(&("www-authenticate".into(), "Basic".into()))
        );
        // The second call goes over the same connection: the server
        // accepts only one.
        let r = call(&t, head, false, 1024, w).await.unwrap();
        assert_eq!(r.status, 401);
        assert_eq!(task.await.unwrap().len(), 2);
    }

    #[test]
    fn a_new_runtime_on_the_thread_gets_no_old_connections() {
        let rt = || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
        };
        let pooled = |r: &tokio::runtime::Runtime| {
            r.block_on(async {
                POOL.with(|p| p.borrow_mut().idle().values().map(Vec::len).sum::<usize>())
            })
        };
        let first = rt();
        first.block_on(async {
            let (addr, _task) = serve(b"HTTP/1.1 204 No Content\r\n\r\n", 1).await;
            let head = b"GET / HTTP/1.1\r\nhost: x\r\n\r\n";
            call(&target(addr), head, false, 64, Duration::from_secs(2))
                .await
                .unwrap();
        });
        assert_eq!(pooled(&first), 1);
        drop(first);
        assert_eq!(pooled(&rt()), 0);
    }

    #[tokio::test]
    async fn a_full_service_is_busy_at_once() {
        let (addr, _task) = serve(b"HTTP/1.1 204 No Content\r\n\r\n", 1).await;
        let t = target(addr);
        let head = b"GET / HTTP/1.1\r\nhost: x\r\n\r\n";
        let w = Duration::from_secs(2);
        let all = t.hold_all();
        let e = call(&t, head, false, 64, w).await.unwrap_err();
        assert!(is_busy(&e), "{e}");
        drop(all);
        assert_eq!(call(&t, head, false, 64, w).await.unwrap().status, 204);
    }

    #[tokio::test]
    async fn refuses_large_answers_and_reads_until_close() {
        let (addr, _task) = serve(
            b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\n0123456789",
            1,
        )
        .await;
        let w = Duration::from_secs(2);
        let head = b"GET / HTTP/1.1\r\nhost: x\r\n\r\n";
        assert!(call(&target(addr), head, false, 4, w).await.is_err());
        let (addr, task) = serve(b"HTTP/1.1 403 Forbidden\r\n\r\nbye", 1).await;
        let t = target(addr);
        let caller = tokio::spawn(async move { call(&t, head, false, 64, w).await });
        // The server closes after its answer: the body ends there.
        task.await.unwrap();
        let r = caller.await.unwrap().unwrap();
        assert_eq!((r.status, r.body.as_slice()), (403, &b"bye"[..]));
    }
}
