// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! A small blocking SMTP client for alert emails: one message per
//! connection, over STARTTLS, TLS from the start, or (on loopback only)
//! plain TCP, with AUTH PLAIN or LOGIN. Certificates are checked against
//! the system's trusted roots. Not for the proxy path.

use crate::config::{AlertEmailConfig, SmtpSecurity, email_address};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use rustls::pki_types::ServerName;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

/// One email to send to every address in `to`.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub subject: String,
    /// Plain text. Line endings are made CRLF on the way out.
    pub body: String,
}

/// Longest reply the client reads from the server.
const MAX_REPLY: usize = 64 * 1024;

enum Conn {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
    /// Only between taking the plain stream and wrapping it in TLS.
    Gone,
}

impl Conn {
    fn stream(&mut self) -> io::Result<&mut dyn ReadWrite> {
        match self {
            Conn::Plain(s) => Ok(s),
            Conn::Tls(s) => Ok(s.as_mut()),
            Conn::Gone => Err(io::Error::other("connection lost")),
        }
    }
}

trait ReadWrite: Read + Write {}
impl<T: Read + Write> ReadWrite for T {}

struct Session {
    conn: Conn,
    /// Bytes read past the end of the last reply.
    buf: Vec<u8>,
    host: String,
    tls: Arc<rustls::ClientConfig>,
}

/// A reply: its three digit code and the text of each line.
#[derive(Debug)]
struct Reply {
    code: u16,
    lines: Vec<String>,
}

fn smtp_error(step: &str, r: &Reply) -> io::Error {
    io::Error::other(format!(
        "SMTP server refused {step}: {} {}",
        r.code,
        r.lines.join(" ").chars().take(300).collect::<String>()
    ))
}

impl Session {
    fn read_reply(&mut self) -> io::Result<Reply> {
        let mut lines = Vec::new();
        loop {
            let line = loop {
                if let Some(p) = self.buf.windows(2).position(|w| w == b"\r\n") {
                    let line: Vec<u8> = self.buf.drain(..p + 2).collect();
                    break String::from_utf8_lossy(&line[..p]).into_owned();
                }
                if self.buf.len() > MAX_REPLY {
                    return Err(io::Error::other("SMTP reply too long"));
                }
                let mut chunk = [0u8; 4096];
                let n = match self.conn.stream()?.read(&mut chunk) {
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => 0,
                    other => other?,
                };
                if n == 0 {
                    return Err(io::Error::other("the SMTP server closed the connection"));
                }
                self.buf.extend_from_slice(&chunk[..n]);
            };
            let code = line
                .get(..3)
                .and_then(|c| c.parse::<u16>().ok())
                .ok_or_else(|| io::Error::other(format!("not an SMTP reply: {line:.100}")))?;
            let more = line.as_bytes().get(3) == Some(&b'-');
            lines.push(line.get(4..).unwrap_or("").to_string());
            if !more {
                return Ok(Reply { code, lines });
            }
            if lines.len() > 200 {
                return Err(io::Error::other("SMTP reply has too many lines"));
            }
        }
    }

    fn send_raw(&mut self, bytes: &[u8]) -> io::Result<()> {
        let s = self.conn.stream()?;
        s.write_all(bytes)?;
        s.flush()
    }

    /// Sends one command and reads its reply, which must have one of `ok`.
    fn command(&mut self, line: &str, step: &str, ok: &[u16]) -> io::Result<Reply> {
        self.send_raw(format!("{line}\r\n").as_bytes())?;
        let r = self.read_reply()?;
        if ok.contains(&r.code) {
            Ok(r)
        } else {
            Err(smtp_error(step, &r))
        }
    }

    fn start_tls(&mut self) -> io::Result<()> {
        if !self.buf.is_empty() {
            // Anything sent before the handshake could be injected.
            return Err(io::Error::other(
                "the SMTP server sent data before the TLS handshake",
            ));
        }
        let Conn::Plain(tcp) = std::mem::replace(&mut self.conn, Conn::Gone) else {
            return Err(io::Error::other("already on TLS"));
        };
        let name =
            ServerName::try_from(self.host.clone()).map_err(|e| io::Error::other(e.to_string()))?;
        let tls =
            rustls::ClientConnection::new(Arc::clone(&self.tls), name).map_err(io::Error::other)?;
        let mut s = rustls::StreamOwned::new(tls, tcp);
        // Finish the handshake now, so a bad certificate fails here.
        while s.conn.is_handshaking() {
            s.conn.complete_io(&mut s.sock)?;
        }
        self.conn = Conn::Tls(Box::new(s));
        Ok(())
    }
}

/// Connects to the first of the host's addresses that answers, so one that
/// cannot be reached (often the IPv6 one) does not stop the email.
fn connect(host: &str, port: u16, timeout: Duration) -> io::Result<TcpStream> {
    let mut last = io::Error::other(format!("{host} has no address"));
    for addr in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(tcp) => return Ok(tcp),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The EHLO name: our address as an address literal.
fn ehlo_name(tcp: &TcpStream) -> String {
    match tcp.local_addr().map(|a| a.ip()) {
        Ok(std::net::IpAddr::V4(ip)) => format!("[{ip}]"),
        Ok(std::net::IpAddr::V6(ip)) => format!("[IPv6:{ip}]"),
        Err(_) => "[127.0.0.1]".to_string(),
    }
}

/// True if the EHLO reply lists `ext` (case is ignored).
fn has_ext(ehlo: &Reply, ext: &str) -> bool {
    ehlo.lines.iter().skip(1).any(|l| {
        l.split_whitespace()
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case(ext))
    })
}

/// The AUTH mechanisms the EHLO reply lists, upper case.
fn auth_mechanisms(ehlo: &Reply) -> Vec<String> {
    ehlo.lines
        .iter()
        .skip(1)
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            w.next()
                .filter(|k| k.eq_ignore_ascii_case("AUTH"))
                .map(|_| w.map(str::to_ascii_uppercase).collect::<Vec<_>>())
        })
        .flatten()
        .collect()
}

/// A header value: as is when ASCII, else RFC 2047 encoded words, each
/// short enough for the 75 character limit.
fn header_text(s: &str) -> String {
    if s.is_ascii() {
        s.to_string()
    } else {
        let mut words = vec![String::new()];
        for c in s.chars() {
            if words.last().is_some_and(|w| w.len() + c.len_utf8() > 45) {
                words.push(String::new());
            }
            words.last_mut().expect("never empty").push(c);
        }
        words
            .iter()
            .map(|w| format!("=?UTF-8?B?{}?=", B64.encode(w)))
            .collect::<Vec<_>>()
            .join("\r\n ")
    }
}

/// The whole message as sent after DATA: headers, a blank line, the body
/// with CRLF line endings and dot-stuffed, and the closing dot.
pub fn render(cfg: &AlertEmailConfig, msg: &Message, date_secs: i64, id: &str) -> String {
    let mut out = String::with_capacity(512 + msg.body.len());
    let from = match email_address(&cfg.from) {
        a if a == cfg.from => a.to_string(),
        a => {
            let name = cfg.from[..cfg.from.rfind('<').unwrap_or(0)].trim();
            let name = name.replace(['"', '\\'], "");
            if name.is_ascii() {
                format!("\"{name}\" <{a}>")
            } else {
                format!("{} <{a}>", header_text(&name))
            }
        }
    };
    let subject: String = msg
        .subject
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    out.push_str(&format!("From: {from}\r\n"));
    out.push_str(&format!("To: {}\r\n", cfg.to.join(", ")));
    out.push_str(&format!("Subject: {}\r\n", header_text(&subject)));
    out.push_str(&format!(
        "Date: {}\r\n",
        crate::access_log::format_rfc2822(date_secs)
    ));
    out.push_str(&format!(
        "Message-ID: <{id}@{}>\r\n",
        email_address(&cfg.from)
            .rsplit('@')
            .next()
            .unwrap_or("dwarpal")
    ));
    out.push_str("MIME-Version: 1.0\r\n");
    out.push_str("Content-Type: text/plain; charset=utf-8\r\n");
    out.push_str("Content-Transfer-Encoding: 8bit\r\n");
    out.push_str("Auto-Submitted: auto-generated\r\n");
    out.push_str(&format!(
        "X-Mailer: dwarpal/{}\r\n",
        env!("CARGO_PKG_VERSION")
    ));
    out.push_str("\r\n");
    for line in msg.body.replace("\r\n", "\n").split('\n') {
        if line.starts_with('.') {
            out.push('.');
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.push_str(".\r\n");
    out
}

/// Sends `msg` to every address in `cfg.to`. `password` is the SMTP
/// password, read from `cfg.password_env` by the caller. Returns the
/// addresses the server refused, if it took at least one.
pub fn send(
    cfg: &AlertEmailConfig,
    password: Option<&str>,
    msg: &Message,
) -> io::Result<Vec<String>> {
    send_with(cfg, password, msg, crate::fastcore::tls_config()?)
}

/// `send`, trusting the roots in `tls`, so tests can use their own CA.
pub fn send_with(
    cfg: &AlertEmailConfig,
    password: Option<&str>,
    msg: &Message,
    tls: Arc<rustls::ClientConfig>,
) -> io::Result<Vec<String>> {
    let timeout = Duration::from_secs(cfg.timeout_secs);
    let tcp = connect(&cfg.smtp_host, cfg.smtp_port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    let _ = tcp.set_nodelay(true);
    let helo = ehlo_name(&tcp);
    let mut s = Session {
        conn: Conn::Plain(tcp),
        buf: Vec::new(),
        host: cfg.smtp_host.clone(),
        tls,
    };
    if cfg.security == SmtpSecurity::Tls {
        s.start_tls()?;
    }
    let greeting = s.read_reply()?;
    if greeting.code != 220 {
        return Err(smtp_error("the connection", &greeting));
    }
    let mut ehlo = s.command(&format!("EHLO {helo}"), "EHLO", &[250])?;
    if cfg.security == SmtpSecurity::Starttls {
        if !has_ext(&ehlo, "STARTTLS") {
            return Err(io::Error::other(
                "the SMTP server does not offer STARTTLS; set security = \"tls\" for port 465",
            ));
        }
        s.command("STARTTLS", "STARTTLS", &[220])?;
        s.start_tls()?;
        ehlo = s.command(&format!("EHLO {helo}"), "EHLO", &[250])?;
    }
    if !cfg.username.is_empty() {
        let pass = password.unwrap_or("");
        let mechs = auth_mechanisms(&ehlo);
        if mechs.iter().any(|m| m == "PLAIN") {
            let token = B64.encode(format!("\0{}\0{pass}", cfg.username));
            s.command(&format!("AUTH PLAIN {token}"), "AUTH", &[235])?;
        } else if mechs.iter().any(|m| m == "LOGIN") {
            s.command("AUTH LOGIN", "AUTH", &[334])?;
            s.command(&B64.encode(&cfg.username), "AUTH", &[334])?;
            s.command(&B64.encode(pass), "AUTH", &[235])?;
        } else {
            return Err(io::Error::other(
                "the SMTP server offers neither AUTH PLAIN nor AUTH LOGIN",
            ));
        }
    }
    s.command(
        &format!("MAIL FROM:<{}>", email_address(&cfg.from)),
        "the sender",
        &[250],
    )?;
    // One bad address must not keep the alert from the others.
    let mut refused = Vec::new();
    for to in &cfg.to {
        s.send_raw(format!("RCPT TO:<{to}>\r\n").as_bytes())?;
        let r = s.read_reply()?;
        if !matches!(r.code, 250 | 251) {
            refused.push(to.clone());
            if refused.len() == cfg.to.len() {
                return Err(smtp_error("every recipient", &r));
            }
        }
    }
    s.command("DATA", "DATA", &[354])?;
    let mut id = [0u8; 12];
    getrandom::fill(&mut id).map_err(|_| io::Error::other("no random source"))?;
    let now = crate::access_log::now_ms() as i64 / 1000;
    let data = render(cfg, msg, now, &hex::encode(id));
    s.send_raw(data.as_bytes())?;
    let r = s.read_reply()?;
    if r.code != 250 {
        return Err(smtp_error("the message", &r));
    }
    let _ = s.command("QUIT", "QUIT", &[221]);
    Ok(refused)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn cfg(port: u16, security: SmtpSecurity) -> AlertEmailConfig {
        AlertEmailConfig {
            smtp_host: "localhost".into(),
            smtp_port: port,
            security,
            username: "gw".into(),
            password_env: String::new(),
            from: "Dwarpal <alerts@example.com>".into(),
            to: vec!["ops@example.com".into(), "oncall@example.com".into()],
            subject_prefix: "[dwarpal]".into(),
            timeout_secs: 5,
        }
    }

    fn msg() -> Message {
        Message {
            subject: "FIRING high-5xx".into(),
            body: "line one\n.starts with a dot\nend".into(),
        }
    }

    /// A fake SMTP server for one session over `stream`: answers like a
    /// real one and returns every line the client sent.
    fn serve<S: Read + Write>(stream: S, starttls: bool, auth: &str) -> (Vec<String>, S) {
        let mut r = BufReader::new(stream);
        let mut seen = Vec::new();
        let mut data = false;
        r.get_mut().write_all(b"220 test ESMTP\r\n").unwrap();
        loop {
            let mut line = String::new();
            if r.read_line(&mut line).unwrap() == 0 {
                break;
            }
            let line = line.trim_end_matches("\r\n").to_string();
            seen.push(line.clone());
            let w = r.get_mut();
            if data {
                if line == "." {
                    data = false;
                    w.write_all(b"250 queued\r\n").unwrap();
                }
                continue;
            }
            let up = line.to_ascii_uppercase();
            if up.starts_with("EHLO") {
                let tls = if starttls { "250-STARTTLS\r\n" } else { "" };
                w.write_all(format!("250-test\r\n{tls}250 AUTH {auth}\r\n").as_bytes())
                    .unwrap();
            } else if up == "STARTTLS" {
                w.write_all(b"220 go ahead\r\n").unwrap();
                return (seen, r.into_inner());
            } else if up.starts_with("AUTH PLAIN") {
                w.write_all(b"235 ok\r\n").unwrap();
            } else if up == "AUTH LOGIN" {
                w.write_all(b"334 VXNlcm5hbWU6\r\n").unwrap();
            } else if up == "DATA" {
                data = true;
                w.write_all(b"354 go\r\n").unwrap();
            } else if up == "QUIT" {
                w.write_all(b"221 bye\r\n").unwrap();
                break;
            } else if seen.iter().rev().nth(1).is_some_and(|p| p == "AUTH LOGIN") {
                w.write_all(b"334 UGFzc3dvcmQ6\r\n").unwrap();
            } else if seen.len() >= 3 && seen[seen.len() - 3] == "AUTH LOGIN" {
                w.write_all(b"235 ok\r\n").unwrap();
            } else {
                w.write_all(b"250 ok\r\n").unwrap();
            }
        }
        (seen, r.into_inner())
    }

    fn test_tls() -> (Arc<rustls::ClientConfig>, Arc<rustls::ServerConfig>) {
        let ck = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
        let der = ck.cert.der().clone();
        let key =
            rustls::pki_types::PrivateKeyDer::try_from(ck.signing_key.serialize_der()).unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut roots = rustls::RootCertStore::empty();
        roots.add(der.clone()).unwrap();
        let client = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let server = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![der], key)
            .unwrap();
        (Arc::new(client), Arc::new(server))
    }

    #[test]
    fn sends_over_plain_tcp_with_auth_login() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || serve(l.accept().unwrap().0, false, "LOGIN").0);
        let (client_tls, _) = test_tls();
        send_with(
            &cfg(port, SmtpSecurity::None),
            Some("pw"),
            &msg(),
            client_tls,
        )
        .unwrap();
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("EHLO ["), "{seen:?}");
        assert_eq!(seen[1], "AUTH LOGIN");
        assert_eq!(seen[2], B64.encode("gw"));
        assert_eq!(seen[3], B64.encode("pw"));
        assert_eq!(seen[4], "MAIL FROM:<alerts@example.com>");
        assert_eq!(seen[5], "RCPT TO:<ops@example.com>");
        assert_eq!(seen[6], "RCPT TO:<oncall@example.com>");
        assert_eq!(seen[7], "DATA");
        assert!(seen.iter().any(|l| l == "Subject: FIRING high-5xx"));
        assert!(
            seen.iter()
                .any(|l| l == "From: \"Dwarpal\" <alerts@example.com>")
        );
        assert!(
            seen.iter().any(|l| l == "..starts with a dot"),
            "dot-stuffed"
        );
        assert_eq!(seen.last().unwrap(), "QUIT");
    }

    #[test]
    fn starttls_upgrades_before_auth() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let (client_tls, server_tls) = test_tls();
        let server = std::thread::spawn(move || {
            let tcp = l.accept().unwrap().0;
            let (before, tcp) = serve(tcp, true, "PLAIN");
            let conn = rustls::ServerConnection::new(server_tls).unwrap();
            let tls = rustls::StreamOwned::new(conn, tcp);
            // The greeting is not repeated after STARTTLS: skip it by
            // having serve write it, which a client ignores until EHLO
            // gets its answer.
            let (after, _) = serve_after_tls(tls);
            (before, after)
        });
        send_with(
            &cfg(port, SmtpSecurity::Starttls),
            Some("pw"),
            &msg(),
            client_tls,
        )
        .unwrap();
        let (before, after) = server.join().unwrap();
        assert_eq!(
            before.len(),
            2,
            "only EHLO and STARTTLS in clear: {before:?}"
        );
        assert_eq!(before[1], "STARTTLS");
        assert!(after[0].starts_with("EHLO "));
        assert_eq!(after[1], format!("AUTH PLAIN {}", B64.encode("\0gw\0pw")));
    }

    /// `serve` without the greeting, for the session after STARTTLS.
    fn serve_after_tls<S: Read + Write>(stream: S) -> (Vec<String>, S) {
        struct NoGreeting<S> {
            inner: S,
            skip: usize,
        }
        impl<S: Write> Write for NoGreeting<S> {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                if self.skip > 0 {
                    let n = self.skip.min(b.len());
                    self.skip -= n;
                    if n == b.len() {
                        return Ok(n);
                    }
                    return self.inner.write(&b[n..]).map(|m| m + n);
                }
                self.inner.write(b)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.inner.flush()
            }
        }
        impl<S: Read> Read for NoGreeting<S> {
            fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
                self.inner.read(b)
            }
        }
        let (seen, s) = serve(
            NoGreeting {
                inner: stream,
                skip: b"220 test ESMTP\r\n".len(),
            },
            false,
            "PLAIN",
        );
        (seen, s.inner)
    }

    #[test]
    fn refuses_a_server_without_starttls() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || serve(l.accept().unwrap().0, false, "PLAIN").0);
        let (client_tls, _) = test_tls();
        let e = send_with(
            &cfg(port, SmtpSecurity::Starttls),
            Some("pw"),
            &msg(),
            client_tls,
        )
        .unwrap_err();
        assert!(e.to_string().contains("STARTTLS"), "{e}");
        let seen = server.join().unwrap();
        assert!(
            !seen.iter().any(|l| l.starts_with("AUTH")),
            "no password in clear"
        );
    }

    #[test]
    fn renders_headers_and_encodes_unicode_subjects() {
        let mut c = cfg(25, SmtpSecurity::None);
        c.from = "alerts@example.com".into();
        let m = Message {
            subject: "Fehler \u{2192} 5xx\r\nBcc: x@y".into(),
            body: "a\r\nb".into(),
        };
        let out = render(&c, &m, 0, "abc");
        assert!(out.starts_with("From: alerts@example.com\r\n"));
        assert!(out.contains("To: ops@example.com, oncall@example.com\r\n"));
        assert!(out.contains("Subject: =?UTF-8?B?"), "{out}");
        assert!(!out.contains("\r\nBcc:"), "no header injection");
        assert!(out.contains("Message-ID: <abc@example.com>\r\n"));
        assert!(out.contains("Date: Thu, 1 Jan 1970 00:00:00 +0000\r\n"));
        assert!(out.ends_with("\r\n\r\na\r\nb\r\n.\r\n"));
    }
}
