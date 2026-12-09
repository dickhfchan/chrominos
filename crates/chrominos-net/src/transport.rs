//! The HTTP transport: one request, one response, no redirects or cookies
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
            .http2_adaptive_window(true)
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

/// Sends one request and reads the whole response.
pub(crate) fn send(method: &str, url: &Url, headers: &[(String, String)], body: Option<&[u8]>) -> Result<Raw, NetError> {
    let err = |e: &dyn std::fmt::Display| NetError::Http(e.to_string());
    let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| err(&e))?;
    let mut map = reqwest::header::HeaderMap::new();
    for (k, v) in headers {
        let name = reqwest::header::HeaderName::from_bytes(k.as_bytes()).map_err(|e| err(&e))?;
        let value = reqwest::header::HeaderValue::from_bytes(v.as_bytes()).map_err(|e| err(&e))?;
        map.append(name, value);
    }
    let mut request = client().request(method, url.as_str()).headers(map);
    if let Some(b) = body {
        request = request.body(b.to_vec());
    }
    runtime().block_on(async move {
        let mut resp = request.send().await.map_err(|e| describe(&e))?;
        let status = resp.status().as_u16();
        if net_log() {
            eprintln!("[net] {:?} {}", resp.version(), resp.url().host_str().unwrap_or(""));
        }
        let headers = resp.headers().iter().map(|(k, v)| (k.as_str().to_owned(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect();
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| describe(&e))? {
            if body.len() + chunk.len() > MAX_BODY {
                return Err(NetError::Http(format!("response larger than {MAX_BODY} bytes")));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Raw { status, headers, body })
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
