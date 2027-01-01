// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Log shipping (`[[log_sink]]`): each access log entry, the same JSON the
//! stdout access log writes, also goes to outside log systems: an HTTP
//! collector (in batches, as NDJSON or a JSON array), syslog (RFC 5424,
//! over UDP or octet-counted over TCP), or a plain TCP or UDP listener (one
//! JSON line per entry).
//!
//! Nothing here slows or fails a request. Each sink has a bounded queue and
//! one background thread that drains it; a request only hands its entry to
//! the queue with a non-blocking `try_send`, and when the queue is full the
//! entry is dropped and counted. A failed send is retried a few times with
//! backoff, then its entries are dropped and counted.
//!
//! The sinks belong to a [`crate::runtime::Runtime`]. A reload keeps the
//! sender thread of each sink whose settings did not change; the others
//! are closed: when the last runtime holding one is dropped, its queue is
//! sent once more (no retries) and its thread ends.

use crate::config::{LogSinkConfig, LogSinkFormat, LogSinkKind, RouteConfig, SyslogTransport};
use crate::http_client::{self, Url};
use bytes::Bytes;
use std::cell::Cell;
use std::collections::HashMap;
use std::io::{self, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, sync_channel};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Connect, write and read timeout for one send.
const IO_TIMEOUT: Duration = Duration::from_secs(5);
/// Extra tries after a failed send, with the wait doubling from [`BACKOFF`].
const RETRIES: u32 = 3;
const BACKOFF: Duration = Duration::from_millis(200);
/// Most entries written to a TCP sink in one go.
const STREAM_BATCH: usize = 256;
/// How long a UDP or TCP sink's address lookup is kept.
const RESOLVE_EVERY: Duration = Duration::from_secs(60);
/// The syslog APP-NAME.
const APP_NAME: &str = "dwarpal";

/// What became of one sink's entries since the gateway started.
#[derive(Debug, Default)]
pub struct Counters {
    /// Entries the sink took.
    pub sent: AtomicU64,
    /// Entries lost: the queue was full, or every try to send them failed.
    pub dropped: AtomicU64,
    /// Sends that failed, each try counted once.
    pub errors: AtomicU64,
}

/// Counters by sink name, kept across reloads so they only go up.
static COUNTERS: LazyLock<Mutex<HashMap<String, Arc<Counters>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn counters_for(name: &str) -> Arc<Counters> {
    let mut m = COUNTERS.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(m.entry(name.to_string()).or_default())
}

/// Everything that decides how a sink sends. A sink whose spec is the same
/// after a reload keeps its thread and queue. Holds header values, which
/// may be secrets, so it has no `Debug`.
#[derive(Clone, PartialEq)]
struct Spec {
    name: String,
    kind: LogSinkKind,
    url: String,
    headers: Vec<(String, String)>,
    batch_max: usize,
    flush: Duration,
    format: LogSinkFormat,
    address: String,
    transport: SyslogTransport,
    facility: u8,
    queue_max: usize,
}

impl Spec {
    /// Reads the sink's settings, and its `header_files`.
    fn new(c: &LogSinkConfig) -> io::Result<Spec> {
        let mut headers: Vec<(String, String)> = c
            .headers
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (k, path) in &c.header_files {
            let raw = crate::secrets::read_file(path).map_err(|e| {
                io::Error::other(format!(
                    "log_sink '{}': cannot read header_files.{k} from {path}: {e}",
                    c.name
                ))
            })?;
            let v = String::from_utf8(raw)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| v.bytes().all(|b| b == b'\t' || (0x20..0x7f).contains(&b)))
                .ok_or_else(|| {
                    io::Error::other(format!(
                        "log_sink '{}': header_files.{k} holds a byte a header cannot hold",
                        c.name
                    ))
                })?;
            headers.push((k.clone(), v));
        }
        Ok(Spec {
            name: c.name.clone(),
            kind: c.kind,
            url: c.url.clone(),
            headers,
            batch_max: c.batch_max(),
            flush: Duration::from_millis(c.flush_ms()),
            format: c.format(),
            address: c.address.clone(),
            transport: c.transport(),
            facility: c.facility_code(),
            queue_max: c.queue_max(),
        })
    }

    /// Most entries per send, and how long a first entry waits for more.
    fn batching(&self) -> (usize, Duration) {
        match self.kind {
            LogSinkKind::Http => (self.batch_max, self.flush),
            LogSinkKind::Tcp => (STREAM_BATCH, Duration::ZERO),
            LogSinkKind::Syslog if self.transport == SyslogTransport::Tcp => {
                (STREAM_BATCH, Duration::ZERO)
            }
            // One datagram per entry, so a retry never sends one twice.
            LogSinkKind::Udp | LogSinkKind::Syslog => (1, Duration::ZERO),
        }
    }
}

/// Set by the sink's owner and by its thread.
#[derive(Default)]
struct Flags {
    /// No runtime holds the sink any more: send what is queued, once.
    closed: AtomicBool,
    /// The thread has ended.
    done: AtomicBool,
}

/// One sink's queue and the thread that drains it.
struct Shipper {
    spec: Spec,
    tx: SyncSender<Bytes>,
    counters: Arc<Counters>,
    flags: Arc<Flags>,
}

impl Shipper {
    fn start(spec: Spec) -> io::Result<Shipper> {
        let (tx, rx) = sync_channel(spec.queue_max);
        let out = Out::new(&spec)?;
        let counters = counters_for(&spec.name);
        let flags = Arc::new(Flags::default());
        let worker = Worker {
            name: spec.name.clone(),
            batching: spec.batching(),
            out,
            counters: Arc::clone(&counters),
            flags: Arc::clone(&flags),
            last_warning: None,
        };
        std::thread::Builder::new()
            .name(format!("dwarpal-log-{}", spec.name))
            .spawn(move || worker.run(rx))
            .map_err(|e| {
                io::Error::other(format!("log_sink '{}': cannot start: {e}", spec.name))
            })?;
        Ok(Shipper {
            spec,
            tx,
            counters,
            flags,
        })
    }
}

impl Drop for Shipper {
    fn drop(&mut self) {
        // The sender goes with `self`, so the thread sees the queue end
        // after it has sent what is left.
        self.flags.closed.store(true, Ordering::Relaxed);
    }
}

struct Sink {
    shipper: Arc<Shipper>,
    /// Which routes, by index, are shipped; `None` ships every request,
    /// those on no route included.
    routes: Option<Box<[bool]>>,
    sample: f64,
}

/// A runtime's log sinks.
#[derive(Default)]
pub struct Sinks {
    list: Vec<Sink>,
}

impl Sinks {
    /// Starts the sinks `cfgs` lists, reusing `previous`'s thread for each
    /// sink whose settings are unchanged. Reads header files, so call it
    /// off the async threads.
    pub fn build(
        cfgs: &[LogSinkConfig],
        routes: &[RouteConfig],
        previous: Option<&Sinks>,
    ) -> io::Result<Sinks> {
        let mut list = Vec::with_capacity(cfgs.len());
        for c in cfgs {
            let spec = Spec::new(c)?;
            let reused = previous.and_then(|p| {
                p.list
                    .iter()
                    .find(|s| {
                        s.shipper.spec == spec && !s.shipper.flags.done.load(Ordering::Relaxed)
                    })
                    .map(|s| Arc::clone(&s.shipper))
            });
            let shipper = match reused {
                Some(s) => s,
                None => Arc::new(Shipper::start(spec)?),
            };
            let routes = (!c.routes.is_empty())
                .then(|| routes.iter().map(|r| c.routes.contains(&r.name)).collect());
            list.push(Sink {
                shipper,
                routes,
                sample: c.sample,
            });
        }
        Ok(Sinks { list })
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Which sinks take a request on `route`, as a bit per sink: its route
    /// filter and its sampling draw. 0 when none does, which needs no more
    /// work for the request.
    #[inline]
    pub fn wanted(&self, route: Option<usize>) -> u32 {
        let mut mask = 0;
        for (i, s) in self.list.iter().enumerate() {
            let on_route = match &s.routes {
                None => true,
                Some(r) => route.is_some_and(|i| r.get(i).copied().unwrap_or(false)),
            };
            if on_route && (s.sample >= 1.0 || (s.sample > 0.0 && draw() < s.sample)) {
                mask |= 1 << i;
            }
        }
        mask
    }

    /// Queues `entry`, one JSON object without a line end, on the sinks in
    /// `mask`. Never blocks: a full queue drops the entry and counts it.
    pub fn send(&self, mask: u32, entry: Bytes) {
        let mut left = mask;
        let mut entry = Some(entry);
        while left != 0 {
            let i = left.trailing_zeros() as usize;
            left &= left - 1;
            let Some(s) = self.list.get(i) else { break };
            // The last sink gets the buffer itself; the others share it.
            let e = if left == 0 {
                entry.take()
            } else {
                entry.clone()
            };
            let Some(e) = e else { break };
            if s.shipper.tx.try_send(e).is_err() {
                s.shipper.counters.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Each sink's name and entries sent, entries dropped and send errors.
    pub fn counts(&self) -> impl Iterator<Item = (&str, u64, u64, u64)> {
        self.list.iter().map(|s| {
            let c = &s.shipper.counters;
            (
                s.shipper.spec.name.as_str(),
                c.sent.load(Ordering::Relaxed),
                c.dropped.load(Ordering::Relaxed),
                c.errors.load(Ordering::Relaxed),
            )
        })
    }
}

thread_local! {
    static RNG: Cell<u64> = Cell::new({
        let mut b = [0u8; 8];
        let _ = getrandom::fill(&mut b);
        u64::from_le_bytes(b)
    });
}

/// A number in [0, 1) from a per-thread wyrand: fast, and plenty for
/// sampling.
fn draw() -> f64 {
    let v = RNG.with(|s| {
        let x = s.get().wrapping_add(0xa076_1d64_78bd_642f);
        s.set(x);
        let t = (x as u128).wrapping_mul((x ^ 0xe703_7ed1_a0b4_28db) as u128);
        ((t >> 64) as u64) ^ (t as u64)
    });
    (v >> 11) as f64 / (1u64 << 53) as f64
}

// ---- encoding ------------------------------------------------------------

/// An HTTP sink's request body, and its content type.
fn http_body(format: LogSinkFormat, batch: &[Bytes]) -> (Vec<u8>, &'static str) {
    let len = batch.iter().map(|e| e.len() + 1).sum::<usize>() + 2;
    let mut out = Vec::with_capacity(len);
    match format {
        LogSinkFormat::Ndjson => {
            for e in batch {
                out.extend_from_slice(e);
                out.push(b'\n');
            }
            (out, "application/x-ndjson")
        }
        LogSinkFormat::JsonArray => {
            out.push(b'[');
            for (i, e) in batch.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                out.extend_from_slice(e);
            }
            out.push(b']');
            (out, "application/json")
        }
    }
}

/// The entry's own `ts`, which the access log writes first.
fn entry_time(entry: &[u8]) -> Option<&str> {
    let rest = entry.strip_prefix(br#"{"ts":""#)?;
    let end = rest.iter().position(|&b| b == b'"')?;
    std::str::from_utf8(&rest[..end])
        .ok()
        .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_graphic()))
}

/// One RFC 5424 message: severity informational, APP-NAME `dwarpal`,
/// MSGID `access`, no structured data, the entry as MSG.
fn syslog_message(facility: u8, host: &str, pid: u32, entry: &[u8]) -> Vec<u8> {
    let pri = u16::from(facility) * 8 + 6;
    let now;
    let ts = match entry_time(entry) {
        Some(t) => t,
        None => {
            now = crate::access_log::now_rfc3339();
            now.as_str()
        }
    };
    let mut out = Vec::with_capacity(64 + host.len() + entry.len());
    let _ = write!(out, "<{pri}>1 {ts} {host} {APP_NAME} {pid} access - ");
    out.extend_from_slice(entry);
    out
}

/// Octet counting (RFC 6587, section 3.4.1): the length, a space, the
/// message.
fn octet_counted(msg: &[u8], out: &mut Vec<u8>) {
    let _ = write!(out, "{} ", msg.len());
    out.extend_from_slice(msg);
}

// ---- sending -------------------------------------------------------------

/// Why a send failed, and whether trying again may help.
struct Failure {
    retry: bool,
    msg: String,
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Failure {
        Failure {
            retry: true,
            msg: e.to_string(),
        }
    }
}

/// Where a sink's entries go.
enum Out {
    Http {
        url: Url,
        headers: Vec<(String, String)>,
        format: LogSinkFormat,
    },
    /// TCP: JSON lines, or octet-counted syslog messages.
    Stream {
        address: String,
        syslog: Option<Syslog>,
        conn: Option<TcpStream>,
        buf: Vec<u8>,
    },
    /// UDP: one datagram per entry.
    Datagram {
        address: String,
        syslog: Option<Syslog>,
        socket: Option<(UdpSocket, Instant)>,
        buf: Vec<u8>,
    },
}

struct Syslog {
    facility: u8,
    host: String,
    pid: u32,
}

impl Out {
    fn new(spec: &Spec) -> io::Result<Out> {
        let syslog = || Syslog {
            facility: spec.facility,
            host: crate::cluster::host_name(),
            pid: std::process::id(),
        };
        Ok(match (spec.kind, spec.transport) {
            (LogSinkKind::Http, _) => Out::Http {
                url: Url::parse(&spec.url).map_err(io::Error::other)?,
                headers: spec.headers.clone(),
                format: spec.format,
            },
            (LogSinkKind::Tcp, _) => Out::Stream {
                address: spec.address.clone(),
                syslog: None,
                conn: None,
                buf: Vec::new(),
            },
            (LogSinkKind::Syslog, SyslogTransport::Tcp) => Out::Stream {
                address: spec.address.clone(),
                syslog: Some(syslog()),
                conn: None,
                buf: Vec::new(),
            },
            (LogSinkKind::Udp, _) => Out::Datagram {
                address: spec.address.clone(),
                syslog: None,
                socket: None,
                buf: Vec::new(),
            },
            (LogSinkKind::Syslog, SyslogTransport::Udp) => Out::Datagram {
                address: spec.address.clone(),
                syslog: Some(syslog()),
                socket: None,
                buf: Vec::new(),
            },
        })
    }

    /// Where the entries go, for warnings: never the URL's path or query.
    fn target(&self) -> String {
        match self {
            Out::Http { url, .. } => format!("{}:{}", url.host, url.port),
            Out::Stream { address, .. } | Out::Datagram { address, .. } => address.clone(),
        }
    }

    fn deliver(&mut self, batch: &[Bytes]) -> Result<(), Failure> {
        match self {
            Out::Http {
                url,
                headers,
                format,
            } => {
                let (body, ctype) = http_body(*format, batch);
                let mut h: Vec<(&str, &str)> = vec![("content-type", ctype)];
                h.extend(headers.iter().map(|(k, v)| (k.as_str(), v.as_str())));
                let r = http_client::request("POST", url, &h, &body, IO_TIMEOUT)?;
                match r.status {
                    200..=299 => Ok(()),
                    s => Err(Failure {
                        // A server error, a timeout or a rate limit may
                        // pass; any other refusal will not.
                        retry: s >= 500 || s == 408 || s == 429,
                        msg: format!("the sink answered {s}"),
                    }),
                }
            }
            Out::Stream {
                address,
                syslog,
                conn,
                buf,
            } => {
                buf.clear();
                for e in batch {
                    match syslog {
                        Some(s) => {
                            octet_counted(&syslog_message(s.facility, &s.host, s.pid, e), buf)
                        }
                        None => {
                            buf.extend_from_slice(e);
                            buf.push(b'\n');
                        }
                    }
                }
                if conn.as_ref().is_some_and(|c| !still_open(c)) {
                    *conn = None;
                }
                let c = match conn {
                    Some(c) => c,
                    None => conn.insert(connect(address)?),
                };
                let r = c.write_all(buf).and_then(|_| c.flush());
                if r.is_err() {
                    *conn = None;
                }
                Ok(r?)
            }
            Out::Datagram {
                address,
                syslog,
                socket,
                buf,
            } => {
                if socket
                    .as_ref()
                    .is_some_and(|(_, at)| at.elapsed() >= RESOLVE_EVERY)
                {
                    *socket = None;
                }
                let s = match socket {
                    Some((s, _)) => &*s,
                    None => &socket.insert((udp_socket(address)?, Instant::now())).0,
                };
                let mut r = Ok(0);
                for e in batch {
                    buf.clear();
                    match syslog {
                        Some(sl) => {
                            buf.extend_from_slice(&syslog_message(sl.facility, &sl.host, sl.pid, e))
                        }
                        None => {
                            buf.extend_from_slice(e);
                            buf.push(b'\n');
                        }
                    }
                    r = s.send(buf);
                    if r.is_err() {
                        break;
                    }
                }
                if r.is_err() {
                    *socket = None;
                }
                r.map(|_| ()).map_err(Failure::from)
            }
        }
    }
}

fn resolve(address: &str) -> io::Result<Vec<SocketAddr>> {
    let addrs: Vec<SocketAddr> = address.to_socket_addrs()?.collect();
    if addrs.is_empty() {
        return Err(io::Error::other(format!("{address} has no address")));
    }
    Ok(addrs)
}

fn connect(address: &str) -> io::Result<TcpStream> {
    let mut last = None;
    for a in resolve(address)? {
        match TcpStream::connect_timeout(&a, IO_TIMEOUT) {
            Ok(s) => {
                s.set_write_timeout(Some(IO_TIMEOUT))?;
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("no address")))
}

/// Whether the peer has not closed the connection. A write after the peer
/// closed still succeeds once, so the entries in it would be lost unseen.
fn still_open(c: &TcpStream) -> bool {
    if c.set_nonblocking(true).is_err() {
        return false;
    }
    let mut b = [0u8; 1];
    let open = match c.peek(&mut b) {
        Ok(0) => false,
        Ok(_) => true,
        Err(e) => e.kind() == io::ErrorKind::WouldBlock,
    };
    c.set_nonblocking(false).is_ok() && open
}

fn udp_socket(address: &str) -> io::Result<UdpSocket> {
    let to = resolve(address)?[0];
    let local: SocketAddr = if to.is_ipv4() {
        ([0, 0, 0, 0], 0).into()
    } else {
        (std::net::Ipv6Addr::UNSPECIFIED, 0).into()
    };
    let s = UdpSocket::bind(local)?;
    s.connect(to)?;
    s.set_write_timeout(Some(IO_TIMEOUT))?;
    Ok(s)
}

/// Fills `out` with the next batch: waits for one entry, then takes more
/// until there are `max` or `wait` has passed. Returns false when the queue
/// has ended and is empty.
fn next_batch(rx: &Receiver<Bytes>, max: usize, wait: Duration, out: &mut Vec<Bytes>) -> bool {
    match rx.recv() {
        Ok(e) => out.push(e),
        Err(_) => return false,
    }
    let deadline = Instant::now() + wait;
    while out.len() < max {
        if wait.is_zero() {
            match rx.try_recv() {
                Ok(e) => out.push(e),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
            continue;
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        match rx.recv_timeout(deadline - now) {
            Ok(e) => out.push(e),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
        }
    }
    true
}

struct Worker {
    name: String,
    batching: (usize, Duration),
    out: Out,
    counters: Arc<Counters>,
    flags: Arc<Flags>,
    last_warning: Option<Instant>,
}

/// Marks the thread ended, however it ends.
struct Done(Arc<Flags>);

impl Drop for Done {
    fn drop(&mut self) {
        self.0.done.store(true, Ordering::Relaxed);
    }
}

impl Worker {
    fn run(mut self, rx: Receiver<Bytes>) {
        let _done = Done(Arc::clone(&self.flags));
        let (max, wait) = self.batching;
        let mut batch = Vec::with_capacity(max);
        while next_batch(&rx, max, wait, &mut batch) {
            let sent = self.ship(&batch);
            batch.clear();
            if !sent && self.flags.closed.load(Ordering::Relaxed) {
                // Closed and failing: the rest would fail too, one timeout
                // at a time. Count it lost and end now.
                let rest = rx.try_iter().count() as u64;
                self.counters.dropped.fetch_add(rest, Ordering::Relaxed);
                return;
            }
        }
    }

    /// Sends one batch, trying again with backoff while the sink is live.
    /// Returns whether it was sent.
    fn ship(&mut self, batch: &[Bytes]) -> bool {
        let n = batch.len() as u64;
        let mut attempt = 0;
        loop {
            match self.out.deliver(batch) {
                Ok(()) => {
                    self.counters.sent.fetch_add(n, Ordering::Relaxed);
                    return true;
                }
                Err(f) => {
                    self.counters.errors.fetch_add(1, Ordering::Relaxed);
                    let closed = self.flags.closed.load(Ordering::Relaxed);
                    if !f.retry || closed || attempt >= RETRIES {
                        self.counters.dropped.fetch_add(n, Ordering::Relaxed);
                        self.warn(n, &f.msg);
                        return false;
                    }
                    std::thread::sleep(BACKOFF * 2u32.pow(attempt));
                    attempt += 1;
                }
            }
        }
    }

    /// One warning a minute at most, so an outage does not flood the log.
    fn warn(&mut self, n: u64, msg: &str) {
        if self
            .last_warning
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
        {
            log::warn!(
                "log_sink '{}': dropped {n} entries for {}: {msg}",
                self.name,
                self.out.target()
            );
            self.last_warning = Some(Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::io::Read;
    use std::net::TcpListener;

    fn entry(i: usize) -> Bytes {
        Bytes::from(format!(
            r#"{{"ts":"2026-12-28T00:00:00.123Z","request_id":"r{i}","status":200}}"#
        ))
    }

    fn sinks_cfg(extra: &str) -> Config {
        Config::from_toml(&format!(
            r#"
[server]
listen = "127.0.0.1:8080"

[[upstream]]
name = "u"
targets = ["127.0.0.1:3000"]

[[route]]
name = "a"
path_prefix = "/a"
upstream = "u"

[[route]]
name = "b"
path_prefix = "/b"
upstream = "u"

{extra}
"#
        ))
        .unwrap()
    }

    fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !f() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn batches_up_to_the_most_then_by_time() {
        let (tx, rx) = sync_channel(100);
        for i in 0..7 {
            tx.send(entry(i)).unwrap();
        }
        let mut b = Vec::new();
        assert!(next_batch(&rx, 3, Duration::from_secs(5), &mut b));
        assert_eq!(b.len(), 3);
        b.clear();
        assert!(next_batch(&rx, 3, Duration::from_secs(5), &mut b));
        assert_eq!(b.len(), 3);
        b.clear();
        // One left: the batch goes out when the wait is over.
        let t = Instant::now();
        assert!(next_batch(&rx, 3, Duration::from_millis(50), &mut b));
        assert_eq!(b.len(), 1);
        assert!(t.elapsed() >= Duration::from_millis(50));
        b.clear();
        // Without a wait, only what is queued now.
        tx.send(entry(8)).unwrap();
        tx.send(entry(9)).unwrap();
        assert!(next_batch(&rx, 256, Duration::ZERO, &mut b));
        assert_eq!(b.len(), 2);
        b.clear();
        // The queue ends: the last entries still come, then false.
        tx.send(entry(10)).unwrap();
        drop(tx);
        assert!(next_batch(&rx, 3, Duration::from_secs(5), &mut b));
        assert_eq!(b.len(), 1);
        b.clear();
        assert!(!next_batch(&rx, 3, Duration::from_secs(5), &mut b));
        assert!(b.is_empty());
    }

    #[test]
    fn encodes_both_http_formats() {
        let batch = [
            Bytes::from_static(br#"{"a":1}"#),
            Bytes::from_static(br#"{"b":2}"#),
        ];
        let (body, ctype) = http_body(LogSinkFormat::Ndjson, &batch);
        assert_eq!(ctype, "application/x-ndjson");
        assert_eq!(body, b"{\"a\":1}\n{\"b\":2}\n");
        let (body, ctype) = http_body(LogSinkFormat::JsonArray, &batch);
        assert_eq!(ctype, "application/json");
        assert_eq!(body, br#"[{"a":1},{"b":2}]"#);
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v[1]["b"], 2);
        let (body, _) = http_body(LogSinkFormat::JsonArray, &batch[..1]);
        assert_eq!(body, br#"[{"a":1}]"#);
    }

    #[test]
    fn frames_syslog_messages() {
        let e = br#"{"ts":"2026-12-28T00:00:00.123Z","status":200}"#;
        let m = syslog_message(16, "gw-1", 42, e);
        let want = format!(
            "<134>1 2026-12-28T00:00:00.123Z gw-1 dwarpal 42 access - {}",
            std::str::from_utf8(e).unwrap()
        );
        assert_eq!(String::from_utf8(m.clone()).unwrap(), want);
        // user.info is 14; kern.info is 6.
        assert!(syslog_message(1, "h", 1, e).starts_with(b"<14>1 "));
        assert!(syslog_message(0, "h", 1, e).starts_with(b"<6>1 "));
        // An entry without its own time gets the time now.
        let m = syslog_message(16, "h", 1, b"{}");
        let text = String::from_utf8(m).unwrap();
        let ts = text.split(' ').nth(1).unwrap();
        assert!(ts.ends_with('Z') && ts.len() == 24, "{ts}");
        // Over TCP: octet counted, back to back.
        let mut out = Vec::new();
        octet_counted(b"<134>1 x", &mut out);
        octet_counted(b"ab", &mut out);
        assert_eq!(out, b"8 <134>1 x2 ab");
        assert_eq!(entry_time(br#"{"ts":"bad time","x":1}"#), None);
        assert_eq!(entry_time(br#"{"x":1}"#), None);
    }

    #[test]
    fn filters_by_route_and_samples() {
        let cfg = sinks_cfg(
            r#"
[[log_sink]]
name = "all"
kind = "udp"
address = "127.0.0.1:9"

[[log_sink]]
name = "only-b"
kind = "udp"
address = "127.0.0.1:9"
routes = ["b"]

[[log_sink]]
name = "none"
kind = "udp"
address = "127.0.0.1:9"
sample = 0.0

[[log_sink]]
name = "half"
kind = "udp"
address = "127.0.0.1:9"
sample = 0.5
"#,
        );
        let s = Sinks::build(&cfg.log_sinks, &cfg.routes, None).unwrap();
        let hits = |route: Option<usize>, bit: u32| {
            (0..2000)
                .filter(|_| s.wanted(route) & (1 << bit) != 0)
                .count()
        };
        assert_eq!(hits(None, 0), 2000);
        assert_eq!(hits(Some(0), 0), 2000);
        assert_eq!(hits(None, 1), 0);
        assert_eq!(hits(Some(0), 1), 0);
        assert_eq!(hits(Some(1), 1), 2000);
        assert_eq!(hits(Some(1), 2), 0);
        let half = hits(Some(0), 3);
        assert!((800..1200).contains(&half), "{half}");
        assert_eq!(Sinks::default().wanted(None), 0);
    }

    /// A stand-in HTTP collector: answers each request with the next
    /// status in `statuses` (then 200), and keeps each request.
    fn collector(statuses: Vec<u16>) -> (u16, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let got = Arc::new(Mutex::new(Vec::new()));
        let keep = Arc::clone(&got);
        std::thread::spawn(move || {
            let mut statuses = statuses.into_iter();
            for mut s in l.incoming().flatten() {
                s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut all = Vec::new();
                let mut buf = [0u8; 4096];
                let text = loop {
                    let Ok(n) = s.read(&mut buf) else { break None };
                    if n == 0 {
                        break None;
                    }
                    all.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&all).to_string();
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let len: usize = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length: "))
                            .unwrap()
                            .parse()
                            .unwrap();
                        if body.len() >= len {
                            break Some(text);
                        }
                    }
                };
                let Some(text) = text else { continue };
                keep.lock().unwrap().push(text);
                let status = statuses.next().unwrap_or(200);
                let _ = write!(s, "HTTP/1.1 {status} X\r\ncontent-length: 0\r\n\r\n");
            }
        });
        (port, got)
    }

    #[test]
    fn posts_batches_and_retries_server_errors() {
        let (port, got) = collector(vec![503]);
        std::fs::create_dir_all(std::env::temp_dir()).unwrap();
        let token = std::env::temp_dir().join(format!("dwarpal-logship-{}", std::process::id()));
        std::fs::write(&token, "Bearer t0ken\n").unwrap();
        let cfg = sinks_cfg(&format!(
            r#"
[[log_sink]]
name = "retry-test"
kind = "http"
url = "http://127.0.0.1:{port}/ingest?dataset=gw"
headers = {{ x-tenant = "blue" }}
header_files = {{ authorization = "{}" }}
batch_max = 3
flush_ms = 50
format = "json_array"
"#,
            token.display()
        ));
        let s = Sinks::build(&cfg.log_sinks, &cfg.routes, None).unwrap();
        let _ = std::fs::remove_file(&token);
        for i in 0..3 {
            s.send(s.wanted(Some(0)), entry(i));
        }
        let c = Arc::clone(&s.list[0].shipper.counters);
        wait_for("the batch to be sent", || {
            c.sent.load(Ordering::Relaxed) == 3
        });
        assert_eq!(c.errors.load(Ordering::Relaxed), 1);
        assert_eq!(c.dropped.load(Ordering::Relaxed), 0);
        let reqs = got.lock().unwrap().clone();
        // The 503 was tried again, with the same batch.
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0], reqs[1]);
        let r = &reqs[1];
        assert!(r.starts_with("POST /ingest?dataset=gw HTTP/1.1\r\n"), "{r}");
        assert!(r.contains("\r\ncontent-type: application/json\r\n"), "{r}");
        assert!(r.contains("\r\nx-tenant: blue\r\n"), "{r}");
        assert!(r.contains("\r\nauthorization: Bearer t0ken\r\n"), "{r}");
        let body: serde_json::Value =
            serde_json::from_str(r.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body.as_array().unwrap().len(), 3);
        assert_eq!(body[2]["request_id"], "r2");
    }

    #[test]
    fn gives_up_on_a_refusal_and_drops_the_batch() {
        let (port, got) = collector(vec![400]);
        let cfg = sinks_cfg(&format!(
            "[[log_sink]]\nname = \"refused-test\"\nkind = \"http\"\nurl = \"http://127.0.0.1:{port}/\"\nflush_ms = 10\n"
        ));
        let s = Sinks::build(&cfg.log_sinks, &cfg.routes, None).unwrap();
        s.send(1, entry(0));
        let c = Arc::clone(&s.list[0].shipper.counters);
        wait_for("the batch to be dropped", || {
            c.dropped.load(Ordering::Relaxed) == 1
        });
        assert_eq!(c.errors.load(Ordering::Relaxed), 1);
        assert_eq!(got.lock().unwrap().len(), 1);
        // The next batch goes through; its body is NDJSON.
        s.send(1, entry(1));
        wait_for("the next batch", || c.sent.load(Ordering::Relaxed) == 1);
        let r = got.lock().unwrap()[1].clone();
        assert!(r.contains("content-type: application/x-ndjson"), "{r}");
        assert!(
            r.ends_with("\"request_id\":\"r1\",\"status\":200}\n"),
            "{r}"
        );
    }

    #[test]
    fn a_full_queue_drops_and_counts() {
        // Nothing listens; each try fails fast, and the retries keep the
        // thread busy while the queue of 2 fills.
        let dead = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = dead.local_addr().unwrap().port();
        drop(dead);
        let cfg = sinks_cfg(&format!(
            "[[log_sink]]\nname = \"full-test\"\nkind = \"tcp\"\naddress = \"127.0.0.1:{port}\"\nqueue_max = 2\n"
        ));
        let s = Sinks::build(&cfg.log_sinks, &cfg.routes, None).unwrap();
        let t = Instant::now();
        for i in 0..50 {
            s.send(1, entry(i));
        }
        assert!(t.elapsed() < Duration::from_millis(200));
        let c = Arc::clone(&s.list[0].shipper.counters);
        assert!(c.dropped.load(Ordering::Relaxed) >= 40);
        let flags = Arc::clone(&s.list[0].shipper.flags);
        drop(s);
        // Closed: one more try, then the rest is dropped and the thread ends.
        wait_for("the thread to end", || flags.done.load(Ordering::Relaxed));
        assert_eq!(c.dropped.load(Ordering::Relaxed), 50);
        assert_eq!(c.sent.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn ships_json_lines_and_syslog_over_tcp_and_udp() {
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let syslog_tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let syslog_udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let cfg = sinks_cfg(&format!(
            r#"
[[log_sink]]
name = "tcp-test"
kind = "tcp"
address = "{}"

[[log_sink]]
name = "syslog-tcp-test"
kind = "syslog"
transport = "tcp"
facility = "user"
address = "{}"

[[log_sink]]
name = "udp-test"
kind = "udp"
address = "{}"

[[log_sink]]
name = "syslog-udp-test"
kind = "syslog"
address = "{}"
"#,
            tcp.local_addr().unwrap(),
            syslog_tcp.local_addr().unwrap(),
            udp.local_addr().unwrap(),
            syslog_udp.local_addr().unwrap(),
        ));
        let s = Sinks::build(&cfg.log_sinks, &cfg.routes, None).unwrap();
        s.send(s.wanted(None), entry(1));
        s.send(s.wanted(None), entry(2));
        let read_stream = |l: &TcpListener, want: usize| {
            let (mut c, _) = l.accept().unwrap();
            c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut all = Vec::new();
            let mut buf = [0u8; 4096];
            while all.len() < want {
                let n = c.read(&mut buf).unwrap();
                assert!(n > 0);
                all.extend_from_slice(&buf[..n]);
            }
            String::from_utf8(all).unwrap()
        };
        let e1 = String::from_utf8(entry(1).to_vec()).unwrap();
        let e2 = String::from_utf8(entry(2).to_vec()).unwrap();
        assert_eq!(read_stream(&tcp, 2 * e1.len() + 2), format!("{e1}\n{e2}\n"));
        let host = crate::cluster::host_name();
        let pid = std::process::id();
        let msg =
            |e: &str| format!("<14>1 2026-12-28T00:00:00.123Z {host} dwarpal {pid} access - {e}");
        let (m1, m2) = (msg(&e1), msg(&e2));
        let framed = format!("{} {m1}{} {m2}", m1.len(), m2.len());
        assert_eq!(read_stream(&syslog_tcp, framed.len()), framed);
        let dgram = |u: &UdpSocket| {
            u.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut buf = [0u8; 2048];
            let n = u.recv(&mut buf).unwrap();
            String::from_utf8(buf[..n].to_vec()).unwrap()
        };
        assert_eq!(dgram(&udp), format!("{e1}\n"));
        assert_eq!(dgram(&udp), format!("{e2}\n"));
        let local0 = |e: &str| msg(e).replacen("<14>", "<134>", 1);
        assert_eq!(dgram(&syslog_udp), local0(&e1));
        assert_eq!(dgram(&syslog_udp), local0(&e2));
        let c = Arc::clone(&s.list[0].shipper.counters);
        wait_for("the count", || c.sent.load(Ordering::Relaxed) == 2);
    }

    #[test]
    fn a_reload_keeps_unchanged_sinks_and_ends_the_others() {
        let cfg = sinks_cfg(
            "[[log_sink]]\nname = \"keep-test\"\nkind = \"udp\"\naddress = \"127.0.0.1:9\"\n\n[[log_sink]]\nname = \"go-test\"\nkind = \"udp\"\naddress = \"127.0.0.1:9\"\n",
        );
        let old = Sinks::build(&cfg.log_sinks, &cfg.routes, None).unwrap();
        let mut next = cfg.clone();
        next.log_sinks[0].routes = vec!["a".into()];
        next.log_sinks[0].sample = 0.5;
        next.log_sinks[1].address = "127.0.0.1:10".into();
        let new = Sinks::build(&next.log_sinks, &next.routes, Some(&old)).unwrap();
        // A new filter or sample keeps the thread; a new address starts one.
        assert!(Arc::ptr_eq(&old.list[0].shipper, &new.list[0].shipper));
        assert!(!Arc::ptr_eq(&old.list[1].shipper, &new.list[1].shipper));
        assert!(new.list[0].routes.is_some());
        let gone = Arc::clone(&old.list[1].shipper.flags);
        let kept = Arc::clone(&old.list[0].shipper.flags);
        drop(old);
        wait_for("the old thread to end", || {
            gone.done.load(Ordering::Relaxed)
        });
        assert!(!kept.done.load(Ordering::Relaxed));
        drop(new);
        wait_for("the kept thread to end", || {
            kept.done.load(Ordering::Relaxed)
        });
        // Counts carry over to a sink of the same name.
        assert!(Arc::ptr_eq(
            &counters_for("keep-test"),
            &counters_for("keep-test")
        ));
    }

    #[test]
    fn a_missing_header_file_fails_the_build() {
        let cfg = sinks_cfg(
            "[[log_sink]]\nname = \"h\"\nkind = \"http\"\nurl = \"http://127.0.0.1:9/\"\nheader_files = { authorization = \"/nonexistent/dwarpal-token\" }\n",
        );
        let e = Sinks::build(&cfg.log_sinks, &cfg.routes, None)
            .err()
            .unwrap()
            .to_string();
        assert!(
            e.contains("log_sink 'h': cannot read header_files.authorization"),
            "{e}"
        );
    }
}
