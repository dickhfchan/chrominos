//! Background layers (CSS Backgrounds 3 §2–3) and gradients (CSS Images 3
//! §3): `background-image`, `background-clip`, `background-origin` and the
//! layers of the `background` shorthand.
//!
//! The same layer syntax serves `mask-*` (CSS Masking 1 §7), whose
//! `mask`/`-webkit-mask` shorthand also takes mode and compositing keywords.

use crate::properties::angle;
use crate::tokenizer::Token;
use crate::values::{Color, LengthPercentage, Parser, parse_color, parse_length_percentage};

/// One layer's image.
#[derive(Clone, Debug, PartialEq)]
pub enum BgImage {
    /// `none`.
    None,
    /// `url()` (or the URL an `image-set()` picks for the screen), as written.
    Url(String),
    /// `cross-fade()`, `element()`, conic gradients: not rendered yet.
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
    /// `background-clip: text` (CSS Backgrounds 4 §2.4): only where the
    /// box's text is.
    Text,
}

/// `background-size` (CSS Backgrounds 3 §3.9).
#[derive(Clone, Debug, PartialEq)]
pub enum BgSize {
    /// `cover`.
    Cover,
    /// `contain`.
    Contain,
    /// Width and height; `None` is `auto`.
    Explicit(Option<LengthPercentage>, Option<LengthPercentage>),
}

/// One axis of `background-position`: an offset from the start edge, or
/// from the end edge (`right 10px`).
#[derive(Clone, Debug, PartialEq)]
pub struct BgEdge {
    /// Measured from the right/bottom edge.
    pub from_end: bool,
    /// The offset; a percentage aligns that point of the image with the
    /// same point of the area (§3.6).
    pub offset: LengthPercentage,
}

impl BgEdge {
    fn percent(p: f32) -> Self {
        Self { from_end: false, offset: LengthPercentage::Percent(p) }
    }
}

/// `background-position`: horizontal then vertical.
pub type BgPosition = (BgEdge, BgEdge);

/// `background-repeat`: whether the image tiles horizontally and
/// vertically (`space` and `round` tile like `repeat`).
pub type BgRepeat = (bool, bool);

/// One layer of the `background` or `mask` shorthand.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// The image.
    pub image: BgImage,
    /// `background-origin`.
    pub origin: BgBox,
    /// `background-clip`.
    pub clip: BgBox,
    /// `background-position`.
    pub position: BgPosition,
    /// `background-size`.
    pub size: BgSize,
    /// `background-repeat`.
    pub repeat: BgRepeat,
}

/// The initial `background-position` (`0% 0%`).
#[must_use]
pub fn initial_position() -> BgPosition {
    (BgEdge::percent(0.0), BgEdge::percent(0.0))
}

/// `background-size`: a comma-separated list.
pub fn sizes(p: &mut Parser<'_>) -> Option<Vec<BgSize>> {
    comma_list(p, size)
}

/// `background-position`: a comma-separated list.
pub fn positions(p: &mut Parser<'_>) -> Option<Vec<BgPosition>> {
    comma_list(p, bg_position)
}

/// One `<position>` (`object-position`, CSS Images 3 §5.6).
pub fn object_position(p: &mut Parser<'_>) -> Option<BgPosition> {
    bg_position_counted(p, false)
}

/// `background-repeat`: a comma-separated list.
pub fn repeats(p: &mut Parser<'_>) -> Option<Vec<BgRepeat>> {
    comma_list(p, repeat)
}

fn size(p: &mut Parser<'_>) -> Option<BgSize> {
    if p.keyword("cover") {
        return Some(BgSize::Cover);
    }
    if p.keyword("contain") {
        return Some(BgSize::Contain);
    }
    let one = |p: &mut Parser<'_>| if p.keyword("auto") { Some(None) } else { parse_length_percentage(p).map(Some) };
    let w = one(p)?;
    let h = p.try_parse(one).unwrap_or(None);
    Some(BgSize::Explicit(w, h))
}

fn repeat(p: &mut Parser<'_>) -> Option<BgRepeat> {
    let tiles = |k: &str| match k {
        "repeat" | "space" | "round" => Some(true),
        "no-repeat" => Some(false),
        _ => None,
    };
    let first = p.ident()?;
    match first.as_str() {
        "repeat-x" => return Some((true, false)),
        "repeat-y" => return Some((false, true)),
        _ => {}
    }
    let x = tiles(&first)?;
    let y = p.try_parse(|p| tiles(&p.ident()?)).unwrap_or(x);
    Some((x, y))
}

/// `<bg-position>` (CSS Backgrounds 3 §3.6): one to four values.
fn bg_position(p: &mut Parser<'_>) -> Option<BgPosition> {
    bg_position_counted(p, true)
}

/// `<bg-position>`, or with `three: false` `<position>` (CSS Values 4
/// §9.1), which has no three-value form: `left 25% bottom` is invalid
/// for `object-position`, as in Chrome.
fn bg_position_counted(p: &mut Parser<'_>, three: bool) -> Option<BgPosition> {
    #[derive(Clone)]
    enum V {
        Kw(&'static str),
        Lp(LengthPercentage),
    }
    let item = |p: &mut Parser<'_>| -> Option<V> {
        if let Some(lp) = p.try_parse(parse_length_percentage) {
            return Some(V::Lp(lp));
        }
        p.try_parse(|p| {
            Some(V::Kw(match p.ident()?.as_str() {
                "left" => "left",
                "right" => "right",
                "top" => "top",
                "bottom" => "bottom",
                "center" => "center",
                _ => return None,
            }))
        })
    };
    let mut vals = Vec::new();
    while vals.len() < 4 {
        match p.try_parse(item) {
            Some(v) => vals.push(v),
            None => break,
        }
    }
    let kw = |k: &str| match k {
        "left" | "top" => BgEdge::percent(0.0),
        "right" | "bottom" => BgEdge::percent(100.0),
        _ => BgEdge::percent(50.0),
    };
    let vertical = |v: &V| matches!(v, V::Kw("top" | "bottom"));
    let horizontal = |v: &V| matches!(v, V::Kw("left" | "right"));
    let edge = |v: &V| match v {
        V::Kw(k) => kw(k),
        V::Lp(l) => BgEdge { from_end: false, offset: l.clone() },
    };
    if !three && vals.len() == 3 {
        return None;
    }
    match vals.as_slice() {
        [] => None,
        [a] if vertical(a) => Some((BgEdge::percent(50.0), edge(a))),
        [a] => Some((edge(a), BgEdge::percent(50.0))),
        [a, b] if vertical(a) || horizontal(b) => {
            if matches!(a, V::Lp(_)) || matches!(b, V::Lp(_)) {
                return None; // `top 10px` is not a valid two-value form
            }
            Some((edge(b), edge(a)))
        }
        [a, b] => Some((edge(a), edge(b))),
        // Three or four values: keywords, each optionally followed by an
        // offset from that edge.
        _ => {
            let mut x = None;
            let mut y = None;
            let mut i = 0;
            while i < vals.len() {
                let V::Kw(k) = vals[i] else { return None };
                let offset = match vals.get(i + 1) {
                    Some(V::Lp(l)) => {
                        i += 1;
                        Some(l.clone())
                    }
                    _ => None,
                };
                let e = match (k, offset) {
                    (_, None) => kw(k),
                    ("center", Some(_)) => return None,
                    ("right" | "bottom", Some(o)) => BgEdge { from_end: true, offset: o },
                    (_, Some(o)) => BgEdge { from_end: false, offset: o },
                };
                let slot = if matches!(k, "top" | "bottom") || (k == "center" && x.is_none() && i > 0) {
                    &mut y
                } else if x.is_none() {
                    &mut x
                } else {
                    &mut y
                };
                if slot.is_some() {
                    return None;
                }
                *slot = Some(e);
                i += 1;
            }
            Some((x.unwrap_or(BgEdge::percent(50.0)), y.unwrap_or(BgEdge::percent(50.0))))
        }
    }
}

/// `background-image`: a comma-separated list of images.
pub fn images(p: &mut Parser<'_>) -> Option<Vec<BgImage>> {
    comma_list(p, image)
}

/// `background-clip`/`background-origin`: a comma-separated list of boxes.
pub fn boxes(p: &mut Parser<'_>) -> Option<Vec<BgBox>> {
    comma_list(p, bg_box)
}

/// `background-clip`: the boxes or `text`.
pub fn clip_boxes(p: &mut Parser<'_>) -> Option<Vec<BgBox>> {
    comma_list(p, |p| p.try_parse(bg_box).or_else(|| p.keyword("text").then_some(BgBox::Text)))
}

/// The `background` shorthand: its layers and the final layer's colour.
pub fn shorthand(p: &mut Parser<'_>) -> Option<(Vec<Layer>, Option<Color>)> {
    layers(p, false)
}

/// The `mask`/`-webkit-mask` shorthand's layers (CSS Masking 1 §7.10).
/// The boxes default to `border-box`; mode and compositing keywords are
/// accepted and not used.
pub fn mask_shorthand(p: &mut Parser<'_>) -> Option<Vec<Layer>> {
    layers(p, true).map(|(l, _)| l)
}

fn layers(p: &mut Parser<'_>, mask: bool) -> Option<(Vec<Layer>, Option<Color>)> {
    let mut layers = Vec::new();
    let mut color = None;
    loop {
        let (mut img, mut boxes_seen, mut pos, mut sz, mut rep) = (None, Vec::new(), None, None, None);
        // `text` in `background` is the layer's clip (CSS Backgrounds 4
        // §2.4); the origin is still the box given, if any.
        let mut text_clip = false;
        while let Some(t) = p.peek() {
            if matches!(t, Token::Comma) {
                break;
            }
            if img.is_none()
                && let Some(i) = p.try_parse(image)
            {
                img = Some(i);
            } else if pos.is_none()
                && let Some(ps) = p.try_parse(bg_position)
            {
                pos = Some(ps);
                // `position / size`.
                if matches!(p.peek(), Some(Token::Delim('/'))) {
                    p.next();
                    sz = Some(size(p)?);
                }
            } else if rep.is_none()
                && let Some(r) = p.try_parse(repeat)
            {
                rep = Some(r);
            } else if let Some(b) = p.try_parse(bg_box) {
                boxes_seen.push(b);
            } else if !mask && !text_clip && p.keyword("text") {
                text_clip = true;
            } else if p.try_parse(|p| matches!(p.ident()?.as_str(), "scroll" | "fixed" | "local").then_some(())).is_some() {
                // `background-attachment`: not supported.
            } else if mask
                && p.try_parse(|p| {
                    matches!(
                        p.ident()?.as_str(),
                        "no-clip" | "alpha" | "luminance" | "match-source" | "add" | "subtract" | "intersect" | "exclude"
                    )
                    .then_some(())
                })
                .is_some()
            {
            } else if !mask
                && color.is_none()
                && let Some(c) = p.try_parse(parse_color)
            {
                color = Some(c);
            } else {
                return None;
            }
        }
        // One box sets both; two are origin then clip (§3.10).
        let default_origin = if mask { BgBox::BorderBox } else { BgBox::PaddingBox };
        let origin = boxes_seen.first().copied().unwrap_or(default_origin);
        let clip = if text_clip { BgBox::Text } else { boxes_seen.get(1).or(boxes_seen.first()).copied().unwrap_or(BgBox::BorderBox) };
        layers.push(Layer {
            image: img.unwrap_or(BgImage::None),
            origin,
            clip,
            position: pos.unwrap_or_else(initial_position),
            size: sz.unwrap_or(BgSize::Explicit(None, None)),
            repeat: rep.unwrap_or((true, true)),
        });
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
                "url" => {
                    return match a.next() {
                        Some(Token::String(s) | Token::Ident(s)) => Some(BgImage::Url(s.clone())),
                        _ => Some(BgImage::None),
                    };
                }
                "image-set" => return image_set(&mut a),
                "image" | "cross-fade" | "element" | "conic-gradient" | "repeating-conic-gradient" => {
                    return Some(BgImage::Unsupported);
                }
                _ => return None,
            };
            g.filter(|_| a.is_exhausted()).map(BgImage::Gradient)
        }
        _ => None,
    })
}

/// The candidate of an `image-set()` for the screen (CSS Images 4 §2.4):
/// the lowest resolution at or above the device scale, else the highest
/// (a Retina screen takes the `2x` icons). A candidate with a `type()`
/// other than a common image type is passed over.
fn image_set(p: &mut Parser<'_>) -> Option<BgImage> {
    let scale = crate::media::device_scale();
    let mut best: Option<(f32, BgImage)> = None;
    loop {
        let img = image(p).or_else(|| match p.next() {
            Some(Token::String(s)) => Some(BgImage::Url(s.clone())),
            _ => None,
        })?;
        let mut res = 1.0;
        let mut usable = true;
        while let Some(t) = p.peek() {
            match t {
                Token::Comma => break,
                Token::Dimension { value, unit } => {
                    res = match unit.as_str() {
                        "x" | "dppx" => *value,
                        "dpi" => *value / 96.0,
                        "dpcm" => *value * 2.54 / 96.0,
                        _ => return None,
                    };
                    p.next();
                }
                Token::Function(f) if f.eq_ignore_ascii_case("type") => {
                    p.next();
                    let args = p.function_args();
                    usable = matches!(
                        args.first(),
                        Some(Token::String(m)) if ["image/png", "image/jpeg", "image/gif", "image/webp", "image/avif", "image/svg+xml"].contains(&m.as_str())
                    );
                }
                _ => return None,
            }
        }
        if usable {
            let better = match &best {
                None => true,
                Some((b, _)) => {
                    if *b >= scale { res >= scale && res < *b } else { res > *b }
                }
            };
            if better {
                best = Some((res, img));
            }
        }
        match p.next() {
            Some(Token::Comma) => {}
            None => return best.map(|b| b.1),
            Some(_) => return None,
        }
    }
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
    fn image_set_takes_the_candidate_for_the_screen() {
        // Chrome 158's requests at 1x and 2x (--force-device-scale-factor):
        // the lowest resolution covering the scale, else the highest; an
        // unknown `type()` is passed over.
        let sets = [
            "image-set(\"a1.png\" 1x, \"a2.png\" 2x)",
            "image-set(url(b2.png) 2x, url(b1.png) 1x)",
            "image-set(url(c1.png) 1x, url(c3.png) 3x)",
            "-webkit-image-set(url(d1.png) 1x, url(d2.png) 2x)",
            "image-set(url(e1.png) type(\"image/foo\"), url(e2.png) 1x)",
            "image-set(url(f1.png) 96dpi, url(f2.png) 192dpi)",
        ];
        let picks = |scale: f32| {
            crate::media::set_device_scale(scale);
            sets.map(|s| match parse(s, image) {
                Some(BgImage::Url(u)) => u,
                other => format!("{other:?}"),
            })
            .join(",")
        };
        let _lock = crate::media::SCALE_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (at1, at2) = (picks(1.0), picks(2.0));
        crate::media::set_device_scale(1.0);
        assert_eq!(at1, "a1.png,b1.png,c1.png,d1.png,e2.png,f1.png");
        assert_eq!(at2, "a2.png,b2.png,c3.png,d2.png,e2.png,f2.png");
    }

    #[test]
    fn gradients() {
        let imgs = parse("linear-gradient(136deg, #286aff, #4e6ef2 40%, #9f66ff)", images).unwrap();
        let BgImage::Gradient(g) = &imgs[0] else { panic!() };
        assert!(matches!(g.kind, GradientKind::Linear(LinearDirection::Angle(a)) if (a - 136f32.to_radians()).abs() < 1e-5));
        assert_eq!(g.stops.len(), 3);
        assert_eq!(g.stops[1].position, Some(LengthPercentage::Percent(40.0)));
        let imgs = parse(
            "linear-gradient(to bottom right, red, blue), radial-gradient(circle at top, white, transparent 70%), url(a.png)",
            images,
        )
        .unwrap();
        assert!(matches!(&imgs[0], BgImage::Gradient(g) if g.kind == GradientKind::Linear(LinearDirection::To(1, 1))));
        assert!(matches!(&imgs[1], BgImage::Gradient(Gradient { kind: GradientKind::Radial { circle: true, .. }, .. })));
        assert_eq!(imgs[2], BgImage::Url("a.png".into()));
        assert!(parse("linear-gradient(red)", images).is_some(), "one stop is a solid colour");
        assert!(parse("linear-gradient(10px, red, blue)", images).is_none());
    }

    #[test]
    fn shorthand_layers_and_boxes() {
        // Baidu's gradient border: two layers clipped to different boxes.
        let (layers, color) =
            parse("linear-gradient(white, white) padding-box, linear-gradient(160deg, #3377fe, #ba59ff) border-box", shorthand).unwrap();
        assert_eq!(layers.len(), 2);
        assert_eq!((layers[0].origin, layers[0].clip), (BgBox::PaddingBox, BgBox::PaddingBox));
        assert_eq!(layers[1].clip, BgBox::BorderBox);
        assert_eq!(color, None);
        let (layers, color) = parse("url(a.png) #fff no-repeat center / cover padding-box content-box", shorthand).unwrap();
        assert_eq!(layers[0].image, BgImage::Url("a.png".into()));
        assert_eq!((layers[0].origin, layers[0].clip), (BgBox::PaddingBox, BgBox::ContentBox));
        assert_eq!(layers[0].size, BgSize::Cover);
        assert_eq!(layers[0].repeat, (false, false));
        assert_eq!(layers[0].position, (BgEdge::percent(50.0), BgEdge::percent(50.0)));
        assert_eq!(color, Some(Color::Rgba(Rgba::WHITE)));
        assert!(parse("url(a.png) fixed", shorthand).is_some(), "attachment is accepted");
        assert!(parse("url(a.png) bogus", shorthand).is_none());
    }

    #[test]
    fn mask_shorthand_as_youtube_writes_it() {
        let layers = parse("url(https://example.test/i.svg) no-repeat center / cover", mask_shorthand).unwrap();
        assert_eq!(layers[0].image, BgImage::Url("https://example.test/i.svg".into()));
        assert_eq!((layers[0].size.clone(), layers[0].repeat), (BgSize::Cover, (false, false)));
        assert_eq!(layers[0].origin, BgBox::BorderBox, "mask-origin defaults to border-box");
        assert!(parse("linear-gradient(black, transparent) alpha intersect", mask_shorthand).is_some());
    }

    #[test]
    fn positions_sizes_and_repeats() {
        let p = |s| parse(s, positions).unwrap()[0].clone();
        assert_eq!(p("top"), (BgEdge::percent(50.0), BgEdge::percent(0.0)));
        assert_eq!(p("bottom left"), (BgEdge::percent(0.0), BgEdge::percent(100.0)));
        assert_eq!(
            p("10px 25%"),
            (BgEdge { from_end: false, offset: LengthPercentage::Length(crate::values::Length::Px(10.0)) }, BgEdge::percent(25.0))
        );
        let (x, y) = p("right 10px top 5px");
        assert!(x.from_end && !y.from_end);
        assert!(parse("top 10px", positions).is_none());
        assert_eq!(
            parse("auto 50%, contain", sizes).unwrap(),
            vec![BgSize::Explicit(None, Some(LengthPercentage::Percent(50.0))), BgSize::Contain]
        );
        assert_eq!(parse("repeat-x, no-repeat repeat, space", repeats).unwrap(), vec![(true, false), (false, true), (true, true)]);
    }
}
