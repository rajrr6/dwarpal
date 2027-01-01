// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! The tamper-evident change history.
//!
//! Every entry (a change, a sign-in, a refusal, a gateway start) carries a
//! sequence number, the hash of the entry before it (`prev`) and its own
//! hash (`hash`), so the history is a hash chain: editing, deleting,
//! reordering or inserting an entry anywhere breaks every link after it,
//! and `verify` says where.
//!
//! On its own a SHA-256 chain only catches careless edits: someone who can
//! write the file can also recompute every hash after the one they changed.
//! With `[admin] audit_key_env` set, each hash is an HMAC with a secret the
//! gateway holds, so a rewritten chain can't be made to check out without
//! the key. Two more things catch a file cut short or swapped whole: the
//! running gateway remembers the last entry it wrote and compares it with
//! the file, and every entry is also printed to stdout, which a log
//! collector keeps somewhere else.
//!
//! The file is one JSON object per line. An entry's hash covers the entry
//! exactly as written, minus its `hash` field, so a checker in any language
//! can recompute it from the line.

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::sync::{Mutex, OnceLock};

/// Entries kept in memory for the History tab.
pub const KEEP: usize = 2000;

/// `prev` of the very first entry.
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// The shortest HMAC key accepted, in bytes.
pub const MIN_KEY_LEN: usize = 32;

/// A secret the chain's hashes are keyed with.
#[derive(Clone)]
pub struct ChainKey {
    key: ring::hmac::Key,
    /// A short fingerprint of the key, written in each entry so a checker
    /// knows which key to use, and that a key was used at all.
    pub id: String,
}

impl ChainKey {
    pub fn new(secret: &[u8]) -> ChainKey {
        let mut h = Sha256::new();
        h.update(b"dwarpal-audit-key\0");
        h.update(secret);
        ChainKey {
            key: ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret),
            id: hex::encode(&h.finalize()[..8]),
        }
    }

    /// The key named by `admin.audit_key_env`, read from the environment
    /// or from where `[secrets.env]` says.
    pub fn from_env(var: &str) -> Result<ChainKey, String> {
        let v = crate::secrets::var(var).ok_or_else(|| format!("{var} is not set"))?;
        if v.len() < MIN_KEY_LEN {
            return Err(format!("{var} must be {MIN_KEY_LEN} bytes or more"));
        }
        Ok(ChainKey::new(v.as_bytes()))
    }
}

/// The hash an entry should carry: SHA-256, or HMAC-SHA256 with the key,
/// of the entry serialized without its `hash` field.
pub fn entry_hash(entry: &Map<String, Value>, key: Option<&ChainKey>) -> String {
    let body: Map<String, Value> = entry
        .iter()
        .filter(|(k, _)| k.as_str() != "hash")
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let bytes = Value::Object(body).to_string();
    match key {
        Some(k) => hex::encode(ring::hmac::sign(&k.key, bytes.as_bytes()).as_ref()),
        None => hex::encode(Sha256::digest(bytes.as_bytes())),
    }
}

/// What a check of the chain found.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Report {
    /// `intact`, `broken`, or `unverified` (signed with a key the checker
    /// doesn't have).
    pub status: &'static str,
    /// Chained entries checked.
    pub entries: u64,
    /// Lines from before the chain was turned on, which nothing protects.
    pub unchained: u64,
    pub first_seq: Option<u64>,
    pub last_seq: Option<u64>,
    /// Hash of the last entry: write it down somewhere else, and a later
    /// check can prove nothing after it was cut off.
    pub head: Option<String>,
    /// True when the first entry is the chain's very first one; false when
    /// older entries were rotated into another file or only memory is
    /// checked.
    pub from_start: bool,
    /// Fingerprint of the key the entries were signed with, if any.
    pub key_id: Option<String>,
    /// Line (from 1) of the first problem.
    pub broken_line: Option<u64>,
    /// What's wrong, in plain words.
    pub problem: Option<String>,
}

impl Report {
    fn new() -> Report {
        Report {
            status: "intact",
            entries: 0,
            unchained: 0,
            first_seq: None,
            last_seq: None,
            head: None,
            from_start: false,
            key_id: None,
            broken_line: None,
            problem: None,
        }
    }

    fn fail(mut self, line: u64, problem: String) -> Report {
        self.status = "broken";
        self.broken_line = Some(line);
        self.problem = Some(problem);
        self
    }

    pub fn intact(&self) -> bool {
        self.status == "intact"
    }
}

/// Checks a run of lines, oldest first. `key` is needed for entries that
/// were written with one. `expect_head`, when known, is the hash the last
/// entry must have, which catches entries cut off the end.
pub fn verify<I, S>(lines: I, key: Option<&ChainKey>, expect_head: Option<&str>) -> Report
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut r = Report::new();
    let mut last: Option<(u64, String)> = None;
    let mut n = 0u64;
    let mut missing_key: Option<String> = None;
    let mut keyed_seen = false;
    for line in lines {
        n += 1;
        let line = line.as_ref().trim();
        if line.is_empty() {
            continue;
        }
        let Ok(Value::Object(e)) = serde_json::from_str::<Value>(line) else {
            return r.fail(n, format!("line {n} is not a JSON object"));
        };
        let Some(hash) = e.get("hash").and_then(Value::as_str) else {
            if last.is_none() {
                r.unchained += 1;
                continue;
            }
            return r.fail(n, format!("line {n} has no hash, inside the chain"));
        };
        let (Some(seq), Some(prev)) = (
            e.get("seq").and_then(Value::as_u64),
            e.get("prev").and_then(Value::as_str),
        ) else {
            return r.fail(n, format!("line {n} has a hash but no seq or prev"));
        };
        match &last {
            None => {
                r.first_seq = Some(seq);
                r.from_start = seq == 1 && prev == GENESIS;
                if seq == 1 && prev != GENESIS {
                    return r.fail(n, "entry 1 does not start the chain".into());
                }
            }
            Some((lseq, lhash)) => {
                if seq != lseq + 1 {
                    return r.fail(
                        n,
                        if seq > lseq + 1 {
                            format!("entries {} to {} are missing", lseq + 1, seq - 1)
                        } else {
                            format!("entry {seq} comes after entry {lseq}")
                        },
                    );
                }
                if prev != lhash {
                    return r.fail(
                        n,
                        format!(
                            "entry {seq} does not follow entry {lseq}: one of them was changed"
                        ),
                    );
                }
            }
        }
        let kid = e.get("key").and_then(Value::as_str);
        if r.key_id.is_none() {
            r.key_id = kid.map(str::to_string);
        }
        if kid.is_some() {
            keyed_seen = true;
        } else if keyed_seen && key.is_some() {
            // The key can't be dropped part way: an unkeyed hash is one
            // anyone can recompute, so a rewrite would check out.
            return r.fail(
                n,
                format!("entry {seq} is not signed, but entries before it are"),
            );
        }
        let use_key = match (kid, key) {
            (None, _) => Some(None),
            (Some(id), Some(k)) if k.id == id => Some(Some(k)),
            // Signed with a key this check doesn't have: the links
            // between entries can still be followed, the hashes can't.
            (Some(id), _) => {
                missing_key.get_or_insert_with(|| id.to_string());
                None
            }
        };
        if let Some(k) = use_key
            && entry_hash(&e, k) != hash
        {
            return r.fail(n, format!("entry {seq} was changed after it was written"));
        }
        r.entries += 1;
        r.last_seq = Some(seq);
        r.head = Some(hash.to_string());
        last = Some((seq, hash.to_string()));
    }
    if let (Some(want), Some((lseq, got))) = (expect_head, &last) {
        if want != got {
            r.status = "broken";
            r.broken_line = Some(n);
            r.problem = Some(format!(
                "the last entry is {lseq}, but the gateway last wrote a different one: \
                 entries were cut off the end or the file was replaced"
            ));
        }
    } else if let (Some(_), None) = (expect_head, &last) {
        r.status = "broken";
        r.problem = Some("the file has no chained entries, but the gateway wrote some".into());
    }
    if let (true, Some(k), false) = (r.intact(), key, keyed_seen)
        && r.entries > 0
    {
        // Checked with a key, but nothing was signed with one: the whole
        // file may have been rewritten without it.
        r.status = "unverified";
        r.problem = Some(format!(
            "none of the entries is signed with key {}: they link up, but anyone could have \
             written them",
            k.id
        ));
    } else if let (true, Some(id)) = (r.intact(), missing_key) {
        r.status = "unverified";
        r.problem = Some(format!(
            "the entries are signed with key {id}, which this check doesn't have: \
             they link up, but their hashes weren't checked"
        ));
    }
    r
}

/// The chain the gateway writes: an optional file, the last entries in
/// memory, and where the chain ends.
pub struct Chain {
    seq: u64,
    head: String,
    key: Option<ChainKey>,
    file: Option<std::fs::File>,
    path: Option<String>,
    recent: VecDeque<Value>,
    /// What the check at start found, shown on the History tab.
    pub at_start: Option<Report>,
}

impl Default for Chain {
    fn default() -> Chain {
        Chain {
            seq: 0,
            head: GENESIS.into(),
            key: None,
            file: None,
            path: None,
            recent: VecDeque::new(),
            at_start: None,
        }
    }
}

impl Chain {
    /// Opens `path` for appending (owner-only when new), checks what is
    /// already there and carries on from its last entry. A file that
    /// can't be opened is reported on stderr; history then stays in
    /// memory.
    pub fn open(path: Option<&str>, key: Option<ChainKey>) -> Chain {
        let mut c = Chain {
            key,
            ..Chain::default()
        };
        let Some(path) = path else {
            return c;
        };
        c.path = Some(path.to_string());
        if let Ok(f) = std::fs::File::open(path) {
            let lines: Vec<String> = std::io::BufReader::new(f)
                .lines()
                .map_while(Result::ok)
                .collect();
            for line in &lines {
                if let Ok(v) = serde_json::from_str::<Value>(line) {
                    if c.recent.len() >= KEEP {
                        c.recent.pop_front();
                    }
                    c.recent.push_back(v);
                }
            }
            let report = verify(&lines, c.key.as_ref(), None);
            // Carry on from the last entry that parses, even after a
            // break, so new entries stay linked and the break stays where
            // it happened.
            if let Some(last) = c
                .recent
                .iter()
                .rev()
                .find(|v| v.get("hash").is_some() && v.get("seq").is_some())
            {
                c.seq = last["seq"].as_u64().unwrap_or(0);
                c.head = last["hash"].as_str().unwrap_or(GENESIS).to_string();
            }
            if !report.intact() {
                eprintln!(
                    "dwarpal: admin.audit_file {path}: history is {}: {}",
                    report.status,
                    report.problem.as_deref().unwrap_or("")
                );
            }
            c.at_start = Some(report);
        }
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(path) {
            Ok(f) => c.file = Some(f),
            Err(e) => eprintln!(
                "dwarpal: cannot open admin.audit_file {path}: {e}; history stays in memory"
            ),
        }
        c
    }

    /// Adds an entry: numbers it, links it to the one before and hashes
    /// it, then appends it to the file and memory. Returns it as written.
    pub fn record(&mut self, fields: Map<String, Value>) -> Value {
        let mut e = Map::new();
        e.insert("seq".into(), json!(self.seq + 1));
        for (k, v) in fields {
            if !matches!(k.as_str(), "seq" | "prev" | "hash" | "key") {
                e.insert(k, v);
            }
        }
        e.insert("prev".into(), json!(self.head));
        if let Some(k) = &self.key {
            e.insert("key".into(), json!(k.id));
        }
        let hash = entry_hash(&e, self.key.as_ref());
        e.insert("hash".into(), json!(hash));
        let v = Value::Object(e);
        if let Some(f) = self.file.as_mut() {
            let _ = writeln!(f, "{v}");
            let _ = f.sync_data();
        }
        self.seq += 1;
        self.head = hash;
        if self.recent.len() >= KEEP {
            self.recent.pop_front();
        }
        self.recent.push_back(v.clone());
        v
    }

    /// The last entries, newest first.
    pub fn recent(&self) -> Vec<Value> {
        self.recent.iter().rev().cloned().collect()
    }

    /// The whole history as written: the file, or memory when there is
    /// none. One JSON object per line, oldest first.
    pub fn export(&self) -> Vec<u8> {
        if let Some(p) = &self.path
            && self.file.is_some()
            && let Ok(b) = std::fs::read(p)
        {
            return b;
        }
        let mut out = Vec::new();
        for v in &self.recent {
            let _ = writeln!(out, "{v}");
        }
        out
    }

    /// Checks the file (or memory) now, and that it still ends where the
    /// gateway last wrote.
    pub fn check(&self) -> Report {
        let text = String::from_utf8_lossy(&self.export()).into_owned();
        let head = (self.seq > 0).then_some(self.head.as_str());
        let mut r = verify(text.lines(), self.key.as_ref(), head);
        if self.file.is_none() && r.status == "intact" {
            r.from_start = r.from_start && r.entries == self.seq;
        }
        r
    }

    pub fn head(&self) -> (u64, &str) {
        (self.seq, &self.head)
    }

    pub fn stored_in_file(&self) -> bool {
        self.file.is_some()
    }

    pub fn key_id(&self) -> Option<&str> {
        self.key.as_ref().map(|k| k.id.as_str())
    }
}

/// The gateway's one chain.
pub fn global() -> &'static Mutex<Chain> {
    static CHAIN: OnceLock<Mutex<Chain>> = OnceLock::new();
    CHAIN.get_or_init(|| Mutex::new(Chain::default()))
}

/// Sets up the gateway's chain from `[admin]`, once per process; later
/// calls keep the chain already open.
pub fn init(path: Option<&str>, key_env: Option<&str>) {
    static DONE: OnceLock<()> = OnceLock::new();
    if DONE.set(()).is_err() {
        return;
    }
    let key = key_env.and_then(|var| match ChainKey::from_env(var) {
        Ok(k) => Some(k),
        Err(e) => {
            eprintln!("dwarpal: admin.audit_key_env: {e}; history hashes are not keyed");
            None
        }
    });
    let chain = Chain::open(path, key);
    *global().lock().unwrap() = chain;
}

/// Records one entry in the gateway's chain and prints it to stdout with
/// `kind`, so a copy lives wherever the logs go.
pub fn record(kind: &str, fields: Map<String, Value>) -> Value {
    let v = global().lock().unwrap().record(fields);
    let mut line = v.clone();
    line["kind"] = json!(kind);
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(action: &str) -> Map<String, Value> {
        match json!({ "ts": "2027-01-01T00:00:00Z", "action": action, "ok": true }) {
            Value::Object(m) => m,
            _ => unreachable!(),
        }
    }

    fn lines(c: &Chain) -> Vec<String> {
        String::from_utf8(c.export())
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn tmp(name: &str) -> String {
        let p = std::env::temp_dir().join(format!(
            "dwarpal-audit-{name}-{}-{:?}.jsonl",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_file(&p);
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn a_fresh_chain_checks_out() {
        let mut c = Chain::default();
        for a in ["login", "put_route", "delete_route"] {
            c.record(entry(a));
        }
        let r = c.check();
        assert_eq!(r.status, "intact", "{r:?}");
        assert_eq!(r.entries, 3);
        assert!(r.from_start);
        assert_eq!(r.head.as_deref(), Some(c.head().1));
    }

    #[test]
    fn an_edited_entry_is_found() {
        let mut c = Chain::default();
        for a in ["a", "b", "c"] {
            c.record(entry(a));
        }
        let mut l = lines(&c);
        l[1] = l[1].replace("\"ok\":true", "\"ok\":false");
        let r = verify(&l, None, None);
        assert_eq!(r.status, "broken");
        assert_eq!(r.broken_line, Some(2));
        assert!(r.problem.unwrap().contains("entry 2 was changed"));
    }

    #[test]
    fn a_deleted_or_reordered_entry_is_found() {
        let mut c = Chain::default();
        for a in ["a", "b", "c", "d"] {
            c.record(entry(a));
        }
        let l = lines(&c);
        let gone = [l[0].clone(), l[2].clone(), l[3].clone()];
        let r = verify(&gone, None, None);
        assert!(r.problem.unwrap().contains("entries 2 to 2 are missing"));
        let swapped = [l[0].clone(), l[2].clone(), l[1].clone()];
        assert_eq!(verify(&swapped, None, None).status, "broken");
    }

    #[test]
    fn a_recomputed_chain_fails_without_the_key() {
        let key = ChainKey::new(&[7u8; 32]);
        let mut c = Chain {
            key: Some(key.clone()),
            ..Chain::default()
        };
        for a in ["a", "b"] {
            c.record(entry(a));
        }
        assert_eq!(verify(lines(&c), Some(&key), None).status, "intact");
        // Someone edits entry 2 and recomputes its hash as plain SHA-256.
        let mut e: Map<String, Value> = serde_json::from_str(&lines(&c)[1]).unwrap();
        e.insert("action".into(), json!("nothing to see"));
        let h = entry_hash(&e, None);
        e.insert("hash".into(), json!(h));
        let forged = [lines(&c)[0].clone(), Value::Object(e).to_string()];
        assert_eq!(verify(&forged, Some(&key), None).status, "broken");
        // Without the key the check can't vouch for it.
        assert_eq!(verify(lines(&c), None, None).status, "unverified");
        let other = ChainKey::new(&[8u8; 32]);
        assert_eq!(verify(lines(&c), Some(&other), None).status, "unverified");
    }

    #[test]
    fn a_chain_rewritten_without_the_key_is_not_intact() {
        let key = ChainKey::new(&[7u8; 32]);
        let mut c = Chain {
            key: Some(key.clone()),
            ..Chain::default()
        };
        for a in ["a", "b", "c"] {
            c.record(entry(a));
        }
        // Drops the key from entries `from..` and chains them again with
        // plain SHA-256, as anyone who can write the file could.
        let rewrite = |from: usize| {
            let mut prev = GENESIS.to_string();
            let mut out = Vec::new();
            for (i, l) in lines(&c).iter().enumerate() {
                let mut e: Map<String, Value> = serde_json::from_str(l).unwrap();
                if i >= from {
                    e.remove("key");
                    e.insert("prev".into(), json!(prev));
                    if i == 1 {
                        e.insert("action".into(), json!("nothing to see"));
                    }
                    e.remove("hash");
                    let h = entry_hash(&e, None);
                    e.insert("hash".into(), json!(h));
                }
                prev = e["hash"].as_str().unwrap().to_string();
                out.push(Value::Object(e).to_string());
            }
            out
        };
        let all = verify(rewrite(0), Some(&key), None);
        assert_eq!(all.status, "unverified", "{all:?}");
        let tail = verify(rewrite(1), Some(&key), None);
        assert_eq!(tail.status, "broken", "{tail:?}");
        assert!(tail.problem.unwrap().contains("not signed"));
        // Without a key there is nothing to hold them to.
        assert_eq!(verify(rewrite(0), None, None).status, "intact");
    }

    #[test]
    fn a_cut_off_end_is_found_by_the_head() {
        let mut c = Chain::default();
        for a in ["a", "b", "c"] {
            c.record(entry(a));
        }
        let head = c.head().1.to_string();
        let l = lines(&c);
        assert_eq!(verify(&l[..2], None, None).status, "intact");
        assert_eq!(verify(&l[..2], None, Some(&head)).status, "broken");
        assert_eq!(verify(&l, None, Some(&head)).status, "intact");
    }

    #[test]
    fn the_file_carries_on_after_a_restart() {
        let p = tmp("restart");
        {
            let mut c = Chain::open(Some(&p), None);
            c.record(entry("a"));
            c.record(entry("b"));
        }
        let mut c = Chain::open(Some(&p), None);
        assert_eq!(c.at_start.as_ref().unwrap().status, "intact");
        assert_eq!(c.head().0, 2);
        c.record(entry("c"));
        let r = c.check();
        assert_eq!(r.status, "intact", "{r:?}");
        assert_eq!(r.entries, 3);
        assert_eq!(c.recent()[0]["action"], "c");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn old_unchained_lines_are_counted_and_a_rewrite_while_running_is_found() {
        let p = tmp("legacy");
        std::fs::write(&p, "{\"ts\":\"x\",\"action\":\"old\"}\n").unwrap();
        let mut c = Chain::open(Some(&p), None);
        c.record(entry("new"));
        let r = c.check();
        assert_eq!((r.status, r.unchained, r.entries), ("intact", 1, 1));
        // The whole file swapped for a shorter valid chain.
        let mut other = Chain::default();
        other.record(entry("new"));
        other.record(entry("swapped"));
        c.record(entry("real"));
        std::fs::write(&p, other.export()).unwrap();
        let r = c.check();
        assert_eq!(r.status, "broken", "{r:?}");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn reserved_fields_cannot_be_smuggled_in() {
        let mut c = Chain::default();
        let mut e = entry("a");
        e.insert("hash".into(), json!("f00"));
        e.insert("seq".into(), json!(99));
        let v = c.record(e);
        assert_eq!(v["seq"], 1);
        assert_ne!(v["hash"], "f00");
        assert_eq!(c.check().status, "intact");
    }
}
