//! Media Queries Level 4 (subset) — enough for responsive stylesheets.
//!
//! Supported: media types (`all`, `screen`, `print`), `not`/`only`, `and`,
//! comma lists, and the features `width`, `height` (with `min-`/`max-`
//! prefixes and range syntax `(width >= 600px)`,
//! `(400px <= width < 600px)`), `resolution` and
//! `-webkit-device-pixel-ratio` (the same two ways), `orientation`,
//! `prefers-color-scheme`, `prefers-reduced-motion`, `hover`, `pointer`.
//! Unknown features evaluate to false, as the spec requires.

use crate::tokenizer::Token;
use crate::values::{Length, Parser, parse_length};
use std::sync::atomic::{AtomicU32, Ordering};

/// Device pixels per CSS pixel, times 100, of the pages of this process.
static DEVICE_SCALE: AtomicU32 = AtomicU32::new(100);

/// Sets what `resolution` is compared with: 2 on Retina displays, as
/// `window.devicePixelRatio`; 1 until told.
pub fn set_device_scale(scale: f32) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    DEVICE_SCALE.store((scale.clamp(0.25, 16.0) * 100.0).round() as u32, Ordering::Relaxed);
}

#[allow(clippy::cast_precision_loss)]
fn device_scale() -> f32 {
    DEVICE_SCALE.load(Ordering::Relaxed) as f32 / 100.0
}

/// The environment a media query is evaluated against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MediaEnvironment {
    /// Viewport width in CSS px.
    pub width: f32,
    /// Viewport height in CSS px.
    pub height: f32,
    /// Printing (or a print preview): `print` matches, `screen` does not.
    pub print: bool,
}

/// A parsed `<media-query-list>`; an empty list matches everything.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaQueryList(Vec<MediaQuery>);

#[derive(Clone, Debug, PartialEq)]
struct MediaQuery {
    negated: bool,
    media_type: MediaType,
    features: Vec<Feature>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum MediaType {
    All,
    Screen,
    Print,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cmp {
    Min,
    Max,
    Eq,
    Lt,
    Gt,
}

#[derive(Clone, Debug, PartialEq)]
enum Feature {
    Width(Cmp, Length),
    Height(Cmp, Length),
    /// `resolution` or `-webkit-device-pixel-ratio`, in dppx.
    Resolution(Cmp, f32),
    /// `(a <= feature < b)`: both hold.
    Both(Box<Feature>, Box<Feature>),
    Keyword(String, Option<String>),
    /// Unparseable / unknown: never matches.
    False,
}

impl MediaQueryList {
    /// A list that matches every environment.
    #[must_use]
    pub fn all() -> Self {
        Self(Vec::new())
    }

    /// Parses a media query list from the at-rule prelude.
    #[must_use]
    pub fn parse(tokens: &[Token]) -> Self {
        let parts = tokens.split(|t| *t == Token::Comma);
        Self(parts.map(parse_query).collect())
    }

    /// Evaluates the list (true if any query matches).
    #[must_use]
    pub fn matches(&self, env: &MediaEnvironment) -> bool {
        self.0.is_empty() || self.0.iter().any(|q| q.matches(env))
    }
}

fn parse_query(tokens: &[Token]) -> MediaQuery {
    let mut p = Parser::new(tokens);
    let mut negated = false;
    let mut media_type = MediaType::All;
    let mut features = Vec::new();
    if p.keyword("not") {
        negated = true;
    } else {
        p.keyword("only");
    }
    if let Some(Token::Ident(_)) = p.peek() {
        media_type = match p.ident().as_deref() {
            Some("all") => MediaType::All,
            Some("screen") => MediaType::Screen,
            Some("print") => MediaType::Print,
            _ => MediaType::Unknown,
        };
    }
    loop {
        p.keyword("and");
        match p.next() {
            None => break,
            Some(Token::LeftParen) => {
                let start_rest: Vec<Token> = {
                    let mut inner = Vec::new();
                    let mut depth = 1;
                    while let Some(t) = p.next() {
                        match t {
                            Token::LeftParen => depth += 1,
                            Token::RightParen => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        inner.push(t.clone());
                    }
                    inner
                };
                features.push(parse_feature(&start_rest));
            }
            Some(_) => {
                features.push(Feature::False);
                break;
            }
        }
    }
    MediaQuery { negated, media_type, features }
}

fn parse_feature(tokens: &[Token]) -> Feature {
    let mut p = Parser::new(tokens);
    let Some(name) = p.ident() else { return parse_value_first(tokens) };
    // `name: value` form
    if let Some(Token::Colon) = p.peek() {
        p.next();
        let (cmp, base) = if let Some(b) = name.strip_prefix("min-") {
            (Cmp::Min, b)
        } else if let Some(b) = name.strip_prefix("max-") {
            (Cmp::Max, b)
        } else if let Some(b) = name.strip_prefix("-webkit-min-") {
            (Cmp::Min, b)
        } else if let Some(b) = name.strip_prefix("-webkit-max-") {
            (Cmp::Max, b)
        } else {
            (Cmp::Eq, name.as_str())
        };
        return match base {
            "width" | "height" | "resolution" if !name.starts_with("-webkit-") => compared(base, cmp, &mut p),
            // WebKit's older name, its value a number (Compatibility
            // Standard §4.1).
            "device-pixel-ratio" | "-webkit-device-pixel-ratio" if name.starts_with("-webkit-") => match p.next() {
                Some(Token::Number { value, .. }) if *value >= 0.0 && p.peek().is_none() => Feature::Resolution(cmp, *value),
                _ => Feature::False,
            },
            _ => Feature::Keyword(name.clone(), p.ident()),
        };
    }
    // Range form: `(width >= 600px)`
    match comparison(&mut p) {
        Some(cmp) => compared(&name, cmp, &mut p),
        None if p.peek().is_none() => Feature::Keyword(name, None),
        None => Feature::False,
    }
}

/// `(600px <= width)` and `(400px <= width < 600px)`: the value first.
fn parse_value_first(tokens: &[Token]) -> Feature {
    let Some(at) = tokens.iter().position(|t| matches!(t, Token::Delim('<' | '>' | '='))) else { return Feature::False };
    let mut p = Parser::new(&tokens[at..]);
    // The comparison as seen from the feature.
    let flip = |c| match c {
        Cmp::Min => Cmp::Max,
        Cmp::Max => Cmp::Min,
        Cmp::Lt => Cmp::Gt,
        Cmp::Gt => Cmp::Lt,
        Cmp::Eq => Cmp::Eq,
    };
    let (Some(first), Some(name)) = (comparison(&mut p), p.ident()) else { return Feature::False };
    let left = compared(&name, flip(first), &mut Parser::new(&tokens[..at]));
    if p.peek().is_none() {
        return left;
    }
    // Both the same way round, and neither `=` (§2.4.3).
    let up = |c| matches!(c, Cmp::Max | Cmp::Lt);
    match comparison(&mut p) {
        Some(second) if first != Cmp::Eq && second != Cmp::Eq && up(first) == up(second) => {
            Feature::Both(Box::new(left), Box::new(compared(&name, second, &mut p)))
        }
        _ => Feature::False,
    }
}

fn comparison(p: &mut Parser<'_>) -> Option<Cmp> {
    let mut op = String::new();
    while let Some(Token::Delim(c)) = p.peek() {
        op.push(*c);
        p.next();
    }
    Some(match op.as_str() {
        ">=" => Cmp::Min,
        "<=" => Cmp::Max,
        ">" => Cmp::Gt,
        "<" => Cmp::Lt,
        "=" => Cmp::Eq,
        _ => return None,
    })
}

/// Feature `name` compared with the value that is the rest of `p`.
fn compared(name: &str, cmp: Cmp, p: &mut Parser<'_>) -> Feature {
    match name {
        "width" => parse_length(p).map_or(Feature::False, |l| Feature::Width(cmp, l)),
        "height" => parse_length(p).map_or(Feature::False, |l| Feature::Height(cmp, l)),
        "resolution" => parse_resolution(p).map_or(Feature::False, |r| Feature::Resolution(cmp, r)),
        _ => Feature::False,
    }
}

/// A `<resolution>` (CSS Values 4 §7.4) in dppx, not negative.
fn parse_resolution(p: &mut Parser<'_>) -> Option<f32> {
    let Some(Token::Dimension { value, unit }) = p.next() else { return None };
    let dppx = match unit.to_ascii_lowercase().as_str() {
        "dppx" | "x" => *value,
        "dpi" => value / 96.0,
        "dpcm" => value * 2.54 / 96.0,
        _ => return None,
    };
    (dppx >= 0.0).then_some(dppx)
}

/// Resolves a media-query length. Relative units use the initial font size
/// (16px), per spec.
fn to_px(l: &Length, env: &MediaEnvironment) -> f32 {
    match *l {
        Length::Calc(ref node) => node.eval(&|l| to_px(l, env)).px,
        Length::Px(v) => v,
        Length::Em(v) | Length::Rem(v) => v * 16.0,
        Length::Ex(v) | Length::Ch(v) => v * 8.0,
        Length::Vw(v) => v * env.width / 100.0,
        Length::Vh(v) => v * env.height / 100.0,
        Length::Vmin(v) => v * env.width.min(env.height) / 100.0,
        Length::Vmax(v) => v * env.width.max(env.height) / 100.0,
    }
}

fn compare(actual: f32, cmp: Cmp, expected: f32) -> bool {
    match cmp {
        Cmp::Min => actual >= expected,
        Cmp::Max => actual <= expected,
        Cmp::Eq => (actual - expected).abs() < 0.01,
        Cmp::Lt => actual < expected,
        Cmp::Gt => actual > expected,
    }
}

impl Feature {
    fn holds(&self, env: &MediaEnvironment, scale: f32) -> bool {
        match self {
            Self::Width(c, l) => compare(env.width, *c, to_px(l, env)),
            Self::Height(c, l) => compare(env.height, *c, to_px(l, env)),
            Self::Resolution(c, r) => compare(scale, *c, *r),
            Self::Both(a, b) => a.holds(env, scale) && b.holds(env, scale),
            Self::Keyword(name, value) => match (name.as_str(), value.as_deref()) {
                ("orientation", Some(v)) => (v == "portrait") == (env.height >= env.width),
                ("prefers-color-scheme", Some(v)) => v == "light",
                ("prefers-reduced-motion", Some(v)) => v == "no-preference",
                ("hover", Some(v)) | ("any-hover", Some(v)) => v == "hover",
                ("pointer", Some(v)) | ("any-pointer", Some(v)) => v == "fine",
                // A page in a browser tab (Web App Manifest §7.1).
                ("display-mode", Some(v)) => v == "browser",
                ("color", None) | ("hover", None) | ("pointer", None) | ("resolution", None) | ("-webkit-device-pixel-ratio", None) => true,
                _ => false,
            },
            Self::False => false,
        }
    }
}

impl MediaQuery {
    fn matches(&self, env: &MediaEnvironment) -> bool {
        let type_ok = match self.media_type {
            MediaType::All => true,
            MediaType::Screen => !env.print,
            MediaType::Print => env.print,
            MediaType::Unknown => false,
        };
        let scale = device_scale();
        let features_ok = self.features.iter().all(|f| f.holds(env, scale));
        (type_ok && features_ok) != self.negated
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenizer::tokenize;

    const ENV: MediaEnvironment = MediaEnvironment { width: 800.0, height: 600.0, print: false };

    fn m(q: &str) -> bool {
        MediaQueryList::parse(&tokenize(q)).matches(&ENV)
    }

    #[test]
    fn types() {
        assert!(m("screen"));
        assert!(m("all"));
        assert!(!m("print"));
        assert!(m("not print"));
        assert!(m("print, screen"));
    }

    /// Printing (ADR-0049): `print` matches and `screen` does not.
    #[test]
    fn printing() {
        let env = MediaEnvironment { print: true, ..ENV };
        let p = |q: &str| MediaQueryList::parse(&tokenize(q)).matches(&env);
        assert!(p("print") && p("all") && p("not screen") && p("print and (min-width: 600px)"));
        assert!(!p("screen") && !p("not print"));
    }

    #[test]
    fn widths() {
        assert!(m("screen and (min-width: 600px)"));
        assert!(!m("(max-width: 40em)"));
        assert!(m("(width >= 800px)"));
        assert!(!m("(width > 800px)"));
        assert!(m("(orientation: landscape)"));
    }

    #[test]
    fn values_come_first_and_on_both_sides() {
        assert!(m("(400px <= width <= 800px)") && m("(900px > width > 400px)") && m("(800px = width)"));
        assert!(!m("(400px <= width < 800px)") && !m("(400px <= width >= 200px)") && !m("(800px < width)"));
    }

    /// (`crates/chrominos-engine/tests/frames/resolution.html` has Chrome's
    /// answers at 1.)
    #[test]
    fn resolution_at_two_device_pixels() {
        let at2 = |q: &str| parse_feature(&tokenize(q)).holds(&ENV, 2.0);
        for q in ["resolution: 2dppx", "resolution: 2x", "resolution: 192dpi", "min-resolution: 1.5dppx", "1x < resolution <= 2x", "-webkit-min-device-pixel-ratio: 2", "resolution"] {
            assert!(at2(q), "{q}");
        }
        for q in ["resolution: 1dppx", "max-resolution: 1.5dppx", "resolution < 2x", "resolution: 2", "-webkit-max-device-pixel-ratio: 1", "min-device-pixel-ratio: 2"] {
            assert!(!at2(q), "{q}");
        }
    }

    #[test]
    fn display_mode_is_browser() {
        assert!(m("(display-mode: browser)"));
        assert!(!m("(display-mode: standalone)"));
    }

    #[test]
    fn unknown_features_fail() {
        assert!(!m("(foo: bar)"));
    }
}
