//! Canvas 2D rasterisation (SRS FR-CANVAS-1): the pixels behind the
//! prelude's `CanvasRenderingContext2D`, drawn with tiny-skia.
//!
//! The prelude keeps the drawing state (styles, transform, the current path
//! already in device space) and calls one host operation per drawing
//! operation with everything it needs. This module owns the bitmaps, the
//! clip stack, decoded `<img>` images, text shaping and image encoding.
//! Bitmaps that script changed are copied into the document
//! ([`Canvases::flush`]) when the script runner hands the document back;
//! the engine paints them like images.
//!
//! Host operation arguments (after the canvas element where there is one):
//! * path: flat numbers, `0 x y` move, `1 x y` line, `2 cx cy x y` quad,
//!   `3 c1x c1y c2x c2y x y` cubic, `4` close;
//! * paint: `['c', r, g, b, a]` (a in 0–1), `['l', x0, y0, x1, y1, stops, m]`,
//!   `['r', x0, y0, r0, x1, y1, r1, stops, m]`, `['k', angle, x, y, stops, m]`,
//!   `['p', kind, node, repetition, m]` with `stops` flat `offset r g b a`
//!   and `m` the six numbers of the transform that maps the style's space
//!   to the canvas (the CTM when painting, times a pattern's own matrix);
//! * state: `[globalAlpha, compositeOp, smoothing, shadowColor[4], shadowBlur,
//!   shadowOffsetX, shadowOffsetY]`.

use crate::engine::HostValue;
use chrominos_dom::{CanvasPixels, Document};
use chrominos_text::{FamilyName, Font, FontContext, OutlineBuilder};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tiny_skia::{
    BlendMode, Color, FillRule, FilterQuality, GradientStop, IntSize, LineCap, LineJoin, LinearGradient, Mask, Paint, Path, PathBuilder,
    Pixmap, PixmapPaint, Point, RadialGradient, Rect, Shader, SpreadMode, Stroke, StrokeDash, SweepGradient, Transform,
};

/// Largest bitmap area allowed (Chrome allows 2^28; a quarter of that keeps
/// a runaway page from exhausting memory). Larger canvases stay blank.
const MAX_AREA: u64 = 1 << 26;

struct Surface {
    /// `None` for a zero-area or oversized canvas: drawing does nothing.
    pixmap: Option<Pixmap>,
    clip: Option<Arc<Mask>>,
    saved: Vec<Option<Arc<Mask>>>,
    /// A cross-origin image was drawn: reading pixels back throws.
    tainted: bool,
}

struct Decoded {
    /// Discardable: its pixels are the decoded-image cache's (ADR-0073).
    bitmap: Arc<chrominos_gfx::Bitmap>,
    tainted: bool,
    /// The natural size, in CSS px: the pixmap's, but an SVG's own size
    /// (its pixmap is drawn larger, see [`ContextState::decode_image`]).
    natural: (f32, f32),
}

/// The canvases and decoded images of one script context.
#[derive(Default)]
pub(crate) struct Canvases {
    /// By canvas element (node index).
    surfaces: HashMap<usize, Surface>,
    /// By `<img>` element (node index).
    images: HashMap<usize, Decoded>,
    dirty: HashSet<usize>,
    /// `<img>` elements whose decoded image changed since the last flush.
    dirty_images: HashSet<usize>,
    /// WebGL contexts by canvas element (FR-WEBGL-1, ADR-0056); their
    /// drawing buffers are presented into the canvas's surface.
    gl: HashMap<usize, std::cell::RefCell<chrominos_webgl::Context>>,
    /// The page's WebGPU objects (FR-WEBGPU-1), created on first use.
    webgpu: Option<chrominos_webgpu::Session>,
}

/// Drawing state shared by every operation.
struct State {
    alpha: f32,
    op: BlendMode,
    quality: FilterQuality,
    shadow: [f32; 4],
    shadow_blur: f32,
    shadow_offset: (f32, f32),
}

impl State {
    fn parse(v: Option<&HostValue>) -> Self {
        let a = items(v);
        let shadow = items(a.get(3));
        Self {
            alpha: f(a.first()).clamp(0.0, 1.0),
            op: blend_mode(&text(a.get(1))),
            quality: if a.get(2).is_some_and(|v| matches!(v, HostValue::Bool(false))) {
                FilterQuality::Nearest
            } else {
                FilterQuality::Bilinear
            },
            shadow: [f(shadow.first()), f(shadow.get(1)), f(shadow.get(2)), f(shadow.get(3))],
            shadow_blur: f(a.get(4)).max(0.0),
            shadow_offset: (f(a.get(5)), f(a.get(6))),
        }
    }

    /// HTML §4.12.5.1.18: shadows are drawn only if the colour is not
    /// fully transparent and blur or an offset is non-zero.
    fn has_shadow(&self) -> bool {
        self.shadow[3] > 0.0 && (self.shadow_blur > 0.0 || self.shadow_offset.0 != 0.0 || self.shadow_offset.1 != 0.0)
    }
}

fn f(v: Option<&HostValue>) -> f32 {
    #[allow(clippy::cast_possible_truncation)]
    v.and_then(HostValue::as_number).map_or(0.0, |n| n as f32)
}

fn text(v: Option<&HostValue>) -> String {
    v.map(|v| v.as_str().into_owned()).unwrap_or_default()
}

fn items(v: Option<&HostValue>) -> &[HostValue] {
    match v {
        Some(HostValue::Array(a)) => a,
        _ => &[],
    }
}

fn numbers(v: Option<&HostValue>) -> Vec<f32> {
    items(v).iter().map(|x| f(Some(x))).collect()
}

fn matrix(v: Option<&HostValue>) -> Transform {
    let m = numbers(v);
    if m.len() < 6 {
        return Transform::identity();
    }
    Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5])
}

fn blend_mode(op: &str) -> BlendMode {
    match op {
        "source-in" => BlendMode::SourceIn,
        "source-out" => BlendMode::SourceOut,
        "source-atop" => BlendMode::SourceAtop,
        "destination-over" => BlendMode::DestinationOver,
        "destination-in" => BlendMode::DestinationIn,
        "destination-out" => BlendMode::DestinationOut,
        "destination-atop" => BlendMode::DestinationAtop,
        "lighter" => BlendMode::Plus,
        "copy" => BlendMode::Source,
        "xor" => BlendMode::Xor,
        "multiply" => BlendMode::Multiply,
        "screen" => BlendMode::Screen,
        "overlay" => BlendMode::Overlay,
        "darken" => BlendMode::Darken,
        "lighten" => BlendMode::Lighten,
        "color-dodge" => BlendMode::ColorDodge,
        "color-burn" => BlendMode::ColorBurn,
        "hard-light" => BlendMode::HardLight,
        "soft-light" => BlendMode::SoftLight,
        "difference" => BlendMode::Difference,
        "exclusion" => BlendMode::Exclusion,
        "hue" => BlendMode::Hue,
        "saturation" => BlendMode::Saturation,
        "color" => BlendMode::Color,
        "luminosity" => BlendMode::Luminosity,
        _ => BlendMode::SourceOver,
    }
}

/// Operators that affect the destination outside the drawn shape (HTML's
/// "unbounded" composite operations): drawn through a full-size layer.
fn unbounded(op: BlendMode) -> bool {
    matches!(op, BlendMode::SourceIn | BlendMode::SourceOut | BlendMode::DestinationIn | BlendMode::DestinationAtop | BlendMode::Source)
}

fn build_path(v: Option<&HostValue>) -> Option<Path> {
    let n = numbers(v);
    let mut pb = PathBuilder::new();
    let mut i = 0;
    let at = |i: usize| n.get(i).copied().unwrap_or(0.0);
    while i < n.len() {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        match at(i) as u8 {
            0 => {
                pb.move_to(at(i + 1), at(i + 2));
                i += 3;
            }
            1 => {
                pb.line_to(at(i + 1), at(i + 2));
                i += 3;
            }
            2 => {
                pb.quad_to(at(i + 1), at(i + 2), at(i + 3), at(i + 4));
                i += 5;
            }
            3 => {
                pb.cubic_to(at(i + 1), at(i + 2), at(i + 3), at(i + 4), at(i + 5), at(i + 6));
                i += 7;
            }
            _ => {
                pb.close();
                i += 1;
            }
        }
    }
    pb.finish()
}

fn fill_rule(v: Option<&HostValue>) -> FillRule {
    if text(v) == "evenodd" { FillRule::EvenOdd } else { FillRule::Winding }
}

fn stops(v: Option<&HostValue>, alpha: f32) -> Vec<GradientStop> {
    numbers(v)
        .as_chunks::<5>()
        .0
        .iter()
        .filter_map(|s| {
            Color::from_rgba(s[1] / 255.0, s[2] / 255.0, s[3] / 255.0, (s[4] * alpha).clamp(0.0, 1.0)).map(|c| GradientStop::new(s[0], c))
        })
        .collect()
}

fn stroke_style(v: Option<&HostValue>) -> Stroke {
    let a = items(v);
    let mut dash = numbers(a.get(4));
    if dash.len() % 2 == 1 {
        dash.extend(dash.clone());
    }
    Stroke {
        width: f(a.first()),
        line_cap: match text(a.get(1)).as_str() {
            "round" => LineCap::Round,
            "square" => LineCap::Square,
            _ => LineCap::Butt,
        },
        line_join: match text(a.get(2)).as_str() {
            "round" => LineJoin::Round,
            "bevel" => LineJoin::Bevel,
            _ => LineJoin::Miter,
        },
        miter_limit: f(a.get(3)).max(1.0),
        dash: if dash.iter().any(|d| *d > 0.0) { StrokeDash::new(dash, f(a.get(5))) } else { None },
    }
}

/// Straight-alpha bytes as a "binary string" (one char per byte), the form
/// the prelude converts to and from typed arrays.
fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

fn from_latin1(s: &str) -> Vec<u8> {
    s.chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(0)).collect()
}

fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if i <= c.len() { char::from(T[((n >> shift) & 63) as usize]) } else { '=' });
        }
    }
    out
}

/// A shape's shadow (HTML §4.12.5.1.18): the layer's alpha in the shadow
/// colour, blurred with a Gaussian of σ = blur / 2 (three box blurs).
fn shadow_of(layer: &Pixmap, st: &State) -> Option<Pixmap> {
    let (w, h) = (layer.width() as usize, layer.height() as usize);
    let mut alpha: Vec<f32> = layer.data().as_chunks::<4>().0.iter().map(|p| f32::from(p[3]) / 255.0).collect();
    let sigma = st.shadow_blur / 2.0;
    if sigma > 0.0 {
        // Box sizes for three passes approximating the Gaussian.
        let d = ((sigma * 3.0 * (2.0 * std::f32::consts::PI).sqrt() / 4.0) + 0.5).floor().max(1.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let r = (d / 2.0) as usize;
        for _ in 0..3 {
            box_blur(&mut alpha, w, h, r, true);
            box_blur(&mut alpha, w, h, r, false);
        }
    }
    let [r, g, b, a] = st.shadow;
    let mut out = Pixmap::new(layer.width(), layer.height())?;
    for (px, cov) in out.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(alpha) {
        let al = (cov * a * st.alpha).clamp(0.0, 1.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            px[0] = (r * al).round() as u8;
            px[1] = (g * al).round() as u8;
            px[2] = (b * al).round() as u8;
            px[3] = (al * 255.0).round() as u8;
        }
    }
    Some(out)
}

fn box_blur(v: &mut [f32], w: usize, h: usize, r: usize, horizontal: bool) {
    if r == 0 {
        return;
    }
    let (len, lines) = if horizontal { (w, h) } else { (h, w) };
    let idx = |line: usize, i: usize| if horizontal { line * w + i } else { i * w + line };
    #[allow(clippy::cast_precision_loss)]
    let norm = 1.0 / (2 * r + 1) as f32;
    let mut src = vec![0.0; len];
    for line in 0..lines {
        for (i, s) in src.iter_mut().enumerate() {
            *s = v[idx(line, i)];
        }
        let mut sum: f32 = src.iter().take(r + 1).sum();
        for i in 0..len {
            v[idx(line, i)] = sum * norm;
            if i + r + 1 < len {
                sum += src[i + r + 1];
            }
            if i >= r {
                sum -= src[i - r];
            }
        }
    }
}

/// Glyph outlines into a path (font units, y up).
struct Sink(PathBuilder);

impl OutlineBuilder for Sink {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

/// A parsed `ctx.font` value.
struct CanvasFont {
    families: Vec<FamilyName>,
    size: f32,
    weight: u16,
    italic: bool,
    /// The value as `ctx.font` reads it back.
    serialized: String,
}

/// Parses a CSS `font` shorthand as canvas does (HTML §4.12.5.1.11):
/// relative sizes are relative to 10px; `inherit` & co. are invalid.
fn parse_font(value: &str) -> Option<CanvasFont> {
    use chrominos_css::properties::{FontFamily, FontSize, FontStyle, FontWeight};
    use chrominos_css::{DeclaredValue, PropertyValue};
    let decls = chrominos_css::parse_declaration_list(&format!("font: {value}"));
    if decls.is_empty() {
        return None;
    }
    let (mut families, mut size, mut weight, mut italic) = (Vec::new(), 10.0, 400, false);
    let mut names = Vec::new();
    let mut style_word = "";
    for d in &decls {
        let DeclaredValue::Value(v) = &d.value else { return None };
        match v {
            PropertyValue::FontFamily(list) => {
                for fam in list {
                    let (name, f) = match fam {
                        FontFamily::Named(n) => {
                            let quoted = if n.contains(' ') { format!("\"{n}\"") } else { n.clone() };
                            (quoted, FamilyName::Named(n.clone()))
                        }
                        FontFamily::Serif => ("serif".into(), FamilyName::Serif),
                        FontFamily::SansSerif => ("sans-serif".into(), FamilyName::SansSerif),
                        FontFamily::Monospace => ("monospace".into(), FamilyName::Monospace),
                        FontFamily::Cursive => ("cursive".into(), FamilyName::Cursive),
                        FontFamily::Fantasy => ("fantasy".into(), FamilyName::Fantasy),
                        FontFamily::SystemUi => ("system-ui".into(), FamilyName::SystemUi),
                    };
                    names.push(name);
                    families.push(f);
                }
            }
            PropertyValue::FontSize(s) => {
                size = match s {
                    FontSize::Length(chrominos_css::LengthPercentage::Length(l)) => match l {
                        chrominos_css::Length::Px(px) => *px,
                        chrominos_css::Length::Em(e) | chrominos_css::Length::Rem(e) => e * 10.0,
                        chrominos_css::Length::Ex(e) | chrominos_css::Length::Ch(e) => e * 5.0,
                        _ => 10.0,
                    },
                    FontSize::Length(chrominos_css::LengthPercentage::Percent(p)) => p / 10.0,
                    FontSize::Keyword(k) => [9.0, 10.0, 13.0, 16.0, 18.0, 24.0, 32.0, 48.0][usize::from(*k).min(7)],
                    FontSize::Smaller => 10.0 / 1.2,
                    FontSize::Larger => 12.0,
                    FontSize::Length(_) => 10.0,
                };
            }
            PropertyValue::FontWeight(w) => {
                weight = match w {
                    FontWeight::Absolute(n) => *n,
                    FontWeight::Bolder => 700,
                    FontWeight::Lighter => 100,
                };
            }
            PropertyValue::FontStyle(s) => {
                italic = *s != FontStyle::Normal;
                style_word = match s {
                    FontStyle::Italic => "italic ",
                    // Chrome serialises oblique as italic.
                    FontStyle::Oblique => "italic ",
                    FontStyle::Normal => "",
                };
            }
            _ => {}
        }
    }
    let weight_word = match weight {
        400 => String::new(),
        700 => "bold ".into(),
        n => format!("{n} "),
    };
    let px = if size.fract() == 0.0 { format!("{size:.0}px") } else { format!("{size}px") };
    // `font-variant` comes before the size; the CSS parser drops it, so it
    // is found in the words before the first one that holds a digit.
    let lead = value.split_whitespace().take_while(|w| !w.chars().any(|c| c.is_ascii_digit()));
    let variant_word = if lead.into_iter().any(|w| w.eq_ignore_ascii_case("small-caps")) { "small-caps " } else { "" };
    let serialized = format!("{style_word}{variant_word}{weight_word}{px} {}", names.join(", "));
    Some(CanvasFont { families, size, weight, italic, serialized })
}

/// Text laid out for `fillText`/`strokeText`/`measureText`: the outline in
/// user space, already aligned, and the metrics `measureText` reports.
struct LaidText {
    path: Option<Path>,
    metrics: Vec<f32>,
}

#[allow(clippy::too_many_arguments)]
fn lay_out_text(s: &str, x: f32, y: f32, font: &str, align: &str, baseline: &str, rtl: bool, max_width: f32) -> LaidText {
    let font = parse_font(font).unwrap_or_else(|| parse_font("10px sans-serif").expect("default font"));
    let fonts = FontContext::global();
    let face = fonts.select(&font.families, font.weight, font.italic);
    // Canvas text replaces newlines and other space characters with spaces.
    let s: String = s.chars().map(|c| if matches!(c, '\t' | '\n' | '\x0c' | '\r') { ' ' } else { c }).collect();
    let run = fonts.shape(&s, Font { face, size: font.size });
    let m = fonts.metrics(Font { face, size: font.size });
    let width = run.width;
    let anchor = match (align, rtl) {
        ("center", _) => width / 2.0,
        ("right", _) | ("end", false) | ("start", true) => width,
        _ => 0.0,
    };
    let (ascent, descent) = (m.ascent, m.descent);
    // Em box: Blink centres the em square on the ascent/descent box.
    let em_ascent = font.size * ascent / (ascent + descent).max(f32::EPSILON);
    let em_descent = font.size - em_ascent;
    let hanging = ascent * 0.8;
    let ideographic = -descent;
    let shift = match baseline {
        "top" => em_ascent,
        "hanging" => hanging,
        "middle" => (em_ascent - em_descent) / 2.0,
        "ideographic" => ideographic,
        "bottom" => -em_descent,
        _ => 0.0,
    };
    let squeeze = if max_width.is_finite() && max_width >= 0.0 && width > max_width && width > 0.0 { max_width / width } else { 1.0 };
    let mut pb = PathBuilder::new();
    for g in &run.glyphs {
        let mut sink = Sink(PathBuilder::new());
        if !fonts.outline_glyph(g.face, g.glyph_id, font.size, &mut sink) {
            continue;
        }
        let Some(glyph) = sink.0.finish() else { continue };
        let scale = font.size / f32::from(fonts.units_per_em(g.face));
        let gx = x + (g.x - anchor) * squeeze;
        let gy = y + shift - g.y_offset;
        if let Some(p) = glyph.transform(Transform::from_row(scale * squeeze, 0.0, 0.0, -scale, gx, gy)) {
            pb.push_path(&p);
        }
    }
    let path = pb.finish();
    let (left, right, top, bottom) = path.as_ref().map_or((0.0, 0.0, 0.0, 0.0), |p| {
        let b = p.bounds();
        (b.left(), b.right(), b.top(), b.bottom())
    });
    // measureText (HTML §4.12.5.1.12), relative to the text's anchor point.
    let metrics = vec![
        width,
        x - left,
        right - x,
        ascent + shift,
        descent - shift,
        y - top,
        bottom - y,
        em_ascent + shift,
        em_descent - shift,
        hanging + shift,
        shift,
        ideographic + shift,
    ];
    LaidText { path, metrics }
}

/// Whether `(x, y)` is inside `path` under `rule` (curves flattened).
fn contains(path: &Path, x: f32, y: f32, rule: FillRule) -> bool {
    let mut winding = 0i32;
    let mut crossings = 0u32;
    // Points on the outline count as inside, as Skia's `SkPath::contains`.
    let mut on_edge = false;
    let mut edge = |a: Point, b: Point| {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 { (((x - a.x) * dx + (y - a.y) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let (ex, ey) = (a.x + t * dx - x, a.y + t * dy - y);
        if ex * ex + ey * ey < 1e-8 {
            on_edge = true;
        }
        if (a.y <= y) != (b.y <= y) {
            let t = (y - a.y) / (b.y - a.y);
            if x < a.x + t * (b.x - a.x) {
                crossings += 1;
                winding += if b.y > a.y { 1 } else { -1 };
            }
        }
    };
    let (mut start, mut last) = (Point::zero(), Point::zero());
    for seg in path.segments() {
        match seg {
            tiny_skia::PathSegment::MoveTo(p) => {
                edge(last, start);
                start = p;
                last = p;
            }
            tiny_skia::PathSegment::LineTo(p) => {
                edge(last, p);
                last = p;
            }
            tiny_skia::PathSegment::QuadTo(c, p) => {
                let mut prev = last;
                for i in 1..=16 {
                    #[allow(clippy::cast_precision_loss)]
                    let t = i as f32 / 16.0;
                    let u = 1.0 - t;
                    let q =
                        Point::from_xy(u * u * last.x + 2.0 * u * t * c.x + t * t * p.x, u * u * last.y + 2.0 * u * t * c.y + t * t * p.y);
                    edge(prev, q);
                    prev = q;
                }
                last = p;
            }
            tiny_skia::PathSegment::CubicTo(c1, c2, p) => {
                let mut prev = last;
                for i in 1..=16 {
                    #[allow(clippy::cast_precision_loss)]
                    let t = i as f32 / 16.0;
                    let u = 1.0 - t;
                    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    let q = Point::from_xy(a * last.x + b * c1.x + c * c2.x + d * p.x, a * last.y + b * c1.y + c * c2.y + d * p.y);
                    edge(prev, q);
                    prev = q;
                }
                last = p;
            }
            tiny_skia::PathSegment::Close => {
                edge(last, start);
                last = start;
            }
        }
    }
    edge(last, start);
    if on_edge {
        return true;
    }
    match rule {
        FillRule::EvenOdd => crossings % 2 == 1,
        FillRule::Winding => winding != 0,
    }
}

/// Parses a CSS colour for `fillStyle`/`strokeStyle`/`shadowColor`:
/// `[r, g, b, a]` with `a` in 0–1, or `None` (the assignment is ignored).
fn parse_color(s: &str) -> Option<[f32; 4]> {
    let tokens = chrominos_css::tokenizer::tokenize(s.trim());
    let mut p = chrominos_css::values::Parser::new(&tokens);
    let c = chrominos_css::values::parse_color(&mut p)?;
    if !p.is_exhausted() {
        return None;
    }
    // `currentcolor` on a canvas is the canvas element's colour; without
    // style here it is black, the initial value.
    let rgba = match c {
        chrominos_css::Color::Rgba(c) => c,
        chrominos_css::Color::CurrentColor => chrominos_css::Rgba::BLACK,
    };
    Some([f32::from(rgba.r), f32::from(rgba.g), f32::from(rgba.b), f32::from(rgba.a) / 255.0])
}

impl Canvases {
    /// The natural size of `<img>` `node`'s decoded image, if it has one.
    pub(crate) fn natural(&self, node: usize) -> Option<(f32, f32)> {
        self.images.get(&node).map(|d| d.natural)
    }

    /// Whether some bitmap changed since the last [`Canvases::flush`].
    pub(crate) fn has_changes(&self) -> bool {
        !self.dirty.is_empty() || !self.dirty_images.is_empty() || self.gl.values().any(|c| c.borrow().needs_present()) || self.webgpu.as_ref().is_some_and(chrominos_webgpu::Session::has_frames)
    }

    /// Copies the bitmaps script changed into the document, which owns
    /// what the page paints.
    pub(crate) fn flush(&mut self, doc: &mut Document) {
        // WebGL drawing buffers drawn since the last frame (WebGL §2.2).
        for (node, gl) in &self.gl {
            if let Some((w, h, px)) = gl.borrow_mut().present() {
                if let Some(s) = self.surfaces.get_mut(node) {
                    s.pixmap = pixmap_from(w, h, px);
                }
                self.dirty.insert(*node);
            }
        }
        // WebGPU canvases' current textures (WebGPU §21.2.5).
        if let Some(gpu) = self.webgpu.as_mut() {
            for node in gpu.frames() {
                if let Some((w, h, px)) = gpu.present(node) {
                    if let Some(s) = self.surfaces.get_mut(&node) {
                        s.pixmap = pixmap_from(w, h, px);
                    }
                    self.dirty.insert(node);
                }
            }
        }
        for index in self.dirty.drain() {
            let Some(node) = doc.node_id(index) else { continue };
            match self.surfaces.get(&index).and_then(|s| s.pixmap.as_ref()) {
                Some(p) => {
                    #[allow(clippy::cast_precision_loss)]
                    let natural = (p.width() as f32, p.height() as f32);
                    doc.canvases
                        .insert(node, CanvasPixels { width: p.width(), height: p.height(), rgba: Arc::new(p.data().to_vec()), natural });
                }
                None => {
                    doc.canvases.remove(&node);
                }
            }
        }
        // Decoded <img> images, for the engine to paint the ones script
        // loaded (FR-JS-15).
        for index in self.dirty_images.drain() {
            let Some(node) = doc.node_id(index) else { continue };
            match self.images.get(&index) {
                Some(d) => {
                    let bitmap: Arc<dyn std::any::Any + Send + Sync> = d.bitmap.clone();
                    doc.images.insert(node, chrominos_dom::ScriptImage { bitmap, natural: d.natural });
                }
                None => {
                    doc.images.remove(&node);
                }
            }
        }
    }

    /// Drops the canvases and decoded images of nodes script can no longer
    /// reach (`releaseTree`, ADR-0076).
    pub(crate) fn release(&mut self, nodes: &[usize]) {
        for n in nodes {
            self.surfaces.remove(n);
            self.images.remove(n);
            self.dirty.remove(n);
            self.dirty_images.remove(n);
            self.gl.remove(n);
        }
    }

    /// Whether an `<img>` element's image is held.
    pub(crate) fn has_image(&self, node: usize) -> bool {
        self.images.contains_key(&node)
    }
    /// Decodes an `<img>` element's image (`imgTake`/`imgBytes`), giving
    /// its natural size.
    pub(crate) fn decode_image(&mut self, node: usize, bytes: &[u8], tainted: bool) -> HostValue {
        self.dirty_images.insert(node);
        // The decoders the page's own images use: every format they read
        // (AVIF among them) loads from script too, and an SVG document is
        // drawn at three times its size, which stays its natural size.
        // Discardable: the bytes are kept, the pixels left to the
        // decoded-image cache (ADR-0073), shared with what the page paints.
        let decoded = if is_svg(bytes) {
            chrominos_gfx::Bitmap::from_svg_intrinsic_discardable(bytes, 3.0).ok().map(|(b, w, h)| (b, (w, h)))
        } else {
            #[allow(clippy::cast_precision_loss)]
            chrominos_gfx::Bitmap::decode_discardable(bytes).ok().map(|b| {
                let size = (b.width() as f32, b.height() as f32);
                (b, size)
            })
        };
        let Some((bitmap, natural)) = decoded else {
            self.images.remove(&node);
            return HostValue::Null;
        };
        self.images.insert(node, Decoded { bitmap: Arc::new(bitmap), tainted, natural });
        // `naturalWidth` and `naturalHeight` are whole pixels.
        HostValue::Array(vec![HostValue::Number(f64::from(natural.0).round()), HostValue::Number(f64::from(natural.1).round())])
    }

    /// The pixels of a drawable source (an `<img>`'s image or a canvas),
    /// whether they are tainted, and the transform from their pixels to
    /// the source's own units (its natural size): a scale for an SVG
    /// image, drawn larger than it is.
    fn source(&self, kind: &str, node: usize) -> Option<(Arc<Pixmap>, bool, Transform)> {
        match kind {
            "img" => self.images.get(&node).map(|d| {
                #[allow(clippy::cast_precision_loss)]
                let scale = Transform::from_scale(d.natural.0 / d.bitmap.width() as f32, d.natural.1 / d.bitmap.height() as f32);
                (d.bitmap.pixels().into_shared(), d.tainted, scale)
            }),
            _ if self.gl.contains_key(&node) => {
                let (w, h, px) = self.gl.get(&node)?.borrow_mut().snapshot();
                Some((Arc::new(pixmap_from(w, h, px)?), false, Transform::identity()))
            }
            _ => {
                let s = self.surfaces.get(&node)?;
                Some((Arc::new(s.pixmap.clone()?), s.tainted, Transform::identity()))
            }
        }
    }

    /// Builds the paint for a fill or stroke style. `space` maps the
    /// style's coordinates through the draw's own transform; patterns keep
    /// their source alive in `keep`.
    fn paint<'a>(
        &self,
        spec: Option<&HostValue>,
        alpha: f32,
        quality: FilterQuality,
        keep: &'a mut Option<Arc<Pixmap>>,
        tainted: &mut bool,
    ) -> Option<Paint<'a>> {
        let a = items(spec);
        let kind = text(a.first());
        let shader = match kind.as_str() {
            "c" => Shader::SolidColor(Color::from_rgba(
                f(a.get(1)) / 255.0,
                f(a.get(2)) / 255.0,
                f(a.get(3)) / 255.0,
                (f(a.get(4)) * alpha).clamp(0.0, 1.0),
            )?),
            "l" => LinearGradient::new(
                Point::from_xy(f(a.get(1)), f(a.get(2))),
                Point::from_xy(f(a.get(3)), f(a.get(4))),
                stops(a.get(5), alpha),
                SpreadMode::Pad,
                matrix(a.get(6)),
            )?,
            "r" => RadialGradient::new(
                Point::from_xy(f(a.get(1)), f(a.get(2))),
                f(a.get(3)),
                Point::from_xy(f(a.get(4)), f(a.get(5))),
                f(a.get(6)),
                stops(a.get(7), alpha),
                SpreadMode::Pad,
                matrix(a.get(8)),
            )?,
            "k" => {
                let (angle, x, y) = (f(a.get(1)), f(a.get(2)), f(a.get(3)));
                let t = matrix(a.get(5)).pre_translate(x, y).pre_concat(Transform::from_rotate(angle.to_degrees()));
                SweepGradient::new(Point::zero(), 0.0, 360.0, stops(a.get(4), alpha), SpreadMode::Pad, t)?
            }
            "p" => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let node = f(a.get(2)) as usize;
                let (pix, taint, units) = self.source(&text(a.get(1)), node)?;
                *tainted |= taint;
                let repetition = text(a.get(3));
                let mut t = matrix(a.get(4)).pre_concat(units);
                if repetition == "no-repeat" {
                    // Transparent outside the image: pad it with a transparent
                    // border, which the pad spread mode then extends.
                    let mut padded = Pixmap::new(pix.width() + 2, pix.height() + 2)?;
                    padded.draw_pixmap(1, 1, (*pix).as_ref(), &PixmapPaint::default(), Transform::identity(), None);
                    *keep = Some(Arc::new(padded));
                    t = t.pre_translate(-1.0, -1.0);
                } else {
                    *keep = Some(pix);
                }
                let pix = keep.as_ref()?;
                // tiny-skia has one spread mode for both axes: `repeat-x` and
                // `repeat-y` repeat both (a documented simplification).
                let spread = if repetition == "no-repeat" { SpreadMode::Pad } else { SpreadMode::Repeat };
                tiny_skia::Pattern::new((**pix).as_ref(), spread, quality, alpha, t)
            }
            _ => return None,
        };
        Some(Paint { shader, anti_alias: true, ..Paint::default() })
    }

    /// Draws through the clip, with shadow and composite operator.
    fn composite(&mut self, node: usize, st: &State, draw: &dyn Fn(&mut Pixmap, BlendMode)) {
        let Some(s) = self.surfaces.get_mut(&node) else { return };
        let clip = s.clip.clone();
        let Some(pm) = s.pixmap.as_mut() else { return };
        if !st.has_shadow() && !unbounded(st.op) {
            if clip.is_none() {
                draw(pm, st.op);
            } else {
                let Some(mut layer) = Pixmap::new(pm.width(), pm.height()) else { return };
                draw(&mut layer, BlendMode::SourceOver);
                pm.draw_pixmap(
                    0,
                    0,
                    layer.as_ref(),
                    &PixmapPaint { blend_mode: st.op, ..PixmapPaint::default() },
                    Transform::identity(),
                    clip.as_deref(),
                );
            }
        } else {
            let Some(mut layer) = Pixmap::new(pm.width(), pm.height()) else { return };
            draw(&mut layer, BlendMode::SourceOver);
            if st.has_shadow()
                && let Some(sh) = shadow_of(&layer, st)
            {
                let t = Transform::from_translate(st.shadow_offset.0, st.shadow_offset.1);
                pm.draw_pixmap(0, 0, sh.as_ref(), &PixmapPaint { blend_mode: st.op, ..PixmapPaint::default() }, t, clip.as_deref());
            }
            pm.draw_pixmap(
                0,
                0,
                layer.as_ref(),
                &PixmapPaint { blend_mode: st.op, ..PixmapPaint::default() },
                Transform::identity(),
                clip.as_deref(),
            );
        }
        self.dirty.insert(node);
    }

    fn fill_path(&mut self, node: usize, path: &Path, rule: FillRule, paint_spec: Option<&HostValue>, st: &State, transform: Transform) {
        let mut keep = None;
        let mut taint = false;
        let Some(paint) = self.paint(paint_spec, st.alpha, st.quality, &mut keep, &mut taint) else { return };
        let paint = paint.clone();
        let path = path.clone();
        self.composite(node, st, &|pm: &mut Pixmap, op| {
            let mut p = paint.clone();
            p.blend_mode = op;
            pm.fill_path(&path, &p, rule, transform, None);
        });
        if taint && let Some(s) = self.surfaces.get_mut(&node) {
            s.tainted = true;
        }
    }

    fn stroke_path(
        &mut self,
        node: usize,
        device_path: &Path,
        paint_spec: Option<&HostValue>,
        st: &State,
        ctm: Transform,
        stroke: &Stroke,
    ) {
        // The pen is in user space: stroke the path mapped back through the
        // transform, then draw it with the transform.
        let Some(inv) = ctm.invert() else { return };
        let Some(user) = device_path.clone().transform(inv) else { return };
        if !(stroke.width > 0.0 && stroke.width.is_finite()) {
            return;
        }
        let mut keep = None;
        let mut taint = false;
        let Some(paint) = self.paint(paint_spec, st.alpha, st.quality, &mut keep, &mut taint) else { return };
        self.composite(node, st, &|pm: &mut Pixmap, op| {
            let mut p = paint.clone();
            p.blend_mode = op;
            pm.stroke_path(&user, &p, stroke, ctm, None);
        });
        if taint && let Some(s) = self.surfaces.get_mut(&node) {
            s.tainted = true;
        }
    }

    /// Host operations for canvases (`cv…`). `node` is the first argument
    /// resolved to a node; `args` are the rest.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn call(&mut self, op: &str, node: Option<usize>, args: &[HostValue]) -> HostValue {
        let a = |i: usize| args.get(i);
        let node_arg = |i: usize| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            a(i).and_then(HostValue::as_number).filter(|n| *n >= 0.0).map(|n| n as usize)
        };
        match op {
            "cvColor" => parse_color(&text(a(0)))
                .map_or(HostValue::Null, |c| HostValue::Array(c.iter().map(|v| HostValue::Number(f64::from(*v))).collect())),
            "cvFont" => parse_font(&text(a(0))).map_or(HostValue::Null, |f| HostValue::String(f.serialized)),
            // The `font` shorthand as the CSS Font Loading API matches it:
            // `[italic, weight, [[family, generic]…]]`, or null if invalid.
            "cvFontParts" => parse_font(&text(a(0))).map_or(HostValue::Null, |f| {
                let families = f
                    .families
                    .iter()
                    .map(|fam| {
                        let (name, generic) = match fam {
                            FamilyName::Named(n) => (n.as_str(), false),
                            FamilyName::Serif => ("serif", true),
                            FamilyName::SansSerif => ("sans-serif", true),
                            FamilyName::Monospace => ("monospace", true),
                            FamilyName::Cursive => ("cursive", true),
                            FamilyName::Fantasy => ("fantasy", true),
                            FamilyName::SystemUi => ("system-ui", true),
                        };
                        HostValue::Array(vec![HostValue::String(name.to_owned()), HostValue::Bool(generic)])
                    })
                    .collect();
                HostValue::Array(vec![HostValue::Bool(f.italic), HostValue::Number(f64::from(f.weight)), HostValue::Array(families)])
            }),
            "cvInPath" => {
                let Some(path) = build_path(a(0)) else { return HostValue::Bool(false) };
                HostValue::Bool(contains(&path, f(a(1)), f(a(2)), fill_rule(a(3))))
            }
            "cvInStroke" => {
                let (Some(path), Some(inv)) = (build_path(a(0)), matrix(a(3)).invert()) else { return HostValue::Bool(false) };
                let Some(user) = path.transform(inv) else { return HostValue::Bool(false) };
                let mut stroke = stroke_style(a(4));
                stroke.dash = None;
                let Some(outline) = user.stroke(&stroke, 1.0) else { return HostValue::Bool(false) };
                let mut p = Point::from_xy(f(a(1)), f(a(2)));
                inv.map_point(&mut p);
                HostValue::Bool(contains(&outline, p.x, p.y, FillRule::Winding))
            }
            "cvMeasure" => {
                let t = lay_out_text(&text(a(0)), 0.0, 0.0, &text(a(1)), &text(a(2)), &text(a(3)), text(a(4)) == "rtl", f32::NAN);
                HostValue::Array(t.metrics.into_iter().map(|v| HostValue::Number(f64::from(v))).collect())
            }
            _ => {
                let Some(node) = node else { return HostValue::Null };
                self.canvas_op(op, node, args, &node_arg)
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn canvas_op(&mut self, op: &str, node: usize, args: &[HostValue], node_arg: &dyn Fn(usize) -> Option<usize>) -> HostValue {
        let a = |i: usize| args.get(i);
        match op {
            "cvInit" => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let (w, h) = (f(a(0)).max(0.0) as u32, f(a(1)).max(0.0) as u32);
                let pixmap = if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_AREA {
                    None
                } else {
                    Pixmap::new(w, h).map(|mut p| {
                        if matches!(a(2), Some(HostValue::Bool(true))) {
                            p.fill(Color::BLACK);
                        }
                        p
                    })
                };
                let ok = pixmap.is_some();
                self.surfaces.insert(node, Surface { pixmap, clip: None, saved: Vec::new(), tainted: false });
                self.dirty.insert(node);
                HostValue::Bool(ok)
            }
            "cvDrop" => {
                self.surfaces.remove(&node);
                self.dirty.insert(node);
                HostValue::Undefined
            }
            "cvSave" => {
                if let Some(s) = self.surfaces.get_mut(&node) {
                    s.saved.push(s.clip.clone());
                }
                HostValue::Undefined
            }
            "cvRestore" => {
                if let Some(s) = self.surfaces.get_mut(&node)
                    && let Some(c) = s.saved.pop()
                {
                    s.clip = c;
                }
                HostValue::Undefined
            }
            "cvResetClip" => {
                if let Some(s) = self.surfaces.get_mut(&node) {
                    s.clip = None;
                    s.saved.clear();
                }
                HostValue::Undefined
            }
            "cvClip" => {
                let Some(s) = self.surfaces.get_mut(&node) else { return HostValue::Undefined };
                let Some(pm) = s.pixmap.as_ref() else { return HostValue::Undefined };
                let rule = fill_rule(a(1));
                let mut mask = match &s.clip {
                    Some(m) => (**m).clone(),
                    None => {
                        let Some(mut m) = Mask::new(pm.width(), pm.height()) else { return HostValue::Undefined };
                        m.data_mut().fill(255);
                        m
                    }
                };
                match build_path(a(0)) {
                    Some(path) => mask.intersect_path(&path, rule, true, Transform::identity()),
                    None => mask.clear(), // an empty path clips everything away
                }
                s.clip = Some(Arc::new(mask));
                HostValue::Undefined
            }
            "cvFill" => {
                if let Some(path) = build_path(a(0)) {
                    let st = State::parse(a(3));
                    self.fill_path(node, &path, fill_rule(a(1)), a(2), &st, Transform::identity());
                }
                HostValue::Undefined
            }
            "cvStroke" => {
                if let Some(path) = build_path(a(0)) {
                    let st = State::parse(a(2));
                    self.stroke_path(node, &path, a(1), &st, matrix(a(3)), &stroke_style(a(4)));
                }
                HostValue::Undefined
            }
            "cvClear" => {
                if let Some(path) = build_path(a(0)) {
                    let Some(s) = self.surfaces.get_mut(&node) else { return HostValue::Undefined };
                    let clip = s.clip.clone();
                    if let Some(pm) = s.pixmap.as_mut() {
                        let paint = Paint { blend_mode: BlendMode::Clear, anti_alias: true, ..Paint::default() };
                        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), clip.as_deref());
                        self.dirty.insert(node);
                    }
                }
                HostValue::Undefined
            }
            "cvImage" => {
                // cvImage(canvas, kind, source, [sx, sy, sw, sh], [dx, dy, dw, dh], ctm, state)
                let Some(src) = node_arg(1) else { return HostValue::Bool(false) };
                let Some((pix, taint, units)) = self.source(&text(a(0)), src) else { return HostValue::Bool(false) };
                let s = numbers(a(2));
                let d = numbers(a(3));
                if s.len() < 4 || d.len() < 4 || s[2] == 0.0 || s[3] == 0.0 || d[2] == 0.0 || d[3] == 0.0 {
                    return HostValue::Bool(true);
                }
                let st = State::parse(a(5));
                // Source rectangle → destination rectangle, then the CTM.
                let t = matrix(a(4)).pre_translate(d[0], d[1]).pre_scale(d[2] / s[2], d[3] / s[3]).pre_translate(-s[0], -s[1]);
                let Some(rect) = Rect::from_xywh(s[0].min(s[0] + s[2]), s[1].min(s[1] + s[3]), s[2].abs(), s[3].abs()) else {
                    return HostValue::Bool(true);
                };
                let path = PathBuilder::from_rect(rect);
                let quality = st.quality;
                let alpha = st.alpha;
                self.composite(node, &st, &|pm: &mut Pixmap, op| {
                    let shader = tiny_skia::Pattern::new(pix.as_ref().as_ref(), SpreadMode::Pad, quality, alpha, units);
                    let paint = Paint { shader, blend_mode: op, anti_alias: true, ..Paint::default() };
                    pm.fill_path(&path, &paint, FillRule::Winding, t, None);
                });
                if taint && let Some(s) = self.surfaces.get_mut(&node) {
                    s.tainted = true;
                }
                HostValue::Bool(true)
            }
            "cvText" => {
                // cvText(canvas, mode, text, x, y, font, align, baseline, direction, maxWidth, paint, state, ctm, stroke)
                let max = a(8).and_then(HostValue::as_number).map_or(f32::NAN, |n| {
                    #[allow(clippy::cast_possible_truncation)]
                    let v = n as f32;
                    v
                });
                let t = lay_out_text(&text(a(1)), f(a(2)), f(a(3)), &text(a(4)), &text(a(5)), &text(a(6)), text(a(7)) == "rtl", max);
                let Some(path) = t.path else { return HostValue::Undefined };
                let st = State::parse(a(10));
                let ctm = matrix(a(11));
                if text(a(0)) == "stroke" {
                    let Some(device) = path.transform(ctm) else { return HostValue::Undefined };
                    self.stroke_path(node, &device, a(9), &st, ctm, &stroke_style(a(12)));
                } else {
                    self.fill_path(node, &path, FillRule::Winding, a(9), &st, ctm);
                }
                HostValue::Undefined
            }
            "cvTainted" => HostValue::Bool(self.surfaces.get(&node).is_some_and(|s| s.tainted)),
            "cvGet" => {
                // cvGet(canvas, x, y, w, h) → straight RGBA as a binary string
                #[allow(clippy::cast_possible_truncation)]
                let (x, y, w, h) = (f(a(0)) as i64, f(a(1)) as i64, f(a(2)) as i64, f(a(3)) as i64);
                let (Ok(wu), Ok(hu)) = (usize::try_from(w), usize::try_from(h)) else { return HostValue::Null };
                let mut out = vec![0u8; wu * hu * 4];
                if let Some(pm) = self.surfaces.get(&node).and_then(|s| s.pixmap.as_ref()) {
                    let (pw, ph) = (i64::from(pm.width()), i64::from(pm.height()));
                    let data = pm.data();
                    for row in 0..h {
                        let sy = y + row;
                        if sy < 0 || sy >= ph {
                            continue;
                        }
                        for col in 0..w {
                            let sx = x + col;
                            if sx < 0 || sx >= pw {
                                continue;
                            }
                            #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
                            let (si, di) = (((sy * pw + sx) * 4) as usize, ((row * w + col) * 4) as usize);
                            let px = &data[si..si + 4];
                            let al = px[3];
                            let un = |c: u8| {
                                if al == 0 {
                                    0
                                } else {
                                    u8::try_from((u16::from(c) * 255 + u16::from(al) / 2) / u16::from(al)).unwrap_or(255)
                                }
                            };
                            out[di..di + 4].copy_from_slice(&[un(px[0]), un(px[1]), un(px[2]), al]);
                        }
                    }
                }
                HostValue::String(latin1(&out))
            }
            "cvPut" => {
                // cvPut(canvas, bytes, w, h, dx, dy, dirtyX, dirtyY, dirtyW, dirtyH)
                let bytes = from_latin1(&text(a(0)));
                #[allow(clippy::cast_possible_truncation)]
                let (w, h, dx, dy, rx, ry, rw, rh) = (
                    f(a(1)) as i64,
                    f(a(2)) as i64,
                    f(a(3)) as i64,
                    f(a(4)) as i64,
                    f(a(5)) as i64,
                    f(a(6)) as i64,
                    f(a(7)) as i64,
                    f(a(8)) as i64,
                );
                let Some(pm) = self.surfaces.get_mut(&node).and_then(|s| s.pixmap.as_mut()) else { return HostValue::Undefined };
                let (pw, ph) = (i64::from(pm.width()), i64::from(pm.height()));
                let data = pm.data_mut();
                for row in ry.max(0)..(ry + rh).min(h) {
                    for col in rx.max(0)..(rx + rw).min(w) {
                        let (tx, ty) = (dx + col, dy + row);
                        if tx < 0 || ty < 0 || tx >= pw || ty >= ph {
                            continue;
                        }
                        #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
                        let (si, di) = (((row * w + col) * 4) as usize, ((ty * pw + tx) * 4) as usize);
                        let Some(px) = bytes.get(si..si + 4) else { continue };
                        let al = u16::from(px[3]);
                        let pre = |c: u8| u8::try_from((u16::from(c) * al + 127) / 255).unwrap_or(255);
                        data[di..di + 4].copy_from_slice(&[pre(px[0]), pre(px[1]), pre(px[2]), px[3]]);
                    }
                }
                self.dirty.insert(node);
                HostValue::Undefined
            }
            "cvEncode" => {
                // cvEncode(canvas, type, quality, dataUrl) → data: URL or binary string
                // A WebGL canvas encodes its drawing buffer as it is now.
                if let Some(gl) = self.gl.get(&node) {
                    let (w, h, px) = gl.borrow_mut().snapshot();
                    if let Some(s) = self.surfaces.get_mut(&node) {
                        s.pixmap = pixmap_from(w, h, px);
                    }
                }
                let (mime, bytes) = self.encode(node, &text(a(0)), a(1).and_then(HostValue::as_number));
                if matches!(a(2), Some(HostValue::Bool(true))) {
                    if bytes.is_empty() {
                        return HostValue::String("data:,".into());
                    }
                    return HostValue::String(format!("data:{mime};base64,{}", base64(&bytes)));
                }
                HostValue::Array(vec![HostValue::String(mime.into()), HostValue::String(latin1(&bytes))])
            }
            "imgSize" => match self.images.get(&node) {
                Some(d) => {
                    HostValue::Array(vec![HostValue::Number(f64::from(d.bitmap.width())), HostValue::Number(f64::from(d.bitmap.height()))])
                }
                None => HostValue::Null,
            },
            "imgDrop" => {
                if self.images.remove(&node).is_some() {
                    self.dirty_images.insert(node);
                }
                HostValue::Undefined
            }
            _ => HostValue::Undefined,
        }
    }

    /// A WebGL call on a canvas's context: `args` are the operation and its
    /// arguments (ADR-0056).
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub(crate) fn gl(&mut self, node: usize, args: &[HostValue]) -> HostValue {
        let op = text(args.first());
        let a = |i: usize| args.get(i + 1);
        match op.as_str() {
            // glNew(webgl2, alpha, depth, stencil, antialias, premultiplied, preserve, w, h)
            "glNew" => {
                let b = |i: usize| matches!(a(i), Some(HostValue::Bool(true)));
                let attrs = chrominos_webgl::Attrs { alpha: b(1), depth: b(2), stencil: b(3), antialias: b(4), premultiplied: b(5), preserve: b(6) };
                let (w, h) = (f(a(7)).max(0.0) as u32, f(a(8)).max(0.0) as u32);
                let Some(mut ctx) = chrominos_webgl::Context::new(b(0), attrs, w, h) else { return HostValue::Bool(false) };
                let (pw, ph, px) = ctx.snapshot();
                self.surfaces.insert(node, Surface { pixmap: pixmap_from(pw, ph, px), clip: None, saved: Vec::new(), tainted: false });
                self.dirty.insert(node);
                self.gl.insert(node, std::cell::RefCell::new(ctx));
                HostValue::Bool(true)
            }
            "glResize" => {
                let (w, h) = (f(a(0)).max(0.0) as u32, f(a(1)).max(0.0) as u32);
                if let Some(gl) = self.gl.get(&node) {
                    let mut gl = gl.borrow_mut();
                    gl.resize(w, h);
                    let (pw, ph, px) = gl.snapshot();
                    if let Some(s) = self.surfaces.get_mut(&node) {
                        s.pixmap = pixmap_from(pw, ph, px);
                    }
                    self.dirty.insert(node);
                }
                HostValue::Undefined
            }
            "glSize" => match self.gl.get(&node) {
                Some(gl) => {
                    let (w, h) = gl.borrow().size();
                    HostValue::Array(vec![HostValue::Number(f64::from(w)), HostValue::Number(f64::from(h))])
                }
                None => HostValue::Null,
            },
            "glDrop" => {
                self.gl.remove(&node);
                HostValue::Undefined
            }
            // texImageDom(target, level, internal, format, type, sub, x, y, z,
            // kind, node | w, h, bytes): an image, canvas or ImageData source.
            "texImageDom" => {
                let n = |i: usize| f(a(i));
                let kind = text(a(9));
                let pixels = if kind == "bytes" {
                    chrominos_webgl::DomPixels { width: n(10) as u32, height: n(11) as u32, rgba: from_latin1(&text(a(12))) }
                } else {
                    let Some((pix, tainted, _)) = self.source(&kind, n(10) as usize) else { return HostValue::Null };
                    if tainted {
                        return HostValue::String("tainted".into());
                    }
                    chrominos_webgl::DomPixels { width: pix.width(), height: pix.height(), rgba: (*pix).clone().take_demultiplied() }
                };
                let Some(gl) = self.gl.get(&node) else { return HostValue::Null };
                let mut gl = gl.borrow_mut();
                let (target, level, internal, format, ty) = (n(0) as u32, n(1) as i32, n(2) as u32, n(3) as u32, n(4) as u32);
                if matches!(a(5), Some(HostValue::Bool(true))) {
                    gl.tex_sub_image(target, level, n(6) as i32, n(7) as i32, n(8) as i32, 0, 0, 1, format, ty, None, Some(&pixels));
                } else {
                    gl.tex_image(target, level, internal, 0, 0, 1, 0, format, ty, None, Some(&pixels));
                }
                HostValue::Undefined
            }
            _ => {
                let Some(gl) = self.gl.get(&node) else { return HostValue::Null };
                let vals: Vec<chrominos_webgl::Value> = args.iter().skip(1).map(to_gl).collect();
                from_gl(gl.borrow_mut().call(&op, &vals))
            }
        }
    }

    /// A WebGPU operation (`gpu`, FR-WEBGPU-1): `node` is the canvas for
    /// the canvas operations. Results: plain values, `["json", text]` for
    /// structures, `["error", "Name: message"]` for exceptions.
    pub(crate) fn gpu(&mut self, node: Option<usize>, args: &[HostValue]) -> HostValue {
        let op = text(args.first());
        let rest = args.get(1..).unwrap_or(&[]);
        let mut vals: Vec<serde_json::Value> = rest.iter().map(to_json).collect();
        match op.as_str() {
            // The current texture to the canvas (after the task that drew it).
            "present" => {
                let Some(node) = node else { return HostValue::Null };
                let session = self.webgpu.get_or_insert_with(chrominos_webgpu::Session::new);
                if let Some((w, h, px)) = session.present(node) {
                    if let Some(s) = self.surfaces.get_mut(&node) {
                        s.pixmap = pixmap_from(w, h, px);
                    }
                    self.dirty.insert(node);
                }
                return HostValue::Null;
            }
            "configure" | "unconfigure" | "currentTexture" => {
                let Some(node) = node else { return HostValue::Null };
                if let Some(v) = vals.first_mut() {
                    *v = serde_json::Value::from(node);
                }
                if op == "configure" && !self.surfaces.contains_key(&node) {
                    self.surfaces.insert(node, Surface { pixmap: None, clip: None, saved: Vec::new(), tainted: false });
                }
            }
            // copyExternal(kind, node, destination, size, options): a DOM
            // image or canvas into a texture.
            "copyExternal" => {
                let (kind, src) = (text(rest.first()), f(rest.get(1)) as usize);
                let Some((pix, tainted, _)) = self.source(&kind, src) else { return HostValue::Null };
                if tainted {
                    return HostValue::String("tainted".into());
                }
                let rgba = (*pix).clone().take_demultiplied();
                let args = [vals[2].clone(), vals[3].clone(), serde_json::Value::String(chrominos_webgpu::latin1(&rgba)), serde_json::Value::from(pix.width()), vals[4].clone()];
                let session = self.webgpu.get_or_insert_with(chrominos_webgpu::Session::new);
                return from_json(session.call("writeTextureRgba", &args));
            }
            _ => {}
        }
        let session = self.webgpu.get_or_insert_with(chrominos_webgpu::Session::new);
        from_json(session.call(&op, &vals))
    }

    /// Encodes a canvas for `toDataURL`/`toBlob` (HTML §4.12.5.2): PNG by
    /// default, JPEG (quality 0–1, default 0.92) and WebP (lossless) on
    /// request.
    fn encode(&self, node: usize, mime: &str, quality: Option<f64>) -> (&'static str, Vec<u8>) {
        let Some(pm) = self.surfaces.get(&node).and_then(|s| s.pixmap.as_ref()) else { return ("image/png", Vec::new()) };
        let (w, h) = (pm.width(), pm.height());
        let rgba = pm.clone().take_demultiplied();
        let mut out = Vec::new();
        match mime.to_ascii_lowercase().as_str() {
            "image/jpeg" => {
                // No alpha in JPEG: composite onto black, as Chrome does.
                let rgb: Vec<u8> = pm.data().as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let q = quality.filter(|q| (0.0..=1.0).contains(q)).map_or(92, |q| (q * 100.0).round() as u8).max(1);
                let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, q);
                if image::ImageEncoder::write_image(enc, &rgb, w, h, image::ExtendedColorType::Rgb8).is_ok() {
                    return ("image/jpeg", out);
                }
                out.clear();
            }
            "image/webp" => {
                let enc = image::codecs::webp::WebPEncoder::new_lossless(&mut out);
                if image::ImageEncoder::write_image(enc, &rgba, w, h, image::ExtendedColorType::Rgba8).is_ok() {
                    return ("image/webp", out);
                }
                out.clear();
            }
            _ => {}
        }
        let enc = image::codecs::png::PngEncoder::new(&mut out);
        if image::ImageEncoder::write_image(enc, &rgba, w, h, image::ExtendedColorType::Rgba8).is_err() {
            out.clear();
        }
        ("image/png", out)
    }
}

/// Whether `bytes` are an SVG document rather than a raster image, as the
/// engine tells them apart: markup after any leading whitespace.
fn is_svg(bytes: &[u8]) -> bool {
    let head: Vec<u8> = bytes.iter().copied().skip_while(u8::is_ascii_whitespace).take(5).collect();
    head.starts_with(b"<svg") || head.starts_with(b"<?xml") || head.starts_with(b"<!--")
}

/// A WebGL drawing buffer (premultiplied RGBA, top row first) as a pixmap.
fn pixmap_from(w: u32, h: u32, px: Vec<u8>) -> Option<Pixmap> {
    Pixmap::from_vec(px, IntSize::from_wh(w, h)?)
}

/// A script value for WebGPU: strings starting with U+0100 are JSON (byte
/// strings are Latin-1, so never start with it).
fn to_json(v: &HostValue) -> serde_json::Value {
    use serde_json::Value as J;
    match v {
        HostValue::Undefined | HostValue::Null => J::Null,
        HostValue::Bool(b) => J::Bool(*b),
        HostValue::Number(n) => serde_json::Number::from_f64(*n).map_or(J::Null, J::Number),
        HostValue::String(s) => match s.strip_prefix('\u{100}') {
            Some(json) => serde_json::from_str(json).unwrap_or(J::Null),
            None => J::String(s.clone()),
        },
        HostValue::Array(a) => J::Array(a.iter().map(to_json).collect()),
    }
}

/// A WebGPU result for script (see [`Canvases::gpu`]).
fn from_json(r: Result<serde_json::Value, String>) -> HostValue {
    use serde_json::Value as J;
    match r {
        Err(e) => HostValue::Array(vec![HostValue::String("error".into()), HostValue::String(e)]),
        Ok(J::Null) => HostValue::Null,
        Ok(J::Bool(b)) => HostValue::Bool(b),
        Ok(J::Number(n)) => HostValue::Number(n.as_f64().unwrap_or(0.0)),
        Ok(J::String(s)) => HostValue::String(s),
        Ok(v) => HostValue::Array(vec![HostValue::String("json".into()), HostValue::String(v.to_string())]),
    }
}

fn to_gl(v: &HostValue) -> chrominos_webgl::Value {
    use chrominos_webgl::Value as V;
    match v {
        HostValue::Undefined => V::Undefined,
        HostValue::Null => V::Null,
        HostValue::Bool(b) => V::Bool(*b),
        HostValue::Number(n) => V::Num(*n),
        HostValue::String(s) => V::Str(s.clone()),
        HostValue::Array(a) => V::Arr(a.iter().map(to_gl).collect()),
    }
}

fn from_gl(v: chrominos_webgl::Value) -> HostValue {
    use chrominos_webgl::Value as V;
    match v {
        V::Undefined => HostValue::Undefined,
        V::Null => HostValue::Null,
        V::Bool(b) => HostValue::Bool(b),
        V::Num(n) => HostValue::Number(n),
        V::Str(s) => HostValue::String(s),
        V::Arr(a) => HostValue::Array(a.into_iter().map(from_gl).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_pads() {
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        assert_eq!(base64(b"Man"), "TWFu");
    }

    #[test]
    fn fonts_parse_and_serialize_like_chrome() {
        assert_eq!(parse_font("10px sans-serif").unwrap().serialized, "10px sans-serif");
        assert_eq!(parse_font("bold 12px Arial").unwrap().serialized, "bold 12px Arial");
        assert_eq!(
            parse_font("italic 600 2em/3 \"Times New Roman\", serif").unwrap().serialized,
            "italic 600 20px \"Times New Roman\", serif"
        );
        assert!(parse_font("12px").is_none());
        assert!(parse_font("inherit").is_none());
    }

    #[test]
    fn point_in_path_rules() {
        let mut pb = PathBuilder::new();
        pb.push_rect(Rect::from_xywh(0.0, 0.0, 10.0, 10.0).unwrap());
        pb.push_rect(Rect::from_xywh(2.0, 2.0, 6.0, 6.0).unwrap());
        let p = pb.finish().unwrap();
        assert!(contains(&p, 5.0, 5.0, FillRule::Winding));
        assert!(!contains(&p, 5.0, 5.0, FillRule::EvenOdd));
        assert!(contains(&p, 1.0, 5.0, FillRule::EvenOdd));
        assert!(!contains(&p, 11.0, 5.0, FillRule::Winding));
    }
}
