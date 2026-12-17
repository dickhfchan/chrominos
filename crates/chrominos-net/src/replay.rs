//! Recording and offline replay of network traffic, for debugging pages
//! without contacting their servers (SRS FR-NET-14).
//!
//! * `CHROMINOS_RECORD=1`: every HTTP response the browser receives
//!   (documents, subresources, script requests) is also written to the
//!   record directory, whatever its caching headers say.
//! * `CHROMINOS_OFFLINE=1`: nothing goes to the network. A request is
//!   answered from the record directory, else from the disk cache even if
//!   expired, else it fails as a network error. A request whose body was
//!   not recorded (bodies often carry timestamps or nonces) is answered
//!   with the latest recording of the same method and URL.
//!
//! The record directory is `CHROMINOS_RECORD_DIR`, else `record` inside
//! the disk cache directory. Entries are keyed by method, URL and a hash of
//! the request body. One file per key holds the key, the final URL, the
//! status and headers, a blank line, then the body.
//!
//! A program can also replay from a directory of its choosing with
//! [`replay_from`] (the site comparison, FR-CMP-7, switches recordings per
//! site), and read or write entries in any directory with [`load_from`]
//! and [`write_to`]: `chrominos-compare` records with Chrome and replays
//! the same files to both browsers. A recorded redirect (a 3xx with
//! `Location` and no body, as Chrome's recordings hold them) is followed
//! within the recording.

use crate::{NetError, Resource};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError, RwLock};
use url::Url;

/// A recorded response.
#[derive(Clone, Debug)]
pub struct Recorded {
    /// The final URL (after redirects the recorder followed).
    pub url: Url,
    /// The HTTP status.
    pub status: u16,
    /// Response headers, names in lower case.
    pub headers: Vec<(String, String)>,
    /// The decoded body.
    pub body: Vec<u8>,
}

/// The directory [`replay_from`] set: replay from it, whatever the
/// environment says.
static REPLAY_DIR: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Requests offline replay could not answer since the last call.
static MISSES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Answers every later request from `dir` (no network, no disk cache);
/// `None` goes back to what the environment says.
pub fn replay_from(dir: Option<PathBuf>) {
    *REPLAY_DIR.write().unwrap_or_else(PoisonError::into_inner) = dir;
}

/// The requests offline replay failed to answer since the last call
/// (`METHOD URL`), oldest first.
#[must_use]
pub fn take_misses() -> Vec<String> {
    std::mem::take(&mut *MISSES.lock().unwrap_or_else(PoisonError::into_inner))
}

fn replay_dir() -> Option<PathBuf> {
    REPLAY_DIR.read().unwrap_or_else(PoisonError::into_inner).clone()
}

impl Recorded {
    /// The response's MIME type, from `Content-Type`, else the URL.
    #[must_use]
    pub fn mime_type(&self, url: &Url) -> String {
        self.headers.iter().find(|(k, _)| k == "content-type").map_or_else(
            || crate::mime_from_path(url.path()).to_owned(),
            |(_, v)| v.split(';').next().unwrap_or("").trim().to_ascii_lowercase(),
        )
    }

    pub(crate) fn into_resource(self, url: &Url) -> Resource {
        let mime_type = self.mime_type(url);
        let charset = self.headers.iter().find(|(k, _)| k == "content-type").and_then(|(_, v)| crate::encoding::charset_param(v));
        Resource { url: self.url, mime_type, body: self.body, status: self.status, charset }
    }
}

const TAG: &str = "chrominos-record 1";

fn flag(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty() && v != "0")
}

/// Whether requests are answered without the network.
pub(crate) fn offline() -> bool {
    static OFFLINE: OnceLock<bool> = OnceLock::new();
    replay_dir().is_some() || *OFFLINE.get_or_init(|| flag("CHROMINOS_OFFLINE"))
}

/// Whether responses are replayed or recorded, whole, rather than only
/// taken from the network.
#[must_use]
pub fn active() -> bool {
    offline() || recording()
}

pub(crate) fn recording() -> bool {
    static RECORD: OnceLock<bool> = OnceLock::new();
    *RECORD.get_or_init(|| flag("CHROMINOS_RECORD"))
}

fn dir() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = std::env::var_os("CHROMINOS_RECORD_DIR").map(PathBuf::from).or_else(|| crate::disk::dir().map(|d| d.join("record")))?;
        std::fs::create_dir_all(&d).ok()?;
        Some(d)
    })
    .clone()
}

fn key(method: &str, url: &Url, body: Option<&[u8]>) -> String {
    let mut k = format!("{method} {url}");
    if let Some(b) = body.filter(|b| !b.is_empty()) {
        k.push_str(&format!(" #{:016x}", fnv(b)));
    }
    k
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn file_in(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{:016x}", fnv(key.as_bytes())))
}

/// Writes a response, when recording.
pub(crate) fn record(method: &str, url: &Url, body: Option<&[u8]>, res: &Recorded) {
    if !recording() || offline() {
        return;
    }
    if let Some(d) = dir() {
        write_to(&d, method, url, body, res);
    }
}

/// Writes a response into the recording in `dir`, replacing any entry for
/// the same method, URL and request body.
pub fn write_to(dir: &Path, method: &str, url: &Url, body: Option<&[u8]>, res: &Recorded) {
    let k = key(method, url, body);
    let path = file_in(dir, &k);
    if k.contains('\n') {
        return;
    }
    let mut head = format!("{TAG}\n{k}\n{}\n{}\n", res.url, res.status);
    for (n, v) in &res.headers {
        if !n.contains('\n') && !v.contains('\n') {
            head.push_str(&format!("{n}: {v}\n"));
        }
    }
    head.push('\n');
    let mut data = head.into_bytes();
    data.extend_from_slice(&res.body);
    let tmp = path.with_extension(format!("tmp{:?}", std::thread::current().id()).replace(|c: char| !c.is_ascii_alphanumeric(), ""));
    if std::fs::write(&tmp, &data).is_ok() && std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// The recorded answer in `dir` to a request, following recorded
/// redirects (a 303, and a 301 or 302 to a POST, turn into a GET, as
/// Fetch says); the final response carries the final URL.
#[must_use]
pub fn load_from(dir: &Path, method: &str, url: &Url, body: Option<&[u8]>) -> Option<Recorded> {
    let (mut method, mut url, mut body) = (method.to_owned(), url.clone(), body.map(<[u8]>::to_vec));
    for _ in 0..20 {
        let r = load_entry(dir, &method, &url, body.as_deref())?;
        let location = r.headers.iter().find(|(k, _)| k == "location").and_then(|(_, v)| url.join(v).ok());
        match location {
            Some(next) if matches!(r.status, 301 | 302 | 303 | 307 | 308) && r.body.is_empty() => {
                if r.status == 303 || (matches!(r.status, 301 | 302) && method == "POST") {
                    method = "GET".to_owned();
                    body = None;
                }
                url = next;
            }
            _ => return Some(r),
        }
    }
    None
}

/// The recorded response in `dir` to one request, without following a
/// recorded redirect.
#[must_use]
pub fn load_entry(dir: &Path, method: &str, url: &Url, body: Option<&[u8]>) -> Option<Recorded> {
    let k = key(method, url, body);
    std::fs::read(file_in(dir, &k)).ok().and_then(|d| parse(&d, |rk| rk == k)).or_else(|| {
        // Same method and URL, any body: the most recent recording.
        let prefix = format!("{} #", key(method, url, None));
        let mut files: Vec<_> =
            std::fs::read_dir(dir).ok()?.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
        files.sort_by_key(|f| std::cmp::Reverse(f.0));
        let data: Vec<Vec<u8>> = files.into_iter().filter_map(|(_, p)| std::fs::read(p).ok()).collect();
        data.iter().find_map(|d| parse(d, |rk| rk.starts_with(&prefix))).or_else(|| {
            // A request that is not a GET carries tokens of its own run in
            // its query: the most recent recording for the same path.
            let mut path = url.clone();
            path.set_query(None);
            let stem = key(method, &path, None);
            (method != "GET")
                .then(|| data.iter().find_map(|d| parse(d, |rk| rk.strip_prefix(&stem).is_some_and(|rest| rest.starts_with(['?', ' '])))))?
        })
    })
}

fn parse(data: &[u8], key_ok: impl Fn(&str) -> bool) -> Option<Recorded> {
    let split = data.windows(2).position(|w| w == b"\n\n")?;
    let head = std::str::from_utf8(&data[..split]).ok()?;
    let mut lines = head.lines();
    if lines.next()? != TAG || !key_ok(lines.next()?) {
        return None;
    }
    let url = Url::parse(lines.next()?).ok()?;
    let status = lines.next()?.parse().ok()?;
    let headers = lines.filter_map(|l| l.split_once(": ").map(|(a, b)| (a.to_owned(), b.to_owned()))).collect();
    Some(Recorded { url, status, headers, body: data[split + 2..].to_vec() })
}

/// The offline answer to a request: recorded, else (for GET) the disk
/// cache's entry even if expired.
pub(crate) fn replay(method: &str, url: &Url, body: Option<&[u8]>) -> Result<Recorded, NetError> {
    let only = replay_dir();
    if let Some(r) = only.clone().or_else(dir).and_then(|d| load_from(&d, method, url, body)) {
        return Ok(r);
    }
    if only.is_some() {
        MISSES.lock().unwrap_or_else(PoisonError::into_inner).push(format!("{method} {url}"));
        return Err(NetError::Http(format!("offline: {method} {url} was not recorded")));
    }
    if method == "GET"
        && let Some(res) = crate::disk::load_any(url.as_str())
    {
        let headers = vec![("content-type".to_owned(), res.mime_type.clone())];
        return Ok(Recorded { url: res.url, status: res.status, headers, body: res.body });
    }
    Err(NetError::Http(format!("offline: {method} {url} was not recorded")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_separate_methods_and_bodies() {
        let u = Url::parse("https://example.test/a").unwrap();
        assert_ne!(key("GET", &u, None), key("POST", &u, None));
        assert_ne!(key("POST", &u, Some(b"x")), key("POST", &u, Some(b"y")));
        assert_eq!(key("GET", &u, Some(b"")), key("GET", &u, None));
    }
}
