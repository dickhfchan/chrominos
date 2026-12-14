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
//! Persistence ([`enable_cookie_store`], the window only): cookies with an
//! expiry outlive the process, as in Chrome's default "open the New Tab
//! page" start-up; session cookies end with it. The store is a text file
//! (mode 0600: it holds sign-in tokens), rewritten at most once a second
//! after a change, through a temporary file and a rename.
//! Not implemented: `SameSite` (cookies go with every request their
//! domain and path match), the public suffix list, cookie prefixes,
//! and per-site limits.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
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
    /// When it was first set (kept when replaced, RFC 6265 §5.3 step
    /// 11.3): what Delete browsing data's time range goes by. Cookies from
    /// a store written before creation times were kept count as old.
    created: SystemTime,
}

fn jar() -> &'static Mutex<Vec<Cookie>> {
    static JAR: OnceLock<Mutex<Vec<Cookie>>> = OnceLock::new();
    JAR.get_or_init(Mutex::default)
}

static STORE: OnceLock<PathBuf> = OnceLock::new();
/// A persistent cookie changed since the store was last written.
static DIRTY: AtomicBool = AtomicBool::new(false);
const STORE_TAG: &str = "chrominos-cookies 2";
/// The format before creation times.
const STORE_TAG_1: &str = "chrominos-cookies 1";

/// Keeps cookies that have an expiry in the file `path` (its directory
/// created if needed): loads those still valid now, and writes changes
/// back from then on. The first call wins; later ones are ignored.
pub fn enable_cookie_store(path: &Path) {
    if STORE.set(path.to_owned()).is_err() {
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let stored = std::fs::read_to_string(path).map(|s| parse_store(&s, SystemTime::now())).unwrap_or_default();
    {
        let mut jar = jar().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let fresh = std::mem::take(&mut *jar);
        *jar = stored;
        // Cookies set before the store was enabled replace stored ones.
        for c in fresh {
            match jar.iter().position(|o| o.name == c.name && o.domain == c.domain && o.path == c.path) {
                Some(i) => jar[i] = c,
                None => jar.push(c),
            }
        }
    }
    std::thread::Builder::new()
        .name("cookie-store".into())
        .spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(1));
                save_if_changed();
            }
        })
        .ok();
}

/// Writes the store now if a persistent cookie changed.
pub fn save_if_changed() {
    let Some(path) = STORE.get() else { return };
    if !DIRTY.swap(false, Ordering::AcqRel) {
        return;
    }
    let text = {
        let jar = jar().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        format_store(&jar, SystemTime::now())
    };
    if write_private(path, &text).is_err() {
        DIRTY.store(true, Ordering::Release); // try again next time
    }
}

/// Writes `text` to `path` through a temporary file readable by the
/// owner only, so a reader never sees a partial store.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts.open(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

/// `%`, tab, CR and LF escaped, so a field fits in a tab-separated line.
fn escape(s: &str) -> String {
    s.replace('%', "%25").replace('\t', "%09").replace('\n', "%0A").replace('\r', "%0D")
}

fn unescape(s: &str) -> String {
    s.replace("%09", "\t").replace("%0A", "\n").replace("%0D", "\r").replace("%25", "%")
}

/// The store's text: a tag line, then one line per unexpired cookie with
/// an expiry, in creation order: domain, host-only, path, expiry (Unix
/// seconds), secure, HttpOnly, name, value, creation (Unix seconds).
fn format_store(jar: &[Cookie], now: SystemTime) -> String {
    let mut out = format!("{STORE_TAG}\n");
    for c in jar {
        let Some(exp) = c.expires.filter(|&e| e > now) else { continue };
        let secs = exp.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let created = c.created.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let flag = |b: bool| if b { '1' } else { '0' };
        out.push_str(&format!(
            "{}\t{}\t{}\t{secs}\t{}\t{}\t{}\t{}\t{created}\n",
            escape(&c.domain),
            flag(c.host_only),
            escape(&c.path),
            flag(c.secure),
            flag(c.http_only),
            escape(&c.name),
            escape(&c.value)
        ));
    }
    out
}

/// The cookies in a store's text still valid at `now`; an unknown
/// format reads as empty.
fn parse_store(text: &str, now: SystemTime) -> Vec<Cookie> {
    let mut lines = text.lines();
    let fields = match lines.next() {
        Some(STORE_TAG) => 9,
        Some(STORE_TAG_1) => 8,
        _ => return Vec::new(),
    };
    lines
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() != fields {
                return None;
            }
            let [domain, host_only, path, secs, secure, http_only, name, value] = f[..8] else { return None };
            let created = f.get(8).and_then(|c| c.parse().ok()).map_or(SystemTime::UNIX_EPOCH, |c| SystemTime::UNIX_EPOCH + Duration::from_secs(c));
            let expires = SystemTime::UNIX_EPOCH + Duration::from_secs(secs.parse().ok()?);
            (expires > now).then(|| Cookie {
                name: unescape(name),
                value: unescape(value),
                domain: unescape(domain),
                host_only: host_only == "1",
                path: unescape(path),
                expires: Some(expires),
                secure: secure == "1",
                http_only: http_only == "1",
                created,
            })
        })
        .collect()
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

/// A cookie date (RFC 6265 §5.1.1), as lenient as Chrome: tokens in any
/// order, so `Fri, 08-Dec-2027 01:33:00 GMT` (Netscape's form, which
/// Taobao sends for its login cookies and a strict HTTP-date parser
/// rejects), RFC 1123, RFC 850 and asctime dates all parse. Two-digit
/// years 70–99 are 19xx, 00–69 20xx.
fn parse_cookie_date(s: &str) -> Option<SystemTime> {
    let delimiter = |ch: char| matches!(ch, '\t' | '\x20'..='\x2f' | '\x3b'..='\x40' | '\x5b'..='\x60' | '\x7b'..='\x7e');
    // 1*max DIGIT, then nothing or a non-digit and anything.
    let digits = |t: &str, min: usize, max: usize| -> Option<u32> {
        let n = t.bytes().take_while(u8::is_ascii_digit).count();
        (min..=max).contains(&n).then(|| t[..n].parse().ok())?
    };
    let (mut time, mut day, mut month, mut year) = (None, None, None, None);
    for token in s.split(delimiter).filter(|t| !t.is_empty()) {
        if time.is_none() {
            let mut f = token.splitn(3, ':');
            if let (Some(h), Some(m), Some(sec)) = (f.next(), f.next(), f.next())
                && let (Some(h), Some(m), Some(sec)) =
                    (digits(h, 1, 2).filter(|_| h.len() <= 2), digits(m, 1, 2).filter(|_| m.len() <= 2), digits(sec, 1, 2))
            {
                time = Some((h, m, sec));
                continue;
            }
        }
        if day.is_none()
            && let Some(d) = digits(token, 1, 2)
        {
            day = Some(d);
            continue;
        }
        if month.is_none() && token.len() >= 3 {
            const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
            let head = token.get(..3).map(str::to_ascii_lowercase);
            if let Some(m) = MONTHS.iter().position(|m| head.as_deref() == Some(*m)) {
                month = Some(m as u32 + 1);
                continue;
            }
        }
        if year.is_none()
            && let Some(y) = digits(token, 2, 4)
        {
            year = Some(y);
        }
    }
    let ((h, mi, sec), d, mo, mut y) = (time?, day?, month?, year?);
    if (70..=99).contains(&y) {
        y += 1900;
    } else if y <= 69 {
        y += 2000;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let month_days = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][mo as usize - 1];
    if y < 1601 || d < 1 || d > month_days || h > 23 || mi > 59 || sec > 59 {
        return None;
    }
    // Days since 1970-01-01 (Hinnant's days_from_civil).
    let (yy, mm) = (i64::from(if mo <= 2 { y - 1 } else { y }), i64::from(mo));
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * (if mm > 2 { mm - 3 } else { mm + 9 }) + 2) / 5 + i64::from(d) - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let secs = days * 86_400 + i64::from(h) * 3600 + i64::from(mi) * 60 + i64::from(sec);
    // Before 1970: already expired.
    Some(u64::try_from(secs).map_or(SystemTime::UNIX_EPOCH, |s| SystemTime::UNIX_EPOCH + Duration::from_secs(s)))
}

/// RFC 6265 §5.1.3.
fn domain_match(host: &str, domain: &str) -> bool {
    host == domain
        || (host.ends_with(domain) && host[..host.len() - domain.len()].ends_with('.') && host.parse::<std::net::IpAddr>().is_err())
}

/// RFC 6265 §5.1.4.
fn path_match(request: &str, cookie: &str) -> bool {
    request == cookie || (request.starts_with(cookie) && (cookie.ends_with('/') || request[cookie.len()..].starts_with('/')))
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
        created: SystemTime::now(),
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
                if let Some(t) = parse_cookie_date(v) {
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
    let old = jar.iter().position(same);
    if c.expires.is_some() || old.is_some_and(|i| jar[i].expires.is_some()) {
        DIRTY.store(true, Ordering::Release);
    }
    match old {
        // Replacing keeps the old cookie's creation time, so its place in
        // the order (RFC 6265 §5.3 step 11.3).
        Some(i) if live => {
            c.created = jar[i].created;
            jar[i] = c;
        }
        Some(i) => {
            jar.remove(i);
        }
        None if live => jar.push(c),
        None => {}
    }
}

/// The site a host belongs to, as Delete browsing data counts them: its
/// last two labels (Chrome uses the registrable domain from the public
/// suffix list, which Chrominos does not have), or the host itself.
#[must_use]
pub fn site_of(host: &str) -> String {
    let host = host.trim_start_matches('.').to_ascii_lowercase();
    if host.parse::<std::net::IpAddr>().is_ok() {
        return host;
    }
    let labels: Vec<&str> = host.split('.').collect();
    labels[labels.len().saturating_sub(2)..].join(".")
}

fn remove_since(jar: &mut Vec<Cookie>, since: SystemTime) -> usize {
    let before = jar.len();
    jar.retain(|c| c.created < since);
    before - jar.len()
}

/// The sites with cookies created at or after `since`.
#[must_use]
pub fn sites_since(since: SystemTime) -> Vec<String> {
    let now = SystemTime::now();
    let jar = jar().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut sites: Vec<String> = jar.iter().filter(|c| c.created >= since && c.expires.is_none_or(|e| e > now)).map(|c| site_of(&c.domain)).collect();
    sites.sort();
    sites.dedup();
    sites
}

/// Deletes the cookies created at or after `since` (Delete browsing
/// data), from the store too; how many.
pub fn delete_since(since: SystemTime) -> usize {
    let mut jar = jar().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let gone = remove_since(&mut jar, since);
    if gone > 0 {
        DIRTY.store(true, Ordering::Release);
    }
    drop(jar);
    save_if_changed();
    gone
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

    /// Cookie dates in the forms servers send. Taobao's login cookies use
    /// Netscape's `08-Dec-2027`; read as session cookies, they were not
    /// kept across restarts.
    #[test]
    fn cookie_dates_parse_as_rfc_6265_says() {
        let at = |s: &str| parse_cookie_date(s).map(|t| t.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs());
        let want = Some(1_828_229_580); // 2027-12-08 01:33:00 UTC
        assert_eq!(at("Wed, 08-Dec-2027 01:33:00 GMT"), want, "Netscape");
        assert_eq!(at("Wed, 08 Dec 2027 01:33:00 GMT"), want, "RFC 1123");
        assert_eq!(at("Wednesday, 08-Dec-27 01:33:00 GMT"), want, "RFC 850, two-digit year");
        assert_eq!(at("Wed Dec  8 01:33:00 2027"), want, "asctime");
        assert_eq!(at("08 December 2027 1:33:0"), want, "long month, short fields");
        assert_eq!(at("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(at("Thu, 01-Jan-99 00:00:00 GMT"), Some(915_148_800), "99 is 1999");
        assert_eq!(at("Mon, 29 Feb 2027 00:00:00 GMT"), None, "no such day");
        assert_eq!(at("Mon, 01 Foo 2027 00:00:00 GMT"), None);
        assert_eq!(at("Mon, 01 Jan 2027 24:00:00 GMT"), None);
        assert_eq!(at("Mon, 01 Jan 1600 00:00:00 GMT"), None);
        assert_eq!(at("tomorrow"), None);
        set_from_header(&u("https://www.datefmt.test/"), "unb=1; Expires=Wed, 08-Dec-2027 01:33:00 GMT; Domain=.datefmt.test; Path=/");
        assert!(jar().lock().unwrap().iter().any(|c| c.name == "unb" && c.expires.is_some()), "a persistent cookie");
    }

    /// Logins survive a restart of the window: cookies with an expiry are
    /// stored and read back with their flags; session and expired cookies
    /// are not (Taobao asked for a new login after every restart).
    #[test]
    fn persistent_cookies_round_trip_through_the_store() {
        let now = SystemTime::now();
        let year = now + Duration::from_secs(365 * 86400);
        let mk = |name: &str, value: &str, expires, http_only| Cookie {
            name: name.into(),
            value: value.into(),
            domain: "taobao.test".into(),
            host_only: false,
            path: "/".into(),
            expires,
            secure: true,
            http_only,
            created: SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000),
        };
        let jar = vec![
            mk("token", "a\tb%c=d", Some(year), true),
            mk("session", "x", None, false),
            mk("old", "y", Some(now - Duration::from_secs(5)), false),
            mk("pref", "", Some(year), false),
        ];
        let text = format_store(&jar, now);
        assert_eq!(text.lines().count(), 3, "tag, token, pref: {text}");
        let back = parse_store(&text, now);
        let mut want = vec![jar[0].clone(), jar[3].clone()];
        for c in &mut want {
            c.expires = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(year.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs()));
        }
        assert_eq!(back, want);
        // A cookie that expired while the window was closed is dropped.
        assert!(parse_store(&text, year + Duration::from_secs(1)).is_empty());
        assert!(parse_store("something else\n", now).is_empty());
        // A store from before creation times reads, its cookies old.
        let v1: String = text.replacen(STORE_TAG, STORE_TAG_1, 1).lines().map(|l| l.rsplit_once('\t').filter(|_| l.contains('\t')).map_or(l, |(head, _)| head).to_owned() + "\n").collect();
        let old = parse_store(&v1, now);
        assert_eq!(old.len(), 2);
        assert!(old.iter().all(|c| c.created == SystemTime::UNIX_EPOCH));
        // The file is private to its owner.
        let dir = std::env::temp_dir().join(format!("chrominos-cookie-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Cookies");
        write_private(&path, &text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(parse_store(&std::fs::read_to_string(&path).unwrap(), now), back);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Delete browsing data takes the cookies created in its time range
    /// (Chrome deletes by creation time) and counts their sites.
    #[test]
    fn deleting_by_creation_time() {
        let now = SystemTime::now();
        let mk = |domain: &str, age: u64| Cookie {
            name: "n".into(),
            value: "v".into(),
            domain: domain.into(),
            host_only: true,
            path: "/".into(),
            expires: None,
            secure: false,
            http_only: false,
            created: now - Duration::from_secs(age),
        };
        let mut jar = vec![mk("www.a.test", 10), mk("b.test", 7200), mk("x.b.test", 30)];
        assert_eq!(site_of("www.a.test"), "a.test");
        assert_eq!(site_of("127.0.0.1"), "127.0.0.1");
        assert_eq!(site_of("localhost"), "localhost");
        assert_eq!(remove_since(&mut jar, now - Duration::from_secs(3600)), 2);
        assert_eq!(jar.len(), 1);
        assert_eq!(jar[0].domain, "b.test");
    }
}
