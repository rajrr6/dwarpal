// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Many gateways sharing one config (`[cluster]`), and a standby site for
//! disaster recovery.
//!
//! Each site (a data centre or region) has a store, a Redis or Valkey
//! server, holding the site's config, signed, and a heartbeat from each of
//! its gateways. Three keys, under `key_prefix`:
//!
//! - `tag`: `epoch.version.role`, read on every sync to see if anything
//!   changed;
//! - `state`: the whole config as TOML, with its epoch, version, role and
//!   an HMAC-SHA256 signature made with the fleet's secret;
//! - `nodes`: a hash of each gateway's last heartbeat.
//!
//! A change made on any gateway of the primary site is checked and built
//! there, then written to the store with a compare-and-set on `tag` (a
//! short Lua script), then saved and made live. Every `sync_secs` the other
//! gateways read `tag`, and on a new one fetch the config, check its
//! signature, merge in their own machine's parts
//! ([`Config::with_local_parts`]) and apply it as a reload would.
//!
//! A standby site's gateways also read the primary site's store
//! (`peer_store`), copy each new config into their own store and run it,
//! and refuse changes of their own. Promoting the standby writes it as
//! primary with an epoch one past both sites', then marks the old primary
//! standby if it can be reached. If it can't, its gateways step down by
//! themselves when they next reach this store and see the higher epoch, so
//! two sites never both keep taking changes.

use crate::config::{ClusterConfig, Config, SiteRole};
use crate::runtime::{ApplyError, Shared};
use async_trait::async_trait;
use pingora::server::ShutdownWatch;
use pingora::services::background::BackgroundService;
use serde::{Deserialize, Serialize};
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// Longest wait for a store to connect or answer one command.
const TIMEOUT: Duration = Duration::from_secs(2);

/// Largest value read from a store: a config is far smaller.
const MAX_VALUE: usize = 32 * 1024 * 1024;

/// A gateway not heard from for this long shows as offline.
const OFFLINE_SECS: u64 = 30;

/// A gateway not heard from for this long is dropped from the fleet view.
const FORGET_SECS: u64 = 24 * 3600;

/// Writes `state` and `tag` only if `tag` still holds what was read.
const CAS: &str = "local v = redis.call('GET', KEYS[1]) or '' \
if v ~= ARGV[1] then return 0 end \
redis.call('SET', KEYS[2], ARGV[3]) \
redis.call('SET', KEYS[1], ARGV[2]) \
return 1";

/// Claims an idempotency key, counting it against its caller's quota; see
/// [`Store::claim`]. Values are JSON, so never the string `OK`.
const CLAIM: &str = "local now = tonumber(ARGV[3]) \
local ttl = tonumber(ARGV[2]) \
redis.call('ZREMRANGEBYSCORE', KEYS[2], '-inf', now) \
local v = redis.call('GET', KEYS[1]) \
if v then return v end \
if redis.call('ZCARD', KEYS[2]) >= tonumber(ARGV[4]) then return -1 end \
redis.call('SET', KEYS[1], ARGV[1], 'PX', ttl) \
redis.call('ZADD', KEYS[2], now + ttl, ARGV[5]) \
redis.call('PEXPIRE', KEYS[2], ttl) \
return 'OK'";

/// Adds one gateway's new counts to a reliability target's minute and
/// hour counts, then reads back every gateway's counts from the given
/// minute and hour on. KEYS[1] is the target's key start. ARGV: minutes
/// kept, hours kept (in seconds of TTL), the first minute and hour to
/// read, the current minute and hour, then (minute, total, bad) triples.
/// Answers `unit, at, total, bad` flat, unit 0 for a minute, 1 for an hour.
const SLO_SYNC: &str = "local k = KEYS[1] \
local mttl = tonumber(ARGV[1]) local httl = tonumber(ARGV[2]) \
local mfrom = tonumber(ARGV[3]) local hfrom = tonumber(ARGV[4]) \
local mnow = tonumber(ARGV[5]) local hnow = tonumber(ARGV[6]) \
for i = 7, #ARGV, 3 do \
  local m = tonumber(ARGV[i]) local t = tonumber(ARGV[i+1]) local b = tonumber(ARGV[i+2]) \
  local h = math.floor(m / 60) \
  if (mnow - m) * 60 < mttl then \
    local mk = k .. 'm:' .. m \
    redis.call('HINCRBY', mk, 't', t) redis.call('HINCRBY', mk, 'b', b) \
    redis.call('EXPIRE', mk, mttl) \
  end \
  local hk = k .. 'h:' .. h \
  redis.call('HINCRBY', hk, 't', t) redis.call('HINCRBY', hk, 'b', b) \
  redis.call('EXPIRE', hk, httl) \
end \
local out = {} \
for m = mfrom, mnow do \
  local v = redis.call('HMGET', k .. 'm:' .. m, 't', 'b') \
  if v[1] then table.insert(out, 0) table.insert(out, m) \
    table.insert(out, tonumber(v[1])) table.insert(out, tonumber(v[2] or 0)) end \
end \
for h = hfrom, hnow do \
  local v = redis.call('HMGET', k .. 'h:' .. h, 't', 'b') \
  if v[1] then table.insert(out, 1) table.insert(out, h) \
    table.insert(out, tonumber(v[1])) table.insert(out, tonumber(v[2] or 0)) end \
end \
return out";

/// Records that a reliability warning started (ARGV[1] `firing`) or ended
/// (`resolved`), and answers 1 when that is news: the first gateway to
/// see it is the one that sends the email.
const SLO_NOTE: &str = "local v = redis.call('GET', KEYS[1]) or 'resolved' \
if v == ARGV[1] then return 0 end \
redis.call('SET', KEYS[1], ARGV[1], 'EX', tonumber(ARGV[2])) \
return 1";

/// Keeps a cached answer for other gateways and tells them of it:
/// KEYS[1] the answer's key, KEYS[2] the notice list. ARGV: the answer,
/// its TTL in ms, the notice list's length, then the notice's fields.
const CACHE_PUT: &str = "redis.call('SET', KEYS[1], ARGV[1], 'PX', tonumber(ARGV[2])) \
local f = {} \
for i = 4, #ARGV do table.insert(f, ARGV[i]) end \
return redis.call('XADD', KEYS[2], 'MAXLEN', '~', ARGV[3], '*', unpack(f))";

/// What [`Store::claim`] found.
pub(crate) enum Claim {
    Claimed,
    /// Held already, with this value.
    Held(Vec<u8>),
    /// The caller holds its quota of live keys.
    CallerFull,
}

// ---------------------------------------------------------------------------
// A small client for the store's protocol (RESP).

/// One reply from the store.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Nil,
    Int(i64),
    Bytes(Vec<u8>),
    Array(Vec<Value>),
}

/// A connection to a store.
pub struct Conn {
    conn: BufReader<TcpStream>,
}

fn encode(args: &[&[u8]]) -> Vec<u8> {
    let mut out = format!("*{}\r\n", args.len()).into_bytes();
    for a in args {
        out.extend_from_slice(format!("${}\r\n", a.len()).as_bytes());
        out.extend_from_slice(a);
        out.extend_from_slice(b"\r\n");
    }
    out
}

impl Conn {
    pub async fn connect(addr: &str, password: Option<&str>) -> io::Result<Conn> {
        let tcp = tokio::time::timeout(TIMEOUT, TcpStream::connect(addr))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "connect timed out"))??;
        let _ = tcp.set_nodelay(true);
        let mut c = Conn {
            conn: BufReader::new(tcp),
        };
        if let Some(p) = password {
            c.call(&[b"AUTH", p.as_bytes()])
                .await
                .map_err(|e| io::Error::other(format!("the store refused the password: {e}")))?;
        }
        Ok(c)
    }

    /// Sends one command and reads its reply.
    pub async fn call(&mut self, args: &[&[u8]]) -> io::Result<Value> {
        let out = encode(args);
        tokio::time::timeout(TIMEOUT, async {
            self.conn.get_mut().write_all(&out).await?;
            self.value(0).await
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "the store did not answer"))?
    }

    async fn line(&mut self) -> io::Result<String> {
        let mut line = String::new();
        let n = (&mut self.conn).take(4096).read_line(&mut line).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the store closed the connection",
            ));
        }
        if !line.ends_with('\n') {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "reply too long"));
        }
        Ok(line.trim_end().to_string())
    }

    fn value(
        &mut self,
        depth: u8,
    ) -> std::pin::Pin<Box<dyn Future<Output = io::Result<Value>> + Send + '_>> {
        Box::pin(async move {
            let bad = || io::Error::new(io::ErrorKind::InvalidData, "unexpected reply");
            let line = self.line().await?;
            let (kind, rest) = line.split_at_checked(1).ok_or_else(bad)?;
            match kind {
                "+" => Ok(Value::Bytes(rest.as_bytes().to_vec())),
                "-" => Err(io::Error::other(format!("the store said: {rest}"))),
                ":" => rest.parse().map(Value::Int).map_err(|_| bad()),
                "$" => {
                    let n: i64 = rest.parse().map_err(|_| bad())?;
                    if n < 0 {
                        return Ok(Value::Nil);
                    }
                    let n = n as usize;
                    if n > MAX_VALUE {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "value too large",
                        ));
                    }
                    let mut buf = vec![0; n + 2];
                    self.conn.read_exact(&mut buf).await?;
                    buf.truncate(n);
                    Ok(Value::Bytes(buf))
                }
                "*" => {
                    let n: i64 = rest.parse().map_err(|_| bad())?;
                    if n < 0 {
                        return Ok(Value::Nil);
                    }
                    // XREAD nests five deep: streams, entries, fields.
                    if depth > 4 || n > 100_000 {
                        return Err(bad());
                    }
                    let mut items = Vec::with_capacity(n as usize);
                    for _ in 0..n {
                        items.push(self.value(depth + 1).await?);
                    }
                    Ok(Value::Array(items))
                }
                _ => Err(bad()),
            }
        })
    }
}

// ---------------------------------------------------------------------------
// What a store holds.

fn role_str(r: SiteRole) -> &'static str {
    match r {
        SiteRole::Primary => "primary",
        SiteRole::Standby => "standby",
    }
}

/// A site's config and its place in the fleet, as kept in its store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// Goes up by one with each promotion; the higher epoch wins.
    pub epoch: u64,
    /// Goes up by one with each config change.
    pub version: u64,
    pub role: SiteRole,
    /// The site whose store this is.
    pub site: String,
    /// The gateway that wrote it.
    pub node: String,
    /// When, in Unix seconds.
    pub at: u64,
    /// The config, as TOML.
    pub config: String,
    /// Hex HMAC-SHA256 of all the above with the fleet's secret.
    pub sig: String,
}

impl State {
    pub fn tag(&self) -> String {
        format!("{}.{}.{}", self.epoch, self.version, role_str(self.role))
    }

    fn signed_bytes(&self) -> Vec<u8> {
        let mut b = format!(
            "dwarpal-cluster-v1\n{}\n{}\n{}\n{}\n{}\n{}\n",
            self.epoch,
            self.version,
            role_str(self.role),
            self.site,
            self.node,
            self.at
        )
        .into_bytes();
        b.extend_from_slice(self.config.as_bytes());
        b
    }

    fn sign(mut self, secret: &[u8]) -> State {
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
        self.sig = hex::encode(ring::hmac::sign(&key, &self.signed_bytes()));
        self
    }

    fn verify(&self, secret: &[u8]) -> bool {
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
        hex::decode(&self.sig)
            .is_ok_and(|sig| ring::hmac::verify(&key, &self.signed_bytes(), &sig).is_ok())
    }

    /// Whether this is later than `(epoch, version)`.
    fn newer_than(&self, epoch: u64, version: u64) -> bool {
        (self.epoch, self.version) > (epoch, version)
    }
}

/// One gateway's heartbeat, as the fleet view shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeReport {
    pub node: String,
    pub site: String,
    pub role: SiteRole,
    pub epoch: u64,
    pub version: u64,
    /// Whether it runs the config its site's store holds.
    pub in_sync: bool,
    /// Its last problem with the fleet, if any.
    #[serde(default)]
    pub error: String,
    /// Unix seconds of this heartbeat and of the gateway's start.
    pub seen: u64,
    pub started: u64,
    pub listen: String,
    #[serde(default)]
    pub admin_url: String,
    pub dwarpal_version: String,
    /// Requests and 5xx answers since the gateway started.
    pub requests: u64,
    pub errors_5xx: u64,
    /// Filled in when the fleet view is read: not heard from lately.
    #[serde(default)]
    pub offline: bool,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub(crate) fn host_name() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|h| {
            h.trim()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                .take(64)
                .collect::<String>()
        })
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "gateway".into())
}

// ---------------------------------------------------------------------------
// One store, with its keys.

pub(crate) struct Store {
    addr: String,
    password: Option<String>,
    prefix: String,
    conn: tokio::sync::Mutex<Option<Conn>>,
}

impl Store {
    pub(crate) fn new(addr: &str, password: Option<String>, prefix: &str) -> Store {
        Store {
            addr: addr.to_string(),
            password,
            prefix: prefix.to_string(),
            conn: tokio::sync::Mutex::new(None),
        }
    }

    fn key(&self, k: &str) -> Vec<u8> {
        format!("{}{k}", self.prefix).into_bytes()
    }

    /// One command, connecting first if needed; a failed connection is
    /// dropped so the next call opens a new one.
    async fn call(&self, args: &[&[u8]]) -> io::Result<Value> {
        let mut guard = self.conn.lock().await;
        if guard.is_none() {
            *guard = Some(Conn::connect(&self.addr, self.password.as_deref()).await?);
        }
        let r = guard.as_mut().expect("just set").call(args).await;
        if r.as_ref()
            .is_err_and(|e| !e.to_string().starts_with("the store said"))
        {
            *guard = None;
        }
        r
    }

    /// Replaces `key`'s value if it is still set.
    pub(crate) async fn replace(&self, key: &str, value: &[u8], ttl_ms: u64) -> io::Result<()> {
        let ttl = ttl_ms.max(1).to_string();
        self.call(&[b"SET", &self.key(key), value, b"PX", ttl.as_bytes(), b"XX"])
            .await
            .map(|_| ())
    }

    /// Claims an idempotency key in one atomic step: drops the caller's
    /// expired keys from `scope`'s set, answers with the key's value if it
    /// is already held, refuses when the caller holds `quota` live keys,
    /// and otherwise sets the key for `ttl_ms` and counts it.
    pub(crate) async fn claim(
        &self,
        key: &str,
        scope: &str,
        value: &[u8],
        ttl_ms: u64,
        quota: usize,
    ) -> io::Result<Claim> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
            .to_string();
        let ttl = ttl_ms.max(1).to_string();
        let quota = quota.to_string();
        let r = self
            .call(&[
                b"EVAL",
                CLAIM.as_bytes(),
                b"2",
                &self.key(key),
                &self.key(scope),
                value,
                ttl.as_bytes(),
                now.as_bytes(),
                quota.as_bytes(),
                key.as_bytes(),
            ])
            .await?;
        Ok(match r {
            Value::Bytes(b) if b == b"OK" => Claim::Claimed,
            Value::Bytes(b) => Claim::Held(b),
            Value::Int(-1) => Claim::CallerFull,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected claim reply",
                ));
            }
        })
    }

    /// Frees a claimed key and its place in the caller's count.
    pub(crate) async fn unclaim(&self, key: &str, scope: &str) -> io::Result<()> {
        self.call(&[b"DEL", &self.key(key)]).await?;
        self.call(&[b"ZREM", &self.key(scope), key.as_bytes()])
            .await
            .map(|_| ())
    }

    /// Sends one gateway's new counts for a reliability target and reads
    /// back every gateway's; see [`SLO_SYNC`]. `adds` are (minute, total,
    /// bad). Answers (is hour, at, total, bad).
    pub(crate) async fn slo_sync(
        &self,
        id: &str,
        adds: &[(u64, u64, u64)],
        keep: (u64, u64),
        from: (u64, u64),
        now: (u64, u64),
    ) -> io::Result<Vec<(bool, u64, u64, u64)>> {
        let mut args: Vec<Vec<u8>> = vec![
            b"EVAL".to_vec(),
            SLO_SYNC.as_bytes().to_vec(),
            b"1".to_vec(),
            self.key(&format!("{id}:")),
        ];
        for n in [keep.0, keep.1, from.0, from.1, now.0, now.1] {
            args.push(n.to_string().into_bytes());
        }
        for (m, t, b) in adds {
            for n in [m, t, b] {
                args.push(n.to_string().into_bytes());
            }
        }
        let refs: Vec<&[u8]> = args.iter().map(|a| a.as_slice()).collect();
        let Value::Array(items) = self.call(&refs).await? else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected reply",
            ));
        };
        let num = |v: &Value| match v {
            Value::Int(n) if *n >= 0 => Some(*n as u64),
            _ => None,
        };
        let mut out = Vec::with_capacity(items.len() / 4);
        for c in items.chunks(4) {
            match c {
                [u, a, t, b] => match (num(u), num(a), num(t), num(b)) {
                    (Some(u), Some(a), Some(t), Some(b)) => out.push((u == 1, a, t, b)),
                    _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "bad count")),
                },
                _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "bad count")),
            }
        }
        Ok(out)
    }

    /// Records a warning's change for the whole site; true when no other
    /// gateway recorded it first. See [`SLO_NOTE`].
    pub(crate) async fn slo_note(
        &self,
        key: &str,
        change: &str,
        ttl_secs: u64,
    ) -> io::Result<bool> {
        let ttl = ttl_secs.max(1).to_string();
        let r = self
            .call(&[
                b"EVAL",
                SLO_NOTE.as_bytes(),
                b"1",
                &self.key(key),
                change.as_bytes(),
                ttl.as_bytes(),
            ])
            .await?;
        Ok(r == Value::Int(1))
    }

    /// Keeps `value` under `key` for `ttl_ms` and adds a notice of it, made
    /// of `fields`, to the list `log` (trimmed to about `log_len`).
    pub(crate) async fn put_and_tell(
        &self,
        key: &str,
        value: &[u8],
        ttl_ms: u64,
        log: &str,
        log_len: usize,
        fields: &[(&str, &[u8])],
    ) -> io::Result<()> {
        let ttl = ttl_ms.max(1).to_string();
        let len = log_len.to_string();
        let (k, l) = (self.key(key), self.key(log));
        let mut args: Vec<&[u8]> = vec![
            b"EVAL",
            CACHE_PUT.as_bytes(),
            b"2",
            &k,
            &l,
            value,
            ttl.as_bytes(),
            len.as_bytes(),
        ];
        for (n, v) in fields {
            args.push(n.as_bytes());
            args.push(v);
        }
        self.call(&args).await.map(|_| ())
    }

    /// Adds a notice with no value to the list `log`.
    pub(crate) async fn tell(
        &self,
        log: &str,
        log_len: usize,
        fields: &[(&str, &[u8])],
    ) -> io::Result<()> {
        let len = log_len.to_string();
        let l = self.key(log);
        let mut args: Vec<&[u8]> = vec![b"XADD", &l, b"MAXLEN", b"~", len.as_bytes(), b"*"];
        for (n, v) in fields {
            args.push(n.as_bytes());
            args.push(v);
        }
        self.call(&args).await.map(|_| ())
    }

    /// The id of the newest notice in `log`, or `0-0` when it is empty.
    pub(crate) async fn newest(&self, log: &str) -> io::Result<String> {
        let l = self.key(log);
        match self
            .call(&[b"XREVRANGE", &l, b"+", b"-", b"COUNT", b"1"])
            .await?
        {
            Value::Array(items) => match items.first() {
                Some(Value::Array(e)) => match e.first() {
                    Some(Value::Bytes(id)) => Ok(String::from_utf8_lossy(id).into_owned()),
                    _ => Ok("0-0".into()),
                },
                _ => Ok("0-0".into()),
            },
            _ => Ok("0-0".into()),
        }
    }

    /// Notices in `log` after `after`, waiting up to `block_ms` for one.
    /// Each is its id and its fields.
    pub(crate) async fn notices(
        &self,
        log: &str,
        after: &str,
        block_ms: u64,
        count: usize,
    ) -> io::Result<Vec<(String, Vec<(String, Vec<u8>)>)>> {
        let l = self.key(log);
        let block = block_ms.to_string();
        let count = count.to_string();
        let r = self
            .call(&[
                b"XREAD",
                b"COUNT",
                count.as_bytes(),
                b"BLOCK",
                block.as_bytes(),
                b"STREAMS",
                &l,
                after.as_bytes(),
            ])
            .await?;
        let mut out = Vec::new();
        let Value::Array(streams) = r else {
            return Ok(out);
        };
        for s in streams {
            let Value::Array(s) = s else { continue };
            let Some(Value::Array(entries)) = s.get(1) else {
                continue;
            };
            for e in entries {
                let Value::Array(e) = e else { continue };
                let (Some(Value::Bytes(id)), Some(Value::Array(f))) = (e.first(), e.get(1)) else {
                    continue;
                };
                let fields = f
                    .chunks(2)
                    .filter_map(|p| match p {
                        [Value::Bytes(n), Value::Bytes(v)] => {
                            Some((String::from_utf8_lossy(n).into_owned(), v.clone()))
                        }
                        _ => None,
                    })
                    .collect();
                out.push((String::from_utf8_lossy(id).into_owned(), fields));
            }
        }
        Ok(out)
    }

    /// The values of `keys`, `None` for each that is gone.
    pub(crate) async fn get_many(&self, keys: &[String]) -> io::Result<Vec<Option<Vec<u8>>>> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let full: Vec<Vec<u8>> = keys.iter().map(|k| self.key(k)).collect();
        let mut args: Vec<&[u8]> = vec![b"MGET"];
        args.extend(full.iter().map(|k| k.as_slice()));
        match self.call(&args).await? {
            Value::Array(items) => Ok(items
                .into_iter()
                .map(|v| match v {
                    Value::Bytes(b) => Some(b),
                    _ => None,
                })
                .collect()),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected reply",
            )),
        }
    }

    async fn tag(&self) -> io::Result<Option<String>> {
        match self.call(&[b"GET", &self.key("tag")]).await? {
            Value::Bytes(b) => Ok(Some(String::from_utf8_lossy(&b).into_owned())),
            _ => Ok(None),
        }
    }

    async fn state(&self) -> io::Result<Option<State>> {
        match self.call(&[b"GET", &self.key("state")]).await? {
            Value::Bytes(b) => serde_json::from_slice(&b)
                .map(Some)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("bad state: {e}"))),
            _ => Ok(None),
        }
    }

    /// Writes `st` if the store's tag is still `expected` ("" for an
    /// empty store). Returns whether it was written.
    async fn put(&self, expected: &str, st: &State) -> io::Result<bool> {
        let json = serde_json::to_vec(st).map_err(io::Error::other)?;
        let r = self
            .call(&[
                b"EVAL",
                CAS.as_bytes(),
                b"2",
                &self.key("tag"),
                &self.key("state"),
                expected.as_bytes(),
                st.tag().as_bytes(),
                &json,
            ])
            .await?;
        Ok(r == Value::Int(1))
    }

    async fn beat(&self, r: &NodeReport) -> io::Result<()> {
        let json = serde_json::to_vec(r).map_err(io::Error::other)?;
        self.call(&[b"HSET", &self.key("nodes"), r.node.as_bytes(), &json])
            .await
            .map(|_| ())
    }

    /// Every gateway's last heartbeat; ones gone a day are removed.
    async fn nodes(&self) -> io::Result<Vec<NodeReport>> {
        let Value::Array(items) = self.call(&[b"HGETALL", &self.key("nodes")]).await? else {
            return Ok(Vec::new());
        };
        let now = unix_now();
        let mut out = Vec::new();
        for pair in items.chunks(2) {
            let [Value::Bytes(name), Value::Bytes(v)] = pair else {
                continue;
            };
            match serde_json::from_slice::<NodeReport>(v) {
                Ok(mut r) if now.saturating_sub(r.seen) < FORGET_SECS => {
                    r.offline = now.saturating_sub(r.seen) > OFFLINE_SECS;
                    out.push(r);
                }
                _ => {
                    let _ = self.call(&[b"HDEL", &self.key("nodes"), name]).await;
                }
            }
        }
        out.sort_by(|a, b| a.node.cmp(&b.node));
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// This gateway's view of the fleet.

/// The other site, as last seen.
#[derive(Debug, Clone, Default, Serialize)]
pub struct PeerView {
    pub site: String,
    pub reachable: bool,
    pub role: Option<SiteRole>,
    pub epoch: u64,
    pub version: u64,
    pub error: String,
}

/// What `GET /api/cluster` shows.
#[derive(Debug, Clone, Serialize)]
pub struct View {
    pub node: String,
    pub site: String,
    /// This site's role, as its store says (or as configured, until the
    /// store has been read).
    pub role: SiteRole,
    pub epoch: u64,
    pub version: u64,
    /// The store's tag last read.
    pub tag: String,
    /// Epoch and version of the config this gateway runs.
    pub applied: (u64, u64),
    pub in_sync: bool,
    pub store_ok: bool,
    pub error: String,
    pub peer: Option<PeerView>,
    pub nodes: Vec<NodeReport>,
    pub checked: u64,
}

pub struct Cluster {
    pub cfg: ClusterConfig,
    node: String,
    secret: Vec<u8>,
    own: Store,
    peer: Option<Store>,
    started: u64,
    view: Mutex<View>,
    /// Peer tag last copied into this site's store.
    copied: Mutex<String>,
}

/// Reads `[cluster]`'s secret and passwords from the environment, or
/// from where `[secrets.env]` says.
pub fn from_config(c: &ClusterConfig) -> Result<Cluster, String> {
    let secret = crate::secrets::var(&c.secret_env)
        .ok_or_else(|| format!("cluster.secret_env: variable {} is not set", c.secret_env))?;
    let env = |name: &str| -> Result<Option<String>, String> {
        if name.is_empty() {
            return Ok(None);
        }
        crate::secrets::var(name)
            .map(Some)
            .ok_or_else(|| format!("variable {name} is not set"))
    };
    Cluster::new(
        c,
        secret.into_bytes(),
        env(&c.password_env)?,
        env(&c.peer_password_env)?,
    )
}

impl Cluster {
    pub fn new(
        c: &ClusterConfig,
        secret: Vec<u8>,
        password: Option<String>,
        peer_password: Option<String>,
    ) -> Result<Cluster, String> {
        if secret.len() < 32 {
            return Err(format!(
                "cluster.secret_env: {} must hold 32 bytes or more (make one with `dwarpal new-key`)",
                c.secret_env
            ));
        }
        let node = if c.node.is_empty() {
            host_name()
        } else {
            c.node.clone()
        };
        let view = View {
            node: node.clone(),
            site: c.site.clone(),
            role: c.role,
            epoch: 0,
            version: 0,
            tag: String::new(),
            applied: (0, 0),
            in_sync: false,
            store_ok: false,
            error: String::new(),
            peer: (!c.peer_store.is_empty()).then(PeerView::default),
            nodes: Vec::new(),
            checked: 0,
        };
        Ok(Cluster {
            own: Store::new(&c.store, password, &c.key_prefix),
            peer: (!c.peer_store.is_empty())
                .then(|| Store::new(&c.peer_store, peer_password, &c.key_prefix)),
            cfg: c.clone(),
            node,
            secret,
            started: unix_now(),
            view: Mutex::new(view),
            copied: Mutex::new(String::new()),
        })
    }

    /// HMAC-SHA256 of `data` with the fleet's secret, for what gateways
    /// pass each other through the store.
    pub(crate) fn seal(&self, data: &[u8]) -> Vec<u8> {
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &self.secret);
        ring::hmac::sign(&key, data).as_ref().to_vec()
    }

    /// Whether `tag` is [`Cluster::seal`] of `data`.
    pub(crate) fn sealed(&self, data: &[u8], tag: &[u8]) -> bool {
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &self.secret);
        ring::hmac::verify(&key, data, tag).is_ok()
    }

    pub fn node(&self) -> &str {
        &self.node
    }

    /// Connections to this site's store for idempotency keys, apart from
    /// the config sync's own.
    pub(crate) fn key_stores(&self, n: usize) -> Vec<Store> {
        (0..n).map(|_| self.store_for("idem:")).collect()
    }

    /// A new connection to this site's store, for keys that start with
    /// `part` after the fleet's prefix.
    pub(crate) fn store_for(&self, part: &str) -> Store {
        Store::new(
            &self.cfg.store,
            self.own.password.clone(),
            &format!("{}{part}", self.cfg.key_prefix),
        )
    }

    pub fn view(&self) -> View {
        self.view.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn with_view<T>(&self, f: impl FnOnce(&mut View) -> T) -> T {
        f(&mut self.view.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn role(&self) -> SiteRole {
        self.with_view(|v| v.role)
    }

    /// Refuses a change on a standby site.
    pub fn may_change(&self) -> Result<(), ApplyError> {
        let v = self.view();
        if v.checked == 0 {
            return Err(ApplyError::Cluster(
                503,
                "cluster_joining",
                "this gateway is still joining its fleet; try again in a few seconds".into(),
            ));
        }
        if v.role == SiteRole::Standby {
            let primary = v
                .peer
                .as_ref()
                .map(|p| p.site.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "the primary site".into());
            return Err(ApplyError::Cluster(
                409,
                "standby_read_only",
                format!(
                    "site '{}' is a standby and follows {primary}'s config; make the change \
                     there, or promote this site if {primary} is lost",
                    v.site
                ),
            ));
        }
        Ok(())
    }

    fn signed(
        &self,
        epoch: u64,
        version: u64,
        role: SiteRole,
        site: &str,
        config: String,
    ) -> State {
        State {
            epoch,
            version,
            role,
            site: site.to_string(),
            node: self.node.clone(),
            at: unix_now(),
            config,
            sig: String::new(),
        }
        .sign(&self.secret)
    }

    /// Writes a change made on this gateway to the site's store, before it
    /// goes live. Called under the config write lock.
    pub async fn publish(&self, cfg: &Config) -> Result<(), ApplyError> {
        let text = cfg.to_toml()?;
        let v = self.view();
        let store_down = |e: io::Error| {
            ApplyError::Cluster(
                503,
                "cluster_store_unreachable",
                format!(
                    "the site's store at {} can't be reached ({e}), so the change was not \
                     made: it would reach this gateway only",
                    self.cfg.store
                ),
            )
        };
        let tag = self
            .own
            .tag()
            .await
            .map_err(store_down)?
            .unwrap_or_default();
        // A store emptied (or new) while this gateway ran starts over.
        let (epoch, version, expected) = if tag.is_empty() {
            (v.epoch.max(1), 0, String::new())
        } else {
            (v.epoch, v.version, v.tag.clone())
        };
        if !tag.is_empty() && tag != v.tag {
            return Err(ApplyError::Cluster(
                409,
                "cluster_changed",
                "another gateway changed the config a moment ago; this one picks it up within \
                 seconds, then try again"
                    .into(),
            ));
        }
        let st = self.signed(epoch, version + 1, SiteRole::Primary, &self.cfg.site, text);
        if !self.own.put(&expected, &st).await.map_err(store_down)? {
            return Err(ApplyError::Cluster(
                409,
                "cluster_changed",
                "another gateway changed the config a moment ago; try again".into(),
            ));
        }
        self.with_view(|v| {
            v.epoch = st.epoch;
            v.version = st.version;
            v.tag = st.tag();
            v.applied = (st.epoch, st.version);
            v.role = SiteRole::Primary;
            v.in_sync = true;
            v.error.clear();
        });
        Ok(())
    }

    /// Checks a state read from a store and parses its config.
    fn open(&self, st: &State) -> Result<Config, String> {
        if !st.verify(&self.secret) {
            return Err(format!(
                "the config in site '{}''s store has a bad signature (written without the \
                 fleet's secret?); it is not applied",
                st.site
            ));
        }
        Config::from_toml(&st.config)
            .map_err(|e| format!("the fleet's config is not valid here: {}", e.0))
    }

    /// One round: follow the primary site if this is a standby, step down
    /// if the other site was promoted, pick up a new config from this
    /// site's store, and report this gateway's heartbeat.
    pub async fn sync(&self, shared: &Shared) {
        if self.peer.is_some() {
            self.sync_peer().await;
        }
        let own = self.sync_own(shared).await;
        self.with_view(|v| {
            v.store_ok = own.is_ok();
            match &own {
                Err(e) => v.error = e.clone(),
                Ok(()) if v.in_sync => v.error.clear(),
                Ok(()) => {}
            }
        });
        self.beat(shared).await;
    }

    async fn sync_peer(&self) {
        let Some(peer) = &self.peer else { return };
        let read = async {
            let tag = peer.tag().await?;
            let st = match tag {
                Some(_) => peer.state().await?,
                None => None,
            };
            Ok::<_, io::Error>(st)
        }
        .await;
        let st = match read {
            Ok(st) => st,
            Err(e) => {
                self.with_view(|v| {
                    if let Some(p) = &mut v.peer {
                        p.reachable = false;
                        p.error = e.to_string();
                    }
                });
                return;
            }
        };
        self.with_view(|v| {
            if let Some(p) = &mut v.peer {
                p.reachable = true;
                p.error.clear();
                if let Some(st) = &st {
                    p.site = st.site.clone();
                    p.role = Some(st.role);
                    p.epoch = st.epoch;
                    p.version = st.version;
                } else {
                    p.role = None;
                }
            }
        });
        let Some(st) = st else { return };
        if st.role != SiteRole::Primary {
            return;
        }
        let v = self.view();
        if !st.verify(&self.secret) {
            self.with_view(|v| {
                if let Some(p) = &mut v.peer {
                    p.error = "its config has a bad signature; not followed".into();
                }
            });
            return;
        }
        match v.role {
            SiteRole::Primary if st.epoch > v.epoch && v.epoch > 0 => {
                // The other site was promoted while this one was away.
                let Ok(Some(mine)) = self.own.state().await else {
                    return;
                };
                if mine.role != SiteRole::Primary || mine.epoch >= st.epoch {
                    return;
                }
                let down = self.signed(
                    st.epoch,
                    mine.version,
                    SiteRole::Standby,
                    &self.cfg.site,
                    mine.config.clone(),
                );
                if self.own.put(&mine.tag(), &down).await.unwrap_or(false) {
                    log::warn!(
                        "cluster: site '{}' was promoted (epoch {}); site '{}' steps down to standby and follows it",
                        st.site,
                        st.epoch,
                        self.cfg.site
                    );
                }
            }
            SiteRole::Standby => {
                if *self.copied.lock().unwrap_or_else(|e| e.into_inner()) == st.tag() {
                    return;
                }
                let Ok(mine) = self.own.state().await else {
                    return;
                };
                let expected = mine.as_ref().map(State::tag).unwrap_or_default();
                if mine.as_ref().is_some_and(|m| {
                    m.role == SiteRole::Primary || !st.newer_than(m.epoch, m.version)
                }) {
                    *self.copied.lock().unwrap_or_else(|e| e.into_inner()) = st.tag();
                    return;
                }
                let copy = self.signed(
                    st.epoch,
                    st.version,
                    SiteRole::Standby,
                    &self.cfg.site,
                    st.config.clone(),
                );
                // If another gateway of this site copied it first, this
                // write is refused, which is just as good.
                let _ = self.own.put(&expected, &copy).await;
                *self.copied.lock().unwrap_or_else(|e| e.into_inner()) = st.tag();
            }
            _ => {}
        }
    }

    async fn sync_own(&self, shared: &Shared) -> Result<(), String> {
        let at = |e: io::Error| {
            format!(
                "the site's store at {} can't be reached: {e}",
                self.cfg.store
            )
        };
        let tag = self.own.tag().await.map_err(at)?;
        let Some(tag) = tag else {
            if self.cfg.role == SiteRole::Primary && self.view().epoch == 0 {
                // A new fleet: this gateway's config becomes the first.
                let text = shared.current().cfg.to_toml().map_err(|e| e.0)?;
                let st = self.signed(1, 1, SiteRole::Primary, &self.cfg.site, text);
                if self.own.put("", &st).await.map_err(at)? {
                    log::warn!(
                        "cluster: site '{}' store was empty; it now holds this gateway's config",
                        self.cfg.site
                    );
                    self.with_view(|v| {
                        v.role = SiteRole::Primary;
                        v.epoch = 1;
                        v.version = 1;
                        v.tag = st.tag();
                        v.applied = (1, 1);
                        v.in_sync = true;
                    });
                }
            }
            return Ok(());
        };
        let v = self.view();
        if tag == v.tag && v.in_sync {
            return Ok(());
        }
        let Some(st) = self.own.state().await.map_err(at)? else {
            return Ok(());
        };
        let cfg = match self.open(&st) {
            Ok(c) => c,
            Err(e) => {
                self.with_view(|v| {
                    v.tag = st.tag();
                    v.in_sync = false;
                });
                return Err(e);
            }
        };
        let current = shared.current();
        let merged = cfg.with_local_parts(&current.cfg);
        let mut problem = String::new();
        if merged != current.cfg {
            let (e, ver) = (st.epoch, st.version);
            let r = shared
                .apply_from_fleet(merged, || {
                    let a = self.view().applied;
                    (e, ver) >= a
                })
                .await;
            match r {
                Ok(_) => {}
                // Live, but the file was edited by hand: say so.
                Err(ApplyError::FileChanged(m)) => problem = m,
                Err(e) => {
                    self.with_view(|v| {
                        v.tag = st.tag();
                        v.role = st.role;
                        v.epoch = st.epoch;
                        v.version = st.version;
                        v.in_sync = false;
                    });
                    return Err(format!(
                        "cannot run the fleet's config version {}: {e}",
                        st.version
                    ));
                }
            }
            log::warn!(
                "cluster: now running config version {} (epoch {}) from {}",
                st.version,
                st.epoch,
                st.node
            );
        }
        self.with_view(|v| {
            v.tag = st.tag();
            v.role = st.role;
            v.epoch = st.epoch;
            v.version = st.version;
            v.applied = (st.epoch, st.version);
            v.in_sync = true;
            v.error = problem;
        });
        Ok(())
    }

    fn report(&self, shared: &Shared) -> NodeReport {
        let v = self.view();
        let snap = shared.stats.snapshot();
        let rt = shared.current();
        NodeReport {
            node: self.node.clone(),
            site: self.cfg.site.clone(),
            role: v.role,
            epoch: v.applied.0,
            version: v.applied.1,
            in_sync: v.in_sync,
            error: v.error.clone(),
            seen: unix_now(),
            started: self.started,
            listen: rt.cfg.server.listen.clone(),
            admin_url: self.cfg.admin_url.clone(),
            dwarpal_version: env!("CARGO_PKG_VERSION").into(),
            requests: snap.total_requests,
            errors_5xx: snap.routes.iter().map(|r| r.status_5xx).sum(),
            offline: false,
        }
    }

    async fn beat(&self, shared: &Shared) {
        let me = self.report(shared);
        let _ = self.own.beat(&me).await;
        let mut nodes = self.own.nodes().await.unwrap_or_default();
        if let Some(p) = &self.peer
            && self.view().peer.is_some_and(|p| p.reachable)
        {
            nodes.extend(p.nodes().await.unwrap_or_default());
        }
        if !nodes.iter().any(|n| n.node == me.node && n.site == me.site) {
            nodes.push(me);
        }
        nodes.sort_by(|a, b| (&a.site, &a.node).cmp(&(&b.site, &b.node)));
        self.with_view(|v| {
            v.nodes = nodes;
            v.checked = unix_now();
        });
    }

    /// Makes this site the primary: for a switch-over, or when the primary
    /// site is lost. Takes the latest config the old primary still has, if
    /// it can be reached, then marks it standby.
    pub async fn promote(&self) -> Result<serde_json::Value, String> {
        let at = |e: io::Error| {
            format!(
                "this site's store at {} can't be reached: {e}",
                self.cfg.store
            )
        };
        let mine = self.own.state().await.map_err(at)?;
        let Some(mine) = mine else {
            return Err("this site's store holds no config yet; it can't take over".into());
        };
        if mine.role == SiteRole::Primary {
            return Err(format!("site '{}' is already the primary", self.cfg.site));
        }
        if !mine.verify(&self.secret) {
            return Err("this site's store holds a config with a bad signature".into());
        }
        let peer = match &self.peer {
            Some(p) => p
                .state()
                .await
                .ok()
                .flatten()
                .filter(|s| s.verify(&self.secret)),
            None => None,
        };
        // The newest config either site has.
        let latest = match &peer {
            Some(p) if p.newer_than(mine.epoch, mine.version) || p.version > mine.version => p,
            _ => &mine,
        };
        let epoch = mine.epoch.max(peer.as_ref().map_or(0, |p| p.epoch)) + 1;
        let version = mine.version.max(peer.as_ref().map_or(0, |p| p.version));
        let up = self.signed(
            epoch,
            version,
            SiteRole::Primary,
            &self.cfg.site,
            latest.config.clone(),
        );
        if !self.own.put(&mine.tag(), &up).await.map_err(at)? {
            return Err("this site's store changed meanwhile; try again".into());
        }
        let mut old_demoted = false;
        let mut old_site = String::new();
        if let (Some(store), Some(p)) = (&self.peer, &peer) {
            old_site = p.site.clone();
            if p.role == SiteRole::Primary {
                let down = self.signed(
                    epoch,
                    p.version,
                    SiteRole::Standby,
                    &p.site,
                    p.config.clone(),
                );
                old_demoted = store.put(&p.tag(), &down).await.unwrap_or(false);
            }
        }
        log::warn!(
            "cluster: site '{}' promoted to primary (epoch {epoch}) by {}",
            self.cfg.site,
            self.node
        );
        self.with_view(|v| {
            v.role = SiteRole::Primary;
            v.tag.clear();
            v.in_sync = false;
        });
        Ok(serde_json::json!({
            "site": self.cfg.site,
            "role": "primary",
            "epoch": epoch,
            "version": version,
            "old_primary": old_site,
            "old_primary_demoted": old_demoted,
            "note": if old_demoted {
                "the other site now follows this one".to_string()
            } else if self.peer.is_some() {
                "the other site could not be reached; its gateways step down by themselves when they next reach this site's store".to_string()
            } else {
                "no peer_store is set".to_string()
            },
        }))
    }

    /// The site's store as it is now, for `dwarpal cluster status`.
    pub async fn status(&self) -> serde_json::Value {
        let own = self.own.state().await;
        let peer = match &self.peer {
            Some(p) => Some(p.state().await),
            None => None,
        };
        let show = |r: &io::Result<Option<State>>| match r {
            Ok(Some(s)) => serde_json::json!({
                "site": s.site, "role": s.role, "epoch": s.epoch, "version": s.version,
                "written_by": s.node, "at": s.at, "signature_ok": s.verify(&self.secret),
            }),
            Ok(None) => serde_json::json!({ "empty": true }),
            Err(e) => serde_json::json!({ "unreachable": e.to_string() }),
        };
        let nodes = self.own.nodes().await.unwrap_or_default();
        serde_json::json!({
            "site": self.cfg.site,
            "store": show(&own),
            "peer_store": peer.as_ref().map(show),
            "nodes": nodes,
        })
    }
}

/// The config a gateway should start with: its file merged with the site
/// store's config, when the store holds a good one. `None` when it can't
/// be read; the gateway then starts from its file and catches up later.
///
/// Run it on a runtime of its own before the gateway starts: the connection
/// it opens is closed again, as it belongs to that runtime.
pub async fn startup_config(c: &Cluster, local: &Config) -> Result<Option<Config>, String> {
    let read = c.own.state().await;
    *c.own.conn.lock().await = None;
    let Some(st) = read.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let cfg = c.open(&st)?;
    c.with_view(|v| {
        v.role = st.role;
        v.epoch = st.epoch;
        v.version = st.version;
        v.tag = st.tag();
        v.applied = (st.epoch, st.version);
        v.in_sync = true;
        v.store_ok = true;
    });
    Ok(Some(cfg.with_local_parts(local)))
}

/// Background service: one [`Cluster::sync`] every `sync_secs`.
pub struct ClusterSync {
    pub shared: Arc<Shared>,
}

#[async_trait]
impl BackgroundService for ClusterSync {
    async fn start(&self, mut shutdown: ShutdownWatch) {
        let Some(c) = self.shared.cluster().cloned() else {
            return;
        };
        let every = Duration::from_secs(c.cfg.sync_secs);
        let mut last_error = String::new();
        loop {
            c.sync(&self.shared).await;
            let e = c.view().error;
            if e != last_error {
                if e.is_empty() {
                    log::warn!("cluster: back in sync");
                } else {
                    log::warn!("cluster: {e}");
                }
                last_error = e;
            }
            tokio::select! {
                _ = shutdown.changed() => return,
                _ = tokio::time::sleep(every) => {}
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::runtime::Runtime;
    use std::collections::HashMap;

    /// A real Redis server on a free port, for tests of the Lua scripts
    /// and streams, or `None` (the test then passes without running) when
    /// `redis-server` isn't installed. CI's fleet job installs it. The
    /// server stops when the returned guard is dropped.
    pub fn redis_server() -> Option<(String, RedisGuard)> {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .ok()?
            .local_addr()
            .ok()?
            .port();
        let child = std::process::Command::new("redis-server")
            .args([
                "--port",
                &port.to_string(),
                "--bind",
                "127.0.0.1",
                "--save",
                "",
            ])
            .args(["--appendonly", "no"])
            .stdout(std::process::Stdio::null())
            .spawn();
        let Ok(child) = child else {
            eprintln!("redis-server is not installed; skipping");
            return None;
        };
        let addr = format!("127.0.0.1:{port}");
        for _ in 0..100 {
            if std::net::TcpStream::connect(&addr).is_ok() {
                return Some((addr, RedisGuard(child)));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("redis-server did not start");
    }

    pub struct RedisGuard(std::process::Child);

    impl Drop for RedisGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[tokio::test]
    async fn fleet_notices_and_values_round_trip() {
        let Some((addr, _guard)) = redis_server() else {
            return;
        };
        let s = Store::new(&addr, None, "t:");
        assert_eq!(s.newest("log").await.unwrap(), "0-0");
        s.put_and_tell("e:1", b"one", 60_000, "log", 100, &[("k", b"1")])
            .await
            .unwrap();
        let first = s.newest("log").await.unwrap();
        s.tell("log", 100, &[("p", b"r")]).await.unwrap();
        let all = s.notices("log", "0-0", 10, 10).await.unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].0, first);
        assert_eq!(all[0].1, vec![("k".to_string(), b"1".to_vec())]);
        let after = s.notices("log", &first, 10, 10).await.unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(
            s.get_many(&["e:1".into(), "e:2".into()]).await.unwrap(),
            vec![Some(b"one".to_vec()), None]
        );
        // Nothing new: the read waits its block time and finds none.
        let last = &all[1].0;
        assert!(s.notices("log", last, 50, 10).await.unwrap().is_empty());
    }

    /// An in-memory store that speaks enough of the protocol for this
    /// module: GET, SET, HSET, HGETALL, HDEL, AUTH and the CAS script.
    pub async fn fake_store() -> (
        String,
        Arc<Mutex<HashMap<Vec<u8>, Vec<u8>>>>,
        Arc<std::sync::atomic::AtomicBool>,
    ) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let data: Arc<Mutex<HashMap<Vec<u8>, Vec<u8>>>> = Arc::default();
        type Hashes = HashMap<Vec<u8>, Vec<(Vec<u8>, Vec<u8>)>>;
        let hashes: Arc<Mutex<Hashes>> = Arc::default();
        let down = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (d, dn) = (Arc::clone(&data), Arc::clone(&down));
        tokio::spawn(async move {
            loop {
                let (s, _) = l.accept().await.unwrap();
                let (data, hashes, down) = (Arc::clone(&d), Arc::clone(&hashes), Arc::clone(&dn));
                tokio::spawn(async move {
                    let mut s = BufReader::new(s);
                    loop {
                        let mut line = String::new();
                        if s.read_line(&mut line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let n: usize = line.trim()[1..].parse().unwrap();
                        let mut args = Vec::new();
                        for _ in 0..n {
                            let mut l = String::new();
                            s.read_line(&mut l).await.unwrap();
                            let len: usize = l.trim()[1..].parse().unwrap();
                            let mut b = vec![0; len + 2];
                            s.read_exact(&mut b).await.unwrap();
                            b.truncate(len);
                            args.push(b);
                        }
                        if down.load(std::sync::atomic::Ordering::SeqCst) {
                            return;
                        }
                        let bulk = |v: Option<&Vec<u8>>| match v {
                            Some(v) => {
                                let mut o = format!("${}\r\n", v.len()).into_bytes();
                                o.extend_from_slice(v);
                                o.extend_from_slice(b"\r\n");
                                o
                            }
                            None => b"$-1\r\n".to_vec(),
                        };
                        let out = match args[0].as_slice() {
                            b"AUTH" => b"+OK\r\n".to_vec(),
                            b"GET" => bulk(data.lock().unwrap().get(&args[1])),
                            b"SET" => {
                                let mut d = data.lock().unwrap();
                                let has = d.contains_key(&args[1]);
                                let nx = args.iter().any(|a| a == b"NX");
                                let xx = args.iter().any(|a| a == b"XX");
                                if (nx && has) || (xx && !has) {
                                    b"$-1\r\n".to_vec()
                                } else {
                                    d.insert(args[1].clone(), args[2].clone());
                                    b"+OK\r\n".to_vec()
                                }
                            }
                            b"DEL" => {
                                data.lock().unwrap().remove(&args[1]);
                                b":1\r\n".to_vec()
                            }
                            b"EVAL" if args[1].windows(5).any(|w| w == b"ZCARD") => {
                                // The claim script; scores are ignored,
                                // as tests run well within the TTL.
                                let mut d = data.lock().unwrap();
                                let mut h = hashes.lock().unwrap();
                                let set = h.entry(args[4].clone()).or_default();
                                let quota: usize =
                                    String::from_utf8_lossy(&args[8]).parse().unwrap();
                                if let Some(v) = d.get(&args[3]) {
                                    bulk(Some(v))
                                } else if set.len() >= quota {
                                    b":-1\r\n".to_vec()
                                } else {
                                    d.insert(args[3].clone(), args[5].clone());
                                    set.push((args[9].clone(), Vec::new()));
                                    b"$2\r\nOK\r\n".to_vec()
                                }
                            }
                            b"ZREM" => {
                                if let Some(e) = hashes.lock().unwrap().get_mut(&args[1]) {
                                    e.retain(|(k, _)| *k != args[2]);
                                }
                                b":1\r\n".to_vec()
                            }
                            b"EVAL" => {
                                let mut d = data.lock().unwrap();
                                let cur = d.get(&args[3]).cloned().unwrap_or_default();
                                if cur == args[5] {
                                    d.insert(args[4].clone(), args[7].clone());
                                    d.insert(args[3].clone(), args[6].clone());
                                    b":1\r\n".to_vec()
                                } else {
                                    b":0\r\n".to_vec()
                                }
                            }
                            b"HSET" => {
                                let mut h = hashes.lock().unwrap();
                                let e = h.entry(args[1].clone()).or_default();
                                e.retain(|(k, _)| *k != args[2]);
                                e.push((args[2].clone(), args[3].clone()));
                                b":1\r\n".to_vec()
                            }
                            b"HDEL" => {
                                if let Some(e) = hashes.lock().unwrap().get_mut(&args[1]) {
                                    e.retain(|(k, _)| *k != args[2]);
                                }
                                b":1\r\n".to_vec()
                            }
                            b"HGETALL" => {
                                let h = hashes.lock().unwrap();
                                let e = h.get(&args[1]).cloned().unwrap_or_default();
                                let mut o = format!("*{}\r\n", e.len() * 2).into_bytes();
                                for (k, v) in &e {
                                    o.extend(bulk(Some(k)));
                                    o.extend(bulk(Some(v)));
                                }
                                o
                            }
                            _ => b"-ERR unknown\r\n".to_vec(),
                        };
                        if s.get_mut().write_all(&out).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (addr, data, down)
    }

    const SECRET: &[u8] = b"0123456789abcdef0123456789abcdef";

    fn config(listen: &str, cluster: &str) -> Config {
        Config::from_toml(&format!(
            "[server]\nlisten = \"{listen}\"\n\n[[upstream]]\nname = \"a\"\ntargets = [\"127.0.0.1:1\"]\n\
             health_check_interval_secs = 0\n\n[[route]]\nname = \"r\"\npath_prefix = \"/\"\n\
             upstream = \"a\"\n\n[cluster]\nsecret_env = \"X\"\n{cluster}"
        ))
        .unwrap()
    }

    /// One gateway in a site: its shared state with the cluster set.
    pub fn gateway(listen: &str, cluster: &str) -> Arc<Shared> {
        let cfg = config(listen, cluster);
        let c = Cluster::new(cfg.cluster.as_ref().unwrap(), SECRET.to_vec(), None, None).unwrap();
        let shared = Arc::new(Shared::new(Runtime::build(cfg).unwrap(), None));
        shared.set_cluster(Arc::new(c));
        shared
    }

    async fn sync(g: &Shared) {
        g.cluster().unwrap().sync(g).await;
    }

    async fn add_route(g: &Shared, name: &str) -> Result<(), ApplyError> {
        let name = name.to_string();
        g.apply(move |c| {
            let mut r = c.routes[0].clone();
            r.name = name.clone();
            r.path_prefix = format!("/{name}");
            c.routes.push(r);
            Ok(())
        })
        .await
        .map(|_| ())
    }

    fn routes(g: &Shared) -> Vec<String> {
        g.current()
            .cfg
            .routes
            .iter()
            .map(|r| r.name.clone())
            .collect()
    }

    #[test]
    fn signatures_cover_everything() {
        let st = State {
            epoch: 1,
            version: 2,
            role: SiteRole::Primary,
            site: "a".into(),
            node: "n".into(),
            at: 5,
            config: "x".into(),
            sig: String::new(),
        }
        .sign(SECRET);
        assert!(st.verify(SECRET));
        assert!(!st.verify(b"another secret, 32 bytes or more!!"));
        for bad in [
            State {
                config: "y".into(),
                ..st.clone()
            },
            State {
                epoch: 9,
                ..st.clone()
            },
            State {
                role: SiteRole::Standby,
                ..st.clone()
            },
            State {
                site: "b".into(),
                ..st.clone()
            },
        ] {
            assert!(!bad.verify(SECRET));
        }
        assert_eq!(st.tag(), "1.2.primary");
    }

    #[test]
    fn local_parts_stay_local() {
        let a = config(
            "127.0.0.1:8001",
            "site = \"a\"\nstore = \"s:1\"\nnode = \"one\"",
        );
        let mut b = config(
            "127.0.0.1:8002",
            "site = \"a\"\nstore = \"s:1\"\nnode = \"two\"",
        );
        b.routes[0].path_prefix = "/changed".into();
        let merged = b.with_local_parts(&a);
        assert_eq!(merged.server.listen, "127.0.0.1:8001");
        assert_eq!(merged.cluster.as_ref().unwrap().node, "one");
        assert_eq!(merged.routes[0].path_prefix, "/changed");
    }

    #[tokio::test]
    async fn gateways_of_a_site_share_changes() {
        let (store, data, _) = fake_store().await;
        let c = format!("site = \"a\"\nstore = \"{store}\"");
        let one = gateway("127.0.0.1:8001", &format!("{c}\nnode = \"one\""));
        let two = gateway("127.0.0.1:8002", &format!("{c}\nnode = \"two\""));
        // The first gateway to find the store empty fills it.
        sync(&one).await;
        sync(&two).await;
        assert!(
            data.lock()
                .unwrap()
                .contains_key(b"dwarpal:cluster:state".as_slice())
        );
        add_route(&one, "orders").await.unwrap();
        assert_eq!(routes(&one), ["r", "orders"]);
        sync(&two).await;
        assert_eq!(routes(&two), ["r", "orders"]);
        // Each keeps its own listen address.
        assert_eq!(two.current().cfg.server.listen, "127.0.0.1:8002");
        // A change from a gateway that hasn't caught up is refused.
        add_route(&one, "users").await.unwrap();
        let e = add_route(&two, "late").await.unwrap_err();
        assert!(
            matches!(e, ApplyError::Cluster(409, "cluster_changed", _)),
            "{e:?}"
        );
        sync(&two).await;
        add_route(&two, "late").await.unwrap();
        sync(&one).await;
        assert_eq!(routes(&one), ["r", "orders", "users", "late"]);
        let v = one.cluster().unwrap().view();
        assert_eq!(v.nodes.len(), 2);
        assert!(v.in_sync && v.nodes.iter().all(|n| n.in_sync));
    }

    #[tokio::test]
    async fn a_forged_config_is_never_applied() {
        let (store, data, _) = fake_store().await;
        let g = gateway(
            "127.0.0.1:8001",
            &format!("site = \"a\"\nstore = \"{store}\""),
        );
        sync(&g).await;
        let mut st: State =
            serde_json::from_slice(&data.lock().unwrap()[b"dwarpal:cluster:state".as_slice()])
                .unwrap();
        st.config = st
            .config
            .replace("path_prefix = \"/\"", "path_prefix = \"/evil\"");
        st.version += 1;
        {
            let mut d = data.lock().unwrap();
            d.insert(
                b"dwarpal:cluster:state".to_vec(),
                serde_json::to_vec(&st).unwrap(),
            );
            d.insert(b"dwarpal:cluster:tag".to_vec(), st.tag().into_bytes());
        }
        sync(&g).await;
        assert_eq!(g.current().cfg.routes[0].path_prefix, "/");
        assert!(g.cluster().unwrap().view().error.contains("bad signature"));
    }

    #[tokio::test]
    async fn standby_follows_takes_over_and_the_old_primary_steps_down() {
        let (main_store, _, main_down) = fake_store().await;
        let (dr_store, _, _) = fake_store().await;
        let primary = gateway(
            "127.0.0.1:8001",
            &format!("site = \"main\"\nstore = \"{main_store}\"\npeer_store = \"{dr_store}\""),
        );
        let standby = gateway(
            "127.0.0.1:9001",
            &format!(
                "site = \"dr\"\nstore = \"{dr_store}\"\npeer_store = \"{main_store}\"\nrole = \"standby\""
            ),
        );
        sync(&primary).await;
        add_route(&primary, "orders").await.unwrap();
        sync(&standby).await;
        assert_eq!(routes(&standby), ["r", "orders"]);
        assert_eq!(standby.current().cfg.server.listen, "127.0.0.1:9001");
        let e = add_route(&standby, "nope").await.unwrap_err();
        assert!(
            matches!(e, ApplyError::Cluster(409, "standby_read_only", _)),
            "{e:?}"
        );
        // The standby's own store holds a copy, for when main is gone.
        add_route(&primary, "users").await.unwrap();
        sync(&standby).await;
        // The fleet view shows both sites.
        assert_eq!(standby.cluster().unwrap().view().nodes.len(), 2);

        // The main site is lost.
        main_down.store(true, std::sync::atomic::Ordering::SeqCst);
        sync(&standby).await;
        assert_eq!(routes(&standby), ["r", "orders", "users"]);
        let r = standby.cluster().unwrap().promote().await.unwrap();
        assert_eq!(r["old_primary_demoted"], false);
        sync(&standby).await;
        add_route(&standby, "after").await.unwrap();

        // Main comes back: it steps down and follows dr.
        main_down.store(false, std::sync::atomic::Ordering::SeqCst);
        sync(&primary).await; // sees dr's higher epoch, steps down
        assert_eq!(primary.cluster().unwrap().role(), SiteRole::Standby);
        sync(&primary).await; // copies dr's config
        assert_eq!(routes(&primary), ["r", "orders", "users", "after"]);
        assert!(add_route(&primary, "x").await.is_err());

        // A planned switch back: main takes over, dr steps down at once.
        let r = primary.cluster().unwrap().promote().await.unwrap();
        assert_eq!(r["old_primary_demoted"], true);
        sync(&primary).await;
        sync(&standby).await;
        assert_eq!(primary.cluster().unwrap().role(), SiteRole::Primary);
        assert_eq!(standby.cluster().unwrap().role(), SiteRole::Standby);
        add_route(&primary, "back").await.unwrap();
        sync(&standby).await;
        sync(&standby).await;
        assert_eq!(routes(&standby), ["r", "orders", "users", "after", "back"]);
    }

    #[tokio::test]
    async fn idempotency_keys_are_shared_by_the_site() {
        use crate::idempotency::{Begin, Stored, fingerprint};
        let (store, _, down) = fake_store().await;
        let c = format!("site = \"a\"\nstore = \"{store}\"");
        let one = gateway("127.0.0.1:8001", &format!("{c}\nnode = \"one\""));
        let two = gateway("127.0.0.1:8002", &format!("{c}\nnode = \"two\""));
        let ttl = Duration::from_secs(60);
        let fp = fingerprint("POST", "/pay", b"5");
        let Begin::Go(t) = one
            .idempotency
            .begin_fleet("r|alice", "k", fp, ttl, 1000)
            .await
        else {
            panic!()
        };
        // A retry on the other gateway while the first is running.
        assert!(matches!(
            two.idempotency
                .begin_fleet("r|alice", "k", fp, ttl, 1000)
                .await,
            Begin::InProgress
        ));
        assert!(matches!(
            two.idempotency
                .begin_fleet("r|alice", "k", fingerprint("POST", "/pay", b"6"), ttl, 1000)
                .await,
            Begin::Mismatch
        ));
        t.finish(Stored {
            status: 201,
            headers: vec![("a".into(), "b".into())],
            body: b"charged".to_vec(),
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        match two
            .idempotency
            .begin_fleet("r|alice", "k", fp, ttl, 1000)
            .await
        {
            Begin::Replay(a) => {
                assert_eq!(a.status, 201);
                assert_eq!(a.body, b"charged");
            }
            other => panic!("{other:?}"),
        }
        // A request that never reached the upstream frees the key everywhere.
        let Begin::Go(t) = two
            .idempotency
            .begin_fleet("r|bob", "k", fp, ttl, 1000)
            .await
        else {
            panic!()
        };
        t.release();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(matches!(
            one.idempotency
                .begin_fleet("r|bob", "k", fp, ttl, 1000)
                .await,
            Begin::Go(_)
        ));
        // A caller's quota of live keys counts on every gateway.
        let Begin::Go(_held) = one
            .idempotency
            .begin_fleet("r|dave", "k1", fp, ttl, 2)
            .await
        else {
            panic!()
        };
        let Begin::Go(_held2) = two
            .idempotency
            .begin_fleet("r|dave", "k2", fp, ttl, 2)
            .await
        else {
            panic!()
        };
        assert!(matches!(
            one.idempotency
                .begin_fleet("r|dave", "k3", fp, ttl, 2)
                .await,
            Begin::CallerFull
        ));
        // With the store down each gateway keeps its own keys.
        down.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(matches!(
            two.idempotency
                .begin_fleet("r|carol", "k", fp, ttl, 1000)
                .await,
            Begin::Go(_)
        ));
    }

    #[tokio::test]
    async fn no_change_without_the_store() {
        let (store, _, down) = fake_store().await;
        let g = gateway(
            "127.0.0.1:8001",
            &format!("site = \"a\"\nstore = \"{store}\""),
        );
        sync(&g).await;
        down.store(true, std::sync::atomic::Ordering::SeqCst);
        let e = add_route(&g, "x").await.unwrap_err();
        assert!(
            matches!(e, ApplyError::Cluster(503, "cluster_store_unreachable", _)),
            "{e:?}"
        );
        assert_eq!(routes(&g), ["r"]);
    }
}
