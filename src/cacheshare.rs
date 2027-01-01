// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! The response cache shared by the gateways of a site (`[cluster]` with
//! `[cache] fleet`, on by default).
//!
//! Each gateway still answers from its own memory, so a request never
//! waits for the store. What changes is how answers get there: when a
//! gateway keeps an answer it also hands it to this service, which, in the
//! background, writes it to the site's store (for as long as the answer may
//! be kept) and adds a short notice to a Redis stream. Every gateway reads
//! that stream, blocking up to a second at a time, fetches the answers
//! others kept and puts them in its own cache. So a page fetched once by
//! any gateway is a hit on all of them within about a second, and the
//! upstream sees one request per site, not one per gateway.
//!
//! Purges go through the same stream, so emptying the cache on one gateway
//! empties it on all. A copy kept before a purge that arrives after it is
//! turned away.
//!
//! Each copy is signed with the fleet's secret (HMAC-SHA256) and a copy
//! with a wrong signature is dropped, so write access to the store alone
//! can't put answers in the gateways' caches. Only bodies up to
//! [`crate::cache::FLEET_MAX_BODY`] are copied, and the stream is trimmed
//! to about [`LOG_LEN`] notices, so the store stays small; every copy in it
//! expires with the answer.
//!
//! When the store can't be reached, answers are kept locally as before
//! and not copied (the queue is short and drops what doesn't fit), and the
//! gateway says so at most once a minute. Nothing waits on the store but
//! this service.

use crate::cache::Share;
use crate::cluster::{Cluster, Store};
use crate::runtime::Shared;
use async_trait::async_trait;
use pingora::server::ShutdownWatch;
use pingora::services::background::BackgroundService;
use std::sync::Arc;
use std::time::Duration;

/// The stream of notices, under the site's prefix.
const LOG: &str = "log";

/// About how many notices the stream keeps.
pub const LOG_LEN: usize = 10_000;

/// Answers and purges waiting to be written; past this, new ones are
/// dropped (kept locally, not copied).
const QUEUE: usize = 1024;

/// Longest wait for a new notice in one read.
const BLOCK_MS: u64 = 1000;

/// Most notices read at once.
const BATCH: usize = 100;

/// Says the store is down at most once a minute, per direction.
struct Warn {
    what: &'static str,
    last: Option<std::time::Instant>,
    down: bool,
}

impl Warn {
    fn new(what: &'static str) -> Warn {
        Warn {
            what,
            last: None,
            down: false,
        }
    }

    fn failed(&mut self, e: &std::io::Error) {
        self.down = true;
        if self
            .last
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
        {
            self.last = Some(std::time::Instant::now());
            log::warn!(
                "response cache: can't {} the site's store ({e}); each gateway caches on its own until it can",
                self.what
            );
        }
    }

    fn ok(&mut self) {
        if self.down {
            self.down = false;
            log::warn!("response cache: sharing with the site's store again");
        }
    }
}

fn entry_key(id: &str) -> String {
    format!("e:{id}")
}

/// Writes what this gateway kept or purged to the site's store.
async fn write(cluster: Arc<Cluster>, store: Store, mut rx: tokio::sync::mpsc::Receiver<Share>) {
    let node = cluster.node().to_string();
    let mut warn = Warn::new("write to");
    while let Some(s) = rx.recv().await {
        let r = match s {
            Share::Keep { id, ttl_ms, bytes } => {
                if ttl_ms == 0 {
                    continue;
                }
                let key = entry_key(&id);
                let mut signed = key.as_bytes().to_vec();
                signed.extend_from_slice(&bytes);
                let sig = cluster.seal(&signed);
                let mut value = sig;
                value.extend_from_slice(&bytes);
                store
                    .put_and_tell(
                        &key,
                        &value,
                        ttl_ms,
                        LOG,
                        LOG_LEN,
                        &[("o", node.as_bytes()), ("k", id.as_bytes())],
                    )
                    .await
            }
            Share::Purge {
                route,
                path_prefix,
                at_ms,
            } => {
                let at = at_ms.to_string();
                let route = route.unwrap_or_default();
                let prefix = path_prefix.unwrap_or_default();
                let signed = format!("purge\u{0}{route}\u{0}{prefix}\u{0}{at}");
                let sig = cluster.seal(signed.as_bytes());
                store
                    .tell(
                        LOG,
                        LOG_LEN,
                        &[
                            ("o", node.as_bytes()),
                            ("p", route.as_bytes()),
                            ("x", prefix.as_bytes()),
                            ("t", at.as_bytes()),
                            ("s", hex::encode(sig).as_bytes()),
                        ],
                    )
                    .await
            }
        };
        match r {
            Ok(()) => warn.ok(),
            Err(e) => warn.failed(&e),
        }
    }
}

fn field<'a>(fields: &'a [(String, Vec<u8>)], name: &str) -> Option<&'a [u8]> {
    fields
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_slice())
}

/// One notice, as this gateway acts on it.
enum Notice {
    Keep(String),
    Purge(Option<String>, Option<String>, u64),
}

/// Reads what a notice says, or `None` when it is this gateway's own or
/// can't be trusted.
fn read_notice(cluster: &Cluster, node: &str, fields: &[(String, Vec<u8>)]) -> Option<Notice> {
    if field(fields, "o")? == node.as_bytes() {
        return None;
    }
    if let Some(id) = field(fields, "k") {
        let id = std::str::from_utf8(id).ok()?;
        // hex key, a colon, hex variant.
        if id.len() > 100 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b':') {
            return None;
        }
        return Some(Notice::Keep(id.to_string()));
    }
    let text = |n| {
        std::str::from_utf8(field(fields, n)?)
            .ok()
            .map(str::to_string)
    };
    let (route, prefix, at) = (text("p")?, text("x")?, text("t")?);
    let sig = hex::decode(field(fields, "s")?).ok()?;
    let signed = format!("purge\u{0}{route}\u{0}{prefix}\u{0}{at}");
    if !cluster.sealed(signed.as_bytes(), &sig) {
        log::warn!("response cache: a purge in the site's store has a wrong signature; ignored");
        return None;
    }
    let opt = |s: String| (!s.is_empty()).then_some(s);
    Some(Notice::Purge(opt(route), opt(prefix), at.parse().ok()?))
}

/// Reads the other gateways' answers and purges into this gateway's cache.
async fn read(shared: Arc<Shared>, cluster: Arc<Cluster>, store: Store) {
    let node = cluster.node().to_string();
    let mut warn = Warn::new("read from");
    let mut backoff = Duration::from_millis(500);
    // Start from the newest notice: older answers are another gateway's
    // history, and a fresh gateway fills up from new ones.
    let mut last = loop {
        match store.newest(LOG).await {
            Ok(id) => break id,
            Err(e) => {
                warn.failed(&e);
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(5));
            }
        }
    };
    warn.ok();
    loop {
        let batch = match store.notices(LOG, &last, BLOCK_MS, BATCH).await {
            Ok(b) => {
                warn.ok();
                backoff = Duration::from_millis(500);
                b
            }
            Err(e) => {
                warn.failed(&e);
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(5));
                continue;
            }
        };
        let Some((id, _)) = batch.last() else {
            continue;
        };
        last = id.clone();
        let rt = shared.current();
        let cfg = rt.cfg.cache.clone().unwrap_or_default();
        if !cfg.fleet {
            continue;
        }
        let notices: Vec<Notice> = batch
            .iter()
            .filter_map(|(_, f)| read_notice(&cluster, &node, f))
            .collect();
        let keys: Vec<String> = notices
            .iter()
            .filter_map(|n| match n {
                Notice::Keep(id) => Some(entry_key(id)),
                Notice::Purge(..) => None,
            })
            .collect();
        let mut values = match store.get_many(&keys).await {
            Ok(v) => v.into_iter(),
            Err(e) => {
                warn.failed(&e);
                Vec::new().into_iter()
            }
        };
        for n in notices {
            match n {
                Notice::Keep(id) => {
                    let Some(Some(v)) = values.next() else {
                        continue;
                    };
                    let key = entry_key(&id);
                    let (sig, bytes) = v.split_at(v.len().min(32));
                    let mut signed = key.into_bytes();
                    signed.extend_from_slice(bytes);
                    if !cluster.sealed(&signed, sig) {
                        log::warn!(
                            "response cache: an answer in the site's store has a wrong signature; ignored"
                        );
                        continue;
                    }
                    shared.cache.take_shared(&id, bytes, cfg.max_bytes);
                }
                Notice::Purge(route, prefix, at) => {
                    shared
                        .cache
                        .purge_shared(route.as_deref(), prefix.as_deref(), at);
                }
            }
        }
    }
}

/// Background service that copies cached answers between the gateways of
/// a site. Runs only with `[cluster]`.
pub struct CacheShare {
    pub shared: Arc<Shared>,
}

#[async_trait]
impl BackgroundService for CacheShare {
    async fn start(&self, mut shutdown: ShutdownWatch) {
        let Some(c) = self.shared.cluster().cloned() else {
            return;
        };
        let (tx, rx) = tokio::sync::mpsc::channel(QUEUE);
        self.shared.cache.share_through(tx);
        let writer = tokio::spawn(write(Arc::clone(&c), c.store_for("cache:"), rx));
        let reader = tokio::spawn(read(
            Arc::clone(&self.shared),
            Arc::clone(&c),
            c.store_for("cache:"),
        ));
        loop {
            let on = self
                .shared
                .current()
                .cfg
                .cache
                .as_ref()
                .is_none_or(|c| c.fleet);
            self.shared.cache.set_sharing(on);
            tokio::select! {
                _ = shutdown.changed() => break,
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
        writer.abort();
        reader.abort();
    }
}
