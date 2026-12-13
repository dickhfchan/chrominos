//! "Save page" (⌘S in the shell): the document as it is now, after its
//! scripts, written as a self-contained HTML file for offline debugging
//! (TESTING §4). Rendering it needs no network, so it can be compared with
//! Chrome rendering the same file.
//!
//! * Scripts, `<noscript>`, `<base>` and links other than stylesheets are
//!   left out: the saved page shows the DOM the scripts built and must not
//!   run them again.
//! * Linked stylesheets are inlined from the HTTP cache (`@import`ed ones
//!   too); `url(…)` references in styles and the sources of images are
//!   written next to the page when the cache holds them, and replaced by
//!   nothing otherwise. Nothing is fetched.
//! * Frames are left empty (`src` removed).

use crate::Page;
use chrominos_dom::{Document, NodeData, NodeId};
use chrominos_net::Url;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Writes `page` to `dir/page.html` and the resources it uses to
/// `dir/res/`. Returns the page's path.
///
/// # Errors
/// Creating the directory or writing a file failed.
pub fn save_page(page: &Page, dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir.join("res"))?;
    let mut saver = Saver { dir: dir.to_owned(), files: HashMap::new(), base: page.url().cloned() };
    let doc = page.document();
    // A byte order mark: the file is UTF-8 whatever the page declared
    // (a page served with a `charset` header has no `<meta charset>`).
    let mut out = String::from("\u{feff}<!DOCTYPE html>\n");
    if let Some(u) = &saver.base {
        let _ = writeln!(out, "<!-- saved by Chrominos from {u} -->");
    }
    if let Some(root) = doc.document_element() {
        saver.node(doc, root, &mut out);
    }
    let path = dir.join("page.html");
    std::fs::write(&path, out)?;
    Ok(path)
}

struct Saver {
    dir: PathBuf,
    /// Saved resources by absolute URL: their path relative to the page.
    files: HashMap<String, Option<String>>,
    base: Option<Url>,
}

const RAW_TEXT: [&str; 4] = ["style", "xmp", "noembed", "noframes"];

impl Saver {
    fn node(&mut self, doc: &Document, n: NodeId, out: &mut String) {
        match &doc.node(n).data {
            NodeData::Element(e) => {
                let name = e.local_name.as_str();
                let rel = e.attr("rel").unwrap_or("").to_ascii_lowercase();
                match name {
                    "script" | "noscript" | "base" | "template" => return,
                    "link" if rel.split_ascii_whitespace().any(|r| r == "stylesheet") => {
                        if let Some(url) = e.attr("href").and_then(|h| self.resolve(None, h)) {
                            let css = self.sheet(&url, 0);
                            let media = e.attr("media").map(|m| format!(" media=\"{}\"", escape_attr(m))).unwrap_or_default();
                            let _ = write!(out, "<style{media}>/* {url} */\n{}</style>", css.replace("</style", "<\\/style"));
                        }
                        return;
                    }
                    "link" | "source" => return,
                    _ => {}
                }
                let _ = write!(out, "<{name}");
                for a in &e.attributes {
                    let value = match (name, a.name.as_str()) {
                        ("img" | "input", "src") => self.resource(None, &a.value).unwrap_or_default(),
                        ("img", "srcset" | "sizes") | ("iframe" | "frame" | "embed", "src") | ("object", "data") | ("video", "poster") => {
                            continue;
                        }
                        (_, "style") => self.css_urls(None, &a.value),
                        _ => a.value.clone(),
                    };
                    let _ = write!(out, " {}=\"{}\"", a.name, escape_attr(&value));
                }
                out.push('>');
                if chrominos_html::VOID_ELEMENTS.contains(&name) {
                    return;
                }
                let raw = RAW_TEXT.contains(&name);
                for c in doc.children(n).collect::<Vec<_>>() {
                    match &doc.node(c).data {
                        NodeData::Text(t) if name == "style" => {
                            let css = self.css_urls(None, t);
                            out.push_str(&css.replace("</style", "<\\/style"));
                        }
                        NodeData::Text(t) if raw => out.push_str(t),
                        _ => self.node(doc, c, out),
                    }
                }
                let _ = write!(out, "</{name}>");
            }
            NodeData::Text(t) => {
                out.push_str(&t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\u{a0}', "&nbsp;"))
            }
            NodeData::Comment(_) | NodeData::Doctype { .. } | NodeData::Document => {}
        }
    }

    fn resolve(&self, base: Option<&Url>, href: &str) -> Option<Url> {
        let href = href.trim();
        match base.or(self.base.as_ref()) {
            Some(b) => b.join(href).ok(),
            None => Url::parse(href).ok(),
        }
    }

    /// A stylesheet's text from the cache, its `@import`s inlined and its
    /// `url(…)`s saved.
    fn sheet(&mut self, url: &Url, depth: u32) -> String {
        let Some(res) = chrominos_net::stored(url) else { return format!("/* not in the cache: {url} */\n") };
        let text = String::from_utf8_lossy(&res.body).into_owned();
        let mut out = String::new();
        let mut rest = text.as_str();
        // `@import url(…);` / `@import "…";` at the top level.
        while let Some(i) = rest.find("@import") {
            out.push_str(&self.css_urls(Some(url), &rest[..i]));
            let tail = &rest[i..];
            let end = tail.find(';').map_or(tail.len(), |e| e + 1);
            let stmt = &tail[..end];
            let target = stmt
                .split(['"', '\''])
                .nth(1)
                .or_else(|| stmt.split_once("url(").map(|(_, r)| r.split(')').next().unwrap_or("").trim_matches(['"', '\'', ' '])));
            if depth < 4
                && let Some(t) = target.and_then(|t| self.resolve(Some(url), t))
            {
                let inner = self.sheet(&t, depth + 1);
                out.push_str(&inner);
            }
            rest = &tail[end..];
        }
        out.push_str(&self.css_urls(Some(url), rest));
        out
    }

    /// `css` with each `url(…)` pointing at a saved copy, or at nothing.
    fn css_urls(&mut self, base: Option<&Url>, css: &str) -> String {
        let mut out = String::with_capacity(css.len());
        let mut rest = css;
        while let Some(i) = rest.find("url(") {
            out.push_str(&rest[..i + 4]);
            let tail = &rest[i + 4..];
            let Some(end) = tail.find(')') else {
                out.push_str(tail);
                return out;
            };
            let raw = tail[..end].trim().trim_matches(['"', '\'']);
            let local = if raw.starts_with("data:") || raw.starts_with('#') { Some(raw.to_owned()) } else { self.resource(base, raw) };
            let _ = write!(out, "\"{}\"", local.unwrap_or_default().replace('"', "%22"));
            rest = &tail[end..];
        }
        out.push_str(rest);
        out
    }

    /// The saved copy of the resource at `href`, relative to the page, if
    /// the cache holds it. `data:` URLs are kept as they are.
    fn resource(&mut self, base: Option<&Url>, href: &str) -> Option<String> {
        if href.trim_start().starts_with("data:") {
            return Some(href.to_owned());
        }
        let url = self.resolve(base, href)?;
        if let Some(known) = self.files.get(url.as_str()) {
            return known.clone();
        }
        let saved = chrominos_net::stored(&url).and_then(|res| {
            let ext = match res.mime_type.as_str() {
                "image/png" => "png",
                "image/jpeg" => "jpg",
                "image/gif" => "gif",
                "image/webp" => "webp",
                "image/svg+xml" => "svg",
                "image/avif" => "avif",
                "font/woff2" => "woff2",
                "font/woff" => "woff",
                "font/ttf" => "ttf",
                "text/css" => "css",
                _ => "bin",
            };
            let name = format!("res/{}.{ext}", self.files.len());
            std::fs::write(self.dir.join(&name), &res.body).ok()?;
            Some(name)
        });
        self.files.insert(url.to_string(), saved.clone());
        saved
    }
}

fn escape_attr(v: &str) -> String {
    v.replace('&', "&amp;").replace('"', "&quot;").replace('\u{a0}', "&nbsp;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Viewport;

    #[test]
    fn saved_pages_keep_the_dom_without_scripts_or_fetches() {
        let html = "<!doctype html><head><base href=x><link rel=preload href=a.js><style>p{background:url(missing.png)}</style></head>\
                    <body><p style=\"background:url(data:image/png;base64,AA==)\">a &amp; b</p><script>document.body.append('added')</script>\
                    <noscript>no</noscript><iframe src=f.html></iframe><img src=i.png srcset=\"j.png 2x\" width=3></body>";
        let page = Page::from_html(html, None, Viewport::new(800, 600));
        let dir = std::env::temp_dir().join(format!("chrominos-save-test-{}", std::process::id()));
        let path = save_page(&page, &dir).unwrap();
        let saved = std::fs::read_to_string(path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(saved.contains("<p style=\"background:url(&quot;data:image/png;base64,AA==&quot;)\">a &amp; b</p>"), "{saved}");
        assert!(saved.contains("added"), "the DOM after scripts: {saved}");
        for gone in ["<script", "<noscript", "<base", "<link", "f.html", "srcset", "missing.png", "i.png"] {
            assert!(!saved.contains(gone), "{gone} in {saved}");
        }
        assert!(saved.contains("<img src=\"\" width=\"3\">") && saved.contains("url(\"\")"), "{saved}");
    }
}
