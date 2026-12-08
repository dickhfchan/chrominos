//! # chrominos-net
//!
//! Resource loading — a minimal stand-in for Chromium's network service.
//!
//! Supports `file:`, `data:` (base64 and percent-encoded), `about:blank`,
//! and `http:`/`https:` (blocking, via [`ureq`] with rustls). Also provides
//! omnibox-style input fixing ([`fixup_url`]).

mod cache;
pub mod cookies;
mod disk;
pub mod encoding;
mod limiter;
mod replay;

pub use cookies::{enable_cookie_store, save_if_changed as save_cookies};
pub use disk::enable_disk_cache;
pub use limiter::Priority;

use std::fmt;
use std::time::Duration;
pub use url::Url;

/// A fetched resource.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resource {
    /// URL after redirects.
    pub url: Url,
    /// MIME type without parameters, lower-cased (e.g. `text/html`).
    pub mime_type: String,
    /// Body bytes.
    pub body: Vec<u8>,
    /// HTTP status (200 for other schemes). Error statuses are returned
    /// as resources: a 404 document still renders.
    pub status: u16,
    /// The `charset` parameter of `Content-Type`, lower-cased, if any.
    pub charset: Option<String>,
}

impl Resource {
    /// The body as text, in the encoding [`encoding::sniff`] picks (its
    /// byte-order mark, the `charset` it was served with, a `<meta>` or
    /// `@charset` declaration, else UTF-8).
    #[must_use]
    pub fn text(&self) -> String {
        encoding::decode(&self.body, &self.mime_type, self.charset.as_deref())
    }
}

/// Loading errors.
#[derive(Debug)]
pub enum NetError {
    /// The URL could not be parsed.
    InvalidUrl(String),
    /// The scheme is not supported.
    UnsupportedScheme(String),
    /// Reading a local file failed.
    Io(std::io::Error),
    /// An HTTP error or transport failure.
    Http(String),
    /// A malformed `data:` URL.
    BadDataUrl,
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NetError::InvalidUrl(u) => write!(f, "invalid URL: {u}"),
            NetError::UnsupportedScheme(s) => write!(f, "unsupported scheme: {s}"),
            NetError::Io(e) => write!(f, "file error: {e}"),
            NetError::Http(e) => write!(f, "network error: {e}"),
            NetError::BadDataUrl => f.write_str("malformed data: URL"),
        }
    }
}

impl std::error::Error for NetError {}

/// Guesses a MIME type from a file extension.
pub(crate) fn mime_from_path(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" | "xhtml" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "txt" | "md" | "rs" | "toml" => "text/plain",
        _ => "application/octet-stream",
    }
}

/// What the memory or disk cache holds for `url`, without using it up or
/// touching the network (for saving a page as it was loaded).
#[must_use]
pub fn stored(url: &Url) -> Option<Resource> {
    cache::look(url.as_str()).or_else(|| disk::load(url.as_str()).map(|(r, _)| r))
}

/// Fetches `url`.
///
/// # Errors
/// See [`NetError`].
pub fn fetch(url: &Url) -> Result<Resource, NetError> {
    fetch_with_body(url, None)
}

/// Fetches `url` with an `application/x-www-form-urlencoded` POST body (a
/// form submission), or with GET when `body` is `None`. Only `http:` and
/// `https:` take a body; other schemes ignore it, as Chrome does for
/// `file:`.
///
/// # Errors
/// See [`NetError`].
pub fn fetch_with_body(url: &Url, body: Option<&str>) -> Result<Resource, NetError> {
    fetch_inner(url, body, None)
}

/// Fetches a document for a navigation (HTML §7.4.5): as
/// [`fetch_with_body`], with the request headers Chrome sends for one:
/// `Referer` ([`NavigationContext::referrer`]), Fetch Metadata
/// (`Sec-Fetch-Site/Mode/Dest/User`) and `Upgrade-Insecure-Requests`.
///
/// # Errors
/// See [`NetError`].
pub fn fetch_document(url: &Url, body: Option<&str>, nav: &NavigationContext) -> Result<Resource, NetError> {
    fetch_inner(url, body, Some(nav))
}

/// What started a navigation, for its request headers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NavigationContext {
    /// The document that started it (a link, a form, script); `None` for
    /// the address bar, history and reloads.
    pub initiator: Option<Url>,
    /// Started by script or a timer rather than by the user
    /// (`Sec-Fetch-User` is sent only for user navigations).
    pub scripted: bool,
    /// Loads into an `<iframe>` (`Sec-Fetch-Dest: iframe`).
    pub frame: bool,
}

impl NavigationContext {
    /// A navigation the user started from the document at `initiator`.
    #[must_use]
    pub fn from_page(initiator: Option<&Url>) -> Self {
        Self { initiator: initiator.cloned(), ..Self::default() }
    }

    /// The `Referer` for a request to `target` under the default referrer
    /// policy, `strict-origin-when-cross-origin` (Referrer Policy §3): the
    /// initiator's URL without fragment or credentials for same-origin
    /// requests, its origin for cross-origin ones, nothing from HTTPS to
    /// HTTP.
    #[must_use]
    pub fn referrer(&self, target: &Url) -> Option<String> {
        let from = self.initiator.as_ref().filter(|u| matches!(u.scheme(), "http" | "https"))?;
        if from.scheme() == "https" && target.scheme() == "http" {
            return None;
        }
        if from.origin() == target.origin() {
            let mut u = from.clone();
            u.set_fragment(None);
            let _ = u.set_username("");
            let _ = u.set_password(None);
            Some(u.to_string())
        } else {
            Some(format!("{}/", from.origin().ascii_serialization()))
        }
    }

    /// `Sec-Fetch-Site` (Fetch Metadata §2.1) for a request to `target`.
    #[must_use]
    pub fn site(&self, target: &Url) -> &'static str {
        sec_fetch_site(self.initiator.as_ref(), target)
    }
}

/// `Sec-Fetch-Site` for a request from a document at `from` to `target`:
/// `none` without one. "Same site" compares the last two host labels, a
/// stand-in for the registrable domain (no public suffix list).
fn sec_fetch_site(from: Option<&Url>, target: &Url) -> &'static str {
    let Some(from) = from else { return "none" };
    if from.origin() == target.origin() {
        return "same-origin";
    }
    let site = |u: &Url| {
        let h = u.host_str().unwrap_or("").to_ascii_lowercase();
        let labels: Vec<&str> = h.split('.').collect();
        let tail = if h.parse::<std::net::IpAddr>().is_ok() || labels.len() < 2 { h.clone() } else { labels[labels.len() - 2..].join(".") };
        (u.scheme().to_owned(), tail)
    };
    if site(from) == site(target) { "same-site" } else { "cross-site" }
}

/// User-Agent client hints sent with every request (Chromium sends the
/// low-entropy ones by default): brands consistent with [`USER_AGENT`].
const CLIENT_HINTS: [(&str, &str); 3] = [
    ("sec-ch-ua", "\"Chromium\";v=\"158\", \"Not.A/Brand\";v=\"99\""),
    ("sec-ch-ua-mobile", "?0"),
    ("sec-ch-ua-platform", "\"macOS\""),
];

fn fetch_inner(url: &Url, body: Option<&str>, nav: Option<&NavigationContext>) -> Result<Resource, NetError> {
    match url.scheme() {
        "file" => {
            let path = url.to_file_path().map_err(|()| NetError::InvalidUrl(url.to_string()))?;
            let body = std::fs::read(&path).map_err(NetError::Io)?;
            Ok(Resource { url: url.clone(), mime_type: mime_from_path(url.path()).to_owned(), body, status: 200, charset: None })
        }
        "data" => fetch_data_url(url),
        "about" => Ok(Resource { url: url.clone(), mime_type: "text/html".into(), body: Vec::new(), status: 200, charset: None }),
        "http" | "https" => fetch_http(url, body, nav),
        other => Err(NetError::UnsupportedScheme(other.to_owned())),
    }
}

/// Starts fetching `url` (GET, `http`/`https` only) in the background so a
/// later [`fetch`] of it finds the response ready or already on its way:
/// Blink's preload scanner. The response is kept for one use even when
/// HTTP caching rules would not allow reusing it.
pub fn preload(url: &Url, priority: Priority) {
    preload_then(url, priority, |_| {});
}

/// [`preload`], then `then(&response)` on the same background thread once
/// it has arrived (the preload stays available for its one real use). The
/// preload scanner uses this to scan a stylesheet for `@import`s and fonts.
pub fn preload_then(url: &Url, priority: Priority, then: impl FnOnce(&Resource) + Send + 'static) {
    if !matches!(url.scheme(), "http" | "https") {
        return;
    }
    let url = url.clone();
    std::thread::spawn(move || {
        if let Ok(res) = preload_wait(&url, priority) {
            then(&res);
        }
    });
}

/// [`preload`] on the calling thread, returning the response: for a
/// subresource whose arrival the page observes (a script-inserted
/// stylesheet's `load` event) and whose bytes the engine reads later.
/// URLs other than `http`/`https` are fetched directly.
pub fn preload_wait(url: &Url, priority: Priority) -> Result<Resource, NetError> {
    if !matches!(url.scheme(), "http" | "https") {
        return fetch(url);
    }
    let t = std::time::Instant::now();
    let (r, source) = cache::get(url.as_str(), true, || retry_idempotent(true, || fetch_http_once(url, None, priority, None)));
    match source {
        cache::Source::Network => log_request("GET(preload)", url, t, r.as_ref().map(|r| r.body.len())),
        cache::Source::Disk => log_request("GET(preload,disk)", url, t, r.as_ref().map(|r| r.body.len())),
        cache::Source::Cache | cache::Source::Shared => {}
    }
    r
}

/// The response for `url` if it has already arrived in the HTTP cache
/// (fresh, or preloaded and not yet used), without waiting or fetching:
/// for work that must not block, such as restyling after a script
/// inserted a stylesheet whose `load` has fired.
#[must_use]
pub fn cached(url: &Url) -> Option<Resource> {
    cache::peek(url.as_str())
}

/// The `User-Agent` header: Chrome's macOS string plus a `Chrominos` product
/// token, the convention Chromium-based browsers (Edge, Opera) follow.
/// Servers sniff the `Chrome/` token: with a bare `Chrominos/0.1`, Google
/// serves its legacy no-JS page instead of the one Chrome gets.
pub const USER_AGENT: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36 Chrominos/0.1";

/// Chrome's `Accept` header for navigations and subresources.
const ACCEPT: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8";

fn fetch_http(url: &Url, post: Option<&str>, nav: Option<&NavigationContext>) -> Result<Resource, NetError> {
    // Only GET is retried: a POST may have had effects.
    let t = std::time::Instant::now();
    if post.is_some() {
        let r = retry_idempotent(false, || fetch_http_once(url, post, Priority::High, nav)).map(|(res, _)| res);
        log_request("POST", url, t, r.as_ref().map(|r| r.body.len()));
        return r;
    }
    let (r, source) = cache::get(url.as_str(), false, || retry_idempotent(true, || fetch_http_once(url, None, Priority::High, nav)));
    let method = match source {
        cache::Source::Network => "GET",
        cache::Source::Cache => "GET(cache)",
        cache::Source::Shared => "GET(shared)",
        cache::Source::Disk => "GET(disk)",
    };
    log_request(method, url, t, r.as_ref().map(|r| r.body.len()));
    r
}

/// With `CHROMINOS_NET_LOG=1`, prints each HTTP request to stderr as
/// `[net] start+duration ms method status/bytes url` (start relative to
/// the first request), to see what a page waits on.
fn log_request(method: &str, url: &Url, start: std::time::Instant, result: Result<usize, &NetError>) {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    if !*ENABLED.get_or_init(|| std::env::var_os("CHROMINOS_NET_LOG").is_some_and(|v| v != "0")) {
        return;
    }
    let epoch = *EPOCH.get_or_init(|| start);
    let at = start.saturating_duration_since(epoch).as_millis();
    let took = start.elapsed().as_millis();
    let outcome = match result {
        Ok(n) => format!("{n}B"),
        Err(e) => format!("ERR {e}"),
    };
    let mut u = url.to_string();
    if u.len() > 110 {
        u.truncate(110);
        u.push('…');
    }
    eprintln!("[net] {at:>6}+{took:<6} {method} {outcome} {u}");
}

/// Runs `f` and, for an idempotent request, once more after a transport
/// failure. A pooled keep-alive connection the server has already closed
/// fails as a reset or an early end of file; Chrome retries such requests
/// on a fresh connection (`HttpNetworkTransaction::HandleIOError`), and
/// without this a page randomly loses scripts and images.
fn retry_idempotent<T>(idempotent: bool, mut f: impl FnMut() -> Result<T, NetError>) -> Result<T, NetError> {
    match f() {
        Err(NetError::Http(_)) if idempotent => f(),
        other => other,
    }
}

/// One network fetch: the resource and its HTTP freshness lifetime.
fn fetch_http_once(url: &Url, post: Option<&str>, priority: Priority, nav: Option<&NavigationContext>) -> Result<(Resource, Duration), NetError> {
    let _permit = limiter::acquire(&host_key(url), priority);
    // The headers of each request in the redirect chain: `sec-fetch-site`
    // and `referer` depend on the URL being requested.
    let headers_for = |at: &Url| {
        let mut headers: Vec<(String, String)> = CLIENT_HINTS.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        headers.push(("accept".into(), ACCEPT.to_owned()));
        headers.push(("accept-language".into(), "en-US,en;q=0.9".to_owned()));
        if let Some(nav) = nav {
            headers.push(("upgrade-insecure-requests".into(), "1".to_owned()));
            headers.push(("sec-fetch-site".into(), nav.site(at).to_owned()));
            headers.push(("sec-fetch-mode".into(), "navigate".to_owned()));
            if !nav.scripted {
                headers.push(("sec-fetch-user".into(), "?1".to_owned()));
            }
            headers.push(("sec-fetch-dest".into(), if nav.frame { "iframe" } else { "document" }.to_owned()));
            if let Some(r) = nav.referrer(at) {
                headers.push(("referer".into(), r));
            }
        }
        headers
    };
    let body = post.map(|b| {
        let mut h = vec![("content-type".to_owned(), "application/x-www-form-urlencoded".to_owned())];
        if let Some(nav) = nav
            && let Some(o) = nav.initiator.as_ref().filter(|u| matches!(u.scheme(), "http" | "https"))
        {
            h.push(("origin".to_owned(), o.origin().ascii_serialization()));
        }
        (b.as_bytes().to_vec(), h)
    });
    let method = if post.is_some() { "POST" } else { "GET" };
    if replay::offline() {
        return replay::replay(method, url, post.map(str::as_bytes)).map(|r| (r.into_resource(url), Duration::ZERO));
    }
    let (final_url, mut resp) = send_following(method, url, body, &headers_for, true)?;
    let all_headers: Vec<(String, String)> = resp.headers().iter().filter_map(|(k, v)| Some((k.as_str().to_ascii_lowercase(), v.to_str().ok()?.to_owned()))).collect();
    let content_type = resp.headers().get("content-type").and_then(|v| v.to_str().ok());
    let charset = content_type.and_then(encoding::charset_param);
    let mime_type = content_type.map_or_else(|| mime_from_path(url.path()).to_owned(), |v| v.split(';').next().unwrap_or("").trim().to_ascii_lowercase());
    let fresh = if post.is_some() {
        Duration::ZERO
    } else {
        let headers = resp.headers();
        cache::freshness(resp.status().as_u16(), &|name| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_owned))
    };
    let body = resp.body_mut().with_config().limit(64 * 1024 * 1024).read_to_vec().map_err(|e| NetError::Http(e.to_string()))?;
    let status = resp.status().as_u16();
    let rec = replay::Recorded { url: final_url, status, headers: all_headers, body };
    replay::record(method, url, post.map(str::as_bytes), &rec);
    Ok((Resource { url: rec.url, mime_type, body: rec.body, status, charset }, fresh))
}

/// A request body and the headers that describe it (dropped with it when
/// a redirect turns the request into a GET).
type RequestBody = (Vec<u8>, Vec<(String, String)>);

/// Sends a request and follows its redirects (Fetch §4.4 "HTTP-redirect
/// fetch"), up to 20. Each request in the chain gets the headers
/// `headers_for` gives its URL and, with `credentials`, that URL's cookies;
/// each response's cookies are stored before the next request is made, so
/// a cookie set on a redirect (a login, a consent or an abuse-check
/// answer) goes with the request it redirects to. A 301 or 302 to a POST,
/// or a 303 to anything but GET or HEAD, continues as a GET without the
/// body; 307 and 308 keep method and body. Returns the last URL and its
/// response.
fn send_following(
    method: &str,
    url: &Url,
    mut body: Option<RequestBody>,
    headers_for: &dyn Fn(&Url) -> Vec<(String, String)>,
    credentials: bool,
) -> Result<(Url, ureq::http::Response<ureq::Body>), NetError> {
    let mut method = method.to_owned();
    let mut url = url.clone();
    for _ in 0..=20 {
        let mut builder = ureq::http::Request::builder().method(method.as_str()).uri(url.as_str());
        for (k, v) in headers_for(&url) {
            builder = builder.header(k, v);
        }
        if let Some((_, h)) = &body {
            for (k, v) in h {
                builder = builder.header(k.as_str(), v.as_str());
            }
        }
        if credentials && let Some(c) = cookies::header_for(&url) {
            builder = builder.header("cookie", c);
        }
        let request = match &body {
            Some((b, _)) => agent().run(builder.body(b.clone()).map_err(|e| NetError::Http(e.to_string()))?),
            None => agent().run(builder.body(()).map_err(|e| NetError::Http(e.to_string()))?),
        };
        let resp = request.map_err(|e| NetError::Http(e.to_string()))?;
        if credentials {
            store_cookies(&url, &resp);
        }
        let status = resp.status().as_u16();
        let next = matches!(status, 301 | 302 | 303 | 307 | 308)
            .then(|| resp.headers().get("location").and_then(|v| v.to_str().ok()).and_then(|l| url.join(l).ok()))
            .flatten()
            .filter(|u| matches!(u.scheme(), "http" | "https"));
        let Some(next) = next else { return Ok((url, resp)) };
        if (matches!(status, 301 | 302) && method == "POST") || (status == 303 && method != "GET" && method != "HEAD") {
            method = "GET".to_owned();
            body = None;
        }
        url = next;
    }
    Err(NetError::Http(format!("too many redirects ({url})")))
}

/// Keeps the cookies a response sets, for the URL it answered.
fn store_cookies(url: &Url, resp: &ureq::http::Response<ureq::Body>) {
    for v in resp.headers().get_all("set-cookie") {
        if let Ok(line) = v.to_str() {
            cookies::set_from_header(url, line);
        }
    }
}

/// The connection-limit group of a URL: scheme, host and port.
fn host_key(url: &Url) -> String {
    format!("{}://{}:{}", url.scheme(), url.host_str().unwrap_or(""), url.port_or_known_default().unwrap_or(0))
}

/// How long a connection may stay silent (connecting, before the response
/// headers, or between body reads) before the attempt counts as failed.
const STALL_TIMEOUT: Duration = Duration::from_secs(10);

/// Idle connections kept: per host as many as may run at once, and over
/// all hosts as many as Chrome's socket pools keep (256). ureq's defaults
/// (3 per host, 10 in all, 15 s) dropped them while a page like Taobao's
/// still needed them, and each new TLS connection cost about a second on
/// a slow link against 0.4 s for a request on an open one.
const IDLE_PER_HOST: usize = limiter::PER_HOST;
const IDLE_TOTAL: usize = 256;
/// How long an idle connection is kept (Chrome keeps used sockets for
/// 5 minutes; servers usually close theirs sooner).
const IDLE_AGE: Duration = Duration::from_secs(120);

/// One agent for the process, so connections (and TLS sessions) to a host
/// are reused across a page's subresources, scripts' requests and
/// navigations.
fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        // A healthy response starts within a few seconds even on slow
        // links; one that has not (or whose body stalls) is stuck on a bad
        // connection and is retried on a fresh one (`retry_idempotent`)
        // rather than waited out. Slow but steady transfers are fine.
        ureq::Agent::config_builder()
            .timeout_connect(Some(STALL_TIMEOUT))
            .timeout_recv_response(Some(STALL_TIMEOUT))
            .timeout_per_read(Some(STALL_TIMEOUT))
            .timeout_global(Some(Duration::from_secs(60)))
            .user_agent(USER_AGENT)
            .http_status_as_error(false)
            // Redirects are followed by `send_following`, which keeps
            // each response's cookies.
            .max_redirects(0)
            .max_idle_connections(IDLE_TOTAL)
            .max_idle_connections_per_host(IDLE_PER_HOST)
            .max_idle_age(IDLE_AGE)
            .build()
            .into()
    })
}

/// A script-initiated request (`fetch()`, `XMLHttpRequest`): Fetch
/// Standard §4 "HTTP-network fetch", without cookies or caching.
#[derive(Clone, Debug)]
pub struct Request {
    /// Upper-cased method.
    pub method: String,
    /// Target URL.
    pub url: Url,
    /// Author request headers (forbidden ones are filtered by the caller).
    pub headers: Vec<(String, String)>,
    /// Request body, if any.
    pub body: Option<Vec<u8>>,
    /// Whether cookies are sent and stored (Fetch "credentials mode":
    /// script requests send them only to the page's own origin).
    pub credentials: bool,
}

/// The response to a [`Request`].
#[derive(Clone, Debug)]
pub struct Response {
    /// URL after redirects.
    pub url: Url,
    /// HTTP status (200 for `data:` URLs).
    pub status: u16,
    /// Reason phrase (`OK`).
    pub status_text: String,
    /// Headers with lower-cased names, in response order.
    pub headers: Vec<(String, String)>,
    /// Body bytes.
    pub body: Vec<u8>,
}

impl Response {
    /// The first header named `name` (lower-case).
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// Performs a script-initiated request: any method, author headers and a
/// body over `http:`/`https:`; `data:` URLs answer `200` with their
/// content. Redirects are followed.
///
/// # Errors
/// A network failure, or a scheme other than `http`, `https` or `data`
/// (Fetch §4.3 "scheme fetch").
pub fn request(req: &Request) -> Result<Response, NetError> {
    match req.url.scheme() {
        "data" => {
            let r = fetch_data_url(&req.url)?;
            return Ok(Response {
                url: r.url,
                status: 200,
                status_text: "OK".into(),
                headers: vec![("content-type".into(), r.mime_type)],
                body: r.body,
            });
        }
        "http" | "https" => {}
        other => return Err(NetError::UnsupportedScheme(other.to_owned())),
    }
    let idempotent = matches!(req.method.as_str(), "GET" | "HEAD" | "OPTIONS" | "PUT" | "DELETE");
    let t = std::time::Instant::now();
    let r = retry_idempotent(idempotent, || request_once(req));
    log_request(&format!("{}(xhr)", req.method), &req.url, t, r.as_ref().map(|r| r.body.len()));
    r
}

fn request_once(req: &Request) -> Result<Response, NetError> {
    let _permit = limiter::acquire(&host_key(&req.url), Priority::High);
    let has = |name: &str| req.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name));
    // Author headers that describe the body go with it.
    let body_header = |k: &str| k.eq_ignore_ascii_case("content-type") || k.eq_ignore_ascii_case("content-language") || k.eq_ignore_ascii_case("content-encoding");
    let headers_for = |_: &Url| {
        let mut h: Vec<(String, String)> = Vec::new();
        if !has("accept") {
            h.push(("accept".into(), "*/*".into()));
        }
        if !has("accept-language") {
            h.push(("accept-language".into(), "en-US,en;q=0.9".into()));
        }
        h.extend(CLIENT_HINTS.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
        h.extend(req.headers.iter().filter(|(k, _)| !body_header(k)).cloned());
        h
    };
    let body_headers: Vec<(String, String)> = req.headers.iter().filter(|(k, _)| body_header(k)).cloned().collect();
    let body = req.body.clone().map(|b| (b, body_headers.clone()));
    // Without a body the body headers still apply (a GET with a content-type).
    let headers_for = |at: &Url| {
        let mut h = headers_for(at);
        if req.body.is_none() {
            h.extend(body_headers.iter().cloned());
        }
        h
    };
    let reason = |s: u16| ureq::http::StatusCode::from_u16(s).ok().and_then(|c| c.canonical_reason()).unwrap_or("").to_owned();
    if replay::offline() {
        let r = replay::replay(&req.method, &req.url, req.body.as_deref())?;
        return Ok(Response { status_text: reason(r.status), url: r.url, status: r.status, headers: r.headers, body: r.body });
    }
    let (url, mut resp) = send_following(&req.method, &req.url, body, &headers_for, req.credentials)?;
    let status = resp.status();
    let headers = resp.headers().iter().filter_map(|(k, v)| Some((k.as_str().to_ascii_lowercase(), v.to_str().ok()?.to_owned()))).collect();
    let body = resp.body_mut().with_config().limit(64 * 1024 * 1024).read_to_vec().map_err(|e| NetError::Http(e.to_string()))?;
    let rec = replay::Recorded { url, status: status.as_u16(), headers, body };
    replay::record(&req.method, &req.url, req.body.as_deref(), &rec);
    Ok(Response { url: rec.url, status: rec.status, status_text: reason(rec.status), headers: rec.headers, body: rec.body })
}

fn fetch_data_url(url: &Url) -> Result<Resource, NetError> {
    let s = url.as_str().strip_prefix("data:").ok_or(NetError::BadDataUrl)?;
    let (meta, payload) = s.split_once(',').ok_or(NetError::BadDataUrl)?;
    let is_base64 = meta.ends_with(";base64");
    let charset = encoding::charset_param(meta.trim_end_matches(";base64"));
    let mime = meta.trim_end_matches(";base64").split(';').next().unwrap_or("");
    let mime = if mime.is_empty() { "text/plain" } else { mime }.to_ascii_lowercase();
    let decoded = percent_decode(payload);
    let body = if is_base64 { base64_decode(&decoded).ok_or(NetError::BadDataUrl)? } else { decoded };
    Ok(Resource { url: url.clone(), mime_type: mime, body, status: 200, charset })
}

fn percent_decode(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

fn base64_decode(input: &[u8]) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        Some(u32::from(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        }))
    }
    let clean: Vec<u8> = input.iter().copied().filter(|c| !c.is_ascii_whitespace() && *c != b'=').collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let mut acc = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            acc |= val(c)? << (18 - 6 * i);
        }
        let bytes = acc.to_be_bytes();
        out.extend_from_slice(&bytes[1..chunk.len()]);
    }
    Some(out)
}

/// Turns omnibox input into a URL, like Chromium's `url_formatter::FixupURL`:
/// existing URLs pass through, absolute paths become `file:` URLs, and
/// bare host names get `https://`.
///
/// # Errors
/// Fails when the input cannot form a URL.
pub fn fixup_url(input: &str) -> Result<Url, NetError> {
    let cwd = std::env::current_dir().unwrap_or_default();
    fixup_url_relative_to(input, &cwd)
}

/// [`fixup_url`] with relative paths resolved against `base_dir`.
///
/// # Errors
/// Fails when the input cannot form a URL.
pub fn fixup_url_relative_to(input: &str, base_dir: &std::path::Path) -> Result<Url, NetError> {
    let input = input.trim();
    if input.starts_with('/') || input.starts_with("~/") {
        let expanded = if let Some(rest) = input.strip_prefix("~/") {
            format!("{}/{rest}", std::env::var("HOME").unwrap_or_default())
        } else {
            input.to_owned()
        };
        return Url::from_file_path(&expanded).map_err(|()| NetError::InvalidUrl(input.to_owned()));
    }
    if let Ok(u) = Url::parse(input)
        && (u.scheme().len() > 1 || input.contains("://"))
    {
        return Ok(u);
    }
    // An existing local path wins over the host-name heuristic, so
    // `pages/a.html` opens the file rather than `https://pages/a.html`.
    let p = base_dir.join(input);
    if p.exists()
        && let Ok(abs) = p.canonicalize()
    {
        return Url::from_file_path(abs).map_err(|()| NetError::InvalidUrl(input.to_owned()));
    }
    if !input.contains(' ') && (input.contains('.') || input.starts_with("localhost")) {
        return Url::parse(&format!("https://{input}")).map_err(|e| NetError::InvalidUrl(e.to_string()));
    }
    Err(NetError::InvalidUrl(input.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document is decoded in the `charset` it is served with, over a
    /// contradicting `<meta>` (Taobao's GBK "My Taobao" page declares
    /// UTF-8 in a meta tag; Chrome, and now Chrominos, read it as GBK).
    #[test]
    fn documents_are_decoded_in_their_served_charset() {
        // 我的淘宝 in GBK, percent-encoded.
        let url = Url::parse("data:text/html;charset=gbk,%3Cmeta%20charset%3Dutf-8%3E%CE%D2%B5%C4%CC%D4%B1%A6").unwrap();
        let r = fetch(&url).unwrap();
        assert_eq!(r.charset.as_deref(), Some("gbk"));
        assert_eq!(r.text(), "<meta charset=utf-8>我的淘宝");
    }

    /// A server whose first connection ends mid-response (a stale
    /// keep-alive socket) and whose second answers `ok`.
    fn flaky_server() -> (Url, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/x", listener.local_addr().unwrap())).unwrap();
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = std::sync::Arc::clone(&hits);
        std::thread::spawn(move || {
            for (i, stream) in listener.incoming().take(4).enumerate() {
                let mut stream = stream.unwrap();
                let mut r = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while r.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                    line.clear();
                }
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if i == 0 {
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\npartial");
                } else {
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                }
            }
        });
        (url, hits)
    }

    #[test]
    fn idempotent_requests_retry_after_a_dropped_connection() {
        let (url, hits) = flaky_server();
        assert_eq!(fetch(&url).unwrap().body, b"ok");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
        // POST is not retried.
        let (url, hits) = flaky_server();
        let req = Request { method: "POST".into(), url, headers: Vec::new(), body: Some(b"x".to_vec()), credentials: false };
        assert!(request(&req).is_err());
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// A server that answers each request with the request's headers.
    fn echo_server() -> Url {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/search?q=a", listener.local_addr().unwrap())).unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(4) {
                let mut stream = stream.unwrap();
                let mut r = BufReader::new(stream.try_clone().unwrap());
                let (mut line, mut head) = (String::new(), String::new());
                while r.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                    head.push_str(&line.to_ascii_lowercase());
                    line.clear();
                }
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{head}", head.len());
            }
        });
        url
    }

    #[test]
    fn navigations_send_referrer_and_fetch_metadata() {
        let url = echo_server();
        let page = Url::parse(&format!("{}/home#frag", url.origin().ascii_serialization())).unwrap();
        let nav = NavigationContext::from_page(Some(&page));
        let head = fetch_document(&url, None, &nav).unwrap().text();
        assert!(head.contains(&format!("referer: {}/home\r\n", url.origin().ascii_serialization())), "{head}");
        for h in ["sec-fetch-site: same-origin", "sec-fetch-mode: navigate", "sec-fetch-user: ?1", "sec-fetch-dest: document", "upgrade-insecure-requests: 1", "sec-ch-ua-mobile: ?0"] {
            assert!(head.contains(h), "{h} missing in {head}");
        }
        // Typed into the address bar: no referrer, site `none`.
        let head = fetch_document(&url, None, &NavigationContext::default()).unwrap().text();
        assert!(head.contains("sec-fetch-site: none") && !head.contains("referer:"), "{head}");
        // A plain fetch is not a navigation.
        let head = fetch(&url).unwrap().text();
        assert!(!head.contains("sec-fetch-mode") && head.contains("sec-ch-ua:"), "{head}");
    }

    /// A server for redirect chains: `/form` answers 302 to `/next` and
    /// sets a cookie, `/keep` answers 307 to `/next`; `/next` answers with
    /// the request line, headers and body it received.
    fn redirect_server() -> Url {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(8) {
                let mut stream = stream.unwrap();
                let mut r = BufReader::new(stream.try_clone().unwrap());
                let (mut line, mut head, mut len) = (String::new(), String::new(), 0usize);
                while r.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                    let l = line.to_ascii_lowercase();
                    if let Some(v) = l.strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                    head.push_str(&l);
                    line.clear();
                }
                let mut body = vec![0; len];
                let _ = r.read_exact(&mut body);
                let answer = if head.contains(" /form ") {
                    "HTTP/1.1 302 Found\r\nLocation: /next\r\nSet-Cookie: redirect_test=passed; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
                } else if head.contains(" /keep ") {
                    "HTTP/1.1 307 Temporary Redirect\r\nLocation: /next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
                } else {
                    let text = format!("{head}\r\n{}", String::from_utf8_lossy(&body));
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len())
                };
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        url
    }

    #[test]
    fn cookies_set_on_a_redirect_go_with_the_request_it_leads_to() {
        let base = redirect_server();
        // A form POST answered by 302 + Set-Cookie continues as a GET that
        // carries the cookie (Google's abuse-check form answers this way).
        let r = fetch_with_body(&base.join("form").unwrap(), Some("a=1")).unwrap();
        let text = r.text();
        assert_eq!(r.url.path(), "/next");
        assert!(text.starts_with("get /next "), "{text}");
        assert!(text.contains("cookie: redirect_test=passed\r\n"), "{text}");
        assert!(!text.contains("content-type: application/x-www-form-urlencoded"), "{text}");
        // A 307 keeps the method and the body.
        let req = Request { method: "POST".into(), url: base.join("keep").unwrap(), headers: vec![("content-type".into(), "text/plain".into())], body: Some(b"payload".to_vec()), credentials: true };
        let r = request(&req).unwrap();
        let text = String::from_utf8_lossy(&r.body).into_owned();
        assert_eq!(r.url.path(), "/next");
        assert!(text.starts_with("post /next ") && text.ends_with("\r\npayload") && text.contains("content-type: text/plain"), "{text}");
        assert!(text.contains("redirect_test=passed"), "{text}");
    }

    #[test]
    fn referrer_policy_and_site() {
        let u = |s: &str| Url::parse(s).unwrap();
        let nav = NavigationContext::from_page(Some(&u("https://user:pw@www.a.test/p?q=1#f")));
        assert_eq!(nav.referrer(&u("https://www.a.test/x")).as_deref(), Some("https://www.a.test/p?q=1"));
        assert_eq!(nav.referrer(&u("https://img.a.test/x")).as_deref(), Some("https://www.a.test/"));
        assert_eq!(nav.referrer(&u("http://www.a.test/x")), None, "no referrer on a downgrade");
        assert_eq!(nav.site(&u("https://www.a.test/x")), "same-origin");
        assert_eq!(nav.site(&u("https://img.a.test/x")), "same-site");
        assert_eq!(nav.site(&u("https://b.test/x")), "cross-site");
        assert_eq!(NavigationContext::default().site(&u("https://b.test/")), "none");
    }

    #[test]
    fn data_urls() {
        let r = fetch(&Url::parse("data:text/html,%3Cp%3Ehi").unwrap()).unwrap();
        assert_eq!(r.mime_type, "text/html");
        assert_eq!(r.text(), "<p>hi");
        let r = fetch(&Url::parse("data:text/plain;base64,aGVsbG8=").unwrap()).unwrap();
        assert_eq!(r.text(), "hello");
    }

    #[test]
    fn file_urls() {
        let dir = std::env::temp_dir().join("chrominos-net-test");
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.html");
        std::fs::write(&f, "<p>x").unwrap();
        let r = fetch(&Url::from_file_path(&f).unwrap()).unwrap();
        assert_eq!(r.mime_type, "text/html");
        assert_eq!(r.body, b"<p>x");
    }

    #[test]
    fn fixup() {
        assert_eq!(fixup_url("example.com").unwrap().as_str(), "https://example.com/");
        assert_eq!(fixup_url("http://a.b/c").unwrap().as_str(), "http://a.b/c");
        assert_eq!(fixup_url("/tmp/x.html").unwrap().scheme(), "file");
        assert!(fixup_url("not a url").is_err());
        let dir = std::env::temp_dir().join("chrominos-fixup-test");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/page.html"), "x").unwrap();
        let u = fixup_url_relative_to("sub/page.html", &dir).unwrap();
        assert_eq!(u.scheme(), "file", "relative paths beat the host heuristic");
    }

    #[test]
    fn unsupported() {
        assert!(matches!(fetch(&Url::parse("ftp://x/y").unwrap()), Err(NetError::UnsupportedScheme(_))));
    }
}
