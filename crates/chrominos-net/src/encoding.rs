//! Character encodings of fetched text (WHATWG Encoding; HTML §13.2.3
//! "determining the character encoding"; CSS Syntax §3.2): Blink's
//! `TextResourceDecoder`, without its statistical detector.

use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};

/// The `charset` parameter of a `Content-Type` value, if any.
#[must_use]
pub fn charset_param(content_type: &str) -> Option<String> {
    content_type.split(';').skip(1).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        k.trim().eq_ignore_ascii_case("charset").then(|| v.trim().trim_matches(['"', '\'']).to_ascii_lowercase()).filter(|v| !v.is_empty())
    })
}

/// The encoding to decode a body with: its byte-order mark, else the
/// transport's `charset`, else (HTML) a `<meta>` in the first 1024 bytes
/// or (CSS) an `@charset` rule, else UTF-8.
#[must_use]
pub fn sniff(body: &[u8], mime: &str, charset: Option<&str>) -> &'static Encoding {
    if let Some((enc, _)) = Encoding::for_bom(body) {
        return enc;
    }
    if let Some(enc) = charset.and_then(|c| Encoding::for_label(c.as_bytes())) {
        return enc;
    }
    let found = match mime {
        "text/html" | "application/xhtml+xml" | "" => prescan(&body[..body.len().min(1024)]),
        "text/css" => css_charset(body),
        _ => None,
    };
    found.unwrap_or(UTF_8)
}

/// Decodes `body` (see [`sniff`]); malformed sequences become U+FFFD.
#[must_use]
pub fn decode(body: &[u8], mime: &str, charset: Option<&str>) -> String {
    let (text, _, _) = sniff(body, mime, charset).decode(body);
    text.into_owned()
}

/// A label found in a document: UTF-16 there means UTF-8 (HTML
/// §13.2.3.2 step 9 "get an encoding" note), `x-user-defined` windows-1252.
fn from_document(label: &[u8]) -> Option<&'static Encoding> {
    let enc = Encoding::for_label(label)?;
    Some(if enc == encoding_rs::UTF_16BE || enc == encoding_rs::UTF_16LE {
        UTF_8
    } else if enc == encoding_rs::X_USER_DEFINED {
        WINDOWS_1252
    } else {
        enc
    })
}

/// HTML §13.2.3.2 "prescan a byte stream", simplified: comments are
/// skipped and each `<meta>` is read for `charset` or for `http-equiv=
/// content-type` with a `content` holding `charset=`.
fn prescan(bytes: &[u8]) -> Option<&'static Encoding> {
    let lower = bytes.to_ascii_lowercase();
    let mut i = 0;
    while i < lower.len() {
        if lower[i..].starts_with(b"<!--") {
            i = find(&lower, i + 4, b"-->").map_or(lower.len(), |e| e + 3);
            continue;
        }
        if lower[i..].starts_with(b"<meta") && lower.get(i + 5).is_some_and(|c| c.is_ascii_whitespace() || *c == b'/') {
            let end = find(&lower, i, b">").unwrap_or(lower.len());
            let attrs = attributes(&lower[i + 5..end], &bytes[i + 5..end]);
            let get = |name: &[u8]| attrs.iter().find(|(k, _)| k.as_slice() == name).map(|(_, v)| v.as_slice());
            if let Some(enc) = get(b"charset").and_then(|v| from_document(v.trim_ascii())) {
                return Some(enc);
            }
            if get(b"http-equiv").is_some_and(|v| v.trim_ascii().eq_ignore_ascii_case(b"content-type"))
                && let Some(enc) = get(b"content").and_then(charset_in_content).and_then(from_document)
            {
                return Some(enc);
            }
            i = end;
            continue;
        }
        i += 1;
    }
    None
}

fn find(hay: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    hay.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

/// `name=value` pairs of a tag's attribute text (names lower-cased,
/// values as written).
fn attributes(lower: &[u8], raw: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut out = Vec::new();
    let mut i = 0;
    let n = lower.len();
    while i < n {
        while i < n && (lower[i].is_ascii_whitespace() || lower[i] == b'/') {
            i += 1;
        }
        let start = i;
        while i < n && !lower[i].is_ascii_whitespace() && !matches!(lower[i], b'=' | b'/') {
            i += 1;
        }
        let name = lower[start..i].to_vec();
        while i < n && lower[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = Vec::new();
        if i < n && lower[i] == b'=' {
            i += 1;
            while i < n && lower[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < n && matches!(lower[i], b'"' | b'\'') {
                let q = lower[i];
                let s = i + 1;
                i = s;
                while i < n && lower[i] != q {
                    i += 1;
                }
                value = raw[s..i].to_vec();
                i += 1;
            } else {
                let s = i;
                while i < n && !lower[i].is_ascii_whitespace() {
                    i += 1;
                }
                value = raw[s..i].to_vec();
            }
        }
        if !name.is_empty() {
            out.push((name, value));
        }
        if start == i {
            i += 1;
        }
    }
    out
}

/// HTML §2.6.4 "extracting a character encoding from a meta element".
fn charset_in_content(content: &[u8]) -> Option<&[u8]> {
    let lower = content.to_ascii_lowercase();
    let at = find(&lower, 0, b"charset")? + 7;
    let rest = content[at..].trim_ascii_start().strip_prefix(b"=")?.trim_ascii_start();
    let (q, rest) = match rest.first() {
        Some(&q @ (b'"' | b'\'')) => (Some(q), &rest[1..]),
        _ => (None, rest),
    };
    let end = rest.iter().position(|&c| q.map_or(c.is_ascii_whitespace() || c == b';', |q| c == q)).unwrap_or(rest.len());
    Some(&rest[..end])
}

/// CSS Syntax §3.2: an `@charset "label";` at the very start.
fn css_charset(body: &[u8]) -> Option<&'static Encoding> {
    let rest = body.strip_prefix(b"@charset \"")?;
    let end = rest.iter().take(64).position(|&c| c == b'"')?;
    rest[end + 1..].starts_with(b";").then(|| from_document(&rest[..end])).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_transport_charset_wins_over_meta() {
        // Taobao's "My Taobao": `charset=GBK` in the header, a stray
        // `<meta charset="utf-8">` in the page. Chrome decodes GBK.
        let (gbk, _, _) = encoding_rs::GBK.encode("<meta charset=\"utf-8\"><p>我的淘宝</p>");
        assert_eq!(decode(&gbk, "text/html", Some("gbk")), "<meta charset=\"utf-8\"><p>我的淘宝</p>");
        assert_eq!(sniff(&gbk, "text/html", None), UTF_8);
    }

    #[test]
    fn meta_declarations_are_found() {
        let (gbk, _, _) = encoding_rs::GBK
            .encode("<!-- <meta charset=big5> --><head><meta http-equiv='Content-Type' content='text/html; charset=gb2312'><p>淘宝");
        assert_eq!(
            decode(&gbk, "text/html", None),
            "<!-- <meta charset=big5> --><head><meta http-equiv='Content-Type' content='text/html; charset=gb2312'><p>淘宝"
        );
        assert_eq!(sniff(b"<meta charset=\"shift_jis\">", "text/html", None), encoding_rs::SHIFT_JIS);
        assert_eq!(sniff(b"<meta charset=utf-16>", "text/html", None), UTF_8);
        assert_eq!(sniff(b"<metacharset=gbk>", "text/html", None), UTF_8);
        // The BOM wins over everything.
        assert_eq!(sniff(b"\xEF\xBB\xBF<meta charset=gbk>", "text/html", Some("gbk")), UTF_8);
        assert_eq!(charset_param("text/html;charset=GBK"), Some("gbk".into()));
        assert_eq!(charset_param("text/html; Charset=\"utf-8\""), Some("utf-8".into()));
        assert_eq!(charset_param("text/html"), None);
    }

    #[test]
    fn css_charset_rules_apply() {
        let (gbk, _, _) = encoding_rs::GBK.encode("@charset \"gbk\";a::after{content:'淘'}");
        assert_eq!(decode(&gbk, "text/css", None), "@charset \"gbk\";a::after{content:'淘'}");
        assert_eq!(sniff(b"@charset 'gbk';", "text/css", None), UTF_8);
    }
}
