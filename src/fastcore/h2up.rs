// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! HTTP/2 to upstreams with `http2 = true`, for the core engine.
//!
//! The rest of the core writes an HTTP/1.1 request head and reads an
//! HTTP/1.1 response, so this module sits in between: the head `prepare`
//! wrote becomes an HTTP/2 request, the request body (as its HTTP/1.1
//! framing has it) goes out as DATA frames, and the answer is read back as
//! an HTTP/1.1 response, chunked, with the HTTP/2 trailers as chunked
//! trailers. That is how gRPC's `grpc-status` reaches the client. Each
//! worker keeps one connection per target and sends requests on it as
//! streams; a connection the upstream closed is replaced on the next
//! request.

use super::*;

use h2::client::{ResponseFuture, SendRequest};
use h2::{RecvStream, SendStream};
use std::future::Future;

/// Flow-control windows for responses from upstreams.
const H2_UP_STREAM_WINDOW: u32 = 1024 * 1024;
const H2_UP_CONN_WINDOW: u32 = 4 * 1024 * 1024;

/// One HTTP/2 connection per target (and server name), per worker.
pub(super) type Pool = RefCell<HashMap<(SocketAddr, Option<String>), SendRequest<Bytes>>>;

/// An `h2` error as an I/O error. A connection the upstream closed or is
/// closing, or a stream it refused, reads as a reset, which the caller may
/// retry on a fresh connection.
pub(super) fn h2_io(e: h2::Error) -> io::Error {
    if e.is_go_away() || e.reason() == Some(h2::Reason::REFUSED_STREAM) {
        return io::Error::new(io::ErrorKind::ConnectionReset, e);
    }
    if e.is_io() {
        return e
            .into_io()
            .unwrap_or_else(|| io::Error::other("HTTP/2 I/O error"));
    }
    io::Error::other(e)
}

async fn handshake<T>(io: T, within: Duration) -> io::Result<SendRequest<Bytes>>
where
    T: AsyncRead + AsyncWrite + Unpin + 'static,
{
    let (send, conn) = timeout(
        within,
        h2::client::Builder::new()
            .initial_window_size(H2_UP_STREAM_WINDOW)
            .initial_connection_window_size(H2_UP_CONN_WINDOW)
            .max_header_list_size(MAX_HEAD as u32)
            .enable_push(false)
            .handshake::<_, Bytes>(io),
    )
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "HTTP/2 handshake timed out"))?
    .map_err(h2_io)?;
    tokio::task::spawn_local(async move {
        let _ = conn.await;
    });
    Ok(send)
}

/// A new HTTP/2 connection: h2c with prior knowledge, or TLS where the
/// target must pick `h2` by ALPN.
async fn connect_h2(
    addr: SocketAddr,
    sni: Option<&str>,
    within: Duration,
) -> io::Result<SendRequest<Bytes>> {
    let tcp = timeout(within, TcpStream::connect(addr))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "connect timed out"))??;
    let _ = tcp.set_nodelay(true);
    let Some(name) = sni else {
        return handshake(tcp, within).await;
    };
    let server_name = rustls::pki_types::ServerName::try_from(name.to_string())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let connector = tokio_rustls::TlsConnector::from(tls_config_h2()?);
    let tls = timeout(within, connector.connect(server_name, tcp))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "TLS handshake timed out"))??;
    if tls.get_ref().1.alpn_protocol() != Some(b"h2") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the upstream does not offer HTTP/2",
        ));
    }
    handshake(tls, within).await
}

/// Request headers HTTP/2 does not carry, or that the HTTP/2 request takes
/// from elsewhere (`host` becomes `:authority`).
fn h2_drops(name: &[u8]) -> bool {
    hop_by_hop(name)
        || eq_ic(name, "host")
        || eq_ic(name, "transfer-encoding")
        || eq_ic(name, "http2-settings")
}

/// A gRPC-Web call the gateway turns into plain gRPC: its flavour and the
/// client's `content-type`.
#[derive(Clone)]
pub(super) struct WebCall {
    pub web: crate::grpc::Web,
    pub content_type: String,
}

/// The HTTP/2 request for an HTTP/1.1 head, and the bytes after the head
/// (a body sent with it).
fn to_request(
    head: &[u8],
    tls: bool,
    target: SocketAddr,
    web: Option<&WebCall>,
) -> io::Result<(http::Request<()>, usize)> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "request head");
    let mut raw = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut req = httparse::Request::new(&mut raw);
    let len = match req.parse(head) {
        Ok(httparse::Status::Complete(n)) => n,
        _ => return Err(bad()),
    };
    let authority = req
        .headers
        .iter()
        .find(|h| eq_ic(h.name.as_bytes(), "host"))
        .and_then(|h| std::str::from_utf8(h.value).ok())
        .map(str::to_string)
        .unwrap_or_else(|| target.to_string());
    let uri = format!(
        "{}://{authority}{}",
        if tls { "https" } else { "http" },
        req.path.unwrap_or("/")
    );
    let mut out = http::Request::builder()
        .method(req.method.unwrap_or("GET"))
        .uri(uri);
    if let Some(headers) = out.headers_mut() {
        for h in req.headers.iter() {
            let name = h.name.as_bytes();
            if h2_drops(name) {
                continue;
            }
            // A gRPC-Web call goes up as gRPC; `-text` bodies shrink once
            // decoded.
            if web.is_some()
                && (eq_ic(name, "content-type")
                    || (eq_ic(name, "content-length")
                        && web.is_some_and(|w| w.web == crate::grpc::Web::Text)))
            {
                continue;
            }
            if let (Ok(n), Ok(v)) = (
                http::HeaderName::from_bytes(name),
                http::HeaderValue::from_bytes(h.value),
            ) {
                headers.append(n, v);
            }
        }
        // The one `te` HTTP/2 allows. gRPC servers look for it, and the
        // gateway does pass trailers on.
        headers.insert(http::header::TE, http::HeaderValue::from_static("trailers"));
        if let Some(w) = web
            && let Ok(v) =
                http::HeaderValue::from_str(&crate::grpc::upstream_content_type(&w.content_type))
        {
            headers.insert(http::header::CONTENT_TYPE, v);
        }
    }
    Ok((out.body(()).map_err(|_| bad())?, len))
}

/// Opens a stream to the upstream and sends the request head, and any body
/// already written after it; the rest of the body goes through the
/// returned `H2Send`. The answer is read from the returned `Up`. A target
/// that can't be connected to is skipped for another, as `exchange` does;
/// a pooled connection that turns out closed is replaced.
#[allow(clippy::too_many_arguments)]
pub(super) async fn open(
    worker: &Worker,
    rt: &Runtime,
    up: Option<&UpstreamConfig>,
    mut target: SocketAddr,
    sni: Option<&str>,
    head: &[u8],
    body: Framing,
    web: Option<&WebCall>,
) -> io::Result<(H2Send, Up, SocketAddr, Option<InFlight>)> {
    let (connect_in, _) = up_times(up);
    let mut retries = up.map_or(0, |u| u.retries);
    let mut tried: Vec<SocketAddr> = Vec::new();
    let mut stale = 0;
    let balancer = up.and_then(|u| rt.balancers.get(&u.name));
    loop {
        let (req, head_len) = to_request(head, sni.is_some(), target, web)?;
        let mut text = web
            .filter(|w| w.web == crate::grpc::Web::Text)
            .map(|_| crate::grpc::TextDecoder::default());
        let rest: std::borrow::Cow<[u8]> = match &mut text {
            Some(d) => d
                .feed(&head[head_len..])
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
                .into(),
            None => head[head_len..].into(),
        };
        let key = (target, sni.map(str::to_string));
        let in_flight = balancer.and_then(|b| b.start(target));
        let pooled = worker.h2.borrow().get(&key).cloned();
        let (conn, was_pooled) = match pooled {
            Some(c) => (c, true),
            None => match connect_h2(target, sni, connect_in).await {
                Ok(c) => {
                    worker.h2.borrow_mut().insert(key.clone(), c.clone());
                    (c, false)
                }
                Err(e) => {
                    if let Some(b) = balancer {
                        b.record(target, false);
                    }
                    match next_target(rt, up, &mut tried, target, &mut retries) {
                        Some(next) => {
                            target = next;
                            continue;
                        }
                        None => return Err(e),
                    }
                }
            },
        };
        // Waits while the connection is at its stream limit.
        let opened = match timeout(connect_in, conn.ready()).await {
            Ok(Ok(mut c)) => c
                .send_request(req, body == Framing::None && rest.is_empty())
                .map_err(h2_io),
            Ok(Err(e)) => Err(h2_io(e)),
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "no HTTP/2 stream free on the upstream connection",
            )),
        };
        match opened {
            Ok((resp, mut stream)) => {
                let state = match body {
                    Framing::Length(n) if n > 0 => SendState::Length(n),
                    Framing::Chunked => SendState::Chunked(Chunked::default()),
                    _ => SendState::Done,
                };
                if !rest.is_empty() {
                    stream
                        .send_data(
                            Bytes::copy_from_slice(&rest),
                            matches!(state, SendState::Done),
                        )
                        .map_err(h2_io)?;
                }
                return Ok((
                    H2Send {
                        stream,
                        state,
                        text,
                    },
                    Up::H2(Box::new(H2Recv::new(
                        resp,
                        web.map(|w| (crate::grpc::WebAnswer::new(w.web), w.content_type.clone())),
                    ))),
                    target,
                    in_flight,
                ));
            }
            Err(e) => {
                // This connection is no good for new streams; the next
                // request opens another.
                worker.h2.borrow_mut().remove(&key);
                if was_pooled && stale < 2 {
                    stale += 1;
                    continue;
                }
                if let Some(b) = balancer {
                    b.record(target, false);
                }
                match next_target(rt, up, &mut tried, target, &mut retries) {
                    Some(next) => target = next,
                    None => return Err(e),
                }
            }
        }
    }
}

/// `open`, then the whole request body, then the response head, as
/// `exchange` does for HTTP/1.1: for clients that send the body before
/// reading the answer.
#[allow(clippy::too_many_arguments)]
pub(super) async fn exchange_h2<R: AsyncRead + Unpin>(
    worker: &Worker,
    rt: &Runtime,
    up: Option<&UpstreamConfig>,
    target: SocketAddr,
    sni: Option<&str>,
    head: &[u8],
    body: Framing,
    src: &mut R,
    buf: &mut BytesMut,
    ubuf: &mut BytesMut,
    web: Option<&WebCall>,
) -> io::Result<(Up, RespHead, SocketAddr, Option<InFlight>)> {
    let (_, read_in) = up_times(up);
    let (mut send, mut conn, target, in_flight) =
        open(worker, rt, up, target, sni, head, body, web).await?;
    ubuf.clear();
    if let Err(e) = copy_body(body, src, buf, &mut send, CLIENT_IDLE, false, true, None).await {
        send.reset();
        return Err(e);
    }
    let resp = read_head(rt, up, target, &mut conn, ubuf, read_in).await?;
    Ok((conn, resp, target, in_flight))
}

/// Reads the response head from an HTTP/2 stream, and counts the answer
/// for the target's health, as `exchange` does.
pub(super) async fn read_head(
    rt: &Runtime,
    up: Option<&UpstreamConfig>,
    target: SocketAddr,
    conn: &mut Up,
    ubuf: &mut BytesMut,
    read_in: Duration,
) -> io::Result<RespHead> {
    let balancer = up.and_then(|u| rt.balancers.get(&u.name));
    match read_response_head(conn, ubuf, read_in).await {
        Ok(r) => {
            if let Some(b) = balancer {
                b.record(target, !b.failed_status(r.status));
            }
            Ok(r)
        }
        Err(e) => {
            if let Some(b) = balancer {
                b.record(target, false);
            }
            Err(e)
        }
    }
}

enum SendState {
    Length(u64),
    Chunked(Chunked),
    Done,
}

/// The request side of an HTTP/2 stream to an upstream. It takes the body
/// as HTTP/1.1 framed it (with a length, or chunked) and sends the data as
/// DATA frames, as fast as the upstream's flow control allows, ending the
/// stream with the body. Chunked trailers are not sent on: `copy_body`
/// drops them before they get here.
pub(super) struct H2Send {
    stream: SendStream<Bytes>,
    state: SendState,
    /// A `grpc-web-text` body, decoded on its way up.
    text: Option<crate::grpc::TextDecoder>,
}

impl H2Send {
    /// Cancels the stream, when the client's body failed partway.
    pub(super) fn reset(&mut self) {
        if !matches!(self.state, SendState::Done) {
            self.stream.send_reset(h2::Reason::CANCEL);
            self.state = SendState::Done;
        }
    }
}

impl AsyncWrite for H2Send {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        if matches!(this.state, SendState::Done) {
            // Nothing past the body is sent.
            return Poll::Ready(Ok(buf.len()));
        }
        this.stream.reserve_capacity(buf.len());
        // Capacity left over from an earlier write is there at once;
        // `poll_capacity` only wakes when it grows.
        let mut cap = this.stream.capacity();
        if cap == 0 {
            cap = match std::task::ready!(this.stream.poll_capacity(cx)) {
                Some(Ok(n)) => n,
                Some(Err(e)) => return Poll::Ready(Err(h2_io(e))),
                None => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "the upstream closed the stream",
                    )));
                }
            };
            if cap == 0 {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
        }
        let input = &buf[..cap.min(buf.len())];
        let (used, data, end) = match &mut this.state {
            SendState::Length(left) => {
                let take = (*left).min(input.len() as u64) as usize;
                *left -= take as u64;
                (take, Bytes::copy_from_slice(&input[..take]), *left == 0)
            }
            SendState::Chunked(c) => {
                let mut data = Vec::new();
                let used = c
                    .decode(input, &mut |d| data.extend_from_slice(d))
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                (used, Bytes::from(data), c.done())
            }
            SendState::Done => unreachable!("checked above"),
        };
        let data = match &mut this.text {
            Some(d) => {
                let out = d
                    .feed(&data)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                if end && !d.finished() {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the gRPC-Web text body ends partway through a group",
                    )));
                }
                Bytes::from(out)
            }
            None => data,
        };
        if !data.is_empty() || end {
            this.stream.send_data(data, end).map_err(h2_io)?;
        }
        if end {
            this.state = SendState::Done;
        }
        Poll::Ready(Ok(used))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

enum RecvState {
    Head(ResponseFuture),
    Body(RecvStream),
    Trailers(RecvStream),
    Done,
}

/// The response side of an HTTP/2 stream to an upstream, read as an
/// HTTP/1.1 response: the head, then the body as is when it has a length,
/// else chunked, with the HTTP/2 trailers as the chunked trailer section.
pub(super) struct H2Recv {
    state: RecvState,
    pending: Bytes,
    chunked: bool,
    /// The answer to a gRPC-Web call, and the client's `content-type`: the
    /// trailers go out as the body's last message.
    web: Option<(crate::grpc::WebAnswer, String)>,
}

impl H2Recv {
    fn new(resp: ResponseFuture, web: Option<(crate::grpc::WebAnswer, String)>) -> H2Recv {
        H2Recv {
            state: RecvState::Head(resp),
            pending: Bytes::new(),
            chunked: false,
            web,
        }
    }

    /// One chunk of the body as HTTP/1.1 frames it.
    fn chunk(&self, data: Bytes) -> Bytes {
        if !self.chunked {
            return data;
        }
        let mut b = Vec::with_capacity(data.len() + 16);
        let _ = write!(b, "{:x}\r\n", data.len());
        b.extend_from_slice(&data);
        b.extend_from_slice(b"\r\n");
        Bytes::from(b)
    }

    /// The end of a gRPC-Web answer: the trailers as the last message, and
    /// a chunked body's end with no trailer section.
    fn web_end(&mut self, trailers: Option<&http::HeaderMap>) -> Bytes {
        let Some((answer, _)) = &mut self.web else {
            return Bytes::new();
        };
        let last = answer.end(trailers.map(|t| {
            t.iter()
                .filter(|(n, _)| !hop_by_hop(n.as_str().as_bytes()))
                .map(|(n, v)| (n.as_str(), v.as_bytes()))
        }));
        let mut out = if last.is_empty() {
            Vec::new()
        } else {
            self.chunk(last).to_vec()
        };
        out.extend_from_slice(b"0\r\n\r\n");
        Bytes::from(out)
    }

    fn head_bytes(&mut self, resp: &http::Response<RecvStream>) -> Bytes {
        let status = resp.status();
        let mut out = Vec::with_capacity(256);
        let _ = write!(
            out,
            "HTTP/1.1 {} {}\r\n",
            status.as_u16(),
            status.canonical_reason().unwrap_or("")
        );
        let mut has_length = false;
        let web = self.web.as_ref().map(|(a, ct)| (a.web, ct.as_str()));
        // A gRPC answer has its status in trailers, which only a chunked
        // body can carry on, so its length is dropped: NGINX serving a
        // file as a gRPC answer sends both, and the trailers were lost.
        let grpc = resp
            .headers()
            .get(http::header::CONTENT_TYPE)
            .is_some_and(|v| v.as_bytes().starts_with(b"application/grpc"))
            && !resp.body().is_end_stream();
        if let Some((w, ct)) = web {
            let _ = write!(
                out,
                "content-type: {}\r\n",
                crate::grpc::web_content_type(w, ct)
            );
        }
        for (name, value) in resp.headers() {
            if web.is_some() && crate::grpc::web_drops(name.as_str()) {
                continue;
            }
            if name == http::header::CONTENT_LENGTH {
                if grpc {
                    continue;
                }
                has_length = true;
            }
            if hop_by_hop(name.as_str().as_bytes()) || name == http::header::TRANSFER_ENCODING {
                continue;
            }
            out.extend_from_slice(name.as_str().as_bytes());
            out.extend_from_slice(b": ");
            out.extend_from_slice(value.as_bytes());
            out.extend_from_slice(b"\r\n");
        }
        if resp.body().is_end_stream() {
            // No body at all; trailers-only gRPC answers are this.
            if !has_length {
                out.extend_from_slice(b"content-length: 0\r\n");
            }
        } else if !has_length {
            self.chunked = true;
            out.extend_from_slice(b"transfer-encoding: chunked\r\n");
        }
        out.extend_from_slice(b"\r\n");
        Bytes::from(out)
    }
}

fn trailer_section(trailers: Option<&http::HeaderMap>) -> Bytes {
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(b"0\r\n");
    if let Some(t) = trailers {
        for (name, value) in t {
            if hop_by_hop(name.as_str().as_bytes()) {
                continue;
            }
            out.extend_from_slice(name.as_str().as_bytes());
            out.extend_from_slice(b": ");
            out.extend_from_slice(value.as_bytes());
            out.extend_from_slice(b"\r\n");
        }
    }
    out.extend_from_slice(b"\r\n");
    Bytes::from(out)
}

impl AsyncRead for H2Recv {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        loop {
            if !this.pending.is_empty() {
                let n = out.remaining().min(this.pending.len());
                out.put_slice(&this.pending.split_to(n));
                return Poll::Ready(Ok(()));
            }
            match &mut this.state {
                RecvState::Head(fut) => {
                    let resp = std::task::ready!(Pin::new(fut).poll(cx)).map_err(h2_io)?;
                    this.pending = this.head_bytes(&resp);
                    let body = resp.into_body();
                    this.state = if body.is_end_stream() {
                        RecvState::Done
                    } else {
                        RecvState::Body(body)
                    };
                }
                RecvState::Body(body) => match std::task::ready!(body.poll_data(cx)) {
                    Some(Ok(data)) => {
                        let _ = body.flow_control().release_capacity(data.len());
                        let data = match &mut this.web {
                            Some((answer, _)) => answer.body(&data),
                            None => data,
                        };
                        if data.is_empty() {
                            continue;
                        }
                        this.pending = this.chunk(data);
                    }
                    Some(Err(e)) => return Poll::Ready(Err(h2_io(e))),
                    None => {
                        let RecvState::Body(body) =
                            std::mem::replace(&mut this.state, RecvState::Done)
                        else {
                            unreachable!()
                        };
                        this.state = RecvState::Trailers(body);
                    }
                },
                RecvState::Trailers(body) => {
                    let trailers = std::task::ready!(body.poll_trailers(cx)).map_err(h2_io)?;
                    if this.web.is_some() {
                        this.pending = this.web_end(trailers.as_ref());
                    } else if this.chunked {
                        this.pending = trailer_section(trailers.as_ref());
                    }
                    this.state = RecvState::Done;
                }
                // The end of the stream reads as the upstream closing.
                RecvState::Done => return Poll::Ready(Ok(())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heads_become_http2_requests() {
        let head = b"POST /helloworld.Greeter/SayHello HTTP/1.1\r\nhost: api.test:8080\r\n\
            content-type: application/grpc\r\nconnection: keep-alive\r\n\
            transfer-encoding: chunked\r\nx-request-id: abc\r\n\r\nrest";
        let (req, len) = to_request(head, false, "127.0.0.1:1".parse().unwrap(), None).unwrap();
        assert_eq!(&head[len..], b"rest");
        assert_eq!(req.method(), "POST");
        assert_eq!(
            req.uri().to_string(),
            "http://api.test:8080/helloworld.Greeter/SayHello"
        );
        let h = req.headers();
        assert_eq!(h["content-type"], "application/grpc");
        assert_eq!(h["te"], "trailers");
        assert_eq!(h["x-request-id"], "abc");
        assert!(h.get("host").is_none());
        assert!(h.get("connection").is_none());
        assert!(h.get("transfer-encoding").is_none());

        let (req, _) = to_request(
            b"GET /x HTTP/1.0\r\n\r\n",
            true,
            "10.0.0.1:443".parse().unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(req.uri().to_string(), "https://10.0.0.1:443/x");

        // gRPC-Web goes up as gRPC; a text body's length goes.
        let web = WebCall {
            web: crate::grpc::Web::Text,
            content_type: "application/grpc-web-text".into(),
        };
        let (req, _) = to_request(
            b"POST /a.B/C HTTP/1.1\r\ncontent-type: application/grpc-web-text\r\n\
              content-length: 8\r\nx-grpc-web: 1\r\n\r\n",
            false,
            "127.0.0.1:1".parse().unwrap(),
            Some(&web),
        )
        .unwrap();
        let h = req.headers();
        assert_eq!(h["content-type"], "application/grpc");
        assert!(h.get("content-length").is_none());
        assert_eq!(h["te"], "trailers");
    }

    #[test]
    fn trailers_become_a_chunked_trailer_section() {
        let mut t = http::HeaderMap::new();
        t.insert("grpc-status", "0".parse().unwrap());
        t.insert("grpc-message", "ok".parse().unwrap());
        let s = trailer_section(Some(&t));
        let text = std::str::from_utf8(&s).unwrap();
        assert!(text.starts_with("0\r\n"));
        assert!(text.contains("grpc-status: 0\r\n"));
        assert!(text.ends_with("\r\n\r\n"));
        assert_eq!(&trailer_section(None)[..], b"0\r\n\r\n");
    }
}
