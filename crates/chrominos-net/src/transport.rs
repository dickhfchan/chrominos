//! The HTTP transport: one request, one response (whose body can be read
//! as it arrives), no redirects or cookies
//! (those are [`crate::send_following`]'s). HTTP/2 where the server offers
//! it (ALPN), HTTP/1.1 otherwise, over rustls; `gzip`, `br`, `zstd` and
//! `deflate` bodies are decoded (ADR-0023).
//!
//! The rest of the crate is blocking, one thread per load. The client is
//! asynchronous (`reqwest` on `hyper`), so it lives on a small runtime of
//! its own and each caller waits for its request there: requests to one
//! HTTP/2 host share a connection. An HTTP/2 or HTTP/3 body is read off its
//! connection as it arrives, whatever its consumer's pace, so that no
//! response holds up the others on the connection ([`Body::Drained`]).

use crate::NetError;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;
use url::Url;

/// A response as received: status, headers with lower-cased names in
/// order, and the decoded body.
pub(crate) struct Raw {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The first piece of the body: its size, and how long after the
    /// headers it came.
    pub first_chunk: (usize, Duration),
}

impl Raw {
    /// The first header named `name` (lower-case).
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// How long an HTTP/1 response's body may send nothing before its request
/// fails: nothing is queued ahead of it on its connection, so silence
/// that long is a dead one. An HTTP/2 or HTTP/3 body has no such limit:
/// it may wait behind the connection's other streams for minutes on a
/// slow link (Facebook's 250 scripts at 100 KB/s timed out after 45 s,
/// where Chrome, which has no per-response read timeout, waits), and a
/// dead connection is found by its keep-alive ping.
#[cfg(not(test))]
const RESPONSE_STALL: Duration = Duration::from_secs(45);
#[cfg(test)]
const RESPONSE_STALL: Duration = Duration::from_millis(600);

/// How long a request may wait for its response's headers.
const HEADERS_WAIT: Duration = Duration::from_secs(300);

/// The largest body kept.
const MAX_BODY: usize = 64 * 1024 * 1024;

fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        // The workers run the connections and read (and decode) every
        // HTTP/2 body as it arrives; callers' threads only wait.
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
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
    CLIENT.get_or_init(|| builder().build().expect("the HTTP client builds"))
}

/// The client's configuration.
fn builder() -> reqwest::ClientBuilder {
    {
        // A connection that cannot be made, or goes quiet, within a few
        // seconds is a bad one, and the request is retried on a fresh one
        // (`retry_idempotent`) rather than waited out. On HTTP/2 a quiet
        // connection is found by pinging it: one response there may well
        // wait a long time behind the others it shares the connection
        // with (YouTube's 8 MB script behind its 3 MB stylesheet on a
        // slow link), so a single response is given far longer. hyper
        // counts a connection as quiet while nobody *reads* its data
        // (`Recorder::record_data` runs as a body yields a frame), not
        // while none arrives: with bodies left unread it pinged a busy
        // connection, and on a slow link the answer could wait behind up
        // to a connection window's worth of DATA already on its way.
        // Reading every HTTP/2 body as it arrives (`Body::Drained`) makes
        // the ping mean what it should.
        reqwest::Client::builder()
            .connect_timeout(crate::STALL_TIMEOUT)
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
    }
}

/// A response whose headers have arrived and whose body is still to be
/// read, chunk by chunk as the server sends it (Fetch §4.6 "HTTP-network
/// fetch" step 12: the response is handed over at its headers, and its
/// body streams after).
pub(crate) struct Open {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// `h2` or `http/1.1`, as DevTools names them.
    #[cfg_attr(not(test), allow(dead_code))]
    pub protocol: &'static str,
    body: Body,
}

/// Where an [`Open`]'s body comes from.
enum Body {
    /// HTTP/1.1: read from the connection when the consumer asks; an
    /// unread body holds up only its own connection.
    Direct(reqwest::Response),
    /// HTTP/2 and HTTP/3: read off the connection as it arrives by a task
    /// on the network runtime ([`drain`]), into a buffer of its own.
    ///
    /// The `h2` crate returns flow-control capacity, the stream's and the
    /// connection's together, only as the consumer takes data
    /// (`RecvStream::release_capacity`, which hyper's body calls as it
    /// yields each frame). Read on demand, a few responses nobody was
    /// reading yet (media segments, streams a page holds open, a large
    /// body read in small steps) filled the 15 MB connection window and
    /// every other stream on the connection, unrelated requests included,
    /// stopped until the connection was given up. Chrome's network
    /// service keeps reading every stream into the loader's buffers, so
    /// the connection keeps flowing; only a stream whose buffer is full
    /// waits ([`DRAIN_AHEAD`]).
    Drained(Arc<Drain>, tokio::task::AbortHandle),
}

/// How much of a multiplexed response is read ahead of its consumer
/// before its stream is left to wait (the server is then held back by
/// the stream's own 6 MB window). A body is thus not held in memory
/// twice over, and one never read costs at most this much plus the
/// stream window, of which only the stream window counts against the
/// connection's 15 MB: two such streams together cannot stop it.
const DRAIN_AHEAD: usize = 32 * 1024 * 1024;

/// A multiplexed response's body as read so far.
struct Drain {
    state: Mutex<DrainState>,
    /// The consumer waits here for the next piece.
    arrived: Condvar,
    /// The reading task waits here for room in the buffer.
    room: tokio::sync::Notify,
}

#[derive(Default)]
struct DrainState {
    chunks: VecDeque<Vec<u8>>,
    /// Bytes in `chunks`.
    held: usize,
    /// Set at the body's end: `Some(None)` complete, `Some(Some(e))`
    /// failed (the error is handed over once).
    end: Option<Option<NetError>>,
}

/// Reads `resp`'s body into `drain` until its end, waiting while
/// [`DRAIN_AHEAD`] bytes are unread.
async fn drain(mut resp: reqwest::Response, drain: Arc<Drain>) {
    loop {
        loop {
            if drain.state.lock().unwrap_or_else(|e| e.into_inner()).held < DRAIN_AHEAD {
                break;
            }
            // `notify_one` keeps a permit, so room made between the check
            // and this wait is not missed.
            drain.room.notified().await;
        }
        let next = resp.chunk().await;
        let mut state = drain.state.lock().unwrap_or_else(|e| e.into_inner());
        match next {
            Ok(Some(chunk)) => {
                state.held += chunk.len();
                state.chunks.push_back(chunk.to_vec());
            }
            Ok(None) => state.end = Some(None),
            Err(e) => state.end = Some(Some(describe(&e))),
        }
        let done = state.end.is_some();
        drop(state);
        drain.arrived.notify_all();
        if done {
            return;
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // A body no longer wanted: stop reading it, which drops the
        // response and resets its stream.
        if let Body::Drained(_, task) = &self.body {
            task.abort();
        }
    }
}

impl Open {
    /// The first header named `name` (lower-case).
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// The next piece of the (decoded) body, as it arrives; `None` at its
    /// end. Blocks the calling thread until there is one. Not to be called
    /// from the network runtime's own threads.
    pub(crate) fn chunk(&mut self) -> Result<Option<Vec<u8>>, NetError> {
        match &mut self.body {
            Body::Direct(resp) => runtime().block_on(async move {
                match tokio::time::timeout(RESPONSE_STALL, resp.chunk()).await {
                    Ok(c) => c.map(|c| c.map(|b| b.to_vec())).map_err(|e| describe(&e)),
                    Err(_) => Err(NetError::Http("error reading a body from connection: operation timed out".to_owned())),
                }
            }),
            Body::Drained(drain, _) => {
                let mut state = drain.state.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if let Some(chunk) = state.chunks.pop_front() {
                        state.held -= chunk.len();
                        drop(state);
                        drain.room.notify_one();
                        return Ok(Some(chunk));
                    }
                    match &mut state.end {
                        Some(end) => return end.take().map_or(Ok(None), Err),
                        None => state = drain.arrived.wait(state).unwrap_or_else(|e| e.into_inner()),
                    }
                }
            }
        }
    }

    /// Reads the rest of the body.
    pub(crate) fn read_all(mut self) -> Result<Raw, NetError> {
        let mut body = Vec::new();
        let start = std::time::Instant::now();
        let mut first_chunk = (0, Duration::ZERO);
        while let Some(chunk) = self.chunk()? {
            if body.is_empty() {
                first_chunk = (chunk.len(), start.elapsed());
            }
            if body.len() + chunk.len() > MAX_BODY {
                return Err(NetError::Http(format!("response larger than {MAX_BODY} bytes")));
            }
            body.extend_from_slice(&chunk);
        }
        let headers = std::mem::take(&mut self.headers);
        Ok(Raw { status: self.status, headers, body, first_chunk })
    }
}

/// Sends one request and returns once its response headers are here.
pub(crate) fn open(method: &str, url: &Url, headers: &[(String, String)], body: Option<&[u8]>) -> Result<Open, NetError> {
    open_on(client(), method, url, headers, body)
}

fn open_on(
    client: &reqwest::Client,
    method: &str,
    url: &Url,
    headers: &[(String, String)],
    body: Option<&[u8]>,
) -> Result<Open, NetError> {
    let err = |e: &dyn std::fmt::Display| NetError::Http(e.to_string());
    let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| err(&e))?;
    let mut map = reqwest::header::HeaderMap::new();
    for (k, v) in headers {
        let name = reqwest::header::HeaderName::from_bytes(k.as_bytes()).map_err(|e| err(&e))?;
        let value = reqwest::header::HeaderValue::from_bytes(v.as_bytes()).map_err(|e| err(&e))?;
        map.append(name, value);
    }
    let method_name = method.as_str().to_owned();
    let mut request = client.request(method, url.as_str()).headers(map);
    if let Some(b) = body {
        request = request.body(b.to_vec());
    }
    runtime().block_on(async move {
        let resp = match tokio::time::timeout(HEADERS_WAIT, request.send()).await {
            Ok(r) => r.map_err(|e| describe(&e))?,
            Err(_) => return Err(NetError::Http("error sending request: operation timed out".to_owned())),
        };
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
        let body = if matches!(protocol, "h2" | "h3") {
            crate::limiter::mark_multiplexed(&crate::host_key(url));
            let state = Arc::new(Drain { state: Mutex::default(), arrived: Condvar::new(), room: tokio::sync::Notify::new() });
            let task = tokio::spawn(drain(resp, state.clone()));
            Body::Drained(state, task.abort_handle())
        } else {
            Body::Direct(resp)
        };
        Ok(Open { status, headers, protocol, body })
    })
}

/// `CHROMINOS_NET_LOG=1`: also say which protocol each response came over.
pub(crate) fn net_log() -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    /// Each large body: more than the stream window (6 MB), so several of
    /// them together are more than the connection window (15 MB).
    const BIG: usize = 8 * 1024 * 1024;
    /// More than is read ahead of a consumer ([`DRAIN_AHEAD`]).
    const HUGE: usize = DRAIN_AHEAD + 8 * 1024 * 1024;

    /// An HTTP/2 server (cleartext, prior knowledge) on 127.0.0.1 serving
    /// `/big…` as [`BIG`] bytes, `/huge…` as [`HUGE`] and anything else as
    /// `ok`; returns its port
    /// and a count of the connections it accepted.
    fn h2_server() -> (u16, Arc<AtomicUsize>) {
        let conns = Arc::new(AtomicUsize::new(0));
        let count = conns.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                tx.send(listener.local_addr().unwrap().port()).unwrap();
                loop {
                    let (sock, _) = listener.accept().await.unwrap();
                    count.fetch_add(1, Ordering::SeqCst);
                    tokio::spawn(async move {
                        let Ok(mut conn) = h2::server::handshake(sock).await else { return };
                        while let Some(Ok((req, mut respond))) = conn.accept().await {
                            let path = req.uri().path();
                            let body = if path.starts_with("/big") {
                                bytes::Bytes::from(vec![b'x'; BIG])
                            } else if path.starts_with("/huge") {
                                bytes::Bytes::from(vec![b'y'; HUGE])
                            } else {
                                bytes::Bytes::from_static(b"ok")
                            };
                            let resp = http::Response::builder()
                                .status(200)
                                .header("content-length", body.len())
                                .body(())
                                .unwrap();
                            let pause = path.starts_with("/pause");
                            if let Ok(mut send) = respond.send_response(resp, false) {
                                if pause {
                                    // Half the body, then silence for longer than
                                    // a response may stall on HTTP/1.
                                    let _ = send.send_data(body.slice(..1), false);
                                    tokio::time::sleep(RESPONSE_STALL * 3).await;
                                    let _ = send.send_data(body.slice(1..), true);
                                } else {
                                    let _ = send.send_data(body, true);
                                }
                            }
                        }
                    });
                }
            });
        });
        (rx.recv().unwrap(), conns)
    }

    /// An HTTP/2 body may go quiet for longer than an HTTP/1 one: it can be
    /// waiting behind its connection's other streams (Chrome sets no
    /// per-response read timeout), and a dead connection is found by the
    /// keep-alive ping instead. An HTTP/1 body that goes quiet fails.
    #[test]
    fn quiet_h2_bodies_are_waited_for_and_quiet_h1_bodies_fail() {
        let (port, _) = h2_server();
        let client: &'static reqwest::Client =
            Box::leak(Box::new(builder().http2_prior_knowledge().build().unwrap()));
        let url = Url::parse(&format!("http://127.0.0.1:{port}/pause")).unwrap();
        let raw = open_on(client, "GET", &url, &[], None).unwrap().read_all().unwrap();
        assert_eq!(raw.body, b"ok", "the quiet HTTP/2 body arrives whole");

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf);
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\no");
            std::thread::sleep(RESPONSE_STALL * 3);
            let _ = sock.write_all(b"k");
        });
        let client: &'static reqwest::Client = Box::leak(Box::new(builder().http1_only().build().unwrap()));
        let url = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
        let open = open_on(client, "GET", &url, &[], None).unwrap();
        assert_eq!(open.protocol, "http/1.1");
        let err = open.read_all().err().expect("the quiet HTTP/1 body fails");
        assert!(matches!(&err, NetError::Http(m) if m.contains("timed out")), "{err:?}");
    }

    /// Large HTTP/2 responses nobody reads do not hold up another request
    /// on their connection: their data is taken off the connection as it
    /// arrives, as Chrome's network service does, so the connection's
    /// flow-control window is returned (RFC 9113 §5.2) and the small
    /// response's DATA can still flow.
    #[test]
    fn unread_h2_responses_do_not_stall_their_connection() {
        let (port, conns) = h2_server();
        let client: &'static reqwest::Client =
            Box::leak(Box::new(builder().http2_prior_knowledge().build().unwrap()));
        let base = format!("http://127.0.0.1:{port}");
        let mut bigs = Vec::new();
        for i in 0..4 {
            let url = Url::parse(&format!("{base}/big{i}")).unwrap();
            let open = open_on(client, "GET", &url, &[], None).unwrap();
            assert_eq!(open.protocol, "h2");
            bigs.push(open);
        }
        // Let the large bodies arrive (or stall).
        std::thread::sleep(Duration::from_millis(500));
        let small = Url::parse(&format!("{base}/small")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let start = Instant::now();
        std::thread::spawn(move || {
            let r = open_on(client, "GET", &small, &[], None).and_then(Open::read_all);
            let _ = tx.send((r.map(|raw| raw.body), start.elapsed()));
        });
        let (body, took) = rx.recv_timeout(Duration::from_secs(40)).expect("the small request finishes");
        eprintln!("small request: {:?} after {took:?}", body.as_ref().map(|b| String::from_utf8_lossy(b).into_owned()));
        assert_eq!(body.expect("the small request succeeds"), b"ok");
        assert!(took < Duration::from_secs(3), "the small request took {took:?}");
        // The unread bodies are intact.
        for open in bigs {
            assert_eq!(open.read_all().unwrap().body.len(), BIG);
        }
        assert_eq!(conns.load(Ordering::SeqCst), 1, "all on one connection");
    }

    fn held(open: &Open) -> usize {
        match &open.body {
            Body::Drained(drain, _) => drain.state.lock().unwrap().held,
            Body::Direct(_) => panic!("an HTTP/2 response is drained"),
        }
    }

    /// A body nobody reads is read ahead only so far; the rest waits on
    /// its own stream's window, and arrives once the consumer reads.
    #[test]
    fn h2_read_ahead_is_bounded_per_response() {
        let (port, _) = h2_server();
        let client = builder().http2_prior_knowledge().build().unwrap();
        let url = Url::parse(&format!("http://127.0.0.1:{port}/huge")).unwrap();
        let open = open_on(&client, "GET", &url, &[], None).unwrap();
        let start = Instant::now();
        while held(&open) < DRAIN_AHEAD && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(300));
        let ahead = held(&open);
        assert!(ahead >= DRAIN_AHEAD, "read ahead {ahead}");
        // At most one more chunk past the limit.
        assert!(ahead < DRAIN_AHEAD + 1024 * 1024, "read ahead {ahead}");
        let body = open.read_all().unwrap().body;
        assert_eq!(body.len(), HUGE);
        assert!(body.iter().all(|&b| b == b'y'));
    }
}
