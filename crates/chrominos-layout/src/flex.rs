//! Flex layout (CSS Flexible Box Layout 1 §9, Blink's `FlexLayoutAlgorithm`).
//!
//! The algorithm, per flex container:
//!
//! 1. Collect in-flow children as items, sorted by `order` (§5.4).
//! 2. Determine each item's *flex base size* and *hypothetical main size*
//!    (§9.2), including the automatic minimum size (§4.5).
//! 3. Collect items into lines (§9.3).
//! 4. Resolve flexible lengths (§9.7): grow or shrink with min/max
//!    violations frozen iteratively.
//! 5. Lay out each item at its main size; its cross size and the line's
//!    cross size follow (§9.4), including baseline alignment.
//! 6. Distribute free space: auto margins and `justify-content` on the main
//!    axis, `align-content` between lines, `align-self` within a line, and
//!    `stretch` (§9.5, §9.6).
//!
//! Reverse directions and `wrap-reverse` mirror the forward layout.

use crate::LayoutContext;
use crate::block::{self, BlockInput, BlockOutput, ContainingBlock};
use crate::box_tree::LayoutBox;
use crate::float::ExclusionSpace;
use crate::fragment::Fragment;
use crate::positioned::{self, OofCandidate};
use crate::replaced;
use chrominos_css::properties::BoxSizing;
use chrominos_style::{ComputedStyle, ContentAlignment, FlexWrap, ItemAlignment, LengthPercentageAuto};

/// The flex container's content box, as known before its items are laid out.
pub(crate) struct FlexInput {
    /// Content-box left edge.
    pub x: f32,
    /// Content-box top edge.
    pub y: f32,
    /// Content-box width (always definite).
    pub width: f32,
    /// Content-box height, if definite.
    pub height: Option<f32>,
    /// Minimum content-box height.
    pub min_height: f32,
    /// Maximum content-box height.
    pub max_height: Option<f32>,
}

/// Laid-out flex items.
pub(crate) struct FlexOutput<'b> {
    pub fragments: Vec<Fragment>,
    /// The content height the items need (before the container's own
    /// min/max clamping).
    pub content_height: f32,
    pub first_baseline: Option<f32>,
    pub oof: Vec<OofCandidate<'b>>,
}

struct Item<'b> {
    b: &'b LayoutBox,
    /// Margins `[top, right, bottom, left]`; `None` = `auto`.
    margin: [Option<f32>; 4],
    /// Border + padding along the main / cross axis.
    bp_main: f32,
    bp_cross: f32,
    /// Flex base size and hypothetical main size (content box).
    base: f32,
    hyp: f32,
    min_main: f32,
    max_main: f32,
    /// Resolved main size (content box).
    target: f32,
    frozen: bool,
    /// Column containers: the item's content width, fixed before the main
    /// axis is resolved.
    cross_hint: Option<f32>,
    out: Option<BlockOutput<'b>>,
    /// Outer cross size and baseline offset from the cross-start margin edge.
    outer_cross: f32,
    ascent: f32,
}

impl Item<'_> {
    fn margins_main(&self, row: bool) -> (Option<f32>, Option<f32>) {
        if row { (self.margin[3], self.margin[1]) } else { (self.margin[0], self.margin[2]) }
    }

    fn margins_cross(&self, row: bool) -> (Option<f32>, Option<f32>) {
        if row { (self.margin[0], self.margin[2]) } else { (self.margin[3], self.margin[1]) }
    }

    /// Main-axis margins + border + padding (auto margins as 0).
    fn extra_main(&self, row: bool) -> f32 {
        let (s, e) = self.margins_main(row);
        self.bp_main + s.unwrap_or(0.0) + e.unwrap_or(0.0)
    }

    fn align(&self, container: &ComputedStyle) -> ItemAlignment {
        match self.b.style.align_self {
            ItemAlignment::Auto => container.align_items,
            a => a,
        }
    }

    fn flex_factor(&self, growing: bool) -> f32 {
        if growing { self.b.style.flex_grow } else { self.b.style.flex_shrink }
    }
}

fn to_content(style: &ComputedStyle, v: f32, bp: f32) -> f32 {
    match style.box_sizing {
        BoxSizing::ContentBox => v,
        BoxSizing::BorderBox => (v - bp).max(0.0),
    }
}

/// Lays out an item as an independent formatting context at the given
/// content size, with its margin box at (`cb.x`, 0).
/// A flex item's layout for given sizes, kept for the rest of the pass.
#[derive(Clone)]
struct CachedItem {
    fragment: crate::fragment::BoxFragment,
    end_strut: block::MarginStrut,
    collapsed_through: bool,
    first_baseline: Option<f32>,
    last_baseline: Option<f32>,
}

/// The box (by address: the box tree does not change during a pass) and
/// the sizes it was laid out with.
type ItemKey = (usize, u32, u32, Option<u32>, u32, Option<u32>);

thread_local! {
    /// Flex items are laid out more than once (measured, laid out, then
    /// stretched), and every nested flex container does the same, so
    /// without remembering results the work grows with 3^depth (Facebook's
    /// deeply nested flex boxes never finished). Chromium's LayoutNG keeps
    /// the same kind of cache on each box.
    static ITEMS: std::cell::RefCell<std::collections::HashMap<ItemKey, CachedItem>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Forgets every remembered item layout: at the start and end of a layout
/// pass, when box addresses may be reused.
pub(crate) fn clear_cache() {
    ITEMS.with(|c| c.borrow_mut().clear());
}

fn layout_item<'b>(ctx: &LayoutContext<'_>, b: &'b LayoutBox, cb: ContainingBlock, width: f32, height: Option<f32>) -> BlockOutput<'b> {
    // Replaced items keep their aspect ratio when only the width is known.
    let height = height.or_else(|| {
        let (nw, nh) = b.replaced?;
        (b.style.height.is_auto() && nw > 0.0).then(|| width * nh / nw)
    });
    let key = (
        std::ptr::from_ref(b) as usize,
        cb.x.to_bits(),
        cb.width.to_bits(),
        cb.height.map(f32::to_bits),
        width.to_bits(),
        height.map(f32::to_bits),
    );
    if let Some(c) = ITEMS.with(|m| m.borrow().get(&key).cloned()) {
        return BlockOutput {
            fragment: c.fragment,
            end_strut: c.end_strut,
            collapsed_through: c.collapsed_through,
            first_baseline: c.first_baseline,
            last_baseline: c.last_baseline,
            oof: Vec::new(),
        };
    }
    let input = BlockInput { cb, bfc_root: true, width_override: Some(width), height_override: height, ..BlockInput::default() };
    let out = block::layout_block(ctx, b, input, &mut ExclusionSpace::default());
    // Results that still carry absolutely positioned descendants (which
    // borrow the box tree) are not kept.
    if out.oof.is_empty() {
        let c = CachedItem {
            fragment: out.fragment.clone(),
            end_strut: out.end_strut,
            collapsed_through: out.collapsed_through,
            first_baseline: out.first_baseline,
            last_baseline: out.last_baseline,
        };
        ITEMS.with(|m| m.borrow_mut().insert(key, c));
    }
    out
}

/// `b` laid out at `width` with the height of its content, whatever its
/// own `height` says.
fn natural_item<'b>(ctx: &LayoutContext<'_>, b: &'b LayoutBox, cb: ContainingBlock, width: f32) -> BlockOutput<'b> {
    let input = BlockInput { cb, bfc_root: true, width_override: Some(width), natural_height: true, ..BlockInput::default() };
    block::layout_block(ctx, b, input, &mut ExclusionSpace::default())
}

/// Content height of an item's border box minus border/padding.
fn content_height(out: &BlockOutput<'_>, bp: f32) -> f32 {
    (out.fragment.border_box.height - bp).max(0.0)
}

/// Runs flex layout for the children of `b`.
#[allow(clippy::too_many_lines)]
pub(crate) fn layout<'b>(ctx: &LayoutContext<'_>, b: &'b LayoutBox, input: &FlexInput) -> FlexOutput<'b> {
    let cs = &b.style;
    let row = cs.flex_direction.is_row();
    let cb = ContainingBlock { x: 0.0, width: input.width, height: input.height };
    let mut oof = Vec::new();

    // --- 1. items ----------------------------------------------------------
    let mut children: Vec<&'b LayoutBox> = Vec::new();
    for c in &b.children {
        if c.style.is_absolutely_positioned() {
            oof.push(OofCandidate { b: c, static_pos: (input.x, input.y), parent: None, index: children.len(), align: None, area: None });
        } else {
            children.push(c);
        }
    }
    children.sort_by_key(|c| c.style.order);

    // --- 2. flex base and hypothetical main sizes ---------------------------
    let main_avail = if row { Some(input.width) } else { input.height };
    let mut items: Vec<Item<'b>> = children
        .into_iter()
        .map(|c| {
            let s = &c.style;
            let w = input.width;
            let margin = [0, 1, 2, 3].map(|i| s.margin[i].resolve(w));
            let bp_h = s.border_width[1] + s.border_width[3] + s.padding[1].resolve(w) + s.padding[3].resolve(w);
            let bp_v = s.border_width[0] + s.border_width[2] + s.padding[0].resolve(w) + s.padding[2].resolve(w);
            let (bp_main, bp_cross) = if row { (bp_h, bp_v) } else { (bp_v, bp_h) };
            let mut item = Item {
                b: c,
                margin,
                bp_main,
                bp_cross,
                base: 0.0,
                hyp: 0.0,
                min_main: 0.0,
                max_main: f32::INFINITY,
                target: 0.0,
                frozen: false,
                cross_hint: None,
                out: None,
                outer_cross: 0.0,
                ascent: 0.0,
            };
            let (min_w, max_w) = block::width_limits(ctx, c, w);
            let (main_prop, min_prop, max_prop) = if row { (s.width, min_w, max_w) } else { (s.height, s.min_height, s.max_height) };
            // `stretch` in the main axis (CSS Sizing 4 §6.1): the
            // container's inner size less the item's margins, border and
            // padding, as its flex base size; then it flexes as any other.
            let main_keyword = if row { s.width_keyword } else { s.size_keywords.height };
            let stretch_main = (main_keyword == Some(chrominos_css::properties::SizeKeyword::Stretch) && c.replaced.is_none())
                .then(|| {
                    let (ms, me) = item.margins_main(row);
                    main_avail.map(|m| (m - ms.unwrap_or(0.0) - me.unwrap_or(0.0) - bp_main).max(0.0))
                })
                .flatten();
            let specified_size = main_prop.resolve_opt(main_avail).map(|v| to_content(s, v, bp_main));
            let specified_main = specified_size.or(stretch_main);
            let basis = match s.flex_basis {
                LengthPercentageAuto::Auto => None,
                l => l.resolve_opt(main_avail).map(|v| to_content(s, v, bp_main)),
            }
            .or(specified_main);

            // The content-based size along the main axis.
            let content_main: f32 = if row {
                match c.replaced {
                    Some(n) => replaced::used_size(s, n, Some(w), input.height).0,
                    // A `-webkit-box` sizes its items to fit the box, as
                    // Chrome does (shrink-to-fit, not max-content).
                    None if cs.is_legacy_box() => {
                        let (mcs, mce) = item.margins_main(true);
                        let avail = (w - mcs.unwrap_or(0.0) - mce.unwrap_or(0.0) - bp_h).max(0.0);
                        let (min, max) = block::content_sizes(ctx, c);
                        min.max(avail).min(max)
                    }
                    None => block::content_sizes(ctx, c).1,
                }
            } else {
                let (mcs, mce) = item.margins_cross(false);
                let avail = (w - mcs.unwrap_or(0.0) - mce.unwrap_or(0.0) - bp_h).max(0.0);
                let width = match s.width.resolve(w) {
                    Some(v) => to_content(s, v, bp_h),
                    None if c.replaced.is_some() => replaced::used_size(s, c.replaced.unwrap_or_default(), Some(w), input.height).0,
                    None if matches!(item.align(cs), ItemAlignment::Stretch | ItemAlignment::Normal) && mcs.is_some() && mce.is_some() => {
                        avail
                    }
                    None => {
                        let (min, max) = block::content_sizes(ctx, c);
                        min.max(avail).min(max)
                    }
                };
                let max_w = max_w.resolve(w).map(|v| to_content(s, v, bp_h));
                let min_w = min_w.resolve(w).map_or(0.0, |v| to_content(s, v, bp_h));
                let width = max_w.map_or(width, |m| width.min(m)).max(min_w);
                item.cross_hint = Some(width);
                // The content's height, which a stretched item's
                // automatic minimum comes from (§4.5).
                if specified_main.is_some() {
                    // The base size is the specified (or stretched) height;
                    // what is measured here is the content, which the
                    // automatic minimum comes from (§4.5): without the
                    // item's own height, so an empty `height: 20px` item
                    // may shrink to 0, as in Chrome.
                    content_height(&natural_item(ctx, c, cb, width), bp_v)
                } else {
                    content_height(&layout_item(ctx, c, cb, width, None), bp_v)
                }
            };
            item.base = basis.unwrap_or(content_main);
            item.max_main = max_prop.resolve_opt(main_avail).map_or(f32::INFINITY, |v| to_content(s, v, bp_main));
            item.min_main = match min_prop {
                // Automatic minimum size (§4.5): the content size
                // suggestion, capped by a specified size.
                // Scroll containers have no automatic minimum (§4.5).
                LengthPercentageAuto::Auto if s.is_scroll_container() => 0.0,
                LengthPercentageAuto::Auto => {
                    let content_min = if row {
                        match c.replaced {
                            Some(n) => replaced::used_size(s, n, Some(w), input.height).0,
                            None => block::content_sizes(ctx, c).0,
                        }
                    } else {
                        content_main
                    };
                    specified_main.map_or(content_min, |v| content_min.min(v)).min(item.max_main)
                }
                l => l.resolve_opt(main_avail).map_or(0.0, |v| to_content(s, v, bp_main)),
            };
            item.hyp = item.base.min(item.max_main).max(item.min_main);
            item
        })
        .collect();

    // --- 3. lines ----------------------------------------------------------
    // Percentage gaps against an indefinite height resolve to zero.
    let row_gap = cs.row_gap.resolve(input.height.unwrap_or(0.0));
    let (gap_main, gap_cross) =
        if row { (cs.column_gap.resolve(input.width), row_gap) } else { (row_gap, cs.column_gap.resolve(input.width)) };
    let wrap = cs.flex_wrap != FlexWrap::NoWrap;
    let break_avail =
        main_avail.map_or(f32::INFINITY, |a| a.min(if row { f32::INFINITY } else { input.max_height.unwrap_or(f32::INFINITY) }));
    let mut lines: Vec<std::ops::Range<usize>> = Vec::new();
    let mut start = 0;
    let mut used = 0.0;
    for (i, it) in items.iter().enumerate() {
        let outer = it.hyp + it.extra_main(row);
        if wrap && i > start && used + gap_main + outer > break_avail {
            lines.push(start..i);
            start = i;
            used = outer;
        } else {
            used += if i > start { gap_main + outer } else { outer };
        }
    }
    if start < items.len() || lines.is_empty() {
        lines.push(start..items.len());
    }

    // The container's inner main size.
    let container_main = match main_avail {
        Some(a) => a,
        None => {
            let longest = lines
                .iter()
                .map(|l| {
                    items[l.clone()].iter().map(|it| it.hyp + it.extra_main(row)).sum::<f32>()
                        + gap_main * (l.len().saturating_sub(1)) as f32
                })
                .fold(0.0, f32::max);
            longest.min(input.max_height.unwrap_or(f32::INFINITY)).max(input.min_height)
        }
    };

    // --- 4. resolve flexible lengths ------------------------------------------
    for l in &lines {
        resolve_flexible_lengths(&mut items[l.clone()], container_main, gap_main, row);
    }

    // --- 5. cross sizes ----------------------------------------------------
    for it in &mut items {
        let out = if row {
            layout_item(ctx, it.b, cb, it.target, None)
        } else {
            layout_item(ctx, it.b, cb, it.cross_hint.unwrap_or(0.0), Some(it.target))
        };
        let bb = out.fragment.border_box;
        let (cs_m, ce_m) = it.margins_cross(row);
        let (ms, me) = (cs_m.unwrap_or(0.0), ce_m.unwrap_or(0.0));
        it.outer_cross = ms + if row { bb.height } else { bb.width } + me;
        // Baseline from the cross-start margin edge (synthesised from the
        // border-box bottom when the item has none).
        it.ascent = if row { out.first_baseline.map_or(ms + bb.height, |v| v - bb.y + ms) } else { 0.0 };
        it.out = Some(out);
    }
    let baseline_aligned = |it: &Item<'_>| row && it.align(cs) == ItemAlignment::Baseline && it.margins_cross(row).0.is_some();
    let mut line_cross: Vec<f32> = lines
        .iter()
        .map(|l| {
            let group = &items[l.clone()];
            let (mut max_a, mut max_d, mut max_o) = (0.0f32, 0.0f32, 0.0f32);
            for it in group {
                if baseline_aligned(it) {
                    max_a = max_a.max(it.ascent);
                    max_d = max_d.max(it.outer_cross - it.ascent);
                } else {
                    max_o = max_o.max(it.outer_cross);
                }
            }
            max_o.max(max_a + max_d)
        })
        .collect();
    let lines_total = |lc: &[f32]| lc.iter().sum::<f32>() + gap_cross * (lc.len().saturating_sub(1)) as f32;
    let container_cross = if row {
        input.height.unwrap_or_else(|| lines_total(&line_cross).min(input.max_height.unwrap_or(f32::INFINITY)).max(input.min_height))
    } else {
        input.width
    };
    if !wrap && let Some(lc) = line_cross.first_mut() {
        // Single-line containers: the line fills the container (§9.4.8).
        *lc = container_cross;
    }

    // --- 6a. align-content ----------------------------------------------------
    let free_cross = container_cross - lines_total(&line_cross);
    let n_lines = line_cross.len();
    let (mut line_pos, mut line_between) = (0.0, 0.0);
    if wrap {
        match distribute(cs.align_content, free_cross, n_lines, true) {
            Distribution::Stretch => {
                if free_cross > 0.0 {
                    for lc in &mut line_cross {
                        *lc += free_cross / n_lines as f32;
                    }
                }
            }
            Distribution::Offsets(s, b) => (line_pos, line_between) = (s, b),
        }
    }

    // --- 6b. stretch, then place ---------------------------------------------
    let reverse_main = cs.flex_direction.is_reverse();
    let reverse_cross = cs.flex_wrap == FlexWrap::WrapReverse;
    let mut fragments = Vec::new();
    let mut first_baseline: Option<f32> = None;
    for (li, l) in lines.iter().enumerate() {
        let lc = line_cross[li];
        let max_ascent = items[l.clone()].iter().filter(|it| baseline_aligned(it)).map(|it| it.ascent).fold(0.0, f32::max);

        // Main-axis free space: auto margins first, then justify-content.
        let group = &items[l.clone()];
        let outer_sum: f32 = group.iter().map(|it| it.target + it.extra_main(row)).sum();
        let free = container_main - outer_sum - gap_main * (group.len().saturating_sub(1)) as f32;
        let auto_margins: usize = group
            .iter()
            .map(|it| {
                let (s, e) = it.margins_main(row);
                usize::from(s.is_none()) + usize::from(e.is_none())
            })
            .sum();
        let auto_margin = if auto_margins > 0 && free > 0.0 { free / auto_margins as f32 } else { 0.0 };
        let (mut pos, between) = if auto_margins > 0 {
            (0.0, 0.0)
        } else {
            match distribute(cs.justify_content, free, group.len(), false) {
                Distribution::Offsets(s, b) => (s, b),
                Distribution::Stretch => (0.0, 0.0),
            }
        };

        for it in &mut items[l.clone()] {
            // Items are placed from the main-start edge and mirrored below:
            // in a reverse direction that edge is the right (or bottom),
            // where the item's right (bottom) margin goes.
            let (ms, me) = it.margins_main(row);
            let (ms, me) = if reverse_main { (me, ms) } else { (ms, me) };
            let ms = ms.unwrap_or(auto_margin);
            let me = me.unwrap_or(auto_margin);
            let border_main_size = it.target + it.bp_main;
            let main_start = pos + ms;
            pos += ms + border_main_size + me + gap_main + between;

            // Cross axis.
            let align = it.align(cs);
            let (cms, cme) = it.margins_cross(row);
            let (cms, cme) = if reverse_cross { (cme, cms) } else { (cms, cme) };
            let stretch = matches!(align, ItemAlignment::Stretch | ItemAlignment::Normal)
                && cms.is_some()
                && cme.is_some()
                && if row { it.b.style.height.is_auto() } else { it.b.style.width.is_auto() };
            if stretch {
                let s = &it.b.style;
                let (min_c, max_c) = if row { (s.min_height, s.max_height) } else { block::width_limits(ctx, it.b, input.width) };
                let basis = if row { input.height } else { Some(input.width) };
                let mut size = (lc - cms.unwrap_or(0.0) - cme.unwrap_or(0.0) - it.bp_cross).max(0.0);
                if let Some(m) = max_c.resolve_opt(basis) {
                    size = size.min(to_content(s, m, it.bp_cross));
                }
                size = size.max(min_c.resolve_opt(basis).map_or(0.0, |m| to_content(s, m, it.bp_cross)));
                let current = it.outer_cross - cms.unwrap_or(0.0) - cme.unwrap_or(0.0) - it.bp_cross;
                if (size - current).abs() > 0.001 {
                    let out = if row {
                        layout_item(ctx, it.b, cb, it.target, Some(size))
                    } else {
                        layout_item(ctx, it.b, cb, size, Some(it.target))
                    };
                    it.out = Some(out);
                }
                it.outer_cross = cms.unwrap_or(0.0) + size + it.bp_cross + cme.unwrap_or(0.0);
            }
            let cross_free = lc - it.outer_cross;
            let cross_offset = match (cms, cme) {
                (None, None) => cross_free.max(0.0) / 2.0,
                (None, Some(_)) => cross_free.max(0.0),
                (Some(_), None) => 0.0,
                (Some(_), Some(_)) => match align {
                    ItemAlignment::FlexEnd => cross_free,
                    ItemAlignment::Center => cross_free / 2.0,
                    ItemAlignment::Baseline if row => max_ascent - it.ascent,
                    _ => 0.0,
                },
            };
            let border_cross_start = line_pos + cross_offset + cms.unwrap_or(0.0);

            let Some(mut out) = it.out.take() else { continue };
            let bb = out.fragment.border_box;
            let border_cross_size = if row { bb.height } else { bb.width };
            // Mirror for reverse directions.
            let main = if reverse_main { container_main - main_start - border_main_size } else { main_start };
            let cross = if reverse_cross { container_cross - border_cross_start - border_cross_size } else { border_cross_start };
            let (x, y) = if row { (input.x + main, input.y + cross) } else { (input.x + cross, input.y + main) };
            let (rx, ry) = positioned::relative_offset(&it.b.style, input.width, input.height);
            let (dx, dy) = (x - bb.x + rx, y - bb.y + ry);
            out.fragment.translate(dx, dy);
            positioned::translate_all(&mut out.oof, dx, dy);
            if first_baseline.is_none() && li == 0 {
                first_baseline = Some(out.first_baseline.map_or(out.fragment.border_box.bottom(), |v| v + dy) - ry);
            }
            oof.append(&mut out.oof);
            fragments.push(Fragment::Box(out.fragment));
        }
        line_pos += lc + gap_cross + line_between;
    }

    // The container's own positioned children: each where it would be as
    // the only item (§4.1).
    for c in oof.iter_mut().filter(|c| b.children.iter().any(|k| std::ptr::eq(k, c.b))) {
        let main = match cs.justify_content {
            ContentAlignment::Center | ContentAlignment::SpaceAround | ContentAlignment::SpaceEvenly => 0.5,
            ContentAlignment::FlexEnd => 1.0,
            _ => 0.0,
        };
        let align = match c.b.style.align_self {
            ItemAlignment::Auto => cs.align_items,
            a => a,
        };
        let cross = match align {
            ItemAlignment::Center => 0.5,
            ItemAlignment::FlexEnd => 1.0,
            _ => 0.0,
        };
        let main = (container_main, if reverse_main { 1.0 - main } else { main });
        let cross = (container_cross, if reverse_cross { 1.0 - cross } else { cross });
        c.align = Some(if row { [main, cross] } else { [cross, main] });
    }
    let content_height = if row { container_cross } else { container_main };
    FlexOutput { fragments, content_height, first_baseline, oof }
}

/// §9.7 "Resolve the flexible lengths" for one line.
fn resolve_flexible_lengths(items: &mut [Item<'_>], avail: f32, gap: f32, row: bool) {
    let gaps = gap * (items.len().saturating_sub(1)) as f32;
    let extra: f32 = items.iter().map(|it| it.extra_main(row)).sum();
    let sum_hyp: f32 = items.iter().map(|it| it.hyp).sum::<f32>() + extra + gaps;
    let growing = sum_hyp < avail;
    for it in items.iter_mut() {
        it.target = it.base;
        it.frozen = it.flex_factor(growing) == 0.0 || (growing && it.base > it.hyp) || (!growing && it.base < it.hyp);
        if it.frozen {
            it.target = it.hyp;
        }
    }
    let free_space =
        |items: &[Item<'_>]| avail - gaps - extra - items.iter().map(|it| if it.frozen { it.target } else { it.base }).sum::<f32>();
    let initial_free = free_space(items);
    while items.iter().any(|it| !it.frozen) {
        let mut free = free_space(items);
        let sum_factors: f32 = items.iter().filter(|it| !it.frozen).map(|it| it.flex_factor(growing)).sum();
        if sum_factors < 1.0 {
            let scaled = initial_free * sum_factors;
            if scaled.abs() < free.abs() {
                free = scaled;
            }
        }
        if growing {
            for it in items.iter_mut().filter(|it| !it.frozen) {
                it.target = it.base + free * it.b.style.flex_grow / sum_factors.max(f32::MIN_POSITIVE);
            }
        } else {
            let sum_scaled: f32 = items.iter().filter(|it| !it.frozen).map(|it| it.b.style.flex_shrink * it.base).sum();
            for it in items.iter_mut().filter(|it| !it.frozen) {
                let ratio = if sum_scaled > 0.0 { it.b.style.flex_shrink * it.base / sum_scaled } else { 0.0 };
                it.target = it.base + free * ratio;
            }
        }
        // Fix min/max violations.
        let mut total = 0.0;
        let mut clamped = Vec::with_capacity(items.len());
        for it in items.iter() {
            if it.frozen {
                clamped.push(it.target);
                continue;
            }
            let c = it.target.min(it.max_main).max(it.min_main).max(0.0);
            total += c - it.target;
            clamped.push(c);
        }
        for (it, c) in items.iter_mut().zip(clamped) {
            if it.frozen {
                continue;
            }
            let freeze = if total.abs() < 1e-4 {
                true
            } else if total > 0.0 {
                c > it.target
            } else {
                c < it.target
            };
            if freeze {
                it.target = c;
                it.frozen = true;
            }
        }
    }
}

/// Leading offset and extra spacing, or stretching, for a content
/// distribution value (CSS Box Alignment §5.1) with `free` space over `n`
/// subjects.
pub(crate) enum Distribution {
    Offsets(f32, f32),
    Stretch,
}

pub(crate) fn distribute(a: ContentAlignment, free: f32, n: usize, normal_is_stretch: bool) -> Distribution {
    let n = n.max(1) as f32;
    match a {
        ContentAlignment::Normal if normal_is_stretch => Distribution::Stretch,
        ContentAlignment::Stretch if normal_is_stretch => Distribution::Stretch,
        ContentAlignment::Normal | ContentAlignment::Stretch | ContentAlignment::FlexStart => Distribution::Offsets(0.0, 0.0),
        ContentAlignment::FlexEnd => Distribution::Offsets(free, 0.0),
        ContentAlignment::Center => Distribution::Offsets(free / 2.0, 0.0),
        // Negative free space or a single subject: fallbacks (§5.1).
        ContentAlignment::SpaceBetween if free <= 0.0 || n < 2.0 => Distribution::Offsets(0.0, 0.0),
        ContentAlignment::SpaceBetween => Distribution::Offsets(0.0, free / (n - 1.0)),
        ContentAlignment::SpaceAround | ContentAlignment::SpaceEvenly if free <= 0.0 => Distribution::Offsets(free / 2.0, 0.0),
        ContentAlignment::SpaceAround => Distribution::Offsets(free / n / 2.0, free / n),
        ContentAlignment::SpaceEvenly => Distribution::Offsets(free / (n + 1.0), free / (n + 1.0)),
    }
}

/// Min-/max-content widths of a flex container's content box.
pub(crate) fn intrinsic(ctx: &LayoutContext<'_>, b: &LayoutBox) -> (f32, f32) {
    let s = &b.style;
    let gap = s.column_gap.resolve(0.0); // a percentage counts as 0
    let contributions: Vec<(f32, f32)> =
        b.children.iter().filter(|c| !c.style.is_absolutely_positioned()).map(|c| block::contribution(ctx, c)).collect();
    if contributions.is_empty() {
        return (0.0, 0.0);
    }
    let gaps = gap * (contributions.len() - 1) as f32;
    if s.flex_direction.is_row() {
        let max = contributions.iter().map(|c| c.1).sum::<f32>() + gaps;
        let min = if s.flex_wrap == FlexWrap::NoWrap {
            contributions.iter().map(|c| c.0).sum::<f32>() + gaps
        } else {
            contributions.iter().map(|c| c.0).fold(0.0, f32::max)
        };
        (min, max)
    } else {
        (contributions.iter().map(|c| c.0).fold(0.0, f32::max), contributions.iter().map(|c| c.1).fold(0.0, f32::max))
    }
}
