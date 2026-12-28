//! Media Queries Level 4 (subset) — enough for responsive stylesheets.
//!
//! Supported: media types (`all`, `screen`, `print`), `not`/`only`, `and`,
//! comma lists, and the features `width`, `height` (with `min-`/`max-`
//! prefixes and range syntax `(width >= 600px)`), `resolution` (`dpi`,
//! `dpcm`, `dppx`, `x`; also `-webkit-device-pixel-ratio`, a number, with
//! WebKit's `-webkit-min-`/`-webkit-max-` prefixes) against the device
//! scale ([`set_device_scale`]), `orientation`, `prefers-color-scheme`,
//! `prefers-reduced-motion`, `hover`, `pointer`. Unknown features
//! evaluate to false, as the spec requires.

use crate::tokenizer::Token;
use crate::values::{Length, Parser, parse_length};

/// Device pixels per CSS pixel, times 100, for `resolution`: 1 until the
/// embedder says otherwise (headless runs and the Chrome comparisons draw
/// at 1), as `devicePixelRatio`.
static DEVICE_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100);

/// Sets the device scale `resolution` queries see: 2 on Retina displays.
/// Gmail's toolbar takes its sharp icons under `(min-resolution: 144dpi)`
/// and was drawn with the 1x ones, blurred.
pub fn set_device_scale(scale: f32) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    DEVICE_SCALE.store((scale.clamp(1.0, 4.0) * 100.0).round() as u32, std::sync::atomic::Ordering::Relaxed);
}

/// Held by tests that change the device scale, which is the process's.
#[cfg(test)]
pub(crate) static SCALE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn device_scale() -> f32 {
    #[allow(clippy::cast_precision_loss)]
    let k = DEVICE_SCALE.load(std::sync::atomic::Ordering::Relaxed) as f32;
    k / 100.0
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
    /// `resolution`, in dppx.
    Resolution(Cmp, f32),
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
    let Some(name) = p.ident() else { return Feature::False };
    // `name: value` form
    if let Some(Token::Colon) = p.peek() {
        p.next();
        let unprefixed = name.strip_prefix("-webkit-").filter(|b| b.ends_with("device-pixel-ratio")).unwrap_or(&name);
        let (cmp, base) = if let Some(b) = unprefixed.strip_prefix("min-") {
            (Cmp::Min, b)
        } else if let Some(b) = unprefixed.strip_prefix("max-") {
            (Cmp::Max, b)
        } else {
            (Cmp::Eq, unprefixed)
        };
        return match base {
            "resolution" => parse_resolution(&mut p).map_or(Feature::False, |r| Feature::Resolution(cmp, r)),
            // A bare number of device pixels per CSS pixel; only prefixed.
            "device-pixel-ratio" if name.starts_with("-webkit-") => match p.next() {
                Some(Token::Number { value, .. }) => Feature::Resolution(cmp, *value),
                _ => Feature::False,
            },
            "width" | "height" => match parse_length(&mut p) {
                Some(l) if base == "width" => Feature::Width(cmp, l),
                Some(l) => Feature::Height(cmp, l),
                None => Feature::False,
            },
            _ => Feature::Keyword(name.clone(), p.ident()),
        };
    }
    // Range form: `(width >= 600px)`
    let mut op = String::new();
    while let Some(Token::Delim(c)) = p.peek() {
        op.push(*c);
        p.next();
    }
    let cmp = match op.as_str() {
        ">=" => Cmp::Min,
        "<=" => Cmp::Max,
        ">" => Cmp::Gt,
        "<" => Cmp::Lt,
        "=" => Cmp::Eq,
        "" => return Feature::Keyword(name, None),
        _ => return Feature::False,
    };
    if name == "resolution" {
        return parse_resolution(&mut p).map_or(Feature::False, |r| Feature::Resolution(cmp, r));
    }
    match (name.as_str(), parse_length(&mut p)) {
        ("width", Some(l)) => Feature::Width(cmp, l),
        ("height", Some(l)) => Feature::Height(cmp, l),
        _ => Feature::False,
    }
}

/// A `<resolution>` in dppx (CSS Values 4 §7.4): `dpi`, `dpcm`, `dppx`, `x`.
fn parse_resolution(p: &mut Parser<'_>) -> Option<f32> {
    match p.next()? {
        Token::Dimension { value, unit } => match unit.as_str() {
            "dppx" | "x" => Some(*value),
            "dpi" => Some(*value / 96.0),
            "dpcm" => Some(*value * 2.54 / 96.0),
            _ => None,
        },
        _ => None,
    }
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

impl MediaQuery {
    fn matches(&self, env: &MediaEnvironment) -> bool {
        let type_ok = match self.media_type {
            MediaType::All => true,
            MediaType::Screen => !env.print,
            MediaType::Print => env.print,
            MediaType::Unknown => false,
        };
        let features_ok = self.features.iter().all(|f| match f {
            Feature::Width(c, l) => compare(env.width, *c, to_px(l, env)),
            Feature::Height(c, l) => compare(env.height, *c, to_px(l, env)),
            Feature::Resolution(c, r) => compare(device_scale(), *c, *r),
            Feature::Keyword(name, value) => match (name.as_str(), value.as_deref()) {
                ("orientation", Some(v)) => (v == "portrait") == (env.height >= env.width),
                ("prefers-color-scheme", Some(v)) => v == "light",
                ("prefers-reduced-motion", Some(v)) => v == "no-preference",
                ("hover", Some(v)) | ("any-hover", Some(v)) => v == "hover",
                ("pointer", Some(v)) | ("any-pointer", Some(v)) => v == "fine",
                ("color", None) | ("hover", None) | ("pointer", None) => true,
                _ => false,
            },
            Feature::False => false,
        });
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
    fn resolution_follows_the_device_scale() {
        // Chrome 158 matchMedia at 1x and 2x (--force-device-scale-factor).
        // At 1x: a 96dpi screen.
        let _lock = SCALE_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(m("(min-resolution: 1dppx)") && m("(resolution: 96dpi)") && m("(-webkit-min-device-pixel-ratio: 1)"));
        assert!(!m("(min-resolution: 144dpi)") && !m("(min-resolution: 2x)") && !m("(-webkit-min-device-pixel-ratio: 1.5)"));
        set_device_scale(2.0);
        let at2 = [
            m("(min-resolution: 144dpi)"),
            m("(min-resolution: 2dppx)"),
            m("(resolution >= 2x)"),
            m("(max-resolution: 192dpi)"),
            m("(-webkit-min-device-pixel-ratio: 2)"),
            m("(-webkit-device-pixel-ratio: 2)"),
            m("(min-resolution: 75dpcm)"),
            !m("(min-resolution: 3x)"),
            !m("(min-device-pixel-ratio: 2)"),
        ];
        set_device_scale(1.0);
        assert_eq!(at2, [true; 9]);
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
    fn unknown_features_fail() {
        assert!(!m("(foo: bar)"));
    }
}
