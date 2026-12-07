//! # chrominos-layout
//!
//! CSS visual formatting: box tree construction, block and inline layout.
//! Counterpart of Blink's LayoutNG (`core/layout/ng`).
//!
//! Pipeline: [`build_box_tree`] → [`layout_document`] → [`LayoutResult`]
//! containing an absolutely positioned [`fragment`] tree.
//!
//! ## Supported
//! * Block formatting contexts with margin collapsing (sibling, parent/child,
//!   empty boxes), `auto` margins, `width`/`height`/`min-*`/`max-*`,
//!   `box-sizing`, percentages.
//! * Inline formatting contexts: whitespace collapsing (`white-space` all
//!   values), greedy line breaking at spaces, `<br>`, `text-align`,
//!   line-height with Blink's half-leading rounding, inline box backgrounds
//!   and borders split across lines, `inline-block` with shrink-to-fit.
//! * List item markers (outside).
//! * Floats (`float`, `clear`) with exclusion spaces per BFC; line boxes and
//!   new BFCs flow around them; BFC roots contain their floats.
//! * Flexbox: direction, wrapping, flexible lengths, `order`, `gap`, and
//!   main/cross-axis alignment (`flex` module).
//! * Replaced elements (`<img>`): natural size, aspect-ratio transfer and
//!   the CSS 2 §10.4 min/max table, in block, inline, float and absolute
//!   contexts.
//! * Positioning: `relative` offsets, `absolute` (nearest positioned
//!   ancestor, or the initial containing block) and `fixed` (viewport),
//!   including static positions and the CSS 2 §10.3.7 / §10.6.4 constraint
//!   equations.
//!
//! ## Not yet supported (see `docs/requirements/SRS.md`)
//! `position: sticky` (laid out as static), relative positioning of inline
//! boxes, grid, tables (approximated), `object-fit`,
//! `vertical-align`, bidi, overflow/scroll containers.

mod block;
pub mod box_tree;
mod control;
mod flex;
mod float;
pub mod fragment;
mod inline;
mod positioned;
mod replaced;
mod table;

pub use block::MarginStrut;
pub use box_tree::{ImageSizes, LayoutBox, LayoutBoxKind, Marker, MarkerShape, build_box_tree};
pub use control::{ControlKind, FormControl};
pub use fragment::{BoxFragment, BoxKind, Fragment, MarkerFragment, Rect, TextFragment};

use chrominos_css::properties::{FontFamily, FontStyle};
use chrominos_dom::Document;
use chrominos_style::{ComputedStyle, StyleMap};
use chrominos_text::{FamilyName, Font, FontContext, WebFonts};

/// Shared inputs for a layout pass.
pub struct LayoutContext<'a> {
    /// Fonts for shaping and metrics.
    pub fonts: &'a FontContext,
    /// The document's `@font-face` families, which shadow installed fonts.
    pub web_fonts: Option<&'a WebFonts>,
    /// Viewport (initial containing block) width in CSS px.
    pub viewport_width: f32,
    /// Viewport height in CSS px.
    pub viewport_height: f32,
    /// Natural sizes of loaded images (replaced elements).
    pub images: &'a ImageSizes,
}

impl LayoutContext<'_> {
    /// The primary font for a style.
    #[must_use]
    pub fn font_for(&self, style: &ComputedStyle) -> Font {
        let families: Vec<FamilyName> = style
            .font_family
            .iter()
            .map(|f| match f {
                FontFamily::Named(n) => FamilyName::Named(n.clone()),
                FontFamily::Serif => FamilyName::Serif,
                FontFamily::SansSerif => FamilyName::SansSerif,
                FontFamily::Monospace => FamilyName::Monospace,
                FontFamily::Cursive => FamilyName::Cursive,
                FontFamily::Fantasy => FamilyName::Fantasy,
                FontFamily::SystemUi => FamilyName::SystemUi,
            })
            .collect();
        let face = self.fonts.select_with(&families, style.font_weight, style.font_style != FontStyle::Normal, self.web_fonts);
        Font { face, size: style.font_size }
    }
}

/// The result of laying out a document.
#[derive(Debug)]
pub struct LayoutResult {
    /// The root element's fragment, or `None` for an empty document.
    pub root: Option<BoxFragment>,
    /// Scrollable document size (at least the viewport).
    pub document_width: f32,
    /// Scrollable document height (at least the viewport).
    pub document_height: f32,
    /// The viewport's `overflow-y`, propagated from the root or `<body>`
    /// (CSS Overflow 3 §3.3); `Hidden` / `Clip` mean the page does not
    /// scroll.
    pub viewport_overflow_y: chrominos_style::Overflow,
}

impl LayoutResult {
    /// An empty document's layout in a `width` × `height` viewport.
    #[must_use]
    pub fn empty(width: f32, height: f32) -> Self {
        Self { root: None, document_width: width, document_height: height, viewport_overflow_y: chrominos_style::Overflow::Visible }
    }
}

/// Lays out a styled document in a viewport.
#[must_use]
pub fn layout_document(doc: &Document, styles: &StyleMap, ctx: &LayoutContext<'_>) -> LayoutResult {
    let Some(mut root_box) = build_box_tree(doc, styles, ctx.images) else {
        return LayoutResult::empty(ctx.viewport_width, ctx.viewport_height);
    };
    let viewport_overflow_y = propagate_overflow_to_viewport(&mut root_box, doc.body());
    let (vw, vh) = (ctx.viewport_width, ctx.viewport_height);
    let input = block::BlockInput {
        cb: block::ContainingBlock { x: 0.0, width: vw, height: Some(vh) },
        bfc_root: true,
        ..block::BlockInput::default()
    };
    let out = block::layout_block(ctx, &root_box, input, &mut float::ExclusionSpace::default());
    let mut root = out.fragment;
    // Boxes without a positioned ancestor, and fixed boxes, are positioned
    // against the initial containing block (the viewport at scroll 0).
    let icb = Rect::new(0.0, 0.0, vw, vh);
    let mut pending = out.oof;
    while let Some(c) = pending.pop() {
        let (frag, more) = positioned::layout_absolute(ctx, &c, icb);
        positioned::attach(&mut root, c.parent, frag);
        pending.extend(more);
    }
    let mb = root_box.style.margin[2].resolve(vw).unwrap_or(0.0);
    let (right, bottom) = scrollable_extent(&root);
    LayoutResult {
        document_width: right.max(vw),
        document_height: (root.border_box.bottom() + mb).max(bottom).max(vh),
        root: Some(root),
        viewport_overflow_y,
    }
}

/// CSS Overflow 3 §3.3: the root's `overflow` applies to the viewport; if
/// it is `visible`, `<body>`'s is used instead. Whichever element donated
/// its value then behaves as `overflow: visible`.
fn propagate_overflow_to_viewport(root: &mut LayoutBox, body: Option<chrominos_dom::NodeId>) -> chrominos_style::Overflow {
    use chrominos_style::Overflow;
    fn take(b: &mut LayoutBox) -> Overflow {
        let y = b.style.overflow_y;
        if b.style.clips_overflow() {
            let mut s = (*b.style).clone();
            s.overflow_x = Overflow::Visible;
            s.overflow_y = Overflow::Visible;
            b.style = std::sync::Arc::new(s);
        }
        y
    }
    if root.style.clips_overflow() {
        return take(root);
    }
    match root.children.iter_mut().find(|c| c.node.is_some() && c.node == body) {
        Some(b) => take(b),
        None => Overflow::Visible,
    }
}

/// Right and bottom edges of all content that scrolls (fixed boxes stay in
/// the viewport and are excluded).
fn scrollable_extent(f: &BoxFragment) -> (f32, f32) {
    let mut acc = (f.border_box.right(), f.border_box.bottom());
    for c in &f.children {
        let (r, b) = match c {
            Fragment::Box(b) if b.style.position == chrominos_style::Position::Fixed => continue,
            // Content of a clipping box does not extend the document, except
            // absolutely positioned boxes that escape a non-positioned clip.
            Fragment::Box(b) if b.style.clips_overflow() => {
                let mut e = (b.border_box.right(), b.border_box.bottom());
                if !b.style.is_positioned() {
                    for c in &b.children {
                        if let Fragment::Box(a) = c
                            && a.style.position == chrominos_style::Position::Absolute
                        {
                            let (r, bt) = scrollable_extent(a);
                            e = (e.0.max(r), e.1.max(bt));
                        }
                    }
                }
                e
            }
            Fragment::Box(b) => scrollable_extent(b),
            Fragment::Text(t) => (t.origin.0 + t.run.width, t.origin.1 + t.metrics.descent),
            Fragment::Marker(m) => (m.rect.right(), m.rect.bottom()),
        };
        acc = (acc.0.max(r), acc.1.max(b));
    }
    acc
}
