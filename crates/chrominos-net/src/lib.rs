//! # chrominos-net
//!
//! Resource loading — a minimal stand-in for Chromium's network service.
//!
//! Supports `file:`, `data:` (base64 and percent-encoded), `about:blank`,
//! and `http:`/`https:` (blocking, via [`ureq`] with rustls). Also provides
//! omnibox-style input fixing ([`fixup_url`]).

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
}

impl Resource {
    /// The body decoded as UTF-8 (lossily; charset sniffing is a TODO).
    #[must_use]
    pub fn text(&self) -> String {
        let bytes = self.body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&self.body);
        String::from_utf8_lossy(bytes).into_owned()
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
fn mime_from_path(path: &str) -> &'static str {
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

/// Fetches `url`.
///
/// # Errors
/// See [`NetError`].
pub fn fetch(url: &Url) -> Result<Resource, NetError> {
    match url.scheme() {
        "file" => {
            let path = url.to_file_path().map_err(|()| NetError::InvalidUrl(url.to_string()))?;
            let body = std::fs::read(&path).map_err(NetError::Io)?;
            Ok(Resource { url: url.clone(), mime_type: mime_from_path(url.path()).to_owned(), body })
        }
        "data" => fetch_data_url(url),
        "about" => Ok(Resource { url: url.clone(), mime_type: "text/html".into(), body: Vec::new() }),
        "http" | "https" => fetch_http(url),
        other => Err(NetError::UnsupportedScheme(other.to_owned())),
    }
}

fn fetch_http(url: &Url) -> Result<Resource, NetError> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent("Mozilla/5.0 (Macintosh) Chrominos/0.1")
        .http_status_as_error(false)
        .build()
        .into();
    let mut resp = agent.get(url.as_str()).call().map_err(|e| NetError::Http(e.to_string()))?;
    let mime_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map_or_else(|| mime_from_path(url.path()).to_owned(), |v| v.split(';').next().unwrap_or("").trim().to_ascii_lowercase());
    let body = resp.body_mut().with_config().limit(64 * 1024 * 1024).read_to_vec().map_err(|e| NetError::Http(e.to_string()))?;
    Ok(Resource { url: url.clone(), mime_type, body })
}

fn fetch_data_url(url: &Url) -> Result<Resource, NetError> {
    let s = url.as_str().strip_prefix("data:").ok_or(NetError::BadDataUrl)?;
    let (meta, payload) = s.split_once(',').ok_or(NetError::BadDataUrl)?;
    let is_base64 = meta.ends_with(";base64");
    let mime = meta.trim_end_matches(";base64").split(';').next().unwrap_or("");
    let mime = if mime.is_empty() { "text/plain" } else { mime }.to_ascii_lowercase();
    let decoded = percent_decode(payload);
    let body = if is_base64 { base64_decode(&decoded).ok_or(NetError::BadDataUrl)? } else { decoded };
    Ok(Resource { url: url.clone(), mime_type: mime, body })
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
