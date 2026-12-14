//! Navigations that become downloads (SRS FR-UI-21, ADR-0043). As in
//! Chrome, the decision is made when the response's headers arrive: a
//! `Content-Disposition: attachment`, or a type the browser does not show
//! (Chrome's `blink::IsSupportedMimeType`). The response, its body still
//! unread, is then handed to the browser's download manager by id instead
//! of becoming a page; the navigation fails with [`NetError::Download`].
//! Also: Chrome's file naming (`net::GenerateFileName`) and the request a
//! `<a download>` makes.

use crate::{NavigationContext, NetError, limiter, transport};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use url::Url;

/// A response being downloaded: what its headers said, and its body as it
/// arrives.
pub struct Incoming {
    /// The URL that answered (after redirects).
    pub url: Url,
    /// HTTP status.
    pub status: u16,
    /// The MIME type, lower-cased, without parameters.
    pub mime: String,
    /// `Content-Disposition`, if sent.
    pub disposition: Option<String>,
    /// `Content-Length`, if sent (the body's size when not encoded).
    pub total: Option<u64>,
    body: Body,
}

enum Body {
    /// From the network; the permit holds the connection slot.
    Live(transport::Open, #[allow(dead_code)] limiter::Permit),
    /// All of it at once (`data:` URLs, local files), until taken.
    Whole(Option<Vec<u8>>),
}

impl Incoming {
    /// The next piece of the body (blocking until there is one), `None` at
    /// its end.
    ///
    /// # Errors
    /// The connection failed mid-body.
    pub fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, NetError> {
        match &mut self.body {
            Body::Live(open, _) => open.chunk(),
            Body::Whole(b) => Ok(b.take()),
        }
    }

    /// The name Chrome would give the file (see [`file_name`]).
    #[must_use]
    pub fn file_name(&self) -> String {
        file_name(&self.url, self.disposition.as_deref(), &self.mime)
    }
}

fn pending() -> &'static Mutex<HashMap<u64, Incoming>> {
    static P: OnceLock<Mutex<HashMap<u64, Incoming>>> = OnceLock::new();
    P.get_or_init(Mutex::default)
}

/// Keeps a response for the download manager; its id.
fn stash(incoming: Incoming) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    pending().lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, incoming);
    id
}

/// The response [`NetError::Download`] named, once.
#[must_use]
pub fn take(id: u64) -> Option<Incoming> {
    pending().lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id)
}

/// Whether a navigation's response is downloaded rather than shown: an
/// attachment, or a type Chrome does not display.
#[must_use]
pub fn is_download(disposition: Option<&str>, mime: &str) -> bool {
    if disposition.and_then(|d| d.split(';').next()).is_some_and(|t| t.trim().eq_ignore_ascii_case("attachment")) {
        return true;
    }
    !shown(mime)
}

/// Types a navigation shows (Chrome's supported image, media and
/// non-image types; an unknown or missing type is sniffed, and shown).
fn shown(mime: &str) -> bool {
    let mime = mime.trim();
    if mime.is_empty() {
        return true;
    }
    if let Some(sub) = mime.strip_prefix("text/") {
        return !matches!(sub, "csv" | "calendar" | "vcard" | "x-vcard" | "directory" | "x-vcalendar");
    }
    mime.starts_with("image/")
        || mime.starts_with("audio/")
        || mime.starts_with("video/")
        || mime.ends_with("+xml")
        || mime.ends_with("+json")
        || matches!(
            mime,
            "application/pdf" | "application/json" | "application/javascript" | "application/x-javascript" | "application/ecmascript" | "application/xml" | "application/xhtml+xml" | "application/wasm" | "multipart/x-mixed-replace"
        )
}

/// Hands a navigation's response to the download manager if it is a
/// download: [`NetError::Download`] with its id; otherwise gives it back.
pub(crate) fn divert(url: Url, open: transport::Open, permit: limiter::Permit) -> Result<(transport::Open, limiter::Permit), NetError> {
    let mime = mime_of(open.header("content-type"), &url);
    let disposition = open.header("content-disposition").map(str::to_owned);
    if !(200..300).contains(&open.status) || !is_download(disposition.as_deref(), &mime) {
        return Ok((open, permit));
    }
    let total = open.header("content-encoding").is_none().then(|| open.header("content-length").and_then(|l| l.trim().parse().ok())).flatten();
    let status = open.status;
    Err(NetError::Download(stash(Incoming { url, status, mime, disposition, total, body: Body::Live(open, permit) })))
}

fn mime_of(content_type: Option<&str>, url: &Url) -> String {
    content_type.map_or_else(|| crate::mime_from_path(url.path()).to_owned(), |v| v.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
}

/// What a link with a `download` attribute fetches (HTML §4.6.5): `url`
/// as a download whatever its type, with the navigation's headers.
///
/// # Errors
/// The request failed, or the server answered with an error status.
pub fn start(url: &Url, nav: &NavigationContext) -> Result<Incoming, NetError> {
    match url.scheme() {
        "data" => {
            let r = crate::fetch_data_url(url)?;
            let total = Some(r.body.len() as u64);
            Ok(Incoming { url: url.clone(), status: 200, mime: r.mime_type, disposition: None, total, body: Body::Whole(Some(r.body)) })
        }
        "file" => {
            let path = url.to_file_path().map_err(|()| NetError::InvalidUrl(url.to_string()))?;
            let body = std::fs::read(&path).map_err(NetError::Io)?;
            let total = Some(body.len() as u64);
            Ok(Incoming { url: url.clone(), status: 200, mime: crate::mime_from_path(url.path()).to_owned(), disposition: None, total, body: Body::Whole(Some(body)) })
        }
        "http" | "https" => {
            let (final_url, open, permit) = crate::open_navigation(url, nav)?;
            if !(200..300).contains(&open.status) {
                return Err(NetError::Http(format!("HTTP {}", open.status)));
            }
            let mime = mime_of(open.header("content-type"), &final_url);
            let disposition = open.header("content-disposition").map(str::to_owned);
            let total = open.header("content-encoding").is_none().then(|| open.header("content-length").and_then(|l| l.trim().parse().ok())).flatten();
            Ok(Incoming { url: final_url, status: open.status, mime, disposition, total, body: Body::Live(open, permit) })
        }
        other => Err(NetError::UnsupportedScheme(other.to_owned())),
    }
}

/// Percent-decodes `s` when the bytes it gives are UTF-8.
fn percent_decoded(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(b) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

/// The file name a `Content-Disposition` gives: `filename*` (RFC 6266
/// §4.3, `UTF-8''…` percent-encoded) before `filename`.
fn disposition_name(disposition: &str) -> Option<String> {
    let mut plain = None;
    let mut extended = None;
    for param in disposition.split(';').skip(1) {
        let Some((k, v)) = param.split_once('=') else { continue };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        let unquoted = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).map_or_else(|| v.to_owned(), |v| v.replace("\\\"", "\"").replace("\\\\", "\\"));
        match k.as_str() {
            "filename*" => {
                if let Some((charset, rest)) = unquoted.split_once('\'')
                    && let Some((_, value)) = rest.split_once('\'')
                    && (charset.eq_ignore_ascii_case("utf-8") || charset.eq_ignore_ascii_case("iso-8859-1"))
                {
                    extended = Some(percent_decoded(value));
                }
            }
            "filename" => plain = Some(percent_decoded(&unquoted)),
            _ => {}
        }
    }
    extended.or(plain).filter(|n| !n.trim().is_empty())
}

/// The extension Chrome adds to a name without one, for `mime`.
fn extension_for(mime: &str) -> Option<&'static str> {
    Some(match mime {
        "application/zip" => "zip",
        "application/pdf" => "pdf",
        "application/json" => "json",
        "application/gzip" | "application/x-gzip" => "gz",
        "text/plain" => "txt",
        "text/html" => "html",
        "text/csv" => "csv",
        "text/css" => "css",
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "video/mp4" => "mp4",
        "audio/mpeg" => "mp3",
        _ => return None,
    })
}

/// The name Chrome gives a downloaded file (`net::GenerateFileName`):
/// the `Content-Disposition` name, else the URL's last path segment
/// (percent-decoded), else `download`; characters a file name cannot hold
/// become `_`, a leading dot too (no hidden files); a name without an
/// extension gets the one for its type.
#[must_use]
pub fn file_name(url: &Url, disposition: Option<&str>, mime: &str) -> String {
    let from_url = || {
        url.path_segments().and_then(|mut s| s.next_back().map(percent_decoded)).filter(|n| !n.is_empty())
    };
    let raw = disposition.and_then(disposition_name).or_else(from_url).unwrap_or_else(|| "download".to_owned());
    // A path in the name keeps only its last part.
    let raw = raw.rsplit(['/', '\\']).next().unwrap_or("").to_owned();
    let mut name: String = raw.chars().map(|c| if c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c }).collect();
    name = name.trim().trim_end_matches('.').to_owned();
    if name.starts_with('.') {
        name.replace_range(..1, "_");
    }
    if name.is_empty() {
        name = "download".to_owned();
    }
    if !name.contains('.')
        && let Some(ext) = extension_for(mime)
    {
        name = format!("{name}.{ext}");
    }
    name
}

/// A path for `name` in `dir` that neither a file nor a download in
/// progress (`.crdownload`) has: `name`, then `name (1).ext`, … as
/// Chrome numbers them.
#[must_use]
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let taken = |p: &Path| p.exists() || p.with_file_name(format!("{}.crdownload", p.file_name().unwrap_or_default().to_string_lossy())).exists();
    let first = dir.join(name);
    if !taken(&first) {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (1..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !taken(p)).unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn what_is_downloaded() {
        assert!(is_download(Some("attachment; filename=a.txt"), "text/plain"));
        assert!(is_download(Some("Attachment"), "text/html"));
        assert!(!is_download(Some("inline"), "text/html"));
        assert!(is_download(None, "application/zip"));
        assert!(is_download(None, "application/octet-stream"));
        assert!(is_download(None, "text/csv"));
        for shown in ["text/html", "text/plain", "image/png", "video/mp4", "application/pdf", "application/json", "image/svg+xml", ""] {
            assert!(!is_download(None, shown), "{shown}");
        }
    }

    /// Names as Chrome gives them (`net::GenerateFileName`).
    #[test]
    fn file_names_as_chrome_gives_them() {
        let url = u("https://example.test/files/report%202026.zip?x=1");
        assert_eq!(file_name(&url, None, "application/zip"), "report 2026.zip");
        assert_eq!(file_name(&url, Some("attachment; filename=\"q3.zip\""), "application/zip"), "q3.zip");
        assert_eq!(file_name(&url, Some("attachment; filename=\"a.zip\"; filename*=UTF-8''%E2%82%AC%20rates.zip"), "application/zip"), "€ rates.zip");
        assert_eq!(file_name(&url, Some("attachment; filename=\"../../etc/passwd\""), "text/plain"), "passwd.txt");
        assert_eq!(file_name(&url, Some("attachment; filename=\".bashrc\""), ""), "_bashrc");
        assert_eq!(file_name(&url, Some("attachment; filename=\"a:b?.txt\""), ""), "a_b_.txt");
        assert_eq!(file_name(&u("https://example.test/"), None, "application/octet-stream"), "download");
        assert_eq!(file_name(&u("https://example.test/get"), None, "application/pdf"), "get.pdf");
    }

    #[test]
    fn taken_names_are_numbered() {
        let dir = std::env::temp_dir().join(format!("chrominos-dl-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(unique_path(&dir, "a.zip"), dir.join("a.zip"));
        std::fs::write(dir.join("a.zip"), b"").unwrap();
        std::fs::write(dir.join("a (1).zip.crdownload"), b"").unwrap();
        assert_eq!(unique_path(&dir, "a.zip"), dir.join("a (2).zip"));
        std::fs::write(dir.join("README"), b"").unwrap();
        assert_eq!(unique_path(&dir, "README"), dir.join("README (1)"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
