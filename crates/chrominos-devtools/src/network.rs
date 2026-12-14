//! The Network domain (ADR-0072): the requests a tab makes while a client
//! has `Network.enable`d, as Chrome's `InspectorNetworkAgent` reports them
//! (`requestWillBeSent`, the `ExtraInfo` events with the headers each hop
//! really sent and received, `responseReceived`, `dataReceived`,
//! `loadingFinished`, `loadingFailed`), and their bodies kept for
//! `Network.getResponseBody` within Chrome's default buffer limits.
//!
//! Requests come from `chrominos-net`'s observers
//! ([`chrominos_net::observe`]), for the tab's network context; nothing is
//! observed, kept or copied while no client has the domain enabled.

use chrominos_net::observe::{self, Event, Kind, RequestInfo, ResponseInfo, Source};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};

/// Chrome's defaults (`InspectorNetworkAgent`): 100 MB of bodies kept in
/// all, 10 MB for one.
const MAX_TOTAL: usize = 100 * 1000 * 1000;
const MAX_RESOURCE: usize = 10 * 1000 * 1000;

/// The frame every request is said to come from (frames are not told
/// apart yet).
pub(crate) const FRAME_ID: &str = "main";

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One response body, as it arrives.
struct Body {
    mime: String,
    charset: Option<String>,
    data: Vec<u8>,
    /// Larger than the per-resource limit: not kept.
    dropped: bool,
    finished: bool,
}

/// Bodies kept for `getResponseBody`, oldest dropped first.
#[derive(Default)]
struct Bodies {
    by_id: HashMap<String, Body>,
    order: VecDeque<String>,
    total: usize,
    max_total: usize,
    max_resource: usize,
}

impl Bodies {
    fn add(&mut self, id: &str, bytes: &[u8]) {
        let max_resource = self.max_resource;
        let Some(b) = self.by_id.get_mut(id) else { return };
        if b.dropped {
            return;
        }
        if b.data.len() + bytes.len() > max_resource {
            self.total -= b.data.len();
            b.data = Vec::new();
            b.dropped = true;
            return;
        }
        b.data.extend_from_slice(bytes);
        self.total += bytes.len();
        while self.total > self.max_total {
            let Some(old) = self.order.pop_front() else { break };
            if let Some(b) = self.by_id.remove(&old) {
                self.total -= b.data.len();
            }
        }
    }

    fn remove(&mut self, id: &str) {
        if let Some(b) = self.by_id.remove(id) {
            self.total -= b.data.len();
            self.order.retain(|o| o != id);
        }
    }
}

/// What the observer and the session share.
struct Shared {
    tx: Sender<String>,
    bodies: Mutex<Bodies>,
    /// Request bodies, for `getRequestPostData`.
    posts: Mutex<HashMap<String, Vec<u8>>>,
    /// The tab's current document: its loader id (its request's id) and
    /// URL.
    loader: Arc<Mutex<(String, String)>>,
    /// What each request in flight is for, by id.
    kinds: Mutex<HashMap<u64, Kind>>,
    /// The client has `Page.enable`d.
    page_events: AtomicBool,
    /// The loader `Page.frameNavigated` was last sent for.
    told: Mutex<String>,
}

/// One session's Network domain.
pub(crate) struct Network {
    shared: Arc<Shared>,
    observer: Mutex<Option<observe::Observer>>,
}

impl Network {
    /// `loader` is shared with the session, which names the document's
    /// loader in `Page` events.
    pub(crate) fn new(tx: Sender<String>, loader: Arc<Mutex<(String, String)>>) -> Self {
        let shared = Shared {
            tx,
            bodies: Mutex::new(Bodies { max_total: MAX_TOTAL, max_resource: MAX_RESOURCE, ..Bodies::default() }),
            posts: Mutex::default(),
            loader,
            kinds: Mutex::default(),
            page_events: AtomicBool::new(false),
            told: Mutex::default(),
        };
        Self { shared: Arc::new(shared), observer: Mutex::new(None) }
    }

    /// `Network.enable` for the tab whose requests are made in `context`.
    pub(crate) fn enable(&self, context: Option<u64>, params: &Value) {
        {
            let mut b = lock(&self.shared.bodies);
            let size = |k: &str, d: usize| params[k].as_u64().and_then(|v| usize::try_from(v).ok()).filter(|v| *v > 0).unwrap_or(d);
            b.max_total = size("maxTotalBufferSize", MAX_TOTAL);
            b.max_resource = size("maxResourceBufferSize", MAX_RESOURCE).min(b.max_total);
        }
        let Some(context) = context else { return };
        let shared = Arc::clone(&self.shared);
        *lock(&self.observer) = Some(observe::observe(context, move |e| shared.report(e)));
    }

    /// The client gets Page events: the tab's navigations are told as
    /// their documents' responses arrive.
    pub(crate) fn set_page_events(&self, on: bool) {
        self.shared.page_events.store(on, Ordering::Relaxed);
    }

    /// Whether `Page.frameNavigated` has been sent for `loader`.
    pub(crate) fn frame_told(&self, loader: &str) -> bool {
        *lock(&self.shared.told) == loader
    }

    /// `Network.disable`: no more events; the bodies kept stay readable.
    pub(crate) fn disable(&self) {
        *lock(&self.observer) = None;
    }

    /// `Network.getResponseBody`.
    pub(crate) fn response_body(&self, id: &str) -> Result<Value, String> {
        let bodies = lock(&self.shared.bodies);
        let b = bodies.by_id.get(id).ok_or("No resource with given identifier found")?;
        if b.dropped || !b.finished {
            return Err("No data found for resource with given identifier".into());
        }
        Ok(if is_text(&b.mime) {
            json!({"body": chrominos_net::encoding::decode(&b.data, &b.mime, b.charset.as_deref()), "base64Encoded": false})
        } else {
            json!({"body": crate::ws::base64(&b.data), "base64Encoded": true})
        })
    }

    /// `Network.getRequestPostData`.
    pub(crate) fn post_data(&self, id: &str) -> Result<Value, String> {
        let posts = lock(&self.shared.posts);
        let data = posts.get(id).ok_or("No post data available for the request")?;
        Ok(json!({"postData": String::from_utf8_lossy(data)}))
    }
}

/// Bodies DevTools shows as text (`NetworkResourcesData`'s text types).
fn is_text(mime: &str) -> bool {
    let m = mime.to_ascii_lowercase();
    m.starts_with("text/")
        || m.contains("javascript")
        || m.contains("ecmascript")
        || m.contains("json")
        || m.ends_with("xml")
        || m.is_empty()
}

/// Headers as the protocol's `Headers` object: one entry per name,
/// repeated values joined by newlines as Chrome joins them.
fn headers(list: &[(String, String)]) -> Value {
    let mut map = Map::new();
    for (k, v) in list {
        match map.get_mut(k) {
            Some(Value::String(s)) => {
                s.push('\n');
                s.push_str(v);
            }
            _ => {
                map.insert(k.clone(), Value::String(v.clone()));
            }
        }
    }
    Value::Object(map)
}

fn event(method: &str, params: Value) -> String {
    json!({"method": method, "params": params}).to_string()
}

/// Chrome's initial priority for a kind of resource
/// (`ResourceFetcher::ComputeLoadPriority`, its usual outcome).
fn priority(kind: Kind) -> &'static str {
    match kind {
        Kind::Document | Kind::Stylesheet | Kind::Font => "VeryHigh",
        Kind::Script | Kind::Xhr | Kind::Fetch => "High",
        Kind::Image | Kind::Media | Kind::Other | Kind::Manifest => "Low",
    }
}

fn request_json(r: &RequestInfo) -> Value {
    let mut url = r.url.clone();
    let fragment = url.fragment().map(|f| format!("#{f}"));
    url.set_fragment(None);
    let mut v = json!({
        "url": url.as_str(),
        "method": r.method,
        "headers": headers(&r.headers),
        "mixedContentType": "none",
        "initialPriority": priority(r.kind),
        "referrerPolicy": "strict-origin-when-cross-origin",
        "isSameSite": true,
    });
    if let Some(f) = fragment {
        v["urlFragment"] = json!(f);
    }
    if let Some(body) = &r.post_data {
        v["hasPostData"] = json!(true);
        v["postData"] = json!(String::from_utf8_lossy(body));
        v["postDataEntries"] = json!([{"bytes": crate::ws::base64(body)}]);
    }
    v
}

/// Chrome's IP address space for a server (Private Network Access).
fn address_space(remote: Option<std::net::SocketAddr>) -> &'static str {
    match remote.map(|a| a.ip()) {
        Some(ip) if ip.is_loopback() => "Loopback",
        Some(std::net::IpAddr::V4(v4)) if v4.is_private() || v4.is_link_local() => "Private",
        Some(std::net::IpAddr::V6(v6)) if v6.is_unique_local() || v6.is_unicast_link_local() => "Private",
        Some(_) => "Public",
        None => "Unknown",
    }
}

/// A potentially trustworthy URL (Secure Contexts §3.1): HTTPS, or a
/// loopback host.
fn trustworthy(url: &url::Url) -> bool {
    matches!(url.scheme(), "https" | "wss")
        || match url.host() {
            Some(url::Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost"),
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        }
}

fn response_json(r: &ResponseInfo) -> Value {
    let (ip, port) = r.remote.map_or((String::new(), 0), |a| (a.ip().to_string(), a.port()));
    let secure = trustworthy(&r.url);
    let encoded = if matches!(r.source, Source::Network) { observe::head_length(&r.headers) } else { 0 };
    let local = r.source == Source::Local;
    let response_time = observe_wall_ms();
    let mut v = json!({
        "url": r.url.as_str(),
        "status": r.status,
        "statusText": r.status_text,
        "headers": headers(&r.headers),
        "mimeType": r.mime_type,
        "charset": r.charset.clone().unwrap_or_default(),
        "connectionReused": false,
        "connectionId": 0,
        "remoteIPAddress": ip,
        "remotePort": port,
        "fromDiskCache": r.source == Source::Disk,
        "fromServiceWorker": false,
        "fromPrefetchCache": false,
        "encodedDataLength": encoded,
        "responseTime": response_time,
        "protocol": if local { r.url.scheme().to_owned() } else if r.protocol.is_empty() { "http/1.1".to_owned() } else { r.protocol.to_owned() },
        "alternateProtocolUsage": "unspecifiedReason",
        "securityState": if secure { "secure" } else if local { "neutral" } else { "insecure" },
    });
    if !local && r.source != Source::Memory {
        let t = r.timing;
        let end = t.receive_headers_end;
        v["timing"] = json!({
            "requestTime": t.request_time,
            "proxyStart": -1, "proxyEnd": -1, "dnsStart": -1, "dnsEnd": -1,
            "connectStart": -1, "connectEnd": -1, "sslStart": -1, "sslEnd": -1,
            "workerStart": -1, "workerReady": -1, "workerFetchStart": -1, "workerRespondWithSettled": -1,
            "sendStart": 0.0, "sendEnd": 0.0, "pushStart": 0, "pushEnd": 0,
            "receiveHeadersStart": end, "receiveHeadersEnd": end,
        });
    }
    v
}

fn observe_wall_ms() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

impl Shared {
    fn send(&self, m: String) {
        let _ = self.tx.send(m);
    }

    fn kind(&self, id: u64) -> Kind {
        lock(&self.kinds).get(&id).copied().unwrap_or(Kind::Other)
    }

    /// One observed event, as the protocol's.
    fn report(&self, e: &Event) {
        let rid = e.id().to_string();
        let (loader, doc_url) = lock(&self.loader).clone();
        match e {
            Event::WillBeSent { id, request, redirect, at } => {
                let main_document = request.kind == Kind::Document && !request.frame;
                let (loader, doc_url) = if main_document && redirect.is_none() {
                    let l = (rid.clone(), request.url.to_string());
                    *lock(&self.loader) = l.clone();
                    l
                } else if main_document {
                    let mut l = lock(&self.loader);
                    l.1 = request.url.to_string();
                    l.clone()
                } else {
                    (loader, doc_url)
                };
                lock(&self.kinds).insert(*id, request.kind);
                if let Some(body) = &request.post_data {
                    lock(&self.posts).insert(rid.clone(), body.clone());
                }
                let initiator = match request.kind {
                    Kind::Document if !request.frame => json!({"type": "other"}),
                    Kind::Xhr | Kind::Fetch => json!({"type": "script", "url": doc_url}),
                    _ => json!({"type": "parser", "url": doc_url}),
                };
                let mut params = json!({
                    "requestId": rid,
                    "loaderId": loader,
                    "documentURL": if main_document { request.url.to_string() } else { doc_url },
                    "request": request_json(request),
                    "timestamp": at.monotonic,
                    "wallTime": at.wall,
                    "initiator": initiator,
                    "redirectHasExtraInfo": redirect.as_ref().is_some_and(|r| r.has_extra_info),
                    "type": request.kind.protocol_name(),
                    "frameId": FRAME_ID,
                    "hasUserGesture": false,
                });
                // Parser-inserted stylesheets and scripts hold up the first
                // paint, as in Chrome (which also tells apart those in the
                // body; here all are taken to be in the head).
                if matches!(request.kind, Kind::Stylesheet | Kind::Script) {
                    params["renderBlockingBehavior"] = json!("Blocking");
                }
                if let Some(r) = redirect {
                    params["redirectResponse"] = response_json(r);
                    // The redirect's body is never read: drop what was kept.
                    lock(&self.bodies).remove(&rid);
                }
                self.send(event("Network.requestWillBeSent", params));
            }
            Event::SentHeaders { headers: h, .. } => self.send(event(
                "Network.requestWillBeSentExtraInfo",
                json!({
                    "requestId": rid,
                    "associatedCookies": [],
                    "headers": headers(h),
                    "connectTiming": {"requestTime": observe::monotonic_now()},
                    "siteHasCookieInOtherPartition": false,
                }),
            )),
            Event::ReceivedHeaders { status, headers: h, remote, .. } => {
                let text = format!(
                    "HTTP/1.1 {status} {}\r\n{}\r\n",
                    chrominos_net_reason(*status),
                    h.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect::<String>()
                );
                self.send(event(
                    "Network.responseReceivedExtraInfo",
                    json!({
                        "requestId": rid,
                        "blockedCookies": [],
                        "headers": headers(h),
                        "resourceIPAddressSpace": address_space(*remote),
                        "statusCode": status,
                        "headersText": text,
                        "exemptedCookies": [],
                    }),
                ));
            }
            Event::Response { id, response, at } => {
                lock(&self.kinds).insert(*id, response.kind);
                {
                    let mut b = lock(&self.bodies);
                    b.remove(&rid);
                    b.by_id.insert(
                        rid.clone(),
                        Body {
                            mime: response.mime_type.clone(),
                            charset: response.charset.clone(),
                            data: Vec::new(),
                            dropped: false,
                            finished: false,
                        },
                    );
                    b.order.push_back(rid.clone());
                }
                if response.source == Source::Memory {
                    self.send(event("Network.requestServedFromCache", json!({"requestId": rid})));
                }
                self.send(event(
                    "Network.responseReceived",
                    json!({
                        "requestId": rid,
                        "loaderId": loader,
                        "timestamp": at.monotonic,
                        "type": response.kind.protocol_name(),
                        "response": response_json(response),
                        "hasExtraInfo": response.has_extra_info,
                        "frameId": FRAME_ID,
                    }),
                ));
                // The tab's document arrived: Chrome commits the navigation
                // here, before its subresources load, and the panel keeps
                // the requests of the loader the frame names.
                if rid == loader && self.page_events.load(Ordering::Relaxed) {
                    *lock(&self.told) = loader.clone();
                    let frame = crate::session::frame(response.url.as_str(), &loader);
                    self.send(event("Page.frameNavigated", json!({"frame": frame, "type": "Navigation"})));
                }
            }
            Event::Data { bytes, at, .. } => {
                lock(&self.bodies).add(&rid, bytes);
                self.send(event(
                    "Network.dataReceived",
                    json!({"requestId": rid, "timestamp": at.monotonic, "dataLength": bytes.len(), "encodedDataLength": 0}),
                ));
            }
            Event::Finished { id, encoded_length, body_length, at } => {
                if let Some(b) = lock(&self.bodies).by_id.get_mut(&rid) {
                    b.finished = true;
                }
                lock(&self.kinds).remove(id);
                self.send(event("Network.loadingFinished", json!({"requestId": rid, "timestamp": at.monotonic, "encodedDataLength": encoded_length, "encodedBodyLength": body_length})));
            }
            Event::Failed { id, error, canceled, kind, at } => {
                let kind = if *kind == Kind::Other { self.kind(*id) } else { *kind };
                lock(&self.kinds).remove(id);
                lock(&self.bodies).remove(&rid);
                self.send(event(
                    "Network.loadingFailed",
                    json!({"requestId": rid, "timestamp": at.monotonic, "type": kind.protocol_name(), "errorText": error, "canceled": canceled}),
                ));
            }
        }
    }
}

fn chrominos_net_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bodies_keep_within_their_limits() {
        let mut b = Bodies { max_total: 10, max_resource: 6, ..Bodies::default() };
        for id in ["1", "2", "3"] {
            b.by_id.insert(id.into(), Body { mime: "text/plain".into(), charset: None, data: Vec::new(), dropped: false, finished: true });
            b.order.push_back(id.into());
        }
        b.add("1", b"abcd");
        b.add("2", b"efgh");
        assert_eq!(b.total, 8);
        b.add("3", b"ijkl");
        assert!(!b.by_id.contains_key("1"), "the oldest goes first");
        b.add("3", b"mnop");
        assert!(b.by_id["3"].dropped, "past the per-resource limit");
        assert_eq!(b.total, 4);
    }

    #[test]
    fn repeated_headers_are_joined() {
        let h = headers(&[("set-cookie".into(), "a=1".into()), ("set-cookie".into(), "b=2".into()), ("x".into(), "y".into())]);
        assert_eq!(h["set-cookie"], "a=1\nb=2");
        assert_eq!(h["x"], "y");
    }
}
