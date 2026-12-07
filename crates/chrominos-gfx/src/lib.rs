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

mod glyph_cache;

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
    fn to_device(self, dx: f32, dy: f32, k: f32) -> Self {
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
    rect: RectF,
    shape: Option<tiny_skia::Path>,
}

/// What a pushed offscreen layer is composited with.
enum LayerKind {
    Opacity(f32),
    /// Device-space matrix, and the clip stack outside the layer.
    Transform(tiny_skia::Transform, Vec<ClipEntry>),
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
    layers: Vec<(tiny_skia::Pixmap, LayerKind)>,
    /// Device scale factor: CSS px → device px (2.0 on Retina displays).
    scale: f32,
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
        Ok(Self { pixmap, clip_stack: Vec::new(), layers: Vec::new(), scale: 1.0 })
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

    fn clip_mask(&self) -> Option<tiny_skia::Mask> {
        let clip = self.clip_stack.last()?.rect;
        let mut mask = tiny_skia::Mask::new(self.width(), self.height())?;
        let path = tiny_skia::PathBuilder::from_rect(tiny_skia::Rect::from_xywh(clip.x, clip.y, clip.w.max(0.01), clip.h.max(0.01))?);
        mask.fill_path(&path, tiny_skia::FillRule::Winding, false, tiny_skia::Transform::identity());
        for shape in self.clip_stack.iter().filter_map(|c| c.shape.as_ref()) {
            mask.intersect_path(shape, tiny_skia::FillRule::Winding, true, tiny_skia::Transform::identity());
        }
        Some(mask)
    }

    /// Pushes a clip entry intersected with the current one.
    fn push_clip_entry(&mut self, rect: RectF, shape: Option<tiny_skia::Path>) {
        let r = rect.intersect(&self.clip());
        self.clip_stack.push(ClipEntry { rect: r, shape });
    }

    /// Fills `path`, additionally limited to the polygon `wedge`.
    fn fill_path_in(&mut self, path: &tiny_skia::Path, rule: tiny_skia::FillRule, color: Color, wedge: Option<&tiny_skia::Path>) {
        let mut mask = self.clip_mask();
        if let Some(w) = wedge {
            let m = mask.get_or_insert_with(|| {
                let mut m = tiny_skia::Mask::new(self.width(), self.height()).expect("canvas has a non-zero size");
                m.data_mut().fill(255);
                m
            });
            m.intersect_path(w, tiny_skia::FillRule::Winding, true, tiny_skia::Transform::identity());
        }
        self.pixmap.fill_path(path, &Self::paint(color), rule, tiny_skia::Transform::identity(), mask.as_ref());
    }

    fn fill_gradient(&mut self, path: &tiny_skia::Path, g: &Gradient, dx: f32, dy: f32, k: f32) {
        let Some(shader) = gradient_shader(g, dx, dy, k) else {
            // Degenerate geometry: CSS paints the last stop's colour.
            if let Some(&(_, c)) = g.stops.last() {
                self.fill_path(path, c);
            }
            return;
        };
        let mask = self.clip_mask();
        let paint = tiny_skia::Paint { shader, anti_alias: true, ..Default::default() };
        self.pixmap.fill_path(path, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), mask.as_ref());
    }

    fn fill_path(&mut self, path: &tiny_skia::Path, color: Color) {
        let mask = self.clip_mask();
        self.pixmap.fill_path(path, &Self::paint(color), tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), mask.as_ref());
    }

    fn stroke_path(&mut self, path: &tiny_skia::Path, width: f32, color: Color) {
        let mask = self.clip_mask();
        let stroke =
            tiny_skia::Stroke { width, line_cap: tiny_skia::LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Default::default() };
        self.pixmap.stroke_path(path, &Self::paint(color), &stroke, tiny_skia::Transform::identity(), mask.as_ref());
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
        let depth = self.clip_stack.len();
        let mut fixed = 0u32;
        let mut offsets: Vec<(f32, f32)> = Vec::new();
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
                    let (w, h) = (self.width() as f32 / self.scale - dx, self.height() as f32 / self.scale - dy);
                    let (sx, sy) = c.offset(RectF::new(0.0, scroll_y, w, h));
                    offsets.push((sx, sy));
                    ox += sx;
                    oy += sy;
                }
                DisplayItem::PushOpacity(alpha) => self.push_layer(LayerKind::Opacity(*alpha)),
                DisplayItem::PopOpacity | DisplayItem::PopTransform => self.pop_layer(),
                DisplayItem::PushTransform(m) => {
                    // Content is drawn untransformed at device position
                    // k·(p + d); composite it with k·(M·(q/k − d) + d).
                    let (k, ex, ey) = (self.scale, dx + ox, oy + if fixed > 0 { dy } else { dy - scroll_y });
                    let [a, b, c, d, e, f] = *m;
                    let t = tiny_skia::Transform::from_row(a, b, c, d, k * (e - a * ex - c * ey + ex), k * (f - b * ex - d * ey + ey));
                    let outer = std::mem::take(&mut self.clip_stack);
                    self.push_layer(LayerKind::Transform(t, outer));
                }
                _ => self.draw_item(item, fonts, dx + ox, oy + if fixed > 0 { dy } else { dy - scroll_y }),
            }
        }
        while !self.layers.is_empty() {
            self.pop_layer();
        }
        self.clip_stack.truncate(depth);
    }

    /// Starts an offscreen layer: drawing continues into a transparent
    /// pixmap.
    fn push_layer(&mut self, kind: LayerKind) {
        let Some(layer) = tiny_skia::Pixmap::new(self.pixmap.width(), self.pixmap.height()) else { return };
        let below = std::mem::replace(&mut self.pixmap, layer);
        self.layers.push((below, kind));
    }

    /// Composites the current layer onto the pixmap below it.
    fn pop_layer(&mut self) {
        let Some((below, kind)) = self.layers.pop() else { return };
        let layer = std::mem::replace(&mut self.pixmap, below);
        match kind {
            LayerKind::Opacity(alpha) => {
                let paint = tiny_skia::PixmapPaint { opacity: alpha, ..tiny_skia::PixmapPaint::default() };
                self.pixmap.draw_pixmap(0, 0, layer.as_ref(), &paint, tiny_skia::Transform::identity(), None);
            }
            LayerKind::Transform(t, outer) => {
                self.clip_stack = outer;
                let mask = self.clip_mask();
                let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..tiny_skia::PixmapPaint::default() };
                self.pixmap.draw_pixmap(0, 0, layer.as_ref(), &paint, t, mask.as_ref());
            }
        }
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
                self.push_clip_entry(d.rect, shape);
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
            DisplayItem::PushFixed
            | DisplayItem::PopFixed
            | DisplayItem::PushOffset { .. }
            | DisplayItem::PopOffset
            | DisplayItem::PushSticky(_)
            | DisplayItem::PushOpacity(_)
            | DisplayItem::PopOpacity
            | DisplayItem::PushTransform(_)
            | DisplayItem::PopTransform => {}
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
        let mask = self.clip_mask();
        if let Some(r) = tiny_skia::Rect::from_xywh(dst.x, dst.y, dst.w, dst.h) {
            self.pixmap.fill_rect(r, &paint, tiny_skia::Transform::identity(), mask.as_ref());
        }
    }

    /// Straight-alpha RGBA pixels, row-major.
    #[must_use]
    pub fn to_rgba(&self) -> Vec<u8> {
        self.pixmap.clone().take_demultiplied()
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

impl Bitmap {
    /// Decodes an encoded image, sniffing the format from its bytes.
    ///
    /// # Errors
    /// Fails for unsupported formats, corrupt data, or zero-sized images.
    pub fn decode(bytes: &[u8]) -> Result<Self, GfxError> {
        let img = image::load_from_memory(bytes).map_err(|e| GfxError::Png(e.to_string()))?;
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
        Ok(Self { pixmap })
    }

    /// Creates a bitmap from premultiplied RGBA pixels (a canvas's).
    ///
    /// # Errors
    /// Fails if the buffer does not match the size or the size is zero.
    pub fn from_premultiplied(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, GfxError> {
        let size = tiny_skia::IntSize::from_wh(width, height).ok_or(GfxError::InvalidSize)?;
        let pixmap = tiny_skia::Pixmap::from_vec(rgba, size).ok_or(GfxError::InvalidSize)?;
        Ok(Self { pixmap })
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
mod tests {
    use super::*;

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

    #[test]
    fn snapping() {
        assert_eq!(RectF::new(0.4, 0.6, 10.2, 10.0).snapped(), RectF::new(0.0, 1.0, 11.0, 10.0));
    }
}
