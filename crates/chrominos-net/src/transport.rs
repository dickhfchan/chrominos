//! The HTTP transport: one request, one response (whose body can be read
//! as it arrives), no redirects or cookies
//! (those are [`crate::send_following`]'s). HTTP/2 where the server offers
//! it (ALPN), HTTP/1.1 otherwise, over rustls; `gzip`, `br`, `zstd` and
//! `deflate` bodies are decoded (ADR-0023).
//!
//! The rest of the crate is blocking, one thread per load. The client is
//! asynchronous (`reqwest` on `hyper`), so it lives on a small runtime of
//! its own and each caller waits for its request there: requests to one
//! HTTP/2 host share a connection.

use crate::NetError;
use std::sync::OnceLock;
use std::time::Duration;
use url::Url;

/// A response as received: status, headers with lower-cased names in
/// order, and the decoded body.
pub(crate) struct Raw {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Raw {
    /// The first header named `name` (lower-case).
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// How long one response may send nothing before its request fails.
const RESPONSE_STALL: Duration = Duration::from_secs(45);

/// The largest body kept.
const MAX_BODY: usize = 64 * 1024 * 1024;

fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("chrominos-net")
            .enable_all()
            .build()
            .expect("the network runtime starts")
    })
}

/// One client for the process, so connections (and TLS sessions) to a host
/// are reused across a page's subresources, scripts' requests and
/// navigations.
fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        // A connection that cannot be made, or goes quiet, within a few
        // seconds is a bad one, and the request is retried on a fresh one
        // (`retry_idempotent`) rather than waited out. On HTTP/2 a quiet
        // connection is found by pinging it: one response there may well
        // wait a long time behind the others it shares the connection
        // with (YouTube's 8 MB script behind its 3 MB stylesheet on a
        // slow link), so a single response is given far longer.
        reqwest::Client::builder()
            .connect_timeout(crate::STALL_TIMEOUT)
            .read_timeout(RESPONSE_STALL)
            .timeout(Duration::from_secs(300))
            .http2_keep_alive_interval(crate::STALL_TIMEOUT)
            .http2_keep_alive_timeout(crate::STALL_TIMEOUT)
            // Chrome's flow-control windows (6 MB a stream, 15 MB a
            // connection): hyper's adaptive window starts at HTTP/2's
            // 64 KB and grows only as it measures the link, so on a
            // link with a long round trip (300 ms through a VPN) a
            // large response arrived at a fraction of the line's speed:
            // 10 MB in 12–37 s where these windows take 6 s, as curl does.
            .http2_initial_stream_window_size(6 * 1024 * 1024)
            .http2_initial_connection_window_size(15 * 1024 * 1024)
            .user_agent(crate::USER_AGENT)
            // Redirects are followed by `send_following`, which keeps
            // each response's cookies.
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .pool_max_idle_per_host(crate::IDLE_PER_HOST)
            .pool_idle_timeout(crate::IDLE_AGE)
            .build()
            .expect("the HTTP client builds")
    })
}

/// A response whose headers have arrived and whose body is still to be
/// read, chunk by chunk as the server sends it (Fetch §4.6 "HTTP-network
/// fetch" step 12: the response is handed over at its headers, and its
/// body streams after).
pub(crate) struct Open {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// `h2` or `http/1.1`, as DevTools names them.
    pub protocol: &'static str,
    /// The server's address.
    pub remote: Option<std::net::SocketAddr>,
    resp: reqwest::Response,
}

impl Open {
    /// The first header named `name` (lower-case).
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// The next piece of the (decoded) body, as it arrives; `None` at its
    /// end. Blocks the calling thread until there is one.
    pub(crate) fn chunk(&mut self) -> Result<Option<Vec<u8>>, NetError> {
        let resp = &mut self.resp;
        runtime().block_on(async move { resp.chunk().await.map(|c| c.map(|b| b.to_vec())).map_err(|e| describe(&e)) })
    }

    /// Reads the rest of the body.
    pub(crate) fn read_all(mut self) -> Result<Raw, NetError> {
        let mut body = Vec::new();
        while let Some(chunk) = self.chunk()? {
            if body.len() + chunk.len() > MAX_BODY {
                return Err(NetError::Http(format!("response larger than {MAX_BODY} bytes")));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Raw { status: self.status, headers: self.headers, body })
    }
}

/// Sends one request and returns once its response headers are here.
pub(crate) fn open(method: &str, url: &Url, headers: &[(String, String)], body: Option<&[u8]>) -> Result<Open, NetError> {
    let err = |e: &dyn std::fmt::Display| NetError::Http(e.to_string());
    let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| err(&e))?;
    let mut map = reqwest::header::HeaderMap::new();
    for (k, v) in headers {
        let name = reqwest::header::HeaderName::from_bytes(k.as_bytes()).map_err(|e| err(&e))?;
        let value = reqwest::header::HeaderValue::from_bytes(v.as_bytes()).map_err(|e| err(&e))?;
        map.append(name, value);
    }
    let method_name = method.as_str().to_owned();
    let mut request = client().request(method, url.as_str()).headers(map);
    if let Some(b) = body {
        request = request.body(b.to_vec());
    }
    runtime().block_on(async move {
        let resp = request.send().await.map_err(|e| describe(&e))?;
        let status = resp.status().as_u16();
        if net_log() {
            // The path only: queries can carry session tokens.
            let u = resp.url();
            eprintln!("[net] {:?} {method_name} {status} {}{}", resp.version(), u.host_str().unwrap_or(""), u.path());
        }
        let headers =
            resp.headers().iter().map(|(k, v)| (k.as_str().to_owned(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect();
        let protocol = match resp.version() {
            reqwest::Version::HTTP_2 => "h2",
            reqwest::Version::HTTP_3 => "h3",
            reqwest::Version::HTTP_10 => "http/1.0",
            _ => "http/1.1",
        };
        let remote = resp.remote_addr();
        Ok(Open { status, headers, protocol, remote, resp })
    })
}

/// `CHROMINOS_NET_LOG=1`: also say which protocol each response came over.
fn net_log() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CHROMINOS_NET_LOG").is_some_and(|v| v != "0"))
}

/// An error with its causes (`reqwest` says only "error sending request"
/// at the top).
fn describe(e: &reqwest::Error) -> NetError {
    let mut msg = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        msg.push_str(": ");
        msg.push_str(&s.to_string());
        source = s.source();
    }
    NetError::Http(msg)
}
