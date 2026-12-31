//! Specified-value types and their parsers: colours, lengths and percentages.
//!
//! These are *specified* values (what the author wrote, e.g. `2em`). Turning
//! them into *computed* values (`32px`) needs context — the parent's font
//! size, the viewport — and happens in `chrominos-style`.

use crate::calc::{CalcKind, CalcNode, is_math_function, parse_math_function};
use crate::color_names;
use crate::tokenizer::Token;
use std::sync::Arc;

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
#[derive(Clone, Debug, PartialEq)]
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
    /// A math function without percentages (`calc(1em + 2px)`).
    Calc(Arc<CalcNode>),
}

impl Length {
    /// Zero pixels.
    pub const ZERO: Length = Length::Px(0.0);

    /// Builds a length from a number and unit, or `None` for unknown units.
    ///
    /// Units are ASCII case-insensitive. The small, large and dynamic
    /// viewport units (`svh`, `lvh`, `dvh`, … CSS Values 4 §6.1.2) are the
    /// viewport's: a desktop window has no retracting browser UI, so all
    /// three are one size, as in desktop Chrome. `vi` and `vb` are `vw` and
    /// `vh` (horizontal writing modes).
    #[must_use]
    pub fn from_unit(value: f32, unit: &str) -> Option<Self> {
        let lower;
        let unit = if unit.bytes().any(|b| b.is_ascii_uppercase()) {
            lower = unit.to_ascii_lowercase();
            lower.as_str()
        } else {
            unit
        };
        // `svh`, `lvh` and `dvh` → `vh`, and so on.
        let unit = match unit.as_bytes() {
            [b's' | b'l' | b'd', b'v', ..] => &unit[1..],
            _ => unit,
        };
        Some(match unit {
            "px" => Length::Px(value),
            "em" => Length::Em(value),
            "rem" => Length::Rem(value),
            "ex" => Length::Ex(value),
            "ch" => Length::Ch(value),
            "vw" | "vi" => Length::Vw(value),
            "vh" | "vb" => Length::Vh(value),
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
    pub fn is_negative(&self) -> bool {
        let v = match *self {
            Length::Px(v)
            | Length::Em(v)
            | Length::Rem(v)
            | Length::Ex(v)
            | Length::Ch(v)
            | Length::Vw(v)
            | Length::Vh(v)
            | Length::Vmin(v)
            | Length::Vmax(v) => v,
            // Math results are clamped to the property's range at
            // computed-value time (CSS Values 4 §10.12), never rejected.
            Length::Calc(_) => 0.0,
        };
        v < 0.0
    }
}

/// `<length-percentage>`.
#[derive(Clone, Debug, PartialEq)]
pub enum LengthPercentage {
    /// A length.
    Length(Length),
    /// A percentage, 0–100 scale.
    Percent(f32),
    /// A math function that contains a percentage (`calc(100% - 2em)`).
    Calc(Arc<CalcNode>),
}

/// `<length-percentage> | auto` (also used for `none` on `max-*`).
#[derive(Clone, Debug, PartialEq)]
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
                "lab" | "lch" | "oklab" | "oklch" => {
                    let space = ColorSpace::from_name(&f)?;
                    let (c, alpha) = space_args(args, space)?;
                    Some(Color::Rgba(to_rgba(space.to_srgb(c), alpha)))
                }
                "color-mix" => color_mix(args).map(Color::Rgba),
                "color" => color_fn(args).map(Color::Rgba),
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

// ---- CSS Color 4 spaces and CSS Color 5 color-mix() -------------------------
// Conversions follow CSS Color 4 §18 (sample code): Lab/LCH are CIE D50 and
// reach sRGB through XYZ with the Bradford adaptation; OKLab/OKLCH use
// Björn Ottosson's matrices. Results outside sRGB are clipped (Chrome maps
// to the display gamut; on sRGB displays the difference is small).

/// A colour space `color-mix()` can interpolate in, and the spaces of
/// the `lab()`/`lch()`/`oklab()`/`oklch()` functions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColorSpace {
    Srgb,
    SrgbLinear,
    Lab,
    Lch,
    Oklab,
    Oklch,
    XyzD65,
    XyzD50,
    DisplayP3,
    A98Rgb,
    ProphotoRgb,
    Rec2020,
}

impl ColorSpace {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "srgb" => Self::Srgb,
            "srgb-linear" => Self::SrgbLinear,
            "lab" => Self::Lab,
            "lch" => Self::Lch,
            "oklab" => Self::Oklab,
            "oklch" => Self::Oklch,
            "xyz" | "xyz-d65" => Self::XyzD65,
            "xyz-d50" => Self::XyzD50,
            "display-p3" => Self::DisplayP3,
            "a98-rgb" => Self::A98Rgb,
            "prophoto-rgb" => Self::ProphotoRgb,
            "rec2020" => Self::Rec2020,
            _ => return None,
        })
    }

    /// Index of the hue component, for polar spaces.
    fn hue(self) -> Option<usize> {
        matches!(self, Self::Lch | Self::Oklch).then_some(2)
    }

    /// Converts coordinates in this space to gamma-encoded sRGB (0–1).
    fn to_srgb(self, c: [f64; 3]) -> [f64; 3] {
        let lin = match self {
            Self::Srgb => return c,
            Self::SrgbLinear => c,
            Self::Lab => xyz_d65_to_lin(d50_to_d65(lab_to_xyz_d50(c))),
            Self::Lch => xyz_d65_to_lin(d50_to_d65(lab_to_xyz_d50(polar_to_rect(c)))),
            Self::Oklab => oklab_to_lin(c),
            Self::Oklch => oklab_to_lin(polar_to_rect(c)),
            Self::XyzD65 => xyz_d65_to_lin(c),
            Self::XyzD50 => xyz_d65_to_lin(d50_to_d65(c)),
            Self::DisplayP3 => xyz_d65_to_lin(mat(P3_TO_XYZ, c.map(linear))),
            Self::A98Rgb => xyz_d65_to_lin(mat(A98_TO_XYZ, c.map(|v| v.signum() * v.abs().powf(563.0 / 256.0)))),
            Self::ProphotoRgb => xyz_d65_to_lin(d50_to_d65(mat(PROPHOTO_TO_XYZ_D50, c.map(prophoto_linear)))),
            Self::Rec2020 => xyz_d65_to_lin(mat(REC2020_TO_XYZ, c.map(rec2020_linear))),
        };
        lin.map(gamma)
    }

    /// Converts gamma-encoded sRGB (0–1) to this space.
    fn coords_from_srgb(self, c: [f64; 3]) -> [f64; 3] {
        let lin = c.map(linear);
        match self {
            Self::Srgb => c,
            Self::SrgbLinear => lin,
            Self::Lab => xyz_d50_to_lab(d65_to_d50(lin_to_xyz_d65(lin))),
            Self::Lch => rect_to_polar(xyz_d50_to_lab(d65_to_d50(lin_to_xyz_d65(lin)))),
            Self::Oklab => lin_to_oklab(lin),
            Self::Oklch => rect_to_polar(lin_to_oklab(lin)),
            Self::XyzD65 => lin_to_xyz_d65(lin),
            Self::XyzD50 => d65_to_d50(lin_to_xyz_d65(lin)),
            Self::DisplayP3 => mat(XYZ_TO_P3, lin_to_xyz_d65(lin)).map(gamma),
            Self::A98Rgb => mat(XYZ_TO_A98, lin_to_xyz_d65(lin)).map(|v| v.signum() * v.abs().powf(256.0 / 563.0)),
            Self::ProphotoRgb => mat(XYZ_D50_TO_PROPHOTO, d65_to_d50(lin_to_xyz_d65(lin))).map(prophoto_gamma),
            Self::Rec2020 => mat(XYZ_TO_REC2020, lin_to_xyz_d65(lin)).map(rec2020_gamma),
        }
    }
}

// The predefined RGB spaces of CSS Color 4 §10 (its sample code's
// matrices): linear light to CIE XYZ and back; D65 but for ProPhoto (D50).
const P3_TO_XYZ: [[f64; 3]; 3] = [
    [608_311.0 / 1_250_200.0, 189_793.0 / 714_400.0, 198_249.0 / 1_000_160.0],
    [35_783.0 / 156_275.0, 247_089.0 / 357_200.0, 198_249.0 / 2_500_400.0],
    [0.0, 32_229.0 / 714_400.0, 5_220_557.0 / 5_000_800.0],
];
const XYZ_TO_P3: [[f64; 3]; 3] = [
    [446_124.0 / 178_915.0, -333_277.0 / 357_830.0, -72_051.0 / 178_915.0],
    [-14_852.0 / 17_905.0, 63_121.0 / 35_810.0, 423.0 / 17_905.0],
    [11_844.0 / 330_415.0, -50_337.0 / 660_830.0, 316_169.0 / 330_415.0],
];
const A98_TO_XYZ: [[f64; 3]; 3] = [
    [573_536.0 / 994_567.0, 263_643.0 / 1_420_810.0, 187_206.0 / 994_567.0],
    [591_459.0 / 1_989_134.0, 6_239_551.0 / 9_945_670.0, 374_412.0 / 4_972_835.0],
    [53_769.0 / 1_989_134.0, 351_524.0 / 4_972_835.0, 4_929_758.0 / 4_972_835.0],
];
const XYZ_TO_A98: [[f64; 3]; 3] = [
    [1_829_569.0 / 896_150.0, -506_331.0 / 2_688_450.0, -308_931.0 / 896_150.0],
    [-851_781.0 / 878_810.0, 1_648_619.0 / 878_810.0, 36_519.0 / 878_810.0],
    [16_779.0 / 1_248_040.0, -147_721.0 / 1_248_040.0, 1_266_979.0 / 1_248_040.0],
];
const PROPHOTO_TO_XYZ_D50: [[f64; 3]; 3] = [
    [0.797_766_644_900_642_3, 0.135_181_297_400_533_08, 0.031_347_734_128_392_2],
    [0.288_074_828_819_401_3, 0.711_835_234_241_873, 0.000_089_936_938_725_64],
    [0.0, 0.0, 0.825_104_602_510_460_2],
];
const XYZ_D50_TO_PROPHOTO: [[f64; 3]; 3] = [
    [1.345_786_881_647_158_3, -0.255_572_087_379_794_64, -0.051_101_864_975_545_26],
    [-0.544_630_705_124_901_9, 1.508_247_742_845_146_8, 0.020_527_447_436_421_39],
    [0.0, 0.0, 1.211_967_545_638_945_2],
];
const REC2020_TO_XYZ: [[f64; 3]; 3] = [
    [63_426_534.0 / 99_577_255.0, 20_160_776.0 / 139_408_157.0, 47_086_771.0 / 278_816_314.0],
    [26_158_966.0 / 99_577_255.0, 472_592_308.0 / 697_040_785.0, 8_267_143.0 / 139_408_157.0],
    [0.0, 19_567_812.0 / 697_040_785.0, 295_819_943.0 / 278_816_314.0],
];
const XYZ_TO_REC2020: [[f64; 3]; 3] = [
    [30_757_411.0 / 17_917_100.0, -6_372_589.0 / 17_917_100.0, -4_539_589.0 / 17_917_100.0],
    [-19_765_991.0 / 29_648_200.0, 47_925_759.0 / 29_648_200.0, 467_509.0 / 29_648_200.0],
    [792_561.0 / 44_930_125.0, -1_921_689.0 / 44_930_125.0, 42_328_811.0 / 44_930_125.0],
];
fn prophoto_linear(c: f64) -> f64 {
    if c.abs() <= 16.0 / 512.0 { c / 16.0 } else { c.signum() * c.abs().powf(1.8) }
}
fn prophoto_gamma(c: f64) -> f64 {
    if c.abs() >= 1.0 / 512.0 { c.signum() * c.abs().powf(1.0 / 1.8) } else { 16.0 * c }
}
const REC2020_A: f64 = 1.099_296_826_809_44;
const REC2020_B: f64 = 0.018_053_968_510_807;
fn rec2020_linear(c: f64) -> f64 {
    if c.abs() < REC2020_B * 4.5 { c / 4.5 } else { c.signum() * ((c.abs() + REC2020_A - 1.0) / REC2020_A).powf(1.0 / 0.45) }
}
fn rec2020_gamma(c: f64) -> f64 {
    if c.abs() > REC2020_B { c.signum() * (REC2020_A * c.abs().powf(0.45) - (REC2020_A - 1.0)) } else { 4.5 * c }
}

fn mat(m: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}
fn linear(c: f64) -> f64 {
    let a = c.abs();
    if a <= 0.04045 { c / 12.92 } else { c.signum() * ((a + 0.055) / 1.055).powf(2.4) }
}
fn gamma(c: f64) -> f64 {
    let a = c.abs();
    if a > 0.003_130_8 { c.signum() * (1.055 * a.powf(1.0 / 2.4) - 0.055) } else { 12.92 * c }
}
fn lin_to_xyz_d65(c: [f64; 3]) -> [f64; 3] {
    mat(
        [
            [506_752.0 / 1_228_815.0, 87_881.0 / 245_763.0, 12_673.0 / 70_218.0],
            [87_098.0 / 409_605.0, 175_762.0 / 245_763.0, 12_673.0 / 175_545.0],
            [7_918.0 / 409_605.0, 87_881.0 / 737_289.0, 1_001_167.0 / 1_053_270.0],
        ],
        c,
    )
}
fn xyz_d65_to_lin(c: [f64; 3]) -> [f64; 3] {
    mat(
        [
            [12_831.0 / 3_959.0, -329.0 / 214.0, -1_974.0 / 3_959.0],
            [-851_781.0 / 878_810.0, 1_648_619.0 / 878_810.0, 36_519.0 / 878_810.0],
            [705.0 / 12_673.0, -2_585.0 / 12_673.0, 705.0 / 667.0],
        ],
        c,
    )
}
fn d50_to_d65(c: [f64; 3]) -> [f64; 3] {
    mat(
        [
            [0.955_473_421_488_075, -0.023_098_454_948_164_4, 0.063_259_243_200_570_7],
            [-0.028_369_709_333_863_7, 1.009_995_398_081_6, 0.021_041_441_191_917_3],
            [0.012_314_014_864_481, -0.020_507_649_298_898_96, 1.330_365_926_242_124],
        ],
        c,
    )
}
fn d65_to_d50(c: [f64; 3]) -> [f64; 3] {
    mat([[1.047_929_8, 0.022_946_8, -0.050_192_2], [0.029_627_8, 0.990_434_4, -0.017_073_8], [-0.009_243_0, 0.015_055_2, 0.751_874_3]], c)
}
const D50: [f64; 3] = [0.3457 / 0.3585, 1.0, (1.0 - 0.3457 - 0.3585) / 0.3585];
const LAB_E: f64 = 216.0 / 24_389.0;
const LAB_K: f64 = 24_389.0 / 27.0;
fn lab_to_xyz_d50([l, a, b]: [f64; 3]) -> [f64; 3] {
    let f1 = (l + 16.0) / 116.0;
    let (f0, f2) = (a / 500.0 + f1, f1 - b / 200.0);
    let x = if f0.powi(3) > LAB_E { f0.powi(3) } else { (116.0 * f0 - 16.0) / LAB_K };
    let y = if l > LAB_K * LAB_E { f1.powi(3) } else { l / LAB_K };
    let z = if f2.powi(3) > LAB_E { f2.powi(3) } else { (116.0 * f2 - 16.0) / LAB_K };
    [x * D50[0], y * D50[1], z * D50[2]]
}
fn xyz_d50_to_lab(c: [f64; 3]) -> [f64; 3] {
    let f = |v: f64| if v > LAB_E { v.cbrt() } else { (LAB_K * v + 16.0) / 116.0 };
    let [x, y, z] = [f(c[0] / D50[0]), f(c[1] / D50[1]), f(c[2] / D50[2])];
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}
fn oklab_to_lin(c: [f64; 3]) -> [f64; 3] {
    let lms = mat(
        [[1.0, 0.396_337_777_4, 0.215_803_757_3], [1.0, -0.105_561_345_8, -0.063_854_172_8], [1.0, -0.089_484_177_5, -1.291_485_548]],
        c,
    )
    .map(|v| v * v * v);
    mat(
        [
            [4.076_741_662_1, -3.307_711_591_3, 0.230_969_929_2],
            [-1.268_438_004_6, 2.609_757_401_1, -0.341_319_396_5],
            [-0.004_196_086_3, -0.703_418_614_7, 1.707_614_701],
        ],
        lms,
    )
}
fn lin_to_oklab(c: [f64; 3]) -> [f64; 3] {
    let lms = mat(
        [
            [0.412_221_470_8, 0.536_332_536_3, 0.051_445_992_9],
            [0.211_903_498_2, 0.680_699_545_1, 0.107_396_956_6],
            [0.088_302_461_9, 0.281_718_837_6, 0.629_978_700_5],
        ],
        c,
    )
    .map(f64::cbrt);
    mat(
        [
            [0.210_454_255_3, 0.793_617_785, -0.004_072_046_8],
            [1.977_998_495_1, -2.428_592_205, 0.450_593_709_9],
            [0.025_904_037_1, 0.782_771_766_2, -0.808_675_766],
        ],
        lms,
    )
}
fn polar_to_rect([l, c, h]: [f64; 3]) -> [f64; 3] {
    let h = h.to_radians();
    [l, c * h.cos(), c * h.sin()]
}
fn rect_to_polar([l, a, b]: [f64; 3]) -> [f64; 3] {
    let c = a.hypot(b);
    // An achromatic colour has a missing (powerless) hue: NaN here.
    let h = if c < 1e-4 { f64::NAN } else { b.atan2(a).to_degrees().rem_euclid(360.0) };
    [l, c, h]
}

#[allow(clippy::cast_possible_truncation)]
fn to_rgba(c: [f64; 3], alpha: f64) -> Rgba {
    let ch = |v: f64| clamp_u8((v.clamp(0.0, 1.0) * 255.0) as f32);
    Rgba { r: ch(c[0]), g: ch(c[1]), b: ch(c[2]), a: ch(alpha) }
}

/// The components of `lab()`/`lch()`/`oklab()`/`oklch()` (modern syntax:
/// space-separated, `/ alpha`; `none` is zero) and the alpha (0–1).
fn space_args(args: &[Token], space: ColorSpace) -> Option<([f64; 3], f64)> {
    let parts: Vec<&Token> = args.iter().filter(|t| !matches!(t, Token::Whitespace)).collect();
    let (comps, alpha) = match parts.iter().position(|t| matches!(t, Token::Delim('/'))) {
        Some(i) => (&parts[..i], parts.get(i + 1..).filter(|a| a.len() == 1).map(|a| a[0])),
        None => (&parts[..], None),
    };
    if comps.len() != 3 || (parts.iter().any(|t| matches!(t, Token::Delim('/'))) && alpha.is_none()) {
        return None;
    }
    // What 100% means for each component.
    let full: [f64; 3] = match space {
        ColorSpace::Lab => [100.0, 125.0, 125.0],
        ColorSpace::Lch => [100.0, 150.0, 1.0],
        ColorSpace::Oklab => [1.0, 0.4, 0.4],
        ColorSpace::Oklch => [1.0, 0.4, 1.0],
        // `color()`'s spaces: 100% is 1 (CSS Color 4 §10.1).
        _ => [1.0, 1.0, 1.0],
    };
    let mut c = [0.0; 3];
    for (i, t) in comps.iter().enumerate() {
        c[i] = match t {
            Token::Ident(n) if n.eq_ignore_ascii_case("none") => 0.0,
            Token::Number { value, .. } => f64::from(*value),
            Token::Percentage(p) if space.hue() != Some(i) => f64::from(*p) / 100.0 * full[i],
            Token::Dimension { value, unit } if space.hue() == Some(i) => {
                let v = f64::from(*value);
                match unit.to_ascii_lowercase().as_str() {
                    "deg" => v,
                    "turn" => v * 360.0,
                    "rad" => v.to_degrees(),
                    "grad" => v * 0.9,
                    _ => return None,
                }
            }
            _ => return None,
        };
    }
    // `color()`'s components are not clamped: out of the range they
    // are out of gamut, and clipped only when drawn.
    if matches!(space, ColorSpace::Lab | ColorSpace::Lch) {
        c[0] = c[0].clamp(0.0, 100.0);
    } else if matches!(space, ColorSpace::Oklab | ColorSpace::Oklch) {
        c[0] = c[0].clamp(0.0, 1.0);
    }
    if let Some(h) = space.hue() {
        c[1] = c[1].max(0.0);
        c[h] = c[h].rem_euclid(360.0);
    }
    let alpha = match alpha {
        None => 1.0,
        Some(Token::Number { value, .. }) => f64::from(*value),
        Some(Token::Percentage(p)) => f64::from(*p) / 100.0,
        Some(Token::Ident(n)) if n.eq_ignore_ascii_case("none") => 0.0,
        _ => return None,
    };
    Some((c, alpha.clamp(0.0, 1.0)))
}

/// `color(<space> <c> <c> <c> [/ <alpha>]?)` (CSS Color 4 §10.1): the
/// predefined RGB spaces and XYZ, numbers, percentages or `none`;
/// converted to sRGB and clipped to its gamut when drawn.
fn color_fn(args: &[Token]) -> Option<Rgba> {
    let mut rest = args.iter().skip_while(|t| matches!(t, Token::Whitespace));
    let Some(Token::Ident(name)) = rest.next() else { return None };
    let space = ColorSpace::from_name(name)?;
    if matches!(space, ColorSpace::Lab | ColorSpace::Lch | ColorSpace::Oklab | ColorSpace::Oklch) {
        return None;
    }
    let comps: Vec<Token> = rest.cloned().collect();
    let (c, alpha) = space_args(&comps, space)?;
    Some(to_rgba(space.to_srgb(c), alpha))
}

/// `color-mix(in <space> [<hue> hue]?, <color> <pct>?, <color> <pct>?)`
/// (CSS Color 5 §2): premultiplied interpolation; polar spaces take the
/// shorter hue arc. `currentcolor` cannot be mixed at parse time.
fn color_mix(args: &[Token]) -> Option<Rgba> {
    let mut groups: Vec<&[Token]> = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    for (i, t) in args.iter().enumerate() {
        match t {
            Token::Function(_) | Token::LeftParen => depth += 1,
            Token::RightParen => depth = depth.saturating_sub(1),
            Token::Comma if depth == 0 => {
                groups.push(&args[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    groups.push(&args[start..]);
    let [method, a, b] = groups.as_slice() else { return None };
    let words: Vec<String> =
        method.iter().filter_map(|t| if let Token::Ident(s) = t { Some(s.to_ascii_lowercase()) } else { None }).collect();
    if words.first().map(String::as_str) != Some("in") {
        return None;
    }
    let space = ColorSpace::from_name(words.get(1)?)?;
    let longer = words.get(2).map(String::as_str) == Some("longer");
    let item = |toks: &[Token]| -> Option<(Rgba, Option<f64>)> {
        let mut p = Parser::new(toks);
        p.skip_ws();
        let mut pct = None;
        if let Some(Token::Percentage(v)) = p.peek() {
            pct = Some(f64::from(*v) / 100.0);
            p.next();
        }
        p.skip_ws();
        let Color::Rgba(c) = parse_color(&mut p)? else { return None };
        p.skip_ws();
        if pct.is_none()
            && let Some(Token::Percentage(v)) = p.peek()
        {
            pct = Some(f64::from(*v) / 100.0);
            p.next();
        }
        p.skip_ws();
        p.is_exhausted().then_some((c, pct))
    };
    let ((c1, p1), (c2, p2)) = (item(a)?, item(b)?);
    // CSS Color 5 §2.1 percentage normalisation.
    let (p1, p2) = match (p1, p2) {
        (None, None) => (0.5, 0.5),
        (Some(x), None) => (x, 1.0 - x),
        (None, Some(y)) => (1.0 - y, y),
        (Some(x), Some(y)) => (x, y),
    };
    if !(0.0..=1.0).contains(&p1) || !(0.0..=1.0).contains(&p2) {
        return None;
    }
    let sum = p1 + p2;
    if sum <= 0.0 {
        return None;
    }
    let (w1, w2, alpha_mult) = (p1 / sum, p2 / sum, sum.min(1.0));
    let coords = |c: Rgba| (space.coords_from_srgb([c.r, c.g, c.b].map(|v| f64::from(v) / 255.0)), f64::from(c.a) / 255.0);
    let ((mut x1, a1), (mut x2, a2)) = (coords(c1), coords(c2));
    // A missing hue (or a transparent colour's components) takes the
    // other colour's (CSS Color 4 §12.4).
    if let Some(h) = space.hue() {
        if x1[h].is_nan() {
            x1[h] = if x2[h].is_nan() { 0.0 } else { x2[h] };
        }
        if x2[h].is_nan() {
            x2[h] = x1[h];
        }
        let d = x2[h] - x1[h];
        let shorter = if d > 180.0 {
            -360.0
        } else if d < -180.0 {
            360.0
        } else {
            0.0
        };
        let adjust = if longer { if d.abs() < 180.0 && d != 0.0 { -d.signum() * 360.0 } else { 0.0 } } else { shorter };
        x2[h] += adjust;
    }
    if a1 == 0.0 {
        x1 = x2;
    }
    if a2 == 0.0 {
        x2 = x1;
    }
    let alpha = a1 * w1 + a2 * w2;
    let mut out = [0.0; 3];
    for i in 0..3 {
        out[i] = if Some(i) == space.hue() {
            (x1[i] * w1 + x2[i] * w2).rem_euclid(360.0)
        } else if alpha > 0.0 {
            (x1[i] * a1 * w1 + x2[i] * a2 * w2) / alpha
        } else {
            x1[i] * w1 + x2[i] * w2
        };
    }
    Some(to_rgba(space.to_srgb(out), alpha * alpha_mult))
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
        Token::Function(name) if is_math_function(name) => match parse_math_function(name, p.function_args())? {
            (node, CalcKind::Dimension { percent: false }) => Some(Length::Calc(Arc::new(node))),
            _ => None,
        },
        _ => None,
    })
}

/// Parses `<length-percentage>`.
pub fn parse_length_percentage(p: &mut Parser<'_>) -> Option<LengthPercentage> {
    match p.peek() {
        Some(Token::Percentage(v)) => {
            let v = *v;
            p.next();
            return Some(LengthPercentage::Percent(v));
        }
        Some(Token::Function(name)) if is_math_function(name) => {
            return p.try_parse(|p| {
                let Some(Token::Function(name)) = p.next() else { return None };
                match parse_math_function(name, p.function_args())? {
                    (node, CalcKind::Dimension { percent: true }) => Some(LengthPercentage::Calc(Arc::new(node))),
                    (node, CalcKind::Dimension { percent: false }) => Some(LengthPercentage::Length(Length::Calc(Arc::new(node)))),
                    (_, CalcKind::Number) => None,
                }
            });
        }
        _ => {}
    }
    parse_length(p).map(LengthPercentage::Length)
}

/// Parses `<number>`, including a number-valued math function, which is
/// evaluated immediately (it needs no context).
pub fn parse_number(p: &mut Parser<'_>) -> Option<f32> {
    p.try_parse(|p| match p.next()? {
        Token::Number { value, .. } => Some(*value),
        Token::Function(name) if is_math_function(name) => match parse_math_function(name, p.function_args())? {
            (node, CalcKind::Number) => Some(node.eval_number()),
            _ => None,
        },
        _ => None,
    })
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

    fn rgba(s: &str) -> Rgba {
        match color(s) {
            Some(Color::Rgba(c)) => c,
            other => panic!("{s}: {other:?}"),
        }
    }

    /// Within two steps per channel: Tailwind's hex fallbacks are
    /// gamut-mapped, and colours at the sRGB edge (red's r = 255,
    /// emerald's r = 0) shift a little against clipping.
    fn close(a: Rgba, b: Rgba) -> bool {
        a.r.abs_diff(b.r) <= 2 && a.g.abs_diff(b.g) <= 2 && a.b.abs_diff(b.b) <= 2 && a.a.abs_diff(b.a) <= 2
    }

    #[test]
    fn color_4_spaces_match_their_srgb_equivalents() {
        // Tailwind 4 ships each colour as lab() with a hex fallback.
        for (lab, hex) in [
            ("lab(55.4814% 75.0732 48.8528)", "#fb2c36"),
            ("lab(44.0605% 29.0279 -86.0352)", "#155dfc"),
            ("lab(66.9756% -58.27 19.5419)", "#00bb7f"),
        ] {
            assert!(close(rgba(lab), rgba(hex)), "{lab} = {:?}, want {hex}", rgba(lab));
        }
        assert!(close(rgba("oklch(20.5% 0 0)"), rgba("#171717")));
        // Out of the sRGB gamut, components are clipped (Tailwind's hex
        // fallback for this one is gamut-mapped: #ffe02a).
        assert_eq!(rgba("lab(89.7033% -.480294 84.4917)"), Rgba::rgb(255, 223, 32));
        assert!(close(rgba("oklch(62.8% 0.2577 29.23)"), Rgba::rgb(255, 0, 0)));
        assert!(close(rgba("oklab(0.628 0.2249 0.1258)"), Rgba::rgb(255, 0, 0)));
        assert!(close(rgba("lch(54.29% 106.84 40.85deg)"), Rgba::rgb(255, 0, 0)));
        assert_eq!(rgba("oklch(1 0 none / 50%)").a, 128);
        assert!(color("lab(50% 1)").is_none() && color("oklch(50% 0 0 /)").is_none());
    }

    #[test]
    fn color_mix() {
        assert_eq!(rgba("color-mix(in oklab, black 40%, transparent)"), Rgba { r: 0, g: 0, b: 0, a: 102 });
        assert!(
            close(rgba("color-mix(in oklab,#155dfc 50%,transparent)"), Rgba { r: 0x15, g: 0x5d, b: 0xfc, a: 128 }),
            "premultiplied: the colour keeps its hue"
        );
        assert_eq!(rgba("color-mix(in srgb, red, blue)"), Rgba::rgb(128, 0, 128));
        assert_eq!(rgba("color-mix(in srgb, red 25%, blue)"), Rgba::rgb(64, 0, 191));
        assert_eq!(rgba("color-mix(in srgb, red 20%, blue 20%)").a, 102, "percentages under 100% scale alpha");
        // oklch takes the shorter hue arc: red (29°) to blue (264°) passes 327° (magenta).
        let m = rgba("color-mix(in oklch, red, blue)");
        assert!(m.r > 150 && m.b > 150 && m.g < 60, "{m:?}");
        assert!(color("color-mix(in oklab, currentcolor 50%, transparent)").is_none());
        assert!(color("color-mix(red, blue)").is_none());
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
