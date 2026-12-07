//! HTTP cookies (RFC 6265 §5, SRS FR-NET-12): one jar for the process,
//! filled from `Set-Cookie` response headers and `document.cookie`, and
//! sent as `Cookie` on requests (Chromium's `CookieMonster`, in memory).
//!
//! Implemented: `Domain` (host-only cookies by default; a domain cookie
//! must domain-match the setting host and have at least two labels, a
//! stand-in for the public suffix list), `Path` (default: the request
//! path's directory), `Expires`/`Max-Age` (a past expiry deletes),
//! `Secure` (sent over HTTPS only, set only from HTTPS), `HttpOnly`
//! (hidden from and not settable by `document.cookie`), replacement by
//! (name, domain, path), and sending longest paths first.
//! Not implemented: `SameSite` (cookies go with every request their
//! domain and path match), the public suffix list, cookie prefixes,
//! persistence across runs, and per-site limits.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Cookie {
    name: String,
    value: String,
    /// Lower-cased, without a leading dot.
    domain: String,
    host_only: bool,
    path: String,
    expires: Option<SystemTime>,
    secure: bool,
    http_only: bool,
}

fn jar() -> &'static Mutex<Vec<Cookie>> {
    static JAR: OnceLock<Mutex<Vec<Cookie>>> = OnceLock::new();
    JAR.get_or_init(Mutex::default)
}

/// Where a cookie line comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    Http,
    Script,
}

/// Stores the cookie of one `Set-Cookie` header received from `url`.
pub fn set_from_header(url: &Url, line: &str) {
    set(url, line, Origin::Http);
}

/// `document.cookie = line` for a document at `url`.
pub fn set_from_script(url: &Url, line: &str) {
    set(url, line, Origin::Script);
}

/// The `Cookie` header value for a request to `url`, if any cookie applies.
#[must_use]
pub fn header_for(url: &Url) -> Option<String> {
    let s = matching(url, Origin::Http);
    (!s.is_empty()).then_some(s)
}

/// `document.cookie` for a document at `url`: its cookies minus
/// `HttpOnly` ones.
#[must_use]
pub fn script_cookies(url: &Url) -> String {
    matching(url, Origin::Script)
}

fn matching(url: &Url, origin: Origin) -> String {
    let Some(host) = url.host_str().map(str::to_ascii_lowercase) else { return String::new() };
    let secure = url.scheme() == "https";
    let now = SystemTime::now();
    let mut jar = jar().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    jar.retain(|c| c.expires.is_none_or(|e| e > now));
    let mut hits: Vec<&Cookie> = jar
        .iter()
        .filter(|c| (!c.secure || secure) && !(origin == Origin::Script && c.http_only))
        .filter(|c| if c.host_only { host == c.domain } else { domain_match(&host, &c.domain) })
        .filter(|c| path_match(url.path(), &c.path))
        .collect();
    hits.sort_by_key(|c| std::cmp::Reverse(c.path.len())); // stable: older first among equals
    hits.iter().map(|c| if c.name.is_empty() { c.value.clone() } else { format!("{}={}", c.name, c.value) }).collect::<Vec<_>>().join("; ")
}

/// RFC 6265 §5.1.3.
fn domain_match(host: &str, domain: &str) -> bool {
    host == domain || (host.ends_with(domain) && host[..host.len() - domain.len()].ends_with('.') && host.parse::<std::net::IpAddr>().is_err())
}

/// RFC 6265 §5.1.4.
fn path_match(request: &str, cookie: &str) -> bool {
    request == cookie
        || (request.starts_with(cookie) && (cookie.ends_with('/') || request[cookie.len()..].starts_with('/')))
}

/// RFC 6265 §5.1.4 default-path.
fn default_path(url: &Url) -> String {
    let p = url.path();
    match p.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(i) => p[..i].to_owned(),
    }
}

/// RFC 6265 §5.2–5.3, simplified as documented above.
fn set(url: &Url, line: &str, origin: Origin) {
    let Some(host) = url.host_str().map(str::to_ascii_lowercase) else { return };
    // A line with a control character other than tab is ignored whole
    // (RFC 6265bis §5.6 step 1, as Chrome does): it could not be sent back
    // in a `Cookie` header.
    if line.chars().any(|ch| ch != '\t' && ch.is_ascii_control()) {
        return;
    }
    let mut parts = line.split(';');
    let pair = parts.next().unwrap_or("");
    let (name, value) = match pair.split_once('=') {
        Some((n, v)) => (n.trim(), v.trim()),
        None => ("", pair.trim()),
    };
    if name.is_empty() && value.is_empty() {
        return;
    }
    let mut c = Cookie {
        name: name.to_owned(),
        value: value.to_owned(),
        domain: host.clone(),
        host_only: true,
        path: default_path(url),
        expires: None,
        secure: false,
        http_only: false,
    };
    let mut max_age: Option<i64> = None;
    for attr in parts {
        let (k, v) = attr.split_once('=').map_or((attr.trim(), ""), |(k, v)| (k.trim(), v.trim()));
        match k.to_ascii_lowercase().as_str() {
            "domain" if !v.is_empty() => {
                let d = v.trim_start_matches('.').to_ascii_lowercase();
                if !domain_match(&host, &d) || !d.contains('.') {
                    return; // RFC 6265 §5.3 step 6: ignore the cookie
                }
                c.domain = d;
                c.host_only = false;
            }
            "path" if v.starts_with('/') => c.path = v.to_owned(),
            "expires" => {
                if let Ok(t) = httpdate::parse_http_date(v) {
                    c.expires = Some(t);
                }
            }
            "max-age" => max_age = v.parse().ok(),
            "secure" => c.secure = true,
            "httponly" => c.http_only = true,
            _ => {}
        }
    }
    if let Some(s) = max_age {
        // Max-Age wins over Expires; zero or negative deletes.
        c.expires = Some(if s <= 0 { SystemTime::UNIX_EPOCH } else { SystemTime::now() + Duration::from_secs(s.unsigned_abs()) });
    }
    if (c.secure && url.scheme() != "https") || (origin == Origin::Script && c.http_only) {
        return;
    }
    let mut jar = jar().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let same = |o: &Cookie| o.name == c.name && o.domain == c.domain && o.path == c.path;
    if origin == Origin::Script && jar.iter().any(|o| same(o) && o.http_only) {
        return; // script cannot overwrite an HttpOnly cookie
    }
    let live = c.expires.is_none_or(|e| e > SystemTime::now());
    match jar.iter().position(same) {
        // Replacing keeps the old cookie's creation time, so its place in
        // the order (RFC 6265 §5.3 step 11.3).
        Some(i) if live => jar[i] = c,
        Some(i) => {
            jar.remove(i);
        }
        None if live => jar.push(c),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn domains_paths_and_flags() {
        let page = u("https://www.cookie.test/search/q");
        set_from_header(&page, "a=1; Path=/");
        set_from_header(&page, "b=2"); // default path /search
        set_from_header(&page, "c=3; Domain=.cookie.test; Path=/; Secure; HttpOnly");
        set_from_header(&page, "d=4; Domain=other.test"); // not our domain: ignored
        set_from_header(&page, "e=5; Domain=test"); // a TLD: ignored
        assert_eq!(header_for(&u("https://www.cookie.test/search/x")).as_deref(), Some("b=2; a=1; c=3"));
        assert_eq!(header_for(&u("https://www.cookie.test/")).as_deref(), Some("a=1; c=3"));
        assert_eq!(header_for(&u("https://img.cookie.test/")).as_deref(), Some("c=3"), "domain cookie, not host-only ones");
        assert_eq!(header_for(&u("http://www.cookie.test/")).as_deref(), Some("a=1"), "Secure stays on HTTPS");
        assert_eq!(header_for(&u("https://evilcookie.test/")), None);
        // Script sees and sets everything but HttpOnly cookies.
        assert_eq!(script_cookies(&page), "b=2; a=1");
        set_from_script(&page, "c=hijack; Domain=cookie.test; Path=/");
        set_from_script(&page, "f=6; path=/");
        assert!(header_for(&page).unwrap().contains("c=3") && !header_for(&page).unwrap().contains("hijack"));
        // Replacement and deletion.
        set_from_script(&page, "a=7; path=/");
        set_from_header(&page, "b=; Max-Age=0");
        assert_eq!(script_cookies(&page), "a=7; f=6");
        set_from_header(&page, "f=gone; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT");
        // Control characters: the whole line is ignored, so the jar never
        // holds a value that would make the `Cookie` header invalid.
        set_from_script(&page, "g=bad\nvalue; Path=/");
        set_from_header(&page, "h=x\u{7f}y");
        assert_eq!(script_cookies(&page), "a=7");
    }
}
