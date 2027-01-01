// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Upstream targets found by a service registry instead of listed in the
//! config: the ready endpoints of a Kubernetes Service, the healthy
//! instances of a Consul service, or DNS SRV records.
//!
//! A lookup that fails, or finds nothing, keeps what the last good one
//! found, so a registry that is down for a moment never empties an
//! upstream. The first lookup failing leaves the upstream with only its
//! listed `targets` until a later one works. Every call blocks, so call
//! it off the async threads.

use crate::config::{DiscoveryConfig, DiscoveryKind, KubernetesConfig};
use crate::http_client::{self, Url};
use crate::kube::{self, Client};
use serde_json::Value;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::{Mutex, RwLock};
use std::time::Duration;

/// Most targets one lookup may bring.
const MAX_TARGETS: usize = 4096;
/// Largest weight a target may get, as in `weights`.
const MAX_WEIGHT: u32 = 1000;

static KUBERNETES: RwLock<Option<KubernetesConfig>> = RwLock::new(None);

/// Sets the `[kubernetes]` settings lookups use. The runtime calls it on
/// each build.
pub fn set_kubernetes(cfg: Option<KubernetesConfig>) {
    *KUBERNETES.write().unwrap_or_else(|e| e.into_inner()) = cfg;
}

type Found = Vec<(SocketAddr, u32)>;

/// The last good answer for each upstream and discovery settings.
static LAST: Mutex<Option<HashMap<(String, String), Found>>> = Mutex::new(None);

fn cache_key(upstream: &str, d: &DiscoveryConfig) -> (String, String) {
    (
        upstream.to_string(),
        serde_json::to_string(d).unwrap_or_default(),
    )
}

/// The targets `d` finds for `upstream`, each with its weight. Never
/// fails: on a failed or empty lookup it gives the last good answer, or
/// none, and logs why.
pub fn lookup(upstream: &str, d: &DiscoveryConfig) -> Found {
    let key = cache_key(upstream, d);
    let fresh = match d.kind {
        DiscoveryKind::Kubernetes => {
            let cfg = KUBERNETES.read().unwrap_or_else(|e| e.into_inner()).clone();
            kubernetes(cfg.as_ref(), d)
        }
        DiscoveryKind::Consul => consul(d),
        DiscoveryKind::DnsSrv => dns_srv(&d.service),
    };
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let last = last.get_or_insert_with(HashMap::new);
    match fresh {
        Ok(mut found) if !found.is_empty() => {
            found.sort();
            found.dedup_by_key(|t| t.0);
            found.truncate(MAX_TARGETS);
            last.insert(key, found.clone());
            found
        }
        other => {
            let why = match other {
                Err(e) => e,
                Ok(_) => "it found no ready target".to_string(),
            };
            match last.get(&key) {
                Some(kept) => {
                    log::warn!(
                        "upstream '{upstream}': {} lookup of '{}' failed, keeping the {} targets it had: {why}",
                        kind_name(d.kind),
                        d.service,
                        kept.len()
                    );
                    kept.clone()
                }
                None => {
                    log::warn!(
                        "upstream '{upstream}': {} lookup of '{}' failed: {why}",
                        kind_name(d.kind),
                        d.service
                    );
                    Vec::new()
                }
            }
        }
    }
}

fn kind_name(k: DiscoveryKind) -> &'static str {
    match k {
        DiscoveryKind::Kubernetes => "Kubernetes",
        DiscoveryKind::Consul => "Consul",
        DiscoveryKind::DnsSrv => "DNS SRV",
    }
}

fn clamp_weight(w: u64) -> u32 {
    (w.min(u64::from(MAX_WEIGHT)) as u32).max(1)
}

// ---------------------------------------------------------------- Kubernetes

fn kubernetes(cfg: Option<&KubernetesConfig>, d: &DiscoveryConfig) -> Result<Found, String> {
    let client = Client::shared(cfg).map_err(|e| e.to_string())?;
    let ns = if d.namespace.is_empty() {
        client.namespace.clone()
    } else {
        d.namespace.clone()
    };
    // A port number names the Service's port; the EndpointSlices list the
    // target port under that port's name.
    let port_name: Option<String> = match d.port.parse::<u16>() {
        Ok(n) => {
            let svc = client
                .get(&format!("/api/v1/namespaces/{ns}/services/{}", d.service))
                .map_err(|e| match e {
                    kube::KubeError::NotFound => {
                        format!("there is no Service {ns}/{}", d.service)
                    }
                    e => e.to_string(),
                })?;
            Some(
                service_port_name(&svc, n)
                    .ok_or_else(|| format!("Service {ns}/{} has no port {n}", d.service))?,
            )
        }
        Err(_) if d.port.is_empty() => None,
        Err(_) => Some(d.port.clone()),
    };
    let slices = client
        .list(&format!(
            "/apis/discovery.k8s.io/v1/namespaces/{ns}/endpointslices?labelSelector={}",
            kube::query_escape(&format!("kubernetes.io/service-name={}", d.service))
        ))
        .map_err(|e| e.to_string())?;
    endpoints_from_slices(&slices, port_name.as_deref())
}

/// The name of a Service's port `n` ("" for a lone unnamed port).
pub fn service_port_name(svc: &Value, n: u16) -> Option<String> {
    svc.pointer("/spec/ports")?
        .as_array()?
        .iter()
        .find(|p| p.get("port").and_then(Value::as_u64) == Some(u64::from(n)))
        .map(|p| kube::s(p, "name").to_string())
}

/// The ready addresses in EndpointSlices, on the port of that name (or the
/// only port, when `port` is `None`).
pub fn endpoints_from_slices(slices: &[Value], port: Option<&str>) -> Result<Found, String> {
    let mut out = Vec::new();
    for slice in slices {
        if !matches!(kube::s(slice, "addressType"), "IPv4" | "IPv6") {
            continue;
        }
        let ports = slice
            .get("ports")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let chosen = match port {
            Some(name) => ports.iter().find(|p| kube::s(p, "name") == name),
            None if ports.len() == 1 => ports.first(),
            None if ports.is_empty() => None,
            None => {
                return Err(
                    "the Service has more than one port; name one with discovery.port".into(),
                );
            }
        };
        let Some(number) = chosen
            .and_then(|p| p.get("port"))
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p > 0)
        else {
            continue;
        };
        for ep in slice
            .get("endpoints")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            // Ready unset means ready; a terminating endpoint is not ready.
            let ready = ep
                .pointer("/conditions/ready")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            if !ready {
                continue;
            }
            for a in ep
                .get("addresses")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(ip) = a.as_str().and_then(|a| a.parse::<IpAddr>().ok()) {
                    out.push((SocketAddr::new(ip, number), 1));
                }
            }
        }
    }
    Ok(out)
}

// -------------------------------------------------------------------- Consul

fn consul(d: &DiscoveryConfig) -> Result<Found, String> {
    let base = if d.address.is_empty() {
        "http://127.0.0.1:8500"
    } else {
        d.address.trim_end_matches('/')
    };
    let mut url = format!(
        "{base}/v1/health/service/{}?passing=true",
        kube::query_escape(&d.service)
    );
    if !d.tag.is_empty() {
        url.push_str(&format!("&tag={}", kube::query_escape(&d.tag)));
    }
    if !d.datacenter.is_empty() {
        url.push_str(&format!("&dc={}", kube::query_escape(&d.datacenter)));
    }
    let url = Url::parse(&url)?;
    let token = if d.token_env.is_empty() {
        String::new()
    } else {
        crate::secrets::var(&d.token_env).ok_or_else(|| format!("{} is not set", d.token_env))?
    };
    let mut headers = vec![("accept", "application/json")];
    if !token.is_empty() {
        headers.push(("x-consul-token", token.as_str()));
    }
    let r = http_client::request("GET", &url, &headers, b"", Duration::from_secs(5))
        .map_err(|e| format!("cannot reach Consul at {base}: {e}"))?;
    if r.status != 200 {
        return Err(format!(
            "Consul answered {}: {}",
            r.status,
            String::from_utf8_lossy(&r.body)
                .chars()
                .take(200)
                .collect::<String>()
        ));
    }
    let v: Value = serde_json::from_slice(&r.body).map_err(|e| format!("bad JSON: {e}"))?;
    consul_targets(&v)
}

/// The targets in an answer of Consul's `/v1/health/service`.
pub fn consul_targets(v: &Value) -> Result<Found, String> {
    let entries = v.as_array().ok_or("Consul's answer is not a list")?;
    let mut out = Vec::new();
    for e in entries {
        let svc = e.get("Service").unwrap_or(&Value::Null);
        let Some(port) = svc
            .get("Port")
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p > 0)
        else {
            continue;
        };
        let addr = match kube::s(svc, "Address") {
            "" => kube::s(e.get("Node").unwrap_or(&Value::Null), "Address"),
            a => a,
        };
        if addr.is_empty() {
            continue;
        }
        let weight = clamp_weight(
            svc.pointer("/Weights/Passing")
                .and_then(Value::as_u64)
                .unwrap_or(1),
        );
        match addr.parse::<IpAddr>() {
            Ok(ip) => out.push((SocketAddr::new(ip, port), weight)),
            Err(_) => {
                if let Ok(addrs) = (addr, port).to_socket_addrs() {
                    out.extend(addrs.map(|a| (a, weight)));
                }
            }
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------- DNS SRV

/// An answer's SRV records, and the addresses it carried by name.
pub type SrvAnswer = (Vec<Srv>, HashMap<String, Vec<IpAddr>>);

/// One SRV record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Srv {
    pub priority: u16,
    pub weight: u16,
    pub port: u16,
    pub target: String,
}

fn dns_srv(name: &str) -> Result<Found, String> {
    let servers = nameservers();
    if servers.is_empty() {
        return Err("no name server in /etc/resolv.conf".into());
    }
    let mut last_err = String::new();
    for server in servers {
        match query(server, name) {
            Ok((records, glue)) => return Ok(srv_targets(records, &glue)),
            Err(e) => last_err = format!("{server}: {e}"),
        }
    }
    Err(last_err)
}

/// The lowest-priority records' targets, with the addresses the answer
/// carried for them, or looked up.
fn srv_targets(records: Vec<Srv>, glue: &HashMap<String, Vec<IpAddr>>) -> Found {
    let Some(best) = records.iter().map(|r| r.priority).min() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for r in records.into_iter().filter(|r| r.priority == best) {
        if r.port == 0 || r.target.is_empty() || r.target == "." {
            continue;
        }
        let weight = clamp_weight(u64::from(r.weight));
        let host = r.target.trim_end_matches('.').to_ascii_lowercase();
        match glue.get(&host) {
            Some(ips) => out.extend(ips.iter().map(|ip| (SocketAddr::new(*ip, r.port), weight))),
            None => {
                if let Ok(addrs) = (host.as_str(), r.port).to_socket_addrs() {
                    out.extend(addrs.map(|a| (a, weight)));
                }
            }
        }
    }
    out
}

fn nameservers() -> Vec<SocketAddr> {
    let text = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver"))
        .filter_map(|ip| ip.trim().split('%').next()?.parse::<IpAddr>().ok())
        .map(|ip| SocketAddr::new(ip, 53))
        .take(3)
        .collect()
}

const TYPE_A: u16 = 1;
const TYPE_AAAA: u16 = 28;
const TYPE_SRV: u16 = 33;

/// The query message for `name`'s SRV records.
pub fn srv_query(id: u16, name: &str) -> Result<Vec<u8>, String> {
    let mut q = Vec::with_capacity(32 + name.len());
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&[0x01, 0x00]); // recursion desired
    q.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]);
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(format!("'{name}' is not a DNS name"));
        }
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.push(0);
    q.extend_from_slice(&TYPE_SRV.to_be_bytes());
    q.extend_from_slice(&[0, 1]); // class IN
    Ok(q)
}

fn query(server: SocketAddr, name: &str) -> Result<SrvAnswer, String> {
    let mut id = [0u8; 2];
    let _ = getrandom::fill(&mut id);
    let id = u16::from_be_bytes(id);
    let msg = srv_query(id, name)?;
    let bind: SocketAddr = if server.is_ipv4() {
        (Ipv4Addr::UNSPECIFIED, 0).into()
    } else {
        (Ipv6Addr::UNSPECIFIED, 0).into()
    };
    let sock = UdpSocket::bind(bind).map_err(|e| e.to_string())?;
    sock.set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    sock.connect(server).map_err(|e| e.to_string())?;
    sock.send(&msg).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 4096];
    let n = loop {
        let n = sock.recv(&mut buf).map_err(|e| e.to_string())?;
        if n >= 2 && buf[..2] == id.to_be_bytes() {
            break n;
        }
    };
    let answer = &buf[..n];
    // Truncated: ask again over TCP.
    if answer.len() > 2 && answer[2] & 0x02 != 0 {
        let full = query_tcp(server, &msg)?;
        return parse_answer(&full, id);
    }
    parse_answer(answer, id)
}

fn query_tcp(server: SocketAddr, msg: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect_timeout(&server, Duration::from_secs(3))
        .map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    let mut out = (msg.len() as u16).to_be_bytes().to_vec();
    out.extend_from_slice(msg);
    s.write_all(&out).map_err(|e| e.to_string())?;
    let mut len = [0u8; 2];
    s.read_exact(&mut len).map_err(|e| e.to_string())?;
    let mut body = vec![0u8; usize::from(u16::from_be_bytes(len))];
    s.read_exact(&mut body).map_err(|e| e.to_string())?;
    Ok(body)
}

/// The SRV records of an answer, and the A and AAAA records it carried,
/// by lowercase name.
pub fn parse_answer(m: &[u8], id: u16) -> Result<SrvAnswer, String> {
    let short = || "the DNS answer is cut short".to_string();
    if m.len() < 12 || m[..2] != id.to_be_bytes() {
        return Err(short());
    }
    match m[3] & 0x0f {
        0 => {}
        3 => return Err("no such name".into()),
        rc => return Err(format!("the name server answered with error {rc}")),
    }
    let count = |i: usize| usize::from(u16::from_be_bytes([m[i], m[i + 1]]));
    let (qd, an, ns, ar) = (count(4), count(6), count(8), count(10));
    let mut at = 12;
    for _ in 0..qd {
        at = read_name(m, at)?.1 + 4;
    }
    let mut srv = Vec::new();
    let mut glue: HashMap<String, Vec<IpAddr>> = HashMap::new();
    for _ in 0..an + ns + ar {
        let (owner, next) = read_name(m, at)?;
        let head = m.get(next..next + 10).ok_or_else(short)?;
        let rtype = u16::from_be_bytes([head[0], head[1]]);
        let len = usize::from(u16::from_be_bytes([head[8], head[9]]));
        let data_at = next + 10;
        let data = m.get(data_at..data_at + len).ok_or_else(short)?;
        match rtype {
            TYPE_SRV if data.len() >= 7 => {
                let n = |i: usize| u16::from_be_bytes([data[i], data[i + 1]]);
                srv.push(Srv {
                    priority: n(0),
                    weight: n(2),
                    port: n(4),
                    target: read_name(m, data_at + 6)?.0,
                });
            }
            TYPE_A if data.len() == 4 => {
                let ip = IpAddr::from([data[0], data[1], data[2], data[3]]);
                glue.entry(owner).or_default().push(ip);
            }
            TYPE_AAAA if data.len() == 16 => {
                let mut b = [0u8; 16];
                b.copy_from_slice(data);
                glue.entry(owner).or_default().push(IpAddr::from(b));
            }
            _ => {}
        }
        at = data_at + len;
    }
    Ok((srv, glue))
}

/// A name at `at`, lowercase and without the final dot, and where the
/// record goes on after it. Follows compression pointers, a bounded number
/// of times.
fn read_name(m: &[u8], mut at: usize) -> Result<(String, usize), String> {
    let short = || "the DNS answer is cut short".to_string();
    let mut name = String::new();
    let mut end = None;
    for _ in 0..128 {
        let len = *m.get(at).ok_or_else(short)?;
        match len {
            0 => return Ok((name, end.unwrap_or(at + 1))),
            l if l & 0xc0 == 0xc0 => {
                let lo = *m.get(at + 1).ok_or_else(short)?;
                end.get_or_insert(at + 2);
                at = (usize::from(l & 0x3f) << 8) | usize::from(lo);
            }
            l if l < 64 => {
                let label = m.get(at + 1..at + 1 + usize::from(l)).ok_or_else(short)?;
                if !name.is_empty() {
                    name.push('.');
                }
                name.push_str(&String::from_utf8_lossy(label).to_ascii_lowercase());
                at += 1 + usize::from(l);
            }
            _ => return Err("bad name in the DNS answer".into()),
        }
    }
    Err("the DNS answer loops".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_ready_endpoints_on_the_named_port() {
        let slices = vec![
            json!({
                "addressType": "IPv4",
                "ports": [{"name": "http", "port": 8080}, {"name": "metrics", "port": 9090}],
                "endpoints": [
                    {"addresses": ["10.0.0.1"], "conditions": {"ready": true}},
                    {"addresses": ["10.0.0.2"], "conditions": {"ready": false, "terminating": true}},
                    {"addresses": ["10.0.0.3"]},
                ]
            }),
            json!({
                "addressType": "FQDN",
                "ports": [{"name": "http", "port": 80}],
                "endpoints": [{"addresses": ["db.example.com"]}]
            }),
        ];
        let got = endpoints_from_slices(&slices, Some("http")).unwrap();
        assert_eq!(
            got,
            vec![
                ("10.0.0.1:8080".parse().unwrap(), 1),
                ("10.0.0.3:8080".parse().unwrap(), 1)
            ]
        );
        assert!(endpoints_from_slices(&slices, None).is_err());
        let one = vec![json!({
            "addressType": "IPv6",
            "ports": [{"port": 80}],
            "endpoints": [{"addresses": ["fd00::1"]}]
        })];
        assert_eq!(
            endpoints_from_slices(&one, None).unwrap(),
            vec![("[fd00::1]:80".parse().unwrap(), 1)]
        );
        assert_eq!(
            endpoints_from_slices(&one, Some("")).unwrap().len(),
            1,
            "an unnamed port is named \"\""
        );
    }

    #[test]
    fn maps_service_port_numbers_to_names() {
        let svc = json!({"spec": {"ports": [{"name": "web", "port": 80, "targetPort": 8080}, {"port": 81}]}});
        assert_eq!(service_port_name(&svc, 80).as_deref(), Some("web"));
        assert_eq!(service_port_name(&svc, 81).as_deref(), Some(""));
        assert_eq!(service_port_name(&svc, 82), None);
    }

    #[test]
    fn reads_consul_health_answers() {
        let v = json!([
            {"Node": {"Address": "10.1.0.1"}, "Service": {"Address": "", "Port": 7000, "Weights": {"Passing": 5}}},
            {"Node": {"Address": "10.1.0.2"}, "Service": {"Address": "10.2.0.2", "Port": 7001}},
            {"Node": {"Address": "10.1.0.3"}, "Service": {"Address": "10.2.0.3", "Port": 0}},
            {"Node": {"Address": "10.1.0.4"}, "Service": {"Port": 7002, "Weights": {"Passing": 50000}}},
        ]);
        assert_eq!(
            consul_targets(&v).unwrap(),
            vec![
                ("10.1.0.1:7000".parse().unwrap(), 5),
                ("10.2.0.2:7001".parse().unwrap(), 1),
                ("10.1.0.4:7002".parse().unwrap(), 1000),
            ]
        );
        assert!(consul_targets(&json!({})).is_err());
    }

    /// An answer as a name server would send it, with a compressed target
    /// name and its A record in the additional section.
    fn srv_answer(id: u16) -> Vec<u8> {
        let mut m = srv_query(id, "_http._tcp.api.example.com").unwrap();
        m[2] = 0x81;
        m[3] = 0x80;
        m[7] = 3; // three answers
        m[11] = 1; // one additional
        let rr = |m: &mut Vec<u8>, prio: u16, weight: u16, port: u16, host: &str| {
            m.extend_from_slice(&[0xc0, 12]); // the question's name
            m.extend_from_slice(&TYPE_SRV.to_be_bytes());
            m.extend_from_slice(&[0, 1, 0, 0, 0, 30]);
            let mut data = Vec::new();
            for n in [prio, weight, port] {
                data.extend_from_slice(&n.to_be_bytes());
            }
            for l in host.split('.') {
                data.push(l.len() as u8);
                data.extend_from_slice(l.as_bytes());
            }
            data.push(0);
            m.extend_from_slice(&(data.len() as u16).to_be_bytes());
            m.extend_from_slice(&data);
        };
        rr(&mut m, 10, 60, 8080, "a.api.example.com");
        rr(&mut m, 10, 0, 8081, "b.api.example.com");
        rr(&mut m, 20, 5, 9000, "backup.api.example.com");
        // A record for a.api.example.com.
        for l in ["a", "api", "example", "com"] {
            m.push(l.len() as u8);
            m.extend_from_slice(l.as_bytes());
        }
        m.push(0);
        m.extend_from_slice(&TYPE_A.to_be_bytes());
        m.extend_from_slice(&[0, 1, 0, 0, 0, 30, 0, 4, 10, 9, 8, 7]);
        m
    }

    #[test]
    fn parses_srv_answers() {
        let (srv, glue) = parse_answer(&srv_answer(7), 7).unwrap();
        assert_eq!(srv.len(), 3);
        assert_eq!(
            srv[0],
            Srv {
                priority: 10,
                weight: 60,
                port: 8080,
                target: "a.api.example.com".into()
            }
        );
        assert_eq!(glue["a.api.example.com"], vec![IpAddr::from([10, 9, 8, 7])]);
        assert!(
            parse_answer(&srv_answer(7), 8).is_err(),
            "another query's id"
        );
        let mut cut = srv_answer(7);
        cut.truncate(cut.len() - 3);
        assert!(parse_answer(&cut, 7).is_err());
    }

    #[test]
    fn srv_uses_the_lowest_priority_only() {
        let (srv, mut glue) = parse_answer(&srv_answer(1), 1).unwrap();
        glue.insert(
            "b.api.example.com".into(),
            vec![IpAddr::from([10, 9, 8, 6])],
        );
        let got = srv_targets(srv, &glue);
        assert_eq!(
            got,
            vec![
                ("10.9.8.7:8080".parse().unwrap(), 60),
                ("10.9.8.6:8081".parse().unwrap(), 1),
            ]
        );
    }

    #[test]
    fn rejects_looping_names() {
        let mut m = vec![0u8; 12];
        m.extend_from_slice(&[0xc0, 12]);
        assert!(read_name(&m, 12).is_err());
    }

    #[test]
    fn keeps_the_last_good_answer() {
        let d = DiscoveryConfig {
            kind: DiscoveryKind::Consul,
            service: "keep".into(),
            namespace: String::new(),
            port: String::new(),
            address: "http://127.0.0.1:1".into(),
            tag: String::new(),
            datacenter: String::new(),
            token_env: String::new(),
            refresh_secs: 10,
        };
        assert!(lookup("u-keep", &d).is_empty(), "nothing to keep yet");
        let good = vec![("10.0.0.9:80".parse().unwrap(), 1)];
        LAST.lock()
            .unwrap()
            .get_or_insert_with(HashMap::new)
            .insert(cache_key("u-keep", &d), good.clone());
        assert_eq!(lookup("u-keep", &d), good);
    }
}
