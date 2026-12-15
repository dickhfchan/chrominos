//! `clip-path` (CSS Masking 1 §5.1) and the basic shapes it takes (CSS
//! Shapes 1 §3: `circle()`, `ellipse()`, `polygon()`, `inset()`,
//! `xywh()`, `rect()`, `path()`), with an optional `<geometry-box>`
//! reference box, or a `url()` reference to an SVG `<clipPath>`.
//! Blink: `css/properties/css_parsing_utils` (`ConsumeBasicShape`) and
//! `core/svg/svg_path_parser`.

use std::sync::Arc;

use crate::background::BgPosition;
use crate::tokenizer::Token;
use crate::values::{Length, LengthPercentage, Parser, parse_length_percentage};

/// `circle()`/`ellipse()` radii (`<shape-radius>`).
#[derive(Clone, Debug, PartialEq)]
pub enum ShapeRadius {
    /// `closest-side` (the default).
    ClosestSide,
    /// `farthest-side`.
    FarthestSide,
    /// A non-negative length or percentage.
    Length(LengthPercentage),
}

/// Corner radii after `round`: (horizontal, vertical) for top-left,
/// top-right, bottom-right, bottom-left (as `border-radius`).
pub type ShapeRadii = [(LengthPercentage, LengthPercentage); 4];

/// A basic shape (CSS Shapes 1 §3.1).
#[derive(Clone, Debug, PartialEq)]
pub enum BasicShape {
    /// `circle(<radius>? [at <position>]?)`.
    Circle {
        /// The radius.
        radius: ShapeRadius,
        /// The centre (`None`: the reference box's centre, not serialised).
        at: Option<BgPosition>,
    },
    /// `ellipse([<radius>{2}]? [at <position>]?)`.
    Ellipse {
        /// Horizontal radius.
        rx: ShapeRadius,
        /// Vertical radius.
        ry: ShapeRadius,
        /// The centre.
        at: Option<BgPosition>,
    },
    /// `polygon(<fill-rule>?, [<x> <y>]#)`.
    Polygon {
        /// `evenodd` (else `nonzero`).
        evenodd: bool,
        /// The vertices.
        points: Vec<(LengthPercentage, LengthPercentage)>,
    },
    /// `inset(<length-percentage>{1,4} [round <border-radius>]?)`: top,
    /// right, bottom, left.
    Inset {
        /// The insets.
        sides: [LengthPercentage; 4],
        /// The corners (all zero when not rounded).
        radii: Box<ShapeRadii>,
    },
    /// `xywh(x y width height [round …]?)`.
    Xywh {
        /// x, y, width, height.
        rect: [LengthPercentage; 4],
        /// The corners.
        radii: Box<ShapeRadii>,
    },
    /// `rect(top right bottom left [round …]?)`, edges from the top or left
    /// edge (`None`: `auto`, the reference box's own edge).
    Rect {
        /// Top, right, bottom, left.
        edges: [Option<LengthPercentage>; 4],
        /// The corners.
        radii: Box<ShapeRadii>,
    },
    /// `path(<fill-rule>?, <string>)`: SVG path data.
    Path {
        /// `evenodd` (else `nonzero`).
        evenodd: bool,
        /// The commands, made absolute.
        segments: Arc<[PathSegment]>,
    },
}

/// One SVG path command (SVG 2 §9.3) in absolute coordinates; the
/// shorthand forms (`H`, `V`, `S`, `T`) are kept, as Chrome serialises
/// them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathSegment {
    /// `M x y`.
    Move(f32, f32),
    /// `L x y`.
    Line(f32, f32),
    /// `H x`.
    Horizontal(f32),
    /// `V y`.
    Vertical(f32),
    /// `C x1 y1 x2 y2 x y`.
    Cubic([f32; 6]),
    /// `S x2 y2 x y`.
    SmoothCubic([f32; 4]),
    /// `Q x1 y1 x y`.
    Quad([f32; 4]),
    /// `T x y`.
    SmoothQuad(f32, f32),
    /// `A rx ry angle large-arc sweep x y`.
    Arc {
        /// Radii.
        rx: f32,
        /// Vertical radius.
        ry: f32,
        /// x-axis rotation, degrees.
        angle: f32,
        /// The large-arc flag.
        large: bool,
        /// The sweep flag.
        sweep: bool,
        /// End point.
        x: f32,
        /// End point.
        y: f32,
    },
    /// `Z`.
    Close,
}

/// The reference box of a shape (`<geometry-box>`, CSS Masking 1 §5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeometryBox {
    /// `margin-box`.
    MarginBox,
    /// `border-box` (the default).
    BorderBox,
    /// `padding-box`.
    PaddingBox,
    /// `content-box`.
    ContentBox,
    /// `fill-box` (the content box for CSS boxes).
    FillBox,
    /// `stroke-box` (the border box for CSS boxes).
    StrokeBox,
    /// `view-box` (the border box for CSS boxes).
    ViewBox,
}

impl GeometryBox {
    /// The keyword.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::MarginBox => "margin-box",
            Self::BorderBox => "border-box",
            Self::PaddingBox => "padding-box",
            Self::ContentBox => "content-box",
            Self::FillBox => "fill-box",
            Self::StrokeBox => "stroke-box",
            Self::ViewBox => "view-box",
        }
    }

    fn parse(p: &mut Parser<'_>) -> Option<Self> {
        p.try_parse(|p| {
            Some(match p.ident()?.as_str() {
                "margin-box" => Self::MarginBox,
                "border-box" => Self::BorderBox,
                "padding-box" => Self::PaddingBox,
                "content-box" => Self::ContentBox,
                "fill-box" => Self::FillBox,
                "stroke-box" => Self::StrokeBox,
                "view-box" => Self::ViewBox,
                _ => return None,
            })
        })
    }
}

/// A `clip-path` value.
#[derive(Clone, Debug, PartialEq)]
pub enum ClipPathValue {
    /// `none`.
    None,
    /// `url(…)`: an SVG `<clipPath>` element.
    Url(String),
    /// A basic shape and/or a reference box (at least one of them).
    Shape {
        /// The shape (`None`: the reference box itself).
        shape: Option<BasicShape>,
        /// The reference box as written.
        reference: Option<GeometryBox>,
    },
}

/// Parses a `clip-path` value.
pub fn clip_path(p: &mut Parser<'_>) -> Option<ClipPathValue> {
    if p.keyword("none") {
        return Some(ClipPathValue::None);
    }
    if let Some(Token::Function(f)) = p.peek()
        && f.eq_ignore_ascii_case("url")
    {
        p.next();
        let mut args = Parser::new(p.function_args());
        let url = match args.next()? {
            Token::String(s) | Token::Ident(s) => s.clone(),
            _ => return None,
        };
        return args.is_exhausted().then_some(ClipPathValue::Url(url));
    }
    let mut shape = None;
    let mut reference = None;
    for _ in 0..2 {
        if reference.is_none()
            && let Some(b) = GeometryBox::parse(p)
        {
            reference = Some(b);
            continue;
        }
        if shape.is_none()
            && let Some(s) = p.try_parse(basic_shape)
        {
            shape = Some(s);
            continue;
        }
        break;
    }
    (shape.is_some() || reference.is_some()).then_some(ClipPathValue::Shape { shape, reference })
}

/// Parses one `<basic-shape>` function.
pub fn basic_shape(p: &mut Parser<'_>) -> Option<BasicShape> {
    let Token::Function(name) = p.next()? else { return None };
    let name = name.to_ascii_lowercase();
    let mut a = Parser::new(p.function_args());
    let shape = match name.as_str() {
        "circle" => {
            let radius = a.try_parse(radius).unwrap_or(ShapeRadius::ClosestSide);
            BasicShape::Circle { radius, at: at_position(&mut a)? }
        }
        "ellipse" => {
            let (rx, ry) = match a.try_parse(radius) {
                Some(rx) => (rx, radius(&mut a)?),
                None => (ShapeRadius::ClosestSide, ShapeRadius::ClosestSide),
            };
            BasicShape::Ellipse { rx, ry, at: at_position(&mut a)? }
        }
        "polygon" => {
            let evenodd = fill_rule(&mut a)?;
            let mut points = Vec::new();
            loop {
                let x = parse_length_percentage(&mut a)?;
                let y = parse_length_percentage(&mut a)?;
                points.push((x, y));
                match a.next() {
                    None => break,
                    Some(Token::Comma) => {}
                    Some(_) => return None,
                }
            }
            BasicShape::Polygon { evenodd, points }
        }
        "inset" => {
            let mut given = Vec::new();
            while given.len() < 4
                && let Some(v) = a.try_parse(parse_length_percentage)
            {
                given.push(v);
            }
            let sides = four(&given)?;
            BasicShape::Inset { sides, radii: Box::new(round(&mut a)?) }
        }
        "xywh" => {
            let x = parse_length_percentage(&mut a)?;
            let y = parse_length_percentage(&mut a)?;
            let w = a.try_parse(parse_length_percentage).filter(|v| !negative(v))?;
            let h = a.try_parse(parse_length_percentage).filter(|v| !negative(v))?;
            BasicShape::Xywh { rect: [x, y, w, h], radii: Box::new(round(&mut a)?) }
        }
        "rect" => {
            let mut edges: [Option<LengthPercentage>; 4] = Default::default();
            for e in &mut edges {
                *e = if a.keyword("auto") { None } else { Some(parse_length_percentage(&mut a)?) };
            }
            BasicShape::Rect { edges, radii: Box::new(round(&mut a)?) }
        }
        "path" => {
            let evenodd = fill_rule(&mut a)?;
            let Some(Token::String(d)) = a.next() else { return None };
            let segments = parse_path_data(d)?;
            BasicShape::Path { evenodd, segments: Arc::from(segments) }
        }
        _ => return None,
    };
    a.is_exhausted().then_some(shape)
}

/// `[nonzero | evenodd] ,` at the start of `polygon()`/`path()`: whether
/// it is `evenodd`.
fn fill_rule(a: &mut Parser<'_>) -> Option<bool> {
    let rule = a.try_parse(|a| {
        let even = match a.ident()?.as_str() {
            "evenodd" => true,
            "nonzero" => false,
            _ => return None,
        };
        matches!(a.next()?, Token::Comma).then_some(even)
    });
    Some(rule.unwrap_or(false))
}

fn radius(a: &mut Parser<'_>) -> Option<ShapeRadius> {
    if a.keyword("closest-side") {
        return Some(ShapeRadius::ClosestSide);
    }
    if a.keyword("farthest-side") {
        return Some(ShapeRadius::FarthestSide);
    }
    let v = a.try_parse(parse_length_percentage)?;
    (!negative(&v)).then_some(ShapeRadius::Length(v))
}

/// `[at <position>]?`: `Some(None)` when absent.
#[allow(clippy::option_option)]
fn at_position(a: &mut Parser<'_>) -> Option<Option<BgPosition>> {
    if !a.keyword("at") {
        return Some(None);
    }
    crate::background::shape_position(a).map(Some)
}

/// `[round <'border-radius'>]?`.
fn round(a: &mut Parser<'_>) -> Option<ShapeRadii> {
    let zero = LengthPercentage::Length(Length::ZERO);
    if !a.keyword("round") {
        return Some(std::array::from_fn(|_| (zero.clone(), zero.clone())));
    }
    let list = |a: &mut Parser<'_>| -> Option<Vec<LengthPercentage>> {
        let mut v = Vec::new();
        while v.len() < 4
            && let Some(r) = a.try_parse(parse_length_percentage)
        {
            if negative(&r) {
                return None;
            }
            v.push(r);
        }
        (!v.is_empty()).then_some(v)
    };
    let h = list(a)?;
    let v = if a.try_parse(|a| matches!(a.next()?, Token::Delim('/')).then_some(())).is_some() { list(a)? } else { h.clone() };
    let (h, v) = (four(&h)?, four(&v)?);
    Some(std::array::from_fn(|i| (h[i].clone(), v[i].clone())))
}

/// One to four values expanded as `margin` (top, right = top, bottom =
/// top, left = right).
fn four(given: &[LengthPercentage]) -> Option<[LengthPercentage; 4]> {
    let get = |i: usize| given.get(i).or_else(|| given.get(if i == 3 { 1 } else { 0 })).or_else(|| given.first()).cloned();
    Some([get(0)?, get(1)?, get(2)?, get(3)?])
}

fn negative(v: &LengthPercentage) -> bool {
    match v {
        LengthPercentage::Percent(p) => *p < 0.0,
        LengthPercentage::Length(l) => match l {
            Length::Px(v)
            | Length::Em(v)
            | Length::Rem(v)
            | Length::Ex(v)
            | Length::Ch(v)
            | Length::Vw(v)
            | Length::Vh(v)
            | Length::Vmin(v)
            | Length::Vmax(v) => *v < 0.0,
            Length::Calc(_) => false,
        },
        LengthPercentage::Calc(_) => false,
    }
}

/// Parses SVG path data (SVG 2 §9.3.9), making every command absolute.
/// `None` for empty or malformed data (Chrome then drops the declaration).
#[must_use]
pub fn parse_path_data(d: &str) -> Option<Vec<PathSegment>> {
    let b = d.as_bytes();
    let mut i = 0;
    let ws = |i: &mut usize| {
        while *i < b.len() && matches!(b[*i], b' ' | b'\t' | b'\n' | b'\r' | b'\x0c') {
            *i += 1;
        }
    };
    let comma_ws = |i: &mut usize| {
        ws(i);
        if *i < b.len() && b[*i] == b',' {
            *i += 1;
            ws(i);
        }
    };
    let number = |i: &mut usize| -> Option<f32> {
        let start = *i;
        if *i < b.len() && matches!(b[*i], b'+' | b'-') {
            *i += 1;
        }
        let mut digits = false;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
            digits = true;
        }
        if *i < b.len() && b[*i] == b'.' {
            *i += 1;
            while *i < b.len() && b[*i].is_ascii_digit() {
                *i += 1;
                digits = true;
            }
        }
        if !digits {
            *i = start;
            return None;
        }
        if *i < b.len() && matches!(b[*i], b'e' | b'E') {
            let save = *i;
            *i += 1;
            if *i < b.len() && matches!(b[*i], b'+' | b'-') {
                *i += 1;
            }
            let exp_start = *i;
            while *i < b.len() && b[*i].is_ascii_digit() {
                *i += 1;
            }
            if *i == exp_start {
                *i = save;
            }
        }
        d[start..*i].parse().ok()
    };
    let flag = |i: &mut usize| -> Option<bool> {
        let f = match b.get(*i)? {
            b'0' => false,
            b'1' => true,
            _ => return None,
        };
        *i += 1;
        Some(f)
    };
    let mut out = Vec::new();
    let (mut cx, mut cy) = (0.0f32, 0.0f32);
    let (mut sx, mut sy) = (0.0f32, 0.0f32);
    ws(&mut i);
    let mut cmd: Option<u8> = None;
    while i < b.len() {
        let c = b[i];
        let explicit = c.is_ascii_alphabetic();
        let op = if explicit {
            i += 1;
            ws(&mut i);
            c
        } else {
            // Implicit repetition: after a moveto, further pairs are linetos.
            match cmd? {
                b'M' => b'L',
                b'm' => b'l',
                b'Z' | b'z' => return None,
                other => other,
            }
        };
        if cmd.is_none() && !matches!(op, b'M' | b'm') {
            return None;
        }
        let rel = op.is_ascii_lowercase();
        let (ox, oy) = if rel { (cx, cy) } else { (0.0, 0.0) };
        let n = |i: &mut usize| {
            let v = number(i);
            comma_ws(i);
            v
        };
        match op.to_ascii_uppercase() {
            b'Z' => {
                out.push(PathSegment::Close);
                (cx, cy) = (sx, sy);
            }
            b'M' => {
                let (x, y) = (n(&mut i)? + ox, n(&mut i)? + oy);
                out.push(PathSegment::Move(x, y));
                (cx, cy, sx, sy) = (x, y, x, y);
            }
            b'L' => {
                let (x, y) = (n(&mut i)? + ox, n(&mut i)? + oy);
                out.push(PathSegment::Line(x, y));
                (cx, cy) = (x, y);
            }
            b'H' => {
                cx = n(&mut i)? + ox;
                out.push(PathSegment::Horizontal(cx));
            }
            b'V' => {
                cy = n(&mut i)? + oy;
                out.push(PathSegment::Vertical(cy));
            }
            b'C' => {
                let v = [n(&mut i)? + ox, n(&mut i)? + oy, n(&mut i)? + ox, n(&mut i)? + oy, n(&mut i)? + ox, n(&mut i)? + oy];
                out.push(PathSegment::Cubic(v));
                (cx, cy) = (v[4], v[5]);
            }
            b'S' => {
                let v = [n(&mut i)? + ox, n(&mut i)? + oy, n(&mut i)? + ox, n(&mut i)? + oy];
                out.push(PathSegment::SmoothCubic(v));
                (cx, cy) = (v[2], v[3]);
            }
            b'Q' => {
                let v = [n(&mut i)? + ox, n(&mut i)? + oy, n(&mut i)? + ox, n(&mut i)? + oy];
                out.push(PathSegment::Quad(v));
                (cx, cy) = (v[2], v[3]);
            }
            b'T' => {
                let (x, y) = (n(&mut i)? + ox, n(&mut i)? + oy);
                out.push(PathSegment::SmoothQuad(x, y));
                (cx, cy) = (x, y);
            }
            b'A' => {
                let rx = n(&mut i)?;
                let ry = n(&mut i)?;
                let angle = n(&mut i)?;
                let large = flag(&mut i)?;
                comma_ws(&mut i);
                let sweep = flag(&mut i)?;
                comma_ws(&mut i);
                let (x, y) = (n(&mut i)? + ox, n(&mut i)? + oy);
                if rx < 0.0 || ry < 0.0 {
                    return None;
                }
                out.push(PathSegment::Arc { rx, ry, angle, large, sweep, x, y });
                (cx, cy) = (x, y);
            }
            _ => return None,
        }
        cmd = Some(op);
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenizer::tokenize;

    fn parse(s: &str) -> Option<ClipPathValue> {
        let toks = tokenize(s);
        let mut p = Parser::new(&toks);
        let v = clip_path(&mut p)?;
        p.is_exhausted().then_some(v)
    }

    #[test]
    fn shapes_parse() {
        assert!(parse("circle(0)").is_some());
        assert!(parse("circle()").is_some());
        assert!(parse("circle(-1px)").is_none());
        assert!(parse("ellipse(10px)").is_none());
        assert!(parse("polygon()").is_none());
        assert!(parse("polygon(evenodd, 0 0, 1px 1px)").is_some());
        assert!(parse("inset(1px round 2px / 3px)").is_some());
        assert!(parse("circle(1px) inset(1px)").is_none());
        assert!(parse("content-box circle(1px)").is_some());
        assert!(parse("margin-box").is_some());
        assert!(parse("url(#a) border-box").is_none());
        assert!(parse("path('')").is_none());
        assert_eq!(parse("url(#a)"), Some(ClipPathValue::Url("#a".into())));
    }

    #[test]
    fn path_data_becomes_absolute() {
        let segs = parse_path_data("m 5 5 10 10 h 1 z m 1 1").unwrap();
        assert_eq!(
            segs,
            vec![
                PathSegment::Move(5.0, 5.0),
                PathSegment::Line(15.0, 15.0),
                PathSegment::Horizontal(16.0),
                PathSegment::Close,
                PathSegment::Move(6.0, 6.0)
            ]
        );
        assert_eq!(parse_path_data("M0,0L-.5.5").unwrap()[1], PathSegment::Line(-0.5, 0.5));
        assert_eq!(parse_path_data("M0 0A1 1 0 0110 10").unwrap()[1], PathSegment::Arc {
            rx: 1.0,
            ry: 1.0,
            angle: 0.0,
            large: false,
            sweep: true,
            x: 10.0,
            y: 10.0
        });
        assert!(parse_path_data("L 1 1").is_none());
        assert!(parse_path_data("M 1").is_none());
    }
}
