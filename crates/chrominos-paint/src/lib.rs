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
mod control;

use chrominos_css::Rgba;
use chrominos_css::properties::{BorderStyle, Visibility};
use chrominos_style::BgBox;
use chrominos_dom::NodeId;
use chrominos_gfx::{Bitmap, Color, DisplayItem, DisplayList, PositionedGlyph, RRect, RectF, StickyConstraint};
use chrominos_layout::{BoxFragment, BoxKind, Fragment, LayoutResult, MarkerFragment, MarkerShape, TextFragment};
use chrominos_style::{Position, TransformOp};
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

fn color(c: Rgba) -> Color {
    Color::rgba(c.r, c.g, c.b, c.a)
}

/// Builds the display list for a laid-out document.
///
/// `body` identifies the `<body>` element for background propagation.
#[must_use]
pub fn paint_document(
    layout: &LayoutResult,
    body: Option<NodeId>,
    images: &HashMap<NodeId, Arc<Bitmap>>,
    css_images: &CssImages,
    scroll: &HashMap<NodeId, (f32, f32)>,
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
    if !canvas_bg.is_transparent() {
        dl.push(DisplayItem::FillRect { rect: doc_rect, color: color(canvas_bg) });
    }

    let mut painter = Painter { dl, skip_background, images, css_images, scroll, transform_depth: 0 };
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

/// The rectangle a sticky child of `f` stays within: `f`'s content box,
/// or for a scroll container its whole scrollable content (Blink uses the
/// scroll container's overflow rect).
fn sticky_limit(f: &BoxFragment) -> RectF {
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

/// The affine matrix `[a, b, c, d, e, f]` of a box's `transform` in
/// document coordinates, around its `transform-origin` (CSS Transforms 1
/// §6: `T(origin) · F1 · … · Fn · T(−origin)`).
fn transform_matrix(f: &BoxFragment) -> [f32; 6] {
    let s = &f.style;
    let bb = f.border_box;
    let (w, h) = (bb.width, bb.height);
    let mul = |a: [f32; 6], b: [f32; 6]| {
        [
            a[0] * b[0] + a[2] * b[1],
            a[1] * b[0] + a[3] * b[1],
            a[0] * b[2] + a[2] * b[3],
            a[1] * b[2] + a[3] * b[3],
            a[0] * b[4] + a[2] * b[5] + a[4],
            a[1] * b[4] + a[3] * b[5] + a[5],
        ]
    };
    let (ox, oy) = (bb.x + s.transform_origin.0.resolve(w), bb.y + s.transform_origin.1.resolve(h));
    let mut m = [1.0, 0.0, 0.0, 1.0, ox, oy];
    for op in s.transform.iter() {
        let f = match *op {
            TransformOp::Matrix(m) => m,
            TransformOp::Translate(x, y) => [1.0, 0.0, 0.0, 1.0, x.resolve(w), y.resolve(h)],
            TransformOp::Scale(x, y) => [x, 0.0, 0.0, y, 0.0, 0.0],
            TransformOp::Rotate(a) => [a.cos(), a.sin(), -a.sin(), a.cos(), 0.0, 0.0],
            TransformOp::Skew(x, y) => [1.0, y.tan(), x.tan(), 1.0, 0.0, 0.0],
        };
        m = mul(m, f);
    }
    mul(m, [1.0, 0.0, 0.0, 1.0, -ox, -oy])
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

/// The `clip` rectangle of an absolutely positioned box (CSS 2 §11.1.2):
/// offsets from its border box's top-left corner, `auto` sides at the
/// border edges. It clips the box and everything inside it.
pub fn css_clip(f: &BoxFragment) -> Option<RectF> {
    let c = f.style.clip?;
    if !matches!(f.style.position, Position::Absolute | Position::Fixed) {
        return None;
    }
    let bb = f.border_box;
    let (top, right, bottom, left) = (c[0].unwrap_or(0.0), c[1].unwrap_or(bb.width), c[2].unwrap_or(bb.height), c[3].unwrap_or(0.0));
    Some(RectF::new(bb.x + left, bb.y + top, (right - left).max(0.0), (bottom - top).max(0.0)))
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
    /// Transformed stacking contexts being painted (fixed boxes inside one
    /// are positioned against it and scroll with it).
    transform_depth: u32,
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
        let s = &b.style;
        let bb = b.border_box;
        let constraint = StickyConstraint {
            rect: RectF::new(bb.x, bb.y, bb.width, bb.height),
            limit,
            // Percentages are resolved against a zero basis (treated as
            // 0px) for now.
            inset: s.inset.map(|i| i.resolve(0.0)),
            margin: s.margin.map(|m| m.resolve(0.0).unwrap_or(0.0)),
        };
        match scroller {
            Some(sc) => {
                // The sticky view rectangle: the scrollport deflated by the
                // scroll container's padding.
                let pb = content_box(sc);
                let (sx, sy) = sc.node.and_then(|n| self.scroll.get(&n)).copied().unwrap_or((0.0, 0.0));
                let (dx, dy) = constraint.offset(RectF::new(pb.x + sx, pb.y + sy, pb.w, pb.h));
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

    /// Replaced content (`ImagePainter`): the image scaled into the content
    /// box (`object-fit: fill`).
    fn paint_replaced(&mut self, f: &BoxFragment) {
        let (Some(r), Some(node)) = (f.replaced_content, f.node) else { return };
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
            self.dl.push(DisplayItem::Image { rect: RectF::new(x0, y0, x1 - x0, y1 - y0), bitmap: Arc::clone(bitmap) });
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

    fn paint_css_background_and_borders(&mut self, f: &BoxFragment) {
        let s = &f.style;
        let bb = &f.border_box;
        let rect = RectF::new(bb.x, bb.y, bb.width, bb.height).snapped();
        let skip_bg = f.node.is_some() && f.node == self.skip_background;
        let rounded = border_rrect(f);
        if !skip_bg && !s.background_color.is_transparent() {
            // The colour is clipped like the bottom layer (§3.7).
            let clip = s.background_clip.get(s.background_image.len().max(1) - 1).or(s.background_clip.last()).copied().unwrap_or(BgBox::BorderBox);
            match (rounded, clip) {
                (None, BgBox::BorderBox) => self.dl.push(DisplayItem::FillRect { rect, color: color(s.background_color) }),
                (rounded, clip) => {
                    let rrect = background::box_shape(f, clip, rounded);
                    self.dl.push(DisplayItem::FillRRect { rrect, color: color(s.background_color) });
                }
            }
        }
        if !skip_bg {
            background::paint_layers(&mut self.dl, f, rounded, self.css_images);
        }
        let (first, last) = match f.kind {
            BoxKind::InlineBox { first, last } => (first, last),
            _ => (true, true),
        };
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
        let colors: Vec<Rgba> = (0..4).map(|i| border_side_color(s.border_style[i], i, s.border_color[i])).collect();
        let visible = |i: usize, width: f32| width > 0.0 && s.border_style[i].is_visible();
        let uniform =
            sides.iter().all(|(i, wd, _)| !visible(*i, *wd) || colors[*i] == colors[0]) && sides.iter().all(|(i, wd, _)| visible(*i, *wd));
        if uniform {
            // Fast path: one colour all round → four plain rectangles.
            for r in [
                RectF::new(x, y, w, bt),
                RectF::new(x, y + h - bbm, w, bbm),
                RectF::new(x, y + bt, bl, h - bt - bbm),
                RectF::new(x + w - br, y + bt, br, h - bt - bbm),
            ] {
                if !r.is_empty() {
                    self.dl.push(DisplayItem::FillRect { rect: r, color: color(colors[0]) });
                }
            }
            return;
        }
        for (i, width, quad) in sides {
            if visible(i, width) {
                self.dl.push(DisplayItem::FillPolygon { points: quad.to_vec(), color: color(colors[i]) });
            }
        }
    }

    /// A border with rounded corners: the ring between the border box and
    /// the inner border edge; with differing side colours each side gets
    /// the part of the ring in its triangle towards the box centre.
    fn paint_rounded_border(&mut self, f: &BoxFragment, outer: RRect, widths: [f32; 4]) {
        let s = &f.style;
        let colors: Vec<Rgba> = (0..4).map(|i| border_side_color(s.border_style[i], i, s.border_color[i])).collect();
        let visible: Vec<bool> = (0..4).map(|i| widths[i] > 0.0 && s.border_style[i].is_visible()).collect();
        if !visible.iter().any(|v| *v) {
            return;
        }
        // Hidden sides take no room: the inner edge meets the outer one.
        let widths: [f32; 4] = std::array::from_fn(|i| if visible[i] { widths[i] } else { 0.0 });
        let inner = outer.inset(widths);
        let first = visible.iter().position(|v| *v).expect("a side is visible");
        if (0..4).all(|i| !visible[i] || colors[i] == colors[first]) {
            self.dl.push(DisplayItem::FillRing { outer, inner, color: color(colors[first]), wedge: None });
            return;
        }
        // Sides of different colours meet on each corner's mitre line, from
        // the outer corner through the inner one (as Blink's
        // `BoxBorderPainter` splits them), extended to the box's middle.
        let r = outer.rect;
        let (x0, y0, x1, y1) = (r.x, r.y, r.x + r.w, r.y + r.h);
        let [t, rt, b, l] = widths;
        let (hw, hh) = (r.w / 2.0, r.h / 2.0);
        let reach = |num: f32, den: f32| if den > 0.0 { num / den } else { 0.0 };
        let (kt, kr, kb, kl) = (reach(hh, t), reach(hw, rt), reach(hh, b), reach(hw, l));
        let wedges = [
            [(x0, y0), (x1, y0), (x1 - rt * kt, y0 + t * kt), (x0 + l * kt, y0 + t * kt)],
            [(x1, y0), (x1, y1), (x1 - rt * kr, y1 - b * kr), (x1 - rt * kr, y0 + t * kr)],
            [(x1, y1), (x0, y1), (x0 + l * kb, y1 - b * kb), (x1 - rt * kb, y1 - b * kb)],
            [(x0, y1), (x0, y0), (x0 + l * kl, y0 + t * kl), (x0 + l * kl, y1 - b * kl)],
        ];
        for i in 0..4 {
            if visible[i] {
                self.dl.push(DisplayItem::FillRing { outer, inner, color: color(colors[i]), wedge: Some(wedges[i]) });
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

    fn paint_text(&mut self, t: &TextFragment) {
        if t.style.visibility != Visibility::Visible {
            return;
        }
        let (x0, baseline) = t.origin;
        let c = color(t.style.color);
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

/// Shading for 3-D border styles, following Blink's
/// `BoxBorderPainter::CalculateBorderStyleColor`.
fn border_side_color(style: BorderStyle, side: usize, c: Rgba) -> Rgba {
    let top_or_left = side == 0 || side == 3;
    let darken = match style {
        BorderStyle::Inset | BorderStyle::Groove => top_or_left,
        BorderStyle::Outset | BorderStyle::Ridge => !top_or_left,
        _ => return c,
    };
    if darken { dark(c) } else { light(c) }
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
        return Rgba { r: 0xD3, g: 0xD3, b: 0xD3, a: c.a };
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
    }
}
