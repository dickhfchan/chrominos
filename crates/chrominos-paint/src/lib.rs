//! # chrominos-paint
//!
//! The paint phase: walks the [fragment tree](chrominos_layout::fragment)
//! and records a [`DisplayList`]. Counterpart of Blink's `core/paint`
//! (`BoxPainter`, `TextFragmentPainter`, `BoxBorderPainter`).
//!
//! Implemented painting rules:
//! * Canvas background propagation from the root element, or from `<body>`
//!   when the root's background is transparent (CSS Backgrounds 3 §2.11.2).
//! * Backgrounds and borders on pixel-snapped border boxes (Blink's
//!   `PixelSnappedIntRect`). `inset`/`outset`/`groove`/`ridge` use Blink's
//!   `Color::Dark()` / `Color::Light()` shading; `dashed`/`dotted`/`double`
//!   are drawn solid for now.
//! * Text glyph runs, and underline / overline / line-through decorations.
//! * `visibility: hidden`.
//!
//! Paint order follows CSS 2 Appendix E (Blink's `PaintLayerPainter` +
//! `BoxPainter` phases), per stacking context:
//!
//! 1. the context root's background and borders;
//! 2. positioned descendants with negative `z-index`;
//! 3. backgrounds of in-flow block descendants;
//! 4. floats, each painted atomically;
//! 5. inline content: inline box backgrounds, text, markers, atomic inlines;
//! 6. positioned descendants with `z-index: auto` or `0` in tree order,
//!    then positive `z-index`.
//!
//! A positioned box with `z-index: auto` does not form a stacking context:
//! its own positioned descendants join its parent's list. `position: fixed`
//! content is wrapped in `PushFixed`/`PopFixed` so it does not scroll.
//!
//! Boxes with `overflow` other than `visible` clip their contents to the
//! padding box, in every phase, and scroll containers translate them by
//! their scroll offset (`PushOffset`). Positioned descendants painted from
//! a stacking context's layer list re-apply the clips of the ancestors
//! between them and the context root that are in their containing-block
//! chain (CSS Overflow 3 §3: an `absolute` box escapes clips of ancestors
//! below its containing block; a `fixed` one escapes all).

mod background;
mod border;
mod broken_icon;
mod control;

pub use broken_icon::broken_image_icon;

use chrominos_css::Rgba;
use chrominos_css::properties::{BorderStyle, Display, Visibility};
use chrominos_dom::NodeId;
use chrominos_gfx::{Bitmap, Color, DisplayItem, DisplayList, PositionedGlyph, RRect, RectF, StickyConstraint};
use chrominos_layout::{BoxFragment, BoxKind, Fragment, LayoutResult, MarkerFragment, MarkerShape, TextFragment};
use chrominos_style::BgBox;
use chrominos_style::Position;
use std::collections::HashMap;
use std::sync::Arc;

/// A decoded CSS image (`url()` in `background-image`, `mask-image`).
#[derive(Clone, Debug)]
pub struct CssImage {
    /// The pixels (an SVG is rasterized larger than its intrinsic size).
    pub bitmap: Arc<Bitmap>,
    /// Intrinsic width in CSS px (`0` when it has none).
    pub width: f32,
    /// Intrinsic height in CSS px.
    pub height: f32,
}

/// Decoded CSS images by URL, as written in the computed style.
pub type CssImages = HashMap<Arc<str>, CssImage>;

/// The key of `url`'s image as a mask in [`CssImages`]: a mask image is
/// fetched with a CORS check (CSS Masking 1 §7.1, `mode: cors`), so it is
/// kept apart from the same URL used as a background, which has none.
#[must_use]
pub fn mask_key(url: &str) -> String {
    format!("mask\u{0}{url}")
}

fn color(c: Rgba) -> Color {
    Color::rgba(c.r, c.g, c.b, c.a)
}

/// Marks painted under parts of text runs (find in page): for a run
/// ([`TextMarks::key`]), `(start x, end x, colour)` relative to the
/// fragment's origin, drawn from the ascent to the descent.
#[derive(Clone, Debug, Default)]
pub struct TextMarks(HashMap<MarkKey, Vec<(f32, f32, Color)>>);

/// Identifies a text fragment within one layout ([`TextMarks::key`]).
pub type MarkKey = (usize, u32, u32);

impl TextMarks {
    /// The key of a text fragment: its shaped run's address (shared by
    /// fragments of the same text, as shaping is cached) and its origin.
    #[must_use]
    pub fn key(run: &Arc<chrominos_text::ShapedRun>, origin: (f32, f32)) -> MarkKey {
        (Arc::as_ptr(run) as usize, origin.0.to_bits(), origin.1.to_bits())
    }

    /// The marks of fragment `key`, to add to.
    pub fn entry(&mut self, key: MarkKey) -> std::collections::hash_map::Entry<'_, MarkKey, Vec<(f32, f32, Color)>> {
        self.0.entry(key)
    }

    fn of(&self, t: &TextFragment) -> &[(f32, f32, Color)] {
        self.0.get(&Self::key(&t.run, t.origin)).map_or(&[], Vec::as_slice)
    }
}

thread_local! {
    static PRINT_ECONOMY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Painting on this thread is for print without "Background graphics"
/// (Chrome's default, `print-color-adjust: economy`): until turned off,
/// boxes' background colours paint white, their background images not
/// at all, and text too light for white paper is darkened, as Blink's
/// `ShouldForceWhiteBackgroundForPrintEconomy` and
/// `TextColorForWhiteBackground` do (ADR-0049).
pub fn set_print_economy(on: bool) {
    PRINT_ECONOMY.with(|p| p.set(on));
}

fn print_economy() -> bool {
    PRINT_ECONOMY.with(std::cell::Cell::get)
}

/// Blink's `TextColorForWhiteBackground`: a colour within 255 (as the
/// root of the summed squared channel differences) of white is darkened
/// (`Color::Dark`: white to #ababab, others scaled by (v − ⅓) / v of
/// their brightest channel).
#[must_use]
pub fn text_color_for_white_background(c: Rgba) -> Rgba {
    let d = |v: u8| i32::from(255 - v).pow(2);
    if d(c.r) + d(c.g) + d(c.b) > 65025 {
        return c;
    }
    if (c.r, c.g, c.b) == (255, 255, 255) {
        return Rgba { r: 0xab, g: 0xab, b: 0xab, a: c.a };
    }
    let (r, g, b) = (f32::from(c.r) / 255.0, f32::from(c.g) / 255.0, f32::from(c.b) / 255.0);
    let v = r.max(g).max(b);
    let k = if v == 0.0 { 0.0 } else { ((v - 0.33) / v).max(0.0) };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let ch = |x: f32| (x * k * 255.0).round().clamp(0.0, 255.0) as u8;
    Rgba { r: ch(r), g: ch(g), b: ch(b), a: c.a }
}

/// Builds the display list for a laid-out document.
///
/// `body` identifies the `<body>` element for background propagation;
/// `marks` are painted under the text they name (find in page).
#[must_use]
pub fn paint_document(
    layout: &LayoutResult,
    body: Option<NodeId>,
    images: &HashMap<NodeId, Arc<Bitmap>>,
    css_images: &CssImages,
    scroll: &HashMap<NodeId, (f32, f32)>,
    marks: &TextMarks,
) -> DisplayList {
    let mut dl = DisplayList::default();
    let doc_rect = RectF::new(0.0, 0.0, layout.document_width, layout.document_height);
    // The base background (Chromium's default white page).
    dl.push(DisplayItem::FillRect { rect: doc_rect, color: Color::WHITE });

    let Some(root) = &layout.root else { return dl };
    let body_frag = root.children.iter().find_map(|c| match c {
        Fragment::Box(b) if b.node.is_some() && b.node == body => Some(b),
        _ => None,
    });

    let mut skip_background: Option<NodeId> = None;
    let canvas_bg = if !root.style.background_color.is_transparent() {
        skip_background = root.node;
        root.style.background_color
    } else if let Some(b) = body_frag.filter(|b| !b.style.background_color.is_transparent()) {
        skip_background = b.node;
        b.style.background_color
    } else {
        Rgba::TRANSPARENT
    };
    if !canvas_bg.is_transparent() && !print_economy() {
        dl.push(DisplayItem::FillRect { rect: doc_rect, color: color(canvas_bg) });
    }

    let icon = broken_image_icon();
    let broken_images = images.values().any(|b| Arc::ptr_eq(b, &icon));
    let mut painter = Painter { dl, skip_background, images, css_images, scroll, transform_depth: 0, broken_images, marks };
    let translucent = root.style.opacity < 1.0;
    if translucent {
        painter.dl.push(DisplayItem::PushOpacity(root.style.opacity));
    }
    painter.paint_stacking_context(root);
    if translucent {
        painter.dl.push(DisplayItem::PopOpacity);
    }
    painter.dl
}

/// Whether a box is painted from its stacking context's layer list rather
/// than in normal-flow order (hit testing uses the same split).
#[must_use]
pub fn is_layer(b: &BoxFragment) -> bool {
    // Non-positioned stacking contexts (`opacity` < 1) paint with the
    // `z-index: 0` layers (CSS Color 4 §3.2).
    b.style.is_positioned() || b.style.creates_stacking_context()
}

fn is_float(b: &BoxFragment) -> bool {
    b.style.is_floating() && !is_layer(b)
}

fn child_boxes(f: &BoxFragment) -> impl Iterator<Item = &BoxFragment> {
    f.children.iter().filter_map(|c| match c {
        Fragment::Box(b) => Some(b),
        _ => None,
    })
}

/// A clipping ancestor between a stacking context root and a layer, and
/// whether its clip applies to `absolute` descendants (it does once a
/// positioned box, i.e. a possible containing block, is at or below it).
type ClipEntry<'f> = (&'f BoxFragment, bool);

/// A positioned descendant with the ancestor clips that apply to it.
struct Layer<'f> {
    b: &'f BoxFragment,
    clips: Vec<&'f BoxFragment>,
    /// For `position: sticky`: the parent's content box and the nearest
    /// scroll container between the layer and its stacking context root
    /// (`None` = the viewport).
    sticky: Option<(RectF, Option<&'f BoxFragment>)>,
}

/// What a `position: sticky` box `b` needs for its offset, within
/// `limit` ([`sticky_limit`] of its parent).
#[must_use]
pub fn sticky_constraint(b: &BoxFragment, limit: RectF) -> StickyConstraint {
    let s = &b.style;
    let bb = b.border_box;
    StickyConstraint {
        rect: RectF::new(bb.x, bb.y, bb.width, bb.height),
        limit,
        // Percentages are resolved against a zero basis (treated as 0px)
        // for now.
        inset: s.inset.map(|i| i.resolve(0.0)),
        margin: s.margin.map(|m| m.resolve(0.0).unwrap_or(0.0)),
    }
}

/// The sticky view rectangle of the scroll container `sc` scrolled by
/// `scroll`: its scrollport deflated by its padding.
#[must_use]
pub fn sticky_view(sc: &BoxFragment, scroll: (f32, f32)) -> RectF {
    let pb = content_box(sc);
    RectF::new(pb.x + scroll.0, pb.y + scroll.1, pb.w, pb.h)
}

/// How far the sticky box `b`, a child of `parent`, is moved from its
/// place: against `scroller` (the nearest scroll container, with its
/// scroll offset) or else the viewport `view` (in document coordinates),
/// as it is drawn. Hit testing and scripts' geometry use it.
#[must_use]
pub fn sticky_offset(b: &BoxFragment, parent: &BoxFragment, scroller: Option<(&BoxFragment, (f32, f32))>, view: RectF) -> (f32, f32) {
    let c = sticky_constraint(b, sticky_limit(parent));
    c.offset(scroller.map_or(view, |(sc, s)| sticky_view(sc, s)))
}

/// The rectangle a sticky child of `f` stays within: `f`'s content box,
/// or for a scroll container its whole scrollable content (Blink uses the
/// scroll container's overflow rect).
#[must_use]
pub fn sticky_limit(f: &BoxFragment) -> RectF {
    let mut r = content_box(f);
    if f.style.is_scroll_container() {
        let bottom = child_boxes(f).filter(|c| !c.style.is_out_of_flow()).map(|c| c.border_box.bottom()).fold(r.y + r.h, f32::max);
        let right = child_boxes(f).filter(|c| !c.style.is_out_of_flow()).map(|c| c.border_box.right()).fold(r.x + r.w, f32::max);
        r.h = bottom - r.y;
        r.w = right - r.x;
    }
    r
}

/// The border box as a rounded rectangle, if the box has rounded corners
/// (percentages: horizontal radii of the width, vertical of the height).
fn border_rrect(f: &BoxFragment) -> Option<RRect> {
    let s = &f.style;
    if !s.has_border_radius() || matches!(f.kind, BoxKind::InlineBox { .. }) {
        return None;
    }
    let bb = f.border_box;
    let rect = RectF::new(bb.x, bb.y, bb.width, bb.height).snapped();
    Some(RRect::new(rect, s.border_radius.map(|(h, v)| (h.resolve(rect.w), v.resolve(rect.h)))))
}

/// The border box of a table's grid when the table has captions: its box
/// without them. `None` for other boxes and tables without captions.
fn table_grid_box(f: &BoxFragment) -> Option<chrominos_layout::Rect> {
    use chrominos_css::properties::Display;
    if !matches!(f.style.display, Display::Table | Display::InlineTable) {
        return None;
    }
    let bb = f.border_box;
    let (mut top, mut bottom) = (bb.y, bb.bottom());
    let mut found = false;
    for c in &f.children {
        let Fragment::Box(c) = c else { continue };
        if c.style.display != Display::TableCaption {
            continue;
        }
        found = true;
        let margin = |i: usize| c.style.margin[i].resolve(bb.width).unwrap_or(0.0);
        if c.style.caption_bottom {
            bottom = bottom.min(c.border_box.y - margin(0));
        } else {
            top = top.max(c.border_box.bottom() + margin(2));
        }
    }
    found.then(|| chrominos_layout::Rect::new(bb.x, top, bb.width, (bottom - top).max(0.0)))
}

/// The affine matrix `[a, b, c, d, e, f]` of a box's `transform` in
/// document coordinates, around its `transform-origin` (CSS Transforms 1
/// §6: `T(origin) · F1 · … · Fn · T(−origin)`).
///
/// 3-D functions are composed in 4×4 and the result flattened onto the
/// page (Transforms 2 §6: a box without `transform-style: preserve-3d`
/// draws into its parent's plane): z is dropped, and a perspective
/// divide is taken as the affine map that sends the border box's top-left,
/// top-right and bottom-left corners where the full matrix sends them.
#[must_use]
pub fn transform_matrix(f: &BoxFragment) -> [f32; 6] {
    use chrominos_style::{IDENTITY4, mat4_mul, transform_matrix4};
    let s = &f.style;
    let bb = f.border_box;
    let (w, h) = (bb.width, bb.height);
    let (ox, oy) = (bb.x + s.transform_origin.0.resolve(w), bb.y + s.transform_origin.1.resolve(h));
    let shift = |x: f32, y: f32| {
        let mut m = IDENTITY4;
        m[12] = x;
        m[13] = y;
        m
    };
    let m = mat4_mul(&mat4_mul(&shift(ox, oy), &transform_matrix4(&s.transform, w, h)), &shift(-ox, -oy));
    flatten(&m, bb.x, bb.y, w, h)
}

/// An affine approximation of `m` around the box at (`x`, `y`), `w` × `h`:
/// exact when `m` has no perspective.
fn flatten(m: &chrominos_style::Matrix4, x: f32, y: f32, w: f32, h: f32) -> [f32; 6] {
    if m[3] == 0.0 && m[7] == 0.0 && m[15] == 1.0 {
        return [m[0], m[1], m[4], m[5], m[12], m[13]];
    }
    let project = |px: f32, py: f32| {
        let pw = m[3] * px + m[7] * py + m[15];
        let pw = if pw.abs() < 1e-6 { 1e-6_f32.copysign(pw) } else { pw };
        ((m[0] * px + m[4] * py + m[12]) / pw, (m[1] * px + m[5] * py + m[13]) / pw)
    };
    let (w, h) = (w.max(1.0), h.max(1.0));
    let p0 = project(x, y);
    let px = project(x + w, y);
    let py = project(x, y + h);
    let (a, b) = ((px.0 - p0.0) / w, (px.1 - p0.1) / w);
    let (c, d) = ((py.0 - p0.0) / h, (py.1 - p0.1) / h);
    [a, b, c, d, p0.0 - a * x - c * y, p0.1 - b * x - d * y]
}

/// The content box of a fragment (percentage padding approximated as 0;
/// the fragment does not record its containing block's width).
fn content_box(f: &BoxFragment) -> RectF {
    let s = &f.style;
    let bb = f.border_box;
    let pad = |i: usize| s.padding[i].resolve(0.0);
    let l = s.border_width[3] + pad(3);
    let t = s.border_width[0] + pad(0);
    let r = s.border_width[1] + pad(1);
    let b = s.border_width[2] + pad(2);
    RectF::new(bb.x + l, bb.y + t, (bb.width - l - r).max(0.0), (bb.height - t - b).max(0.0))
}

/// The rectangle a box and everything inside it are clipped to by
/// `clip` (an absolutely positioned box, CSS 2 §11.1.2: offsets from its
/// border box's top-left corner, `auto` sides at the border edges) and by
/// `clip-path: inset()` (CSS Masking 1 §5.1: insets from the border box's
/// edges, percentages of its width and height); both: where they overlap.
pub fn css_clip(f: &BoxFragment) -> Option<RectF> {
    let bb = f.border_box;
    let legacy = f.style.clip.filter(|_| matches!(f.style.position, Position::Absolute | Position::Fixed)).map(|c| {
        let (top, right, bottom, left) = (c[0].unwrap_or(0.0), c[1].unwrap_or(bb.width), c[2].unwrap_or(bb.height), c[3].unwrap_or(0.0));
        RectF::new(bb.x + left, bb.y + top, (right - left).max(0.0), (bottom - top).max(0.0))
    });
    let inset = f.style.clip_path.map(|i| {
        let (top, right, bottom, left) = (i[0].resolve(bb.height), i[1].resolve(bb.width), i[2].resolve(bb.height), i[3].resolve(bb.width));
        RectF::new(bb.x + left, bb.y + top, (bb.width - left - right).max(0.0), (bb.height - top - bottom).max(0.0))
    });
    match (legacy, inset) {
        (Some(a), Some(b)) => Some(a.intersect(&b)),
        (a, b) => a.or(b),
    }
}

/// Positioned descendants belonging to the stacking context of `f`, in tree
/// order.
fn collect_layers<'f>(f: &'f BoxFragment, chain: &[ClipEntry<'f>], out: &mut Vec<Layer<'f>>) {
    for b in child_boxes(f) {
        let mut inner: Vec<ClipEntry<'f>> = chain.to_vec();
        if is_layer(b) {
            let clips = match b.style.position {
                Position::Fixed => Vec::new(),
                Position::Absolute => chain.iter().filter(|e| e.1).map(|e| e.0).collect(),
                _ => chain.iter().map(|e| e.0).collect(),
            };
            let sticky = (b.style.position == Position::Sticky)
                .then(|| (sticky_limit(f), chain.iter().rev().map(|e| e.0).find(|c| c.style.is_scroll_container())));
            out.push(Layer { b, clips, sticky });
            if b.style.creates_stacking_context() {
                continue;
            }
            if b.style.is_positioned() {
                // `b` is a containing block for its absolute descendants.
                for e in &mut inner {
                    e.1 = true;
                }
            }
        }
        if b.style.clips_overflow() || css_clip(b).is_some() {
            inner.push((b, is_layer(b)));
        }
        collect_layers(b, &inner, out);
    }
}

struct Painter<'i> {
    dl: DisplayList,
    skip_background: Option<NodeId>,
    images: &'i HashMap<NodeId, Arc<Bitmap>>,
    css_images: &'i CssImages,
    scroll: &'i HashMap<NodeId, (f32, f32)>,
    marks: &'i TextMarks,
    /// Transformed stacking contexts being painted (fixed boxes inside one
    /// are positioned against it and scroll with it).
    transform_depth: u32,
    /// Whether the images that did not load are known (after the load,
    /// not while it runs): their icons are drawn.
    broken_images: bool,
}

impl Painter<'_> {
    /// Paints `f` and everything in its stacking context.
    fn paint_stacking_context(&mut self, f: &BoxFragment) {
        let mut layers = Vec::new();
        collect_layers(f, &[], &mut layers);
        // Stable: equal z-index keeps tree order; `auto` sorts as 0.
        layers.sort_by_key(|l| l.b.style.used_z_index().unwrap_or(0));
        let split = layers.partition_point(|l| l.b.style.used_z_index().unwrap_or(0) < 0);
        self.paint_own_background(f);
        for l in &layers[..split] {
            self.paint_layer_clipped(f, l);
        }
        self.with_contents(f, |p| p.paint_flow(f));
        for l in &layers[split..] {
            self.paint_layer_clipped(f, l);
        }
    }

    /// Paints a layer inside the clips (and scroll offsets) that apply to
    /// it: the context root's own (a positioned box, so it applies to all
    /// but `fixed` layers), then those recorded on the layer.
    fn paint_layer_clipped(&mut self, root: &BoxFragment, l: &Layer<'_>) {
        let mut pushed = Vec::new();
        if l.b.style.position != Position::Fixed || self.transform_depth > 0 {
            pushed.push(self.enter_contents(root));
        }
        for c in &l.clips {
            pushed.push(self.enter_contents(c));
        }
        let sticky = l.sticky.map(|s| self.push_sticky(l.b, s));
        self.paint_layer(l.b);
        if sticky.is_some() {
            self.dl.push(DisplayItem::PopOffset);
        }
        for n in pushed.into_iter().rev() {
            self.leave_contents(n);
        }
    }

    /// Emits the offset of a sticky box: computed now against a scroll
    /// container's scrollport, or at raster time against the viewport.
    fn push_sticky(&mut self, b: &BoxFragment, (limit, scroller): (RectF, Option<&BoxFragment>)) {
        let constraint = sticky_constraint(b, limit);
        match scroller {
            Some(sc) => {
                let (sx, sy) = sc.node.and_then(|n| self.scroll.get(&n)).copied().unwrap_or((0.0, 0.0));
                let (dx, dy) = constraint.offset(sticky_view(sc, (sx, sy)));
                self.dl.push(DisplayItem::PushOffset { dx, dy });
            }
            None => self.dl.push(DisplayItem::PushSticky(constraint)),
        }
    }

    /// Clips to `f`'s `clip` rectangle and to its padding box (on the axes
    /// that clip) and applies its scroll offset, if `f` clips overflow.
    /// Returns the clips pushed and whether an offset was.
    fn enter_contents(&mut self, f: &BoxFragment) -> (u8, bool) {
        let s = &f.style;
        let css = css_clip(f);
        if let Some(r) = css {
            self.dl.push(DisplayItem::PushClip(r));
        }
        let css = u8::from(css.is_some());
        if !s.clips_overflow() {
            return (css, false);
        }
        let bb = &f.border_box;
        let w = |i: usize| s.border_width[i].round();
        const HUGE: f32 = 1.0e7;
        let (x, width) = if s.overflow_x.clips() { (bb.x + w(3), bb.width - w(1) - w(3)) } else { (-HUGE, 2.0 * HUGE) };
        let (y, height) = if s.overflow_y.clips() { (bb.y + w(0), bb.height - w(0) - w(2)) } else { (-HUGE, 2.0 * HUGE) };
        match border_rrect(f) {
            // Rounded corners clip to the inner border edge (CSS
            // Backgrounds 3 §5.3).
            Some(rr) if s.overflow_x.clips() && s.overflow_y.clips() => {
                self.dl.push(DisplayItem::PushClipRRect(rr.inset([w(0), w(1), w(2), w(3)])));
            }
            _ => self.dl.push(DisplayItem::PushClip(RectF::new(x, y, width.max(0.0), height.max(0.0)))),
        }
        let offset = f.node.and_then(|n| self.scroll.get(&n)).copied().filter(|&(sx, sy)| sx != 0.0 || sy != 0.0);
        if let Some((sx, sy)) = offset {
            self.dl.push(DisplayItem::PushOffset { dx: -sx, dy: -sy });
        }
        (css + 1, offset.is_some())
    }

    fn leave_contents(&mut self, (clips, offset): (u8, bool)) {
        if offset {
            self.dl.push(DisplayItem::PopOffset);
        }
        for _ in 0..clips {
            self.dl.push(DisplayItem::PopClip);
        }
    }

    /// Runs `paint` for the contents of `f`, clipped and scrolled.
    fn with_contents(&mut self, f: &BoxFragment, paint: impl FnOnce(&mut Self)) {
        let pushed = self.enter_contents(f);
        paint(self);
        self.leave_contents(pushed);
    }

    /// Paints a positioned box (from its stacking context's layer list).
    fn paint_layer(&mut self, f: &BoxFragment) {
        // Inside a transformed ancestor, `fixed` boxes scroll with it.
        let fixed = f.style.position == Position::Fixed && self.transform_depth == 0;
        let translucent = f.style.opacity < 1.0;
        if fixed {
            self.dl.push(DisplayItem::PushFixed);
        }
        // Pure translations become exact offsets (crisp text); other
        // transforms composite an offscreen layer through the matrix.
        let transform = f.style.has_transform().then(|| transform_matrix(f));
        let translate_only = transform.is_some_and(|m| m[0] == 1.0 && m[1] == 0.0 && m[2] == 0.0 && m[3] == 1.0);
        match transform {
            Some(m) if translate_only => self.dl.push(DisplayItem::PushOffset { dx: m[4], dy: m[5] }),
            Some(m) => self.dl.push(DisplayItem::PushTransform(m)),
            None => {}
        }
        if transform.is_some() {
            self.transform_depth += 1;
        }
        if translucent {
            self.dl.push(DisplayItem::PushOpacity(f.style.opacity));
        }
        let mask = background::mask_layers(f, self.css_images);
        if let Some(layers) = &mask {
            self.dl.push(DisplayItem::PushMask(Arc::from(layers.as_slice())));
        }
        // `clip` covers the box's own background and border too.
        let clip = css_clip(f);
        if let Some(r) = clip {
            self.dl.push(DisplayItem::PushClip(r));
        }
        if f.style.creates_stacking_context() {
            self.paint_stacking_context(f);
        } else {
            self.paint_atomically(f);
        }
        if clip.is_some() {
            self.dl.push(DisplayItem::PopClip);
        }
        if mask.is_some() {
            self.dl.push(DisplayItem::PopMask);
        }
        if translucent {
            self.dl.push(DisplayItem::PopOpacity);
        }
        if transform.is_some() {
            self.transform_depth -= 1;
            self.dl.push(if translate_only { DisplayItem::PopOffset } else { DisplayItem::PopTransform });
        }
        if fixed {
            self.dl.push(DisplayItem::PopFixed);
        }
    }

    /// Paints a box and its normal-flow content as one unit (floats,
    /// inline-blocks, `z-index: auto` positioned boxes); positioned
    /// descendants are painted by the enclosing stacking context.
    fn paint_atomically(&mut self, f: &BoxFragment) {
        self.paint_own_background(f);
        self.with_contents(f, |p| p.paint_flow(f));
    }

    fn paint_own_background(&mut self, f: &BoxFragment) {
        if f.style.visibility == Visibility::Visible {
            self.paint_background_and_borders(f);
            self.paint_replaced(f);
        }
    }

    /// An image that did not load and shows no alt text, as Chrome draws
    /// it (measured): its icon alone at the natural 16px; in a box sized by
    /// the page a 1px silver frame with the icon 2px inside it, cut off
    /// where the box is too small, and nothing in a box smaller than the
    /// icon.
    fn paint_broken_image(&mut self, f: &BoxFragment, r: chrominos_layout::Rect) {
        let icon = broken_icon::SIZE;
        let (x, y) = (r.x.round(), r.y.round());
        let (w, h) = ((r.x + r.width).round() - x, (r.y + r.height).round() - y);
        if w < icon || h < icon {
            return;
        }
        if f.style.width.is_auto() && f.style.height.is_auto() {
            self.dl.push(DisplayItem::Image { rect: RectF::new(x, y, icon, icon), bitmap: broken_image_icon() });
            return;
        }
        let silver = Color::rgba(192, 192, 192, 255);
        for rect in [
            RectF::new(x, y, w, 1.0),
            RectF::new(x, y + h - 1.0, w, 1.0),
            RectF::new(x, y + 1.0, 1.0, h - 2.0),
            RectF::new(x + w - 1.0, y + 1.0, 1.0, h - 2.0),
        ] {
            self.dl.push(DisplayItem::FillRect { rect, color: silver });
        }
        self.dl.push(DisplayItem::PushClip(RectF::new(x + 1.0, y + 1.0, w - 2.0, h - 2.0)));
        self.dl.push(DisplayItem::Image { rect: RectF::new(x + 2.0, y + 2.0, icon, icon), bitmap: broken_image_icon() });
        self.dl.push(DisplayItem::PopClip);
    }

    /// Replaced content (`ImagePainter`): the image scaled into the content
    /// box (`object-fit: fill`).
    fn paint_replaced(&mut self, f: &BoxFragment) {
        let Some(r) = f.replaced_content else { return };
        let Some(node) = f.node else {
            // The icon before a broken image's alt text.
            if self.broken_images {
                self.dl.push(DisplayItem::Image {
                    rect: RectF::new(r.x.round(), r.y.round(), broken_icon::SIZE, broken_icon::SIZE),
                    bitmap: broken_image_icon(),
                });
            }
            return;
        };
        if self.images.get(&node).is_some_and(|b| Arc::ptr_eq(b, &broken_image_icon())) {
            self.paint_broken_image(f, r);
            return;
        }
        if !self.images.contains_key(&node) {
            // Content the embedder draws (a frame), here in paint order so
            // boxes stacked above it cover it.
            self.dl.push(DisplayItem::Embed { id: node.index(), rect: RectF::new(r.x, r.y, r.width, r.height) });
            return;
        }
        if let Some(bitmap) = self.images.get(&node)
            && r.width > 0.0
            && r.height > 0.0
        {
            // Rounded corners clip replaced content to the content edge.
            let clip = border_rrect(f).map(|rr| {
                let bb = f.border_box;
                rr.inset([r.y - bb.y, bb.right() - r.x - r.width, bb.bottom() - r.y - r.height, r.x - bb.x])
            });
            if let Some(c) = clip {
                self.dl.push(DisplayItem::PushClipRRect(c));
            }
            // Blink draws replaced content into the pixel-snapped content
            // box (`PhysicalRect::PixelSnappedIntRect`).
            let (x0, y0) = (r.x.round(), r.y.round());
            let (x1, y1) = ((r.x + r.width).round(), (r.y + r.height).round());
            let (w, h) = (x1 - x0, y1 - y0);
            // `object-fit` (CSS Images 3 §5.5): the image keeps its shape
            // inside the box (`contain`), over it (`cover`), or its own
            // size (`none`; `scale-down` is the smaller of that and
            // `contain`), placed by `object-position` (§5.6: a percentage
            // of the room left over, as a background position is) and
            // clipped to the box.
            #[allow(clippy::cast_precision_loss)]
            let (iw, ih) = (bitmap.width() as f32, bitmap.height() as f32);
            let (px_, py_) = (&f.style.object_position.0, &f.style.object_position.1);
            let at = |l: &chrominos_style::LengthPercentage, room: f32| l.resolve(room);
            let centred = |l: &chrominos_style::LengthPercentage| matches!(l, chrominos_style::LengthPercentage::Percent(p) if (*p - 50.0).abs() < f32::EPSILON);
            let placed = !(centred(px_) && centred(py_));
            let fitted = ((f.style.object_fit != 0 || placed) && iw > 0.0 && ih > 0.0 && w > 0.0 && h > 0.0).then(|| {
                let (contain, cover) = ((w / iw).min(h / ih), (w / iw).max(h / ih));
                let (dw, dh) = match f.style.object_fit {
                    0 => (w, h),
                    1 => (iw * contain, ih * contain),
                    2 => (iw * cover, ih * cover),
                    3 => (iw, ih),
                    _ => (iw * contain.min(1.0), ih * contain.min(1.0)),
                };
                RectF::new(x0 + at(px_, w - dw), y0 + at(py_, h - dh), dw, dh)
            });
            match fitted {
                Some(rect) => {
                    self.dl.push(DisplayItem::PushClip(RectF::new(x0, y0, w, h)));
                    self.dl.push(DisplayItem::Image { rect, bitmap: Arc::clone(bitmap) });
                    self.dl.push(DisplayItem::PopClip);
                }
                None => self.dl.push(DisplayItem::Image { rect: RectF::new(x0, y0, w, h), bitmap: Arc::clone(bitmap) }),
            }
            if clip.is_some() {
                self.dl.push(DisplayItem::PopClip);
            }
        }
    }

    /// Appendix E phases 3–5 for the descendants of `f`.
    fn paint_flow(&mut self, f: &BoxFragment) {
        self.paint_block_backgrounds(f);
        self.paint_floats(f);
        self.paint_inline_content(f);
    }

    fn paint_block_backgrounds(&mut self, f: &BoxFragment) {
        for b in child_boxes(f) {
            if !is_layer(b) && !is_float(b) && matches!(b.kind, BoxKind::Block | BoxKind::Anonymous) {
                self.paint_own_background(b);
                self.with_contents(b, |p| p.paint_block_backgrounds(b));
            }
        }
    }

    fn paint_floats(&mut self, f: &BoxFragment) {
        for b in child_boxes(f) {
            if is_layer(b) {
                continue;
            }
            if is_float(b) {
                self.paint_atomically(b);
            } else if matches!(b.kind, BoxKind::Block | BoxKind::Anonymous) {
                self.with_contents(b, |p| p.paint_floats(b));
            }
        }
    }

    fn paint_inline_content(&mut self, f: &BoxFragment) {
        for child in &f.children {
            match child {
                Fragment::Text(t) => self.paint_text(t),
                Fragment::Marker(m) => self.paint_marker(m),
                Fragment::Box(b) if is_layer(b) || is_float(b) => {}
                Fragment::Box(b) => match b.kind {
                    BoxKind::InlineBox { .. } => self.paint_own_background(b),
                    BoxKind::Atomic => self.paint_atomically(b),
                    BoxKind::Block | BoxKind::Anonymous => self.with_contents(b, |p| p.paint_inline_content(b)),
                },
            }
        }
    }

    fn paint_background_and_borders(&mut self, f: &BoxFragment) {
        // A table's captions are in its box but outside its border and
        // background, which are the grid's (CSS 2 §17.4).
        if let Some(grid) = table_grid_box(f) {
            let grid = BoxFragment {
                node: f.node,
                style: Arc::clone(&f.style),
                kind: f.kind,
                border_box: grid,
                children: Vec::new(),
                replaced_content: None,
                control: None,
            };
            self.paint_css_background_and_borders(&grid);
            return;
        }
        match &f.control {
            Some(c) => {
                if c.native {
                    control::paint_native(&mut self.dl, f, c);
                } else {
                    self.paint_css_background_and_borders(f);
                }
                control::paint_decorations(&mut self.dl, f, c);
            }
            None => self.paint_css_background_and_borders(f),
        }
    }

    /// `box-shadow` (CSS Backgrounds 3 §6.1): the outer shadows, under the
    /// box's background and not drawn inside its border box, or the inner
    /// ones (`inset`), over the background inside the padding box. The
    /// first shadow is on top, so the last is painted first.
    fn paint_box_shadows(&mut self, f: &BoxFragment, rounded: Option<RRect>, inset: bool) {
        for sh in f.style.box_shadow.iter().rev().filter(|sh| sh.inset == inset) {
            if sh.color.a == 0 {
                continue;
            }
            let bound = background::box_shape(f, if inset { BgBox::PaddingBox } else { BgBox::BorderBox }, rounded);
            if inset && (bound.rect.w <= 0.0 || bound.rect.h <= 0.0) {
                continue;
            }
            // An outer shadow grows by the spread, an inner one's hole
            // shrinks by it. A corner grows in proportion while its radius
            // is less than the spread, so that a square corner stays one
            // (§6.1.1); a shrinking corner's radius is reduced by it.
            let grow = if inset { -sh.spread } else { sh.spread };
            let radius = |r: f32| {
                if r <= 0.0 {
                    0.0
                } else if grow > 0.0 && r < grow {
                    r + grow * (1.0 + (r / grow - 1.0).powi(3))
                } else {
                    (r + grow).max(0.0)
                }
            };
            let b = bound.rect;
            let rect = RectF::new(b.x + sh.x - grow, b.y + sh.y - grow, b.w + 2.0 * grow, b.h + 2.0 * grow);
            // An outer shadow shrunk to nothing is not drawn; an inner one
            // whose hole is gone covers the padding box.
            let shape = if rect.w <= 0.0 || rect.h <= 0.0 {
                if !inset {
                    continue;
                }
                RRect::new(RectF::new(rect.x, rect.y, 0.0, 0.0), [(0.0, 0.0); 4])
            } else {
                RRect::new(rect, bound.radii.map(|(h, v)| (radius(h), radius(v))))
            };
            self.dl.push(DisplayItem::BoxShadow { shape, sigma: sh.blur / 2.0, color: color(sh.color), inset, bound });
        }
    }

    fn paint_css_background_and_borders(&mut self, f: &BoxFragment) {
        let s = &f.style;
        let bb = &f.border_box;
        let rect = RectF::new(bb.x, bb.y, bb.width, bb.height).snapped();
        let economy = print_economy();
        let skip_bg = f.node.is_some() && f.node == self.skip_background;
        // A row's or row group's background is painted behind each of its
        // cells, not in the spacing between them, and never over a cell
        // that spans into the row from above (CSS 2 §17.5.1, as Blink
        // paints it). They have no borders of their own.
        let is_row = s.display == Display::TableRow;
        if is_row || matches!(s.display, Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup) {
            if !skip_bg && !s.background_color.is_transparent() {
                let mut cells = Vec::new();
                fn boxes(f: &BoxFragment) -> impl Iterator<Item = &BoxFragment> {
                    f.children.iter().filter_map(|c| if let Fragment::Box(b) = c { Some(b) } else { None })
                }
                for b in boxes(f) {
                    if is_row {
                        cells.push(b.border_box);
                    } else {
                        cells.extend(boxes(b).filter(|c| c.style.display == Display::TableCell).map(|c| c.border_box));
                    }
                }
                let bg = if economy { Color::WHITE } else { color(s.background_color) };
                for c in cells {
                    self.dl.push(DisplayItem::FillRect { rect: RectF::new(c.x, c.y, c.width, c.height).snapped(), color: bg });
                }
            }
            return;
        }
        let rounded = border_rrect(f);
        if !economy {
            self.paint_box_shadows(f, rounded, false);
        }
        // `background-clip: text` (CSS Backgrounds 4 §2.4): the background
        // shows only through the box's text, drawn opaque as a mask.
        let text_clip = !skip_bg && !economy && s.background_clip.contains(&BgBox::Text);
        if text_clip {
            let items = self.text_mask_items(f);
            let bb = f.border_box;
            let area = RectF::new(bb.x, bb.y, bb.width, bb.height);
            let layer = chrominos_gfx::MaskLayer { area, source: chrominos_gfx::MaskSource::Text(Arc::from(items)) };
            self.dl.push(DisplayItem::PushMask(Arc::from([layer])));
        }
        if !skip_bg && !s.background_color.is_transparent() {
            // The colour is clipped like the bottom layer (§3.7).
            let clip = s.background_clip.get(s.background_image.len().max(1) - 1).or(s.background_clip.last()).copied().unwrap_or(BgBox::BorderBox);
            let bg = if economy { Color::WHITE } else { color(s.background_color) };
            match (rounded, clip) {
                (None, BgBox::BorderBox) => self.dl.push(DisplayItem::FillRect { rect, color: bg }),
                (rounded, clip) => {
                    let rrect = background::box_shape(f, clip, rounded);
                    self.dl.push(DisplayItem::FillRRect { rrect, color: bg });
                }
            }
        }
        if !skip_bg && !economy {
            background::paint_layers(&mut self.dl, f, rounded, self.css_images);
        }
        if text_clip {
            self.dl.push(DisplayItem::PopMask);
        }
        if !economy {
            self.paint_box_shadows(f, rounded, true);
        }
        let (first, last) = match f.kind {
            BoxKind::InlineBox { first, last } => (first, last),
            _ => (true, true),
        };
        if s.border_collapse == chrominos_css::properties::BorderCollapse::Collapse {
            match s.display {
                Display::TableCell => {
                    self.paint_collapsed_borders(f);
                    return;
                }
                // The table's border is its cells' outer edges.
                Display::Table | Display::InlineTable => return,
                _ => {}
            }
        }
        let w = |i: usize| s.border_width[i].round();
        let (bt, br, bbm, bl) = (w(0), if last { w(1) } else { 0.0 }, w(2), if first { w(3) } else { 0.0 });
        if let Some(outer) = rounded {
            self.paint_rounded_border(f, outer, [bt, br, bbm, bl]);
            return;
        }
        let (x, y, w, h) = (rect.x, rect.y, rect.w, rect.h);
        // Each side as a trapezoid with mitred (diagonal) joins, as Blink's
        // BoxBorderPainter draws them; adjacent sides of different colours
        // meet on the corner diagonal.
        let sides: [BorderTrapezoid; 4] = [
            (0, bt, [(x, y), (x + w, y), (x + w - br, y + bt), (x + bl, y + bt)]),
            (1, br, [(x + w, y), (x + w, y + h), (x + w - br, y + h - bbm), (x + w - br, y + bt)]),
            (2, bbm, [(x, y + h), (x + w, y + h), (x + w - br, y + h - bbm), (x + bl, y + h - bbm)]),
            (3, bl, [(x, y), (x + bl, y + bt), (x + bl, y + h - bbm), (x, y + h)]),
        ];
        let colors = side_colors(s);
        let visible = |i: usize, width: f32| width > 0.0 && s.border_style[i].is_visible();
        let split = sides.iter().any(|(i, wd, _)| visible(*i, *wd) && colors[*i].0 != colors[*i].1);
        let patterned = |i: usize, width: f32| match s.border_style[i] {
            BorderStyle::Dashed | BorderStyle::Dotted => true,
            BorderStyle::Double => width >= 3.0,
            _ => false,
        };
        if sides.iter().any(|(i, wd, _)| visible(*i, *wd) && patterned(*i, *wd)) {
            let widths = [bt, br, bbm, bl];
            let stripes = widths.map(border::double_stripes);
            // The trapezoid of side `i` between two insets of the box.
            let band = |i: usize, a: [f32; 4], b: [f32; 4]| -> Vec<(f32, f32)> {
                let (ax0, ay0, ax1, ay1) = (x + a[3], y + a[0], x + w - a[1], y + h - a[2]);
                let (bx0, by0, bx1, by1) = (x + b[3], y + b[0], x + w - b[1], y + h - b[2]);
                match i {
                    0 => vec![(ax0, ay0), (ax1, ay0), (bx1, by0), (bx0, by0)],
                    1 => vec![(ax1, ay0), (ax1, ay1), (bx1, by1), (bx1, by0)],
                    2 => vec![(ax0, ay1), (ax1, ay1), (bx1, by1), (bx0, by1)],
                    _ => vec![(ax0, ay0), (bx0, by0), (bx0, by1), (ax0, ay1)],
                }
            };
            for (i, width, quad) in sides {
                if !visible(i, width) {
                    continue;
                }
                let c = color(colors[i].0);
                match s.border_style[i] {
                    BorderStyle::Dashed | BorderStyle::Dotted => {
                        // At a corner shared with a side of the same
                        // style, colour and width the two patterns
                        // coincide: the horizontal side draws the corner
                        // whole and the vertical one stops short of it,
                        // which leaves no seam on the mitre.
                        let like = |j: usize| {
                            visible(j, widths[j]) && s.border_style[j] == s.border_style[i] && colors[j] == colors[i] && widths[j] == width
                        };
                        let mut quad = quad;
                        let shared = if i == 0 || i == 2 { [like(3), like(1)] } else { [false; 2] };
                        let (top, bottom) = (y + bt, y + h - bbm);
                        match i {
                            0 | 2 => {
                                let inner = if i == 0 { top } else { bottom };
                                if like(3) {
                                    quad[3] = (x, inner);
                                }
                                if like(1) {
                                    quad[2] = (x + w, inner);
                                }
                            }
                            1 => {
                                if like(0) {
                                    quad[0] = (x + w, top);
                                }
                                if like(2) {
                                    quad[1] = (x + w, bottom);
                                }
                            }
                            _ => {
                                if like(0) {
                                    quad[0] = (x, top);
                                }
                                if like(2) {
                                    quad[3] = (x, bottom);
                                }
                            }
                        }
                        border::dashed_side(&mut self.dl.items, s.border_style[i] == BorderStyle::Dotted, i, rect, width, &quad, shared, c);
                    }
                    BorderStyle::Double if width >= 3.0 => {
                        self.dl.push(DisplayItem::FillPolygon { points: band(i, [0.0; 4], stripes.map(|s| s.0)), color: c });
                        self.dl.push(DisplayItem::FillPolygon { points: band(i, stripes.map(|s| s.1), widths), color: c });
                    }
                    _ => {
                        self.dl.push(DisplayItem::FillPolygon { points: quad.to_vec(), color: c });
                        if colors[i].0 != colors[i].1 {
                            let outer = widths.map(|w| w - inner_half(w));
                            self.dl.push(DisplayItem::FillPolygon { points: band(i, outer, widths), color: color(colors[i].1) });
                        }
                    }
                }
            }
            return;
        }
        let uniform = !split
            && sides.iter().all(|(i, wd, _)| !visible(*i, *wd) || colors[*i] == colors[0])
            && sides.iter().all(|(i, wd, _)| visible(*i, *wd));
        if uniform {
            // Fast path: one colour all round → four plain rectangles.
            for r in [
                RectF::new(x, y, w, bt),
                RectF::new(x, y + h - bbm, w, bbm),
                RectF::new(x, y + bt, bl, h - bt - bbm),
                RectF::new(x + w - br, y + bt, br, h - bt - bbm),
            ] {
                if !r.is_empty() {
                    self.dl.push(DisplayItem::FillRect { rect: r, color: color(colors[0].0) });
                }
            }
            return;
        }
        for (i, width, quad) in sides {
            if visible(i, width) {
                self.dl.push(DisplayItem::FillPolygon { points: quad.to_vec(), color: color(colors[i].0) });
            }
        }
        if split {
            // Groove and ridge: the inner half in the other shade.
            let (ht, hr, hb, hl) = (inner_half(bt), inner_half(br), inner_half(bbm), inner_half(bl));
            let (ot, or, ob, ol) = (bt - ht, br - hr, bbm - hb, bl - hl);
            let (ix0, iy0, ix1, iy1) = (x + bl, y + bt, x + w - br, y + h - bbm);
            let (mx0, my0, mx1, my1) = (x + ol, y + ot, x + w - or, y + h - ob);
            let inner: [BorderTrapezoid; 4] = [
                (0, bt, [(mx0, my0), (mx1, my0), (ix1, iy0), (ix0, iy0)]),
                (1, br, [(mx1, my0), (mx1, my1), (ix1, iy1), (ix1, iy0)]),
                (2, bbm, [(mx0, my1), (mx1, my1), (ix1, iy1), (ix0, iy1)]),
                (3, bl, [(mx0, my0), (ix0, iy0), (ix0, iy1), (mx0, my1)]),
            ];
            for (i, width, quad) in inner {
                if visible(i, width) && colors[i].0 != colors[i].1 {
                    self.dl.push(DisplayItem::FillPolygon { points: quad.to_vec(), color: color(colors[i].1) });
                }
            }
        }
    }

    /// A cell's borders in the collapsing model (CSS 2 §17.6.2): layout
    /// gave the cell half of each edge's winning border, and the whole
    /// border is drawn centred on the side of the cell's box, as long as
    /// the side and the borders that cross its ends. The narrower edges
    /// first, so the wider cross them. A neighbour draws the shared edge
    /// again, the same.
    fn paint_collapsed_borders(&mut self, f: &BoxFragment) {
        let s = &f.style;
        let bb = f.border_box;
        let half = s.border_width;
        let (x0, y0, x1, y1) = (bb.x, bb.y, bb.x + bb.width, bb.y + bb.height);
        let mut order = [0usize, 1, 2, 3];
        order.sort_by(|a, b| half[*a].total_cmp(&half[*b]));
        for i in order {
            let h = half[i];
            if h <= 0.0 || !s.border_style[i].is_visible() {
                continue;
            }
            let (ax, ay, bx, by) = match i {
                0 => (x0 - half[3], y0 - h, x1 + half[1], y0 + h),
                1 => (x1 - h, y0 - half[0], x1 + h, y1 + half[2]),
                2 => (x0 - half[3], y1 - h, x1 + half[1], y1 + h),
                _ => (x0 - h, y0 - half[0], x0 + h, y1 + half[2]),
            };
            let (ax, ay, bx, by) = (ax.round(), ay.round(), bx.round(), by.round());
            let rect = RectF::new(ax, ay, bx - ax, by - ay);
            if rect.is_empty() {
                continue;
            }
            let c = color(s.border_color[i]);
            let width = if i == 0 || i == 2 { rect.h } else { rect.w };
            match s.border_style[i] {
                BorderStyle::Dashed | BorderStyle::Dotted => {
                    let quad = [(ax, ay), (bx, ay), (bx, by), (ax, by)];
                    border::dashed_side(&mut self.dl.items, s.border_style[i] == BorderStyle::Dotted, i, rect, width, &quad, [false; 2], c);
                }
                BorderStyle::Double if width >= 3.0 => {
                    let (outer, inner) = border::double_stripes(width);
                    let (first, second) = if i == 0 || i == 2 {
                        (RectF::new(ax, ay, rect.w, outer), RectF::new(ax, ay + inner, rect.w, width - inner))
                    } else {
                        (RectF::new(ax, ay, outer, rect.h), RectF::new(ax + inner, ay, width - inner, rect.h))
                    };
                    self.dl.push(DisplayItem::FillRect { rect: first, color: c });
                    self.dl.push(DisplayItem::FillRect { rect: second, color: c });
                }
                _ => self.dl.push(DisplayItem::FillRect { rect, color: c }),
            }
        }
    }

    /// Each side's part of a rounded border: sides meet on each corner's
    /// mitre line, from the outer corner through the inner one (as
    /// Blink's `BoxBorderPainter` splits them), extended to the box's
    /// middle.
    fn wedges(outer: &RRect, widths: [f32; 4]) -> [[(f32, f32); 4]; 4] {
        let r = outer.rect;
        let (x0, y0, x1, y1) = (r.x, r.y, r.x + r.w, r.y + r.h);
        let [t, rt, b, l] = widths;
        let (hw, hh) = (r.w / 2.0, r.h / 2.0);
        let reach = |num: f32, den: f32| if den > 0.0 { num / den } else { 0.0 };
        let (kt, kr, kb, kl) = (reach(hh, t), reach(hw, rt), reach(hh, b), reach(hw, l));
        [
            [(x0, y0), (x1, y0), (x1 - rt * kt, y0 + t * kt), (x0 + l * kt, y0 + t * kt)],
            [(x1, y0), (x1, y1), (x1 - rt * kr, y1 - b * kr), (x1 - rt * kr, y0 + t * kr)],
            [(x1, y1), (x0, y1), (x0 + l * kb, y1 - b * kb), (x1 - rt * kb, y1 - b * kb)],
            [(x0, y1), (x0, y0), (x0 + l * kl, y0 + t * kl), (x0 + l * kl, y1 - b * kl)],
        ]
    }

    /// A border with rounded corners: the ring between the border box and
    /// the inner border edge; with differing side colours each side gets
    /// the part of the ring in its triangle towards the box centre.
    fn paint_rounded_border(&mut self, f: &BoxFragment, outer: RRect, widths: [f32; 4]) {
        let s = &f.style;
        let both = side_colors(s);
        let colors: Vec<Rgba> = both.iter().map(|c| c.0).collect();
        let visible: Vec<bool> = (0..4).map(|i| widths[i] > 0.0 && s.border_style[i].is_visible()).collect();
        if !visible.iter().any(|v| *v) {
            return;
        }
        // Hidden sides take no room: the inner edge meets the outer one.
        let widths: [f32; 4] = std::array::from_fn(|i| if visible[i] { widths[i] } else { 0.0 });
        let inner = outer.inset(widths);
        let first = visible.iter().position(|v| *v).expect("a side is visible");
        let split = (0..4).any(|i| visible[i] && both[i].0 != both[i].1);
        let patterned = |i: usize| match s.border_style[i] {
            BorderStyle::Dashed | BorderStyle::Dotted => true,
            BorderStyle::Double => widths[i] >= 3.0,
            _ => false,
        };
        let same = (0..4)
            .all(|i| visible[i] && colors[i] == colors[first] && s.border_style[i] == s.border_style[first] && widths[i] == widths[first]);
        if (0..4).any(|i| visible[i] && patterned(i)) {
            let wedges = Self::wedges(&outer, widths);
            let stripes = widths.map(border::double_stripes);
            let mid = outer.inset(widths.map(|w| w / 2.0));
            for i in if same { first..first + 1 } else { 0..4 } {
                if !visible[i] {
                    continue;
                }
                let wedge = if same { None } else { Some(wedges[i]) };
                let c = color(colors[i]);
                match s.border_style[i] {
                    BorderStyle::Dashed | BorderStyle::Dotted => {
                        border::dashed_ring(
                            &mut self.dl.items,
                            s.border_style[i] == BorderStyle::Dotted,
                            &mid,
                            widths[i],
                            wedge.as_ref(),
                            c,
                        );
                    }
                    BorderStyle::Double if widths[i] >= 3.0 => {
                        self.dl.push(DisplayItem::FillRing { outer, inner: outer.inset(stripes.map(|s| s.0)), color: c, wedge });
                        self.dl.push(DisplayItem::FillRing { outer: outer.inset(stripes.map(|s| s.1)), inner, color: c, wedge });
                    }
                    _ => {
                        self.dl.push(DisplayItem::FillRing { outer, inner, color: c, wedge });
                        if both[i].0 != both[i].1 {
                            let middle = outer.inset(std::array::from_fn(|k| widths[k] - inner_half(widths[k])));
                            self.dl.push(DisplayItem::FillRing { outer: middle, inner, color: color(both[i].1), wedge });
                        }
                    }
                }
            }
            return;
        }
        if !split && (0..4).all(|i| !visible[i] || colors[i] == colors[first]) {
            self.dl.push(DisplayItem::FillRing { outer, inner, color: color(colors[first]), wedge: None });
            return;
        }
        let wedges = Self::wedges(&outer, widths);
        for i in 0..4 {
            if visible[i] {
                self.dl.push(DisplayItem::FillRing { outer, inner, color: color(colors[i]), wedge: Some(wedges[i]) });
            }
        }
        if split {
            // Groove and ridge: the inner half in the other shade.
            let middle = outer.inset(std::array::from_fn(|i| widths[i] - inner_half(widths[i])));
            for i in 0..4 {
                if visible[i] && both[i].0 != both[i].1 {
                    self.dl.push(DisplayItem::FillRing { outer: middle, inner, color: color(both[i].1), wedge: Some(wedges[i]) });
                }
            }
        }
    }

    /// Blink's `ListMarkerPainter::PaintSymbol`: ellipse fill / 1px ellipse
    /// stroke / rectangle fill.
    fn paint_marker(&mut self, m: &MarkerFragment) {
        if m.style.visibility != Visibility::Visible {
            return;
        }
        let c = color(m.style.color);
        let r = m.rect;
        let (cx, cy, rad) = (r.x + r.width / 2.0, r.y + r.height / 2.0, r.width / 2.0);
        match m.shape {
            MarkerShape::Disc => self.dl.push(DisplayItem::FillCircle { cx, cy, r: rad, color: c }),
            MarkerShape::Circle => self.dl.push(DisplayItem::StrokeRoundedRect {
                rect: RectF::new(r.x + 0.5, r.y + 0.5, r.width - 1.0, r.height - 1.0),
                radius: rad,
                width: 1.0,
                color: c,
            }),
            MarkerShape::Square => self.dl.push(DisplayItem::FillRect { rect: RectF::new(r.x, r.y, r.width, r.height), color: c }),
        }
    }

    /// The glyphs of `f`'s text, its descendants' included, in opaque
    /// black: the mask `background-clip: text` shows the background through.
    fn text_mask_items(&mut self, f: &BoxFragment) -> Vec<DisplayItem> {
        fn walk(p: &mut Painter<'_>, f: &BoxFragment) {
            for c in &f.children {
                match c {
                    Fragment::Text(t) => p.paint_text(t),
                    Fragment::Box(b) => walk(p, b),
                    Fragment::Marker(_) => {}
                }
            }
        }
        let saved = std::mem::take(&mut self.dl.items);
        walk(self, f);
        let drawn = std::mem::replace(&mut self.dl.items, saved);
        drawn
            .into_iter()
            .filter_map(|i| match i {
                DisplayItem::Glyphs { glyphs, size, .. } => Some(DisplayItem::Glyphs { glyphs, size, color: Color::BLACK }),
                _ => None,
            })
            .collect()
    }

    fn paint_text(&mut self, t: &TextFragment) {
        if t.style.visibility != Visibility::Visible {
            return;
        }
        let (x0, baseline) = t.origin;
        for &(a, b, mark) in self.marks.of(t) {
            let top = baseline - t.metrics.ascent;
            // Whole pixels, so the marks of neighbouring words meet without
            // a seam.
            let (l, r) = ((x0 + a).round(), (x0 + b).round());
            self.dl.push(DisplayItem::FillRect { rect: RectF::new(l, top, r - l, t.metrics.ascent + t.metrics.descent), color: mark });
        }
        let c = color(if print_economy() { text_color_for_white_background(t.style.color) } else { t.style.color });
        let glyphs: Vec<PositionedGlyph> = t
            .run
            .glyphs
            .iter()
            .map(|g| PositionedGlyph { face: g.face, glyph_id: g.glyph_id, x: x0 + g.x, y: baseline - g.y_offset })
            .collect();
        if !glyphs.is_empty() {
            self.dl.push(DisplayItem::Glyphs { glyphs, size: t.font.size, color: c });
        }

        let deco = t.style.applied_text_decorations;
        if !deco.any() || t.decoration_width <= 0.0 {
            return;
        }
        let m = &t.metrics;
        let thickness = m.underline_thickness.round().max(1.0);
        let dc = color(t.style.text_decoration_color);
        let baseline = baseline.round();
        let mut line = |y: f32| {
            self.dl.push(DisplayItem::FillRect { rect: RectF::new(x0, y, t.decoration_width, thickness), color: dc });
        };
        if deco.underline {
            line(baseline + m.underline_offset.round().max(1.0));
        }
        if deco.overline {
            line(baseline - m.ascent);
        }
        if deco.line_through {
            line((baseline - m.x_height / 2.0 - thickness / 2.0).round());
        }
    }
}

/// The inner part of a groove or ridge border of `width`: Blink gives
/// the outer part the odd pixel.
fn inner_half(width: f32) -> f32 {
    (width / 2.0).floor()
}

/// Each side's colours as painted: the outer half's and the inner
/// half's, which differ only for `groove` and `ridge`.
fn side_colors(s: &chrominos_style::ComputedStyle) -> [(Rgba, Rgba); 4] {
    std::array::from_fn(|i| {
        let style = s.border_style[i];
        let three_d = matches!(style, BorderStyle::Inset | BorderStyle::Outset | BorderStyle::Groove | BorderStyle::Ridge);
        // Chrome paints the 3-D styles in this grey when the colour is
        // `currentcolor` (Blink's `ComputedStyle::VisitedDependentColor`),
        // except on tables and their parts, which shade the text colour.
        let table_part = matches!(
            s.display,
            Display::Table
                | Display::InlineTable
                | Display::TableRowGroup
                | Display::TableHeaderGroup
                | Display::TableFooterGroup
                | Display::TableRow
                | Display::TableCell
        );
        let c = if three_d && s.border_color_current[i] && !table_part { Rgba::rgb(238, 238, 238) } else { s.border_color[i] };
        match style {
            BorderStyle::Groove => (border_side_color(BorderStyle::Inset, i, c), border_side_color(BorderStyle::Outset, i, c)),
            BorderStyle::Ridge => (border_side_color(BorderStyle::Outset, i, c), border_side_color(BorderStyle::Inset, i, c)),
            _ => (border_side_color(style, i, c), border_side_color(style, i, c)),
        }
    })
}

/// Shading for the `inset` and `outset` border styles, as Chrome paints
/// them (`BoxBorderPainter::CalculateBorderStyleColor`): the shadowed
/// sides darker and the lit ones lighter, except that a very dark colour
/// is lightened first and a very light one is not lightened further.
fn border_side_color(style: BorderStyle, side: usize, c: Rgba) -> Rgba {
    const BASE_DARK: Rgba = Rgba { r: 0x20, g: 0x20, b: 0x20, a: 255 };
    const BASE_LIGHT: Rgba = Rgba { r: 0xEB, g: 0xEB, b: 0xEB, a: 255 };
    let top_or_left = side == 0 || side == 3;
    let darken = match style {
        BorderStyle::Inset => top_or_left,
        BorderStyle::Outset => !top_or_left,
        _ => return c,
    };
    let is_dark = luminance(c) <= luminance(BASE_DARK);
    let c = if is_dark { light(c) } else { c };
    if darken {
        if is_dark { c } else { dark(c) }
    } else if luminance(c) < luminance(BASE_LIGHT) {
        light(c)
    } else {
        c
    }
}

/// Relative luminance (WCAG), as Blink's `Color::Luminance`.
fn luminance(c: Rgba) -> f32 {
    let f = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
}

/// One border side: (side index, width, quad corners).
type BorderTrapezoid = (usize, f32, [(f32, f32); 4]);

/// Blink's `Color::Dark()`.
fn dark(c: Rgba) -> Rgba {
    if (c.r, c.g, c.b) == (0, 0, 0) {
        return Rgba { r: 0x54, g: 0x54, b: 0x54, a: c.a };
    }
    let (r, g, b) = (f32::from(c.r) / 255.0, f32::from(c.g) / 255.0, f32::from(c.b) / 255.0);
    let v = r.max(g).max(b);
    let mult = ((v - 0.33) / v).max(0.0);
    scale(c, r * mult, g * mult, b * mult)
}

/// Blink's `Color::Light()`.
fn light(c: Rgba) -> Rgba {
    if (c.r, c.g, c.b) == (0, 0, 0) {
        return Rgba { r: 0x54, g: 0x54, b: 0x54, a: c.a };
    }
    let (r, g, b) = (f32::from(c.r) / 255.0, f32::from(c.g) / 255.0, f32::from(c.b) / 255.0);
    let v = r.max(g).max(b);
    let mult = (v + 0.33).min(1.0) / v;
    scale(c, r * mult, g * mult, b * mult)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn scale(c: Rgba, r: f32, g: f32, b: f32) -> Rgba {
    let f = |v: f32| (v * 255.999).clamp(0.0, 255.0) as u8;
    Rgba { r: f(r), g: f(g), b: f(b), a: c.a }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blink_shading() {
        assert_eq!(dark(Rgba::rgb(128, 128, 128)), Rgba::rgb(44, 44, 44));
        assert_eq!(light(Rgba::rgb(128, 128, 128)), Rgba::rgb(212, 212, 212));
        assert_eq!(border_side_color(BorderStyle::Inset, 0, Rgba::rgb(128, 128, 128)), Rgba::rgb(44, 44, 44));
        assert_eq!(border_side_color(BorderStyle::Solid, 0, Rgba::rgb(1, 2, 3)), Rgba::rgb(1, 2, 3));
        // Measured in Chrome: very dark colours are lightened first, very
        // light ones are not lightened further.
        let grey = |v: u8| Rgba::rgb(v, v, v);
        let inset = |v: u8| (border_side_color(BorderStyle::Inset, 0, grey(v)), border_side_color(BorderStyle::Inset, 2, grey(v)));
        assert_eq!(inset(0), (grey(84), grey(168)));
        assert_eq!(inset(0x20), (grey(116), grey(200)));
        assert_eq!(inset(0x40), (grey(0), grey(148)));
        assert_eq!(inset(0xee), (grey(154), grey(238)));
        assert_eq!(inset(0xf0), (grey(156), grey(240)));
        assert_eq!(border_side_color(BorderStyle::Outset, 0, grey(128)), grey(212));
        // Groove is inset outside and outset inside; `currentcolor` paints
        // 3-D styles in Blink's fixed grey.
        let mut s = chrominos_style::ComputedStyle::initial();
        s.border_style = [BorderStyle::Groove, BorderStyle::Inset, BorderStyle::Solid, BorderStyle::Ridge];
        s.border_color = [grey(128); 4];
        s.border_color_current = [false, true, true, false];
        let c = side_colors(&s);
        assert_eq!(c[0], (grey(44), grey(212)));
        assert_eq!(c[1], (grey(238), grey(238)));
        assert_eq!(c[2], (grey(128), grey(128)));
        assert_eq!(c[3], (grey(212), grey(44)));
    }
}
