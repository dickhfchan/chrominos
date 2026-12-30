//! `@font-face` loading (FR-CSS-12): Blink's `FontFaceSet` /
//! `RemoteFontFaceSource`, simplified to "load everything before first
//! layout", which is what Chrome's screenshots show once fonts settle, and
//! again whenever scripts change the stylesheets' `@font-face` rules
//! ([`faces_key`]).

use chrominos_css::{CssRule, FontFaceSource, MediaEnvironment, MediaQueryList, Stylesheet};
use chrominos_net::Url;
use chrominos_text::webfont::supports_format_hint;
use chrominos_text::{FaceId, FontContext, WebFonts};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Rewrites the `src` URLs of a stylesheet's `@font-face` rules to absolute
/// URLs: they resolve against the stylesheet's URL (CSS Values 4 §4.5),
/// which a parsed [`Stylesheet`] does not keep.
pub(crate) fn absolutize_font_urls(sheet: &mut Stylesheet, base: Option<&Url>) {
    fn walk(rules: &mut [CssRule], base: Option<&Url>) {
        for rule in rules {
            match rule {
                CssRule::FontFace(f) => {
                    for src in &mut f.sources {
                        if let FontFaceSource::Url { url, .. } = src {
                            let abs = match base {
                                Some(b) => b.join(url).ok(),
                                None => Url::parse(url).ok(),
                            };
                            *url = abs.map(String::from).unwrap_or_default();
                        }
                    }
                }
                CssRule::Media { rules, .. } => walk(rules, base),
                _ => {}
            }
        }
    }
    walk(&mut sheet.rules, base);
}

/// Rewrites `url()` images in a stylesheet's declarations
/// (`background-image`, `mask-image` and their shorthands) to absolute
/// URLs, like [`absolutize_font_urls`].
pub(crate) fn absolutize_image_urls(sheet: &mut Stylesheet, base: Option<&Url>) {
    use chrominos_css::background::BgImage;
    use chrominos_css::properties::{DeclaredValue, PropertyValue};
    fn walk(rules: &mut [CssRule], base: &Url) {
        for rule in rules {
            match rule {
                CssRule::Style(s) => {
                    for d in &mut s.declarations {
                        if let DeclaredValue::Value(PropertyValue::BackgroundImages(imgs)) = &mut d.value {
                            for img in imgs {
                                if let BgImage::Url(u) = img
                                    && let Ok(abs) = base.join(u)
                                {
                                    *u = abs.into();
                                }
                            }
                        }
                    }
                }
                CssRule::Media { rules, .. } => walk(rules, base),
                _ => {}
            }
        }
    }
    if let Some(base) = base {
        walk(&mut sheet.rules, base);
    }
}

/// Whether a source is worth downloading: a supported `format()` hint, or
/// no hint and a URL that does not name a format we cannot decode.
fn worth_fetching(url: &str, format: Option<&str>) -> bool {
    if url.is_empty() {
        return false;
    }
    match format {
        Some(f) => supports_format_hint(f),
        None => {
            let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
            !(path.ends_with(".eot") || path.ends_with(".svg"))
        }
    }
}

/// Downloads and loads one font URL, caching the outcome for the process.
fn load_url(url: &str) -> Option<FaceId> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<FaceId>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Mutex::default);
    if let Some(hit) = cache.lock().ok()?.get(url) {
        return *hit;
    }
    let face =
        Url::parse(url).ok().and_then(|u| chrominos_net::fetch(&u).ok()).and_then(|res| FontContext::global().load_web_font(&res.body));
    if let Ok(mut c) = cache.lock() {
        c.insert(url.to_owned(), face);
    }
    if std::env::var_os("CHROMINOS_NAV_LOG").is_some() {
        eprintln!("[nav] web font for rendering: {} {}", url.split(['?', '#']).next().unwrap_or(""), if face.is_some() { "loaded" } else { "failed" });
    }
    chrominos_text::webfont::note_source(url, face.is_some());
    face
}

/// A fingerprint of the `@font-face` rules of `sheets` whose media match
/// (family and `url()` sources, in order): it changes when a stylesheet
/// scripts added, or a style text they changed, brings faces or takes
/// them away.
pub(crate) fn faces_key(sheets: &[std::sync::Arc<Stylesheet>], env: &MediaEnvironment) -> u64 {
    use std::hash::{Hash, Hasher};
    let media = |q: &MediaQueryList| q.matches(env);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for rule in sheets.iter().flat_map(|s| s.font_faces(&media)) {
        rule.family.hash(&mut h);
        for src in &rule.sources {
            if let FontFaceSource::Url { url, .. } = src {
                url.hash(&mut h);
            }
        }
    }
    h.finish()
}

/// Loads every `@font-face` rule that applies, fetching rules in parallel;
/// within a rule the first source that loads wins (CSS Fonts 4 §4.3).
/// The URL [`load_web_fonts`] would fetch for each `@font-face` rule of
/// `sheet` whose media matches (its first supported `url()` source).
pub(crate) fn font_urls(sheet: &Stylesheet, env: &MediaEnvironment) -> Vec<String> {
    let media = |q: &MediaQueryList| q.matches(env);
    sheet
        .font_faces(&media)
        .into_iter()
        // Before the document's text is known: the Latin faces.
        .filter(|rule| rule.covers('a'))
        .filter_map(|rule| {
            rule.sources.iter().find_map(|src| match src {
                FontFaceSource::Url { url, format } if worth_fetching(url, format.as_deref()) => Some(url.clone()),
                _ => None,
            })
        })
        .collect()
}

///
/// A rule with a `unicode-range` is fetched only if the document has text
/// in that range, as in Chrome (CSS Fonts 4 §4.5: Google Fonts splits a
/// family into some thirty such faces); the Latin faces always are, for
/// the text scripts add later. Which face of a family draws a character
/// is not decided by range yet: the last matching rule draws what it has
/// glyphs for, system fonts the rest.
pub(crate) fn load_web_fonts(sheets: &[std::sync::Arc<Stylesheet>], env: &MediaEnvironment, doc: &chrominos_dom::Document) -> WebFonts {
    let media = |q: &MediaQueryList| q.matches(env);
    let mut used: std::collections::HashSet<char> = std::collections::HashSet::from(['a']);
    for n in doc.descendants(doc.root()) {
        if let Some(t) = doc.node(n).as_text() {
            used.extend(t.chars());
        }
    }
    let rules: Vec<_> = sheets
        .iter()
        .flat_map(|s| s.font_faces(&media))
        .filter(|r| r.unicode_range.is_empty() || used.iter().any(|&c| r.covers(c)))
        .collect();
    let faces: Vec<Option<FaceId>> = std::thread::scope(|scope| {
        let handles: Vec<_> = rules
            .iter()
            .map(|rule| {
                scope.spawn(move || {
                    rule.sources.iter().find_map(|src| match src {
                        FontFaceSource::Url { url, format } if worth_fetching(url, format.as_deref()) => load_url(url),
                        _ => None, // `local()` is not supported yet
                    })
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().ok().flatten()).collect()
    });
    let mut set = WebFonts::new();
    for (rule, face) in rules.iter().zip(faces) {
        if let Some(face) = face {
            set.add(&rule.family, face, rule.weight, rule.italic);
        }
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_unsupported_sources() {
        assert!(worth_fetching("https://x/a.woff?t=1#", Some("woff")));
        assert!(worth_fetching("https://x/a.ttf", None));
        assert!(!worth_fetching("https://x/a.eot?#iefix", Some("embedded-opentype")));
        assert!(worth_fetching("https://x/a.woff2", Some("woff2")));
        assert!(!worth_fetching("https://x/a.eot", None));
        assert!(!worth_fetching("", None));
    }

    #[test]
    fn font_urls_resolve_against_the_stylesheet() {
        let mut s = Stylesheet::parse("@font-face { font-family: x; src: url(../f/a.woff) format('woff') }");
        let base = Url::parse("https://cdn.example/css/site.css").unwrap();
        absolutize_font_urls(&mut s, Some(&base));
        let CssRule::FontFace(f) = &s.rules[0] else { panic!() };
        assert_eq!(f.sources[0], FontFaceSource::Url { url: "https://cdn.example/f/a.woff".into(), format: Some("woff".into()) });
    }
}
