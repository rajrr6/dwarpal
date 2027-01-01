// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! TXT records for ACME's `dns-01` challenge, through a DNS provider:
//! the APIs of Cloudflare, AWS Route 53 or DigitalOcean, or a program of
//! the operator's own for any other service. Runs on the ACME thread;
//! every call blocks.

use crate::config::{DnsConfig, DnsProvider};
use crate::http_client::{self, Url};
use serde_json::Value;
use sha2::{Digest, Sha256};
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
    /// The provider's own ids, when it has them: Cloudflare's zone and
    /// record, DigitalOcean's domain and record, or Route 53's hosted zone.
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
        DnsProvider::Digitalocean => {
            let api = DigitalOcean::new(cfg)?;
            let domain = api.domain_for(name)?;
            let created = api.call(
                "POST",
                &format!("/domains/{domain}/records"),
                Some(serde_json::json!({
                    "type": "TXT",
                    "name": relative_name(name, &domain),
                    "data": value,
                    "ttl": 30,
                })),
            )?;
            let id = match &created["domain_record"]["id"] {
                Value::Number(n) => n.to_string(),
                Value::String(s) => s.clone(),
                _ => return Err(io::Error::other("DigitalOcean returned no record id")),
            };
            Ok(Record {
                name: name.to_string(),
                value: value.to_string(),
                ids: Some((domain, id)),
            })
        }
        DnsProvider::Route53 => {
            let api = Route53::new(cfg)?;
            let zone = match &cfg.hosted_zone_id {
                Some(z) => z.clone(),
                None => api.zone_for(name)?,
            };
            api.add_value(&zone, name, value)?;
            Ok(Record {
                name: name.to_string(),
                value: value.to_string(),
                ids: Some((zone, String::new())),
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
        (DnsProvider::Digitalocean, Some((domain, id))) => DigitalOcean::new(cfg)?
            .call("DELETE", &format!("/domains/{domain}/records/{id}"), None)
            .map(|_| ()),
        (DnsProvider::Route53, Some((zone, _))) => {
            Route53::new(cfg)?.remove_value(zone, &record.name, &record.value)
        }
        (DnsProvider::Cloudflare | DnsProvider::Digitalocean | DnsProvider::Route53, None) => {
            Ok(())
        }
    }
}

/// The names to try as the zone that holds `name`, longest first (never
/// the top-level domain alone).
fn zone_candidates(name: &str) -> Vec<String> {
    let labels: Vec<&str> = name.trim_end_matches('.').split('.').collect();
    (0..labels.len().saturating_sub(1))
        .map(|i| labels[i..].join("."))
        .collect()
}

/// `name` relative to its zone, as DigitalOcean wants it (`@` for the
/// zone itself).
fn relative_name(name: &str, zone: &str) -> String {
    let name = name.trim_end_matches('.');
    match name.strip_suffix(zone).and_then(|n| n.strip_suffix('.')) {
        Some(rel) if !rel.is_empty() => rel.to_string(),
        _ => "@".to_string(),
    }
}

/// Reads an API token from a file, so it stays out of the config.
fn read_token(cfg: &DnsConfig, provider: &str) -> io::Result<String> {
    let path = cfg.api_token_file.as_deref().unwrap_or("");
    let token = crate::secrets::read_file(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .map_err(|e| {
            io::Error::other(format!("cannot read the {provider} token file {path}: {e}"))
        })?
        .trim()
        .to_string();
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(io::Error::other(format!(
            "the {provider} token file {path} holds no usable token"
        )));
    }
    Ok(token)
}

fn api_url(cfg: &DnsConfig) -> io::Result<Url> {
    Url::parse(cfg.api_base()).map_err(io::Error::other)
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
        Ok(Cloudflare {
            token: read_token(cfg, "Cloudflare")?,
            base: api_url(cfg)?,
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
        for candidate in zone_candidates(name) {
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

struct DigitalOcean {
    base: Url,
    token: String,
}

impl DigitalOcean {
    fn new(cfg: &DnsConfig) -> io::Result<DigitalOcean> {
        Ok(DigitalOcean {
            token: read_token(cfg, "DigitalOcean")?,
            base: api_url(cfg)?,
        })
    }

    /// One API call. `Ok(None)` for a 404, so callers can look things up.
    fn try_call(&self, method: &str, path: &str, body: Option<Value>) -> io::Result<Option<Value>> {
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
        match r.status {
            200..=299 => Ok(Some(v)),
            404 => Ok(None),
            status => {
                let why = v["message"]
                    .as_str()
                    .map(|m| m.to_string())
                    .unwrap_or_else(|| format!("status {status}"));
                Err(io::Error::other(format!(
                    "DigitalOcean refused {method} {path}: {why}"
                )))
            }
        }
    }

    fn call(&self, method: &str, path: &str, body: Option<Value>) -> io::Result<Value> {
        self.try_call(method, path, body)?.ok_or_else(|| {
            io::Error::other(format!("DigitalOcean refused {method} {path}: not found"))
        })
    }

    /// The domain in the account that holds `name`: its longest suffix.
    fn domain_for(&self, name: &str) -> io::Result<String> {
        for candidate in zone_candidates(name) {
            if self
                .try_call("GET", &format!("/domains/{candidate}"), None)?
                .is_some()
            {
                return Ok(candidate);
            }
        }
        Err(io::Error::other(format!(
            "no DigitalOcean domain this token can see holds {name}"
        )))
    }
}

/// AWS Route 53, through its REST API with Signature Version 4. The
/// credentials come from the usual environment variables:
/// `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and, for temporary
/// credentials, `AWS_SESSION_TOKEN`.
struct Route53 {
    base: Url,
    creds: AwsCredentials,
}

/// AWS access keys, with a session token for temporary ones.
pub(crate) struct AwsCredentials {
    pub(crate) key_id: String,
    pub(crate) secret: String,
    pub(crate) session_token: Option<String>,
}

const R53_XMLNS: &str = "https://route53.amazonaws.com/doc/2013-04-01/";
/// How long to wait for a change to reach all of Route 53's servers.
const R53_SYNC_TIMEOUT: Duration = Duration::from_secs(120);

impl Route53 {
    fn new(cfg: &DnsConfig) -> io::Result<Route53> {
        let var = |k: &str| crate::secrets::var(k).filter(|v| !v.trim().is_empty());
        let (Some(key_id), Some(secret)) = (var("AWS_ACCESS_KEY_ID"), var("AWS_SECRET_ACCESS_KEY"))
        else {
            return Err(io::Error::other(
                "Route 53 needs AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY in the environment",
            ));
        };
        Ok(Route53 {
            base: api_url(cfg)?,
            creds: AwsCredentials {
                key_id: key_id.trim().to_string(),
                secret: secret.trim().to_string(),
                session_token: var("AWS_SESSION_TOKEN").map(|t| t.trim().to_string()),
            },
        })
    }

    /// One signed call; fails with Route 53's own message unless it
    /// answers 2xx.
    fn call(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, &str)],
        body: &str,
    ) -> io::Result<String> {
        let mut url = self.base.clone();
        let path = format!("{}{path}", self.base.path.trim_end_matches('/'));
        let query = canonical_query(query);
        url.path = if query.is_empty() {
            path.clone()
        } else {
            format!("{path}?{query}")
        };
        let signed = sign_v4(
            &self.creds,
            &SigningInput {
                method,
                host: &url.authority,
                path: &path,
                query: &query,
                body: body.as_bytes(),
                region: "us-east-1",
                service: "route53",
                amz_date: &amz_date(std::time::SystemTime::now()),
                headers: &[],
            },
        );
        let mut headers: Vec<(&str, &str)> = signed.iter().map(|(k, v)| (*k, v.as_str())).collect();
        if !body.is_empty() {
            headers.push(("content-type", "application/xml"));
        }
        let r = http_client::request(method, &url, &headers, body.as_bytes(), API_TIMEOUT)?;
        let text = String::from_utf8_lossy(&r.body).to_string();
        if !(200..300).contains(&r.status) {
            let why = xml_tags(&text, "Message")
                .into_iter()
                .next()
                .unwrap_or_else(|| format!("status {}", r.status));
            return Err(io::Error::other(format!(
                "Route 53 refused {method} {path}: {why}"
            )));
        }
        Ok(text)
    }

    /// The id of the public hosted zone that holds `name`.
    fn zone_for(&self, name: &str) -> io::Result<String> {
        for candidate in zone_candidates(name) {
            let xml = self.call(
                "GET",
                "/2013-04-01/hostedzonesbyname",
                &[("dnsname", &candidate), ("maxitems", "10")],
                "",
            )?;
            for zone in xml_tags(&xml, "HostedZone") {
                let zone_name = xml_tags(&zone, "Name")
                    .into_iter()
                    .next()
                    .unwrap_or_default();
                let private = xml_tags(&zone, "PrivateZone").iter().any(|p| p == "true");
                if !private && same_name(&zone_name, &candidate) {
                    let id = xml_tags(&zone, "Id").into_iter().next().unwrap_or_default();
                    return Ok(id.trim_start_matches("/hostedzone/").to_string());
                }
            }
        }
        Err(io::Error::other(format!(
            "no public Route 53 hosted zone these credentials can see holds {name}"
        )))
    }

    /// The TXT values at `name` now, and their TTL.
    fn current(&self, zone: &str, name: &str) -> io::Result<(Vec<String>, u64)> {
        let xml = self.call(
            "GET",
            &format!("/2013-04-01/hostedzone/{zone}/rrset"),
            &[("name", name), ("type", "TXT"), ("maxitems", "1")],
            "",
        )?;
        for set in xml_tags(&xml, "ResourceRecordSet") {
            let set_name = xml_tags(&set, "Name")
                .into_iter()
                .next()
                .unwrap_or_default();
            let kind = xml_tags(&set, "Type")
                .into_iter()
                .next()
                .unwrap_or_default();
            if kind == "TXT" && same_name(&set_name, name) {
                let ttl = xml_tags(&set, "TTL")
                    .into_iter()
                    .next()
                    .and_then(|t| t.parse().ok())
                    .unwrap_or(60);
                return Ok((xml_tags(&set, "Value"), ttl));
            }
        }
        Ok((Vec::new(), 60))
    }

    /// Adds `value` to the TXT values at `name`, keeping any already
    /// there: a wildcard and its base name share one challenge name.
    fn add_value(&self, zone: &str, name: &str, value: &str) -> io::Result<()> {
        let quoted = format!("\"{value}\"");
        let (mut values, _) = self.current(zone, name)?;
        if values.contains(&quoted) {
            return Ok(());
        }
        values.push(quoted);
        self.change(zone, "UPSERT", name, &values, 60)
    }

    /// Takes `value` out of the TXT values at `name`, and deletes the
    /// record set once nothing else is in it.
    fn remove_value(&self, zone: &str, name: &str, value: &str) -> io::Result<()> {
        let quoted = format!("\"{value}\"");
        let (values, ttl) = self.current(zone, name)?;
        if !values.contains(&quoted) {
            return Ok(());
        }
        let rest: Vec<String> = values.iter().filter(|v| **v != quoted).cloned().collect();
        if rest.is_empty() {
            self.change(zone, "DELETE", name, &values, ttl)
        } else {
            self.change(zone, "UPSERT", name, &rest, ttl)
        }
    }

    /// Sends one change and waits until Route 53 reports it in sync.
    fn change(
        &self,
        zone: &str,
        action: &str,
        name: &str,
        values: &[String],
        ttl: u64,
    ) -> io::Result<()> {
        let records: String = values
            .iter()
            .map(|v| {
                format!(
                    "<ResourceRecord><Value>{}</Value></ResourceRecord>",
                    xml_escape(v)
                )
            })
            .collect();
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ChangeResourceRecordSetsRequest xmlns=\"{R53_XMLNS}\"><ChangeBatch><Comment>ACME challenge, by Dwarpal</Comment><Changes><Change><Action>{action}</Action><ResourceRecordSet><Name>{}</Name><Type>TXT</Type><TTL>{ttl}</TTL><ResourceRecords>{records}</ResourceRecords></ResourceRecordSet></Change></Changes></ChangeBatch></ChangeResourceRecordSetsRequest>",
            xml_escape(name)
        );
        let xml = self.call(
            "POST",
            &format!("/2013-04-01/hostedzone/{zone}/rrset/"),
            &[],
            &body,
        )?;
        let Some(change) = xml_tags(&xml, "Id").into_iter().next() else {
            return Err(io::Error::other("Route 53 returned no change id"));
        };
        let change = change.trim_start_matches("/change/").to_string();
        let deadline = Instant::now() + R53_SYNC_TIMEOUT;
        loop {
            let xml = self.call("GET", &format!("/2013-04-01/change/{change}"), &[], "")?;
            if xml_tags(&xml, "Status").iter().any(|s| s == "INSYNC") {
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(io::Error::other(format!(
                    "Route 53 change {change} was not in sync after {} seconds",
                    R53_SYNC_TIMEOUT.as_secs()
                )));
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    }
}

/// DNS names compared without case or a trailing dot.
fn same_name(a: &str, b: &str) -> bool {
    a.trim_end_matches('.')
        .eq_ignore_ascii_case(b.trim_end_matches('.'))
}

/// The text of every `<tag>...</tag>` in `xml`, unescaped. Enough for
/// Route 53's answers, which have no attributes on these tags and no CDATA.
pub(crate) fn xml_tags(xml: &str, tag: &str) -> Vec<String> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find(&close) else {
            break;
        };
        out.push(xml_unescape(&after[..end]));
        rest = &after[end + close.len()..];
    }
    out
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Percent-encoding as Signature Version 4 wants it: everything but
/// `A-Z a-z 0-9 - _ . ~`.
pub(crate) fn aws_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A query string, encoded and sorted, so the URL sent and the one signed
/// are the same.
pub(crate) fn canonical_query(params: &[(&str, &str)]) -> String {
    let mut pairs: Vec<(String, String)> = params
        .iter()
        .map(|(k, v)| (aws_encode(k), aws_encode(v)))
        .collect();
    pairs.sort();
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// `YYYYMMDDTHHMMSSZ` for a time.
pub(crate) fn amz_date(t: std::time::SystemTime) -> String {
    let ms = t
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default();
    // "2026-12-21T18:20:00.000Z" -> "20261221T182000Z"
    let iso = crate::access_log::format_unix_millis(ms);
    let mut out: String = iso[..19]
        .chars()
        .filter(|c| *c != '-' && *c != ':')
        .collect();
    out.push('Z');
    out
}

pub(crate) struct SigningInput<'a> {
    pub(crate) method: &'a str,
    pub(crate) host: &'a str,
    /// The path, already safe to send as it is.
    pub(crate) path: &'a str,
    /// From `canonical_query`.
    pub(crate) query: &'a str,
    pub(crate) body: &'a [u8],
    pub(crate) region: &'a str,
    pub(crate) service: &'a str,
    pub(crate) amz_date: &'a str,
    /// More headers to sign, lower-case names, such as `x-amz-target`.
    /// The caller sends them too; they are not in the answer.
    pub(crate) headers: &'a [(&'a str, &'a str)],
}

/// The headers that sign a request with AWS Signature Version 4.
pub(crate) fn sign_v4(creds: &AwsCredentials, r: &SigningInput) -> Vec<(&'static str, String)> {
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let date = &r.amz_date[..8];
    let mut all: Vec<(&str, &str)> = vec![("host", r.host), ("x-amz-date", r.amz_date)];
    if let Some(t) = &creds.session_token {
        all.push(("x-amz-security-token", t));
    }
    all.extend(r.headers.iter().copied());
    all.sort();
    let canonical_headers: String = all
        .iter()
        .map(|(k, v)| format!("{k}:{}\n", v.trim()))
        .collect();
    let signed_headers = all.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(";");
    let canonical = format!(
        "{}\n{}\n{}\n{canonical_headers}\n{signed_headers}\n{}",
        r.method,
        r.path,
        r.query,
        hex(&Sha256::digest(r.body))
    );
    let scope = format!("{date}/{}/{}/aws4_request", r.region, r.service);
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{}\n{scope}\n{}",
        r.amz_date,
        hex(&Sha256::digest(canonical.as_bytes()))
    );
    let mut key = hmac_sha256(format!("AWS4{}", creds.secret).as_bytes(), date.as_bytes());
    for part in [r.region, r.service, "aws4_request"] {
        key = hmac_sha256(&key, part.as_bytes());
    }
    let signature = hex(&hmac_sha256(&key, to_sign.as_bytes()));
    let mut out = vec![
        ("x-amz-date", r.amz_date.to_string()),
        (
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
                creds.key_id
            ),
        ),
    ];
    if let Some(t) = &creds.session_token {
        out.push(("x-amz-security-token", t.clone()));
    }
    out
}

/// HMAC-SHA256 (RFC 2104).
fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(k.map(|b| b ^ 0x36));
    inner.update(msg);
    let mut outer = Sha256::new();
    outer.update(k.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().into()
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
            api_url: String::new(),
            hosted_zone_id: None,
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

    #[test]
    fn helpers() {
        assert_eq!(
            zone_candidates("_acme-challenge.a.example.com"),
            [
                "_acme-challenge.a.example.com",
                "a.example.com",
                "example.com"
            ]
        );
        assert_eq!(
            relative_name("_acme-challenge.a.example.com", "example.com"),
            "_acme-challenge.a"
        );
        assert_eq!(relative_name("example.com", "example.com"), "@");
        assert_eq!(relative_name("_x.badexample.com", "example.com"), "@");
        let xml = "<A><Id>/hostedzone/Z1</Id><Value>&quot;a&amp;b&quot;</Value><Id>2</Id></A>";
        assert_eq!(xml_tags(xml, "Id"), ["/hostedzone/Z1", "2"]);
        assert_eq!(xml_tags(xml, "Value"), ["\"a&b\""]);
        assert_eq!(xml_escape("\"a&<b>\""), "&quot;a&amp;&lt;b&gt;&quot;");
        assert!(same_name("Example.COM.", "example.com"));
        assert_eq!(aws_encode("a b/c~"), "a%20b%2Fc~");
        assert_eq!(
            canonical_query(&[("type", "TXT"), ("name", "_x.a b")]),
            "name=_x.a%20b&type=TXT"
        );
        let t = std::time::UNIX_EPOCH + Duration::from_millis(1_798_416_000_123);
        assert_eq!(amz_date(t), "20261228T000000Z");
        assert_eq!(
            cfg(DnsProvider::Route53).api_base(),
            crate::config::ROUTE53_API
        );
        assert_eq!(
            cfg(DnsProvider::Digitalocean).api_base(),
            crate::config::DIGITALOCEAN_API
        );
    }

    #[test]
    fn hmac_matches_rfc_4231() {
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // A key longer than the block size is hashed first (test case 6).
        assert_eq!(
            hex(&hmac_sha256(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    /// AWS's published Signature Version 4 examples.
    #[test]
    fn signs_like_aws() {
        let creds = AwsCredentials {
            key_id: "AKIDEXAMPLE".into(),
            secret: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            session_token: None,
        };
        let input = |query| SigningInput {
            method: "GET",
            host: "example.amazonaws.com",
            path: "/",
            query,
            body: b"",
            region: "us-east-1",
            service: "service",
            amz_date: "20150830T123600Z",
            headers: &[],
        };
        let auth = |h: Vec<(&str, String)>| {
            h.into_iter()
                .find(|(k, _)| *k == "authorization")
                .unwrap()
                .1
        };
        assert_eq!(
            auth(sign_v4(&creds, &input(""))),
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=host;x-amz-date, Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
        let q = canonical_query(&[("Param2", "value2"), ("Param1", "value1")]);
        assert!(auth(sign_v4(&creds, &input(&q))).ends_with(
            "Signature=b97d918cfa904a5beff61c982a1b6f458b799221646efd99d3219ec94cdf2500"
        ));
        // post-x-www-form-urlencoded: a header of the caller's is signed
        // too, in sorted order.
        let form = SigningInput {
            method: "POST",
            body: b"Param1=value1",
            headers: &[("content-type", "application/x-www-form-urlencoded")],
            ..input("")
        };
        assert!(auth(sign_v4(&creds, &form)).ends_with(
            "SignedHeaders=content-type;host;x-amz-date, Signature=ff11897932ad3f4e8b18135d722051e5ac45fc38421b1da7b9d196a0fe09473a"
        ));
        let with_token = AwsCredentials {
            session_token: Some("tok".into()),
            ..creds
        };
        let h = sign_v4(&with_token, &input(""));
        assert!(auth(h.clone()).contains("SignedHeaders=host;x-amz-date;x-amz-security-token,"));
        assert!(h.contains(&("x-amz-security-token", "tok".to_string())));
    }

    /// Reads one whole request: head, then a body by content length.
    fn read_request(s: &mut std::net::TcpStream) -> String {
        let mut all = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = s.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            all.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&all).to_string();
            if let Some(end) = text.find("\r\n\r\n") {
                let len = text[..end]
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if all.len() >= end + 4 + len {
                    break;
                }
            }
        }
        String::from_utf8_lossy(&all).to_string()
    }

    fn answer(s: &mut std::net::TcpStream, status: &str, body: &str) {
        let _ = write!(
            s,
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
    }

    /// A stand-in for DigitalOcean's API that keeps each request line.
    fn fake_digitalocean() -> (u16, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let keep = Arc::clone(&seen);
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let text = read_request(&mut s);
                let line = text.lines().next().unwrap_or("").to_string();
                keep.lock().unwrap().push(line.clone());
                if !text.contains("authorization: Bearer do-tok\r\n") {
                    answer(
                        &mut s,
                        "401 Unauthorized",
                        r#"{"id":"unauthorized","message":"Unable to authenticate you"}"#,
                    );
                } else if line.starts_with("GET /v2/domains/example.com ") {
                    answer(&mut s, "200 OK", r#"{"domain":{"name":"example.com"}}"#);
                } else if line.starts_with("GET /v2/domains/") {
                    answer(
                        &mut s,
                        "404 Not Found",
                        r#"{"id":"not_found","message":"The resource you were accessing could not be found."}"#,
                    );
                } else if line.starts_with("POST /v2/domains/example.com/records ") {
                    assert!(text.contains(r#""name":"_acme-challenge.a""#), "{text}");
                    assert!(text.contains(r#""data":"abc""#), "{text}");
                    answer(
                        &mut s,
                        "201 Created",
                        r#"{"domain_record":{"id":3352896,"type":"TXT"}}"#,
                    );
                } else if line.starts_with("DELETE /v2/domains/example.com/records/3352896 ") {
                    answer(&mut s, "204 No Content", "");
                } else {
                    answer(
                        &mut s,
                        "422 Unprocessable Entity",
                        r#"{"id":"unprocessable_entity","message":"unexpected"}"#,
                    );
                }
            }
        });
        (port, seen)
    }

    #[test]
    fn adds_and_removes_digitalocean_records() {
        let (port, seen) = fake_digitalocean();
        let dir = std::env::temp_dir().join(format!("dwarpal-do-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let token = dir.join("token");
        std::fs::write(&token, "do-tok\n").unwrap();
        let mut c = cfg(DnsProvider::Digitalocean);
        c.api_url = format!("http://127.0.0.1:{port}/v2");
        c.api_token_file = Some(token.display().to_string());
        let r = add(&c, "_acme-challenge.a.example.com", "abc").unwrap();
        assert_eq!(r.ids, Some(("example.com".into(), "3352896".into())));
        remove(&c, &r).unwrap();
        let lines: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|l| l.split(' ').take(2).collect::<Vec<_>>().join(" "))
            .collect();
        assert_eq!(
            lines,
            [
                "GET /v2/domains/_acme-challenge.a.example.com",
                "GET /v2/domains/a.example.com",
                "GET /v2/domains/example.com",
                "POST /v2/domains/example.com/records",
                "DELETE /v2/domains/example.com/records/3352896",
            ]
        );
        // A wrong token is refused with DigitalOcean's own message.
        std::fs::write(&token, "wrong").unwrap();
        let e = add(&c, "_acme-challenge.a.example.com", "abc").unwrap_err();
        assert!(e.to_string().contains("Unable to authenticate you"), "{e}");
        // A name in no domain of the account.
        std::fs::write(&token, "do-tok").unwrap();
        let e = add(&c, "_acme-challenge.other.org", "abc").unwrap_err();
        assert!(e.to_string().contains("no DigitalOcean domain"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A stand-in for Route 53 that holds one TXT record set and checks
    /// that every request is signed.
    type Lines = Arc<Mutex<Vec<String>>>;

    fn fake_route53() -> (u16, Lines, Lines) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let values = Arc::new(Mutex::new(Vec::<String>::new()));
        let (keep, state) = (Arc::clone(&seen), Arc::clone(&values));
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let text = read_request(&mut s);
                let line = text.lines().next().unwrap_or("").to_string();
                keep.lock().unwrap().push(line.clone());
                let signed = text.contains("authorization: AWS4-HMAC-SHA256 Credential=AKIDTEST/")
                    && text.contains("SignedHeaders=host;x-amz-date, Signature=")
                    && text.contains("x-amz-date: ");
                let path = line.split(' ').nth(1).unwrap_or("");
                let rrset = |v: &[String]| -> String {
                    let recs: String = v
                        .iter()
                        .map(|x| format!("<ResourceRecord><Value>{x}</Value></ResourceRecord>"))
                        .collect();
                    format!(
                        "<ListResourceRecordSetsResponse><ResourceRecordSets><ResourceRecordSet><Name>_acme-challenge.example.com.</Name><Type>TXT</Type><TTL>60</TTL><ResourceRecords>{recs}</ResourceRecords></ResourceRecordSet></ResourceRecordSets></ListResourceRecordSetsResponse>"
                    )
                };
                if !signed {
                    answer(
                        &mut s,
                        "403 Forbidden",
                        "<ErrorResponse><Error><Code>SignatureDoesNotMatch</Code><Message>bad signature</Message></Error></ErrorResponse>",
                    );
                } else if path == "/2013-04-01/hostedzonesbyname?dnsname=example.com&maxitems=10" {
                    // A private zone of the same name comes first.
                    answer(
                        &mut s,
                        "200 OK",
                        "<ListHostedZonesByNameResponse><HostedZones><HostedZone><Id>/hostedzone/ZPRIV</Id><Name>example.com.</Name><Config><PrivateZone>true</PrivateZone></Config></HostedZone><HostedZone><Id>/hostedzone/ZPUB</Id><Name>example.com.</Name><Config><PrivateZone>false</PrivateZone></Config></HostedZone></HostedZones></ListHostedZonesByNameResponse>",
                    );
                } else if path.starts_with("/2013-04-01/hostedzonesbyname?") {
                    // Route 53 lists from the name on, so the first zone
                    // can be a different one.
                    answer(
                        &mut s,
                        "200 OK",
                        "<ListHostedZonesByNameResponse><HostedZones><HostedZone><Id>/hostedzone/ZOTHER</Id><Name>example.net.</Name><Config><PrivateZone>false</PrivateZone></Config></HostedZone></HostedZones></ListHostedZonesByNameResponse>",
                    );
                } else if path
                    == "/2013-04-01/hostedzone/ZPUB/rrset?maxitems=1&name=_acme-challenge.example.com&type=TXT"
                {
                    let v = state.lock().unwrap().clone();
                    if v.is_empty() {
                        answer(
                            &mut s,
                            "200 OK",
                            "<ListResourceRecordSetsResponse><ResourceRecordSets><ResourceRecordSet><Name>www.example.com.</Name><Type>A</Type><TTL>300</TTL></ResourceRecordSet></ResourceRecordSets></ListResourceRecordSetsResponse>",
                        );
                    } else {
                        answer(&mut s, "200 OK", &rrset(&v));
                    }
                } else if line.starts_with("POST /2013-04-01/hostedzone/ZPUB/rrset/ ") {
                    let action = xml_tags(&text, "Action").remove(0);
                    let sent: Vec<String> = xml_tags(&text, "Value");
                    let mut v = state.lock().unwrap();
                    match action.as_str() {
                        "UPSERT" => *v = sent,
                        "DELETE" if *v == sent => v.clear(),
                        _ => {
                            answer(
                                &mut s,
                                "400 Bad Request",
                                "<ErrorResponse><Error><Code>InvalidChangeBatch</Code><Message>values do not match</Message></Error></ErrorResponse>",
                            );
                            continue;
                        }
                    }
                    answer(
                        &mut s,
                        "200 OK",
                        "<ChangeResourceRecordSetsResponse><ChangeInfo><Id>/change/C1</Id><Status>PENDING</Status></ChangeInfo></ChangeResourceRecordSetsResponse>",
                    );
                } else if path == "/2013-04-01/change/C1" {
                    answer(
                        &mut s,
                        "200 OK",
                        "<GetChangeResponse><ChangeInfo><Id>/change/C1</Id><Status>INSYNC</Status></ChangeInfo></GetChangeResponse>",
                    );
                } else {
                    answer(
                        &mut s,
                        "400 Bad Request",
                        "<ErrorResponse><Error><Message>unexpected</Message></Error></ErrorResponse>",
                    );
                }
            }
        });
        (port, seen, values)
    }

    #[test]
    fn adds_and_removes_route53_records() {
        let (port, seen, values) = fake_route53();
        let api = Route53 {
            base: Url::parse(&format!("http://127.0.0.1:{port}")).unwrap(),
            creds: AwsCredentials {
                key_id: "AKIDTEST".into(),
                secret: "secret".into(),
                session_token: None,
            },
        };
        let name = "_acme-challenge.example.com";
        let zone = api.zone_for(name).unwrap();
        assert_eq!(zone, "ZPUB");
        // A wildcard and its base name share the challenge name: both
        // values stay until each is removed.
        api.add_value(&zone, name, "v1").unwrap();
        api.add_value(&zone, name, "v2").unwrap();
        api.add_value(&zone, name, "v2").unwrap();
        assert_eq!(*values.lock().unwrap(), ["\"v1\"", "\"v2\""]);
        api.remove_value(&zone, name, "v1").unwrap();
        assert_eq!(*values.lock().unwrap(), ["\"v2\""]);
        api.remove_value(&zone, name, "v2").unwrap();
        assert!(values.lock().unwrap().is_empty());
        api.remove_value(&zone, name, "v2").unwrap();
        let posts = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.starts_with("POST"))
            .count();
        assert_eq!(posts, 4);
        // A name in no zone, and a bad signature, give clear errors.
        let e = api.zone_for("_acme-challenge.other.org").unwrap_err();
        assert!(
            e.to_string().contains("no public Route 53 hosted zone"),
            "{e}"
        );
        let bad = Route53 {
            creds: AwsCredentials {
                key_id: "OTHER".into(),
                secret: "s".into(),
                session_token: None,
            },
            ..api
        };
        let e = bad.zone_for(name).unwrap_err();
        assert!(e.to_string().contains("bad signature"), "{e}");
    }
}
