//! # chrominos-gfx
//!
//! Graphics primitives and rasterisation — Chrominos' equivalent of
//! Chromium's `cc` paint ops + Skia.
//!
//! * [`DisplayList`] — an ordered list of [`DisplayItem`]s, produced by the
//!   paint phase (page content) and by the browser UI.
//! * [`Canvas`] — a CPU raster target backed by [tiny-skia] (a Rust port of a
//!   Skia subset), with a sub-pixel-positioned glyph cache.
//!
//! Coordinates are CSS px; `Canvas` maps them 1:1 to device pixels (device
//! scale factor 1; HiDPI is a roadmap item).
//!
//! [tiny-skia]: https://github.com/linebender/tiny-skia

mod color_glyph;
pub mod glyph_cache;
#[cfg(target_os = "macos")]
mod imageio;

use chrominos_text::{FaceId, FontContext};
use std::path::Path;

/// A straight-alpha sRGB colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Color {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
    /// Alpha (255 = opaque).
    pub a: u8,
}

impl Color {
    /// Opaque colour.
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
    /// Colour with alpha.
    #[must_use]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
    /// Opaque white.
    pub const WHITE: Color = Color::rgb(255, 255, 255);
    /// Opaque black.
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    /// Fully transparent.
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);
}

/// A rectangle in CSS px.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct RectF {
    /// Left.
    pub x: f32,
    /// Top.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

impl RectF {
    /// Creates a rectangle.
    #[must_use]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Intersection with `o` (may be empty).
    #[must_use]
    pub fn intersect(&self, o: &RectF) -> RectF {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = (self.x + self.w).min(o.x + o.w);
        let b = (self.y + self.h).min(o.y + o.h);
        RectF::new(x, y, (r - x).max(0.0), (b - y).max(0.0))
    }

    /// The smallest rectangle holding both (an empty one adds nothing).
    #[must_use]
    pub fn union(&self, o: &RectF) -> RectF {
        if o.is_empty() {
            return *self;
        }
        if self.is_empty() {
            return *o;
        }
        let (x0, y0) = (self.x.min(o.x), self.y.min(o.y));
        let (x1, y1) = ((self.x + self.w).max(o.x + o.w), (self.y + self.h).max(o.y + o.h));
        RectF::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// Whether the rectangle has no area.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    /// Rounds all edges to whole pixels (Blink's `PixelSnappedIntRect`).
    #[must_use]
    pub fn snapped(&self) -> RectF {
        let x = self.x.round();
        let y = self.y.round();
        RectF::new(x, y, (self.x + self.w).round() - x, (self.y + self.h).round() - y)
    }

    /// Whether `(px, py)` lies inside.
    #[must_use]
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// A positioned glyph for [`DisplayItem::Glyphs`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionedGlyph {
    /// Face.
    pub face: FaceId,
    /// Glyph id.
    pub glyph_id: u16,
    /// Pen x (absolute).
    pub x: f32,
    /// Baseline y (absolute, positive down).
    pub y: f32,
}

/// One drawing command.
#[derive(Clone, Debug, PartialEq)]
pub enum DisplayItem {
    /// Fill a rectangle.
    FillRect {
        /// Area.
        rect: RectF,
        /// Colour.
        color: Color,
    },
    /// Fill a rounded rectangle.
    FillRoundedRect {
        /// Area.
        rect: RectF,
        /// Corner radius.
        radius: f32,
        /// Colour.
        color: Color,
    },
    /// Stroke a rounded rectangle's outline.
    StrokeRoundedRect {
        /// Area (the stroke is centred on this outline).
        rect: RectF,
        /// Corner radius.
        radius: f32,
        /// Stroke width.
        width: f32,
        /// Colour.
        color: Color,
    },
    /// Fill a circle.
    FillCircle {
        /// Centre x.
        cx: f32,
        /// Centre y.
        cy: f32,
        /// Radius.
        r: f32,
        /// Colour.
        color: Color,
    },
    /// Fill a polygon (anti-aliased).
    FillPolygon {
        /// Vertices in order.
        points: Vec<(f32, f32)>,
        /// Colour.
        color: Color,
    },
    /// Stroke a polyline.
    StrokePolyline {
        /// Points.
        points: Vec<(f32, f32)>,
        /// Stroke width.
        width: f32,
        /// Colour.
        color: Color,
    },
    /// Draw glyphs of one size and colour.
    Glyphs {
        /// Glyphs to draw.
        glyphs: Vec<PositionedGlyph>,
        /// Font size in px.
        size: f32,
        /// Colour.
        color: Color,
    },
    /// Intersect the clip with a rectangle until the matching `PopClip`.
    PushClip(RectF),
    /// Restore the previous clip.
    PopClip,
    /// Draw a bitmap scaled into `rect` (`object-fit: fill`).
    Image {
        /// Destination rectangle.
        rect: RectF,
        /// The decoded image.
        bitmap: std::sync::Arc<Bitmap>,
    },
    /// Tile a bitmap over `area` (CSS Backgrounds 3 §3): one tile is drawn
    /// at `tile` and repeated along the axes `repeat` says.
    ImageTiles {
        /// The painting area: nothing is drawn outside it.
        area: RectF,
        /// One tile's position and size.
        tile: RectF,
        /// Whether the tile repeats horizontally and vertically.
        repeat: (bool, bool),
        /// The decoded image.
        bitmap: std::sync::Arc<Bitmap>,
    },
    /// Until the matching `PopMask`, drawing is multiplied by the alpha of
    /// these mask layers, added together (CSS Masking 1 §7); nothing shows
    /// outside them.
    PushMask(std::sync::Arc<[MaskLayer]>),
    /// End of masked content.
    PopMask,
    /// Where embedded content (a frame's page) is drawn, in paint order:
    /// [`Canvas::draw_scrolled_with`] hands `id` and the area, moved to
    /// canvas coordinates, to its caller. Nothing is drawn otherwise.
    Embed {
        /// The embedder's id for the content (a node index).
        id: usize,
        /// The content box.
        rect: RectF,
    },
    /// Until the matching `PopFixed`, items do not scroll
    /// (`position: fixed` content): see [`Canvas::draw_scrolled`].
    PushFixed,
    /// End of fixed content.
    PopFixed,
    /// Until the matching `PopOffset`, items (and clips) are translated by
    /// `(dx, dy)`: the scroll offset of a scroll container's contents.
    PushOffset {
        /// Horizontal translation.
        dx: f32,
        /// Vertical translation.
        dy: f32,
    },
    /// End of an offset (also ends a `PushSticky`).
    PopOffset,
    /// Like `PushOffset`, with the offset of a viewport-relative
    /// `position: sticky` box computed when the list is drawn, from the
    /// scroll position (ended by `PopOffset`).
    PushSticky(StickyConstraint),
    /// Until the matching `PopOpacity`, items draw into a transparent layer
    /// that is then composited with this opacity (CSS Color 4 `opacity`).
    PushOpacity(f32),
    /// Composite the current opacity layer.
    PopOpacity,
    /// Fill a rectangle with elliptical corners.
    FillRRect {
        /// The shape.
        rrect: RRect,
        /// Colour.
        color: Color,
    },
    /// Fill a rounded rectangle with a gradient (CSS Images 3 §3).
    FillGradient {
        /// The shape.
        rrect: RRect,
        /// The gradient, in document coordinates.
        gradient: Gradient,
    },
    /// Fill the ring between two rounded rectangles (a rounded border),
    /// optionally limited to a quadrilateral (one side's share of the
    /// border, for sides of different colours).
    FillRing {
        /// Outer edge (border box).
        outer: RRect,
        /// Inner edge (padding box).
        inner: RRect,
        /// Colour.
        color: Color,
        /// The side's trapezoid, if only part of the ring is filled.
        wedge: Option<[(f32, f32); 4]>,
    },
    /// Intersect the clip with a rounded rectangle (ended by `PopClip`).
    PushClipRRect(RRect),
    /// A box shadow (CSS Backgrounds 3 §6.1): `shape` blurred by a Gaussian
    /// of standard deviation `sigma`, in `color`. An outer shadow is not
    /// drawn inside `bound` (the border box); an inner one (`inset`) is
    /// what lies outside `shape`, blurred, drawn inside `bound` (the
    /// padding box).
    BoxShadow {
        /// The shadow's shape before the blur.
        shape: RRect,
        /// The blur's standard deviation (half the blur radius).
        sigma: f32,
        /// Colour.
        color: Color,
        /// Whether it is an inner shadow.
        inset: bool,
        /// Where an outer shadow is not drawn, and an inner one is.
        bound: RRect,
    },
    /// Until the matching `PopTransform`, items draw into a layer that is
    /// then composited through this affine matrix `[a, b, c, d, e, f]`
    /// (`x' = a·x + c·y + e`, `y' = b·x + d·y + f`, document coordinates).
    PushTransform([f32; 6]),
    /// Composite the current transform layer.
    PopTransform,
}

/// A rectangle with elliptical corners (CSS Backgrounds 3 §5): radii
/// `(horizontal, vertical)` for top-left, top-right, bottom-right,
/// bottom-left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RRect {
    /// Bounds.
    pub rect: RectF,
    /// Corner radii.
    pub radii: [(f32, f32); 4],
}

/// A colour gradient for [`DisplayItem::FillGradient`].
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    /// Its geometry.
    pub shape: GradientShape,
    /// Colour stops: offset along the gradient (0–1, ascending; may lie
    /// outside 0–1 for repeating gradients) and colour.
    pub stops: Vec<(f32, Color)>,
    /// Whether the stops repeat beyond the gradient's ends.
    pub repeat: bool,
}

/// The geometry of a [`Gradient`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientShape {
    /// Along the line from `start` (offset 0) to `end` (offset 1).
    Linear {
        /// Start point.
        start: (f32, f32),
        /// End point.
        end: (f32, f32),
    },
    /// An ellipse at `center` with radii `rx`, `ry` (offset 1).
    Radial {
        /// Centre.
        center: (f32, f32),
        /// Horizontal radius.
        rx: f32,
        /// Vertical radius.
        ry: f32,
    },
}

impl RRect {
    /// Creates a rounded rectangle, scaling all radii down uniformly if
    /// adjacent ones would overlap (CSS Backgrounds 3 §5.5).
    #[must_use]
    pub fn new(rect: RectF, radii: [(f32, f32); 4]) -> Self {
        let [tl, tr, br, bl] = radii;
        let f = [(rect.w, tl.0 + tr.0), (rect.w, bl.0 + br.0), (rect.h, tl.1 + bl.1), (rect.h, tr.1 + br.1)]
            .iter()
            .filter(|(_, sum)| *sum > 0.0)
            .map(|(len, sum)| len / sum)
            .fold(1.0f32, f32::min);
        let radii = radii.map(|(h, v)| if h <= 0.0 || v <= 0.0 { (0.0, 0.0) } else { (h * f, v * f) });
        Self { rect, radii }
    }

    /// Whether every corner is square.
    #[must_use]
    pub fn is_rect(&self) -> bool {
        self.radii.iter().all(|&(h, v)| h <= 0.0 || v <= 0.0)
    }

    /// The rounded rectangle inset by `[top, right, bottom, left]` (the
    /// inner border edge): radii shrink by the adjacent widths.
    #[must_use]
    pub fn inset(&self, [t, r, b, l]: [f32; 4]) -> Self {
        let rect = RectF::new(self.rect.x + l, self.rect.y + t, (self.rect.w - l - r).max(0.0), (self.rect.h - t - b).max(0.0));
        let [tl, tr, br, bl] = self.radii;
        let shrink = |(h, v): (f32, f32), dh: f32, dv: f32| ((h - dh).max(0.0), (v - dv).max(0.0));
        Self { rect, radii: [shrink(tl, l, t), shrink(tr, r, t), shrink(br, r, b), shrink(bl, l, b)] }
    }

    /// Maps the shape into device space (`(x + dx) · k`).
    /// In device px: offset by `(dx, dy)` CSS px, then scaled by `k`.
    #[must_use]
    pub fn to_device(self, dx: f32, dy: f32, k: f32) -> Self {
        let r = self.rect;
        Self { rect: RectF::new((r.x + dx) * k, (r.y + dy) * k, r.w * k, r.h * k), radii: self.radii.map(|(h, v)| (h * k, v * k)) }
    }

    /// The outline as a path (cubic Bézier quarter ellipses).
    fn path(&self) -> Option<tiny_skia::Path> {
        const K: f32 = 0.552_284_8;
        let r = self.rect;
        let (x0, y0, x1, y1) = (r.x, r.y, r.x + r.w, r.y + r.h);
        let [tl, tr, br, bl] = self.radii;
        let mut pb = tiny_skia::PathBuilder::new();
        pb.move_to(x0 + tl.0, y0);
        pb.line_to(x1 - tr.0, y0);
        if tr.0 > 0.0 {
            pb.cubic_to(x1 - tr.0 + tr.0 * K, y0, x1, y0 + tr.1 - tr.1 * K, x1, y0 + tr.1);
        }
        pb.line_to(x1, y1 - br.1);
        if br.0 > 0.0 {
            pb.cubic_to(x1, y1 - br.1 + br.1 * K, x1 - br.0 + br.0 * K, y1, x1 - br.0, y1);
        }
        pb.line_to(x0 + bl.0, y1);
        if bl.0 > 0.0 {
            pb.cubic_to(x0 + bl.0 - bl.0 * K, y1, x0, y1 - bl.1 + bl.1 * K, x0, y1 - bl.1);
        }
        pb.line_to(x0, y0 + tl.1);
        if tl.0 > 0.0 {
            pb.cubic_to(x0, y0 + tl.1 - tl.1 * K, x0 + tl.0 - tl.0 * K, y0, x0 + tl.0, y0);
        }
        pb.close();
        pb.finish()
    }
}

/// One clip in the stack: the running bounding rectangle (device px), plus
/// a rounded shape when this entry is one.
#[derive(Clone)]
struct ClipEntry {
    /// Unique per push: the stack is last-in first-out, so the top
    /// entry's id names the whole stack (for the cached mask).
    id: u64,
    rect: RectF,
    /// The rounded rectangle `shape` outlines (device px), when it is one.
    round: Option<RRect>,
    shape: Option<tiny_skia::Path>,
}

/// What a pushed offscreen layer is composited with.
/// The cached clip mask, when [`Canvas::prepare_mask`] said one is needed.
/// Fills the whole-pixel rectangle `r` with `color` over what is there,
/// through the coverage `mask`.
fn fill_covered(out: &mut tiny_skia::Pixmap, r: RectF, color: Color, mask: Option<&tiny_skia::Mask>) {
    fn div255(x: u32) -> u32 {
        let x = x + 128;
        (x + (x >> 8)) >> 8
    }
    let (w, h) = (out.width() as usize, out.height() as usize);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (x0, y0, x1, y1) = (
        (r.x.max(0.0) as usize).min(w),
        (r.y.max(0.0) as usize).min(h),
        ((r.x + r.w).max(0.0) as usize).min(w),
        ((r.y + r.h).max(0.0) as usize).min(h),
    );
    let a = u32::from(color.a);
    #[allow(clippy::cast_possible_truncation)]
    let src = [div255(u32::from(color.r) * a) as u8, div255(u32::from(color.g) * a) as u8, div255(u32::from(color.b) * a) as u8, color.a];
    let mask = mask.map(tiny_skia::Mask::data);
    let data = out.data_mut();
    for y in y0..y1 {
        let line = &mut data[(y * w + x0) * 4..(y * w + x1) * 4];
        let cover = mask.map(|m| &m[y * w + x0..y * w + x1]);
        for (i, px) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let c = cover.map_or(255, |m| u32::from(m[i]));
            if c == 0 {
                continue;
            }
            if c == 255 && a == 255 {
                *px = src;
                continue;
            }
            let keep = 255 - div255(a * c);
            for k in 0..4 {
                #[allow(clippy::cast_possible_truncation)]
                let v = (div255(u32::from(src[k]) * c) + div255(u32::from(px[k]) * keep)).min(255) as u8;
                px[k] = v;
            }
        }
    }
}

/// Scaled images covering at least this many device pixels (a video in
/// a large window) are drawn by [`scale_into`].
const FAST_SCALE_AREA: f32 = 400_000.0;

/// Draws `src` scaled into `dst` (device px) with bilinear sampling at
/// pixel centres and edge clamping, source-over, within `clip` and the
/// coverage `mask`: what the pattern fill does, on every core and in
/// fixed point. A full-screen video frame is millions of pixels, thirty
/// times a second (NFR-PERF-20).
/// Draws `src` over `out` with its top left at `(x, y)`, within `clip`
/// (pixels whose centres it holds) and through `mask` (premultiplied
/// source-over).
fn blit_over(out: &mut tiny_skia::Pixmap, x: i32, y: i32, src: &tiny_skia::Pixmap, clip: RectF, mask: Option<&tiny_skia::Mask>) {
    let (ow, oh) = (i64::from(out.width()), i64::from(out.height()));
    #[allow(clippy::cast_possible_truncation)]
    let (cx0, cy0, cx1, cy1) =
        (clip.x.round() as i64, clip.y.round() as i64, (clip.x + clip.w).round() as i64, (clip.y + clip.h).round() as i64);
    let (x, y) = (i64::from(x), i64::from(y));
    let (x0, y0) = (x.max(cx0).max(0), y.max(cy0).max(0));
    let (x1, y1) = ((x + i64::from(src.width())).min(cx1).min(ow), (y + i64::from(src.height())).min(cy1).min(oh));
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
    let (ow, sw) = (ow as usize, src.width() as usize);
    let sdata = src.data();
    let mdata = mask.map(tiny_skia::Mask::data);
    let odata = out.data_mut();
    #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
    for oy in y0 as usize..y1 as usize {
        // `y` and `x` may be negative (the source starts above or left of
        // the output): subtract in i64.
        let sy = (oy as i64 - y) as usize;
        for ox in x0 as usize..x1 as usize {
            let sx = (ox as i64 - x) as usize;
            let s = &sdata[(sy * sw + sx) * 4..(sy * sw + sx) * 4 + 4];
            let cov = mdata.map_or(255u32, |m| u32::from(m[oy * ow + ox]));
            if s[3] == 0 || cov == 0 {
                continue;
            }
            let o = &mut odata[(oy * ow + ox) * 4..(oy * ow + ox) * 4 + 4];
            if s[3] == 255 && cov == 255 {
                o.copy_from_slice(s);
                continue;
            }
            // c = s·cov + o·(1 − sa·cov), in 1/255.
            let sa = (u32::from(s[3]) * cov + 127) / 255;
            for i in 0..4 {
                let sc = (u32::from(s[i]) * cov + 127) / 255;
                o[i] = (sc + (u32::from(o[i]) * (255 - sa) + 127) / 255).min(255) as u8;
            }
        }
    }
}

fn scale_into(out: &mut tiny_skia::Pixmap, clip: RectF, dst: RectF, src: tiny_skia::PixmapRef<'_>, mask: Option<&tiny_skia::Mask>) {
    let (ow, oh) = (out.width() as usize, out.height() as usize);
    #[allow(clippy::cast_precision_loss)]
    let area = dst.intersect(&clip).intersect(&RectF::new(0.0, 0.0, ow as f32, oh as f32));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (x0, y0, x1, y1) = (
        area.x.round() as usize,
        area.y.round() as usize,
        ((area.x + area.w).round() as usize).min(ow),
        ((area.y + area.h).round() as usize).min(oh),
    );
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    if x1 <= x0 || y1 <= y0 || sw == 0 || sh == 0 {
        return;
    }
    // For an output coordinate: the two source texels and the weight of
    // the second, in 1/256.
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let taps = |o: usize, origin: f32, size: f32, n: usize| {
        let s = ((o as f32 + 0.5 - origin) * n as f32 / size - 0.5).clamp(0.0, (n - 1) as f32);
        let i = s.floor() as usize;
        (i, (i + 1).min(n - 1), ((s - i as f32) * 256.0) as u32)
    };
    let xs: Vec<(usize, usize, u32)> = (x0..x1).map(|x| taps(x, dst.x, dst.w, sw)).collect();
    let data = src.data();
    let mask = mask.map(tiny_skia::Mask::data);
    let rows = y1 - y0;
    let threads = std::thread::available_parallelism().map_or(1, std::num::NonZero::get).min(8).min(rows.div_ceil(64));
    let per = rows.div_ceil(threads.max(1));
    let body = &mut out.data_mut()[y0 * ow * 4..y1 * ow * 4];
    std::thread::scope(|scope| {
        for (chunk, part) in body.chunks_mut(per * ow * 4).enumerate() {
            let xs = &xs;
            let mut work = move || {
                for (row, line) in part.chunks_mut(ow * 4).enumerate() {
                    let y = y0 + chunk * per + row;
                    let (ya, yb, fy) = taps(y, dst.y, dst.h, sh);
                    let (top, bot) = (&data[ya * sw * 4..(ya + 1) * sw * 4], &data[yb * sw * 4..(yb + 1) * sw * 4]);
                    for (i, &(xa, xb, fx)) in xs.iter().enumerate() {
                        let x = x0 + i;
                        let cover = mask.map_or(255, |m| u32::from(m[y * ow + x]));
                        if cover == 0 {
                            continue;
                        }
                        let px = &mut line[x * 4..x * 4 + 4];
                        let mut s = [0u32; 4];
                        for c in 0..4 {
                            let t = u32::from(top[xa * 4 + c]) * (256 - fx) + u32::from(top[xb * 4 + c]) * fx;
                            let b = u32::from(bot[xa * 4 + c]) * (256 - fx) + u32::from(bot[xb * 4 + c]) * fx;
                            s[c] = (t * (256 - fy) + b * fy + 0x8000) >> 16;
                        }
                        if cover < 255 {
                            for v in &mut s {
                                *v = (*v * cover + 127) / 255;
                            }
                        }
                        let keep = 255 - s[3];
                        for c in 0..4 {
                            #[allow(clippy::cast_possible_truncation)]
                            let v = (s[c] + (u32::from(px[c]) * keep + 127) / 255).min(255) as u8;
                            px[c] = v;
                        }
                    }
                }
            };
            if threads <= 1 {
                work();
            } else {
                scope.spawn(work);
            }
        }
    });
}

fn cached_mask(cache: &Option<(u64, tiny_skia::Mask)>, needed: bool) -> Option<&tiny_skia::Mask> {
    cache.as_ref().filter(|_| needed).map(|(_, m)| m)
}

fn path_bounds(p: &tiny_skia::Path) -> RectF {
    let b = p.bounds();
    RectF::new(b.x(), b.y(), b.width(), b.height())
}

/// `r` rounded out to whole pixels and clamped to a `w`×`h` pixmap.
fn pixel_bounds(r: RectF, w: f32, h: f32) -> RectF {
    let (x0, y0) = (r.x.floor().max(0.0), r.y.floor().max(0.0));
    let (x1, y1) = ((r.x + r.w).ceil().min(w), (r.y + r.h).ceil().min(h));
    RectF::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

/// The paint `draw_pixmap` composites a layer with.
fn layer_paint(layer: &tiny_skia::Pixmap, opacity: f32, quality: tiny_skia::FilterQuality) -> tiny_skia::Paint<'_> {
    tiny_skia::Paint {
        shader: tiny_skia::Pattern::new(layer.as_ref(), tiny_skia::SpreadMode::Pad, quality, opacity, tiny_skia::Transform::identity()),
        anti_alias: false,
        ..tiny_skia::Paint::default()
    }
}

/// Draws the pixels of `layer` in device rectangle `r` (whole pixels)
/// over the same pixels of `below`, at `opacity`: source-over on
/// premultiplied pixels, `below = layer + below × (1 − layer alpha)`. Both
/// are the same size. Done by hand: a pattern fill of the layer goes
/// through tiny-skia's float pipeline, several times slower, for the same
/// pixels (NFR-PERF-12).
fn composite_over(below: &mut tiny_skia::Pixmap, layer: &tiny_skia::Pixmap, r: RectF, opacity: f32) {
    // x / 255, rounded, for x up to 255 × 255.
    fn div255(x: u32) -> u32 {
        let x = x + 128;
        (x + (x >> 8)) >> 8
    }
    let (w, h) = (below.width() as usize, below.height() as usize);
    if layer.width() as usize != w || layer.height() as usize != h {
        return;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (x0, y0, x1, y1) = (
        (r.x.max(0.0) as usize).min(w),
        (r.y.max(0.0) as usize).min(h),
        ((r.x + r.w).max(0.0) as usize).min(w),
        ((r.y + r.h).max(0.0) as usize).min(h),
    );
    let opacity = opacity.clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return;
    }
    let src = layer.data();
    let dst = below.data_mut();
    for y in y0..y1 {
        let row = y * w * 4;
        let (s, d) = (&src[row + x0 * 4..row + x1 * 4], &mut dst[row + x0 * 4..row + x1 * 4]);
        for (s, d) in s.as_chunks::<4>().0.iter().zip(d.as_chunks_mut::<4>().0) {
            if s[3] == 0 {
                continue;
            }
            if opacity >= 1.0 {
                if s[3] == 255 {
                    *d = *s;
                    continue;
                }
                let keep = 255 - u32::from(s[3]);
                for i in 0..4 {
                    #[allow(clippy::cast_possible_truncation)]
                    {
                        d[i] = (u32::from(s[i]) + div255(u32::from(d[i]) * keep)).min(255) as u8;
                    }
                }
            } else {
                // Unrounded opacity, as the pattern fill had it.
                let keep = 1.0 - f32::from(s[3]) / 255.0 * opacity;
                for i in 0..4 {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    {
                        d[i] = (f32::from(s[i]) * opacity + f32::from(d[i]) * keep).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
}

/// One layer of a [`DisplayItem::PushMask`].
#[derive(Clone, Debug, PartialEq)]
pub struct MaskLayer {
    /// The mask painting area.
    pub area: RectF,
    /// The image.
    pub source: MaskSource,
}

/// What a [`MaskLayer`] draws.
#[derive(Clone, Debug, PartialEq)]
pub enum MaskSource {
    /// A bitmap tiled like [`DisplayItem::ImageTiles`].
    Image {
        /// One tile's position and size.
        tile: RectF,
        /// Whether it repeats horizontally and vertically.
        repeat: (bool, bool),
        /// The decoded image.
        bitmap: std::sync::Arc<Bitmap>,
    },
    /// A gradient filling the area.
    Gradient(Gradient),
    /// The coverage of text: the items (text runs, opaque) drawn in place;
    /// `background-clip: text` (CSS Backgrounds 4 §2.4).
    Text(std::sync::Arc<[DisplayItem]>),
}

/// Fills `area` of `target` (device px) with `bitmap` tiled from `tile`;
/// a non-repeating axis covers only the tile's extent.
fn fill_tiles(
    target: &mut tiny_skia::PixmapMut<'_>,
    area: RectF,
    tile: RectF,
    repeat: (bool, bool),
    bitmap: &Bitmap,
    mask: Option<&tiny_skia::Mask>,
) {
    #[allow(clippy::cast_precision_loss)]
    let (bw, bh) = (bitmap.width() as f32, bitmap.height() as f32);
    if tile.w <= 0.0 || tile.h <= 0.0 || bw == 0.0 || bh == 0.0 {
        return;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (area.x, area.y, area.x + area.w, area.y + area.h);
    if !repeat.0 {
        (x0, x1) = (x0.max(tile.x), x1.min(tile.x + tile.w));
    }
    if !repeat.1 {
        (y0, y1) = (y0.max(tile.y), y1.min(tile.y + tile.h));
    }
    let Some(r) = tiny_skia::Rect::from_ltrb(x0, y0, x1, y1) else { return };
    let (sx, sy) = (tile.w / bw, tile.h / bh);
    let unscaled = (sx - 1.0).abs() < 1e-4 && (sy - 1.0).abs() < 1e-4;
    let quality = if unscaled { tiny_skia::FilterQuality::Nearest } else { tiny_skia::FilterQuality::Bilinear };
    let spread = if repeat.0 || repeat.1 { tiny_skia::SpreadMode::Repeat } else { tiny_skia::SpreadMode::Pad };
    let pattern = tiny_skia::Pattern::new(
        bitmap.pixmap.as_ref(),
        spread,
        quality,
        1.0,
        tiny_skia::Transform::from_row(sx, 0.0, 0.0, sy, tile.x, tile.y),
    );
    let paint = tiny_skia::Paint { shader: pattern, anti_alias: false, ..tiny_skia::Paint::default() };
    target.fill_rect(r, &paint, tiny_skia::Transform::identity(), mask);
}

enum LayerKind {
    Opacity(f32),
    /// The mask's alpha over a device rectangle at `(x, y)`; `None` when
    /// it covers nothing.
    Mask(Option<(tiny_skia::Pixmap, usize, usize)>),
    /// Device-space matrix, and the clip stack outside the layer.
    Transform(tiny_skia::Transform, Vec<ClipEntry>),
}

/// Where a transformed group's layer lies. The group is drawn
/// untransformed into a layer the size of the canvas and composited
/// through `t`; what `t` brings onto the canvas is drawn where `t` takes
/// it from, which need not be on the canvas at all: a box moved in from
/// outside the view, a box flipped within a frame's band (a heading
/// flipped inside a flipped row was cut where the bands met). When that
/// place is no larger than the canvas (a translation, a flip), the layer
/// is moved there: the device pixels to subtract from what is drawn.
/// Otherwise the layer stays over the canvas.
fn layer_shift(t: tiny_skia::Transform, w: f32, h: f32) -> (f32, f32) {
    let Some(inverse) = t.invert() else { return (0.0, 0.0) };
    let mut corners = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)].map(|(x, y)| tiny_skia::Point::from_xy(x, y));
    inverse.map_points(&mut corners);
    let (x0, x1) = corners.iter().fold((f32::MAX, f32::MIN), |(a, b), c| (a.min(c.x), b.max(c.x)));
    let (y0, y1) = corners.iter().fold((f32::MAX, f32::MIN), |(a, b), c| (a.min(c.y), b.max(c.y)));
    if !(x0.is_finite() && y0.is_finite()) || x1 - x0 > w + 1.0 || y1 - y0 > h + 1.0 {
        return (0.0, 0.0);
    }
    // Whole pixels: a group moved by whole pixels is not resampled.
    (x0.round(), y0.round())
}

/// The error function (Abramowitz and Stegun 7.1.26; within 1.5e-7).
fn erf(x: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.327_591_1 * x.abs());
    let y = 1.0 - (((((1.061_405_4 * t - 1.453_152) * t) + 1.421_413_7) * t - 0.284_496_74) * t + 0.254_829_6) * t * (-x * x).exp();
    y.copysign(x)
}

/// The error function, cheaper (Abramowitz and Stegun 7.1.27; within
/// 5e-4, a tenth of a step of an 8-bit alpha).
fn erf_fast(x: f32) -> f32 {
    let a = x.abs();
    let d = 1.0 + a * (0.278_393 + a * (0.230_389 + a * (0.000_972 + a * 0.078_108)));
    let d = d * d;
    (1.0 - 1.0 / (d * d)).copysign(x)
}

/// A rounded rectangle blurred by a Gaussian, sampled at the centres of
/// the pixels of an area. Away from the corners the blur separates into a
/// product of two one-dimensional ones, tabulated by column and by row;
/// near a corner the rows the blur reaches are summed, each with the
/// shape's extent on that row.
struct BlurredRRect {
    shape: RRect,
    sigma: f32,
    origin: (f32, f32),
    /// The blur of the shape's horizontal extent, by column, and of its
    /// vertical extent, by row.
    by_col: Vec<f32>,
    by_row: Vec<f32>,
    /// Where the corners are: columns and rows within reach of them.
    corner_x: (f32, f32),
    corner_y: (f32, f32),
}

impl BlurredRRect {
    #[allow(clippy::cast_precision_loss)]
    fn new(shape: RRect, sigma: f32, x0: u32, y0: u32, w: u32, h: u32) -> Self {
        let r = shape.rect;
        let span = |lo: f32, hi: f32, p: f32| 0.5 * (erf((hi - p) / (sigma * std::f32::consts::SQRT_2)) - erf((lo - p) / (sigma * std::f32::consts::SQRT_2)));
        let by_col = (0..w).map(|c| span(r.x, r.x + r.w, (x0 + c) as f32 + 0.5)).collect();
        let by_row = (0..h).map(|c| span(r.y, r.y + r.h, (y0 + c) as f32 + 0.5)).collect();
        let [tl, tr, br, bl] = shape.radii;
        let reach = 3.0 * sigma;
        Self {
            shape,
            sigma,
            origin: (x0 as f32 + 0.5, y0 as f32 + 0.5),
            by_col,
            by_row,
            // Between these the shape's rows all span its full width, and
            // its columns its full height.
            corner_x: (r.x + tl.0.max(bl.0) + reach, r.x + r.w - tr.0.max(br.0) - reach),
            corner_y: (r.y + tl.1.max(tr.1) + reach, r.y + r.h - bl.1.max(br.1) - reach),
        }
    }

    /// The shape's horizontal extent on the row at `y`.
    fn extent(&self, y: f32) -> (f32, f32) {
        let r = self.shape.rect;
        let [tl, tr, br, bl] = self.shape.radii;
        let cut = |(rx, ry): (f32, f32), d: f32| if ry > 0.0 && d > 0.0 { rx * (1.0 - (1.0 - (d / ry).min(1.0).powi(2)).sqrt()) } else { 0.0 };
        let (top, bottom) = (y - r.y, r.y + r.h - y);
        let left = cut(tl, tl.1 - top).max(cut(bl, bl.1 - bottom));
        let right = cut(tr, tr.1 - top).max(cut(br, br.1 - bottom));
        (r.x + left, r.x + r.w - right)
    }

    #[allow(clippy::cast_precision_loss)]
    fn at(&self, col: usize, row: usize) -> f32 {
        let (x, y) = (self.origin.0 + col as f32, self.origin.1 + row as f32);
        let inside = |v: f32, (lo, hi): (f32, f32)| v >= lo && v <= hi;
        if self.shape.is_rect() || inside(x, self.corner_x) || inside(y, self.corner_y) {
            return self.by_col[col] * self.by_row[row];
        }
        let (r, s) = (self.shape.rect, self.sigma);
        let (lo, hi) = ((y - 3.0 * s).max(r.y), (y + 3.0 * s).min(r.y + r.h));
        if hi <= lo {
            return 0.0;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let n = (((hi - lo) / (s * 0.5).max(0.5)).ceil() as usize).clamp(4, 24);
        let step = (hi - lo) / n as f32;
        let k = 1.0 / (s * std::f32::consts::SQRT_2);
        let mut sum = 0.0;
        for i in 0..n {
            let (a, b) = (lo + step * i as f32, lo + step * (i + 1) as f32);
            // The row's weight is exact; its extent is taken at its middle.
            let weight = 0.5 * (erf_fast((b - y) * k) - erf_fast((a - y) * k));
            let (xl, xr) = self.extent((a + b) / 2.0);
            if xr > xl {
                sum += weight * 0.5 * (erf_fast((xr - x) * k) - erf_fast((xl - x) * k));
            }
        }
        sum
    }
}

/// The geometry a `position: sticky` box needs to find its offset for a
/// given scrollport (CSS Position 3 §3.4, Blink's
/// `StickyPositionScrollingConstraints`). All rectangles are in the
/// scrolled content's coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StickyConstraint {
    /// The box's border box at its in-flow position.
    pub rect: RectF,
    /// Its containing block's content box, which its margin box never
    /// leaves.
    pub limit: RectF,
    /// `top`, `right`, `bottom`, `left` in px (`None` = `auto`).
    pub inset: [Option<f32>; 4],
    /// Its margins `[top, right, bottom, left]`.
    pub margin: [f32; 4],
}

impl StickyConstraint {
    /// The offset that keeps the box within `inset` of the scrollport
    /// `view` (the sticky view rectangle), without its margin box leaving
    /// the containing block. `top` wins over `bottom`, and `left` over
    /// `right`.
    #[must_use]
    pub fn offset(&self, view: RectF) -> (f32, f32) {
        let (r, l, m) = (self.rect, self.limit, self.margin);
        let [top, right, bottom, left] = self.inset;
        let x = Self::axis([left, right], [r.x, r.w], [view.x, view.w], [l.x, l.w], [m[3], m[1]]);
        let y = Self::axis([top, bottom], [r.y, r.h], [view.y, view.h], [l.y, l.h], [m[0], m[2]]);
        (x, y)
    }

    /// One axis: `[start, end]` insets, `[pos, size]` of the box, the view
    /// and limit as `[start, size]`, and `[start, end]` margins.
    fn axis(inset: [Option<f32>; 2], rect: [f32; 2], view: [f32; 2], limit: [f32; 2], margin: [f32; 2]) -> f32 {
        let [pos, size] = rect;
        let mut d = 0.0f32;
        if let Some(e) = inset[1] {
            d = d.min(view[0] + view[1] - e - (pos + size));
        }
        if let Some(s) = inset[0] {
            d = d.max(view[0] + s - pos);
        }
        if d > 0.0 {
            d.min((limit[0] + limit[1] - (pos + size + margin[1])).max(0.0))
        } else {
            d.max((limit[0] - (pos - margin[0])).min(0.0))
        }
    }
}

/// An ordered list of drawing commands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DisplayList {
    /// Items in painting order (back to front).
    pub items: Vec<DisplayItem>,
}

/// Where drawing `new` differs from drawing `old`, both with
/// [`Canvas::draw_scrolled_with`] at `(dx, dy)` and `scroll_y` into a
/// view of `view` CSS px: rectangles in CSS px on the canvas, enough to
/// repaint (NFR-PERF-20). Embedded content (video frames, frames) is
/// taken to have changed. `None` when the lists differ in more than what
/// their drawing items draw (structure, clips, offsets, layers), or inside
/// a transform: repaint everything.
#[must_use]
pub fn damage(old: &DisplayList, new: &DisplayList, dx: f32, dy: f32, scroll_y: f32, view: (f32, f32)) -> Option<Vec<RectF>> {
    damage_scrolled(old, new, dx, dy, scroll_y, scroll_y, view, &[])
}

/// Where two rectangles that share three edges differ: the strip between
/// their fourth edges.
fn edge_change(a: RectF, b: RectF) -> Option<RectF> {
    let (ar, ab, br, bb) = (a.x + a.w, a.y + a.h, b.x + b.w, b.y + b.h);
    if a.x == b.x && a.w == b.w {
        if a.y == b.y {
            return Some(RectF::new(a.x, ab.min(bb), a.w, (ab - bb).abs()));
        }
        if ab == bb {
            return Some(RectF::new(a.x, a.y.min(b.y), a.w, (a.y - b.y).abs()));
        }
    }
    if a.y == b.y && a.h == b.h {
        if a.x == b.x {
            return Some(RectF::new(ar.min(br), a.y, (ar - br).abs(), a.h));
        }
        if ar == br {
            return Some(RectF::new(a.x.min(b.x), a.y, (a.x - b.x).abs(), a.h));
        }
    }
    None
}

/// How items are placed at one point of a display list: the offsets in
/// effect and whether they are fixed or transformed.
#[derive(Clone, Default, PartialEq)]
struct Placement {
    fixed: u32,
    transforms: u32,
    offsets: Vec<(f32, f32)>,
    x: f32,
    y: f32,
    /// The transforms in effect, outermost first, each with the origin
    /// its layer was drawn at ([`Canvas::draw_scrolled_with`]).
    matrices: Vec<([f32; 6], (f32, f32))>,
    /// Groups open (pushes not yet popped).
    open: u32,
    /// Inside a transform or opacity group that changed (an animation):
    /// how many groups were open outside it. All it draws is repainted.
    changed: Option<u32>,
}

impl Placement {
    /// Where content drawn at `r` ends up through the transforms.
    fn map(&self, r: RectF) -> RectF {
        let mut r = r;
        for ([a, b, c, d, e, f], (ox, oy)) in self.matrices.iter().rev() {
            let pt = |x: f32, y: f32| (a * (x - ox) + c * (y - oy) + ox + e, b * (x - ox) + d * (y - oy) + oy + f);
            let ps = [pt(r.x, r.y), pt(r.x + r.w, r.y), pt(r.x, r.y + r.h), pt(r.x + r.w, r.y + r.h)];
            let (x0, y0) = ps.iter().fold((f32::MAX, f32::MAX), |(x, y), p| (x.min(p.0), y.min(p.1)));
            let (x1, y1) = ps.iter().fold((f32::MIN, f32::MIN), |(x, y), p| (x.max(p.0), y.max(p.1)));
            // A pixel more for anti-aliasing at the transformed edges.
            r = RectF::new(x0 - 1.0, y0 - 1.0, x1 - x0 + 2.0, y1 - y0 + 2.0);
        }
        r
    }

    /// Follows a structural item at `origin` (where it is placed);
    /// `scroll` places sticky content.
    fn follow(&mut self, item: &DisplayItem, scroll: f32, view: RectF, origin: (f32, f32)) {
        match item {
            DisplayItem::PushClip(_)
            | DisplayItem::PushClipRRect(_)
            | DisplayItem::PushFixed
            | DisplayItem::PushMask(_)
            | DisplayItem::PushOffset { .. }
            | DisplayItem::PushOpacity(_)
            | DisplayItem::PushSticky(_)
            | DisplayItem::PushTransform(_) => self.open += 1,
            DisplayItem::PopClip
            | DisplayItem::PopFixed
            | DisplayItem::PopMask
            | DisplayItem::PopOffset
            | DisplayItem::PopOpacity
            | DisplayItem::PopTransform => {
                self.open = self.open.saturating_sub(1);
                if self.changed == Some(self.open) {
                    self.changed = None;
                }
            }
            _ => {}
        }
        if let DisplayItem::PushTransform(m) = item {
            self.matrices.push((*m, origin));
        } else if let DisplayItem::PopTransform = item {
            self.matrices.pop();
        }
        match item {
            DisplayItem::PushFixed => self.fixed += 1,
            DisplayItem::PopFixed => self.fixed = self.fixed.saturating_sub(1),
            DisplayItem::PushOffset { dx, dy } => self.push((*dx, *dy)),
            DisplayItem::PushSticky(c) => self.push(c.offset(RectF::new(view.x, scroll, view.w, view.h))),
            DisplayItem::PopOffset => {
                if let Some((x, y)) = self.offsets.pop() {
                    self.x -= x;
                    self.y -= y;
                }
            }
            DisplayItem::PushTransform(_) => self.transforms += 1,
            DisplayItem::PopTransform => self.transforms = self.transforms.saturating_sub(1),
            _ => {}
        }
    }

    fn push(&mut self, (x, y): (f32, f32)) {
        self.offsets.push((x, y));
        self.x += x;
        self.y += y;
    }
}

/// [`damage`] when `old` was drawn at `old_scroll` and its pixels were then
/// moved by the scroll (`old_scroll - scroll_y`, [`Canvas::shift_rows`]),
/// as a compositor scrolls: what scrolls with the page is already in
/// place, so only what changed, what does not scroll (fixed and sticky
/// content, at both places) and embedded content are repainted. The
/// newly exposed band is the caller's. Items inserted or removed between
/// an unchanged start and end of the list (content a page adds as it is
/// scrolled) are repainted where they draw, usually outside the view.
/// Embedded content in `still` (videos the window shows through layers)
/// is repainted only when it moves.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn damage_scrolled(
    old: &DisplayList,
    new: &DisplayList,
    dx: f32,
    dy: f32,
    old_scroll: f32,
    scroll_y: f32,
    view: (f32, f32),
    still: &[usize],
) -> Option<Vec<RectF>> {
    let mut out: Vec<RectF> = Vec::new();
    let mut add = |r: RectF| {
        let r = r.intersect(&RectF::new(0.0, 0.0, view.0, view.1));
        if r.is_empty() {
            return;
        }
        // Rectangles that touch are repainted as one.
        let mut r = r;
        while let Some(i) = out.iter().position(|o| !o.intersect(&r).is_empty()) {
            let o = out.swap_remove(i);
            let (x0, y0) = (o.x.min(r.x), o.y.min(r.y));
            r = RectF::new(x0, y0, (o.x + o.w).max(r.x + r.w) - x0, (o.y + o.h).max(r.y + r.h) - y0);
        }
        out.push(r);
    };
    let shift = scroll_y - old_scroll;
    let sticky_view = RectF::new(0.0, 0.0, view.0 - dx, view.1 - dy);
    // Where an item's pixels are, for the old list now (moved by the
    // scroll) and for the new one.
    let at_old = |p: &Placement| (dx + p.x, p.y + if p.fixed > 0 { dy - shift } else { dy - scroll_y });
    let at_new = |p: &Placement| (dx + p.x, p.y + if p.fixed > 0 { dy } else { dy - scroll_y });
    // The unchanged start and end, and what lies between.
    let (no, nn) = (old.items.len(), new.items.len());
    // Items correspond when they are equal, or are drawings of one kind
    // (what they draw is then compared as a change).
    let alike = |a: &DisplayItem, b: &DisplayItem| {
        a == b
            || (std::mem::discriminant(a) == std::mem::discriminant(b)
                && Canvas::item_bounds(a, 0.0, 0.0, 1.0).is_some()
                && Canvas::item_bounds(b, 0.0, 0.0, 1.0).is_some())
    };
    let prefix = old.items.iter().zip(&new.items).take_while(|(a, b)| alike(a, b)).count();
    let suffix = if no == nn {
        0
    } else {
        old.items[prefix..].iter().rev().zip(new.items[prefix..].iter().rev()).take_while(|(a, b)| alike(a, b)).count()
    };
    let (old_mid, new_mid) = if no == nn { (no, nn) } else { (no - suffix, nn - suffix) };
    let (mut po, mut pn) = (Placement::default(), Placement::default());
    let pair = |a: &DisplayItem, b: &DisplayItem, po: &mut Placement, pn: &mut Placement, add: &mut dyn FnMut(RectF)| -> Option<()> {
        let ((ax, ay), (bx, by)) = (at_old(po), at_new(pn));
        // Inside a changed group everything counts as moved.
        let moved = (ax, ay) != (bx, by) || po.changed.is_some() || pn.changed.is_some();
        match b {
            DisplayItem::Embed { rect, id } => {
                if a != b || pn.transforms > 0 {
                    return None;
                }
                if moved || !still.contains(id) {
                    add(RectF::new(rect.x + bx, rect.y + by, rect.w, rect.h));
                }
                if moved {
                    add(RectF::new(rect.x + ax, rect.y + ay, rect.w, rect.h));
                }
                return Some(());
            }
            _ if a == b && !moved => {}
            // A filled rectangle that grew or shrank at one edge (a page's
            // background as its content loads): only the strip between.
            DisplayItem::FillRect { rect: r1, color: c1 }
                if !moved && pn.matrices.is_empty() && matches!(a, DisplayItem::FillRect { color: c0, .. } if c0 == c1) =>
            {
                let DisplayItem::FillRect { rect: r0, .. } = a else { return None };
                let (r0, r1) = (RectF::new(r0.x + ax, r0.y + ay, r0.w, r0.h), RectF::new(r1.x + bx, r1.y + by, r1.w, r1.h));
                if let Some(strip) = edge_change(r0, r1) {
                    // Two pixels more for anti-aliasing at fractional edges.
                    add(RectF::new(strip.x - 2.0, strip.y - 2.0, strip.w + 4.0, strip.h + 4.0));
                } else {
                    add(r0);
                    add(r1);
                }
                return Some(());
            }
            _ => {
                if let (Some(ra), Some(rb)) = (Canvas::item_bounds(a, ax, ay, 1.0), Canvas::item_bounds(b, bx, by, 1.0)) {
                    add(po.map(ra));
                    add(pn.map(rb));
                    return Some(());
                }
                if a != b {
                    // A transform or opacity that changed (an animation):
                    // what the group draws is repainted, under the old and
                    // the new one.
                    let animated = matches!(
                        (a, b),
                        (DisplayItem::PushTransform(_), DisplayItem::PushTransform(_))
                            | (DisplayItem::PushOpacity(_), DisplayItem::PushOpacity(_))
                    );
                    if !animated {
                        return None;
                    }
                    po.changed.get_or_insert(po.open);
                    pn.changed.get_or_insert(pn.open);
                }
            }
        }
        po.follow(a, old_scroll, sticky_view, (ax, ay));
        pn.follow(b, scroll_y, sticky_view, (bx, by));
        Some(())
    };
    for (a, b) in old.items[..prefix.min(old_mid).min(new_mid)].iter().zip(&new.items) {
        pair(a, b, &mut po, &mut pn, &mut add)?;
    }
    let start = prefix.min(old_mid).min(new_mid);
    if no == nn {
        for (a, b) in old.items[start..].iter().zip(&new.items[start..]) {
            pair(a, b, &mut po, &mut pn, &mut add)?;
        }
        return Some(out);
    }
    // What was removed and what was inserted, each where it draws. What
    // follows is compared as before, each list placed as its own items
    // say: what the change moved is repainted at both places.
    for (items, p, at, scroll) in [
        (&old.items[start..old_mid], &mut po, &at_old as &dyn Fn(&Placement) -> (f32, f32), old_scroll),
        (&new.items[start..new_mid], &mut pn, &at_new, scroll_y),
    ] {
        for item in items {
            let (x, y) = at(p);
            match item {
                DisplayItem::Embed { rect, .. } => {
                    if p.transforms > 0 {
                        return None;
                    }
                    add(RectF::new(rect.x + x, rect.y + y, rect.w, rect.h));
                }
                _ => {
                    if let Some(r) = Canvas::item_bounds(item, x, y, 1.0) {
                        add(p.map(r));
                    } else {
                        p.follow(item, scroll, sticky_view, (x, y));
                    }
                }
            }
        }
    }
    for (a, b) in old.items[old_mid..].iter().zip(&new.items[new_mid..]) {
        pair(a, b, &mut po, &mut pn, &mut add)?;
    }
    Some(out)
}

impl DisplayList {
    /// Appends an item.
    pub fn push(&mut self, item: DisplayItem) {
        self.items.push(item);
    }

    /// Number of items.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the list is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// A CPU raster surface.
pub struct Canvas {
    pixmap: tiny_skia::Pixmap,
    clip_stack: Vec<ClipEntry>,
    /// Pixmaps under the current offscreen layers, with how each layer is
    /// composited onto them.
    layers: Vec<(tiny_skia::Pixmap, LayerKind, Option<RectF>)>,
    /// What the current layer's drawing may have touched (device px):
    /// only this much of it is composited and cleared.
    dirty: Option<RectF>,
    /// Cleared, canvas-sized pixmaps for reuse as layers.
    pool: Vec<tiny_skia::Pixmap>,
    /// The clip mask for the stack whose top entry has this id.
    mask_cache: Option<(u64, tiny_skia::Mask)>,
    /// The cached mask's non-zero pixel rows and columns, `(x0, y0, x1, y1)`.
    mask_region: (usize, usize, usize, usize),
    next_clip_id: u64,
    /// Device scale factor: CSS px → device px (2.0 on Retina displays).
    scale: f32,
    /// Videos are left as holes for layers of their own
    /// ([`Canvas::punch_video_hole`]).
    video_holes: bool,
    /// The scrollport sticky boxes are placed in, when the canvas is a
    /// part of the frame ([`Canvas::set_scrollport`]).
    scrollport: Option<(f32, f32)>,
    /// The holes left since [`Canvas::take_video_holes`].
    holes: Vec<VideoHole>,
}

/// Where a video was left transparent for the window to show it through a
/// layer of its own, behind the page (ADR-0034). Device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoHole {
    /// The embedder's id for the video (its node index).
    pub id: usize,
    /// The frame's rectangle, in whole pixels.
    pub frame: RectF,
    /// The clip in effect there (its bounds: a rounded clip's corners are
    /// left drawn by the page).
    pub clip: RectF,
}

impl VideoHole {
    /// Joins `other` when it is a part of the same hole, drawn apart; says
    /// whether it was. Parts drawn at other offsets may round an edge of
    /// the frame to the next pixel: taken for two frames, only one part
    /// would show the video.
    pub fn join(&mut self, other: &Self) -> bool {
        let near = |a: f32, b: f32| (a - b).abs() <= 1.01;
        let (a, b) = (self.frame, other.frame);
        let same = self.id == other.id && near(a.x, b.x) && near(a.y, b.y) && near(a.x + a.w, b.x + b.w) && near(a.y + a.h, b.y + b.h);
        if same {
            self.frame = a.union(&b);
            self.clip = self.clip.union(&other.clip);
        }
        same
    }
}

/// A filled path ([`Canvas::item_fill`]): device px.
#[derive(Clone, Debug)]
pub struct PathFill {
    /// The path.
    pub path: tiny_skia::Path,
    /// Even-odd rather than non-zero winding.
    pub even_odd: bool,
    /// Its colour.
    pub color: Color,
    /// A polygon (non-zero) the fill is further limited to: the fill's
    /// coverage times the wedge's.
    pub wedge: Option<tiny_skia::Path>,
}

impl std::fmt::Debug for Canvas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Canvas({}x{})", self.width(), self.height())
    }
}

/// Errors from canvas I/O.
#[derive(Debug)]
pub enum GfxError {
    /// Width or height was zero or too large.
    InvalidSize,
    /// PNG encoding or decoding failed.
    Png(String),
    /// File I/O failed.
    Io(std::io::Error),
}

impl std::fmt::Display for GfxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GfxError::InvalidSize => f.write_str("invalid canvas size"),
            GfxError::Png(e) => write!(f, "PNG error: {e}"),
            GfxError::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for GfxError {}

fn to_sk(c: Color) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a)
}

impl Canvas {
    /// Creates a transparent canvas.
    ///
    /// # Errors
    /// Fails if either dimension is zero.
    pub fn new(width: u32, height: u32) -> Result<Self, GfxError> {
        let pixmap = tiny_skia::Pixmap::new(width, height).ok_or(GfxError::InvalidSize)?;
        Ok(Self {
            pixmap,
            clip_stack: Vec::new(),
            layers: Vec::new(),
            dirty: None,
            pool: Vec::new(),
            mask_cache: None,
            mask_region: (0, 0, 0, 0),
            next_clip_id: 0,
            scale: 1.0,
            video_holes: false,
            scrollport: None,
            holes: Vec::new(),
        })
    }

    /// Sets the device scale factor used by [`Canvas::draw_display_list`].
    /// Display lists stay in CSS px; geometry and glyphs are scaled at
    /// raster time, so text is rasterised crisply at device resolution.
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale.max(0.1);
    }

    /// Width in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.pixmap.width()
    }

    /// Height in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.pixmap.height()
    }

    /// Moves the pixel rows `[y0, y1)` up by `by` rows (down when
    /// negative), as a compositor scrolls content it already drew; the
    /// rows uncovered keep their old pixels for the caller to repaint.
    pub fn shift_rows(&mut self, y0: u32, y1: u32, by: i32) {
        let w = self.pixmap.width() as usize * 4;
        let y1 = y1.min(self.pixmap.height());
        if y0 >= y1 || by == 0 || by.unsigned_abs() >= y1 - y0 {
            return;
        }
        let (start, end) = (y0 as usize * w, y1 as usize * w);
        let n = by.unsigned_abs() as usize * w;
        let data = &mut self.pixmap.data_mut()[start..end];
        if by > 0 {
            data.copy_within(n.., 0);
        } else {
            let len = data.len();
            data.copy_within(..len - n, n);
        }
    }

    /// The size (CSS px, in the list's coordinates) of the scrollport that
    /// `position: sticky` boxes are placed in. Without it the canvas is
    /// the scrollport: right for a whole frame, wrong for a canvas that
    /// holds a band of one, where a box stuck to the bottom would be drawn
    /// at the band's bottom.
    pub fn set_scrollport(&mut self, size: Option<(f32, f32)>) {
        self.scrollport = size;
    }

    /// Whether videos are left as holes for layers (the window on macOS)
    /// rather than drawn into the canvas (screenshots, other windows).
    pub fn set_video_holes(&mut self, on: bool) {
        self.video_holes = on;
    }

    /// Whether playing videos are left as holes ([`Canvas::set_video_holes`]).
    #[must_use]
    pub fn video_holes(&self) -> bool {
        self.video_holes
    }

    /// The video holes left since the last call.
    pub fn take_video_holes(&mut self) -> Vec<VideoHole> {
        std::mem::take(&mut self.holes)
    }

    /// Leaves the video frame `rect` (CSS px on the canvas) transparent,
    /// within the current clip, for a layer behind the page to show the
    /// video through, and records where. What the page draws later still
    /// covers it (a player's controls), and what it drew before is under
    /// the video, as in paint order. Returns `false`, drawing nothing,
    /// when videos are not left as holes here or the video is inside an
    /// offscreen layer (opacity, transform, mask), whose compositing a
    /// hole cannot pass through: the caller draws the frame instead.
    pub fn punch_video_hole(&mut self, id: usize, rect: RectF) -> bool {
        if !self.video_holes || !self.layers.is_empty() {
            return false;
        }
        let k = self.scale;
        // Halves up whatever the sign: a band drawn on a canvas of its own
        // sees the frame shifted by whole pixels, and must round it to the
        // same pixel as the band above (`round` takes -129.5 down and 430.5
        // up), or the two halves of the hole are taken for two frames.
        let snap = |v: f32| (v + 0.5).floor();
        let (x0, y0) = (snap(rect.x * k), snap(rect.y * k));
        let (x1, y1) = (snap((rect.x + rect.w) * k), snap((rect.y + rect.h) * k));
        let frame = RectF::new(x0, y0, x1 - x0, y1 - y0);
        let clip = self.clip();
        let r = frame.intersect(&clip);
        if !r.is_empty()
            && let Some(sk) = tiny_skia::Rect::from_xywh(r.x, r.y, r.w, r.h)
        {
            // Erased through the clip's mask, so a rounded clip's corners
            // keep what the page drew there. (A path, with destination-out:
            // tiny-skia fills a rectangle in Clear mode without its mask.)
            let mut paint = Self::paint(Color::BLACK);
            paint.blend_mode = tiny_skia::BlendMode::DestinationOut;
            paint.anti_alias = false;
            let path = tiny_skia::PathBuilder::from_rect(sk);
            let use_mask = self.has_shaped_clip() && self.prepare_mask(Some(r));
            let mask =
                cached_mask(&self.mask_cache, use_mask).filter(|m| m.width() == self.pixmap.width() && m.height() == self.pixmap.height());
            self.pixmap.fill_path(&path, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), mask);
        }
        // A partial redraw draws the video once per damaged rectangle, each
        // pass clipped to its rectangle: the hole's clip is what they
        // cleared together.
        self.add_video_hole(VideoHole { id, frame, clip });
        true
    }

    /// Fills the whole canvas.
    pub fn clear(&mut self, color: Color) {
        self.pixmap.fill(to_sk(color));
    }

    fn clip(&self) -> RectF {
        #[allow(clippy::cast_precision_loss)]
        let full = RectF::new(0.0, 0.0, self.width() as f32, self.height() as f32);
        self.clip_stack.last().map_or(full, |c| c.rect)
    }

    fn paint(color: Color) -> tiny_skia::Paint<'static> {
        let mut p = tiny_skia::Paint::default();
        p.set_color(to_sk(color));
        p.anti_alias = true;
        p
    }

    /// Whether a rounded clip is in effect (rectangles then need a mask).
    fn has_shaped_clip(&self) -> bool {
        self.clip_stack.iter().any(|c| c.shape.is_some())
    }

    /// Fills a rectangle (clipped).
    pub fn fill_rect(&mut self, rect: RectF, color: Color) {
        if color.a == 0 {
            return;
        }
        if self.has_shaped_clip() {
            // Whole pixels under a rounded clip (a player's background):
            // the clip's coverage is all the anti-aliasing there is.
            let r = rect.intersect(&self.clip());
            let whole = |v: f32| v.fract() == 0.0;
            if whole(r.x) && whole(r.y) && whole(r.w) && whole(r.h) && r.w * r.h >= 4096.0 {
                if !r.is_empty() {
                    let use_mask = self.prepare_mask(Some(r));
                    let mask = cached_mask(&self.mask_cache, use_mask)
                        .filter(|m| m.width() == self.pixmap.width() && m.height() == self.pixmap.height());
                    if mask.is_some() || !use_mask {
                        fill_covered(&mut self.pixmap, r, color, mask);
                        return;
                    }
                } else {
                    return;
                }
            }
            if let Some(sk) = tiny_skia::Rect::from_xywh(rect.x, rect.y, rect.w, rect.h) {
                let p = tiny_skia::PathBuilder::from_rect(sk);
                self.fill_path(&p, color);
            }
            return;
        }
        let r = rect.intersect(&self.clip());
        if r.is_empty() {
            return;
        }
        if let Some(sk) = tiny_skia::Rect::from_xywh(r.x, r.y, r.w, r.h) {
            self.pixmap.fill_rect(sk, &Self::paint(color), tiny_skia::Transform::identity(), None);
        }
    }

    /// Makes the cached mask match the clip stack, unless drawing within
    /// `bounds` (device px) needs none: a rectangular clip that contains
    /// it. Read the mask with [`cached_mask`] afterwards.
    fn prepare_mask(&mut self, bounds: Option<RectF>) -> bool {
        let Some(top) = self.clip_stack.last() else { return false };
        // Away from its corners a rounded clip covers fully, like a
        // rectangle.
        let inside_corners = |b: RectF| {
            self.clip_stack.iter().filter(|c| c.shape.is_some()).all(|c| {
                c.round.is_some_and(|rr| {
                    let b = RectF::new(b.x - 1.0, b.y - 1.0, b.w + 2.0, b.h + 2.0);
                    let r = rr.rect;
                    let [tl, tr, br, bl] = rr.radii;
                    let corners = [
                        RectF::new(r.x, r.y, tl.0, tl.1),
                        RectF::new(r.x + r.w - tr.0, r.y, tr.0, tr.1),
                        RectF::new(r.x + r.w - br.0, r.y + r.h - br.1, br.0, br.1),
                        RectF::new(r.x, r.y + r.h - bl.1, bl.0, bl.1),
                    ];
                    b.x >= r.x
                        && b.y >= r.y
                        && b.x + b.w <= r.x + r.w
                        && b.y + b.h <= r.y + r.h
                        && corners.iter().all(|k| k.intersect(&b).is_empty())
                })
            })
        };
        // The pixmap's edges clip anyway.
        #[allow(clippy::cast_precision_loss)]
        let bounds = bounds.map(|b| {
            let b = RectF::new(b.x - 1.0, b.y - 1.0, b.w + 2.0, b.h + 2.0).intersect(&RectF::new(
                0.0,
                0.0,
                self.width() as f32,
                self.height() as f32,
            ));
            RectF::new(b.x + 1.0, b.y + 1.0, b.w - 2.0, b.h - 2.0)
        });
        if let Some(b) = bounds
            && inside_corners(b)
        {
            let c = top.rect;
            // Pixel-aligned containment, so the non-anti-aliased mask
            // would have covered every pixel the drawing touches.
            let (cx0, cy0, cx1, cy1) = (c.x.ceil(), c.y.ceil(), (c.x + c.w).floor(), (c.y + c.h).floor());
            if b.x - 1.0 >= cx0 && b.y - 1.0 >= cy0 && b.x + b.w + 1.0 <= cx1 && b.y + b.h + 1.0 <= cy1 {
                return false;
            }
        }
        let id = top.id;
        if self.mask_cache.as_ref().is_none_or(|(c, _)| *c != id) {
            self.build_mask(id);
        }
        self.mask_cache.is_some()
    }

    /// Builds the clip stack's mask into the cached one: the clip
    /// rectangle (pixels whose centres it contains) times each rounded
    /// shape's anti-aliased coverage. Only the clip rectangle's pixels
    /// are computed and only the previous mask's are cleared: a mask the
    /// size of the canvas for every clip made scrolling slow.
    fn build_mask(&mut self, id: u64) {
        let (w, h) = (self.width() as usize, self.height() as usize);
        let mut mask = match self.mask_cache.take() {
            Some((_, mut m)) => {
                let (x0, y0, x1, y1) = self.mask_region;
                for y in y0..y1 {
                    m.data_mut()[y * w + x0..y * w + x1].fill(0);
                }
                m
            }
            None => match tiny_skia::Mask::new(self.width(), self.height()) {
                Some(m) => m,
                None => return,
            },
        };
        self.mask_region = (0, 0, 0, 0);
        let Some(clip) = self.clip_stack.last().map(|c| c.rect) else { return };
        // Non-anti-aliased rectangle: pixel centres inside it.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
        let span = |a: f32, len: f32, max: usize| {
            let lo = (a - 0.5).ceil().max(0.0) as usize;
            let hi = ((a + len - 0.5).ceil().max(0.0) as usize).min(max);
            (lo.min(hi), hi)
        };
        let (x0, x1) = span(clip.x, clip.w, w);
        let (y0, y1) = span(clip.y, clip.h, h);
        let (rw, rh) = (x1 - x0, y1 - y0);
        if rw > 0 && rh > 0 {
            let mut acc = vec![255u8; rw * rh];
            #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
            let shift = tiny_skia::Transform::from_translate(-(x0 as f32), -(y0 as f32));
            for shape in self.clip_stack.iter().filter_map(|c| c.shape.as_ref()) {
                #[allow(clippy::cast_possible_truncation)]
                let Some(mut sub) = tiny_skia::Mask::new(rw as u32, rh as u32) else { continue };
                sub.fill_path(shape, tiny_skia::FillRule::Winding, true, shift);
                for (a, &b) in acc.iter_mut().zip(sub.data()) {
                    // tiny-skia's `premultiply_u8`, as `Mask::intersect_path`.
                    let prod = u32::from(*a) * u32::from(b) + 128;
                    #[allow(clippy::cast_possible_truncation)]
                    {
                        *a = ((prod + (prod >> 8)) >> 8) as u8;
                    }
                }
            }
            let data = mask.data_mut();
            for (row, y) in (y0..y1).enumerate() {
                data[y * w + x0..y * w + x1].copy_from_slice(&acc[row * rw..(row + 1) * rw]);
            }
            self.mask_region = (x0, y0, x1, y1);
        }
        self.mask_cache = Some((id, mask));
    }

    /// Pushes a clip entry intersected with the current one.
    fn push_clip_entry(&mut self, rect: RectF, shape: Option<tiny_skia::Path>) {
        let r = rect.intersect(&self.clip());
        self.next_clip_id += 1;
        self.clip_stack.push(ClipEntry { id: self.next_clip_id, rect: r, shape, round: None });
    }

    /// Fills `path`, additionally limited to the polygon `wedge`.
    fn fill_path_in(&mut self, path: &tiny_skia::Path, rule: tiny_skia::FillRule, color: Color, wedge: Option<&tiny_skia::Path>) {
        let bounds = path_bounds(path);
        let use_mask = self.prepare_mask(Some(bounds));
        let Some(w) = wedge else {
            self.pixmap.fill_path(
                path,
                &Self::paint(color),
                rule,
                tiny_skia::Transform::identity(),
                cached_mask(&self.mask_cache, use_mask),
            );
            return;
        };
        // Within the path's pixels only: the wedge's coverage times the
        // clip's, then the path drawn through it into a small pixmap that
        // is composited where it belongs (a canvas-sized mask for every
        // border side made redrawing slow).
        #[allow(clippy::cast_precision_loss)]
        let area = pixel_bounds(bounds.intersect(&self.clip()), self.width() as f32, self.height() as f32);
        if area.is_empty() {
            return;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (x0, y0, rw, rh) = (area.x as u32, area.y as u32, area.w as u32, area.h as u32);
        let (Some(mut sub), Some(mut tmp)) = (tiny_skia::Mask::new(rw, rh), tiny_skia::Pixmap::new(rw, rh)) else { return };
        #[allow(clippy::cast_precision_loss)]
        let shift = tiny_skia::Transform::from_translate(-(x0 as f32), -(y0 as f32));
        sub.fill_path(w, tiny_skia::FillRule::Winding, true, shift);
        if let Some(clip) = cached_mask(&self.mask_cache, use_mask) {
            let cw = clip.width() as usize;
            let cd = clip.data();
            for (row, line) in sub.data_mut().chunks_mut(rw as usize).enumerate() {
                let start = (y0 as usize + row) * cw + x0 as usize;
                for (a, &b) in line.iter_mut().zip(&cd[start..start + rw as usize]) {
                    let prod = u32::from(*a) * u32::from(b) + 128;
                    #[allow(clippy::cast_possible_truncation)]
                    {
                        *a = ((prod + (prod >> 8)) >> 8) as u8;
                    }
                }
            }
        } else {
            // The clip rectangle: pixel centres inside it.
            let c = self.clip();
            #[allow(clippy::cast_precision_loss)]
            for (row, line) in sub.data_mut().chunks_mut(rw as usize).enumerate() {
                let cy = (y0 as usize + row) as f32 + 0.5;
                for (col, a) in line.iter_mut().enumerate() {
                    let cx = (x0 as usize + col) as f32 + 0.5;
                    if !c.contains(cx, cy) {
                        *a = 0;
                    }
                }
            }
        }
        tmp.fill_path(path, &Self::paint(color), rule, shift, Some(&sub));
        #[allow(clippy::cast_possible_wrap)]
        self.pixmap.draw_pixmap(
            x0 as i32,
            y0 as i32,
            tmp.as_ref(),
            &tiny_skia::PixmapPaint::default(),
            tiny_skia::Transform::identity(),
            None,
        );
    }

    /// Draws a box shadow ([`DisplayItem::BoxShadow`]), in device pixels.
    fn box_shadow(&mut self, shape: RRect, sigma: f32, color: Color, inset: bool, bound: RRect) {
        let reach = 3.0 * sigma;
        let extent = if inset {
            bound.rect
        } else {
            RectF::new(shape.rect.x - reach, shape.rect.y - reach, shape.rect.w + 2.0 * reach, shape.rect.h + 2.0 * reach)
        };
        let use_mask = self.prepare_mask(Some(extent));
        #[allow(clippy::cast_precision_loss)]
        let area = pixel_bounds(extent.intersect(&self.clip()), self.width() as f32, self.height() as f32);
        if area.is_empty() {
            return;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (x0, y0, rw, rh) = (area.x as u32, area.y as u32, area.w as u32, area.h as u32);
        let (Some(mut sub), Some(mut edge), Some(mut tmp)) = (tiny_skia::Mask::new(rw, rh), tiny_skia::Mask::new(rw, rh), tiny_skia::Pixmap::new(rw, rh))
        else {
            return;
        };
        #[allow(clippy::cast_precision_loss)]
        let shift = tiny_skia::Transform::from_translate(-(x0 as f32), -(y0 as f32));
        // `bound`'s coverage, anti-aliased.
        if bound.rect.w > 0.0
            && bound.rect.h > 0.0
            && let Some(p) = bound.path()
        {
            edge.fill_path(&p, tiny_skia::FillRule::Winding, true, shift);
        }
        let sharp = sigma < 0.05;
        let has_shape = shape.rect.w > 0.0 && shape.rect.h > 0.0;
        if sharp
            && has_shape
            && let Some(p) = shape.path()
        {
            sub.fill_path(&p, tiny_skia::FillRule::Winding, true, shift);
        }
        let blur = (!sharp && has_shape).then(|| BlurredRRect::new(shape, sigma, x0, y0, rw, rh));
        let (w, edge) = (rw as usize, edge.data());
        for (row, line) in sub.data_mut().chunks_mut(w).enumerate() {
            for (col, a) in line.iter_mut().enumerate() {
                let b = edge[row * w + col];
                // Hidden by the box (outer) or outside it (inner).
                if (b == 255 && !inset) || (b == 0 && inset) {
                    *a = 0;
                    continue;
                }
                let v = if sharp { f32::from(*a) / 255.0 } else { blur.as_ref().map_or(0.0, |s| s.at(col, row)) };
                let b = f32::from(b) / 255.0;
                let alpha = if inset { (1.0 - v) * b } else { v * (1.0 - b) };
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    *a = (alpha * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
        // Through the clip, as `fill_path_in` does.
        if let Some(clip) = cached_mask(&self.mask_cache, use_mask) {
            let cw = clip.width() as usize;
            let cd = clip.data();
            for (row, line) in sub.data_mut().chunks_mut(w).enumerate() {
                let start = (y0 as usize + row) * cw + x0 as usize;
                for (a, &b) in line.iter_mut().zip(&cd[start..start + w]) {
                    let prod = u32::from(*a) * u32::from(b) + 128;
                    #[allow(clippy::cast_possible_truncation)]
                    {
                        *a = ((prod + (prod >> 8)) >> 8) as u8;
                    }
                }
            }
        } else {
            let c = self.clip();
            #[allow(clippy::cast_precision_loss)]
            for (row, line) in sub.data_mut().chunks_mut(w).enumerate() {
                let cy = (y0 as usize + row) as f32 + 0.5;
                for (col, a) in line.iter_mut().enumerate() {
                    if !c.contains((x0 as usize + col) as f32 + 0.5, cy) {
                        *a = 0;
                    }
                }
            }
        }
        #[allow(clippy::cast_precision_loss)]
        if let Some(all) = tiny_skia::Rect::from_xywh(0.0, 0.0, rw as f32, rh as f32) {
            tmp.fill_rect(all, &Self::paint(color), tiny_skia::Transform::identity(), Some(&sub));
        }
        #[allow(clippy::cast_possible_wrap)]
        self.pixmap.draw_pixmap(x0 as i32, y0 as i32, tmp.as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
    }

    fn fill_gradient(&mut self, path: &tiny_skia::Path, g: &Gradient, dx: f32, dy: f32, k: f32) {
        let Some(shader) = gradient_shader(g, dx, dy, k) else {
            // Degenerate geometry: CSS paints the last stop's colour.
            if let Some(&(_, c)) = g.stops.last() {
                self.fill_path(path, c);
            }
            return;
        };
        let use_mask = self.prepare_mask(Some(path_bounds(path)));
        let paint = tiny_skia::Paint { shader, anti_alias: true, ..Default::default() };
        self.pixmap.fill_path(
            path,
            &paint,
            tiny_skia::FillRule::Winding,
            tiny_skia::Transform::identity(),
            cached_mask(&self.mask_cache, use_mask),
        );
    }

    /// The path the CPU fills for `item` drawn at `(dx, dy)` and scale `k`,
    /// for items drawn as a filled path that another rasteriser fills the
    /// same way (ADR-0036): polygons, strokes (as their outlines, round
    /// capped and joined) and ring sides cut by a wedge. `None` for other
    /// items, and for strokes 1 px or thinner, which are drawn as hairlines.
    #[must_use]
    pub fn item_fill(item: &DisplayItem, dx: f32, dy: f32, k: f32) -> Option<PathFill> {
        let off = |r: &RectF| RectF::new((r.x + dx) * k, (r.y + dy) * k, r.w * k, r.h * k);
        let pt = |x: f32, y: f32| ((x + dx) * k, (y + dy) * k);
        let stroke = |p: &tiny_skia::Path, width: f32| {
            let s = tiny_skia::Stroke {
                width,
                line_cap: tiny_skia::LineCap::Round,
                line_join: tiny_skia::LineJoin::Round,
                ..Default::default()
            };
            p.stroke(&s, 1.0)
        };
        let fill = |path, color| Some(PathFill { path, even_odd: false, color, wedge: None });
        match item {
            DisplayItem::FillPolygon { points, color } => fill(polyline_path(points.iter().map(|&(x, y)| pt(x, y)), true)?, *color),
            DisplayItem::StrokePolyline { points, width, color } if width * k > 1.0 => {
                fill(stroke(&polyline_path(points.iter().map(|&(x, y)| pt(x, y)), false)?, width * k)?, *color)
            }
            DisplayItem::StrokeRoundedRect { rect, radius, width, color } if width * k > 1.0 => {
                fill(stroke(&rounded_rect_path(off(rect), radius * k)?, width * k)?, *color)
            }
            DisplayItem::FillRing { outer, inner, color, wedge: Some(q) } => {
                let (o, i) = (outer.to_device(dx, dy, k), inner.to_device(dx, dy, k));
                let mut pb = tiny_skia::PathBuilder::new();
                pb.push_path(&o.path()?);
                if i.rect.w > 0.0
                    && i.rect.h > 0.0
                    && let Some(p) = i.path()
                {
                    pb.push_path(&p);
                }
                Some(PathFill {
                    path: pb.finish()?,
                    even_odd: true,
                    color: *color,
                    wedge: Some(polyline_path(q.iter().map(|&(x, y)| pt(x, y)), true)?),
                })
            }
            _ => None,
        }
    }

    fn fill_path(&mut self, path: &tiny_skia::Path, color: Color) {
        let use_mask = self.prepare_mask(Some(path_bounds(path)));
        self.pixmap.fill_path(
            path,
            &Self::paint(color),
            tiny_skia::FillRule::Winding,
            tiny_skia::Transform::identity(),
            cached_mask(&self.mask_cache, use_mask),
        );
    }

    fn stroke_path(&mut self, path: &tiny_skia::Path, width: f32, color: Color) {
        let b = path_bounds(path);
        let use_mask = self.prepare_mask(Some(RectF::new(b.x - width, b.y - width, b.w + 2.0 * width, b.h + 2.0 * width)));
        let stroke =
            tiny_skia::Stroke { width, line_cap: tiny_skia::LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Default::default() };
        self.pixmap.stroke_path(
            path,
            &Self::paint(color),
            &stroke,
            tiny_skia::Transform::identity(),
            cached_mask(&self.mask_cache, use_mask),
        );
    }

    /// Executes a display list, translated by `(dx, dy)` (e.g. minus the
    /// scroll offset).
    ///
    /// Clips pushed by the list are popped afterwards; clips pushed with
    /// [`Canvas::push_clip`] beforehand stay in effect.
    pub fn draw_display_list(&mut self, list: &DisplayList, fonts: &FontContext, dx: f32, dy: f32) {
        self.draw_scrolled(list, fonts, dx, dy, 0.0);
    }

    /// Executes a display list at `(dx, dy)` scrolled vertically by
    /// `scroll_y`: items between `PushFixed`/`PopFixed` ignore the scroll.
    pub fn draw_scrolled(&mut self, list: &DisplayList, fonts: &FontContext, dx: f32, dy: f32, scroll_y: f32) {
        self.draw_scrolled_with(list, fonts, dx, dy, scroll_y, &mut |_, _, _| {});
    }

    /// [`Canvas::draw_scrolled`], calling `embed(canvas, id, area)` at
    /// each [`DisplayItem::Embed`], with the clips, offsets and layers in
    /// effect there; `area` is in canvas coordinates. The callback may draw
    /// another display list into the canvas.
    pub fn draw_scrolled_with(
        &mut self,
        list: &DisplayList,
        fonts: &FontContext,
        dx: f32,
        dy: f32,
        scroll_y: f32,
        embed: &mut dyn FnMut(&mut Canvas, usize, RectF),
    ) {
        let depth = self.clip_stack.len();
        let layer_depth = self.layers.len();
        let mut fixed = 0u32;
        let mut offsets: Vec<(f32, f32)> = Vec::new();
        // How far each open transform's layer is moved ([`layer_shift`]).
        let mut shifts: Vec<(f32, f32)> = Vec::new();
        let (mut ox, mut oy) = (0.0, 0.0);
        for item in &list.items {
            match item {
                DisplayItem::PushFixed => fixed += 1,
                DisplayItem::PopFixed => fixed = fixed.saturating_sub(1),
                DisplayItem::PushOffset { dx, dy } => {
                    offsets.push((*dx, *dy));
                    ox += dx;
                    oy += dy;
                }
                DisplayItem::PopOffset => {
                    if let Some((x, y)) = offsets.pop() {
                        ox -= x;
                        oy -= y;
                    }
                }
                DisplayItem::PushSticky(c) => {
                    // The scrollport in document coordinates.
                    #[allow(clippy::cast_precision_loss)]
                    let (w, h) =
                        self.scrollport.unwrap_or((self.width() as f32 / self.scale - dx, self.height() as f32 / self.scale - dy));
                    let (sx, sy) = c.offset(RectF::new(0.0, scroll_y, w, h));
                    offsets.push((sx, sy));
                    ox += sx;
                    oy += sy;
                }
                DisplayItem::PushOpacity(alpha) => self.push_layer(LayerKind::Opacity(*alpha)),
                DisplayItem::PopOpacity | DisplayItem::PopMask => self.pop_layer(),
                DisplayItem::PopTransform => {
                    if let Some((sx, sy)) = shifts.pop() {
                        ox -= sx;
                        oy -= sy;
                    }
                    self.pop_layer();
                }
                DisplayItem::PushMask(layers) => {
                    let (ex, ey) = (dx + ox, oy + if fixed > 0 { dy } else { dy - scroll_y });
                    let mask = self.render_mask(layers, ex, ey);
                    self.push_layer(LayerKind::Mask(mask));
                }
                DisplayItem::PushTransform(m) => {
                    // Content is drawn untransformed at device position
                    // k·(p + d); composite it with k·(M·(q/k − d) + d).
                    let (k, ex, ey) = (self.scale, dx + ox, oy + if fixed > 0 { dy } else { dy - scroll_y });
                    let [a, b, c, d, e, f] = *m;
                    let t = tiny_skia::Transform::from_row(a, b, c, d, k * (e - a * ex - c * ey + ex), k * (f - b * ex - d * ey + ey));
                    // The layer holds what the transform brings onto the
                    // canvas, which is drawn somewhere else: moved by
                    // `(bx, by)` device pixels to be in the layer.
                    #[allow(clippy::cast_precision_loss)]
                    let (bx, by) = layer_shift(t, self.width() as f32, self.height() as f32);
                    let t = t.pre_translate(bx, by);
                    shifts.push((-bx / k, -by / k));
                    ox -= bx / k;
                    oy -= by / k;
                    let outer = std::mem::take(&mut self.clip_stack);
                    self.push_layer(LayerKind::Transform(t, outer));
                }
                DisplayItem::Embed { id, rect } => {
                    let (ex, ey) = (dx + ox, oy + if fixed > 0 { dy } else { dy - scroll_y });
                    let area = RectF::new(rect.x + ex, rect.y + ey, rect.w, rect.h);
                    let k = self.scale;
                    let device = RectF::new(area.x * k, area.y * k, area.w * k, area.h * k);
                    if device.intersect(&self.clip()).is_empty() {
                        continue;
                    }
                    if !self.layers.is_empty() {
                        self.mark_dirty(device);
                    }
                    embed(self, *id, area);
                }
                _ => self.draw_item(item, fonts, dx + ox, oy + if fixed > 0 { dy } else { dy - scroll_y }),
            }
        }
        // Only the layers this list pushed: an embedded list is drawn
        // inside its embedder's.
        while self.layers.len() > layer_depth {
            self.pop_layer();
        }
        self.clip_stack.truncate(depth);
    }

    /// Draws mask layers (document coordinates, drawn at offset
    /// `(dx, dy)`) into a pixmap covering their device bounds within the
    /// canvas.
    fn render_mask(&self, layers: &[MaskLayer], dx: f32, dy: f32) -> Option<(tiny_skia::Pixmap, usize, usize)> {
        Self::mask_pixels(layers, dx, dy, self.scale, self.pixmap.width(), self.pixmap.height(), FontContext::global())
    }

    /// The mask `layers` make (document coordinates drawn at offset
    /// `(dx, dy)` and scale `k`), within a `width`×`height` device canvas:
    /// a pixmap whose alpha is the mask, and where its top left lands.
    #[must_use]
    pub fn mask_pixels(
        layers: &[MaskLayer],
        dx: f32,
        dy: f32,
        k: f32,
        width: u32,
        height: u32,
        fonts: &FontContext,
    ) -> Option<(tiny_skia::Pixmap, usize, usize)> {
        let off = |r: &RectF| RectF::new((r.x + dx) * k, (r.y + dy) * k, r.w * k, r.h * k);
        let mut bounds: Option<RectF> = None;
        for l in layers {
            let a = off(&l.area);
            bounds = Some(match bounds {
                None => a,
                Some(b) => {
                    let (x0, y0) = (b.x.min(a.x), b.y.min(a.y));
                    RectF::new(x0, y0, (b.x + b.w).max(a.x + a.w) - x0, (b.y + b.h).max(a.y + a.h) - y0)
                }
            });
        }
        #[allow(clippy::cast_precision_loss)]
        let b = pixel_bounds(bounds?, width as f32, height as f32);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let mut pixmap = tiny_skia::Pixmap::new(b.w as u32, b.h as u32)?;
        let shift = |r: RectF| RectF::new(r.x - b.x, r.y - b.y, r.w, r.h);
        for l in layers {
            let area = shift(off(&l.area));
            match &l.source {
                MaskSource::Image { tile, repeat, bitmap } => {
                    fill_tiles(&mut pixmap.as_mut(), area, shift(off(tile)), *repeat, bitmap, None)
                }
                MaskSource::Text(items) => {
                    // Drawn on a canvas over the mask's pixels, clipped to
                    // the area, then added to the mask.
                    let Ok(mut c) = Canvas::new(pixmap.width(), pixmap.height()) else { continue };
                    c.set_scale(k);
                    let mut list = DisplayList { items: Vec::with_capacity(items.len() + 2) };
                    list.items.push(DisplayItem::PushClip(l.area));
                    list.items.extend(items.iter().cloned());
                    list.items.push(DisplayItem::PopClip);
                    c.draw_display_list(&list, fonts, dx - b.x / k, dy - b.y / k);
                    pixmap.draw_pixmap(
                        0,
                        0,
                        c.pixmap.as_ref(),
                        &tiny_skia::PixmapPaint::default(),
                        tiny_skia::Transform::identity(),
                        None,
                    );
                }
                MaskSource::Gradient(g) => {
                    if let (Some(shader), Some(r)) =
                        (gradient_shader(g, dx - b.x / k, dy - b.y / k, k), tiny_skia::Rect::from_xywh(area.x, area.y, area.w, area.h))
                    {
                        let paint = tiny_skia::Paint { shader, anti_alias: false, ..tiny_skia::Paint::default() };
                        pixmap.fill_rect(r, &paint, tiny_skia::Transform::identity(), None);
                    }
                }
            }
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Some((pixmap, b.x as usize, b.y as usize))
    }

    /// Starts an offscreen layer: drawing continues into a transparent
    /// pixmap.
    fn push_layer(&mut self, kind: LayerKind) {
        let Some(layer) = self.pool.pop().or_else(|| tiny_skia::Pixmap::new(self.pixmap.width(), self.pixmap.height())) else { return };
        let below = std::mem::replace(&mut self.pixmap, layer);
        self.layers.push((below, kind, self.dirty.take()));
    }

    /// Composites the current layer onto the pixmap below it.
    fn pop_layer(&mut self) {
        let Some((below, kind, outer_dirty)) = self.layers.pop() else { return };
        let mut layer = std::mem::replace(&mut self.pixmap, below);
        let drawn = std::mem::replace(&mut self.dirty, outer_dirty);
        // Composite only the part of the layer that was drawn on: the
        // same pattern fill `draw_pixmap` does over the whole layer.
        #[allow(clippy::cast_precision_loss)]
        let region = drawn.map(|d| pixel_bounds(d, layer.width() as f32, layer.height() as f32)).filter(|r| !r.is_empty());
        match kind {
            LayerKind::Mask(mask) => {
                if let Some(r) = region {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let (x0, y0, x1, y1) = (r.x as usize, r.y as usize, (r.x + r.w) as usize, (r.y + r.h) as usize);
                    let w = layer.width() as usize;
                    let data = layer.data_mut();
                    for y in y0..y1 {
                        for x in x0..x1 {
                            let a = mask.as_ref().map_or(0, |(m, mx, my)| {
                                if x < *mx || y < *my || x - mx >= m.width() as usize || y - my >= m.height() as usize {
                                    return 0;
                                }
                                m.data()[((y - my) * m.width() as usize + (x - mx)) * 4 + 3]
                            });
                            let px = &mut data[(y * w + x) * 4..(y * w + x) * 4 + 4];
                            if a == 0 {
                                px.fill(0);
                            } else if a < 255 {
                                for c in px.iter_mut() {
                                    *c = ((u16::from(*c) * u16::from(a) + 127) / 255) as u8;
                                }
                            }
                        }
                    }
                    composite_over(&mut self.pixmap, &layer, r, 1.0);
                    self.mark_dirty(r);
                }
            }
            LayerKind::Opacity(alpha) => {
                if let Some(r) = region {
                    composite_over(&mut self.pixmap, &layer, r, alpha);
                    self.mark_dirty(r);
                }
            }
            LayerKind::Transform(t, outer) => {
                self.clip_stack = outer;
                if let Some(r) = region
                    && let Some(rect) = tiny_skia::Rect::from_xywh(r.x, r.y, r.w, r.h)
                {
                    let corners = [(r.x, r.y), (r.x + r.w, r.y), (r.x, r.y + r.h), (r.x + r.w, r.y + r.h)].map(|(x, y)| {
                        let mut p = [tiny_skia::Point::from_xy(x, y)];
                        t.map_points(&mut p);
                        (p[0].x, p[0].y)
                    });
                    let (x0, x1) = corners.iter().fold((f32::MAX, f32::MIN), |(a, b), c| (a.min(c.0), b.max(c.0)));
                    let (y0, y1) = corners.iter().fold((f32::MAX, f32::MIN), |(a, b), c| (a.min(c.1), b.max(c.1)));
                    let target = RectF::new(x0 - 1.0, y0 - 1.0, x1 - x0 + 2.0, y1 - y0 + 2.0);
                    // Lands outside the clip (the damaged area being
                    // repainted): nothing to composite.
                    if target.intersect(&self.clip()).is_empty() {
                        self.finish_layer(layer, region);
                        return;
                    }
                    let use_mask = self.prepare_mask(Some(target));
                    // A transform that moves nothing (`translateZ(0)`,
                    // as video players set for their own layer) needs
                    // no resampling.
                    if t.is_identity() && !use_mask {
                        let shown = r.intersect(&self.clip());
                        if !shown.is_empty() {
                            composite_over(&mut self.pixmap, &layer, shown, 1.0);
                            self.mark_dirty(shown);
                        }
                        self.finish_layer(layer, region);
                        return;
                    }
                    // A move by whole pixels samples pixels exactly.
                    let whole = |v: f32| (v - v.round()).abs() < 1e-3;
                    let shifts = t.sx == 1.0 && t.sy == 1.0 && t.kx == 0.0 && t.ky == 0.0 && whole(t.tx) && whole(t.ty);
                    let quality = if shifts { tiny_skia::FilterQuality::Nearest } else { tiny_skia::FilterQuality::Bilinear };
                    let paint = layer_paint(&layer, 1.0, quality);
                    self.pixmap.fill_rect(rect, &paint, t, cached_mask(&self.mask_cache, use_mask));
                    self.mark_dirty(target);
                }
            }
        }
        self.finish_layer(layer, region);
    }

    /// Returns a composited layer to the pool, cleared where it was drawn
    /// on.
    fn finish_layer(&mut self, mut layer: tiny_skia::Pixmap, region: Option<RectF>) {
        if let Some(r) = region {
            let w = layer.width() as usize;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let (x0, y0, x1, y1) = (r.x as usize, r.y as usize, (r.x + r.w) as usize, (r.y + r.h) as usize);
            let data = layer.data_mut();
            for y in y0..y1 {
                data[(y * w + x0) * 4..(y * w + x1) * 4].fill(0);
            }
        }
        self.pool.push(layer);
    }

    /// Records that drawing may have touched device rectangle `r`, within
    /// the clip.
    fn mark_dirty(&mut self, r: RectF) {
        let r = r.intersect(&self.clip());
        if r.is_empty() {
            return;
        }
        self.dirty = Some(match self.dirty {
            None => r,
            Some(d) => {
                let (x0, y0) = (d.x.min(r.x), d.y.min(r.y));
                RectF::new(x0, y0, (d.x + d.w).max(r.x + r.w) - x0, (d.y + d.h).max(r.y + r.h) - y0)
            }
        });
    }

    /// A conservative device-space bound of what `item` draws at offset
    /// `(dx, dy)` (CSS px) and scale `k`, anti-aliasing included; `None`
    /// for items that draw nothing themselves (pushes, pops, embeds).
    #[must_use]
    pub fn device_bounds(item: &DisplayItem, dx: f32, dy: f32, k: f32) -> Option<RectF> {
        Self::item_bounds(item, dx, dy, k)
    }

    /// A conservative device-space bound of what `item` draws, for layer
    /// dirty tracking; `None` for items that draw nothing.
    fn item_bounds(item: &DisplayItem, dx: f32, dy: f32, k: f32) -> Option<RectF> {
        let off = |r: &RectF| RectF::new((r.x + dx) * k, (r.y + dy) * k, r.w * k, r.h * k);
        let points = |pts: &[(f32, f32)], pad: f32| {
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for &(x, y) in pts {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
            (x0 <= x1).then(|| off(&RectF::new(x0 - pad, y0 - pad, x1 - x0 + 2.0 * pad, y1 - y0 + 2.0 * pad)))
        };
        let r = match item {
            DisplayItem::FillRect { rect, .. } | DisplayItem::FillRoundedRect { rect, .. } | DisplayItem::Image { rect, .. } => off(rect),
            DisplayItem::ImageTiles { area, .. } => off(area),
            DisplayItem::StrokeRoundedRect { rect, width, .. } => {
                off(&RectF::new(rect.x - width, rect.y - width, rect.w + 2.0 * width, rect.h + 2.0 * width))
            }
            DisplayItem::FillCircle { cx, cy, r, .. } => off(&RectF::new(cx - r, cy - r, 2.0 * r, 2.0 * r)),
            DisplayItem::FillPolygon { points: p, .. } => points(p, 0.0)?,
            DisplayItem::StrokePolyline { points: p, width, .. } => points(p, *width)?,
            // Generous: glyphs reach about an em above the baseline and
            // past their origin.
            DisplayItem::Glyphs { glyphs, size, .. } => {
                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for g in glyphs {
                    (x0, y0, x1, y1) = (x0.min(g.x), y0.min(g.y), x1.max(g.x), y1.max(g.y));
                }
                if x0 > x1 {
                    return None;
                }
                off(&RectF::new(x0 - size, y0 - 2.0 * size, x1 - x0 + 4.0 * size, y1 - y0 + 3.0 * size))
            }
            DisplayItem::FillRRect { rrect, .. } | DisplayItem::FillGradient { rrect, .. } => rrect.to_device(dx, dy, k).rect,
            DisplayItem::FillRing { outer, .. } => outer.to_device(dx, dy, k).rect,
            DisplayItem::BoxShadow { shape, sigma, inset, bound, .. } => {
                if *inset {
                    bound.to_device(dx, dy, k).rect
                } else {
                    let (r, e) = (shape.to_device(dx, dy, k).rect, 3.0 * sigma * k);
                    RectF::new(r.x - e, r.y - e, r.w + 2.0 * e, r.h + 2.0 * e)
                }
            }
            _ => return None,
        };
        // Anti-aliasing reaches a pixel past the geometry.
        Some(RectF::new(r.x - 2.0, r.y - 2.0, r.w + 4.0, r.h + 4.0))
    }

    /// Intersects the clip with `rect` (CSS px) until [`Canvas::pop_clip`].
    pub fn push_clip(&mut self, rect: RectF) {
        let k = self.scale;
        self.push_clip_entry(RectF::new(rect.x * k, rect.y * k, rect.w * k, rect.h * k), None);
    }

    /// Removes the most recent clip.
    pub fn pop_clip(&mut self) {
        self.clip_stack.pop();
    }

    /// Premultiplied RGBA bytes (equal to straight alpha for opaque pixels).
    #[must_use]
    pub fn data(&self) -> &[u8] {
        self.pixmap.data()
    }

    fn draw_item(&mut self, item: &DisplayItem, fonts: &FontContext, dx: f32, dy: f32) {
        let k = self.scale;
        if let Some(b) = Self::item_bounds(item, dx, dy, k) {
            // Nothing of it shows through the clip: a repaint of one
            // damaged area walks the whole list (NFR-PERF-20).
            if b.intersect(&self.clip()).is_empty() {
                return;
            }
            if !self.layers.is_empty() {
                self.mark_dirty(b);
            }
        }
        let off = |r: &RectF| RectF::new((r.x + dx) * k, (r.y + dy) * k, r.w * k, r.h * k);
        let pt = |x: f32, y: f32| ((x + dx) * k, (y + dy) * k);
        match item {
            DisplayItem::FillRect { rect, color } => self.fill_rect(off(rect), *color),
            DisplayItem::FillRoundedRect { rect, radius, color } => {
                if let Some(p) = rounded_rect_path(off(rect), radius * k) {
                    self.fill_path(&p, *color);
                }
            }
            DisplayItem::StrokeRoundedRect { rect, radius, width, color } => {
                if let Some(p) = rounded_rect_path(off(rect), radius * k) {
                    self.stroke_path(&p, width * k, *color);
                }
            }
            DisplayItem::FillCircle { cx, cy, r, color } => {
                let (x, y) = pt(*cx, *cy);
                if let Some(p) = tiny_skia::PathBuilder::from_circle(x, y, r * k) {
                    self.fill_path(&p, *color);
                }
            }
            DisplayItem::FillPolygon { points, color } => {
                if let Some(p) = polyline_path(points.iter().map(|&(x, y)| pt(x, y)), true) {
                    self.fill_path(&p, *color);
                }
            }
            DisplayItem::StrokePolyline { points, width, color } => {
                if let Some(p) = polyline_path(points.iter().map(|&(x, y)| pt(x, y)), false) {
                    self.stroke_path(&p, width * k, *color);
                }
            }
            DisplayItem::Glyphs { glyphs, size, color } => {
                let clip = self.clip();
                for g in glyphs {
                    let (x, y) = pt(g.x, g.y);
                    let scaled = PositionedGlyph { x, y, ..*g };
                    glyph_cache::draw_glyph(&mut self.pixmap, fonts, &scaled, size * k, *color, clip);
                }
            }
            DisplayItem::PushClip(r) => self.push_clip_entry(off(r), None),
            DisplayItem::PushClipRRect(rr) => {
                let d = rr.to_device(dx, dy, k);
                let shape = if d.is_rect() { None } else { d.path() };
                let rounded = shape.is_some();
                self.push_clip_entry(d.rect, shape);
                if rounded && let Some(top) = self.clip_stack.last_mut() {
                    top.round = Some(d);
                }
            }
            DisplayItem::FillRRect { rrect, color } => {
                if let Some(p) = rrect.to_device(dx, dy, k).path() {
                    self.fill_path(&p, *color);
                }
            }
            DisplayItem::FillGradient { rrect, gradient } => {
                if let Some(p) = rrect.to_device(dx, dy, k).path() {
                    self.fill_gradient(&p, gradient, dx, dy, k);
                }
            }
            DisplayItem::BoxShadow { shape, sigma, color, inset, bound } => {
                self.box_shadow(shape.to_device(dx, dy, k), sigma * k, *color, *inset, bound.to_device(dx, dy, k));
            }
            DisplayItem::FillRing { outer, inner, color, wedge } => {
                let (o, i) = (outer.to_device(dx, dy, k), inner.to_device(dx, dy, k));
                let mut pb = tiny_skia::PathBuilder::new();
                if let Some(p) = o.path() {
                    pb.push_path(&p);
                }
                if i.rect.w > 0.0
                    && i.rect.h > 0.0
                    && let Some(p) = i.path()
                {
                    pb.push_path(&p);
                }
                let wedge = wedge.and_then(|q| polyline_path(q.iter().map(|&(x, y)| pt(x, y)), true));
                if let Some(ring) = pb.finish() {
                    self.fill_path_in(&ring, tiny_skia::FillRule::EvenOdd, *color, wedge.as_ref());
                }
            }
            DisplayItem::PopClip => {
                self.clip_stack.pop();
            }
            DisplayItem::Image { rect, bitmap } => self.draw_bitmap(off(rect), bitmap),
            DisplayItem::ImageTiles { area, tile, repeat, bitmap } => {
                let area = off(area);
                let use_mask = self.prepare_mask(Some(area));
                // One large scaled tile (a `background-size: cover`
                // picture behind a video): the fast scaler.
                let tile = off(tile);
                let once = area.intersect(&tile);
                #[allow(clippy::cast_precision_loss)]
                let scaled = (tile.w - bitmap.width() as f32).abs() > 1e-3 || (tile.h - bitmap.height() as f32).abs() > 1e-3;
                let mask = cached_mask(&self.mask_cache, use_mask);
                if *repeat == (false, false)
                    && scaled
                    && once.w * once.h >= FAST_SCALE_AREA
                    && mask.is_none_or(|m| m.width() == self.pixmap.width() && m.height() == self.pixmap.height())
                {
                    scale_into(&mut self.pixmap, once, tile, bitmap.pixmap.as_ref(), mask);
                    return;
                }
                fill_tiles(&mut self.pixmap.as_mut(), area, tile, *repeat, bitmap, mask);
            }
            DisplayItem::PushFixed
            | DisplayItem::PopFixed
            | DisplayItem::PushOffset { .. }
            | DisplayItem::PopOffset
            | DisplayItem::PushSticky(_)
            | DisplayItem::PushOpacity(_)
            | DisplayItem::PopOpacity
            | DisplayItem::PushMask(_)
            | DisplayItem::PopMask
            | DisplayItem::PushTransform(_)
            | DisplayItem::PopTransform
            | DisplayItem::Embed { .. } => {}
        }
    }

    /// Draws `bitmap` scaled to the device-space rectangle `dst`, clipped.
    fn draw_bitmap(&mut self, dst: RectF, bitmap: &Bitmap) {
        let (bw, bh) = (bitmap.width() as f32, bitmap.height() as f32);
        if dst.w <= 0.0 || dst.h <= 0.0 || bw == 0.0 || bh == 0.0 {
            return;
        }
        let (sx, sy) = (dst.w / bw, dst.h / bh);
        // Chrome draws unscaled images with nearest sampling and resamples
        // scaled ones (bilinear here; Skia uses mipmapped "medium" quality).
        let unscaled = (sx - 1.0).abs() < 1e-4 && (sy - 1.0).abs() < 1e-4;
        let quality = if unscaled { tiny_skia::FilterQuality::Nearest } else { tiny_skia::FilterQuality::Bilinear };
        let pattern = tiny_skia::Pattern::new(
            bitmap.pixmap.as_ref(),
            tiny_skia::SpreadMode::Pad,
            quality,
            1.0,
            tiny_skia::Transform::from_row(sx, 0.0, 0.0, sy, dst.x, dst.y),
        );
        let paint = tiny_skia::Paint { shader: pattern, anti_alias: false, ..tiny_skia::Paint::default() };
        let use_mask = self.prepare_mask(Some(dst));
        // Snapped to whole device pixels, as Blink paints images
        // (`PixelSnappedIntRect`): the scaled copy, kept for the next frame.
        let snapped = dst.snapped();
        if !unscaled && snapped.w >= 1.0 && snapped.h >= 1.0 && snapped.w * snapped.h <= 4_000_000.0 {
            let dst = snapped;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let (w, h) = (dst.w.round() as u32, dst.h.round() as u32);
            if let Some(src) = bitmap.scaled_to(w, h) {
                let clip = self.clip();
                let mask = cached_mask(&self.mask_cache, use_mask)
                    .filter(|m| m.width() == self.pixmap.width() && m.height() == self.pixmap.height());
                if mask.is_some() || !use_mask {
                    #[allow(clippy::cast_possible_truncation)]
                    blit_over(&mut self.pixmap, dst.x.round() as i32, dst.y.round() as i32, &src, clip, mask);
                    return;
                }
            }
        }
        if !unscaled && dst.intersect(&self.clip()).w * dst.intersect(&self.clip()).h >= FAST_SCALE_AREA {
            let mask =
                cached_mask(&self.mask_cache, use_mask).filter(|m| m.width() == self.pixmap.width() && m.height() == self.pixmap.height());
            if mask.is_some() || !use_mask {
                let clip = self.clip();
                scale_into(&mut self.pixmap, clip, dst, bitmap.pixmap.as_ref(), mask);
                return;
            }
        }
        if let Some(r) = tiny_skia::Rect::from_xywh(dst.x, dst.y, dst.w, dst.h) {
            self.pixmap.fill_rect(r, &paint, tiny_skia::Transform::identity(), cached_mask(&self.mask_cache, use_mask));
        }
    }

    /// Straight-alpha RGBA pixels, row-major.
    #[must_use]
    pub fn to_rgba(&self) -> Vec<u8> {
        self.pixmap.clone().take_demultiplied()
    }

    /// The pixels as a PNG file's bytes.
    ///
    /// # Errors
    /// When encoding fails.
    pub fn png(&self) -> Result<Vec<u8>, GfxError> {
        self.pixmap.encode_png().map_err(|e| GfxError::Png(e.to_string()))
    }

    /// Writes a PNG.
    ///
    /// # Errors
    /// Fails on I/O or encoding errors.
    pub fn save_png(&self, path: &Path) -> Result<(), GfxError> {
        self.pixmap.save_png(path).map_err(|e| GfxError::Png(e.to_string()))
    }

    /// Encodes as PNG bytes.
    ///
    /// # Errors
    /// Fails on encoding errors.
    pub fn encode_png(&self) -> Result<Vec<u8>, GfxError> {
        self.pixmap.encode_png().map_err(|e| GfxError::Png(e.to_string()))
    }

    /// Replaces the pixels of `[x0, y0, x1, y1)` with `src`'s, whose pixel
    /// `(sx, sy)` lands on `(x0, y0)`: parts of a frame rasterised apart.
    pub fn put(&mut self, src: &Canvas, sx: u32, sy: u32, [x0, y0, x1, y1]: [u32; 4]) {
        let (w, sw) = (self.width() as usize, src.width() as usize);
        let x1 = x1.min(self.width()).min(x0 + src.width().saturating_sub(sx));
        let y1 = y1.min(self.height()).min(y0 + src.height().saturating_sub(sy));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let n = (x1 - x0) as usize * 4;
        let sdata = src.pixmap.data();
        let data = self.pixmap.data_mut();
        for row in 0..(y1 - y0) as usize {
            let d = ((y0 as usize + row) * w + x0 as usize) * 4;
            let s = ((sy as usize + row) * sw + sx as usize) * 4;
            data[d..d + n].copy_from_slice(&sdata[s..s + n]);
        }
    }

    /// Records a video hole found elsewhere (in a part of the frame
    /// rasterised apart), joined with one for the same video.
    pub fn add_video_hole(&mut self, hole: VideoHole) {
        if !self.holes.iter_mut().any(|h| h.join(&hole)) {
            self.holes.retain(|h| h.id != hole.id);
            self.holes.push(hole);
        }
    }

    /// Copies `src` onto this canvas at `(x, y)` (source-over).
    pub fn draw_canvas(&mut self, src: &Canvas, x: i32, y: i32) {
        self.pixmap.draw_pixmap(x, y, src.pixmap.as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
    }
}

/// A decoded web image (PNG, JPEG, GIF first frame, WebP, BMP), stored
/// premultiplied and ready to draw — the role of Blink's `ImageResource`
/// + Skia's decoded `SkImage`.
pub struct Bitmap {
    pixmap: tiny_skia::Pixmap,
    /// The bitmap scaled to the size it was last drawn at (device px), as
    /// Chrome keeps decoded images at their drawn size: a page redrawn
    /// while it scrolls does not resample its images every frame.
    scaled: std::sync::Mutex<Option<std::sync::Arc<tiny_skia::Pixmap>>>,
}

impl std::fmt::Debug for Bitmap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Bitmap({}x{})", self.width(), self.height())
    }
}

impl PartialEq for Bitmap {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for Bitmap {}

impl Bitmap {
    /// The bitmap scaled to `w`×`h` device px, as it is drawn there: kept
    /// until it is drawn at another size.
    #[must_use]
    pub fn scaled_to(&self, w: u32, h: u32) -> Option<std::sync::Arc<tiny_skia::Pixmap>> {
        let mut slot = self.scaled.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match slot.as_ref() {
            Some(p) if p.width() == w && p.height() == h => Some(std::sync::Arc::clone(p)),
            _ => tiny_skia::Pixmap::new(w, h).map(|mut p| {
                #[allow(clippy::cast_precision_loss)]
                let full = RectF::new(0.0, 0.0, w as f32, h as f32);
                scale_into(&mut p, full, full, self.pixmap.as_ref(), None);
                let p = std::sync::Arc::new(p);
                *slot = Some(std::sync::Arc::clone(&p));
                p
            }),
        }
    }

    /// Premultiplied RGBA pixels, row-major, as drawn.
    #[must_use]
    pub fn premultiplied(&self) -> &[u8] {
        self.pixmap.data()
    }

    /// Decodes an encoded image, sniffing the format from its bytes.
    ///
    /// # Errors
    /// Fails for unsupported formats, corrupt data, or zero-sized images.
    pub fn decode(bytes: &[u8]) -> Result<Self, GfxError> {
        // AVIF and HEIC (ISO media files) are the system's to decode on
        // macOS; elsewhere `image` decodes AVIF with dav1d.
        #[cfg(target_os = "macos")]
        if bytes.get(4..8) == Some(b"ftyp")
            && let Some((width, height, rgba)) = imageio::decode(bytes)
        {
            return Self::from_premultiplied(width, height, rgba);
        }
        let img = image::load_from_memory(bytes).map_err(|e| GfxError::Png(e.to_string()))?;
        Self::from_rgba(img.width(), img.height(), img.into_rgba8().into_raw())
    }

    /// Decodes an icon (ICO, PNG, …) no larger than `size`×`size`: an
    /// ICO's largest image, filtered down when bigger, so a 16 px tab icon
    /// does not alias.
    ///
    /// # Errors
    /// As [`Bitmap::decode`].
    pub fn decode_icon(bytes: &[u8], size: u32) -> Result<Self, GfxError> {
        let img = image::load_from_memory(bytes).map_err(|e| GfxError::Png(e.to_string()))?;
        let img =
            if img.width() > size || img.height() > size { img.resize(size, size, image::imageops::FilterType::Triangle) } else { img };
        Self::from_rgba(img.width(), img.height(), img.into_rgba8().into_raw())
    }

    /// Creates a bitmap from straight-alpha RGBA pixels.
    ///
    /// # Errors
    /// Fails if the buffer does not match the size or the size is zero.
    pub fn from_rgba(width: u32, height: u32, mut rgba: Vec<u8>) -> Result<Self, GfxError> {
        for px in rgba.as_chunks_mut::<4>().0 {
            let a = u16::from(px[3]);
            if a < 255 {
                for c in &mut px[..3] {
                    *c = u8::try_from((u16::from(*c) * a + 127) / 255).unwrap_or(255);
                }
            }
        }
        let size = tiny_skia::IntSize::from_wh(width, height).ok_or(GfxError::InvalidSize)?;
        let pixmap = tiny_skia::Pixmap::from_vec(rgba, size).ok_or(GfxError::InvalidSize)?;
        Ok(Self { pixmap, scaled: std::sync::Mutex::new(None) })
    }

    /// Creates a bitmap from premultiplied RGBA pixels (a canvas's).
    ///
    /// # Errors
    /// Fails if the buffer does not match the size or the size is zero.
    pub fn from_premultiplied(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, GfxError> {
        let size = tiny_skia::IntSize::from_wh(width, height).ok_or(GfxError::InvalidSize)?;
        let pixmap = tiny_skia::Pixmap::from_vec(rgba, size).ok_or(GfxError::InvalidSize)?;
        Ok(Self { pixmap, scaled: std::sync::Mutex::new(None) })
    }

    /// Renders an SVG document (SVG 1.1/2 as `resvg` supports it, without
    /// text) at `width`×`height` pixels: its `width`/`height`/`viewBox` are
    /// mapped onto that size as the outer `<svg>` element's viewport is.
    ///
    /// # Errors
    /// The document doesn't parse, or the size is zero.
    pub fn from_svg(svg: &str, width: u32, height: u32) -> Result<Self, GfxError> {
        let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).map_err(|_| GfxError::InvalidSize)?;
        let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or(GfxError::InvalidSize)?;
        let size = tree.size();
        #[allow(clippy::cast_precision_loss)]
        let scale = tiny_skia::Transform::from_scale(width as f32 / size.width(), height as f32 / size.height());
        resvg::render(&tree, scale, &mut pixmap.as_mut());
        Ok(Self { pixmap, scaled: std::sync::Mutex::new(None) })
    }

    /// Rasterizes an SVG image file `oversample` times its intrinsic size
    /// (at most 1024 px a side), for drawing scaled; returns the bitmap and
    /// the intrinsic size in CSS px.
    pub fn from_svg_intrinsic(svg: &[u8], oversample: f32) -> Result<(Self, f32, f32), GfxError> {
        let tree = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default()).map_err(|_| GfxError::InvalidSize)?;
        let size = tree.size();
        let (w, h) = (size.width(), size.height());
        let k = oversample.min(1024.0 / w.max(h).max(1.0));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let mut pixmap =
            tiny_skia::Pixmap::new((w * k).ceil().max(1.0) as u32, (h * k).ceil().max(1.0) as u32).ok_or(GfxError::InvalidSize)?;
        resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut pixmap.as_mut());
        Ok((Self { pixmap, scaled: std::sync::Mutex::new(None) }, w, h))
    }

    /// The pixels: premultiplied RGBA rows, top to bottom.
    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        self.pixmap.data()
    }

    /// Natural width in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.pixmap.width()
    }

    /// Natural height in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.pixmap.height()
    }
}

/// Straight-alpha RGBA image, used by the comparison harness.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// RGBA bytes, row-major.
    pub rgba: Vec<u8>,
}

impl Image {
    /// Loads a PNG.
    ///
    /// # Errors
    /// Fails on I/O or decoding errors.
    pub fn load_png(path: &Path) -> Result<Self, GfxError> {
        let bytes = std::fs::read(path).map_err(GfxError::Io)?;
        let pm = tiny_skia::Pixmap::decode_png(&bytes).map_err(|e| GfxError::Png(e.to_string()))?;
        Ok(Self { width: pm.width(), height: pm.height(), rgba: pm.take_demultiplied() })
    }

    /// Captures a canvas.
    #[must_use]
    pub fn from_canvas(c: &Canvas) -> Self {
        Self { width: c.width(), height: c.height(), rgba: c.to_rgba() }
    }

    /// Writes a PNG.
    ///
    /// # Errors
    /// Fails on I/O or encoding errors, or if the buffer size is wrong.
    pub fn save_png(&self, path: &Path) -> Result<(), GfxError> {
        let size = tiny_skia::IntSize::from_wh(self.width, self.height).ok_or(GfxError::InvalidSize)?;
        // Premultiply for tiny-skia.
        let mut data = self.rgba.clone();
        for px in data.as_chunks_mut::<4>().0 {
            let a = u16::from(px[3]);
            for c in &mut px[..3] {
                *c = u8::try_from((u16::from(*c) * a + 127) / 255).unwrap_or(255);
            }
        }
        let pm = tiny_skia::Pixmap::from_vec(data, size).ok_or(GfxError::InvalidSize)?;
        pm.save_png(path).map_err(|e| GfxError::Png(e.to_string()))
    }

    /// The pixel at `(x, y)` as `[r, g, b, a]`.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }
}

fn polyline_path(points: impl Iterator<Item = (f32, f32)>, close: bool) -> Option<tiny_skia::Path> {
    let mut pb = tiny_skia::PathBuilder::new();
    for (i, (x, y)) in points.enumerate() {
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    if close {
        pb.close();
    }
    pb.finish()
}

fn rounded_rect_path(r: RectF, radius: f32) -> Option<tiny_skia::Path> {
    let rad = radius.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    if rad <= 0.0 {
        return Some(tiny_skia::PathBuilder::from_rect(tiny_skia::Rect::from_xywh(r.x, r.y, r.w, r.h)?));
    }
    // Cubic approximation of quarter circles.
    const K: f32 = 0.552_284_8;
    let (x0, y0, x1, y1) = (r.x, r.y, r.x + r.w, r.y + r.h);
    let k = rad * K;
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(x0 + rad, y0);
    pb.line_to(x1 - rad, y0);
    pb.cubic_to(x1 - rad + k, y0, x1, y0 + rad - k, x1, y0 + rad);
    pb.line_to(x1, y1 - rad);
    pb.cubic_to(x1, y1 - rad + k, x1 - rad + k, y1, x1 - rad, y1);
    pb.line_to(x0 + rad, y1);
    pb.cubic_to(x0 + rad - k, y1, x0, y1 - rad + k, x0, y1 - rad);
    pb.line_to(x0, y0 + rad);
    pb.cubic_to(x0, y0 + rad - k, x0 + rad - k, y0, x0 + rad, y0);
    pb.close();
    pb.finish()
}

/// A tiny-skia shader for `g` in device space. Stops are normalised to
/// 0–1 (repeating gradients repeat their stop span, CSS Images 3 §3.5).
fn gradient_shader(g: &Gradient, dx: f32, dy: f32, k: f32) -> Option<tiny_skia::Shader<'static>> {
    let (first, last) = (g.stops.first()?.0, g.stops.last()?.0);
    let (lo, span) = if g.repeat && last > first { (first, last - first) } else { (0.0, 1.0) };
    let stops: Vec<tiny_skia::GradientStop> =
        g.stops.iter().map(|&(o, c)| tiny_skia::GradientStop::new(((o - lo) / span).clamp(0.0, 1.0), to_sk(c))).collect();
    let mode = if g.repeat { tiny_skia::SpreadMode::Repeat } else { tiny_skia::SpreadMode::Pad };
    let dev = |(x, y): (f32, f32)| tiny_skia::Point::from_xy((x + dx) * k, (y + dy) * k);
    match g.shape {
        GradientShape::Linear { start, end } => {
            let (s, e) = (dev(start), dev(end));
            let (vx, vy) = (e.x - s.x, e.y - s.y);
            let (s2, e2) = (
                tiny_skia::Point::from_xy(s.x + vx * lo, s.y + vy * lo),
                tiny_skia::Point::from_xy(s.x + vx * (lo + span), s.y + vy * (lo + span)),
            );
            tiny_skia::LinearGradient::new(s2, e2, stops, mode, tiny_skia::Transform::identity())
        }
        GradientShape::Radial { center, rx, ry } => {
            if rx <= 0.0 || ry <= 0.0 {
                return None;
            }
            // A unit circle at the origin, scaled to the ellipse.
            let c = dev(center);
            // A circle at the origin, scaled to the ellipse; the stop span
            // (radii lo..lo+span of the unit circle) for repeating ones.
            let t = tiny_skia::Transform::from_row(rx * k, 0.0, 0.0, ry * k, c.x, c.y);
            let o = tiny_skia::Point::zero();
            tiny_skia::RadialGradient::new(o, lo.max(0.0), o, lo + span, stops, mode, t)
        }
    }
}

#[cfg(test)]
mod svg_tests {
    use super::Bitmap;

    #[test]
    fn svg_renders_through_resvg() {
        let b = Bitmap::from_svg(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -960 960 960" width="24" height="24"><path fill="rgb(255,0,0)" d="M0 -960h960v960H0z"/></svg>"#, 48, 48).unwrap();
        assert_eq!((b.width(), b.height()), (48, 48));
        let px = b.pixmap.pixel(24, 24).unwrap();
        assert_eq!((px.red(), px.green(), px.blue(), px.alpha()), (255, 0, 0, 255));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seen on YouTube: the controls repainted over a video whose top edge
    /// rounded to the next pixel there, and the video was cut to them.
    #[test]
    fn parts_of_a_hole_a_pixel_apart_are_one() {
        let hole = |y: f32, clip| VideoHole { id: 7, frame: RectF::new(24.0, y, 1232.0, 693.0), clip };
        let mut c = Canvas::new(1800, 1290).unwrap();
        let (all, strip) = (RectF::new(0.0, 130.0, 1800.0, 1160.0), RectF::new(24.0, 894.0, 1232.0, 31.0));
        c.add_video_hole(hole(231.0, all));
        c.add_video_hole(hole(232.0, strip));
        c.add_video_hole(hole(231.0, strip));
        assert_eq!(c.take_video_holes(), vec![VideoHole { id: 7, frame: RectF::new(24.0, 231.0, 1232.0, 694.0), clip: all }]);
        // One that moved is not joined with where it was.
        c.add_video_hole(hole(231.0, all));
        c.add_video_hole(hole(191.0, strip));
        assert_eq!(c.take_video_holes(), vec![hole(191.0, strip)]);
    }

    #[test]
    fn video_holes_clear_the_frame_and_join_the_clips_of_each_pass() {
        // ADR-0034: a partial redraw draws a video once per damaged
        // rectangle; the layer must be clipped to all they cleared.
        let mut c = Canvas::new(100, 100).unwrap();
        c.clear(Color::WHITE);
        let frame = RectF::new(10.0, 10.0, 80.0, 60.0);
        assert!(!c.punch_video_hole(1, frame), "no holes unless asked for");
        c.set_video_holes(true);
        for pass in [RectF::new(0.0, 0.0, 50.0, 100.0), RectF::new(50.0, 0.0, 50.0, 100.0)] {
            c.push_clip(pass);
            assert!(c.punch_video_hole(1, frame));
            c.pop_clip();
        }
        let holes = c.take_video_holes();
        assert_eq!(holes, vec![VideoHole { id: 1, frame, clip: RectF::new(0.0, 0.0, 100.0, 100.0) }]);
        let alpha = |x: usize, y: usize| c.data()[(y * 100 + x) * 4 + 3];
        assert_eq!((alpha(20, 20), alpha(80, 60), alpha(5, 5), alpha(95, 80)), (0, 0, 255, 255), "cleared inside the frame only");
        // A rounded clip (YouTube's player): its corners keep the page.
        c.clear(Color::WHITE);
        let rounded = tiny_skia::PathBuilder::from_circle(50.0, 40.0, 30.0).unwrap();
        c.push_clip_entry(RectF::new(20.0, 10.0, 60.0, 60.0), Some(rounded));
        assert!(c.punch_video_hole(1, frame));
        c.pop_clip();
        let alpha = |x: usize, y: usize| c.data()[(y * 100 + x) * 4 + 3];
        assert_eq!((alpha(50, 40), alpha(22, 12), alpha(78, 68)), (0, 255, 255), "erased inside the circle only");
    }

    #[test]
    fn a_hole_at_a_half_pixel_is_one_frame_in_every_band() {
        // A Facebook reel at y 215.25 CSS px on a 2x screen: device 430.5.
        // The band from row 0 and the band from row 560 (a canvas of its
        // own, the frame 560 rows up) must give the same frame, or the
        // window keeps one band's part of the hole and leaves the rest of
        // the video white.
        let frame_in = |band_top: f32| {
            let mut c = Canvas::new(200, 200).unwrap();
            c.set_scale(2.0);
            c.set_video_holes(true);
            assert!(c.punch_video_hole(1, RectF::new(10.0, 215.25 - band_top / 2.0, 50.0, 300.25)));
            let mut f = c.take_video_holes()[0].frame;
            f.y += band_top;
            f
        };
        assert_eq!(frame_in(0.0), frame_in(560.0));
        assert_eq!(frame_in(0.0), RectF::new(20.0, 431.0, 100.0, 600.0));
    }

    /// FR-LAYOUT-14: AVIF (what YouTube serves its thumbnails as) decodes, with
    /// the system's decoder on macOS and dav1d elsewhere.
    #[test]
    fn avif_decodes() {
        let b = Bitmap::decode(include_bytes!("../testdata/red-blue.avif")).unwrap();
        assert_eq!((b.width(), b.height()), (16, 8));
        let at = |x: usize, y: usize| <[u8; 4]>::try_from(&b.pixels()[(y * 16 + x) * 4..][..4]).unwrap();
        let (left, right) = (at(2, 4), at(13, 4));
        assert!(left[0] > 200 && left[2] < 60 && left[3] == 255, "{left:?}");
        assert!(right[2] > 200 && right[0] < 60, "{right:?}");
        // Not an image at all, though it looks like an ISO media file.
        assert!(Bitmap::decode(b"\0\0\0\x18ftypavif nothing here").is_err());
    }

    #[test]
    fn icons_decode_and_shrink() {
        // A 64×64 PNG becomes at most 32×32; a small one keeps its size.
        let encode = |n: u32| {
            let img = image::RgbaImage::from_pixel(n, n, image::Rgba([255, 0, 0, 255]));
            let mut out = std::io::Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        let b = Bitmap::decode_icon(&encode(64), 32).unwrap();
        assert_eq!((b.width(), b.height()), (32, 32));
        let b = Bitmap::decode_icon(&encode(16), 32).unwrap();
        assert_eq!((b.width(), b.height()), (16, 16));
        let mut ico = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(48, 48, image::Rgba([0, 0, 255, 255])).write_to(&mut ico, image::ImageFormat::Ico).unwrap();
        assert_eq!(Bitmap::decode_icon(ico.get_ref(), 32).unwrap().width(), 32);
    }

    #[test]
    fn layers_composite_as_source_over() {
        // NFR-PERF-12: the hand-written blit is premultiplied source-over,
        // only inside the rectangle.
        let mut below = tiny_skia::Pixmap::new(4, 1).unwrap();
        below.fill(tiny_skia::Color::from_rgba8(0, 0, 255, 255));
        let mut layer = tiny_skia::Pixmap::new(4, 1).unwrap();
        // Opaque red, half red (premultiplied), nothing, opaque red.
        layer.data_mut().copy_from_slice(&[255, 0, 0, 255, 128, 0, 0, 128, 0, 0, 0, 0, 255, 0, 0, 255]);
        let mut half = below.clone();
        composite_over(&mut below, &layer, RectF::new(0.0, 0.0, 3.0, 1.0), 1.0);
        assert_eq!(below.data(), &[255, 0, 0, 255, 128, 0, 127, 255, 0, 0, 255, 255, 0, 0, 255, 255]);
        composite_over(&mut half, &layer, RectF::new(0.0, 0.0, 4.0, 1.0), 0.5);
        assert_eq!(&half.data()[..8], &[128, 0, 128, 255, 64, 0, 191, 255]);
        assert_eq!(&half.data()[8..12], &[0, 0, 255, 255]);
    }

    #[test]
    fn layers_are_bounded_and_reused_cleanly() {
        // Two opacity groups in a row share one pooled layer: the second
        // must not show the first's pixels, and each composites only
        // where it drew (SRS NFR-PERF-8).
        let mut c = Canvas::new(40, 20).unwrap();
        c.set_scale(2.0);
        c.clear(Color::WHITE);
        let mut dl = DisplayList::default();
        dl.push(DisplayItem::PushOpacity(0.5));
        dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, 5.0, 5.0), color: Color::rgb(0, 0, 0) });
        dl.push(DisplayItem::PopOpacity);
        dl.push(DisplayItem::PushOpacity(1.0));
        dl.push(DisplayItem::FillRect { rect: RectF::new(10.0, 0.0, 5.0, 5.0), color: Color::rgb(255, 0, 0) });
        dl.push(DisplayItem::PopOpacity);
        c.draw_display_list(&dl, FontContext::global(), 0.0, 0.0);
        let img = Image::from_canvas(&c);
        assert_eq!(img.pixel(4, 4), [128, 128, 128, 255], "first group at half opacity, once");
        assert_eq!(img.pixel(24, 4), [255, 0, 0, 255]);
        assert_eq!(img.pixel(30, 15), [255, 255, 255, 255]);
    }

    #[test]
    fn rounded_clip_cuts_corners_without_full_masks() {
        let mut c = Canvas::new(40, 40).unwrap();
        c.clear(Color::WHITE);
        let mut dl = DisplayList::default();
        dl.push(DisplayItem::PushClipRRect(RRect::new(RectF::new(0.0, 0.0, 40.0, 40.0), [(10.0, 10.0); 4])));
        // Away from the corners: drawn as is.
        dl.push(DisplayItem::FillRoundedRect { rect: RectF::new(12.0, 12.0, 16.0, 16.0), radius: 0.0, color: Color::rgb(0, 0, 255) });
        // Over a corner: cut by it.
        dl.push(DisplayItem::FillRoundedRect { rect: RectF::new(0.0, 0.0, 8.0, 8.0), radius: 0.0, color: Color::rgb(255, 0, 0) });
        dl.push(DisplayItem::PopClip);
        c.draw_display_list(&dl, FontContext::global(), 0.0, 0.0);
        let img = Image::from_canvas(&c);
        assert_eq!(img.pixel(20, 20), [0, 0, 255, 255]);
        assert_eq!(img.pixel(0, 0), [255, 255, 255, 255], "outside the rounded corner");
        assert_eq!(img.pixel(6, 6), [255, 0, 0, 255]);
    }

    #[test]
    fn damage_is_where_two_lists_draw_differently() {
        let list = |w: f32| {
            let mut dl = DisplayList::default();
            dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, 200.0, 200.0), color: Color::WHITE });
            dl.push(DisplayItem::PushOffset { dx: 10.0, dy: 20.0 });
            dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, 100.0, w, 4.0), color: Color::BLACK });
            dl.push(DisplayItem::PopOffset);
            dl.push(DisplayItem::Embed { id: 1, rect: RectF::new(100.0, 0.0, 50.0, 50.0) });
            dl
        };
        let d = damage(&list(30.0), &list(40.0), 0.0, 0.0, 50.0, (200.0, 200.0)).expect("same structure");
        // Where the bar grew (offset, scrolled, 2px of anti-aliasing) and
        // the embed (scrolled half out of view).
        assert_eq!(
            d,
            [RectF::new(38.0, 68.0, 14.0, 8.0), RectF::new(100.0, 0.0, 50.0, 0.0).intersect(&RectF::new(0.0, 0.0, 200.0, 200.0))]
                .into_iter()
                .filter(|r| !r.is_empty())
                .collect::<Vec<_>>()
        );
        // An item inserted (content a page adds as it is scrolled) is
        // repainted where it draws, inside its offset; what follows it is
        // as before.
        let mut longer = list(30.0);
        longer.items.insert(3, DisplayItem::FillRect { rect: RectF::new(0.0, 10.0, 20.0, 5.0), color: Color::BLACK });
        assert_eq!(
            damage(&list(30.0), &longer, 0.0, 0.0, 0.0, (200.0, 200.0)),
            Some(vec![RectF::new(8.0, 28.0, 24.0, 9.0), RectF::new(100.0, 0.0, 50.0, 50.0)])
        );
        // The page's background grows as content is added below the view:
        // only the strip it gained, out of view.
        let grown = |h: f32, extra: bool| {
            let mut dl = DisplayList::default();
            dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, 200.0, h), color: Color::WHITE });
            dl.push(DisplayItem::FillRect { rect: RectF::new(10.0, 10.0, 20.0, 20.0), color: Color::BLACK });
            if extra {
                dl.push(DisplayItem::FillRect { rect: RectF::new(10.0, 600.0, 20.0, 20.0), color: Color::BLACK });
            }
            dl
        };
        assert_eq!(damage(&grown(500.0, false), &grown(700.0, true), 0.0, 0.0, 0.0, (200.0, 200.0)), Some(vec![]));
        // A repaint of the damage alone gives the same pixels as a full one.
        let fonts = FontContext::global();
        let mut full = Canvas::new(200, 200).unwrap();
        full.draw_scrolled(&list(40.0), fonts, 0.0, 0.0, 50.0);
        let mut part = Canvas::new(200, 200).unwrap();
        part.draw_scrolled(&list(30.0), fonts, 0.0, 0.0, 50.0);
        for r in d {
            part.push_clip(r);
            part.draw_scrolled(&list(40.0), fonts, 0.0, 0.0, 50.0);
            part.pop_clip();
        }
        assert_eq!(full.data(), part.data());
    }

    #[test]
    fn a_flipped_group_drawn_in_bands_matches_one_drawn_whole() {
        // A row flipped upside down and a heading in it flipped back, as a
        // page does to swap two rows; and a box brought in from below the
        // band it lands in.
        let mut dl = DisplayList::default();
        dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, 200.0, 200.0), color: Color::WHITE });
        dl.push(DisplayItem::PushTransform([1.0, 0.0, 0.0, -1.0, 0.0, 198.0]));
        dl.push(DisplayItem::FillRect { rect: RectF::new(20.0, 62.0, 100.0, 30.0), color: Color::rgb(0, 0, 255) });
        dl.push(DisplayItem::PushTransform([1.0, 0.0, 0.0, -1.0, 0.0, 154.0]));
        dl.push(DisplayItem::FillRect { rect: RectF::new(20.0, 62.0, 60.0, 10.0), color: Color::rgb(255, 0, 0) });
        dl.push(DisplayItem::PopTransform);
        dl.push(DisplayItem::PopTransform);
        dl.push(DisplayItem::PushTransform([1.0, 0.0, 0.0, 1.0, 0.0, -140.0]));
        dl.push(DisplayItem::FillRect { rect: RectF::new(150.0, 150.0, 30.0, 40.0), color: Color::BLACK });
        dl.push(DisplayItem::PopTransform);
        let fonts = FontContext::global();
        let mut whole = Canvas::new(200, 200).unwrap();
        whole.draw_scrolled(&dl, fonts, 0.0, 0.0, 0.0);
        let whole = Image::from_canvas(&whole);
        assert_eq!(whole.pixel(30, 125), [0, 0, 255, 255], "the row, flipped about y 99");
        assert_eq!(whole.pixel(30, 110), [255, 0, 0, 255], "the heading, flipped twice");
        assert_eq!(whole.pixel(160, 20), [0, 0, 0, 255], "the box moved up");
        for band in 0..4u32 {
            let mut c = Canvas::new(200, 50).unwrap();
            #[allow(clippy::cast_precision_loss)]
            c.draw_scrolled(&dl, fonts, 0.0, -(band as f32) * 50.0, 0.0);
            let img = Image::from_canvas(&c);
            for y in 0..50 {
                for x in 0..200 {
                    assert_eq!(img.pixel(x, y), whole.pixel(x, band * 50 + y), "band {band} at ({x}, {y})");
                }
            }
        }
    }

    #[test]
    fn an_animated_transform_repaints_only_what_it_draws() {
        // A progress bar grown by `transform: scaleX()` as a video plays:
        // its old and new extent, not the whole frame.
        let list = |sx: f32| {
            let mut dl = DisplayList::default();
            dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, 200.0, 200.0), color: Color::WHITE });
            dl.push(DisplayItem::PushTransform([sx, 0.0, 0.0, 1.0, 20.0 * (1.0 - sx), 0.0]));
            dl.push(DisplayItem::FillRect { rect: RectF::new(20.0, 150.0, 160.0, 4.0), color: Color::BLACK });
            dl.push(DisplayItem::PopTransform);
            dl.push(DisplayItem::FillRect { rect: RectF::new(10.0, 10.0, 30.0, 30.0), color: Color::BLACK });
            dl
        };
        let d = damage(&list(0.25), &list(0.5), 0.0, 0.0, 0.0, (200.0, 200.0)).expect("an animation is no reason to repaint all");
        assert!(d.iter().all(|r| r.y >= 140.0 && r.y + r.h <= 160.0), "around the bar: {d:?}");
        let fonts = FontContext::global();
        let mut full = Canvas::new(200, 200).unwrap();
        full.draw_scrolled(&list(0.5), fonts, 0.0, 0.0, 0.0);
        let mut part = Canvas::new(200, 200).unwrap();
        part.draw_scrolled(&list(0.25), fonts, 0.0, 0.0, 0.0);
        for r in d {
            part.push_clip(r);
            part.fill_rect(RectF::new(0.0, 0.0, 200.0, 200.0), Color::WHITE);
            part.draw_scrolled(&list(0.5), fonts, 0.0, 0.0, 0.0);
            part.pop_clip();
        }
        assert_eq!(full.data(), part.data());
    }

    #[test]
    fn large_images_scale_as_the_pattern_fill_does() {
        // The fast scaler against tiny-skia's bilinear pattern, under a
        // rounded clip: within rounding.
        let mut rgba = Vec::new();
        for y in 0..90u32 {
            for x in 0..160u32 {
                rgba.extend_from_slice(&[(x * 255 / 159) as u8, (y * 255 / 89) as u8, ((x + y) % 256) as u8, 255]);
            }
        }
        let bitmap = std::sync::Arc::new(Bitmap::from_rgba(160, 90, rgba).unwrap());
        let rect = RectF::new(10.5, 20.0, 800.0, 600.0);
        let draw = |fast: bool| {
            let mut c = Canvas::new(900, 700).unwrap();
            c.clear(Color::WHITE);
            let mut dl = DisplayList::default();
            dl.push(DisplayItem::PushClipRRect(RRect::new(RectF::new(10.0, 20.0, 780.0, 500.0), [(40.0, 40.0); 4])));
            dl.push(DisplayItem::Image { rect, bitmap: std::sync::Arc::clone(&bitmap) });
            dl.push(DisplayItem::PopClip);
            if fast {
                c.draw_display_list(&dl, FontContext::global(), 0.0, 0.0);
            } else {
                // Below the fast scaler's threshold, in four clipped parts.
                for i in 0..4u8 {
                    c.push_clip(RectF::new(0.0, f32::from(i) * 175.0, 900.0, 175.0));
                    c.draw_display_list(&dl, FontContext::global(), 0.0, 0.0);
                    c.pop_clip();
                }
            }
            c
        };
        let (a, b) = (draw(true), draw(false));
        let worst = a.data().iter().zip(b.data()).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
        assert!(worst <= 3, "differs by {worst}");
    }

    #[test]
    fn fill_rect_and_clip() {
        let mut c = Canvas::new(10, 10).unwrap();
        c.clear(Color::WHITE);
        let fonts = FontContext::global();
        let mut dl = DisplayList::default();
        dl.push(DisplayItem::PushClip(RectF::new(0.0, 0.0, 5.0, 10.0)));
        dl.push(DisplayItem::FillRect { rect: RectF::new(2.0, 2.0, 6.0, 6.0), color: Color::rgb(255, 0, 0) });
        dl.push(DisplayItem::PopClip);
        c.draw_display_list(&dl, fonts, 0.0, 0.0);
        let img = Image::from_canvas(&c);
        assert_eq!(img.pixel(3, 3), [255, 0, 0, 255]);
        assert_eq!(img.pixel(6, 3), [255, 255, 255, 255], "clipped");
        assert_eq!(img.pixel(1, 1), [255, 255, 255, 255]);
    }

    /// A 2×1 PNG: opaque red, half-transparent blue.
    fn tiny_png() -> Vec<u8> {
        let img = Image { width: 2, height: 1, rgba: vec![255, 0, 0, 255, 0, 0, 255, 128] };
        let path = std::env::temp_dir().join(format!("chrominos-gfx-test-{}.png", std::process::id()));
        img.save_png(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        bytes
    }

    #[test]
    fn bitmap_decodes_and_draws_scaled() {
        let bitmap = Bitmap::decode(&tiny_png()).unwrap();
        assert_eq!((bitmap.width(), bitmap.height()), (2, 1));
        assert!(Bitmap::decode(b"not an image").is_err());
        let mut c = Canvas::new(20, 10).unwrap();
        c.clear(Color::WHITE);
        let mut dl = DisplayList::default();
        dl.push(DisplayItem::Image { rect: RectF::new(0.0, 0.0, 20.0, 10.0), bitmap: std::sync::Arc::new(bitmap) });
        c.draw_display_list(&dl, FontContext::global(), 0.0, 0.0);
        let img = Image::from_canvas(&c);
        assert_eq!(img.pixel(2, 5), [255, 0, 0, 255]);
        let blended = img.pixel(18, 5);
        assert!(blended[2] == 255 && (120..=135).contains(&blended[0]), "blue at 50% over white: {blended:?}");
    }

    #[test]
    fn fixed_items_ignore_scroll() {
        let mut c = Canvas::new(10, 10).unwrap();
        c.clear(Color::WHITE);
        let mut dl = DisplayList::default();
        dl.push(DisplayItem::PushFixed);
        dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, 10.0, 2.0), color: Color::rgb(255, 0, 0) });
        dl.push(DisplayItem::PopFixed);
        dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, 8.0, 10.0, 2.0), color: Color::rgb(0, 0, 255) });
        c.draw_scrolled(&dl, FontContext::global(), 0.0, 0.0, 5.0);
        let img = Image::from_canvas(&c);
        assert_eq!(img.pixel(5, 0), [255, 0, 0, 255], "fixed: not scrolled");
        assert_eq!(img.pixel(5, 3), [0, 0, 255, 255], "scrolled up by 5");
    }

    #[test]
    fn rrect_radii_are_constrained_and_inset() {
        let r = RRect::new(RectF::new(0.0, 0.0, 100.0, 40.0), [(100.0, 100.0); 4]);
        assert_eq!(r.radii[0], (20.0, 20.0), "scaled so opposite radii fit (40 / 200)");
        let i = RRect::new(RectF::new(0.0, 0.0, 100.0, 100.0), [(10.0, 10.0); 4]).inset([4.0, 4.0, 4.0, 15.0]);
        assert_eq!(i.rect, RectF::new(15.0, 4.0, 81.0, 92.0));
        assert_eq!(i.radii[0], (0.0, 6.0), "the left border is wider than the radius");
    }

    #[test]
    fn rounded_clip_and_transform_layers() {
        let mut c = Canvas::new(40, 40).unwrap();
        c.clear(Color::WHITE);
        let mut dl = DisplayList::default();
        dl.push(DisplayItem::PushClipRRect(RRect::new(RectF::new(0.0, 0.0, 40.0, 40.0), [(20.0, 20.0); 4])));
        dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, 40.0, 40.0), color: Color::rgb(255, 0, 0) });
        dl.push(DisplayItem::PopClip);
        c.draw_display_list(&dl, FontContext::global(), 0.0, 0.0);
        let img = Image::from_canvas(&c);
        assert_eq!(img.pixel(20, 20), [255, 0, 0, 255]);
        assert_eq!(img.pixel(1, 1), [255, 255, 255, 255], "outside the rounded corner");

        // A 10×10 square rotated 90° about (10, 10) lands at x 0..10.
        let mut c = Canvas::new(40, 40).unwrap();
        c.clear(Color::WHITE);
        let mut dl = DisplayList::default();
        dl.push(DisplayItem::PushTransform([0.0, 1.0, -1.0, 0.0, 20.0, 0.0]));
        dl.push(DisplayItem::FillRect { rect: RectF::new(10.0, 10.0, 10.0, 10.0), color: Color::rgb(0, 0, 255) });
        dl.push(DisplayItem::PopTransform);
        c.draw_display_list(&dl, FontContext::global(), 0.0, 0.0);
        let img = Image::from_canvas(&c);
        assert_eq!(img.pixel(5, 15), [0, 0, 255, 255]);
        assert_eq!(img.pixel(15, 15), [255, 255, 255, 255]);
    }

    #[test]
    fn glyphs_render_ink() {
        let fonts = FontContext::global();
        let face = fonts.select(&[chrominos_text::FamilyName::SansSerif], 400, false);
        let run = fonts.shape("H", chrominos_text::Font { face, size: 20.0 });
        let mut c = Canvas::new(30, 30).unwrap();
        c.clear(Color::WHITE);
        let glyphs = run.glyphs.iter().map(|g| PositionedGlyph { face: g.face, glyph_id: g.glyph_id, x: 5.0 + g.x, y: 22.0 }).collect();
        let mut dl = DisplayList::default();
        dl.push(DisplayItem::Glyphs { glyphs, size: 20.0, color: Color::BLACK });
        c.draw_display_list(&dl, fonts, 0.0, 0.0);
        let img = Image::from_canvas(&c);
        let dark = img.rgba.as_chunks::<4>().0.iter().filter(|p| p[0] < 128).count();
        assert!(dark > 20, "expected some ink, got {dark} dark pixels");
    }

    /// A source drawn partly above and left of the target (a scrolled image)
    /// keeps the part inside, without overflowing its offsets.
    #[test]
    fn blit_over_draws_from_a_negative_origin() {
        let mut out = tiny_skia::Pixmap::new(4, 4).unwrap();
        let mut src = tiny_skia::Pixmap::new(4, 4).unwrap();
        src.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 255));
        src.pixels_mut()[3 * 4 + 3] = tiny_skia::PremultipliedColorU8::from_rgba(0, 0, 255, 255).unwrap();
        blit_over(&mut out, -2, -2, &src, RectF::new(0.0, 0.0, 4.0, 4.0), None);
        let px = |x: usize, y: usize| <[u8; 4]>::try_from(&out.data()[(y * 4 + x) * 4..(y * 4 + x) * 4 + 4]).unwrap();
        assert_eq!(px(0, 0), [255, 0, 0, 255]);
        assert_eq!(px(1, 1), [0, 0, 255, 255], "source (3, 3) lands at (1, 1)");
        assert_eq!(px(2, 2), [0, 0, 0, 0], "outside the source stays clear");
    }

    #[test]
    fn snapping() {
        assert_eq!(RectF::new(0.4, 0.6, 10.2, 10.0).snapped(), RectF::new(0.0, 1.0, 11.0, 10.0));
    }
}

/// The bounding box `[x, y, width, height]` of the geometry of an SVG
/// document, strokes left out; `None` when it has none.
#[must_use]
pub fn svg_bounds(svg: &str) -> Option<[f32; 4]> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok()?;
    let b = tree.root().bounding_box()?;
    Some([b.x(), b.y(), b.width(), b.height()])
}
