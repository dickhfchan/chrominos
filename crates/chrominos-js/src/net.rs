//! Script networking (FR-JS-7) and URL parsing (FR-JS-8) for the prelude's
//! `fetch()`, `XMLHttpRequest` and `URL`.
//!
//! A request starts on its own thread (`netStart`) and is collected later
//! (`netTake`), so the requests a page starts in one task overlap on the
//! network, as in Chrome. Cookies go with a request as its credentials
//! mode says (Fetch §3.1.4: `fetch`'s `credentials`, XHR's
//! `withCredentials`), and the response is filtered by a CORS check
//! (Fetch §4.9, simplified: no preflight) so scripts see what Chrome would
//! let them see.

use crate::engine::HostValue;
use std::collections::HashMap;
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

type Outcome = Result<chrominos_net::Response, String>;

/// In-flight requests of one document.
#[derive(Default)]
pub(crate) struct Requests {
    next: u32,
    running: HashMap<u32, (Url, JoinHandle<Outcome>)>,
    /// When each request in flight started.
    started: HashMap<u32, std::time::Instant>,
    /// Requests made in `no-cors` mode (subresources), whose responses are
    /// not CORS-checked.
    no_cors: std::collections::HashSet<u32>,
    /// Requests in `include` credentials mode, whose responses get the
    /// stricter CORS check.
    include: std::collections::HashSet<u32>,
}

impl Requests {
    /// `netStart(method, url, headers: [[name, value]…], body | null,
    /// binary, credentials)` → request id, or `null` for an unparsable URL.
    /// A text body is sent as UTF-8; a binary one is a string of chars
    /// U+0000–U+00FF, one per byte (ArrayBuffer, typed array and Blob
    /// bodies). `credentials` is `"omit"`, `"same-origin"` (the default)
    /// or `"include"`.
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
        let page_origin = page_origin(base);
        let same_origin = url.origin().ascii_serialization() == page_origin;
        let mode = args.get(5).map(|v| v.as_str().into_owned()).unwrap_or_default();
        let include = mode == "include";
        let credentials = match mode.as_str() {
            "include" => true,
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
        let method = s(0).to_ascii_uppercase();
        if !same_origin || !matches!(method.as_str(), "GET" | "HEAD") {
            headers.push(("origin".into(), page_origin));
        }
        let initiator = chrominos_net::NavigationContext::from_page(base);
        if let Some(r) = initiator.referrer(&url) {
            headers.push(("referer".into(), r));
        }
        headers.push(("sec-fetch-site".into(), initiator.site(&url).to_owned()));
        headers.push(("sec-fetch-mode".into(), "cors".into()));
        headers.push(("sec-fetch-dest".into(), "empty".into()));
        let binary = matches!(args.get(4), Some(HostValue::Bool(true)));
        let body = match args.get(3) {
            None | Some(HostValue::Null | HostValue::Undefined) => None,
            Some(v) if binary => Some(v.as_str().chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect()),
            Some(v) => Some(v.as_str().into_owned().into_bytes()),
        };
        let req = chrominos_net::Request { method, url: url.clone(), headers, body, credentials };
        let handle = std::thread::spawn(move || chrominos_net::request(&req).map_err(|e| e.to_string()));
        self.next += 1;
        self.running.insert(self.next, (url, handle));
        self.started.insert(self.next, std::time::Instant::now());
        if include {
            self.include.insert(self.next);
        }
        HostValue::Number(f64::from(self.next))
    }

    /// `subresourceStart(url)` → request id, or `null` for an unparsable
    /// URL: a `no-cors` GET of a subresource (a stylesheet) through the
    /// HTTP cache, kept there for the engine's own use of it.
    pub(crate) fn start_subresource(&mut self, args: &[HostValue]) -> HostValue {
        let Some(Ok(url)) = args.first().map(|v| Url::parse(&v.as_str())) else { return HostValue::Null };
        let u = url.clone();
        let handle = std::thread::spawn(move || {
            chrominos_net::preload_wait(&u, chrominos_net::Priority::High)
                .map(|r| chrominos_net::Response {
                    url: r.url,
                    status: r.status,
                    status_text: String::new(),
                    headers: vec![("content-type".into(), r.mime_type)],
                    body: r.body,
                })
                .map_err(|e| e.to_string())
        });
        self.next += 1;
        self.running.insert(self.next, (url, handle));
        self.started.insert(self.next, std::time::Instant::now());
        self.no_cors.insert(self.next);
        HostValue::Number(f64::from(self.next))
    }

    /// `netTake(id)` → `[status, statusText, url, [[name, value]…], text,
    /// raw]`, or `[0, message]` for a network error (including a CORS
    /// failure). `text` is the body decoded as UTF-8 (without a byte order
    /// mark); `raw` is the bytes as a binary string when they are not
    /// exactly the UTF-8 of `text`, else `null`.
    /// Blocks until the response has arrived.
    /// `netReady(id)`: whether the response (or failure) has arrived, so
    /// `netTake` will not wait.
    pub(crate) fn ready(&self, args: &[HostValue]) -> HostValue {
        let done = match args.first() {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            Some(HostValue::Number(n)) => self.running.get(&(*n as u32)).is_none_or(|(_, h)| h.is_finished()),
            _ => true,
        };
        HostValue::Bool(done)
    }

    /// The response of request `id` with its body as bytes (an image's),
    /// after the CORS check of a cors-mode request, and whether it was a
    /// `no-cors` request. Blocks until the response has arrived.
    pub(crate) fn take_raw(&mut self, base: Option<&Url>, id: u32) -> Result<(chrominos_net::Response, bool), String> {
        self.started.remove(&id);
        let (url, handle) = self.running.remove(&id).ok_or("no such request")?;
        let resp = handle.join().map_err(|_| "request thread panicked".to_owned())??;
        let no_cors = self.no_cors.remove(&id);
        let include = self.include.remove(&id);
        if !no_cors {
            cors_check(base, &url, &resp, include)?;
        }
        Ok((resp, no_cors))
    }

    /// Whether any request is still in flight.
    pub(crate) fn busy(&self) -> bool {
        !self.running.is_empty()
    }

    /// Whether the page load should keep waiting for the network: no
    /// response in flight has arrived yet, and some request is younger
    /// than `hold` (older ones arrive after load instead).
    pub(crate) fn worth_waiting(&self, hold: std::time::Duration) -> bool {
        self.running.values().all(|(_, h)| !h.is_finished()) && self.started.values().any(|t| t.elapsed() < hold)
    }

    pub(crate) fn take(&mut self, base: Option<&Url>, args: &[HostValue]) -> HostValue {
        let id = match args.first() {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            Some(HostValue::Number(n)) => *n as u32,
            _ => return HostValue::Null,
        };
        self.started.remove(&id);
        let Some((url, handle)) = self.running.remove(&id) else { return HostValue::Null };
        let error = |msg: String| HostValue::Array(vec![HostValue::Number(0.0), HostValue::String(msg)]);
        let resp = match handle.join() {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => return error(e),
            Err(_) => return error("request thread panicked".into()),
        };
        let include = self.include.remove(&id);
        if !self.no_cors.remove(&id)
            && let Err(msg) = cors_check(base, &url, &resp, include)
        {
            return error(msg);
        }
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

/// The document's origin, serialised (`null` for opaque origins).
fn page_origin(base: Option<&Url>) -> String {
    base.map_or_else(|| "null".to_owned(), |b| b.origin().ascii_serialization())
}

/// Fetch §4.9 "CORS check": a cross-origin response must carry
/// `Access-Control-Allow-Origin: *` or the page's origin; when cookies were
/// sent (`include`), exactly the page's origin and
/// `Access-Control-Allow-Credentials: true`. The messages are Chrome's.
fn cors_check(base: Option<&Url>, requested: &Url, resp: &chrominos_net::Response, include: bool) -> Result<(), String> {
    let origin = page_origin(base);
    let same = |u: &Url| u.scheme() == "data" || u.origin().ascii_serialization() == origin;
    if same(requested) && same(&resp.url) {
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
        Some(o) => Err(blocked(&format!("The 'Access-Control-Allow-Origin' header has a value '{o}' that is not equal to the supplied origin."))),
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
