//! Background layers (CSS Backgrounds 3 §2–3) and gradients (CSS Images 3
//! §3): `background-image`, `background-clip`, `background-origin` and the
//! layers of the `background` shorthand.
//!
//! Only gradients are rendered as images; a `url()` layer parses (so the
//! declaration is not dropped) and paints nothing yet.

use crate::properties::angle;
use crate::tokenizer::Token;
use crate::values::{Color, LengthPercentage, Parser, parse_color, parse_length_percentage};

/// One layer's image.
#[derive(Clone, Debug, PartialEq)]
pub enum BgImage {
    /// `none`.
    None,
    /// `url()`, `image-set()` and other images: not rendered yet.
    Unsupported,
    /// A gradient.
    Gradient(Gradient),
}

/// A `linear-gradient()`/`radial-gradient()` (and `repeating-` forms).
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    /// Geometry.
    pub kind: GradientKind,
    /// Colour stops in order.
    pub stops: Vec<ColorStop>,
    /// `repeating-*`.
    pub repeating: bool,
}

/// Gradient geometry.
#[derive(Clone, Debug, PartialEq)]
pub enum GradientKind {
    /// Linear: the gradient line's direction.
    Linear(LinearDirection),
    /// Radial.
    Radial {
        /// `circle` (else an ellipse).
        circle: bool,
        /// How far the ending shape reaches.
        size: RadialSize,
        /// `at <position>` as fractions-or-lengths of the box (default centre).
        at: (LengthPercentage, LengthPercentage),
    },
}

/// A linear gradient's direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LinearDirection {
    /// An angle in radians, clockwise from "to top".
    Angle(f32),
    /// `to <side-or-corner>`: horizontal (−1 left, 0, 1 right) and vertical
    /// (−1 top, 0, 1 bottom) components.
    To(i8, i8),
}

/// The size of a radial gradient's ending shape.
#[derive(Clone, Debug, PartialEq)]
pub enum RadialSize {
    /// `closest-side`.
    ClosestSide,
    /// `farthest-side`.
    FarthestSide,
    /// `closest-corner`.
    ClosestCorner,
    /// `farthest-corner` (the default).
    FarthestCorner,
    /// Explicit radii (one for a circle).
    Explicit(LengthPercentage, LengthPercentage),
}

/// A colour stop; a missing position is spread evenly (CSS Images 3 §3.4.3).
#[derive(Clone, Debug, PartialEq)]
pub struct ColorStop {
    /// Colour.
    pub color: Color,
    /// Position along the gradient line.
    pub position: Option<LengthPercentage>,
}

/// A `<box>` for `background-clip`/`background-origin`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum BgBox {
    BorderBox,
    PaddingBox,
    ContentBox,
}

/// One layer of the `background` shorthand.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// The image.
    pub image: BgImage,
    /// `background-origin`.
    pub origin: BgBox,
    /// `background-clip`.
    pub clip: BgBox,
}

/// `background-image`: a comma-separated list of images.
pub fn images(p: &mut Parser<'_>) -> Option<Vec<BgImage>> {
    comma_list(p, image)
}

/// `background-clip`/`background-origin`: a comma-separated list of boxes.
pub fn boxes(p: &mut Parser<'_>) -> Option<Vec<BgBox>> {
    comma_list(p, bg_box)
}

/// The `background` shorthand: its layers and the final layer's colour.
pub fn shorthand(p: &mut Parser<'_>) -> Option<(Vec<Layer>, Option<Color>)> {
    let mut layers = Vec::new();
    let mut color = None;
    loop {
        let (mut img, mut boxes_seen) = (None, Vec::new());
        while let Some(t) = p.peek() {
            if matches!(t, Token::Comma) {
                break;
            }
            if img.is_none()
                && let Some(i) = p.try_parse(image)
            {
                img = Some(i);
            } else if let Some(b) = p.try_parse(bg_box) {
                boxes_seen.push(b);
            } else if color.is_none()
                && let Some(c) = p.try_parse(parse_color)
            {
                color = Some(c);
            } else if let Some(Token::Function(_)) = p.next() {
                p.function_args(); // positions, sizes, repeat: not used yet
            }
        }
        // One box sets both; two are origin then clip (§3.10).
        let origin = boxes_seen.first().copied().unwrap_or(BgBox::PaddingBox);
        let clip = boxes_seen.get(1).or(boxes_seen.first()).copied().unwrap_or(BgBox::BorderBox);
        layers.push(Layer { image: img.unwrap_or(BgImage::None), origin, clip });
        if !matches!(p.next(), Some(Token::Comma)) {
            break;
        }
    }
    Some((layers, color))
}

fn comma_list<T>(p: &mut Parser<'_>, item: fn(&mut Parser<'_>) -> Option<T>) -> Option<Vec<T>> {
    let mut out = vec![item(p)?];
    while matches!(p.peek(), Some(Token::Comma)) {
        p.next();
        out.push(item(p)?);
    }
    Some(out)
}

fn bg_box(p: &mut Parser<'_>) -> Option<BgBox> {
    Some(match p.ident()?.as_str() {
        "border-box" => BgBox::BorderBox,
        "padding-box" => BgBox::PaddingBox,
        "content-box" => BgBox::ContentBox,
        _ => return None,
    })
}

fn image(p: &mut Parser<'_>) -> Option<BgImage> {
    p.try_parse(|p| match p.next()? {
        Token::Ident(s) if s.eq_ignore_ascii_case("none") => Some(BgImage::None),
        Token::Function(name) => {
            let name = name.to_ascii_lowercase();
            let args = p.function_args();
            let mut a = Parser::new(args);
            let g = match name.trim_start_matches("-webkit-") {
                "linear-gradient" => linear(&mut a, false),
                "repeating-linear-gradient" => linear(&mut a, true),
                "radial-gradient" => radial(&mut a, false),
                "repeating-radial-gradient" => radial(&mut a, true),
                "url" | "image-set" | "image" | "cross-fade" | "element" | "conic-gradient" | "repeating-conic-gradient" => {
                    return Some(BgImage::Unsupported);
                }
                _ => return None,
            };
            g.filter(|_| a.is_exhausted()).map(BgImage::Gradient)
        }
        _ => None,
    })
}

fn linear(p: &mut Parser<'_>, repeating: bool) -> Option<Gradient> {
    let dir = if let Some(a) = angle(p) {
        expect_comma(p)?;
        LinearDirection::Angle(a)
    } else if p.keyword("to") {
        let (mut h, mut v) = (0i8, 0i8);
        for _ in 0..2 {
            match p.ident().as_deref() {
                Some("left") => h = -1,
                Some("right") => h = 1,
                Some("top") => v = -1,
                Some("bottom") => v = 1,
                _ => break,
            }
        }
        if h == 0 && v == 0 {
            return None;
        }
        expect_comma(p)?;
        LinearDirection::To(h, v)
    } else {
        LinearDirection::To(0, 1)
    };
    Some(Gradient { kind: GradientKind::Linear(dir), stops: stops(p)?, repeating })
}

fn radial(p: &mut Parser<'_>, repeating: bool) -> Option<Gradient> {
    let (mut circle, mut size, mut at) = (false, None, None);
    let center = || (LengthPercentage::Percent(50.0), LengthPercentage::Percent(50.0));
    let mut prelude = false;
    loop {
        if p.keyword("circle") {
            circle = true;
        } else if p.keyword("ellipse") {
        } else if let Some(k) = p.try_parse(|p| {
            Some(match p.ident()?.as_str() {
                "closest-side" => RadialSize::ClosestSide,
                "farthest-side" => RadialSize::FarthestSide,
                "closest-corner" => RadialSize::ClosestCorner,
                "farthest-corner" => RadialSize::FarthestCorner,
                _ => return None,
            })
        }) {
            size = Some(k);
        } else if size.is_none()
            && let Some(r) = p.try_parse(parse_length_percentage)
        {
            let r2 = p.try_parse(parse_length_percentage);
            size = Some(RadialSize::Explicit(r.clone(), r2.unwrap_or(r)));
        } else if p.keyword("at") {
            at = Some(position(p)?);
        } else {
            break;
        }
        prelude = true;
    }
    if prelude {
        expect_comma(p)?;
    }
    let size = size.unwrap_or(RadialSize::FarthestCorner);
    Some(Gradient { kind: GradientKind::Radial { circle, size, at: at.unwrap_or_else(center) }, stops: stops(p)?, repeating })
}

/// `<position>` with keywords and one or two length-percentages.
fn position(p: &mut Parser<'_>) -> Option<(LengthPercentage, LengthPercentage)> {
    let mut x = None;
    let mut y = None;
    for _ in 0..2 {
        if let Some(k) = p.try_parse(|p| p.ident()) {
            let v = match k.as_str() {
                "left" | "top" => 0.0,
                "center" => 50.0,
                "right" | "bottom" => 100.0,
                _ => return None,
            };
            let lp = LengthPercentage::Percent(v);
            match k.as_str() {
                "top" | "bottom" => y = Some(lp),
                "left" | "right" => x = Some(lp),
                _ if x.is_none() => x = Some(lp),
                _ => y = Some(lp),
            }
        } else if let Some(lp) = p.try_parse(parse_length_percentage) {
            if x.is_none() { x = Some(lp) } else { y = Some(lp) }
        } else {
            break;
        }
    }
    if x.is_none() && y.is_none() {
        return None;
    }
    let c = || LengthPercentage::Percent(50.0);
    Some((x.unwrap_or_else(c), y.unwrap_or_else(c)))
}

fn expect_comma(p: &mut Parser<'_>) -> Option<()> {
    matches!(p.next()?, Token::Comma).then_some(())
}

/// `<color-stop-list>`: colours with up to two positions each; colour
/// hints (a bare position) are skipped.
fn stops(p: &mut Parser<'_>) -> Option<Vec<ColorStop>> {
    let mut out = Vec::new();
    loop {
        if let Some(color) = p.try_parse(parse_color) {
            let first = p.try_parse(parse_length_percentage);
            let second = first.as_ref().and_then(|_| p.try_parse(parse_length_percentage));
            out.push(ColorStop { color, position: first });
            if let Some(s) = second {
                out.push(ColorStop { color, position: Some(s) });
            }
        } else if !out.is_empty() {
            p.try_parse(parse_length_percentage)?; // a transition hint, between stops
        } else {
            return None;
        }
        match p.peek() {
            Some(Token::Comma) => {
                p.next();
            }
            None => break,
            _ => return None,
        }
    }
    (out.len() >= 2 || (out.len() == 1 && out[0].position.is_none())).then(|| {
        if out.len() == 1 {
            out.push(out[0].clone());
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenizer::tokenize;
    use crate::values::Rgba;

    fn parse<T>(css: &str, f: fn(&mut Parser<'_>) -> Option<T>) -> Option<T> {
        let toks = tokenize(css);
        let mut p = Parser::new(&toks);
        f(&mut p).filter(|_| p.is_exhausted())
    }

    #[test]
    fn gradients() {
        let imgs = parse("linear-gradient(136deg, #286aff, #4e6ef2 40%, #9f66ff)", images).unwrap();
        let BgImage::Gradient(g) = &imgs[0] else { panic!() };
        assert!(matches!(g.kind, GradientKind::Linear(LinearDirection::Angle(a)) if (a - 136f32.to_radians()).abs() < 1e-5));
        assert_eq!(g.stops.len(), 3);
        assert_eq!(g.stops[1].position, Some(LengthPercentage::Percent(40.0)));
        let imgs = parse("linear-gradient(to bottom right, red, blue), radial-gradient(circle at top, white, transparent 70%), url(a.png)", images).unwrap();
        assert!(matches!(&imgs[0], BgImage::Gradient(g) if g.kind == GradientKind::Linear(LinearDirection::To(1, 1))));
        assert!(matches!(&imgs[1], BgImage::Gradient(Gradient { kind: GradientKind::Radial { circle: true, .. }, .. })));
        assert_eq!(imgs[2], BgImage::Unsupported);
        assert!(parse("linear-gradient(red)", images).is_some(), "one stop is a solid colour");
        assert!(parse("linear-gradient(10px, red, blue)", images).is_none());
    }

    #[test]
    fn shorthand_layers_and_boxes() {
        // Baidu's gradient border: two layers clipped to different boxes.
        let (layers, color) = parse("linear-gradient(white, white) padding-box, linear-gradient(160deg, #3377fe, #ba59ff) border-box", shorthand).unwrap();
        assert_eq!(layers.len(), 2);
        assert_eq!((layers[0].origin, layers[0].clip), (BgBox::PaddingBox, BgBox::PaddingBox));
        assert_eq!(layers[1].clip, BgBox::BorderBox);
        assert_eq!(color, None);
        let (layers, color) = parse("url(a.png) #fff no-repeat center / cover padding-box content-box", shorthand).unwrap();
        assert_eq!(layers[0].image, BgImage::Unsupported);
        assert_eq!((layers[0].origin, layers[0].clip), (BgBox::PaddingBox, BgBox::ContentBox));
        assert_eq!(color, Some(Color::Rgba(Rgba::WHITE)));
    }
}
