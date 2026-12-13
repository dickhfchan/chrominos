//! WebSocket client (RFC 6455) for script's `WebSocket` (FR-NET-16,
//! ADR-0064): Chrome's opening handshake, `wss` over rustls, framing,
//! fragmentation, ping/pong, the closing handshake and
//! `permessage-deflate` (RFC 7692) for what the server sends.
//!
//! [`run`] drives one connection on the calling thread until it closes,
//! reporting [`Event`]s and taking [`Command`]s. Messages to the server go
//! uncompressed, which `permessage-deflate` allows; Chrome offers the
//! extension the same way.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};
use url::Url;

/// What the connection reports, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The handshake succeeded: the subprotocol and extensions the server
    /// chose.
    Open {
        /// `Sec-WebSocket-Protocol`, or empty.
        protocol: String,
        /// `Sec-WebSocket-Extensions`, or empty.
        extensions: String,
    },
    /// A text message.
    Text(String),
    /// A binary message.
    Binary(Vec<u8>),
    /// Bytes of queued messages written to the network (for
    /// `bufferedAmount`).
    Sent(usize),
    /// The connection is closed. `failed`: the connection was failed
    /// (WebSockets §"fail the WebSocket connection"), so script sees an
    /// `error` event first.
    Close {
        /// The close code (1005: none given, 1006: no close frame).
        code: u16,
        /// The close reason.
        reason: String,
        /// Both close frames were exchanged before TCP closed.
        clean: bool,
        /// The connection was failed rather than closed.
        failed: bool,
    },
}

/// What script asks of the connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Send a text message.
    Text(String),
    /// Send a binary message.
    Binary(Vec<u8>),
    /// Start the closing handshake, with a code and reason if given.
    Close(Option<u16>, String),
}

/// The connection's parameters.
#[derive(Debug, Clone)]
pub struct Options {
    /// `ws:` or `wss:` URL, without a fragment.
    pub url: Url,
    /// Requested subprotocols, in order.
    pub protocols: Vec<String>,
    /// The page's serialized origin (`Origin`).
    pub origin: String,
}

const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// How long to wait for the server's close frame after ours (Chrome's
/// closing handshake timeout).
const CLOSING_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(60);
/// How long to wait for TCP to close once both close frames are through
/// (Chrome's underlying connection close timeout); the close is clean.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

enum Conn {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Conn {
    fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(s) => s,
            Self::Tls(s) => s.get_ref(),
        }
    }
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

/// Standard base64 (RFC 4648 §4).
fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= c.len() { char::from(A[(n >> (18 - 6 * i)) as usize & 63]) } else { '=' });
        }
    }
    out
}

/// The `Sec-WebSocket-Accept` a server must answer `key` with.
#[must_use]
pub fn accept_key(key: &str) -> String {
    let d = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, format!("{key}{GUID}").as_bytes());
    base64(d.as_ref())
}

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b);
    b
}

/// The HTTP URL whose cookies go with a WebSocket URL.
fn http_url(url: &Url) -> Url {
    let mut u = url.clone();
    let _ = u.set_scheme(if url.scheme() == "wss" { "https" } else { "http" });
    u
}

// ring's provider without post-quantum key exchange, as reqwest's TLS
// here uses: the build has no aws-lc-rs.
#[allow(deprecated)]
fn tls_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: std::sync::OnceLock<Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            let mut c = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .expect("rustls protocol versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            c.alpn_protocols = vec![b"http/1.1".to_vec()];
            Arc::new(c)
        })
        .clone()
}

fn connect(url: &Url) -> io::Result<Conn> {
    let host = url.host_str().ok_or_else(|| io::Error::other("no host"))?;
    let port = url.port_or_known_default().unwrap_or(80);
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let mut last = io::Error::other("no address");
    for addr in (bare, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(tcp) => {
                let _ = tcp.set_nodelay(true);
                if url.scheme() != "wss" {
                    return Ok(Conn::Plain(tcp));
                }
                let name = rustls::pki_types::ServerName::try_from(bare.to_string()).map_err(io::Error::other)?;
                let conn = rustls::ClientConnection::new(tls_config(), name).map_err(io::Error::other)?;
                return Ok(Conn::Tls(Box::new(rustls::StreamOwned::new(conn, tcp))));
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The opening handshake's request, as Chrome sends it.
fn request(opts: &Options, key: &str) -> String {
    let u = &opts.url;
    let host = u.host_str().unwrap_or("");
    let host = match u.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_string(),
    };
    let path = &u[url::Position::BeforePath..url::Position::AfterQuery];
    let mut r = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: Upgrade\r\nPragma: no-cache\r\nCache-Control: no-cache\r\nUser-Agent: {}\r\nUpgrade: websocket\r\nOrigin: {}\r\nSec-WebSocket-Version: 13\r\nAccept-Encoding: gzip, deflate, br, zstd\r\nAccept-Language: en-US,en;q=0.9\r\n",
        crate::USER_AGENT,
        opts.origin
    );
    if let Some(c) = crate::cookies::header_for(&http_url(u)) {
        r.push_str(&format!("Cookie: {c}\r\n"));
    }
    r.push_str(&format!("Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Extensions: permessage-deflate; client_max_window_bits\r\n"));
    if !opts.protocols.is_empty() {
        r.push_str(&format!("Sec-WebSocket-Protocol: {}\r\n", opts.protocols.join(", ")));
    }
    r.push_str("\r\n");
    r
}

/// What the handshake's response settled.
#[derive(Debug, PartialEq, Eq)]
struct Accepted {
    protocol: String,
    extensions: String,
    /// `permessage-deflate` is on; with `server_no_context_takeover`.
    deflate: Option<bool>,
}

/// Checks the response head (RFC 6455 §4.1, client steps 1–6).
fn check_response(head: &str, key: &str, opts: &Options) -> Result<Accepted, String> {
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap_or("");
    let code = status.split(' ').nth(1).unwrap_or("");
    if code != "101" {
        return Err(format!("Error during WebSocket handshake: Unexpected response code: {code}"));
    }
    let mut headers: Vec<(String, String)> = Vec::new();
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    let get = |k: &str| headers.iter().filter(|(n, _)| n == k).map(|(_, v)| v.as_str()).collect::<Vec<_>>();
    if !get("upgrade").first().is_some_and(|v| v.eq_ignore_ascii_case("websocket")) {
        return Err("Error during WebSocket handshake: 'Upgrade' header value is not 'WebSocket'".into());
    }
    if !get("connection").iter().any(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case("upgrade"))) {
        return Err("Error during WebSocket handshake: 'Connection' header value must contain 'Upgrade'".into());
    }
    if get("sec-websocket-accept").first().copied() != Some(accept_key(key).as_str()) {
        return Err("Error during WebSocket handshake: Incorrect 'Sec-WebSocket-Accept' header value".into());
    }
    let protocol = get("sec-websocket-protocol").first().map_or(String::new(), |s| (*s).to_string());
    if !protocol.is_empty() && !opts.protocols.contains(&protocol) {
        return Err("Error during WebSocket handshake: 'Sec-WebSocket-Protocol' header value is not one of the requested values".into());
    }
    if protocol.is_empty() && !opts.protocols.is_empty() {
        return Err("Error during WebSocket handshake: Sent non-empty 'Sec-WebSocket-Protocol' header but no response was received".into());
    }
    let extensions = get("sec-websocket-extensions").join(", ");
    let mut deflate = None;
    for ext in extensions.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let mut parts = ext.split(';').map(str::trim);
        if parts.next() != Some("permessage-deflate") || deflate.is_some() {
            return Err(format!("Error during WebSocket handshake: Found an unsupported extension '{ext}' in 'Sec-WebSocket-Extensions' header"));
        }
        let mut no_takeover = false;
        for p in parts {
            let name = p.split('=').next().unwrap_or("").trim();
            match name {
                "server_no_context_takeover" => no_takeover = true,
                "client_no_context_takeover" | "server_max_window_bits" | "client_max_window_bits" => {}
                _ => return Err(format!("Error during WebSocket handshake: Received an unexpected permessage-deflate extension parameter '{name}'")),
            }
        }
        deflate = Some(no_takeover);
    }
    for c in get("set-cookie") {
        crate::cookies::set_from_header(&http_url(&opts.url), c);
    }
    Ok(Accepted { protocol, extensions, deflate })
}

/// One masked client frame.
fn frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(payload.len() + 14);
    f.push(0x80 | opcode);
    let n = payload.len();
    if n < 126 {
        f.push(0x80 | u8::try_from(n).unwrap_or(0));
    } else if let Ok(n16) = u16::try_from(n) {
        f.push(0x80 | 126);
        f.extend_from_slice(&n16.to_be_bytes());
    } else {
        f.push(0x80 | 127);
        f.extend_from_slice(&(n as u64).to_be_bytes());
    }
    let mask: [u8; 4] = random();
    f.extend_from_slice(&mask);
    f.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    f
}

fn close_payload(code: Option<u16>, reason: &str) -> Vec<u8> {
    code.map_or_else(Vec::new, |c| {
        let mut p = c.to_be_bytes().to_vec();
        p.extend_from_slice(reason.as_bytes());
        p
    })
}

/// A parsed server frame.
struct Frame {
    fin: bool,
    rsv1: bool,
    opcode: u8,
    payload: Vec<u8>,
}

/// Takes one whole frame off the front of `buf`, if there is one.
fn parse_frame(buf: &mut Vec<u8>) -> Result<Option<Frame>, u16> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let (b0, b1) = (buf[0], buf[1]);
    if b0 & 0x30 != 0 {
        return Err(1002); // RSV2/RSV3 without an extension
    }
    if b1 & 0x80 != 0 {
        return Err(1002); // servers must not mask
    }
    let (len, mut at) = match b1 & 0x7f {
        126 if buf.len() >= 4 => (usize::from(u16::from_be_bytes([buf[2], buf[3]])), 4),
        127 if buf.len() >= 10 => (usize::try_from(u64::from_be_bytes(buf[2..10].try_into().unwrap_or([0; 8]))).map_err(|_| 1009u16)?, 10),
        126 | 127 => return Ok(None),
        n => (usize::from(n), 2),
    };
    if buf.len() < at + len {
        return Ok(None);
    }
    let payload = buf[at..at + len].to_vec();
    at += len;
    buf.drain(..at);
    Ok(Some(Frame { fin: b0 & 0x80 != 0, rsv1: b0 & 0x40 != 0, opcode: b0 & 0x0f, payload }))
}

/// `permessage-deflate`'s receiving side: raw DEFLATE with the window
/// kept between messages unless the server said otherwise.
struct Inflater {
    state: Box<miniz_oxide::inflate::stream::InflateState>,
    reset_each: bool,
}

impl Inflater {
    fn new(reset_each: bool) -> Self {
        Self { state: miniz_oxide::inflate::stream::InflateState::new_boxed(miniz_oxide::DataFormat::Raw), reset_each }
    }

    fn message(&mut self, data: &[u8]) -> Result<Vec<u8>, ()> {
        use miniz_oxide::{MZError, MZFlush, MZStatus};
        if self.reset_each {
            self.state.reset(miniz_oxide::DataFormat::Raw);
        }
        let mut input = data.to_vec();
        input.extend_from_slice(&[0, 0, 0xff, 0xff]);
        let mut out = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut at = 0;
        loop {
            let r = miniz_oxide::inflate::stream::inflate(&mut self.state, &input[at..], &mut buf, MZFlush::Sync);
            at += r.bytes_consumed;
            out.extend_from_slice(&buf[..r.bytes_written]);
            match r.status {
                Ok(MZStatus::Ok | MZStatus::StreamEnd) | Err(MZError::Buf) => {
                    if at >= input.len() && r.bytes_written < buf.len() {
                        return Ok(out);
                    }
                    if r.bytes_consumed == 0 && r.bytes_written == 0 {
                        return Ok(out);
                    }
                }
                _ => return Err(()),
            }
        }
    }
}

/// Drives one connection until it closes. `report` gets every [`Event`];
/// `commands` ending (its sender dropped) closes with 1001, as leaving a
/// page does.
pub fn run(opts: &Options, commands: &Receiver<Command>, mut report: impl FnMut(Event)) {
    let fail = |report: &mut dyn FnMut(Event), why: &str| {
        if std::env::var_os("CHROMINOS_NET_LOG").is_some() {
            eprintln!("[ws] {}: {why}", opts.url);
        }
        report(Event::Close { code: 1006, reason: String::new(), clean: false, failed: true });
    };
    let mut conn = match connect(&opts.url) {
        Ok(c) => c,
        Err(e) => return fail(&mut report, &e.to_string()),
    };
    let key = base64(&random::<16>());
    if let Err(e) = conn.write_all(request(opts, &key).as_bytes()).and_then(|()| conn.flush()) {
        return fail(&mut report, &e.to_string());
    }
    // The response head, and whatever came after it.
    let mut buf = Vec::new();
    let _ = conn.tcp().set_read_timeout(Some(CONNECT_TIMEOUT));
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        let mut chunk = [0u8; 4096];
        match conn.read(&mut chunk) {
            Ok(0) => return fail(&mut report, "connection closed during the handshake"),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) => return fail(&mut report, &e.to_string()),
        }
        if buf.len() > 256 * 1024 {
            return fail(&mut report, "handshake response too large");
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    buf.drain(..head_end + 4);
    let accepted = match check_response(&head, &key, opts) {
        Ok(a) => a,
        Err(e) => return fail(&mut report, &e),
    };
    report(Event::Open { protocol: accepted.protocol.clone(), extensions: accepted.extensions.clone() });
    let mut inflater = accepted.deflate.map(Inflater::new);

    let _ = conn.tcp().set_read_timeout(Some(Duration::from_millis(5)));
    let mut message: Option<(u8, bool, Vec<u8>)> = None; // opcode, compressed, data
    let mut close_sent = false;
    let mut close_received: Option<(u16, String)> = None;
    let mut close_deadline: Option<Instant> = None;
    let mut out: VecDeque<(Vec<u8>, usize)> = VecDeque::new(); // frame, message bytes
    let send_close = |conn: &mut Conn, code: Option<u16>, reason: &str| {
        let _ = conn.write_all(&frame(0x8, &close_payload(code, reason)));
        let _ = conn.flush();
    };
    loop {
        // Script's commands, then what is queued.
        loop {
            match commands.try_recv() {
                Ok(Command::Text(t)) if !close_sent => {
                    let n = t.len();
                    out.push_back((frame(0x1, t.as_bytes()), n));
                }
                Ok(Command::Binary(b)) if !close_sent => out.push_back((frame(0x2, &b), b.len())),
                Ok(Command::Close(code, reason)) if !close_sent => {
                    for (f, n) in out.drain(..) {
                        let _ = conn.write_all(&f);
                        report(Event::Sent(n));
                    }
                    send_close(&mut conn, code, &reason);
                    close_sent = true;
                    close_deadline = Some(Instant::now() + CLOSING_HANDSHAKE_TIMEOUT);
                }
                Ok(_) => {}
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if !close_sent {
                        send_close(&mut conn, Some(1001), "");
                    }
                    return;
                }
            }
        }
        if !out.is_empty() {
            for (f, n) in out.drain(..) {
                if conn.write_all(&f).is_err() {
                    break;
                }
                report(Event::Sent(n));
            }
            let _ = conn.flush();
        }
        // As Chrome's WebSocketChannel::CloseTimeout: clean if the
        // server's close frame came.
        if close_deadline.is_some_and(|d| Instant::now() > d) {
            let clean = close_received.is_some();
            let (code, reason) = close_received.unwrap_or((1006, String::new()));
            return report(Event::Close { code, reason, clean, failed: false });
        }
        loop {
            let f = match parse_frame(&mut buf) {
                Ok(Some(f)) => f,
                Ok(None) => break,
                Err(code) => {
                    send_close(&mut conn, Some(code), "");
                    return fail(&mut report, "bad frame");
                }
            };
            match f.opcode {
                0x8 => {
                    let code = if f.payload.len() >= 2 { u16::from_be_bytes([f.payload[0], f.payload[1]]) } else { 1005 };
                    let reason = String::from_utf8_lossy(f.payload.get(2..).unwrap_or(&[])).into_owned();
                    if !close_sent {
                        // Echo the code, as Chrome does.
                        send_close(&mut conn, if code == 1005 { None } else { Some(code) }, "");
                        close_sent = true;
                    }
                    close_received = Some((code, reason));
                    close_deadline = Some(Instant::now() + CLOSE_TIMEOUT);
                }
                0x9 => {
                    let _ = conn.write_all(&frame(0xA, &f.payload));
                    let _ = conn.flush();
                }
                0xA => {}
                0x0..=0x2 => {
                    if close_received.is_some() {
                        continue;
                    }
                    if f.opcode != 0 {
                        if message.is_some() {
                            return fail(&mut report, "new message inside a fragmented one");
                        }
                        if f.rsv1 && inflater.is_none() {
                            return fail(&mut report, "compressed frame without permessage-deflate");
                        }
                        message = Some((f.opcode, f.rsv1, Vec::new()));
                    }
                    let Some((_, _, data)) = message.as_mut() else { return fail(&mut report, "continuation without a message") };
                    data.extend_from_slice(&f.payload);
                    if f.fin {
                        let (op, compressed, mut data) = message.take().unwrap_or((1, false, Vec::new()));
                        if compressed {
                            match inflater.as_mut().map(|i| i.message(&data)) {
                                Some(Ok(d)) => data = d,
                                _ => return fail(&mut report, "bad compressed data"),
                            }
                        }
                        if op == 1 {
                            match String::from_utf8(data) {
                                Ok(s) => report(Event::Text(s)),
                                Err(_) => {
                                    send_close(&mut conn, Some(1007), "");
                                    return fail(&mut report, "text message is not UTF-8");
                                }
                            }
                        } else {
                            report(Event::Binary(data));
                        }
                    }
                }
                _ => return fail(&mut report, "unknown opcode"),
            }
        }
        // The network (after the frames already here: the handshake
        // response can bring the first ones).
        let mut chunk = [0u8; 16 * 1024];
        match conn.read(&mut chunk) {
            Ok(0) => {
                let clean = close_received.is_some();
                let (code, reason) = close_received.unwrap_or((1006, String::new()));
                return report(Event::Close { code, reason, clean, failed: false });
            }
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => continue,
            Err(e) => {
                let _ = e;
                return report(Event::Close { code: 1006, reason: String::new(), clean: false, failed: false });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accept_key_matches_rfc_6455_example() {
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn frames_parse_across_reads() {
        let mut b = vec![0x81, 0x05, b'h', b'e'];
        assert!(parse_frame(&mut b).unwrap().is_none());
        b.extend_from_slice(b"llo");
        let f = parse_frame(&mut b).unwrap().unwrap();
        assert_eq!((f.fin, f.opcode, f.payload.as_slice()), (true, 1, &b"hello"[..]));
        assert!(b.is_empty());
    }

    #[test]
    fn client_frames_are_masked() {
        let f = frame(0x1, b"hi");
        assert_eq!(f[0], 0x81);
        assert_eq!(f[1], 0x82);
        assert_eq!([f[6] ^ f[2], f[7] ^ f[3]], *b"hi");
    }

    #[test]
    fn deflated_messages_inflate_with_the_window_kept() {
        // RFC 7692 §7.2.3.2: "Hello" twice, the second referring to the first.
        let mut i = Inflater::new(false);
        assert_eq!(i.message(&[0xf2, 0x48, 0xcd, 0xc9, 0xc9, 0x07, 0x00]).unwrap(), b"Hello");
        assert_eq!(i.message(&[0xf2, 0x00, 0x11, 0x00, 0x00]).unwrap(), b"Hello");
    }

    #[test]
    fn handshake_responses_are_checked() {
        let opts = Options { url: Url::parse("ws://a.test/").unwrap(), protocols: vec!["chat".into()], origin: "null".into() };
        let key = "dGhlIHNhbXBsZSBub25jZQ==";
        let ok = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\nSec-WebSocket-Protocol: chat\r\nSec-WebSocket-Extensions: permessage-deflate; server_no_context_takeover";
        assert_eq!(check_response(ok, key, &opts), Ok(Accepted { protocol: "chat".into(), extensions: "permessage-deflate; server_no_context_takeover".into(), deflate: Some(true) }));
        assert!(check_response(&ok.replace("s3pP", "xxxx"), key, &opts).is_err());
        assert!(check_response(&ok.replace("101", "200"), key, &opts).is_err());
        assert!(check_response(&ok.replace("Protocol: chat", "Protocol: other"), key, &opts).is_err());
    }
}
