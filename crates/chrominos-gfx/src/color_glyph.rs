//! `COLR`/`CPAL` colour glyphs (OpenType 1.9 `COLR` versions 0 and 1),
//! painted into a premultiplied RGBA bitmap with tiny-skia, as Skia's
//! `SkScalerContext` does for `COLR` fonts (web emoji fonts such as
//! Twemoji or Noto Color Emoji's COLRv1 build).
//!
//! Version 0 glyphs are layers of outlines in palette colours; version 1
//! adds gradients, transforms, clips and compositing. Linear and radial
//! gradients (two-point conical for radial ones) are drawn as tiny-skia
//! gradients, sweep gradients as their middle colour.

use crate::glyph_cache::GlyphMask;
use chrominos_text::colr::{ClipBox, CompositeMode, GradientExtend, Paint, Painter};
use chrominos_text::{FaceId, FontContext, FontTransform, OutlineBuilder, RgbaColor};
use std::sync::Arc;

struct PathSink(tiny_skia::PathBuilder);

impl OutlineBuilder for PathSink {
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

struct Canvas<'f> {
    fonts: &'f FontContext,
    face: FaceId,
    size: f32,
    /// The current transform, font units to bitmap pixels.
    transforms: Vec<tiny_skia::Transform>,
    /// The last outline given, in font units, with the transform then.
    path: Option<(tiny_skia::Path, tiny_skia::Transform)>,
    clips: Vec<tiny_skia::Mask>,
    /// The layers being drawn, the bottom one the glyph's bitmap, each
    /// with how it is composited onto the one below.
    layers: Vec<(tiny_skia::Pixmap, tiny_skia::BlendMode)>,
    width: u32,
    height: u32,
}

fn color(c: RgbaColor) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(c.red, c.green, c.blue, c.alpha)
}

fn spread(e: GradientExtend) -> tiny_skia::SpreadMode {
    match e {
        GradientExtend::Pad => tiny_skia::SpreadMode::Pad,
        GradientExtend::Repeat => tiny_skia::SpreadMode::Repeat,
        GradientExtend::Reflect => tiny_skia::SpreadMode::Reflect,
    }
}

fn blend(m: CompositeMode) -> tiny_skia::BlendMode {
    use tiny_skia::BlendMode as B;
    match m {
        CompositeMode::Clear => B::Clear,
        CompositeMode::Source => B::Source,
        CompositeMode::Destination => B::Destination,
        CompositeMode::SourceOver => B::SourceOver,
        CompositeMode::DestinationOver => B::DestinationOver,
        CompositeMode::SourceIn => B::SourceIn,
        CompositeMode::DestinationIn => B::DestinationIn,
        CompositeMode::SourceOut => B::SourceOut,
        CompositeMode::DestinationOut => B::DestinationOut,
        CompositeMode::SourceAtop => B::SourceAtop,
        CompositeMode::DestinationAtop => B::DestinationAtop,
        CompositeMode::Xor => B::Xor,
        CompositeMode::Plus => B::Plus,
        CompositeMode::Screen => B::Screen,
        CompositeMode::Overlay => B::Overlay,
        CompositeMode::Darken => B::Darken,
        CompositeMode::Lighten => B::Lighten,
        CompositeMode::ColorDodge => B::ColorDodge,
        CompositeMode::ColorBurn => B::ColorBurn,
        CompositeMode::HardLight => B::HardLight,
        CompositeMode::SoftLight => B::SoftLight,
        CompositeMode::Difference => B::Difference,
        CompositeMode::Exclusion => B::Exclusion,
        CompositeMode::Multiply => B::Multiply,
        CompositeMode::Hue => B::Hue,
        CompositeMode::Saturation => B::Saturation,
        CompositeMode::Color => B::Color,
        CompositeMode::Luminosity => B::Luminosity,
    }
}

impl Canvas<'_> {
    fn transform(&self) -> tiny_skia::Transform {
        self.transforms.last().copied().unwrap_or_default()
    }

    fn mask_of(&self, path: &tiny_skia::Path, t: tiny_skia::Transform) -> Option<tiny_skia::Mask> {
        let mut m = tiny_skia::Mask::new(self.width, self.height)?;
        m.fill_path(path, tiny_skia::FillRule::Winding, true, t);
        if let Some(outer) = self.clips.last() {
            // Intersect with the clip already in force.
            let mut both = outer.clone();
            let (a, b) = (both.data_mut(), m.data());
            for (x, y) in a.iter_mut().zip(b) {
                *x = u8::try_from(u16::from(*x) * u16::from(*y) / 255).unwrap_or(255);
            }
            return Some(both);
        }
        Some(m)
    }
}

impl<'a> Painter<'a> for Canvas<'_> {
    fn outline_glyph(&mut self, glyph_id: chrominos_text::GlyphId) {
        let mut sink = PathSink(tiny_skia::PathBuilder::new());
        self.path = if self.fonts.outline_glyph(self.face, glyph_id.0, self.size, &mut sink) {
            sink.0.finish().map(|p| (p, self.transform()))
        } else {
            None
        };
    }

    fn paint(&mut self, paint: Paint<'a>) {
        let t = self.transform();
        let shader = match paint {
            Paint::Solid(c) => tiny_skia::Shader::SolidColor(color(c)),
            Paint::LinearGradient(g) => {
                let stops: Vec<_> = g.stops(0, &[]).map(|s| tiny_skia::GradientStop::new(s.stop_offset, color(s.color))).collect();
                match tiny_skia::LinearGradient::new(
                    tiny_skia::Point::from_xy(g.x0, g.y0),
                    tiny_skia::Point::from_xy(g.x1, g.y1),
                    stops,
                    spread(g.extend),
                    t,
                ) {
                    Some(s) => s,
                    None => return,
                }
            }
            Paint::RadialGradient(g) => {
                let stops: Vec<_> = g.stops(0, &[]).map(|s| tiny_skia::GradientStop::new(s.stop_offset, color(s.color))).collect();
                match tiny_skia::RadialGradient::new(
                    tiny_skia::Point::from_xy(g.x0, g.y0),
                    g.r0.max(0.0),
                    tiny_skia::Point::from_xy(g.x1, g.y1),
                    g.r1.max(0.0),
                    stops,
                    spread(g.extend),
                    t,
                ) {
                    Some(s) => s,
                    None => return,
                }
            }
            Paint::SweepGradient(g) => {
                let stops: Vec<_> = g.stops(0, &[]).collect();
                match stops.get(stops.len() / 2) {
                    Some(s) => tiny_skia::Shader::SolidColor(color(s.color)),
                    None => return,
                }
            }
        };
        let rect = tiny_skia::Rect::from_xywh(0.0, 0.0, self.width as f32, self.height as f32);
        let (Some(rect), Some((layer, _))) = (rect, self.layers.last_mut()) else { return };
        let paint = tiny_skia::Paint { shader, anti_alias: true, ..tiny_skia::Paint::default() };
        layer.fill_rect(rect, &paint, tiny_skia::Transform::identity(), self.clips.last());
    }

    fn push_clip(&mut self) {
        let mask = match &self.path {
            Some((p, t)) => self.mask_of(p, *t),
            None => tiny_skia::Mask::new(self.width, self.height),
        };
        if let Some(m) = mask {
            self.clips.push(m);
        }
    }

    fn push_clip_box(&mut self, b: ClipBox) {
        let t = self.transform();
        let rect = tiny_skia::Rect::from_ltrb(b.x_min, b.y_min, b.x_max, b.y_max);
        let mask = rect.map(tiny_skia::PathBuilder::from_rect).and_then(|p| self.mask_of(&p, t));
        if let Some(m) = mask {
            self.clips.push(m);
        }
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn push_layer(&mut self, mode: CompositeMode) {
        if let Some(p) = tiny_skia::Pixmap::new(self.width, self.height) {
            self.layers.push((p, blend(mode)));
        }
    }

    fn pop_layer(&mut self) {
        if self.layers.len() < 2 {
            return;
        }
        let Some((top, mode)) = self.layers.pop() else { return };
        if let Some((below, _)) = self.layers.last_mut() {
            let paint = tiny_skia::PixmapPaint { blend_mode: mode, ..tiny_skia::PixmapPaint::default() };
            below.draw_pixmap(0, 0, top.as_ref(), &paint, tiny_skia::Transform::identity(), None);
        }
    }

    fn push_transform(&mut self, t: FontTransform) {
        let next = self.transform().pre_concat(tiny_skia::Transform::from_row(t.a, t.b, t.c, t.d, t.e, t.f));
        self.transforms.push(next);
    }

    fn pop_transform(&mut self) {
        if self.transforms.len() > 1 {
            self.transforms.pop();
        }
    }
}

/// Paints the `COLR` glyph at `size` px, its origin `shift` px right of
/// the pen.
pub(crate) fn paint(fonts: &FontContext, face: FaceId, glyph: u16, size: f32, shift: f32) -> Option<GlyphMask> {
    let scale = size / f32::from(fonts.units_per_em(face));
    // The bitmap spans the em box with room around it: from a quarter em
    // left of the pen to one and a half right, from one and a quarter
    // above the baseline to half an em below.
    #[allow(clippy::cast_possible_truncation)]
    let (left, top) = ((-0.25 * size).floor() as i32, (-1.25 * size).floor() as i32);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (width, height) = ((1.75 * size).ceil().max(1.0) as u32 + 2, (1.75 * size).ceil().max(1.0) as u32 + 2);
    #[allow(clippy::cast_precision_loss)]
    let base = tiny_skia::Transform::from_row(scale, 0.0, 0.0, -scale, shift - left as f32, -top as f32);
    let mut canvas = Canvas {
        fonts,
        face,
        size,
        transforms: vec![base],
        path: None,
        clips: Vec::new(),
        layers: vec![(tiny_skia::Pixmap::new(width, height)?, tiny_skia::BlendMode::SourceOver)],
        width,
        height,
    };
    let fg = RgbaColor::new(0, 0, 0, 255);
    if !fonts.paint_color_glyph(face, glyph, fg, &mut canvas) {
        return None;
    }
    while canvas.layers.len() > 1 {
        Painter::pop_layer(&mut canvas);
    }
    let (pixmap, _) = canvas.layers.pop()?;
    let coverage: Vec<u8> = pixmap.data().as_chunks::<4>().0.iter().map(|p| p[3]).collect();
    if coverage.iter().all(|&c| c == 0) {
        return None;
    }
    Some(GlyphMask { left, top, width, height, coverage, lcd: None, color: Some(Arc::new(pixmap)) })
}
