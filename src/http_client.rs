// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! A small blocking HTTP/1.1 client for the gateway's own calls out: the
//! trace exporter and DNS provider APIs. One request per connection, over
//! plain TCP or TLS checked against the system's trusted certificates.
//! Not for the proxy path.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

/// Where requests go: an `http://` or `https://` URL's parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    /// The host header: host, and port when it is not the default.
    pub authority: String,
    /// Path and query, `/` when empty.
    pub path: String,
}

impl Url {
    pub fn parse(url: &str) -> Result<Url, String> {
        let bad = || format!("'{url}' is not an http:// or https:// URL");
        let uri: http::Uri = url.parse().map_err(|_| bad())?;
        let tls = match uri.scheme_str() {
            Some("http") => false,
            Some("https") => true,
            _ => return Err(bad()),
        };
        let auth = uri.authority().ok_or_else(bad)?;
        if auth.as_str().contains('@') {
            return Err(format!("'{url}' must not hold a user name or password"));
        }
        let host = auth.host().trim_start_matches('[').trim_end_matches(']');
        if host.is_empty() {
            return Err(bad());
        }
        Ok(Url {
            tls,
            host: host.to_string(),
            port: auth.port_u16().unwrap_or(if tls { 443 } else { 80 }),
            authority: auth.as_str().to_string(),
            path: match uri.path_and_query().map(|p| p.as_str()) {
                None | Some("") => "/".to_string(),
                Some(p) => p.to_string(),
            },
        })
    }

    /// True for a loopback host: `localhost`, 127.x or ::1.
    pub fn is_loopback(&self) -> bool {
        self.host.eq_ignore_ascii_case("localhost")
            || self
                .host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    }
}

/// A response: status and body.
#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

trait Stream: Read + Write {}
impl<T: Read + Write> Stream for T {}

/// Sends one request and reads the whole response.
pub fn request(
    method: &str,
    url: &Url,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
) -> io::Result<Response> {
    request_with(method, url, headers, body, timeout, None, MAX_BODY)
}

/// Largest response body [`request`] reads.
pub const MAX_BODY: usize = 4 << 20;

/// Like [`request`], with TLS settings of its own (such as a private
/// certificate authority, for the Kubernetes API) and a body limit.
pub fn request_with(
    method: &str,
    url: &Url,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
    tls: Option<std::sync::Arc<rustls::ClientConfig>>,
    max_body: usize,
) -> io::Result<Response> {
    let addr = (url.host.as_str(), url.port)
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| io::Error::other(format!("{} has no address", url.host)))?;
    let tcp = TcpStream::connect_timeout(&addr, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    let _ = tcp.set_nodelay(true);
    let mut req = Vec::with_capacity(256 + body.len());
    let _ = write!(
        req,
        "{method} {} HTTP/1.1\r\nhost: {}\r\ncontent-length: {}\r\nconnection: close\r\nuser-agent: dwarpal/{}\r\n",
        url.path,
        url.authority,
        body.len(),
        env!("CARGO_PKG_VERSION")
    );
    for (k, v) in headers {
        let _ = write!(req, "{k}: {v}\r\n");
    }
    req.extend_from_slice(b"\r\n");
    req.extend_from_slice(body);
    let mut s: Box<dyn Stream> = if url.tls {
        let config = match tls {
            Some(c) => c,
            None => crate::fastcore::tls_config()?,
        };
        let name = rustls::pki_types::ServerName::try_from(url.host.clone())
            .map_err(|e| io::Error::other(e.to_string()))?;
        let conn = rustls::ClientConnection::new(config, name).map_err(io::Error::other)?;
        Box::new(rustls::StreamOwned::new(conn, tcp))
    } else {
        Box::new(tcp)
    };
    s.write_all(&req)?;
    s.flush()?;
    read_response(&mut s, max_body)
}

/// Reads a response to the end of its body: by content length, chunked, or
/// until the connection closes. Bodies past `max` bytes are refused.
fn read_response<R: Read + ?Sized>(r: &mut R, max: usize) -> io::Result<Response> {
    let max_body = max;
    let mut all = Vec::new();
    let mut buf = [0u8; 8192];
    let head_end = loop {
        if let Some(p) = all.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        if all.len() > 64 * 1024 {
            return Err(io::Error::other("response head too large"));
        }
        let n = read_some(r, &mut buf)?;
        if n == 0 {
            return Err(io::Error::other("the server sent no HTTP answer"));
        }
        all.extend_from_slice(&buf[..n]);
    };
    let head = String::from_utf8_lossy(&all[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .ok_or_else(|| io::Error::other("the server sent no HTTP status"))?;
    let mut length: Option<usize> = None;
    let mut chunked = false;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            let (k, v) = (k.trim(), v.trim());
            if k.eq_ignore_ascii_case("content-length") {
                length = v.parse().ok();
            } else if k.eq_ignore_ascii_case("transfer-encoding") {
                chunked = v.to_ascii_lowercase().contains("chunked");
            }
        }
    }
    let mut rest = all.split_off(head_end + 4);
    let mut fill = |rest: &mut Vec<u8>, want: usize| -> io::Result<bool> {
        while rest.len() < want {
            if rest.len() > max_body {
                return Err(io::Error::other("response body too large"));
            }
            let n = read_some(r, &mut buf)?;
            if n == 0 {
                return Ok(false);
            }
            rest.extend_from_slice(&buf[..n]);
        }
        Ok(true)
    };
    let body = if chunked {
        let mut out = Vec::new();
        let mut at = 0;
        loop {
            // Read until the chunk-size line is in.
            let line_end = loop {
                if let Some(p) = rest[at..].windows(2).position(|w| w == b"\r\n") {
                    break at + p;
                }
                let want = rest.len() + 1;
                if !fill(&mut rest, want)? {
                    return Err(io::Error::other("chunked body cut short"));
                }
            };
            let size_text = String::from_utf8_lossy(&rest[at..line_end]).to_string();
            let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)
                .map_err(|_| io::Error::other("bad chunk size"))?;
            at = line_end + 2;
            if size == 0 {
                break out;
            }
            if out.len() + size > max_body {
                return Err(io::Error::other("response body too large"));
            }
            if !fill(&mut rest, at + size + 2)? {
                return Err(io::Error::other("chunked body cut short"));
            }
            out.extend_from_slice(&rest[at..at + size]);
            at += size + 2;
        }
    } else if let Some(n) = length {
        if n > max_body {
            return Err(io::Error::other("response body too large"));
        }
        if !fill(&mut rest, n)? {
            return Err(io::Error::other("response body cut short"));
        }
        rest.truncate(n);
        rest
    } else {
        fill(&mut rest, usize::MAX)?;
        rest
    };
    Ok(Response { status, body })
}

fn read_some<R: Read + ?Sized>(r: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    match r.read(buf) {
        // A TLS peer that closes without close_notify still sent its answer.
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(raw: &[u8]) -> io::Result<Response> {
        read_response(&mut &raw[..], MAX_BODY)
    }

    #[test]
    fn reads_lengths_chunks_and_closes() {
        let r = read(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nokEXTRA").unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, &b"ok"[..]));
        let r = read(b"HTTP/1.1 201 Created\r\nTransfer-Encoding: chunked\r\n\r\n3;x=y\r\nabc\r\n2\r\nde\r\n0\r\n\r\n")
            .unwrap();
        assert_eq!((r.status, r.body.as_slice()), (201, &b"abcde"[..]));
        let r = read(b"HTTP/1.0 404 Not Found\r\n\r\nuntil close").unwrap();
        assert_eq!((r.status, r.body.as_slice()), (404, &b"until close"[..]));
        assert!(read(b"HTTP/1.1 200 OK\r\ncontent-length: 9\r\n\r\nshort").is_err());
        assert!(read(b"nothing").is_err());
    }

    #[test]
    fn parses_urls() {
        let u = Url::parse("https://api.example.com/client/v4").unwrap();
        assert_eq!(
            (u.tls, u.host.as_str(), u.port, u.path.as_str()),
            (true, "api.example.com", 443, "/client/v4")
        );
        assert!(!u.is_loopback());
        let u = Url::parse("http://127.0.0.1:8080").unwrap();
        assert_eq!((u.port, u.path.as_str()), (8080, "/"));
        assert!(u.is_loopback());
        assert!(Url::parse("ftp://x").is_err());
        assert!(Url::parse("http://a:b@x").is_err());
    }
}
