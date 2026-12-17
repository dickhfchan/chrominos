//! Network observers (ADR-0072): what DevTools' Network panel lists.
//!
//! Each request a page makes is reported, while someone observes its
//! *context*, as Chrome's network service reports it to DevTools: the
//! request about to be sent (again for each redirect), the headers each
//! hop actually sent and received, the response, its body and the end, or
//! the failure.
//!
//! * **Contexts.** A context is a number the embedder gives the threads
//!   that load for one tab ([`set_context`]): the browser uses the tab's
//!   id. Threads a loader starts take its context along
//!   ([`carry`]); requests made on threads without one are not reported.
//! * **Off by default.** With no observer, [`start`] is one atomic load
//!   and nothing is kept or copied.
//! * **Kinds.** What a request is for (Chrome's resource type) comes from
//!   whoever makes it: navigations are documents, script requests say
//!   `fetch` or `XMLHttpRequest`, the preload scanner says what the
//!   element asked for ([`with_kind`]); otherwise the URL's extension,
//!   then the response's MIME type, decide.
//! * **Cache hits.** A response that a preload already fetched is not
//!   listed again for the context that listed it since its last document,
//!   nor one that joined a load in flight (that load lists it): Chrome
//!   lists a preloaded resource once.

use crate::{NetError, Url};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};
use std::time::{Instant, SystemTime};

/// What a request is for: Chrome's `Network.ResourceType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A navigation (a tab's or a frame's).
    Document,
    /// A stylesheet.
    Stylesheet,
    /// An image.
    Image,
    /// Audio or video.
    Media,
    /// A web font.
    Font,
    /// A script.
    Script,
    /// `XMLHttpRequest`.
    Xhr,
    /// `fetch()`.
    Fetch,
    /// A web app manifest.
    Manifest,
    /// Anything else.
    Other,
}

impl Kind {
    /// The name the DevTools protocol gives it.
    #[must_use]
    pub fn protocol_name(self) -> &'static str {
        match self {
            Kind::Document => "Document",
            Kind::Stylesheet => "Stylesheet",
            Kind::Image => "Image",
            Kind::Media => "Media",
            Kind::Font => "Font",
            Kind::Script => "Script",
            Kind::Xhr => "XHR",
            Kind::Fetch => "Fetch",
            Kind::Manifest => "Manifest",
            Kind::Other => "Other",
        }
    }

    /// The kind a MIME type suggests, if any.
    #[must_use]
    pub fn from_mime(mime: &str) -> Option<Kind> {
        let m = mime.to_ascii_lowercase();
        Some(match m.as_str() {
            "text/css" => Kind::Stylesheet,
            "text/html" | "application/xhtml+xml" => Kind::Document,
            "application/manifest+json" => Kind::Manifest,
            _ if m.contains("javascript") || m.contains("ecmascript") => Kind::Script,
            _ if m.starts_with("image/") => Kind::Image,
            _ if m.starts_with("font/") || m.starts_with("application/font") || m.contains("woff") || m.ends_with("opentype") => Kind::Font,
            _ if m.starts_with("audio/") || m.starts_with("video/") => Kind::Media,
            _ => return None,
        })
    }

    /// The kind a URL's extension suggests, if any.
    fn from_url(url: &Url) -> Option<Kind> {
        let ext = url.path().rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        Some(match ext.as_str() {
            "css" => Kind::Stylesheet,
            "js" | "mjs" => Kind::Script,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "svg" | "ico" | "bmp" => Kind::Image,
            "woff" | "woff2" | "ttf" | "otf" => Kind::Font,
            "mp4" | "webm" | "mp3" | "ogg" | "m4a" | "wav" => Kind::Media,
            _ => return None,
        })
    }
}

/// Where a response came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The network.
    Network,
    /// The memory cache.
    Memory,
    /// The disk cache.
    Disk,
    /// Not HTTP: a `data:`, `file:` or extension URL.
    Local,
}

/// A moment, as DevTools takes two: a monotonic clock in seconds (Chrome's
/// `MonotonicTime`) and the wall clock in seconds since the epoch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stamp {
    /// Seconds, monotonic (anchored at the wall clock when the process
    /// first asked, so it reads like one).
    pub monotonic: f64,
    /// Seconds since 1970.
    pub wall: f64,
}

/// The monotonic clock's anchor.
fn epoch() -> &'static (Instant, f64) {
    static EPOCH: OnceLock<(Instant, f64)> = OnceLock::new();
    EPOCH.get_or_init(|| (Instant::now(), wall_now()))
}

fn wall_now() -> f64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// Now, as [`Stamp::monotonic`] counts: what DevTools' other timestamps
/// (`Page.loadEventFired`) should use so the panel lines them up.
#[must_use]
pub fn monotonic_now() -> f64 {
    let (at, wall) = *epoch();
    wall + at.elapsed().as_secs_f64()
}

fn stamp_at(t: Instant) -> Stamp {
    let (at, wall) = *epoch();
    let monotonic = wall + t.saturating_duration_since(at).as_secs_f64();
    Stamp { monotonic, wall: wall_now() - t.elapsed().as_secs_f64() }
}

/// A request as it is (about to be) sent.
#[derive(Clone, Debug)]
pub struct RequestInfo {
    /// Its URL.
    pub url: Url,
    /// Upper-cased method.
    pub method: String,
    /// The headers sent, as the page's own request would show them
    /// (without cookies; [`Event::SentHeaders`] has them all).
    pub headers: Vec<(String, String)>,
    /// The body, if any.
    pub post_data: Option<Vec<u8>>,
    /// What it is for.
    pub kind: Kind,
    /// A frame's navigation rather than the tab's.
    pub frame: bool,
}

/// When the parts of a response arrived, as Chrome's `ResourceTiming`
/// counts them: from `request_time`, in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    /// When this hop's request started (monotonic seconds).
    pub request_time: f64,
    /// Until the response's headers had arrived, in ms.
    pub receive_headers_end: f64,
}

/// A response's head.
#[derive(Clone, Debug)]
pub struct ResponseInfo {
    /// The URL that answered.
    pub url: Url,
    /// HTTP status (200 for other schemes).
    pub status: u16,
    /// Reason phrase.
    pub status_text: String,
    /// Headers with lower-cased names, in order.
    pub headers: Vec<(String, String)>,
    /// MIME type without parameters.
    pub mime_type: String,
    /// The `charset` parameter, if any.
    pub charset: Option<String>,
    /// Where it came from.
    pub source: Source,
    /// `h2`, `http/1.1`, or `""` when not over the network.
    pub protocol: &'static str,
    /// The server's address, when known.
    pub remote: Option<std::net::SocketAddr>,
    /// When it arrived.
    pub timing: Timing,
    /// What the request was for, now that the response says.
    pub kind: Kind,
    /// Whether [`Event::ReceivedHeaders`] came for it.
    pub has_extra_info: bool,
}

/// One thing that happened to a request.
#[derive(Clone, Debug)]
pub enum Event {
    /// The request is about to be sent; after a redirect, again with the
    /// response that redirected it.
    WillBeSent {
        /// Same for every event of the request, and across its redirects.
        id: u64,
        /// The request.
        request: RequestInfo,
        /// The redirect that led here.
        redirect: Option<Box<ResponseInfo>>,
        /// When.
        at: Stamp,
    },
    /// The headers one hop sent, cookies included.
    SentHeaders {
        /// The request.
        id: u64,
        /// The headers, lower-cased names.
        headers: Vec<(String, String)>,
    },
    /// The headers one hop received.
    ReceivedHeaders {
        /// The request.
        id: u64,
        /// HTTP status.
        status: u16,
        /// The headers, lower-cased names.
        headers: Vec<(String, String)>,
        /// The server's address, when known.
        remote: Option<std::net::SocketAddr>,
    },
    /// The response's head.
    Response {
        /// The request.
        id: u64,
        /// The response.
        response: Box<ResponseInfo>,
        /// When.
        at: Stamp,
    },
    /// Body bytes (decoded).
    Data {
        /// The request.
        id: u64,
        /// The bytes.
        bytes: Vec<u8>,
        /// When.
        at: Stamp,
    },
    /// The body ended.
    Finished {
        /// The request.
        id: u64,
        /// Bytes over the wire, headers included (0 from a cache).
        encoded_length: u64,
        /// The body's bytes over the wire (compressed, if it was).
        body_length: u64,
        /// When.
        at: Stamp,
    },
    /// The request failed or was cancelled.
    Failed {
        /// The request.
        id: u64,
        /// Chrome's error name (`net::ERR_FAILED`).
        error: String,
        /// Cancelled rather than failed.
        canceled: bool,
        /// What it was for.
        kind: Kind,
        /// When.
        at: Stamp,
    },
}

impl Event {
    /// The request it is about.
    #[must_use]
    pub fn id(&self) -> u64 {
        match self {
            Event::WillBeSent { id, .. }
            | Event::SentHeaders { id, .. }
            | Event::ReceivedHeaders { id, .. }
            | Event::Response { id, .. }
            | Event::Data { id, .. }
            | Event::Finished { id, .. }
            | Event::Failed { id, .. } => *id,
        }
    }
}

type Sink = Arc<dyn Fn(&Event) + Send + Sync>;

/// Observers, by id: their context and sink.
fn observers() -> &'static RwLock<Vec<(u64, u64, Sink)>> {
    static OBSERVERS: OnceLock<RwLock<Vec<(u64, u64, Sink)>>> = OnceLock::new();
    OBSERVERS.get_or_init(RwLock::default)
}

/// How many observers there are: zero makes every hook a no-op.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// URLs listed per context since its last document.
fn listed() -> &'static Mutex<HashMap<u64, HashSet<String>>> {
    static LISTED: OnceLock<Mutex<HashMap<u64, HashSet<String>>>> = OnceLock::new();
    LISTED.get_or_init(Mutex::default)
}

/// While alive, `sink` gets the events of requests made in `context`.
pub struct Observer(u64);

impl Drop for Observer {
    fn drop(&mut self) {
        let mut all = observers().write().unwrap_or_else(PoisonError::into_inner);
        all.retain(|(id, _, _)| *id != self.0);
        ACTIVE.store(all.len(), Ordering::Release);
        if all.is_empty() {
            listed().lock().unwrap_or_else(PoisonError::into_inner).clear();
        }
    }
}

/// Reports the requests made in `context` to `sink`, on the threads that
/// make them, until the returned [`Observer`] is dropped.
#[must_use]
pub fn observe(context: u64, sink: impl Fn(&Event) + Send + Sync + 'static) -> Observer {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let mut all = observers().write().unwrap_or_else(PoisonError::into_inner);
    all.push((id, context, Arc::new(sink)));
    ACTIVE.store(all.len(), Ordering::Release);
    Observer(id)
}

fn emit(context: u64, event: &Event) {
    let sinks: Vec<Sink> = observers()
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|(_, c, _)| *c == context)
        .map(|(_, _, s)| Arc::clone(s))
        .collect();
    for s in sinks {
        s(event);
    }
}

fn observed(context: u64) -> bool {
    ACTIVE.load(Ordering::Acquire) > 0 && observers().read().unwrap_or_else(PoisonError::into_inner).iter().any(|(_, c, _)| *c == context)
}

thread_local! {
    static CONTEXT: Cell<Option<u64>> = const { Cell::new(None) };
    static KIND: Cell<Option<Kind>> = const { Cell::new(None) };
    static URGENCY: Cell<Option<&'static str>> = const { Cell::new(None) };
    /// The request this thread is sending, for the hops it makes.
    static CURRENT: RefCell<Option<Tracker>> = const { RefCell::new(None) };
}

/// The calling thread's context.
#[must_use]
pub fn context() -> Option<u64> {
    CONTEXT.with(Cell::get)
}

/// Sets the calling thread's context: requests it makes are reported to
/// the context's observers.
pub fn set_context(context: Option<u64>) {
    CONTEXT.with(|c| c.set(context));
}

/// Runs `f` with requests made meanwhile on this thread said to be for
/// `kind`.
pub fn with_kind<T>(kind: Kind, f: impl FnOnce() -> T) -> T {
    let before = KIND.with(|k| k.replace(Some(kind)));
    let r = f();
    KIND.with(|k| k.set(before));
    r
}

/// Runs `f` with `value` as the `priority` header (RFC 9218) of the
/// requests it starts; empty for none, which means the default urgency.
/// Without this the header follows from the request's kind.
pub fn with_urgency<T>(value: &'static str, f: impl FnOnce() -> T) -> T {
    let before = URGENCY.with(|u| u.replace(Some(value)));
    let r = f();
    URGENCY.with(|u| u.set(before));
    r
}

/// The `priority` header Chrome gives the request this thread is about to
/// send, whose other headers are `headers`; `None` where it sends none.
pub(crate) fn urgency(url: &Url, headers: &[(String, String)]) -> Option<&'static str> {
    let dest = headers.iter().find(|(k, _)| k == "sec-fetch-dest").map_or("", |(_, v)| v.as_str());
    let value = match (dest, URGENCY.with(Cell::get)) {
        ("document" | "iframe", _) => "u=0, i",
        (_, Some(value)) => value,
        ("worker" | "sharedworker", _) => "u=4, i",
        ("video" | "audio", _) => "i",
        _ => match KIND.with(Cell::get).or_else(|| Kind::from_url(url)) {
            Some(Kind::Document) => "u=0, i",
            Some(Kind::Stylesheet | Kind::Font) => "u=0",
            Some(Kind::Xhr | Kind::Fetch) => "u=1, i",
            Some(Kind::Image | Kind::Media) => "i",
            Some(Kind::Script | Kind::Manifest | Kind::Other) | None => "",
        },
    };
    (!value.is_empty()).then_some(value)
}

/// `f`, to run on another thread with this thread's context, kind and
/// urgency.
pub fn carry<T, F: FnOnce() -> T + Send>(f: F) -> impl FnOnce() -> T + Send {
    let (cx, kind, urgency) = (context(), KIND.with(Cell::get), URGENCY.with(Cell::get));
    move || {
        set_context(cx);
        KIND.with(|k| k.set(kind));
        URGENCY.with(|u| u.set(urgency));
        f()
    }
}

/// One observed request.
#[derive(Clone)]
pub(crate) struct Tracker(Arc<Mutex<Tracked>>);

struct Tracked {
    id: u64,
    context: u64,
    request: RequestInfo,
    started: Instant,
    /// `WillBeSent` has gone out.
    announced: bool,
    /// When the hop under way started.
    hop_started: Instant,
    /// The last hop's response head: status, headers, protocol, remote,
    /// when its headers arrived.
    hop: Option<Hop>,
    /// The response has been reported.
    responded: bool,
    /// The end (or failure) has been reported.
    done: bool,
    /// Body bytes reported.
    received: u64,
}

#[derive(Clone)]
struct Hop {
    url: Url,
    status: u16,
    headers: Vec<(String, String)>,
    protocol: &'static str,
    remote: Option<std::net::SocketAddr>,
    started: Instant,
    arrived: Instant,
}

/// Starts reporting a request made on this thread, if its context is
/// observed. `nav` is `Some(frame)` for a navigation.
/// `fallback` is the kind when the thread names none.
pub(crate) fn start(
    url: &Url,
    method: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    nav: Option<bool>,
    fallback: Option<Kind>,
) -> Option<Tracker> {
    if ACTIVE.load(Ordering::Acquire) == 0 || url.scheme() == "about" {
        return None;
    }
    let context = context()?;
    if !observed(context) {
        return None;
    }
    let kind = match nav {
        Some(_) => Kind::Document,
        None => KIND.with(Cell::get).or(fallback).or_else(|| Kind::from_url(url)).unwrap_or(Kind::Other),
    };
    let now = Instant::now();
    let headers = headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("cookie")).cloned().collect();
    Some(Tracker(Arc::new(Mutex::new(Tracked {
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        context,
        request: RequestInfo {
            url: url.clone(),
            method: method.to_owned(),
            headers,
            post_data: body.map(<[u8]>::to_vec),
            kind,
            frame: nav == Some(true),
        },
        started: now,
        announced: false,
        hop_started: now,
        hop: None,
        responded: false,
        done: false,
        received: 0,
    }))))
}

/// Runs `f` with `tracker` as the request this thread is sending, so the
/// hops it makes are reported.
pub(crate) fn sending<T>(tracker: Option<&Tracker>, f: impl FnOnce() -> T) -> T {
    let Some(t) = tracker else { return f() };
    let before = CURRENT.with(|c| c.replace(Some(t.clone())));
    let r = f();
    CURRENT.with(|c| *c.borrow_mut() = before);
    r
}

fn current() -> Option<Tracker> {
    if ACTIVE.load(Ordering::Acquire) == 0 {
        return None;
    }
    CURRENT.with(|c| c.borrow().clone())
}

/// A hop is about to send `headers` (all of them) to `url`.
pub(crate) fn hop_sent(method: &str, url: &Url, headers: &[(String, String)]) {
    let Some(t) = current() else { return };
    t.hop_sent(method, url, headers);
}

/// A hop's response headers arrived.
pub(crate) fn hop_received(
    url: &Url,
    status: u16,
    headers: &[(String, String)],
    protocol: &'static str,
    remote: Option<std::net::SocketAddr>,
) {
    let Some(t) = current() else { return };
    let (context, id) = {
        let mut s = t.lock();
        let now = Instant::now();
        s.hop = Some(Hop { url: url.clone(), status, headers: headers.to_vec(), protocol, remote, started: s.hop_started, arrived: now });
        (s.context, s.id)
    };
    emit(context, &Event::ReceivedHeaders { id, status, headers: headers.to_vec(), remote });
}

fn reason(status: u16) -> String {
    reqwest::StatusCode::from_u16(status).ok().and_then(|c| c.canonical_reason()).unwrap_or("").to_owned()
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// The bytes of an HTTP/1.1 response head with `headers`.
#[must_use]
pub fn head_length(headers: &[(String, String)]) -> u64 {
    let lines: usize = headers.iter().map(|(k, v)| k.len() + v.len() + 4).sum();
    (lines + "HTTP/1.1 200 OK\r\n\r\n".len()) as u64
}

fn monotonic_at(t: Instant) -> f64 {
    stamp_at(t).monotonic
}

impl Tracker {
    fn lock(&self) -> std::sync::MutexGuard<'_, Tracked> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn announce(s: &mut Tracked) -> Option<Event> {
        if s.announced {
            return None;
        }
        s.announced = true;
        if s.request.kind == Kind::Document && !s.request.frame {
            listed().lock().unwrap_or_else(PoisonError::into_inner).insert(s.context, HashSet::new());
        }
        listed().lock().unwrap_or_else(PoisonError::into_inner).entry(s.context).or_default().insert(s.request.url.to_string());
        Some(Event::WillBeSent { id: s.id, request: s.request.clone(), redirect: None, at: stamp_at(s.started) })
    }

    fn hop_sent(&self, method: &str, url: &Url, headers: &[(String, String)]) {
        let (context, events) = {
            let mut s = self.lock();
            let mut events = Vec::new();
            let redirected = s.hop.as_ref().is_some_and(|h| matches!(h.status, 301 | 302 | 303 | 307 | 308));
            if let Some(hop) = s.hop.take().filter(|_| redirected) {
                // A redirect: the request goes on to `url`.
                let redirect = Self::response_of(&s, &hop, Source::Network, true);
                s.request.url = url.clone();
                s.request.method = method.to_owned();
                if method == "GET" {
                    s.request.post_data = None;
                }
                s.request.headers = headers.iter().filter(|(k, _)| k != "cookie").cloned().collect();
                events.push(Event::WillBeSent {
                    id: s.id,
                    request: s.request.clone(),
                    redirect: Some(Box::new(redirect)),
                    at: stamp_at(Instant::now()),
                });
            } else {
                if !s.announced {
                    s.request.headers = headers.iter().filter(|(k, _)| k != "cookie").cloned().collect();
                }
                events.extend(Self::announce(&mut s));
            }
            s.hop_started = Instant::now();
            events.push(Event::SentHeaders { id: s.id, headers: headers.to_vec() });
            (s.context, events)
        };
        for e in &events {
            emit(context, e);
        }
    }

    fn response_of(s: &Tracked, hop: &Hop, source: Source, extra: bool) -> ResponseInfo {
        let content_type = header(&hop.headers, "content-type");
        let mime_type = content_type.map_or_else(String::new, |v| v.split(';').next().unwrap_or("").trim().to_ascii_lowercase());
        let charset = content_type.and_then(crate::encoding::charset_param);
        let kind = match s.request.kind {
            k @ (Kind::Document | Kind::Xhr | Kind::Fetch) => k,
            k => Kind::from_mime(&mime_type).filter(|m| *m != Kind::Document).unwrap_or(k),
        };
        ResponseInfo {
            url: hop.url.clone(),
            status: hop.status,
            status_text: reason(hop.status),
            headers: hop.headers.clone(),
            mime_type,
            charset,
            source,
            protocol: hop.protocol,
            remote: hop.remote,
            timing: Timing {
                request_time: monotonic_at(hop.started),
                receive_headers_end: hop.arrived.saturating_duration_since(hop.started).as_secs_f64() * 1000.0,
            },
            kind,
            has_extra_info: extra,
        }
    }

    /// Whether this request's URL was listed for its context since the
    /// last document (a preload's response used).
    pub(crate) fn already_listed(&self) -> bool {
        let s = self.lock();
        listed().lock().unwrap_or_else(PoisonError::into_inner).get(&s.context).is_some_and(|l| l.contains(s.request.url.as_str()))
    }

    /// The response's head arrived (a script request's, before its body).
    pub(crate) fn respond(&self, url: &Url, status: u16, headers: &[(String, String)], source: Source) {
        let (context, events) = {
            let mut s = self.lock();
            let mut events: Vec<Event> = Self::announce(&mut s).into_iter().collect();
            if s.responded {
                return;
            }
            s.responded = true;
            let now = Instant::now();
            let extra = s.hop.is_some();
            let hop = s.hop.clone().unwrap_or_else(|| Hop {
                url: url.clone(),
                status,
                headers: headers.to_vec(),
                protocol: "",
                remote: None,
                started: s.hop_started,
                arrived: now,
            });
            let mut response = Self::response_of(&s, &hop, source, extra);
            response.url = url.clone();
            s.request.kind = response.kind;
            events.push(Event::Response { id: s.id, response: Box::new(response), at: stamp_at(now) });
            (s.context, events)
        };
        for e in &events {
            emit(context, e);
        }
    }

    /// Body bytes arrived.
    pub(crate) fn data(&self, bytes: &[u8]) {
        let (context, id) = {
            let mut s = self.lock();
            s.received += bytes.len() as u64;
            (s.context, s.id)
        };
        emit(context, &Event::Data { id, bytes: bytes.to_vec(), at: stamp_at(Instant::now()) });
    }

    /// The body ended.
    pub(crate) fn finish(&self) {
        let (context, event) = {
            let mut s = self.lock();
            if s.done {
                return;
            }
            s.done = true;
            // Over the wire: the body as sent (`content-length`, which a
            // compressed body's decoded size is not) and the headers.
            let (head, body) = s.hop.as_ref().map_or((0, 0), |h| {
                let body = header(&h.headers, "content-length").and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(s.received);
                (head_length(&h.headers), body)
            });
            (s.context, Event::Finished { id: s.id, encoded_length: head + body, body_length: body, at: stamp_at(Instant::now()) })
        };
        emit(context, &event);
    }

    /// The request failed.
    pub(crate) fn fail(&self, error: &NetError, canceled: bool) {
        let (context, events) = {
            let mut s = self.lock();
            if s.done {
                return;
            }
            s.done = true;
            let mut events: Vec<Event> = Self::announce(&mut s).into_iter().collect();
            let error = if canceled { "net::ERR_ABORTED".to_owned() } else { error_name(error).to_owned() };
            events.push(Event::Failed { id: s.id, error, canceled, kind: s.request.kind, at: stamp_at(Instant::now()) });
            (s.context, events)
        };
        for e in &events {
            emit(context, e);
        }
    }

    /// A whole response at once (a buffered load): its head, its body and
    /// its end.
    pub(crate) fn complete(&self, res: &crate::Resource, source: Source) {
        let headers = {
            let s = self.lock();
            match &s.hop {
                Some(h) => h.headers.clone(),
                None => {
                    let ct = match &res.charset {
                        Some(c) => format!("{}; charset={c}", res.mime_type),
                        None => res.mime_type.clone(),
                    };
                    vec![("content-type".to_owned(), ct)]
                }
            }
        };
        self.respond(&res.url, res.status, &headers, source);
        if !res.body.is_empty() {
            self.data(&res.body);
        }
        self.finish();
    }

    /// Reports a buffered load's outcome.
    pub(crate) fn outcome(&self, r: &Result<crate::Resource, NetError>, source: Source) {
        match r {
            Ok(res) => self.complete(res, source),
            Err(NetError::Download(_)) => self.fail(&NetError::Http(String::new()), true),
            Err(e) => self.fail(e, false),
        }
    }
}

/// A script request's tracker: cancelled when dropped before its end.
pub(crate) struct Live(pub(crate) Tracker);

impl Drop for Live {
    fn drop(&mut self) {
        self.0.fail(&NetError::Http(String::new()), true);
    }
}

/// Chrome's name for a failure (`net::ERR_…`).
#[must_use]
pub fn error_name(e: &NetError) -> &'static str {
    match e {
        NetError::InvalidUrl(_) => "net::ERR_INVALID_URL",
        NetError::UnsupportedScheme(_) => "net::ERR_UNKNOWN_URL_SCHEME",
        NetError::Io(e) if e.kind() == std::io::ErrorKind::NotFound => "net::ERR_FILE_NOT_FOUND",
        NetError::Io(_) => "net::ERR_ACCESS_DENIED",
        NetError::BadDataUrl => "net::ERR_INVALID_URL",
        NetError::Download(_) => "net::ERR_ABORTED",
        NetError::Failed => "net::ERR_FAILED",
        NetError::Http(m) => {
            let m = m.to_ascii_lowercase();
            if m.contains("refused") {
                "net::ERR_CONNECTION_REFUSED"
            } else if m.contains("dns") || m.contains("lookup") || m.contains("not known") || m.contains("resolve") {
                "net::ERR_NAME_NOT_RESOLVED"
            } else if m.contains("timed out") || m.contains("timeout") {
                "net::ERR_TIMED_OUT"
            } else if m.contains("reset") {
                "net::ERR_CONNECTION_RESET"
            } else if m.contains("closed") || m.contains("eof") {
                "net::ERR_CONNECTION_CLOSED"
            } else if m.contains("certificate") || m.contains("tls") {
                "net::ERR_CERT_INVALID"
            } else {
                "net::ERR_FAILED"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unobserved_requests_cost_nothing_and_are_not_reported() {
        set_context(Some(9_000_001));
        let url = Url::parse("http://127.0.0.1:1/x.css").unwrap();
        assert!(start(&url, "GET", &[], None, None, None).is_none(), "no observer");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = Arc::clone(&seen);
        let obs = observe(9_000_002, move |e| s.lock().unwrap().push(e.id()));
        assert!(start(&url, "GET", &[], None, None, None).is_none(), "another context");
        drop(obs);
        let s = Arc::clone(&seen);
        let obs = observe(9_000_001, move |e| s.lock().unwrap().push(e.id()));
        let t = start(&url, "GET", &[], None, None, None).expect("observed");
        assert_eq!(t.lock().request.kind, Kind::Stylesheet, "from the extension");
        t.complete(
            &crate::Resource { url: url.clone(), mime_type: "text/css".into(), body: b"p{}".to_vec(), status: 200, charset: None },
            Source::Memory,
        );
        assert_eq!(seen.lock().unwrap().len(), 4, "sent, response, data, finished");
        drop(obs);
        set_context(None);
    }

    #[test]
    fn kinds_follow_mime_types() {
        assert_eq!(Kind::from_mime("application/javascript"), Some(Kind::Script));
        assert_eq!(Kind::from_mime("font/woff2"), Some(Kind::Font));
        assert_eq!(Kind::from_mime("image/svg+xml"), Some(Kind::Image));
        assert_eq!(Kind::from_mime("application/json"), None);
    }
}
