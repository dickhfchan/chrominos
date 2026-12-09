//! The preload scanner (SRS NFR-PERF-3): as soon as the HTML is parsed,
//! start fetching the subresources the document names (stylesheets with
//! their `@import`s and web fonts, images, scripts) so they download while
//! scripts run, instead of after them. Blink's `HTMLPreloadScanner` does
//! the same from the token stream.
//!
//! Requests go through [`chrominos_net::preload`]: the loaders that run
//! later (`collect_stylesheets`, `load_images`, the script runner, the font
//! loader) find each response ready, or join the download in flight.

use crate::fonts;
use chrominos_css::{CssRule, Stylesheet, media::MediaEnvironment};
use chrominos_dom::Document;
use chrominos_net::Priority;
use url::Url;

/// Starts background fetches for `doc`'s subresources.
pub(crate) fn scan(doc: &Document, base: Option<&Url>, env: MediaEnvironment) {
    let base = crate::doc_base(doc, base);
    let base = base.as_ref();
    let resolve = |href: &str| match base {
        Some(b) => b.join(href.trim()).ok(),
        None => Url::parse(href.trim()).ok(),
    };
    for n in doc.descendants(doc.root()) {
        let Some(el) = doc.node(n).as_element() else { continue };
        let rel_has = |token: &str| el.attr("rel").is_some_and(|r| r.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case(token)));
        match el.local_name.as_str() {
            "link" if rel_has("stylesheet") => {
                if let Some(url) = el.attr("href").and_then(resolve) {
                    preload_stylesheet(url, env, 0);
                }
            }
            "link" if rel_has("preload") => {
                if let Some(url) = el.attr("href").and_then(resolve) {
                    let priority = match el.attr("as") {
                        Some("style") => Priority::Highest,
                        Some("image") => Priority::Low,
                        _ => Priority::Medium,
                    };
                    chrominos_net::preload(&url, priority);
                }
            }
            tag @ ("img" | "script") => {
                if let Some(url) = el.attr("src").filter(|s| !s.trim().is_empty()).and_then(resolve) {
                    chrominos_net::preload(&url, if tag == "img" { Priority::Low } else { Priority::Medium });
                }
            }
            "style" => {
                // Inline sheets name imports and fonts too.
                let mut sheet = Stylesheet::parse(&doc.text_content(n));
                fonts::absolutize_font_urls(&mut sheet, base);
                preload_sheet_dependencies(&sheet, base, env, 0);
            }
            _ => {}
        }
    }
}

/// Fetches a stylesheet in the background, then preloads what it names.
fn preload_stylesheet(url: Url, env: MediaEnvironment, depth: u8) {
    chrominos_net::preload_then(&url, Priority::Highest, move |res| {
        let mut sheet = Stylesheet::parse(&res.text());
        fonts::absolutize_font_urls(&mut sheet, Some(&res.url));
        preload_sheet_dependencies(&sheet, Some(&res.url), env, depth);
    });
}

fn preload_sheet_dependencies(sheet: &Stylesheet, base: Option<&Url>, env: MediaEnvironment, depth: u8) {
    for font in fonts::font_urls(sheet, &env) {
        if let Ok(url) = Url::parse(&font) {
            chrominos_net::preload(&url, Priority::Medium);
        }
    }
    // The same import depth limit as the real loader (`push_with_imports`).
    if depth < 4 {
        for rule in &sheet.rules {
            if let CssRule::Import { url, .. } = rule
                && let Some(u) = base.map_or_else(|| Url::parse(url).ok(), |b| b.join(url).ok())
            {
                preload_stylesheet(u, env, depth + 1);
            }
        }
    }
}
