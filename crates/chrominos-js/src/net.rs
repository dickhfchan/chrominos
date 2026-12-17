//! Script networking (FR-JS-7) and URL parsing (FR-JS-8) for the prelude's
//! `fetch()`, `XMLHttpRequest` and `URL`.
//!
//! A request starts on its own thread (`netStart`); its headers are
//! collected when they arrive (`netHead`) and its body as it arrives
//! (`netRead`), or whole (`netTake`), so the requests a page starts in one
//! task overlap on the network and a streamed body is usable from its
//! first bytes, as in Chrome. Cookies go with a request as its credentials
//! mode says (Fetch §3.1.4: `fetch`'s `credentials`, XHR's
//! `withCredentials`), and the response is filtered by a CORS check
//! (Fetch §4.9, simplified: no preflight) so scripts see what Chrome would
//! let them see.

use crate::engine::HostValue;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use url::Url;

/// Request headers a script may not set (Fetch §2.2.2 "forbidden request
/// header"); they are dropped silently, as browsers do.
fn is_forbidden_header(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(
        n.as_str(),
        "accept-charset"
            | "accept-encoding"
            | "access-control-request-headers"
            | "access-control-request-method"
            | "connection"
            | "content-length"
            | "cookie"
            | "cookie2"
            | "date"
            | "dnt"
            | "expect"
            | "host"
            | "keep-alive"
            | "origin"
            | "referer"
            | "set-cookie"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "user-agent"
            | "via"
    ) || n.starts_with("proxy-")
        || n.starts_with("sec-")
}

/// What has arrived of one request: written by its thread, read by the
/// page's.
#[derive(Default)]
struct Flow {
    /// The response's status and headers (a response with an empty body),
    /// or the failure before them.
    head: Option<Result<chrominos_net::Response, String>>,
    /// Body bytes received and not yet taken.
    body: Vec<u8>,
    /// The body's end, or the failure that cut it off.
    end: Option<Result<(), String>>,
}

struct Entry {
    url: Url,
    flow: Arc<Mutex<Flow>>,
    /// Set when script aborts: the thread stops reading, which closes the
    /// response.
    cancel: Arc<AtomicBool>,
    thread: JoinHandle<()>,
    started: std::time::Instant,
    /// A `no-cors` request (a subresource, or `fetch()` in that mode),
    /// whose response is not CORS-checked.
    no_cors: bool,
    /// A `same-origin` request, which no other origin may answer.
    same_origin: bool,
    /// `include` credentials mode, whose response gets the stricter CORS
    /// check.
    include: bool,
    /// Script has seen the headers (`netHead`).
    head_seen: bool,
    /// Script has read some of the body (`netRead`).
    read_any: bool,
}

impl Entry {
    fn flow(&self) -> std::sync::MutexGuard<'_, Flow> {
        self.flow.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether something has arrived that script has not seen: the
    /// headers, body bytes or the end.
    fn has_news(&self) -> bool {
        let f = self.flow();
        f.head.is_some() && (!self.head_seen || !f.body.is_empty() || f.end.is_some())
    }
}

/// In-flight requests of one document.
///
/// As in Chrome, a response is handed to script when its headers arrive
/// and its body follows as the server sends it (Fetch §4.6 step 12): a
/// streamed body (YouTube's video, sent at the pace it plays) is usable
/// from its first bytes instead of after its last (ADR-0033).
#[derive(Default)]
pub(crate) struct Requests {
    /// The document has an opaque origin (a sandboxed frame): every
    /// request is cross-origin, from `null`.
    pub(crate) opaque_origin: bool,
    next: u32,
    running: HashMap<u32, Entry>,
}

fn lock(flow: &Mutex<Flow>) -> std::sync::MutexGuard<'_, Flow> {
    flow.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Reads `req`'s response into `flow` as it arrives, until its end or
/// until `cancel` is set.
fn stream(req: &chrominos_net::Request, flow: &Mutex<Flow>, cancel: &AtomicBool) {
    let mut resp = match chrominos_net::request_streaming(req) {
        Ok(r) => r,
        Err(e) => {
            let mut f = lock(flow);
            f.head = Some(Err(e.to_string()));
            f.end = Some(Err(e.to_string()));
            return;
        }
    };
    let head = chrominos_net::Response {
        url: resp.url.clone(),
        status: resp.status,
        status_text: resp.status_text.clone(),
        headers: resp.headers.clone(),
        body: Vec::new(),
    };
    lock(flow).head = Some(Ok(head));
    loop {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let next = resp.next_chunk();
        let mut f = lock(flow);
        match next {
            Ok(Some(chunk)) => f.body.extend_from_slice(&chunk),
            Ok(None) => {
                f.end = Some(Ok(()));
                return;
            }
            Err(e) => {
                f.end = Some(Err(e.to_string()));
                return;
            }
        }
    }
}

impl Requests {
    /// `netStart(method, url, headers: [[name, value]…], body | null,
    /// binary, credentials)` → request id, or `null` for an unparsable URL.
    /// A text body is sent as UTF-8; a binary one is a string of chars
    /// U+0000–U+00FF, one per byte (ArrayBuffer, typed array and Blob
    /// bodies). `credentials` is `"omit"`, `"same-origin"` (the default)
    /// or `"include"`; a seventh, `"xhr"`, says an `XMLHttpRequest` made
    /// it (DevTools lists it as XHR, ADR-0072); an eighth is the request's
    /// mode, `"cors"` (the default), `"no-cors"` or `"same-origin"`.
    pub(crate) fn start(&mut self, base: Option<&Url>, args: &[HostValue]) -> HostValue {
        let s = |i: usize| args.get(i).map(|v| v.as_str().into_owned()).unwrap_or_default();
        let Ok(url) = Url::parse(&s(1)) else { return HostValue::Null };
        let mut headers: Vec<(String, String)> = match args.get(2) {
            Some(HostValue::Array(pairs)) => pairs
                .iter()
                .filter_map(|p| match p {
                    HostValue::Array(kv) if kv.len() == 2 => Some((kv[0].as_str().into_owned(), kv[1].as_str().into_owned())),
                    _ => None,
                })
                .filter(|(k, _)| !is_forbidden_header(k))
                .collect(),
            _ => Vec::new(),
        };
        let page_origin = page_origin(base.filter(|_| !self.opaque_origin));
        let same_origin = url.origin().ascii_serialization() == page_origin;
        let credentials = args.get(5).map(|v| v.as_str().into_owned()).unwrap_or_default();
        let include = credentials == "include";
        let credentials = match credentials.as_str() {
            // A document with an opaque origin is cross-site to all, so only
            // `SameSite=None` cookies would go; which those are is not kept
            // (see `cookies.rs`), so none do.
            "include" => !self.opaque_origin,
            "omit" => false,
            // "same-origin", the default (and XHR without withCredentials).
            _ => same_origin,
        };
        // Request metadata Chrome sends with every script request; sites
        // check `Origin` and `Referer` on POSTs against cross-site forgery
        // (Facebook rejects a POST without them). `Origin` goes with
        // cross-origin requests and with anything but GET and HEAD (Fetch
        // §3.1.7, §4.1 step 6.5); `Referer` under the default policy,
        // strict-origin-when-cross-origin.
        // A `no-cors` GET to another origin carries no `Origin`.
        let mode = match args.get(7).map(HostValue::as_str).as_deref() {
            Some("no-cors") => "no-cors",
            Some("same-origin") => "same-origin",
            _ => "cors",
        };
        let method = s(0).to_ascii_uppercase();
        if (!same_origin && mode == "cors") || !matches!(method.as_str(), "GET" | "HEAD") {
            headers.push(("origin".into(), page_origin.clone()));
        }
        let initiator = chrominos_net::NavigationContext::from_page(base);
        if let Some(r) = initiator.referrer(&url) {
            headers.push(("referer".into(), r));
        }
        headers.push(("sec-fetch-site".into(), if self.opaque_origin { "cross-site" } else { initiator.site(&url) }.to_owned()));
        headers.push(("sec-fetch-mode".into(), mode.into()));
        headers.push(("sec-fetch-dest".into(), "empty".into()));
        let binary = matches!(args.get(4), Some(HostValue::Bool(true)));
        let body = match args.get(3) {
            None | Some(HostValue::Null | HostValue::Undefined) => None,
            Some(v) if binary => Some(v.as_str().chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect()),
            Some(v) => Some(v.as_str().into_owned().into_bytes()),
        };
        let req = chrominos_net::Request { method, url: url.clone(), headers, body, credentials };
        let (flow, cancel) = (Arc::new(Mutex::new(Flow::default())), Arc::new(AtomicBool::new(false)));
        let (f, c) = (Arc::clone(&flow), Arc::clone(&cancel));
        // What asks, and how urgent Chrome finds it: a synchronous
        // `XMLHttpRequest` most, `fetch()` with `priority: 'low'` least.
        let (kind, urgency) = match args.get(6).map(HostValue::as_str).as_deref() {
            Some("xhr") => (chrominos_net::observe::Kind::Xhr, "u=1, i"),
            Some("xhrsync") => (chrominos_net::observe::Kind::Xhr, "u=0, i"),
            Some("fetchlow") => (chrominos_net::observe::Kind::Fetch, "i"),
            _ => (chrominos_net::observe::Kind::Fetch, "u=1, i"),
        };
        let refused = (mode == "same-origin" && !same_origin && url.scheme() != "data").then(|| not_same_origin(&url, &page_origin));
        let thread = std::thread::spawn(chrominos_net::observe::carry(move || {
            if let Some(why) = refused {
                let mut f = lock(&f);
                f.head = Some(Err(why.clone()));
                f.end = Some(Err(why));
                return;
            }
            chrominos_net::observe::with_urgency(urgency, || chrominos_net::observe::with_kind(kind, || stream(&req, &f, &c)))
        }));
        HostValue::Number(f64::from(self.add(Entry {
            url,
            flow,
            cancel,
            thread,
            started: std::time::Instant::now(),
            no_cors: mode == "no-cors",
            same_origin: mode == "same-origin",
            include,
            head_seen: false,
            read_any: false,
        })))
    }

    fn add(&mut self, entry: Entry) -> u32 {
        self.next += 1;
        self.running.insert(self.next, entry);
        self.next
    }

    /// The picture `url` (an `img` or `Image` a script set) → request id,
    /// or `null` for an unparsable URL: a `no-cors` GET through the
    /// HTTP cache, kept there for the engine's own use of it.
    pub(crate) fn start_subresource(&mut self, args: &[HostValue]) -> HostValue {
        let Some(Ok(url)) = args.first().map(|v| Url::parse(&v.as_str())) else { return HostValue::Null };
        self.start_load(url, chrominos_net::observe::Kind::Image, None)
    }

    /// [`Self::start_subresource`] for `url`, whose response `load` gives
    /// when the embedder already has it on its way (the load's own
    /// stylesheets, [`crate::LayoutProvider::parser_sheet`]).
    pub(crate) fn start_sheet(&mut self, url: Url, load: Option<crate::SheetLoader>) -> HostValue {
        self.start_load(url, chrominos_net::observe::Kind::Stylesheet, load)
    }

    fn start_load(&mut self, url: Url, kind: chrominos_net::observe::Kind, load: Option<crate::SheetLoader>) -> HostValue {
        let u = url.clone();
        let (flow, cancel) = (Arc::new(Mutex::new(Flow::default())), Arc::new(AtomicBool::new(false)));
        let f = Arc::clone(&flow);
        let thread = std::thread::spawn(chrominos_net::observe::carry(move || {
            let r = match load {
                Some(load) => load(),
                None => chrominos_net::observe::with_kind(kind, || {
                    chrominos_net::preload_wait(&u, chrominos_net::Priority::High).map_err(|e| e.to_string())
                }),
            };
            let mut f = lock(&f);
            match r {
                Ok(r) => {
                    f.head = Some(Ok(chrominos_net::Response {
                        url: r.url,
                        status: r.status,
                        status_text: String::new(),
                        headers: vec![("content-type".into(), r.mime_type)],
                        body: Vec::new(),
                    }));
                    f.body = r.body;
                    f.end = Some(Ok(()));
                }
                Err(e) => {
                    f.head = Some(Err(e.clone()));
                    f.end = Some(Err(e));
                }
            }
        }));
        HostValue::Number(f64::from(self.add(Entry {
            url,
            flow,
            cancel,
            thread,
            started: std::time::Instant::now(),
            no_cors: true,
            same_origin: false,
            include: false,
            head_seen: false,
            read_any: false,
        })))
    }

    fn id(args: &[HostValue]) -> Option<u32> {
        match args.first() {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            Some(HostValue::Number(n)) => Some(*n as u32),
            _ => None,
        }
    }

    /// `netReady(id)`: whether the response's headers (or its failure)
    /// have arrived, so `netHead` has them.
    pub(crate) fn ready(&self, args: &[HostValue]) -> HostValue {
        let ready = Self::id(args).and_then(|id| self.running.get(&id)).is_none_or(|e| e.flow().head.is_some());
        HostValue::Bool(ready)
    }

    /// `netDone(id)`: whether the whole body (or its failure) has arrived,
    /// so `netTake` will not wait.
    pub(crate) fn done(&self, args: &[HostValue]) -> HostValue {
        let done = Self::id(args).and_then(|id| self.running.get(&id)).is_none_or(|e| e.flow().end.is_some());
        HostValue::Bool(done)
    }

    /// The headers of request `id` once here, after the CORS check of a
    /// cors-mode request.
    fn head_of(&self, base: Option<&Url>, id: u32) -> Option<Result<chrominos_net::Response, String>> {
        let e = self.running.get(&id)?;
        let head = e.flow().head.clone()?;
        let base = base.filter(|_| !self.opaque_origin);
        Some(head.and_then(|h| {
            if e.same_origin && !is_same_origin(base, &h.url) {
                return Err(not_same_origin(&h.url, &page_origin(base)));
            }
            if !e.no_cors {
                cors_check(base, &e.url, &h, e.include)?;
            }
            Ok(h)
        }))
    }

    /// `netHead(id)` → `[status, statusText, url, [[name, value]…], type]`
    /// (`type` as `Response.type`: `basic`, `cors` or `opaque`) once the
    /// headers are here, `[0, message]` for a network error (including
    /// a CORS failure, which also ends the request), or `null` while they
    /// are not. The body is then read with `netRead`, or whole with
    /// `netTake`.
    pub(crate) fn head(&mut self, base: Option<&Url>, args: &[HostValue]) -> HostValue {
        let Some(id) = Self::id(args) else { return HostValue::Null };
        let head = self.head_of(base, id);
        if head.is_some()
            && let Some(e) = self.running.get_mut(&id)
        {
            e.head_seen = true;
        }
        let base = base.filter(|_| !self.opaque_origin);
        let kind = match self.running.get(&id) {
            Some(e) if head.as_ref().is_some_and(|h| h.as_ref().is_ok_and(|h| !is_same_origin(base, &e.url) || !is_same_origin(base, &h.url))) => {
                if e.no_cors { "opaque" } else { "cors" }
            }
            _ => "basic",
        };
        match head {
            None => HostValue::Null,
            Some(Ok(h)) => HostValue::Array(vec![
                HostValue::Number(f64::from(h.status)),
                HostValue::String(h.status_text),
                HostValue::String(h.url.to_string()),
                HostValue::Array(
                    h.headers.into_iter().map(|(k, v)| HostValue::Array(vec![HostValue::String(k), HostValue::String(v)])).collect(),
                ),
                HostValue::String(kind.to_owned()),
            ]),
            Some(Err(msg)) => {
                self.abort(&[HostValue::Number(f64::from(id))]);
                HostValue::Array(vec![HostValue::Number(0.0), HostValue::String(msg)])
            }
        }
    }

    /// `netRead(id)` → `[bytes, state, error]`: the body bytes received
    /// since the last read (a binary string, one char per byte), and
    /// `state` 0 while more may come, 1 at the body's end, 2 when the
    /// connection failed (`error` says how). The request is forgotten once
    /// it has ended.
    pub(crate) fn read(&mut self, args: &[HostValue]) -> HostValue {
        let Some(id) = Self::id(args) else { return HostValue::Null };
        let Some(e) = self.running.get(&id) else {
            return HostValue::Array(vec![HostValue::String(String::new()), HostValue::Number(1.0), HostValue::Null]);
        };
        let (bytes, end) = {
            let mut f = e.flow();
            (std::mem::take(&mut f.body), f.end.clone())
        };
        if !bytes.is_empty() && !e.read_any && net_log() {
            eprintln!(
                "[net] script reads the body of {} from {} ms",
                e.url.as_str().chars().take(90).collect::<String>(),
                e.started.elapsed().as_millis()
            );
        }
        if let Some(e) = self.running.get_mut(&id) {
            e.read_any |= !bytes.is_empty();
        }
        let (state, error) = match end {
            None => (0.0, HostValue::Null),
            Some(Ok(())) => (1.0, HostValue::Null),
            Some(Err(msg)) => (2.0, HostValue::String(msg)),
        };
        if end_reached(state) {
            self.running.remove(&id);
        }
        HostValue::Array(vec![HostValue::String(bytes.iter().map(|&b| char::from(b)).collect()), HostValue::Number(state), error])
    }

    /// `netAbort(id)`: stops reading the response and forgets the request
    /// (an aborted `fetch` or `XMLHttpRequest`).
    pub(crate) fn abort(&mut self, args: &[HostValue]) -> HostValue {
        if let Some(e) = Self::id(args).and_then(|id| self.running.remove(&id)) {
            e.cancel.store(true, Ordering::Relaxed);
        }
        HostValue::Undefined
    }

    /// Waits for the whole of request `id` and forgets it: the response
    /// with its body, after the CORS check of a cors-mode request, and
    /// whether it was a `no-cors` request.
    fn finish(&mut self, base: Option<&Url>, id: u32) -> Result<(chrominos_net::Response, bool), String> {
        let e = self.running.remove(&id).ok_or("no such request")?;
        let Entry { url, flow, thread, no_cors, include, .. } = e;
        thread.join().map_err(|_| "request thread panicked".to_owned())?;
        let mut f = lock(&flow);
        let mut resp = f.head.take().ok_or("no response")??;
        f.end.take().unwrap_or(Ok(()))?;
        resp.body = std::mem::take(&mut f.body);
        if !no_cors {
            cors_check(base.filter(|_| !self.opaque_origin), &url, &resp, include)?;
        }
        Ok((resp, no_cors))
    }

    /// The response of request `id` with its body as bytes (an image's),
    /// after the CORS check of a cors-mode request, and whether it was a
    /// `no-cors` request. Blocks until the whole response has arrived.
    pub(crate) fn take_raw(&mut self, base: Option<&Url>, id: u32) -> Result<(chrominos_net::Response, bool), String> {
        self.finish(base, id)
    }

    /// Whether any request is still receiving (its headers or its body).
    pub(crate) fn busy(&self) -> bool {
        self.running.values().any(|e| e.flow().end.is_none())
    }

    /// Whether the page load should keep waiting for the network: nothing
    /// has arrived that script has not seen (headers, body bytes, the end
    /// of a body), and some request still receiving is younger than `hold`
    /// (older ones arrive after load instead).
    pub(crate) fn worth_waiting(&self, hold: std::time::Duration) -> bool {
        !self.running.values().any(Entry::has_news) && self.running.values().any(|e| e.flow().end.is_none() && e.started.elapsed() < hold)
    }

    /// `netTake(id)` → `[status, statusText, url, [[name, value]…], text,
    /// raw]`, or `[0, message]` for a network error (including a CORS
    /// failure). `text` is the body decoded as UTF-8 (without a byte order
    /// mark); `raw` is the bytes as a binary string when they are not
    /// exactly the UTF-8 of `text`, else `null`.
    /// Blocks until the whole response has arrived.
    pub(crate) fn take(&mut self, base: Option<&Url>, args: &[HostValue]) -> HostValue {
        let Some(id) = Self::id(args) else { return HostValue::Null };
        if !self.running.contains_key(&id) {
            return HostValue::Null;
        }
        let error = |msg: String| HostValue::Array(vec![HostValue::Number(0.0), HostValue::String(msg)]);
        let resp = match self.finish(base, id) {
            Ok((r, _)) => r,
            Err(e) => return error(e),
        };
        let headers =
            resp.headers.iter().map(|(k, v)| HostValue::Array(vec![HostValue::String(k.clone()), HostValue::String(v.clone())])).collect();
        let bytes = resp.body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&resp.body);
        let raw = if bytes.len() == resp.body.len() && std::str::from_utf8(bytes).is_ok() {
            HostValue::Null
        } else {
            HostValue::String(resp.body.iter().map(|&b| char::from(b)).collect())
        };
        HostValue::Array(vec![
            HostValue::Number(f64::from(resp.status)),
            HostValue::String(resp.status_text.clone()),
            HostValue::String(resp.url.to_string()),
            HostValue::Array(headers),
            HostValue::String(String::from_utf8_lossy(bytes).into_owned()),
            raw,
        ])
    }
}

/// `CHROMINOS_NET_LOG=1`: also say when script starts reading a streamed
/// body.
fn net_log() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CHROMINOS_NET_LOG").is_some_and(|v| v != "0"))
}

fn end_reached(state: f64) -> bool {
    state > 0.0
}

/// The document's origin, serialised (`null` for opaque origins).
pub(crate) fn page_origin(base: Option<&Url>) -> String {
    base.map_or_else(|| "null".to_owned(), |b| b.origin().ascii_serialization())
}

/// Whether the page at `base` may read `url` without a CORS check.
fn is_same_origin(base: Option<&Url>, url: &Url) -> bool {
    url.scheme() == "data" || url.origin().ascii_serialization() == page_origin(base)
}

/// Chrome's message for a `same-origin` request another origin would answer.
fn not_same_origin(url: &Url, origin: &str) -> String {
    format!("Fetch API cannot load {url}. Request mode is \"same-origin\" but the URL's origin is not same as the request origin {origin}.")
}

/// Fetch §4.9 "CORS check": a cross-origin response must carry
/// `Access-Control-Allow-Origin: *` or the page's origin; when cookies were
/// sent (`include`), exactly the page's origin and
/// `Access-Control-Allow-Credentials: true`. The messages are Chrome's.
fn cors_check(base: Option<&Url>, requested: &Url, resp: &chrominos_net::Response, include: bool) -> Result<(), String> {
    let origin = page_origin(base);
    if is_same_origin(base, requested) && is_same_origin(base, &resp.url) {
        return Ok(());
    }
    let blocked = |why: &str| format!("Access to fetch at '{}' from origin '{origin}' has been blocked by CORS policy: {why}", resp.url);
    match resp.header("access-control-allow-origin").map(str::trim) {
        Some("*") if include => Err(blocked(
            "The value of the 'Access-Control-Allow-Origin' header in the response must not be the wildcard '*' when the request's credentials mode is 'include'.",
        )),
        Some(o) if o == "*" || o == origin => {
            let allow = resp.header("access-control-allow-credentials").map_or("", str::trim);
            if include && allow != "true" {
                Err(blocked(&format!(
                    "The value of the 'Access-Control-Allow-Credentials' header in the response is '{allow}' which must be 'true' when the request's credentials mode is 'include'."
                )))
            } else {
                Ok(())
            }
        }
        Some(o) => {
            Err(blocked(&format!("The 'Access-Control-Allow-Origin' header has a value '{o}' that is not equal to the supplied origin.")))
        }
        None => Err(blocked("No 'Access-Control-Allow-Origin' header is present on the requested resource.")),
    }
}

/// `urlParts(href, base | null)` → `[href, protocol, username, password,
/// host, hostname, port, pathname, search, hash, origin]` (WHATWG URL
/// §6.1 getters), or `null` when parsing fails.
pub(crate) fn url_parts(args: &[HostValue]) -> HostValue {
    let href = args.first().map(|v| v.as_str().into_owned()).unwrap_or_default();
    let parsed = match args.get(1) {
        None | Some(HostValue::Null | HostValue::Undefined) => Url::parse(&href),
        Some(b) => Url::parse(&b.as_str()).and_then(|b| b.join(&href)),
    };
    let Ok(u) = parsed else { return HostValue::Null };
    let host = u.host_str().unwrap_or("").to_owned();
    let port = u.port().map(|p| p.to_string()).unwrap_or_default();
    let with_prefix = |p: &str, v: Option<&str>| v.filter(|v| !v.is_empty()).map(|v| format!("{p}{v}")).unwrap_or_default();
    let strings = [
        u.to_string(),
        format!("{}:", u.scheme()),
        u.username().to_owned(),
        u.password().unwrap_or("").to_owned(),
        if port.is_empty() { host.clone() } else { format!("{host}:{port}") },
        host,
        port,
        u.path().to_owned(),
        with_prefix("?", u.query()),
        with_prefix("#", u.fragment()),
        u.origin().ascii_serialization(),
    ];
    HostValue::Array(strings.into_iter().map(HostValue::String).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(url: &str, acao: Option<&str>) -> chrominos_net::Response {
        chrominos_net::Response {
            url: Url::parse(url).unwrap(),
            status: 200,
            status_text: "OK".into(),
            headers: acao.map(|a| vec![("access-control-allow-origin".to_owned(), a.to_owned())]).unwrap_or_default(),
            body: Vec::new(),
        }
    }

    #[test]
    fn cors() {
        let page = Url::parse("https://www.google.com/").unwrap();
        let same = Url::parse("https://www.google.com/x").unwrap();
        let other = Url::parse("https://api.example/x").unwrap();
        assert!(cors_check(Some(&page), &same, &resp("https://www.google.com/x", None), false).is_ok());
        assert!(cors_check(Some(&page), &other, &resp("https://api.example/x", None), false).is_err());
        assert!(cors_check(Some(&page), &other, &resp("https://api.example/x", Some("*")), false).is_ok());
        assert!(cors_check(Some(&page), &other, &resp("https://api.example/x", Some("https://www.google.com")), false).is_ok());
        assert!(cors_check(Some(&page), &same, &resp("https://evil.example/", None), false).is_err(), "redirected cross-origin");
    }

    #[test]
    fn forbidden_headers() {
        assert!(is_forbidden_header("User-Agent") && is_forbidden_header("sec-fetch-mode") && is_forbidden_header("Proxy-Foo"));
        assert!(!is_forbidden_header("content-type") && !is_forbidden_header("x-client-data"));
    }

    #[test]
    fn url_getters() {
        let s = |v: &str| HostValue::String(v.into());
        let HostValue::Array(p) = url_parts(&[s("../b?q=1#h"), s("https://u:pw@a.com:8080/x/y")]) else { panic!() };
        let p: Vec<String> = p.iter().map(|v| v.as_str().into_owned()).collect();
        assert_eq!(
            p,
            [
                "https://u:pw@a.com:8080/b?q=1#h",
                "https:",
                "u",
                "pw",
                "a.com:8080",
                "a.com",
                "8080",
                "/b",
                "?q=1",
                "#h",
                "https://a.com:8080"
            ]
        );
        assert_eq!(url_parts(&[s("not a url")]), HostValue::Null);
    }
}
