// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! A small HTTP/3 load generator for `bench/run.sh` (SCHEME=h3).
//!
//! `oha` sends a GREASE frame (a reserved frame type, allowed by RFC 9114)
//! on every request stream, and NGINX 1.29.8 reset proxied GET requests
//! that carried one in our tests. This client sends none, so every gateway
//! can be measured.
//!
//! Usage: h3load <https-url> <connections> <seconds> <ca.pem>
//!
//! Each connection sends one request at a time for the given time and
//! prints a summary as JSON in the shape `bench/report.py` reads from `oha`.

use bytes::Buf;
use std::collections::BTreeMap;
use std::net::ToSocketAddrs;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Tally {
    latencies_us: Vec<u32>,
    codes: BTreeMap<u16, u64>,
    errors: BTreeMap<String, u64>,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 5 {
        eprintln!("usage: h3load <https-url> <connections> <seconds> <ca.pem>");
        std::process::exit(2);
    }
    let uri: http::Uri = args[1].parse().expect("url");
    let conns: usize = args[2].parse().expect("connections");
    let secs: f64 = args[3].trim_end_matches('s').parse().expect("seconds");
    let ca = std::fs::read(&args[4]).expect("ca file");

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    let (elapsed, tally) = local.block_on(&rt, run(uri, conns, Duration::from_secs_f64(secs), ca));

    let mut lat = tally.latencies_us;
    lat.sort_unstable();
    let pct = |p: f64| {
        if lat.is_empty() {
            0.0
        } else {
            let i = ((lat.len() as f64 * p).ceil() as usize).clamp(1, lat.len()) - 1;
            lat[i] as f64 / 1e6
        }
    };
    let done = lat.len() as f64;
    let out = serde_json::json!({
        "summary": { "requestsPerSec": done / elapsed.as_secs_f64() },
        "latencyPercentiles": { "p50": pct(0.50), "p99": pct(0.99) },
        "statusCodeDistribution": tally.codes.iter().map(|(k, v)| (k.to_string(), v)).collect::<BTreeMap<_, _>>(),
        "errorDistribution": tally.errors,
    });
    println!("{out}");
}

async fn run(uri: http::Uri, conns: usize, duration: Duration, ca: Vec<u8>) -> (Duration, Tally) {
    let mut roots = rustls::RootCertStore::empty();
    let mut reader = std::io::BufReader::new(&ca[..]);
    for cert in rustls_pemfile_certs(&mut reader) {
        roots.add(cert).expect("CA certificate");
    }
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
    let config = quinn::ClientConfig::new(Arc::new(crypto));

    let host = uri.host().expect("host").to_string();
    let port = uri.port_u16().unwrap_or(443);
    let addr = (host.as_str(), port)
        .to_socket_addrs()
        .expect("address")
        .find(|a| a.is_ipv4())
        .expect("IPv4 address");

    let start = Instant::now();
    let deadline = start + duration;
    let mut tasks = Vec::new();
    for _ in 0..conns {
        let (config, host, uri) = (config.clone(), host.clone(), uri.clone());
        tasks.push(tokio::task::spawn_local(async move {
            let mut t = Tally {
                latencies_us: Vec::new(),
                codes: BTreeMap::new(),
                errors: BTreeMap::new(),
            };
            if let Err(e) = one_connection(config, addr, &host, &uri, deadline, &mut t).await {
                *t.errors.entry(e).or_default() += 1;
            }
            t
        }));
    }
    let mut all = Tally {
        latencies_us: Vec::new(),
        codes: BTreeMap::new(),
        errors: BTreeMap::new(),
    };
    for task in tasks {
        let t = task.await.unwrap();
        all.latencies_us.extend(t.latencies_us);
        for (k, v) in t.codes {
            *all.codes.entry(k).or_default() += v;
        }
        for (k, v) in t.errors {
            *all.errors.entry(k).or_default() += v;
        }
    }
    (start.elapsed(), all)
}

async fn one_connection(
    config: quinn::ClientConfig,
    addr: std::net::SocketAddr,
    host: &str,
    uri: &http::Uri,
    deadline: Instant,
    t: &mut Tally,
) -> Result<(), String> {
    let mut endpoint =
        quinn::Endpoint::client("0.0.0.0:0".parse().unwrap()).map_err(|e| e.to_string())?;
    endpoint.set_default_client_config(config);
    let conn = endpoint
        .connect(addr, host)
        .map_err(|e| e.to_string())?
        .await
        .map_err(|e| e.to_string())?;
    let (mut driver, mut send) = h3::client::builder()
        .send_grease(false)
        .build::<_, _, bytes::Bytes>(h3_quinn::Connection::new(conn))
        .await
        .map_err(|e| e.to_string())?;
    tokio::task::spawn_local(async move {
        let _ = std::future::poll_fn(|cx| driver.poll_close(cx)).await;
    });
    while Instant::now() < deadline {
        let began = Instant::now();
        let req = http::Request::get(uri.clone()).body(()).unwrap();
        let result = async {
            let mut stream = send.send_request(req).await.map_err(|e| e.to_string())?;
            stream.finish().await.map_err(|e| e.to_string())?;
            let resp = stream.recv_response().await.map_err(|e| e.to_string())?;
            while let Some(mut data) = stream.recv_data().await.map_err(|e| e.to_string())? {
                data.advance(data.remaining());
            }
            Ok::<u16, String>(resp.status().as_u16())
        }
        .await;
        match result {
            Ok(code) => {
                t.latencies_us
                    .push(began.elapsed().as_micros().min(u32::MAX as u128) as u32);
                *t.codes.entry(code).or_default() += 1;
            }
            Err(e) => *t.errors.entry(e).or_default() += 1,
        }
    }
    Ok(())
}

/// Reads the PEM certificates in `r`.
fn rustls_pemfile_certs(
    r: &mut dyn std::io::BufRead,
) -> Vec<rustls::pki_types::CertificateDer<'static>> {
    use rustls::pki_types::pem::PemObject;
    let mut text = Vec::new();
    r.read_to_end(&mut text).expect("read CA");
    rustls::pki_types::CertificateDer::pem_slice_iter(&text)
        .collect::<Result<Vec<_>, _>>()
        .expect("PEM certificates")
}
