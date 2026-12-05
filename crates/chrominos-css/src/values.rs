//! Specified-value types and their parsers: colours, lengths and percentages.
//!
//! These are *specified* values (what the author wrote, e.g. `2em`). Turning
//! them into *computed* values (`32px`) needs context — the parent's font
//! size, the viewport — and happens in `chrominos-style`.

use crate::color_names;
use crate::tokenizer::Token;

/// An sRGB colour with straight (non-premultiplied) alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Rgba {
    /// Red, 0–255.
    pub r: u8,
    /// Green, 0–255.
    pub g: u8,
    /// Blue, 0–255.
    pub b: u8,
    /// Alpha, 0 (transparent) – 255 (opaque).
    pub a: u8,
}

impl Rgba {
    /// Fully transparent black, the initial value of `background-color`.
    pub const TRANSPARENT: Rgba = Rgba { r: 0, g: 0, b: 0, a: 0 };
    /// Opaque black.
    pub const BLACK: Rgba = Rgba { r: 0, g: 0, b: 0, a: 255 };
    /// Opaque white.
    pub const WHITE: Rgba = Rgba { r: 255, g: 255, b: 255, a: 255 };

    /// Opaque colour from components.
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// Whether the colour is fully transparent.
    #[must_use]
    pub fn is_transparent(self) -> bool {
        self.a == 0
    }
}

/// A specified colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    /// The `currentcolor` keyword: resolves to the element's `color`.
    CurrentColor,
    /// A concrete colour.
    Rgba(Rgba),
}

/// A length unit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    /// Absolute pixels (`px`, and `pt`/`in`/… converted at parse time).
    Px(f32),
    /// Relative to the element's font size.
    Em(f32),
    /// Relative to the root element's font size.
    Rem(f32),
    /// x-height; approximated as 0.5em, as Blink does without font data.
    Ex(f32),
    /// Advance of "0"; approximated as 0.5em.
    Ch(f32),
    /// 1% of the viewport width.
    Vw(f32),
    /// 1% of the viewport height.
    Vh(f32),
    /// 1% of the smaller viewport dimension.
    Vmin(f32),
    /// 1% of the larger viewport dimension.
    Vmax(f32),
}

impl Length {
    /// Zero pixels.
    pub const ZERO: Length = Length::Px(0.0);

    /// Builds a length from a number and unit, or `None` for unknown units.
    #[must_use]
    pub fn from_unit(value: f32, unit: &str) -> Option<Self> {
        Some(match unit {
            "px" => Length::Px(value),
            "em" => Length::Em(value),
            "rem" => Length::Rem(value),
            "ex" => Length::Ex(value),
            "ch" => Length::Ch(value),
            "vw" => Length::Vw(value),
            "vh" => Length::Vh(value),
            "vmin" => Length::Vmin(value),
            "vmax" => Length::Vmax(value),
            "pt" => Length::Px(value * 96.0 / 72.0),
            "pc" => Length::Px(value * 16.0),
            "in" => Length::Px(value * 96.0),
            "cm" => Length::Px(value * 96.0 / 2.54),
            "mm" => Length::Px(value * 96.0 / 25.4),
            "q" => Length::Px(value * 96.0 / 101.6),
            _ => return None,
        })
    }

    /// Whether the numeric value is negative.
    #[must_use]
    pub fn is_negative(self) -> bool {
        let v = match self {
            Length::Px(v)
            | Length::Em(v)
            | Length::Rem(v)
            | Length::Ex(v)
            | Length::Ch(v)
            | Length::Vw(v)
            | Length::Vh(v)
            | Length::Vmin(v)
            | Length::Vmax(v) => v,
        };
        v < 0.0
    }
}

/// `<length-percentage>`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LengthPercentage {
    /// A length.
    Length(Length),
    /// A percentage, 0–100 scale.
    Percent(f32),
}

/// `<length-percentage> | auto` (also used for `none` on `max-*`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LengthPercentageAuto {
    /// A length or percentage.
    LengthPercentage(LengthPercentage),
    /// `auto` (or `none` for max-width/max-height).
    Auto,
}

/// A cursor over a token slice that skips whitespace, used by value parsers.
#[derive(Clone)]
pub struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    /// Creates a parser over `tokens`.
    #[must_use]
    pub fn new(tokens: &'a [Token]) -> Self {
        Self { tokens, pos: 0 }
    }

    /// Skips whitespace tokens.
    pub fn skip_ws(&mut self) {
        while matches!(self.tokens.get(self.pos), Some(Token::Whitespace)) {
            self.pos += 1;
        }
    }

    /// Next non-whitespace token without consuming it.
    pub fn peek(&mut self) -> Option<&'a Token> {
        self.skip_ws();
        self.tokens.get(self.pos)
    }

    /// Consumes and returns the next non-whitespace token.
    ///
    /// Not an `Iterator`: the cursor also supports `peek`, rewinding and
    /// whitespace-sensitive access, so a trait impl would mislead.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<&'a Token> {
        self.skip_ws();
        let t = self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(t)
    }

    /// Whether only whitespace remains.
    pub fn is_exhausted(&mut self) -> bool {
        self.peek().is_none()
    }

    /// Consumes a token if `f` accepts it.
    pub fn try_parse<T>(&mut self, f: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        let save = self.pos;
        let r = f(self);
        if r.is_none() {
            self.pos = save;
        }
        r
    }

    /// Consumes a case-insensitive identifier and returns it lower-cased.
    pub fn ident(&mut self) -> Option<String> {
        self.try_parse(|p| match p.next()? {
            Token::Ident(s) => Some(s.to_ascii_lowercase()),
            _ => None,
        })
    }

    /// Consumes the given keyword if present.
    pub fn keyword(&mut self, kw: &str) -> bool {
        self.try_parse(|p| match p.next()? {
            Token::Ident(s) if s.eq_ignore_ascii_case(kw) => Some(()),
            _ => None,
        })
        .is_some()
    }

    /// Consumes tokens up to the matching `)` of an already-consumed function
    /// token, returning the arguments.
    pub fn function_args(&mut self) -> &'a [Token] {
        let start = self.pos;
        let mut depth = 1;
        while let Some(t) = self.tokens.get(self.pos) {
            self.pos += 1;
            match t {
                Token::Function(_) | Token::LeftParen => depth += 1,
                Token::RightParen => {
                    depth -= 1;
                    if depth == 0 {
                        return &self.tokens[start..self.pos - 1];
                    }
                }
                _ => {}
            }
        }
        &self.tokens[start..]
    }
}

/// Parses `<color>`.
pub fn parse_color(p: &mut Parser<'_>) -> Option<Color> {
    p.try_parse(|p| match p.next()? {
        Token::Ident(name) => {
            let name = name.to_ascii_lowercase();
            match name.as_str() {
                "currentcolor" => Some(Color::CurrentColor),
                "transparent" => Some(Color::Rgba(Rgba::TRANSPARENT)),
                _ => color_names::lookup(&name).map(Color::Rgba),
            }
        }
        Token::Hash { value, .. } => parse_hex(value).map(Color::Rgba),
        Token::Function(f) => {
            let f = f.clone();
            let args = p.function_args();
            match f.as_str() {
                "rgb" | "rgba" => parse_rgb_args(args).map(Color::Rgba),
                "hsl" | "hsla" => parse_hsl_args(args).map(Color::Rgba),
                _ => None,
            }
        }
        _ => None,
    })
}

fn parse_hex(hex: &str) -> Option<Rgba> {
    let digits: Vec<u8> = hex.chars().map(|c| c.to_digit(16).and_then(|d| u8::try_from(d).ok())).collect::<Option<_>>()?;
    let dbl = |d: u8| d * 17;
    Some(match digits.as_slice() {
        [r, g, b] => Rgba::rgb(dbl(*r), dbl(*g), dbl(*b)),
        [r, g, b, a] => Rgba { r: dbl(*r), g: dbl(*g), b: dbl(*b), a: dbl(*a) },
        [r1, r2, g1, g2, b1, b2] => Rgba::rgb(r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2),
        [r1, r2, g1, g2, b1, b2, a1, a2] => Rgba { r: r1 * 16 + r2, g: g1 * 16 + g2, b: b1 * 16 + b2, a: a1 * 16 + a2 },
        _ => return None,
    })
}

/// Splits function arguments into numeric components, accepting both the
/// legacy comma syntax and the modern space / slash syntax.
fn numeric_args(args: &[Token]) -> Vec<Token> {
    args.iter().filter(|t| !matches!(t, Token::Whitespace | Token::Comma | Token::Delim('/'))).cloned().collect()
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn clamp_u8(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

fn alpha_component(t: Option<&Token>) -> Option<u8> {
    match t {
        None => Some(255),
        Some(Token::Number { value, .. }) => Some(clamp_u8(value * 255.0)),
        Some(Token::Percentage(p)) => Some(clamp_u8(p * 2.55)),
        _ => None,
    }
}

fn parse_rgb_args(args: &[Token]) -> Option<Rgba> {
    let n = numeric_args(args);
    if n.len() != 3 && n.len() != 4 {
        return None;
    }
    let channel = |t: &Token| match t {
        Token::Number { value, .. } => Some(clamp_u8(*value)),
        Token::Percentage(p) => Some(clamp_u8(p * 2.55)),
        _ => None,
    };
    Some(Rgba { r: channel(&n[0])?, g: channel(&n[1])?, b: channel(&n[2])?, a: alpha_component(n.get(3))? })
}

fn parse_hsl_args(args: &[Token]) -> Option<Rgba> {
    let n = numeric_args(args);
    if n.len() != 3 && n.len() != 4 {
        return None;
    }
    let hue = match &n[0] {
        Token::Number { value, .. } => *value,
        Token::Dimension { value, unit } if unit == "deg" => *value,
        Token::Dimension { value, unit } if unit == "turn" => value * 360.0,
        Token::Dimension { value, unit } if unit == "rad" => value.to_degrees(),
        _ => return None,
    };
    let pct = |t: &Token| match t {
        Token::Percentage(p) | Token::Number { value: p, .. } => Some((p / 100.0).clamp(0.0, 1.0)),
        _ => None,
    };
    let (s, l) = (pct(&n[1])?, pct(&n[2])?);
    let (r, g, b) = hsl_to_rgb(hue.rem_euclid(360.0) / 360.0, s, l);
    Some(Rgba { r: clamp_u8(r * 255.0), g: clamp_u8(g * 255.0), b: clamp_u8(b * 255.0), a: alpha_component(n.get(3))? })
}

/// CSS Color 4 §7.1 reference algorithm.
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let f = |n: f32| {
        let k = (n + h * 12.0) % 12.0;
        let a = s * l.min(1.0 - l);
        l - a * (-1.0f32).max((k - 3.0).min(9.0 - k).min(1.0))
    };
    (f(0.0), f(8.0), f(4.0))
}

/// Parses `<length>`. Unitless zero is accepted; other unitless numbers are
/// rejected (quirks-mode unitless lengths are not supported yet).
pub fn parse_length(p: &mut Parser<'_>) -> Option<Length> {
    p.try_parse(|p| match p.next()? {
        Token::Dimension { value, unit } => Length::from_unit(*value, unit),
        Token::Number { value, .. } if *value == 0.0 => Some(Length::ZERO),
        _ => None,
    })
}

/// Parses `<length-percentage>`.
pub fn parse_length_percentage(p: &mut Parser<'_>) -> Option<LengthPercentage> {
    if let Some(Token::Percentage(v)) = p.peek() {
        let v = *v;
        p.next();
        return Some(LengthPercentage::Percent(v));
    }
    parse_length(p).map(LengthPercentage::Length)
}

/// Parses `<length-percentage> | auto`.
pub fn parse_length_percentage_auto(p: &mut Parser<'_>) -> Option<LengthPercentageAuto> {
    if p.keyword("auto") {
        return Some(LengthPercentageAuto::Auto);
    }
    parse_length_percentage(p).map(LengthPercentageAuto::LengthPercentage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenizer::tokenize;

    fn color(s: &str) -> Option<Color> {
        let toks = tokenize(s);
        let mut p = Parser::new(&toks);
        let c = parse_color(&mut p)?;
        p.is_exhausted().then_some(c)
    }

    #[test]
    fn colors() {
        assert_eq!(color("red"), Some(Color::Rgba(Rgba::rgb(255, 0, 0))));
        assert_eq!(color("#0f0"), Some(Color::Rgba(Rgba::rgb(0, 255, 0))));
        assert_eq!(color("#00000080"), Some(Color::Rgba(Rgba { r: 0, g: 0, b: 0, a: 128 })));
        assert_eq!(color("rgb(1, 2, 3)"), Some(Color::Rgba(Rgba::rgb(1, 2, 3))));
        assert_eq!(color("rgba(1 2 3 / 50%)"), Some(Color::Rgba(Rgba { r: 1, g: 2, b: 3, a: 128 })));
        assert_eq!(color("hsl(120, 100%, 50%)"), Some(Color::Rgba(Rgba::rgb(0, 255, 0))));
        assert_eq!(color("CurrentColor"), Some(Color::CurrentColor));
        assert_eq!(color("nope"), None);
        assert_eq!(color("#12345"), None);
    }

    #[test]
    fn lengths() {
        let toks = tokenize("12pt 1.5em 0 50% auto 3");
        let mut p = Parser::new(&toks);
        assert_eq!(parse_length(&mut p), Some(Length::Px(16.0)));
        assert_eq!(parse_length(&mut p), Some(Length::Em(1.5)));
        assert_eq!(parse_length(&mut p), Some(Length::ZERO));
        assert_eq!(parse_length_percentage(&mut p), Some(LengthPercentage::Percent(50.0)));
        assert_eq!(parse_length_percentage_auto(&mut p), Some(LengthPercentageAuto::Auto));
        assert_eq!(parse_length(&mut p), None, "unitless non-zero is invalid");
    }
}
