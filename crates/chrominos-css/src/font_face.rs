//! `@font-face` rules ([CSS Fonts 4 §4]).
//!
//! Only the descriptors that affect font matching are kept: the family,
//! the source list, the weight range and the style. `unicode-range` is not
//! parsed: subset fonts only contain the glyphs of their range, so each
//! face's own character map gives the same coverage at fallback time.
//!
//! [CSS Fonts 4 §4]: https://www.w3.org/TR/css-fonts-4/#font-face-rule

use crate::tokenizer::Token;
use crate::values::Parser;

/// A parsed `@font-face` rule.
#[derive(Clone, Debug, PartialEq)]
pub struct FontFaceRule {
    /// `font-family`: the name the rule defines.
    pub family: String,
    /// `src`, in priority order.
    pub sources: Vec<FontFaceSource>,
    /// `font-weight` as an inclusive range (a single weight is `(w, w)`).
    pub weight: (u16, u16),
    /// `font-style: italic | oblique`.
    pub italic: bool,
    /// `unicode-range` as inclusive code point ranges (CSS Fonts 4
    /// §4.5); empty for the initial value, every code point.
    pub unicode_range: Vec<(u32, u32)>,
}

impl FontFaceRule {
    /// Whether the face is for `c`: fonts are downloaded only for text
    /// that has such characters (§4.5).
    #[must_use]
    pub fn covers(&self, c: char) -> bool {
        self.unicode_range.is_empty() || self.unicode_range.iter().any(|&(a, b)| (a..=b).contains(&u32::from(c)))
    }
}

/// `<urange>#`: `U+26`, `U+0-7F`, `U+4??`. `None` if any entry is invalid
/// (the descriptor is then ignored).
fn unicode_ranges(value: &str) -> Option<Vec<(u32, u32)>> {
    value
        .split(',')
        .map(|part| {
            let part = part.trim();
            let hex = part.strip_prefix("U+").or_else(|| part.strip_prefix("u+"))?;
            let (a, b) = match hex.split_once('-') {
                Some((a, b)) => (u32::from_str_radix(a, 16).ok()?, u32::from_str_radix(b, 16).ok()?),
                None if hex.contains('?') => {
                    (u32::from_str_radix(&hex.replace('?', "0"), 16).ok()?, u32::from_str_radix(&hex.replace('?', "F"), 16).ok()?)
                }
                None => {
                    let v = u32::from_str_radix(hex, 16).ok()?;
                    (v, v)
                }
            };
            (hex.len() <= 13 && a <= b && b <= 0x10_FFFF).then_some((a, b))
        })
        .collect()
}

/// One entry of the `src` descriptor.
#[derive(Clone, Debug, PartialEq)]
pub enum FontFaceSource {
    /// `url(…) format(…)?`.
    Url {
        /// The URL as written (resolved against the stylesheet by the
        /// engine).
        url: String,
        /// The lower-cased `format()` hint, if any.
        format: Option<String>,
    },
    /// `local(…)`: an installed font by name.
    Local(String),
}

/// Parses the block of an `@font-face` rule. `None` when `font-family` or
/// `src` is missing or invalid (the rule is then ignored, §4.1).
#[must_use]
pub fn parse_font_face(block: &[Token]) -> Option<FontFaceRule> {
    let mut rule =
        FontFaceRule { family: String::new(), sources: Vec::new(), weight: (400, 400), italic: false, unicode_range: Vec::new() };
    for decl in split_top_level(block, &Token::Semicolon) {
        let mut p = Parser::new(decl);
        let Some(name) = p.ident() else { continue };
        if !matches!(p.next(), Some(Token::Colon)) {
            continue;
        }
        match name.as_str() {
            "font-family" => rule.family = family_name(&mut p)?,
            "src" => {
                let colon = decl.iter().position(|t| *t == Token::Colon)?;
                let rest = &decl[colon + 1..];
                // Invalid entries are dropped individually (§4.3).
                rule.sources = split_top_level(rest, &Token::Comma).into_iter().filter_map(source).collect();
            }
            "font-weight" => {
                if let Some(w) = weight_range(&mut p) {
                    rule.weight = w;
                }
            }
            "unicode-range" => {
                if let Some(Token::String(v)) = p.next()
                    && let Some(r) = unicode_ranges(v)
                {
                    rule.unicode_range = r;
                }
            }
            "font-style" => rule.italic = matches!(p.ident().as_deref(), Some("italic" | "oblique")),
            _ => {}
        }
    }
    (!rule.family.is_empty() && !rule.sources.is_empty()).then_some(rule)
}

fn split_top_level<'a>(tokens: &'a [Token], sep: &Token) -> Vec<&'a [Token]> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, t) in tokens.iter().enumerate() {
        match t {
            Token::Function(_) | Token::LeftParen | Token::LeftBrace | Token::LeftBracket => depth += 1,
            Token::RightParen | Token::RightBrace | Token::RightBracket => depth -= 1,
            t if t == sep && depth == 0 => {
                out.push(&tokens[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&tokens[start..]);
    out
}

/// `<family-name>`: a string, or identifiers joined by single spaces.
fn family_name(p: &mut Parser<'_>) -> Option<String> {
    if let Some(Token::String(s)) = p.peek() {
        let s = s.clone();
        p.next();
        return p.is_exhausted().then_some(s);
    }
    let mut parts = Vec::new();
    while let Some(Token::Ident(s)) = p.peek() {
        parts.push(s.clone());
        p.next();
    }
    (p.is_exhausted() && !parts.is_empty()).then(|| parts.join(" "))
}

fn source(tokens: &[Token]) -> Option<FontFaceSource> {
    let mut p = Parser::new(tokens);
    let Token::Function(f) = p.next()? else { return None };
    let f = f.clone();
    let arg = |args: &[Token]| -> Option<String> {
        let mut a = Parser::new(args);
        match a.next()? {
            Token::String(s) => Some(s.clone()),
            Token::Ident(first) => {
                // `local(Helvetica Neue)`: unquoted names are idents.
                let mut s = first.clone();
                while let Some(Token::Ident(more)) = a.next() {
                    s.push(' ');
                    s.push_str(more);
                }
                Some(s)
            }
            _ => None,
        }
    };
    match f.as_str() {
        "url" => {
            let url = arg(p.function_args())?;
            let mut format = None;
            while let Some(Token::Function(name)) = p.next() {
                let args = p.function_args();
                if name == "format" {
                    format = arg(args).map(|s| s.to_ascii_lowercase());
                }
                // `tech(…)` and others are ignored.
            }
            (!url.is_empty()).then_some(FontFaceSource::Url { url, format })
        }
        "local" => Some(FontFaceSource::Local(arg(p.function_args())?)),
        _ => None,
    }
}

fn weight_range(p: &mut Parser<'_>) -> Option<(u16, u16)> {
    let one = |p: &mut Parser<'_>| -> Option<u16> {
        match p.next()? {
            Token::Ident(k) if k.eq_ignore_ascii_case("normal") => Some(400),
            Token::Ident(k) if k.eq_ignore_ascii_case("bold") => Some(700),
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            Token::Number { value, .. } if (1.0..=1000.0).contains(value) => Some(*value as u16),
            _ => None,
        }
    };
    let lo = one(p)?;
    let hi = if p.is_exhausted() { lo } else { one(p)? };
    Some((lo.min(hi), lo.max(hi)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenizer::tokenize;

    fn parse(src: &str) -> Option<FontFaceRule> {
        parse_font_face(&tokenize(src))
    }

    #[test]
    fn baidu_style_icon_font() {
        let r = parse(
            "font-family:cIconfont;font-weight:400;font-style:normal;\
             src:url(a.eot);src:url(a.eot?#iefix) format('embedded-opentype'),url(//x.com/a.woff2) format('woff2'),\
             url(a.woff?t=1#) format(\"woff\"),url(a.ttf) format('truetype')",
        )
        .unwrap();
        assert_eq!(r.family, "cIconfont");
        assert_eq!(r.weight, (400, 400));
        assert!(!r.italic);
        assert_eq!(r.sources.len(), 4, "the last `src` wins");
        assert_eq!(r.sources[2], FontFaceSource::Url { url: "a.woff?t=1#".into(), format: Some("woff".into()) });
    }

    #[test]
    fn google_style_variable_font() {
        let r = parse("font-family:'Google Sans';font-style:italic;font-weight:400 700;src:url(//f/g.woff2)format('woff2'), local(Arial Bold);unicode-range:U+0000-00FF").unwrap();
        assert_eq!(r.unicode_range, [(0, 0xFF)]);
        let r2 = parse("font-family:x;src:url(a.woff2);unicode-range: U+1E00-1E9F, U+20AC, u+4??").unwrap();
        assert_eq!(r2.unicode_range, [(0x1E00, 0x1E9F), (0x20AC, 0x20AC), (0x400, 0x4FF)]);
        assert!(r2.covers('\u{1E01}') && !r2.covers('a'));
        assert_eq!(r.family, "Google Sans");
        assert_eq!(r.weight, (400, 700));
        assert!(r.italic);
        assert_eq!(r.sources[1], FontFaceSource::Local("Arial Bold".into()));
    }

    #[test]
    fn requires_family_and_src() {
        assert!(parse("font-family: x").is_none());
        assert!(parse("src: url(a.ttf)").is_none());
        assert!(parse("font-family: x; src: bogus(1)").is_none());
    }
}
