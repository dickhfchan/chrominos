//! Block formatting context: block-level box widths, heights and vertical
//! margin collapsing ([CSS 2 §10.3.3, §10.6.3, §8.3.1]).
//!
//! Margin collapsing is implemented with a *margin strut* (the term LayoutNG
//! uses): the set of adjoining margins seen so far, resolved as
//! `max(positive) + min(negative)` only once in-flow content is placed.
//! A box whose top border and padding are zero passes the incoming strut on
//! to its first child, so parent and child margins collapse; likewise at the
//! bottom. Formatting-context roots (the root element, inline-blocks,
//! floats, absolutely positioned boxes, `flow-root`, tables, flex/grid
//! containers) stop collapsing.
//!
//! Floats live in the BFC's [`ExclusionSpace`]; block-level floats are
//! placed once the position of the following in-flow content is known.
//!
//! [CSS 2 §10.3.3, §10.6.3, §8.3.1]: https://www.w3.org/TR/CSS2/box.html#collapsing-margins

use crate::LayoutContext;
use crate::box_tree::{LayoutBox, LayoutBoxKind, Marker};
use crate::control;
use crate::flex;
use crate::float::{ExclusionSpace, FloatSide};
use crate::fragment::{BoxFragment, BoxKind, Fragment, MarkerFragment, Rect, TextFragment};
use crate::grid;
use crate::inline;
use crate::positioned::{self, OofCandidate};
use crate::replaced;
use crate::table;
use chrominos_css::properties::{BoxSizing, Clear, Display, TextAlign};
use chrominos_style::{ComputedStyle, LengthPercentageAuto};
use std::sync::Arc;

/// A set of adjoining vertical margins.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MarginStrut {
    pub(crate) positive: f32,
    pub(crate) negative: f32,
}

impl MarginStrut {
    /// A strut containing one margin.
    #[must_use]
    pub fn from_margin(m: f32) -> Self {
        let mut s = Self::default();
        s.append(m);
        s
    }

    /// Adds a margin to the set.
    pub fn append(&mut self, m: f32) {
        if m >= 0.0 {
            self.positive = self.positive.max(m);
        } else {
            self.negative = self.negative.min(m);
        }
    }

    /// The collapsed margin.
    #[must_use]
    pub fn resolve(&self) -> f32 {
        self.positive + self.negative
    }
}

/// The containing block for a child.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ContainingBlock {
    /// Content-box left edge.
    pub x: f32,
    /// Content-box width.
    pub width: f32,
    /// Content-box height, if definite.
    pub height: Option<f32>,
}

/// Inputs to [`layout_block`].
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BlockInput {
    /// The containing block (already narrowed by floats for BFC roots).
    pub cb: ContainingBlock,
    /// Where the previous sibling's border box ended.
    pub cursor_y: f32,
    /// Margins adjoining this box's top margin (previous sibling's bottom
    /// margin, and the parent's top margin when it collapses).
    pub incoming: MarginStrut,
    /// Whether the box establishes a new block formatting context.
    pub bfc_root: bool,
    /// Forced content width (shrink-to-fit and absolute positioning).
    pub width_override: Option<f32>,
    /// Forced content height (absolute positioning).
    pub height_override: Option<f32>,
    /// Lowest float bottom this box must clear: its border box may not
    /// start above it (CSS 2 §9.5.2).
    pub clearance_y: Option<f32>,
    /// Lay the box out at its content's height, ignoring `height` (a table
    /// cell: its specified height sizes the row instead, CSS 2 §17.5.3).
    pub natural_height: bool,
    /// The parent's `text-align` when it is `-webkit-center` or
    /// `-webkit-right`: a block-level child with space left over and no
    /// `auto` margin is centred or moved right in it (what `<center>` does
    /// to blocks; Blink's block alignment).
    pub align: Option<TextAlign>,
}

/// Output of [`layout_block`].
pub(crate) struct BlockOutput<'b> {
    pub fragment: BoxFragment,
    /// Bottom margin strut to collapse with what follows.
    pub end_strut: MarginStrut,
    /// The box is empty and all its margins collapsed through it.
    pub collapsed_through: bool,
    pub first_baseline: Option<f32>,
    pub last_baseline: Option<f32>,
    /// Absolutely positioned descendants whose containing block is further
    /// out.
    pub oof: Vec<OofCandidate<'b>>,
}

/// Output of [`layout_atomic`]: positioned with its *margin box* at (0, 0).
#[derive(Clone)]
pub(crate) struct AtomicLayout<'b> {
    pub fragment: BoxFragment,
    /// Margin-box width.
    pub width: f32,
    /// Margin-box height.
    pub height: f32,
    /// Baseline offset from the margin-box top.
    pub baseline: f32,
    /// Out-of-flow descendants (same coordinates as `fragment`).
    pub oof: Vec<OofCandidate<'b>>,
}

/// Resolved horizontal box metrics.
struct Horizontal {
    margin_left: f32,
    border_left: f32,
    border_right: f32,
    padding_left: f32,
    padding_right: f32,
    content_width: f32,
}

impl Horizontal {
    fn border_box_width(&self) -> f32 {
        self.border_left + self.padding_left + self.content_width + self.padding_right + self.border_right
    }
}

/// Converts a specified `width`/`height` into a content-box size.
fn to_content_size(style: &ComputedStyle, specified: Option<f32>, border_padding: f32) -> Option<f32> {
    specified.map(|v| match style.box_sizing {
        BoxSizing::ContentBox => v,
        BoxSizing::BorderBox => (v - border_padding).max(0.0),
    })
}

/// `b`'s `min-width` and `max-width`, an intrinsic keyword (CSS Sizing 3
/// §3.1) made the width it stands for: the content's min-content,
/// max-content or fit-content width in `box-sizing` terms. `avail` is the
/// containing block's width.
pub(crate) fn width_limits(ctx: &LayoutContext<'_>, b: &LayoutBox, avail: f32) -> (LengthPercentageAuto, LengthPercentageAuto) {
    use chrominos_css::properties::SizeKeyword;
    let s = &b.style;
    let k = s.size_keywords;
    if (k.min_width.is_none() && k.max_width.is_none()) || b.replaced.is_some() {
        return (s.min_width, s.max_width);
    }
    let bp = s.border_width[1] + s.border_width[3] + s.padding[1].resolve(avail) + s.padding[3].resolve(avail);
    let margins = s.margin[1].resolve(avail).unwrap_or(0.0) + s.margin[3].resolve(avail).unwrap_or(0.0);
    let size = |k: SizeKeyword| {
        let (min, max) = content_sizes(ctx, b);
        let w = match k {
            SizeKeyword::MinContent => min,
            SizeKeyword::MaxContent => max,
            SizeKeyword::FitContent => min.max((avail - bp - margins).max(0.0)).min(max),
            SizeKeyword::Stretch => (avail - bp - margins).max(0.0),
        };
        LengthPercentageAuto::Px(match s.box_sizing {
            BoxSizing::ContentBox => w,
            BoxSizing::BorderBox => w + bp,
        })
    };
    (k.min_width.map_or(s.min_width, size), k.max_width.map_or(s.max_width, size))
}

/// The content width `width: min-content | max-content | fit-content`
/// gives `b` (CSS Sizing 3 §3.1), within its `min-width` and `max-width`;
/// `None` without such a keyword. `avail` is the containing block's width.
pub(crate) fn keyword_width(ctx: &LayoutContext<'_>, b: &LayoutBox, avail: f32) -> Option<f32> {
    use chrominos_css::properties::SizeKeyword;
    let s = &b.style;
    let keyword = s.width_keyword?;
    if b.replaced.is_some() {
        return None;
    }
    let bp = s.border_width[1] + s.border_width[3] + s.padding[1].resolve(avail) + s.padding[3].resolve(avail);
    let margins = s.margin[1].resolve(avail).unwrap_or(0.0) + s.margin[3].resolve(avail).unwrap_or(0.0);
    let (min, max) = content_sizes(ctx, b);
    let mut w = match keyword {
        SizeKeyword::MinContent => min,
        SizeKeyword::MaxContent => max,
        SizeKeyword::FitContent => min.max((avail - bp - margins).max(0.0)).min(max),
        SizeKeyword::Stretch => (avail - bp - margins).max(0.0),
    };
    let (min_w, max_w) = width_limits(ctx, b, avail);
    if let Some(m) = to_content_size(s, max_w.resolve(avail), bp) {
        w = w.min(m);
    }
    if let Some(m) = to_content_size(s, min_w.resolve(avail), bp) {
        w = w.max(m);
    }
    Some(w)
}

/// The content height `stretch` (`-webkit-fill-available`) gives in the
/// block axis (CSS Sizing 4 §6.1): the containing block's height less the
/// box's margins, border and padding, when that height is definite;
/// otherwise `None`, and the property behaves as its initial value.
fn stretch_height(s: &ComputedStyle, k: Option<chrominos_css::properties::SizeKeyword>, cb: ContainingBlock, bp_v: f32) -> Option<f32> {
    if k != Some(chrominos_css::properties::SizeKeyword::Stretch) {
        return None;
    }
    let margins = s.margin[0].resolve(cb.width).unwrap_or(0.0) + s.margin[2].resolve(cb.width).unwrap_or(0.0);
    cb.height.map(|h| (h - margins - bp_v).max(0.0))
}

/// CSS 2 §10.3.3 (+ §10.4 min/max) for block-level, non-replaced boxes.
fn resolve_horizontal(
    style: &ComputedStyle,
    cb_width: f32,
    width_override: Option<f32>,
    (min_width, max_width): (LengthPercentageAuto, LengthPercentageAuto),
) -> Horizontal {
    let border_left = style.border_width[3];
    let border_right = style.border_width[1];
    let padding_left = style.padding[3].resolve(cb_width);
    let padding_right = style.padding[1].resolve(cb_width);
    let bp = border_left + border_right + padding_left + padding_right;
    let ml = style.margin[3].resolve(cb_width);
    let mr = style.margin[1].resolve(cb_width);

    let clamp = |w: f32| {
        let max = to_content_size(style, max_width.resolve(cb_width), bp);
        let min = to_content_size(style, min_width.resolve(cb_width), bp).unwrap_or(0.0);
        let w = max.map_or(w, |m| w.min(m));
        w.max(min)
    };

    if let Some(w) = width_override {
        return Horizontal { margin_left: ml.unwrap_or(0.0), border_left, border_right, padding_left, padding_right, content_width: w };
    }

    let specified = to_content_size(style, style.width.resolve(cb_width), bp);
    match specified {
        None => {
            let (ml, mr) = (ml.unwrap_or(0.0), mr.unwrap_or(0.0));
            let auto = (cb_width - ml - mr - bp).max(0.0);
            let w = clamp(auto);
            if (w - auto).abs() < f32::EPSILON {
                return Horizontal { margin_left: ml, border_left, border_right, padding_left, padding_right, content_width: w };
            }
            // min/max changed the width: re-solve margins as if specified.
            solve_margins(style, cb_width, w, bp, border_left, border_right, padding_left, padding_right)
        }
        Some(w) => solve_margins(style, cb_width, clamp(w), bp, border_left, border_right, padding_left, padding_right),
    }
}

#[allow(clippy::too_many_arguments)]
fn solve_margins(
    style: &ComputedStyle,
    cb_width: f32,
    w: f32,
    bp: f32,
    border_left: f32,
    border_right: f32,
    padding_left: f32,
    padding_right: f32,
) -> Horizontal {
    let ml = style.margin[3].resolve(cb_width);
    let mr = style.margin[1].resolve(cb_width);
    let free = cb_width - w - bp;
    // margin-right is implied by the others (it fills the remaining space).
    let margin_left = match (ml, mr) {
        (None, None) => (free / 2.0).max(0.0),
        (None, Some(r)) => free - r,
        // One auto right margin, or over-constrained (margin-right ignored, LTR).
        (Some(l), _) => l,
    };
    Horizontal { margin_left, border_left, border_right, padding_left, padding_right, content_width: w }
}

/// Whether a box establishes a new block formatting context (CSS 2
/// §9.4.1): floats, absolutely positioned boxes, inline-blocks, table cells
/// and captions, `flow-root`, and flex/grid/table containers.
pub(crate) fn establishes_bfc(b: &LayoutBox) -> bool {
    b.style.is_out_of_flow()
        // Multi-column containers (CSS Multi-column 1 §2).
        || ((b.style.multicol.0 || b.style.multicol.1) && b.kind == LayoutBoxKind::Block)
        // Scroll containers (not `overflow: clip`), CSS Overflow 3 §3.
        || (b.style.is_scroll_container() && b.kind == LayoutBoxKind::Block)
        || matches!(
            b.style.display,
            Display::FlowRoot
                | Display::Flex
                | Display::WebkitBox
                | Display::Grid
                | Display::Table
                | Display::InlineBlock
                | Display::TableCell
                | Display::TableCaption
        )
}

/// Places pending floats (a block-level float waits until the position of
/// the next in-flow content is known, as LayoutNG's "unpositioned floats"
/// do) and records their fragments.
fn place_floats<'b>(
    ctx: &LayoutContext<'_>,
    pending: &mut Vec<&'b LayoutBox>,
    y: f32,
    cb: ContainingBlock,
    space: &mut ExclusionSpace,
    children: &mut Vec<Fragment>,
    oof: &mut Vec<OofCandidate<'b>>,
) {
    for f in pending.drain(..) {
        let a = layout_atomic(ctx, f, cb.width, cb.height);
        let side = FloatSide::of(f.style.float).unwrap_or(FloatSide::Left);
        let min_y = space.clearance_y(f.style.clear).map_or(y, |c| c.max(y));
        let r = space.place_float(side, a.width, a.height, cb.x, cb.width, min_y);
        let mut frag = a.fragment;
        frag.translate(r.x, r.y);
        children.push(Fragment::Box(frag));
        let mut more = a.oof;
        positioned::translate_all(&mut more, r.x, r.y);
        oof.extend(more);
    }
}

/// Lays out a block-level box (CSS 2 §10.3.3, §10.6.3) in the block
/// formatting context whose floats are `space` (ignored when the box is a
/// BFC root, which gets its own).
pub(crate) fn layout_block<'b>(
    ctx: &LayoutContext<'_>,
    b: &'b LayoutBox,
    input: BlockInput,
    space: &mut ExclusionSpace,
) -> BlockOutput<'b> {
    crate::reuse::layout_block(ctx, b, input, space)
}

/// [`layout_block`] without the cross-pass cache ([`crate::reuse`]).
#[allow(clippy::too_many_lines)]
pub(crate) fn layout_block_fresh<'b>(
    ctx: &LayoutContext<'_>,
    b: &'b LayoutBox,
    input: BlockInput,
    space: &mut ExclusionSpace,
) -> BlockOutput<'b> {
    let s = &b.style;
    let cb = input.cb;
    let cursor_y = input.cursor_y;
    let is_table = matches!(s.display, Display::Table | Display::InlineTable);
    // `-webkit-line-clamp` (crate::clamp): a clamping box counts its lines;
    // a formatting context of its own does not add to its parent's count.
    let clamp_root = s.clamps && !is_table && b.replaced.is_none() && b.control.is_none();
    let _clamp_scope = crate::clamp::enter(match s.line_clamp {
        Some(n) if clamp_root => crate::clamp::Mode::Root(n),
        _ if input.bfc_root || establishes_bfc(b) => crate::clamp::Mode::Barrier,
        _ => crate::clamp::Mode::Inherit,
    });
    // Where the clamp's last line ends, if it is in this box: the box's
    // automatic height stops there.
    let mut clamp_end: Option<f32> = None;
    // A block-level table's width comes from its columns (CSS 2
    // §17.5.2.2); its margins are then solved as for a specified width.
    let table_width = (is_table && input.width_override.is_none())
        .then(|| table::used_width(ctx, b, cb.width))
        // A width keyword is a width from the content too: margins are
        // solved around it (`width: fit-content; margin: auto` centres).
        .or_else(|| if input.width_override.is_none() && b.control.is_none() { keyword_width(ctx, b, cb.width) } else { None });
    let replaced = b.replaced.map(|n| replaced::used_size(s, n, Some(cb.width), cb.height));
    let limits = width_limits(ctx, b, cb.width);
    let h = match (input.width_override, replaced) {
        // Block-level replaced: the used width, then §10.3.4 margins.
        (None, Some((w, _))) => {
            let h = resolve_horizontal(s, cb.width, Some(w), limits);
            let bp = h.border_left + h.border_right + h.padding_left + h.padding_right;
            solve_margins(s, cb.width, w, bp, h.border_left, h.border_right, h.padding_left, h.padding_right)
        }
        (None, None) if let Some(w) = table_width => {
            let h = resolve_horizontal(s, cb.width, Some(w), limits);
            let bp = h.border_left + h.border_right + h.padding_left + h.padding_right;
            solve_margins(s, cb.width, w, bp, h.border_left, h.border_right, h.padding_left, h.padding_right)
        }
        // Block-level form controls do not stretch: they shrink to fit.
        (None, None) if b.control.is_some() => resolve_horizontal(s, cb.width, control::auto_width(ctx, b, cb.width), limits),
        _ => resolve_horizontal(s, cb.width, input.width_override, limits),
    };
    let mut h = h;
    if let Some(align) = input.align
        && let (Some(_), Some(mr)) = (s.margin[3].resolve(cb.width), s.margin[1].resolve(cb.width))
    {
        let free = cb.width - (h.margin_left + h.border_left + h.padding_left + h.content_width + h.padding_right + h.border_right + mr);
        if free > 0.0 {
            h.margin_left += if align == TextAlign::WebkitCenter { free / 2.0 } else { free };
        }
    }
    let (bt, bb) = (s.border_width[0], s.border_width[2]);
    let (pt, pb) = (s.padding[0].resolve(cb.width), s.padding[2].resolve(cb.width));
    let mt = s.margin[0].resolve(cb.width).unwrap_or(0.0);
    let mb = s.margin[2].resolve(cb.width).unwrap_or(0.0);
    let bp_v = bt + bb + pt + pb;
    let specified_h = input
        .height_override
        .or(replaced.map(|r| r.1))
        .or_else(|| if input.natural_height { None } else { to_content_size(s, s.height.resolve_opt(cb.height), bp_v) })
        .or_else(|| if input.natural_height { None } else { stretch_height(s, s.size_keywords.height, cb, bp_v) })
        .or_else(|| control::intrinsic_height(ctx, b));
    let min_h = stretch_height(s, s.size_keywords.min_height, cb, bp_v)
        .or_else(|| to_content_size(s, s.min_height.resolve_opt(cb.height), bp_v))
        .unwrap_or(0.0);
    let max_h = stretch_height(s, s.size_keywords.max_height, cb, bp_v).or_else(|| to_content_size(s, s.max_height.resolve_opt(cb.height), bp_v));
    // `aspect-ratio` gives an auto height from the width (CSS Sizing 4
    // §5.1), of the box `box-sizing` names. The content may still make
    // the box taller unless it is a scroll container (§5.3, the
    // automatic minimum size).
    let ratio_h = match s.aspect_ratio {
        Some((_, r)) if specified_h.is_none() && b.replaced.is_none() && !is_table && b.control.is_none() && !input.natural_height => {
            Some(match s.box_sizing {
                BoxSizing::ContentBox => h.content_width / r,
                BoxSizing::BorderBox => (h.border_box_width() / r - bp_v).max(0.0),
            })
        }
        _ => None,
    };
    let ratio_grows = ratio_h.is_some() && !s.is_scroll_container() && s.min_height.is_auto();
    let specified_h = specified_h.or(ratio_h);

    let border_x = cb.x + h.margin_left;
    let content_x = border_x + h.border_left + h.padding_left;

    let mut own_space = ExclusionSpace::default();
    let space: &mut ExclusionSpace = if input.bfc_root { &mut own_space } else { space };

    let mut strut = input.incoming;
    strut.append(mt);
    let mut collapse_top = !input.bfc_root && bt == 0.0 && pt == 0.0;
    let mut border_y: Option<f32> = None;
    let mut child_strut = MarginStrut::default();
    match input.clearance_y {
        // Clearance: the box starts at the float bottom, and its margin no
        // longer collapses with the margins before it.
        Some(clear) if cursor_y + strut.resolve() < clear => {
            border_y = Some(clear);
            collapse_top = false;
        }
        _ if collapse_top => child_strut = strut,
        _ => border_y = Some(cursor_y + strut.resolve()),
    }
    let mut cursor = border_y.map_or(cursor_y, |y| y + bt + pt);

    // A multi-column container lays its content out one column wide and
    // then cuts it into columns.
    let columns = if is_table || s.is_flex_container() || s.is_grid_container() || b.replaced.is_some() || b.control.is_some() {
        None
    } else {
        crate::columns::Columns::of(s, h.content_width)
    };
    let flow_width = columns.map_or(h.content_width, |c| c.width);
    // An inline element holding blocks is laid out as a block (the
    // block-in-inline approximation), but is not the containing block of
    // those blocks, and neither is an anonymous block: their percentage
    // heights are of the nearest block container's (CSS 2 §10.5), as in
    // a list item's `<span>` around a card of `height: 100%`.
    let passes_height = b.replaced.is_none()
        && (b.kind == LayoutBoxKind::AnonymousBlock || (b.kind == LayoutBoxKind::Block && s.display == chrominos_css::properties::Display::Inline));
    let child_h = if passes_height { cb.height } else { specified_h };
    let child_cb = ContainingBlock { x: content_x, width: flow_width, height: if columns.is_some() { None } else { child_h } };
    let mut children: Vec<Fragment> = Vec::new();
    let mut oof: Vec<OofCandidate<'b>> = Vec::new();
    let mut first_baseline = None;
    let mut last_baseline = None;

    let mut table_height = None;
    if is_table {
        let y = cursor + child_strut.resolve();
        child_strut = MarginStrut::default();
        border_y.get_or_insert(y);
        let edges = [bt + pt, h.border_right + h.padding_right, bb + pb, h.border_left + h.padding_left];
        let ti = table::TableInput { x: content_x, y, width: h.content_width, height: specified_h, min_height: min_h, edges };
        let to = table::layout(ctx, b, &ti);
        children.extend(to.fragments);
        oof.extend(to.oof);
        first_baseline = to.first_baseline;
        last_baseline = to.first_baseline;
        // A table is never shorter than its rows.
        table_height = Some(to.content_height);
        cursor = y + to.content_height;
    } else if s.is_flex_container() {
        let y = cursor + child_strut.resolve();
        child_strut = MarginStrut::default();
        border_y.get_or_insert(y);
        let fi = flex::FlexInput { x: content_x, y, width: h.content_width, height: specified_h, min_height: min_h, max_height: max_h };
        let fo = flex::layout(ctx, b, &fi);
        children.extend(fo.fragments);
        oof.extend(fo.oof);
        first_baseline = fo.first_baseline;
        last_baseline = fo.first_baseline;
        cursor = y + fo.content_height;
    } else if s.is_grid_container() {
        let y = cursor + child_strut.resolve();
        child_strut = MarginStrut::default();
        border_y.get_or_insert(y);
        let gi = grid::GridInput { x: content_x, y, width: h.content_width, height: specified_h, min_height: min_h, max_height: max_h };
        let go = grid::layout(ctx, b, &gi);
        children.extend(go.fragments);
        oof.extend(go.oof);
        first_baseline = go.first_baseline;
        last_baseline = go.first_baseline;
        cursor = y + go.content_height;
    } else if b.has_inline_children() {
        let y = cursor + child_strut.resolve();
        let il = inline::layout(ctx, &b.children, s, flow_width, specified_h, (content_x, y), space);
        let has_content = il.has_content();
        clamp_end = il.clamp_height.map(|h| y + h);
        for mut f in il.fragments {
            f.translate(content_x, y);
            children.push(f);
        }
        let mut more = il.oof;
        positioned::translate_all(&mut more, content_x, y);
        oof.extend(more);
        if has_content {
            child_strut = MarginStrut::default();
            border_y.get_or_insert(y);
            first_baseline = il.first_baseline.map(|v| v + y);
            last_baseline = il.last_baseline.map(|v| v + y);
            cursor = y + il.height;
        }
    } else {
        let mut pending_floats: Vec<&'b LayoutBox> = Vec::new();
        let block_align = matches!(s.text_align, TextAlign::WebkitCenter | TextAlign::WebkitRight).then_some(s.text_align);
        for child in &b.children {
            if child.style.is_absolutely_positioned() {
                oof.push(OofCandidate {
                    b: child,
                    static_pos: (child_cb.x, cursor + child_strut.resolve()),
                    parent: None,
                    index: children.len(),
                    align: None,
                    area: None,
                });
                continue;
            }
            if child.style.is_floating() {
                pending_floats.push(child);
                continue;
            }
            // Where this child's border box would start without clearance.
            let mut hyp = child_strut;
            hyp.append(child.style.margin[0].resolve(child_cb.width).unwrap_or(0.0));
            let hyp_y = cursor + hyp.resolve();
            place_floats(ctx, &mut pending_floats, hyp_y, child_cb, space, &mut children, &mut oof);

            let clearance_y = space.clearance_y(child.style.clear);
            if border_y.is_none() && clearance_y.is_some_and(|c| hyp_y < c) {
                // CSS 2 §8.3.1: a child with clearance does not collapse its
                // top margin with its parent's, so the parent's top edge is
                // fixed by the margins before the child, not by the child's
                // cleared position.
                let y = cursor + child_strut.resolve();
                border_y = Some(y);
                cursor = y;
                child_strut = MarginStrut::default();
            }
            let child_bfc = establishes_bfc(child);
            let mut ccb = child_cb;
            if child_bfc && !space.is_empty() {
                // A new BFC may not overlap floats: it goes beside them.
                let top = clearance_y.map_or(hyp_y, |c| c.max(hyp_y));
                let (left, width) = space.opportunity(child_cb.x, child_cb.width, top, 0.0);
                ccb.x = left;
                ccb.width = width;
            }
            let child_input = BlockInput {
                cb: ccb,
                cursor_y: cursor,
                incoming: child_strut,
                bfc_root: child_bfc,
                clearance_y,
                align: block_align,
                ..BlockInput::default()
            };
            let clamped_before = clamp_end.is_some() || !crate::clamp::counting() || crate::clamp::reached();
            let mut out = layout_block(ctx, child, child_input, space);
            if !clamped_before && crate::clamp::reached() && !out.collapsed_through {
                clamp_end = Some(out.fragment.border_box.bottom());
            }
            child_strut = out.end_strut;
            let (dx, dy) = positioned::relative_offset(&child.style, child_cb.width, child_cb.height);
            out.fragment.translate(dx, dy);
            positioned::translate_all(&mut out.oof, dx, dy);
            oof.append(&mut out.oof);
            if out.collapsed_through {
                children.push(Fragment::Box(out.fragment));
                continue;
            }
            border_y.get_or_insert(out.fragment.border_box.y - dy);
            cursor = out.fragment.border_box.bottom() - dy;
            if first_baseline.is_none() {
                first_baseline = out.first_baseline;
            }
            if out.last_baseline.is_some() {
                last_baseline = out.last_baseline;
            }
            children.push(Fragment::Box(out.fragment));
        }
        let y = cursor + child_strut.resolve();
        place_floats(ctx, &mut pending_floats, y, child_cb, space, &mut children, &mut oof);
    }

    let auto_height = specified_h.is_none();
    let collapse_bottom = !input.bfc_root && bb == 0.0 && pb == 0.0 && auto_height && min_h <= 0.0;

    // List markers need a line even when the item is empty.
    let needs_marker_line = b.marker.is_some() && first_baseline.is_none();

    let resolved_border_y = border_y.or_else(|| {
        // Nothing in-flow was placed.
        if collapse_top && collapse_bottom && !needs_marker_line {
            None
        } else {
            let y = cursor + child_strut.resolve();
            child_strut = MarginStrut::default();
            cursor = y;
            Some(y)
        }
    });
    let float_bottom = if input.bfc_root { own_space.max_bottom() } else { None };

    let Some(border_y) = resolved_border_y else {
        // Empty box: top and bottom margins collapse through it.
        let y = cursor_y + strut.resolve();
        let mut end = child_strut;
        end.append(mb);
        let mut out = BlockOutput {
            fragment: BoxFragment {
                node: b.node,
                style: Arc::clone(s),
                kind: box_kind(b),
                border_box: Rect::new(border_x, y, h.border_box_width(), 0.0),
                children,
                replaced_content: None,
                control: b.control.clone(),
            },
            end_strut: end,
            collapsed_through: true,
            first_baseline: None,
            last_baseline: None,
            oof,
        };
        finish_positioned(ctx, &mut out);
        return out;
    };
    let content_y = border_y + bt + pt;

    if needs_marker_line {
        let (above, below) = inline::strut(ctx, s);
        first_baseline = Some(content_y + above);
        cursor = cursor.max(content_y + above + below);
    }
    if let (Some(marker), Some(baseline)) = (&b.marker, first_baseline) {
        children.insert(0, marker_fragment(ctx, s, marker, content_x, baseline));
    }

    let natural_h = match clamp_end {
        // The clamp's last line is in this box: it ends there.
        Some(end) => end - content_y,
        None if collapse_bottom => cursor - content_y,
        None => cursor + child_strut.resolve() - content_y,
    };
    if clamp_root && let Some(line) = crate::clamp::ellipsis_line() {
        crate::clamp::place_ellipsis(ctx, &mut children, &line);
    }
    // The lines after the clamp are scrollable overflow down to their line
    // boxes' bottom (text alone reaches only its glyphs' descent): a
    // zero-width anonymous box records that.
    if let Some(end) = clamp_end.filter(|&e| cursor > e + 0.01) {
        children.push(Fragment::Box(BoxFragment {
            node: None,
            style: Arc::new(s.inherit()),
            kind: BoxKind::Anonymous,
            border_box: Rect::new(content_x, end, 0.0, cursor - end),
            children: Vec::new(),
            replaced_content: None,
            control: None,
        }));
    }
    let (natural_h, float_bottom) = match columns {
        Some(cols) if children.iter().any(crate::columns::is_spanner) => {
            // `column-span: all` (CSS Multi-column 1 §6): the content
            // before a spanner is balanced in columns of its own, the
            // spanner is laid out across them, and the rest follows.
            let mut y = content_y;
            let mut segment: Vec<Fragment> = Vec::new();
            // The bottom margin of a spanner that the next one's top
            // margin collapses with.
            let mut after_spanner: Option<f32> = None;
            for f in std::mem::take(&mut children) {
                if !crate::columns::is_spanner(&f) {
                    segment.push(f);
                    continue;
                }
                let before = y;
                y = crate::columns::row(ctx, s, cols, &mut segment, content_x, y);
                children.append(&mut segment);
                let mt = if let Fragment::Box(k) = &f { k.style.margin[0].resolve(h.content_width).unwrap_or(0.0) } else { 0.0 };
                if let Some(mb) = after_spanner.filter(|_| y == before) {
                    y -= mb.min(mt).max(0.0);
                }
                let node = if let Fragment::Box(k) = &f { k.node } else { None };
                let Some(child) = b.children.iter().find(|c| c.node == node) else {
                    children.push(f);
                    continue;
                };
                let cb = ContainingBlock { x: content_x, width: h.content_width, height: None };
                let mut out = layout_block(
                    ctx,
                    child,
                    BlockInput { cb, cursor_y: y, bfc_root: true, ..BlockInput::default() },
                    &mut ExclusionSpace::default(),
                );
                let mb = child.style.margin[2].resolve(h.content_width).unwrap_or(0.0);
                y = out.fragment.border_box.bottom() + mb;
                after_spanner = Some(mb);
                oof.append(&mut out.oof);
                children.push(Fragment::Box(out.fragment));
            }
            y = crate::columns::row(ctx, s, cols, &mut segment, content_x, y);
            children.append(&mut segment);
            (y - content_y, None)
        }
        Some(cols) => {
            // The floats are part of what is cut into columns.
            let flow = float_bottom.map_or(natural_h, |fb| natural_h.max(fb - content_y));
            (crate::columns::fragment(ctx, s, cols, &mut children, content_x, content_y, flow, specified_h, max_h), None)
        }
        None => (natural_h, float_bottom),
    };
    // `container-type: size` applies size containment (CSS Conditional 5
    // §6.1, Containment 2 §3.2): the box's height is that of an empty box;
    // its content is laid out and overflows.
    let size_contained = s.container_type == chrominos_css::properties::ContainerType::Size && b.replaced.is_none() && !is_table;
    let natural_h = if size_contained { 0.0 } else { natural_h };
    let float_bottom = float_bottom.filter(|_| !size_contained);
    let mut content_h = table_height.or(specified_h).unwrap_or(natural_h);
    if ratio_grows {
        content_h = content_h.max(natural_h);
    }
    // BFC roots with auto height grow to contain their floats (CSS 2 §10.6.7).
    if auto_height && let Some(fb) = float_bottom {
        content_h = content_h.max(fb - content_y);
    }
    if let Some(max) = max_h {
        content_h = content_h.min(max);
    }
    // `max-height` / `min-height: min-content | max-content | fit-content`:
    // in the block axis each is the height of the content (CSS Sizing 3
    // §3.1, §5.1), so the box is no taller (no shorter) than its content.
    let content_height = float_bottom.filter(|_| auto_height).map_or(natural_h, |fb| natural_h.max(fb - content_y));
    let content_keyword = |k: Option<chrominos_css::properties::SizeKeyword>| k.is_some_and(|k| k != chrominos_css::properties::SizeKeyword::Stretch);
    if content_keyword(s.size_keywords.max_height) {
        content_h = content_h.min(content_height);
    }
    if content_keyword(s.size_keywords.min_height) {
        content_h = content_h.max(content_height);
    }
    content_h = content_h.max(min_h).max(0.0);
    // Text fields, buttons and selects centre their content vertically.
    if b.control.as_ref().is_some_and(|c| c.centers_content()) && content_h > natural_h {
        let dy = (content_h - natural_h) / 2.0;
        for c in &mut children {
            c.translate(0.0, dy);
        }
        first_baseline = first_baseline.map(|v| v + dy);
        last_baseline = last_baseline.map(|v| v + dy);
    }

    let end_strut = if collapse_bottom {
        let mut e = child_strut;
        e.append(mb);
        e
    } else {
        MarginStrut::from_margin(mb)
    };

    let mut out = BlockOutput {
        fragment: BoxFragment {
            node: b.node,
            style: Arc::clone(s),
            kind: box_kind(b),
            border_box: Rect::new(border_x, border_y, h.border_box_width(), bp_v + content_h),
            children,
            replaced_content: b.replaced.map(|_| Rect::new(content_x, content_y, h.content_width, content_h)),
            control: b.control.clone(),
        },
        end_strut,
        collapsed_through: false,
        first_baseline,
        last_baseline,
        oof,
    };
    finish_positioned(ctx, &mut out);
    out
}

/// A positioned box is the containing block of its absolutely positioned
/// descendants: lay them out against its padding box now that its size is
/// known. `fixed` candidates continue outwards to the viewport.
fn finish_positioned<'b>(ctx: &LayoutContext<'_>, out: &mut BlockOutput<'b>) {
    for c in &mut out.oof {
        if c.parent.is_none() {
            c.parent = out.fragment.node;
        }
    }
    let s = &out.fragment.style;
    // Positioned boxes contain absolute descendants; transformed boxes
    // contain fixed ones too (CSS Transforms 1 §2).
    let transformed = s.has_transform();
    if !(s.is_positioned() || transformed) || out.oof.is_empty() {
        return;
    }
    let bb = out.fragment.border_box;
    let w = &s.border_width;
    let padding_box = Rect::new(bb.x + w[3], bb.y + w[0], (bb.width - w[1] - w[3]).max(0.0), (bb.height - w[0] - w[2]).max(0.0));
    let (fixed, mine): (Vec<_>, Vec<_>) = std::mem::take(&mut out.oof).into_iter().partition(|c| c.is_fixed() && !transformed);
    out.oof = fixed;
    for c in &mine {
        let (frag, more) = positioned::layout_absolute(ctx, c, padding_box);
        positioned::attach(&mut out.fragment, c.parent, c.index, frag);
        out.oof.extend(more);
    }
}

fn box_kind(b: &LayoutBox) -> BoxKind {
    match b.kind {
        LayoutBoxKind::AnonymousBlock => BoxKind::Anonymous,
        LayoutBoxKind::AtomicInline => BoxKind::Atomic,
        _ => BoxKind::Block,
    }
}

/// Blink's padding between a symbol marker and the content (`kCMarkerPaddingPx`).
const MARKER_PADDING_PX: i32 = 7;

/// An outside list marker.
///
/// * Ordinal markers are text whose end touches the content edge.
/// * Symbol markers are shapes sized from the font ascent, reproducing
///   Blink's `ListMarker::RelativeSymbolMarkerRect` and
///   `InlineMarginsForOutside` integer arithmetic exactly.
fn marker_fragment(ctx: &LayoutContext<'_>, style: &Arc<ComputedStyle>, marker: &Marker, content_x: f32, baseline: f32) -> Fragment {
    let font = ctx.font_for(style);
    let metrics = ctx.fonts.metrics(font);
    match marker {
        Marker::Symbol(shape) => {
            #[allow(clippy::cast_possible_truncation)]
            let ascent = metrics.ascent as i32;
            let offset = ascent * 2 / 3;
            let bullet = (offset + 1) / 2;
            let margin_start = -offset - MARKER_PADDING_PX - 1;
            let y_in_marker = 3 * (ascent - offset) / 2;
            #[allow(clippy::cast_precision_loss)]
            let rect = Rect::new(
                content_x + margin_start as f32 + 1.0,
                baseline - metrics.ascent + y_in_marker as f32,
                bullet as f32,
                bullet as f32,
            );
            Fragment::Marker(MarkerFragment { style: Arc::clone(style), shape: *shape, rect })
        }
        Marker::Text(text) => {
            let run = ctx.fonts.shape(text, font);
            // Markers are not decorated by the list item's text-decoration.
            let mut marker_style = (**style).clone();
            marker_style.applied_text_decorations = chrominos_css::properties::TextDecorationLine::NONE;
            Fragment::Text(TextFragment {
                style: Arc::new(marker_style),
                font,
                metrics,
                origin: (content_x - run.width, baseline),
                decoration_width: 0.0,
                run,
                text: text.clone(),
                source: None,
            })
        }
    }
}

/// Lays out an atomic inline (`inline-block`) or a float with
/// shrink-to-fit width (CSS 2 §10.3.9, §10.3.5), positioned with its margin
/// box at (0, 0). A relative offset is already applied to the fragment.
pub(crate) fn layout_atomic<'b>(ctx: &LayoutContext<'_>, b: &'b LayoutBox, avail: f32, cb_height: Option<f32>) -> AtomicLayout<'b> {
    let s = &b.style;
    let content_width = if let Some(n) = b.replaced {
        Some(replaced::used_size(s, n, Some(avail), None).0)
    } else if s.width.is_auto() && b.control.is_some() {
        control::auto_width(ctx, b, avail)
    } else if let Some(w) = keyword_width(ctx, b, avail) {
        Some(w)
    } else if s.width.is_auto() {
        let bp = s.border_width[1] + s.border_width[3] + s.padding[1].resolve(avail) + s.padding[3].resolve(avail);
        let margins = s.margin[1].resolve(avail).unwrap_or(0.0) + s.margin[3].resolve(avail).unwrap_or(0.0);
        let (min, max) = content_sizes(ctx, b);
        let fit = (avail - bp - margins).max(0.0);
        // Shrink-to-fit, then `max-width` and `min-width` (CSS 2 §10.4).
        let mut w = min.max(fit).min(max);
        let (min_w, max_w) = width_limits(ctx, b, avail);
        if let Some(m) = to_content_size(s, max_w.resolve(avail), bp) {
            w = w.min(m);
        }
        if let Some(m) = to_content_size(s, min_w.resolve(avail), bp) {
            w = w.max(m);
        }
        Some(w)
    } else {
        None
    };
    let input = BlockInput {
        cb: ContainingBlock { x: 0.0, width: avail, height: cb_height },
        bfc_root: true,
        width_override: content_width,
        ..BlockInput::default()
    };
    let out = layout_block(ctx, b, input, &mut ExclusionSpace::default());
    let mt = s.margin[0].resolve(avail).unwrap_or(0.0);
    let mb = s.margin[2].resolve(avail).unwrap_or(0.0);
    let ml = s.margin[3].resolve(avail).unwrap_or(0.0);
    let mr = s.margin[1].resolve(avail).unwrap_or(0.0);
    let bb = out.fragment.border_box;
    let height = mt + bb.height + mb;
    let mut fragment = out.fragment;
    let mut oof = out.oof;
    // Percentages of `top`/`bottom` resolve against the containing block's
    // height when it is definite (CSS 2 §9.3.2), as for block boxes.
    let (dx, dy) = positioned::relative_offset(s, avail, cb_height);
    fragment.translate(dx, dy);
    positioned::translate_all(&mut oof, dx, dy);
    // A checkbox or radio button sits on the baseline with its border box;
    // a scroll container (e.g. a `<textarea>`) with its bottom margin edge
    // (CSS 2 §10.8.1).
    let baseline = match b.control.as_ref().map(|c| &c.kind) {
        Some(control::ControlKind::Checkbox | control::ControlKind::Radio) => mt + bb.height,
        // Only an inline-block: an inline flex or grid container keeps
        // its items' baseline whatever its `overflow` (Chrome; a button
        // styled `display: inline-flex; overflow: hidden` sits on the
        // line like its neighbours).
        _ if s.is_scroll_container() && !s.is_flex_container() && !s.is_grid_container() => height,
        _ => out.last_baseline.unwrap_or(height),
    };
    AtomicLayout { baseline, width: (ml + bb.width + mr).max(0.0), height, fragment, oof }
}

thread_local! {
    /// Min- and max-content sizes by box address, for one layout pass:
    /// they depend on the box alone, and nested flex, grid and shrink-to-fit
    /// layouts ask for the same ones again and again.
    static SIZES: std::cell::RefCell<std::collections::HashMap<usize, (f32, f32)>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Forgets remembered content sizes (see [`crate::flex::clear_cache`]).
pub(crate) fn clear_cache() {
    SIZES.with(|c| c.borrow_mut().clear());
}

/// Min-/max-content widths of `b`'s content box.
pub(crate) fn content_sizes(ctx: &LayoutContext<'_>, b: &LayoutBox) -> (f32, f32) {
    let key = std::ptr::from_ref(b) as usize;
    if let Some(s) = SIZES.with(|c| c.borrow().get(&key).copied()) {
        return s;
    }
    if let Some(s) = ctx.cache.and_then(|c| c.sizes(b)) {
        SIZES.with(|c| c.borrow_mut().insert(key, s));
        return s;
    }
    let mut s = content_sizes_uncached(ctx, b);
    // `aspect-ratio` with a definite height: that height's width is the
    // box's content size both ways (CSS Sizing 4 §5.1).
    if let Some((_, r)) = b.style.aspect_ratio
        && b.replaced.is_none()
        && b.style.width.is_auto()
        && let LengthPercentageAuto::Px(h) = b.style.height
    {
        let bp_h = b.style.border_width[1] + b.style.border_width[3] + b.style.padding[1].resolve(0.0) + b.style.padding[3].resolve(0.0);
        let w = match b.style.box_sizing {
            BoxSizing::ContentBox => h * r,
            BoxSizing::BorderBox => (h * r - bp_h).max(0.0),
        };
        s = (w, w);
    }
    SIZES.with(|c| c.borrow_mut().insert(key, s));
    if let Some(c) = ctx.cache {
        c.keep_sizes(b, s);
    }
    s
}

fn content_sizes_uncached(ctx: &LayoutContext<'_>, b: &LayoutBox) -> (f32, f32) {
    // A query container (`container-type: inline-size` or `size`) has the
    // inline size containment of its type: its min- and max-content
    // widths are those of an empty box (CSS Conditional 5 §6.1,
    // Containment 2 §3.2-3.3), so a shrink-to-fit one is as narrow as its
    // padding and border.
    if b.style.container_type != chrominos_css::properties::ContainerType::Normal && b.replaced.is_none() && b.control.is_none() {
        return (0.0, 0.0);
    }
    if b.style.is_flex_container() {
        return flex::intrinsic(ctx, b);
    }
    if b.style.is_grid_container() {
        return grid::intrinsic(ctx, b);
    }
    if matches!(b.style.display, Display::Table | Display::InlineTable) {
        return table::intrinsic(ctx, b);
    }
    if let Some(n) = b.replaced {
        let w = replaced::used_size(&b.style, n, None, None).0;
        return (w, w);
    }
    if let Some(w) = control::intrinsic_width(ctx, b) {
        return (w, w);
    }
    if b.has_inline_children() {
        return inline::intrinsic(ctx, &b.children, &b.style);
    }
    // Adjacent floats sit side by side, so their max-content contributions
    // add up until cleared (as in Blink's `ComputeBlockIntrinsicSizes`).
    let (mut min, mut max) = (0.0f32, 0.0f32);
    let (mut left, mut right) = (0.0f32, 0.0f32);
    for c in b.children.iter().filter(|c| !c.style.is_absolutely_positioned()) {
        let (cmin, cmax) = contribution(ctx, c);
        min = min.max(cmin);
        let clear = c.style.clear;
        if matches!(clear, Clear::Left | Clear::Both) {
            left = 0.0;
        }
        if matches!(clear, Clear::Right | Clear::Both) {
            right = 0.0;
        }
        match FloatSide::of(c.style.float) {
            Some(FloatSide::Left) => left += cmax,
            Some(FloatSide::Right) => right += cmax,
            None => {
                max = max.max(cmax);
                continue;
            }
        }
        max = max.max(left + right);
    }
    (min, max)
}

/// Min-/max-content contributions of `b` (margin box), CSS Sizing 3 §5.
pub(crate) fn contribution(ctx: &LayoutContext<'_>, b: &LayoutBox) -> (f32, f32) {
    let (min, max) = contribution_uncompressed(ctx, b);
    // A replaced element whose width or max-width is a percentage can be
    // squeezed to nothing: its min-content contribution is zero (CSS
    // Sizing 3 §5.2.2, Blink's `LayoutReplaced::ComputeIntrinsicLogicalWidths`).
    // `img { max-width: 100% }` then lets its flex item or table cell shrink.
    let s = &b.style;
    let percent = |l: LengthPercentageAuto| matches!(l, LengthPercentageAuto::Percent(_) | LengthPercentageAuto::Calc { .. });
    if b.replaced.is_some() && (percent(s.width) || percent(s.max_width)) {
        let fixed = |l: LengthPercentageAuto| if let LengthPercentageAuto::Px(v) = l { v } else { 0.0 };
        let edges = fixed(s.margin[1])
            + fixed(s.margin[3])
            + s.border_width[1]
            + s.border_width[3]
            + s.padding[1].resolve(0.0)
            + s.padding[3].resolve(0.0);
        return (edges.min(min), max);
    }
    (min, max)
}

fn contribution_uncompressed(ctx: &LayoutContext<'_>, b: &LayoutBox) -> (f32, f32) {
    let s = &b.style;
    let fixed = |l: LengthPercentageAuto| match l {
        LengthPercentageAuto::Px(v) => v,
        _ => 0.0,
    };
    // Percentages of the (unknown) containing block count as 0.
    let pad = |i: usize| s.padding[i].resolve(0.0);
    let bp = s.border_width[1] + s.border_width[3] + pad(1) + pad(3);
    let mbp = fixed(s.margin[1]) + fixed(s.margin[3]) + bp;
    // In content-box terms: with `box-sizing: border-box` the limits
    // include the border and padding added below. A fixed `width` is
    // limited by them too (CSS 2 §10.4: `max-width`, then `min-width`),
    // as Chrome sizes `width: 20px; min-width: 56px` to 56px.
    let (mut min, mut max) = match s.width {
        LengthPercentageAuto::Px(w) => {
            let w = to_content_size(s, Some(w), bp).unwrap_or(w);
            (w, w)
        }
        _ => content_sizes(ctx, b),
    };
    let (min_w, max_w) = width_limits(ctx, b, 0.0);
    if let LengthPercentageAuto::Px(m) = max_w {
        let m = to_content_size(s, Some(m), bp).unwrap_or(m);
        min = min.min(m);
        max = max.min(m);
    }
    if let LengthPercentageAuto::Px(m) = min_w {
        let m = to_content_size(s, Some(m), bp).unwrap_or(m);
        min = min.max(m);
        max = max.max(m);
    }
    (min + mbp, max + mbp)
}

/// [`contribution`] for a table cell: a specified width never makes the
/// cell narrower than its content (CSS Tables 3 §3.8.2: the cell's
/// min-content width is its content's; the width only raises the
/// max-content width).
pub(crate) fn cell_contribution(ctx: &LayoutContext<'_>, b: &LayoutBox) -> (f32, f32) {
    let s = &b.style;
    let LengthPercentageAuto::Px(w) = s.width else { return contribution(ctx, b) };
    let bp = s.border_width[1] + s.border_width[3] + s.padding[1].resolve(0.0) + s.padding[3].resolve(0.0);
    let w = to_content_size(s, Some(w), bp).unwrap_or(w);
    let (min, _) = content_sizes(ctx, b);
    (min + bp, w.max(min) + bp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strut_collapses_positive_and_negative() {
        let mut s = MarginStrut::default();
        s.append(10.0);
        s.append(20.0);
        s.append(-5.0);
        s.append(-8.0);
        assert_eq!(s.resolve(), 12.0);
    }
}
