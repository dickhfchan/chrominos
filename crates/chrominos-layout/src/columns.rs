//! Multi-column layout (CSS Multi-column 1), as fragmentation of content
//! that has been laid out as one tall column: the content is cut at
//! column breaks (CSS Fragmentation 3 §3–4) and each piece is moved into
//! its column. Breaks fall between lines and between blocks, never inside
//! a line or a box that cannot be broken (a replaced box, a table row, a
//! flex or grid container, a scroll container, `break-inside: avoid`),
//! and leave at least two lines of a paragraph on each side (`orphans`
//! and `widows`, at their initial 2). With an `auto` height, or
//! `column-fill: balance`, the columns are as short as they can be.

use crate::LayoutContext;
use crate::fragment::{BoxFragment, BoxKind, Fragment, Rect};
use crate::inline::line_extents;
use chrominos_css::properties::{BorderStyle, Display};
use chrominos_style::ComputedStyle;
use std::sync::Arc;

const EPS: f32 = 0.01;
/// `orphans` and `widows` (their initial values).
const LINES: usize = 2;

/// The used columns of a multi-column container (§3.4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Columns {
    pub count: usize,
    pub width: f32,
    pub gap: f32,
}

impl Columns {
    /// For a container with `style` and a content box `available` wide;
    /// `None` when it is not a multi-column container.
    pub(crate) fn of(style: &ComputedStyle, available: f32) -> Option<Self> {
        if style.column_width.is_none() && style.column_count.is_none() {
            return None;
        }
        let gap = if style.column_gap_normal { style.font_size } else { style.column_gap.resolve(available) };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let fit = |w: f32| (((available + gap) / (w + gap)).floor().max(1.0)) as usize;
        let count = match (style.column_width, style.column_count) {
            (None, Some(n)) => n as usize,
            (Some(w), None) => fit(w),
            (Some(w), Some(n)) => (n as usize).min(fit(w)),
            (None, None) => 1,
        }
        .max(1);
        #[allow(clippy::cast_precision_loss)]
        let width = ((available + gap) / count as f32 - gap).max(0.0);
        Some(Self { count, width, gap })
    }
}

fn is_inline_level(f: &Fragment) -> bool {
    match f {
        Fragment::Text(_) | Fragment::Marker(_) => true,
        Fragment::Box(b) => matches!(b.kind, BoxKind::InlineBox { .. } | BoxKind::Atomic),
    }
}

/// Whether a break may fall inside `b`.
fn breakable(b: &BoxFragment) -> bool {
    let s = &b.style;
    matches!(b.kind, BoxKind::Block | BoxKind::Anonymous)
        && b.replaced_content.is_none()
        && b.control.is_none()
        && !s.break_inside_avoid
        && !s.is_flex_container()
        && !s.is_grid_container()
        && !s.clips_overflow()
        && !matches!(s.display, Display::TableRow | Display::TableCell | Display::TableCaption)
}

/// The vertical extent a fragment takes in its line.
fn extent(ctx: &LayoutContext<'_>, f: &Fragment) -> Option<(f32, f32)> {
    match f {
        Fragment::Text(t) => {
            let (above, below) = line_extents(ctx, &t.style, &t.metrics);
            Some((t.origin.1 - above, t.origin.1 + below))
        }
        Fragment::Marker(_) => None,
        Fragment::Box(b) => {
            let mut e = (b.border_box.y, b.border_box.bottom());
            if matches!(b.kind, BoxKind::InlineBox { .. }) {
                for c in &b.children {
                    if let Some((t, bt)) = extent(ctx, c) {
                        e = (e.0.min(t), e.1.max(bt));
                    }
                }
            }
            Some(e)
        }
    }
}

/// The lines of a box with inline content, top to bottom: each line's
/// extent (the pieces that overlap vertically are one line).
fn lines(ctx: &LayoutContext<'_>, b: &BoxFragment) -> Vec<(f32, f32)> {
    let mut extents: Vec<(f32, f32)> = b.children.iter().filter(|c| is_inline_level(c)).filter_map(|c| extent(ctx, c)).collect();
    extents.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f32, f32)> = Vec::new();
    for (t, bt) in extents {
        match out.last_mut() {
            Some(last) if t < last.1 - EPS => last.1 = last.1.max(bt),
            _ => out.push((t, bt)),
        }
    }
    out
}

fn has_lines(b: &BoxFragment) -> bool {
    b.children.iter().any(is_inline_level)
}

/// What the content asks of a break near `end` in a column that starts
/// at `start`.
#[derive(Default)]
struct Wish {
    /// The earliest top of something that must go to the next column
    /// whole.
    earlier: Option<f32>,
    /// The bottom of something that cannot be broken and cannot move (it
    /// starts the column): the column overflows to there.
    later: Option<f32>,
    /// The least by which the column would have to be taller for one
    /// more piece of content to fit (Blink's "space shortage").
    shortage: Option<f32>,
}

impl Wish {
    fn push(&mut self, top: f32, bottom: f32, start: f32) {
        self.push_only(top, bottom, start);
    }

    fn short(&mut self, by: f32) {
        if by > EPS {
            self.shortage = Some(self.shortage.map_or(by, |v| v.min(by)));
        }
    }

    fn push_only(&mut self, top: f32, bottom: f32, start: f32) {
        if top > start + EPS {
            self.earlier = Some(self.earlier.map_or(top, |v| v.min(top)));
        } else {
            self.later = Some(self.later.map_or(bottom, |v| v.max(bottom)));
        }
    }
}

fn wishes(ctx: &LayoutContext<'_>, frags: &[Fragment], start: f32, end: f32, wish: &mut Wish) {
    for f in frags {
        let Fragment::Box(b) = f else { continue };
        if is_inline_level(f) {
            continue;
        }
        let (top, bottom) = (b.border_box.y, b.border_box.bottom());
        if bottom <= end + EPS || top >= end - EPS {
            continue;
        }
        if !breakable(b) {
            wish.push(top, bottom, start);
            wish.short(bottom - end);
            continue;
        }
        if has_lines(b) {
            let ls = lines(ctx, b);
            // The first line that does not fit.
            let Some(i) = ls.iter().position(|l| l.1 > end + EPS) else { continue };
            wish.short(ls[i].1 - end);
            if ls[i].0 >= end - EPS && i >= LINES && ls.len() - i >= LINES {
                // A break between two lines, where one is allowed.
                continue;
            }
            // Orphans and widows: at least two lines on each side, or
            // the paragraph goes whole.
            let mut k = i;
            if ls.len() - k < LINES {
                k = ls.len().saturating_sub(LINES);
            }
            if k < LINES {
                k = 0;
            }
            // With no room to honour them, the line that does not fit
            // moves alone (or stays, if it starts the column).
            let k = if ls[k].0 > start + EPS { k } else { i };
            wish.push(ls[k].0, ls[k].1, start);
            // Floats and blocks among the lines.
            wishes(ctx, &b.children, start, end, wish);
        } else {
            wishes(ctx, &b.children, start, end, wish);
        }
    }
}

/// The top of the first content at or after `y`, when only margins lie
/// between: margins next to a break are dropped (CSS Fragmentation 3
/// §5.2), so the column after the break starts with that content.
fn past_margins(frags: &[Fragment], y: f32) -> f32 {
    let mut blocks = frags.iter().filter_map(|f| match f {
        Fragment::Box(b) if !is_inline_level(f) && b.border_box.height > 0.0 => Some(b),
        _ => None,
    });
    let Some(b) = blocks.find(|b| b.border_box.bottom() > y + EPS) else { return y };
    let top = b.border_box.y;
    if top >= y - EPS {
        return top;
    }
    // The break is inside `b`: the same among its children, if some of
    // them end before it (else its own padding and border lie between).
    if breakable(b) && !has_lines(b) && b.children.iter().any(|c| matches!(c, Fragment::Box(k) if k.border_box.bottom() <= y + EPS)) {
        return past_margins(&b.children, y);
    }
    y
}

/// Where the column that starts at `start` and may be `height` tall
/// ends, and the column's space shortage.
fn break_at(ctx: &LayoutContext<'_>, frags: &[Fragment], start: f32, height: f32) -> (f32, Option<f32>) {
    let end = start + height;
    let mut wish = Wish::default();
    wishes(ctx, frags, start, end, &mut wish);
    let y = match (wish.earlier, wish.later) {
        (Some(y), _) => y,
        (None, Some(y)) => y.max(end),
        (None, None) => past_margins(frags, end),
    };
    (if y <= start + EPS { end } else { y }, wish.shortage)
}

/// `b` without the border on the side where it is cut
/// (`box-decoration-break: slice`).
fn sliced(style: &Arc<ComputedStyle>, side: usize) -> Arc<ComputedStyle> {
    if style.border_width[side] <= 0.0 && !style.has_border_radius() {
        return Arc::clone(style);
    }
    let mut s = (**style).clone();
    s.border_width[side] = 0.0;
    s.border_style[side] = BorderStyle::None;
    Arc::new(s)
}

/// Cuts `frags` at `y`: what goes before the break, and what after. A
/// box that is cut reaches to the column's `end` (as in Blink).
fn split(ctx: &LayoutContext<'_>, frags: Vec<Fragment>, y: f32, end: f32) -> (Vec<Fragment>, Vec<Fragment>) {
    let (mut before, mut after) = (Vec::new(), Vec::new());
    for f in frags {
        let b = match f {
            Fragment::Box(b) if !matches!(b.kind, BoxKind::InlineBox { .. } | BoxKind::Atomic) => b,
            other => {
                // Inline-level content outside a line container: by its top.
                let top = match &other {
                    Fragment::Text(t) => t.origin.1 - t.metrics.ascent,
                    Fragment::Marker(m) => m.rect.y,
                    Fragment::Box(b) => b.border_box.y,
                };
                if top >= y - EPS { after.push(other) } else { before.push(other) }
                continue;
            }
        };
        let (top, bottom) = (b.border_box.y, b.border_box.bottom());
        if bottom <= y + EPS && !(top >= y - EPS && bottom > top) {
            before.push(Fragment::Box(b));
        } else if top >= y - EPS {
            after.push(Fragment::Box(b));
        } else if !breakable(&b) {
            before.push(Fragment::Box(b));
        } else {
            let (first, second) = if has_lines(&b) {
                let ls = lines(ctx, &b);
                let (mut first, mut second) = (Vec::new(), Vec::new());
                let mut blocks = Vec::new();
                for c in b.children {
                    if !is_inline_level(&c) {
                        blocks.push(c);
                        continue;
                    }
                    // A piece goes with its line.
                    let line_top = extent(ctx, &c).and_then(|(t, _)| ls.iter().rev().find(|l| l.0 <= t + EPS)).map(|l| l.0);
                    let marker_top = if let Fragment::Marker(m) = &c { Some(m.rect.y) } else { None };
                    if line_top.or(marker_top).is_some_and(|t| t >= y - EPS) { second.push(c) } else { first.push(c) }
                }
                let (bf, af) = split(ctx, blocks, y, end);
                first.extend(bf);
                second.extend(af);
                (first, second)
            } else {
                split(ctx, b.children, y, end)
            };
            let head = BoxFragment {
                node: b.node,
                style: sliced(&b.style, 2),
                kind: b.kind,
                border_box: Rect::new(b.border_box.x, top, b.border_box.width, y.max(end) - top),
                children: first,
                replaced_content: None,
                control: None,
            };
            let tail = BoxFragment {
                node: b.node,
                style: sliced(&b.style, 0),
                kind: b.kind,
                border_box: Rect::new(b.border_box.x, y, b.border_box.width, bottom - y),
                children: second,
                replaced_content: None,
                control: None,
            };
            before.push(Fragment::Box(head));
            after.push(Fragment::Box(tail));
        }
    }
    (before, after)
}

/// How many columns `height` gives, and the least space shortage among
/// them.
fn measure(ctx: &LayoutContext<'_>, frags: &[Fragment], top: f32, bottom: f32, height: f32) -> (usize, Option<f32>) {
    let (mut start, mut n) = (top, 1);
    let mut shortage: Option<f32> = None;
    while start + height < bottom - EPS && n < 10_000 {
        let (y, short) = break_at(ctx, frags, start, height);
        if let Some(s) = short {
            shortage = Some(shortage.map_or(s, |v| v.min(s)));
        }
        start = y;
        n += 1;
    }
    (n, shortage)
}

/// The tallest box that cannot be broken.
fn tallest_unbreakable(ctx: &LayoutContext<'_>, frags: &[Fragment]) -> f32 {
    let mut out = 0.0f32;
    for f in frags {
        let Fragment::Box(b) = f else { continue };
        if is_inline_level(f) {
            continue;
        }
        if !breakable(b) {
            out = out.max(b.border_box.height);
        } else {
            if has_lines(b) {
                out = lines(ctx, b).iter().fold(out, |m, l| m.max(l.1 - l.0));
            }
            out = out.max(tallest_unbreakable(ctx, &b.children));
        }
    }
    out
}

/// Moves `children`, laid out as one column at (`x`, `top`) and `flow`
/// tall, into columns. `fixed` is the container's own content height if
/// it has one, `max` its `max-height`. Returns the height of the columns.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fragment(
    ctx: &LayoutContext<'_>,
    style: &ComputedStyle,
    cols: Columns,
    children: &mut Vec<Fragment>,
    x: f32,
    top: f32,
    flow: f32,
    fixed: Option<f32>,
    max: Option<f32>,
) -> f32 {
    // Lines directly in the container are cut as a paragraph is: in a
    // box of their own.
    if children.iter().any(is_inline_level) {
        let lines = BoxFragment {
            node: None,
            style: Arc::new(style.inherit()),
            kind: BoxKind::Anonymous,
            border_box: Rect::new(x, top, cols.width, flow),
            children: std::mem::take(children),
            replaced_content: None,
            control: None,
        };
        children.push(Fragment::Box(lines));
    }
    // The content ends with its last box: a margin after it needs no
    // column.
    let bottom = children
        .iter()
        .filter_map(|f| match f {
            Fragment::Box(b) => Some(b.border_box.bottom()),
            _ => None,
        })
        .fold(top, f32::max)
        .min(top + flow);
    let limit = fixed.or(max);
    let balance = style.column_balance || fixed.is_none();
    let mut height = limit.unwrap_or(flow);
    if balance && flow > 0.0 {
        // As Blink balances (`ColumnLayoutAlgorithm`): start from an even
        // share of the content, and while it needs more columns than
        // there are, grow by the least amount that lets one more piece
        // fit somewhere.
        #[allow(clippy::cast_precision_loss)]
        let mut balanced = (flow / cols.count as f32).max(tallest_unbreakable(ctx, children));
        for _ in 0..1000 {
            let (n, shortage) = measure(ctx, children, top, bottom, balanced);
            match shortage {
                Some(s) if n > cols.count => balanced += s,
                _ => break,
            }
        }
        height = limit.map_or(balanced, |l| balanced.min(l));
    }
    if height <= 0.0 {
        return fixed.unwrap_or(0.0);
    }
    let mut rest = std::mem::take(children);
    let (mut start, mut placed) = (top, 0usize);
    loop {
        #[allow(clippy::cast_precision_loss)]
        let dx = placed as f32 * (cols.width + cols.gap);
        let last = start + height >= bottom - EPS || placed >= 10_000;
        let (mut column, after, next) = if last {
            (std::mem::take(&mut rest), Vec::new(), bottom)
        } else {
            let (y, _) = break_at(ctx, &rest, start, height);
            let (c, a) = split(ctx, std::mem::take(&mut rest), y, start + height);
            (c, a, y)
        };
        for f in &mut column {
            f.translate(dx, top - start);
        }
        children.append(&mut column);
        placed += 1;
        if last {
            break;
        }
        rest = after;
        start = next;
    }
    // The rules, in the middle of the gaps between columns with content.
    let (rule, line, colour) = style.column_rule;
    if rule > 0.0 && line.is_visible() {
        let mut s = ComputedStyle::initial();
        s.border_width[3] = rule;
        s.border_style[3] = line;
        s.border_color[3] = colour;
        s.border_color_current[3] = false;
        let s = Arc::new(s);
        for k in 1..placed {
            #[allow(clippy::cast_precision_loss)]
            let mid = x + k as f32 * (cols.width + cols.gap) - cols.gap / 2.0;
            children.push(Fragment::Box(BoxFragment {
                node: None,
                style: Arc::clone(&s),
                kind: BoxKind::Anonymous,
                border_box: Rect::new((mid - rule / 2.0).round(), top, rule, fixed.unwrap_or(height)),
                children: Vec::new(),
                replaced_content: None,
                control: None,
            }));
        }
    }
    fixed.unwrap_or(height)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(count: Option<u32>, width: Option<f32>) -> ComputedStyle {
        let mut s = ComputedStyle::initial();
        s.font_size = 20.0;
        s.column_count = count;
        s.column_width = width;
        s
    }

    #[test]
    fn used_columns_follow_the_pseudo_algorithm() {
        // CSS Multi-column 1 §3.4; the gap is 1em when `normal`.
        assert_eq!(Columns::of(&style(None, None), 600.0), None);
        assert_eq!(Columns::of(&style(Some(3), None), 600.0), Some(Columns { count: 3, width: (600.0 + 20.0) / 3.0 - 20.0, gap: 20.0 }));
        // As many 150px columns as fit, then stretched to fill.
        assert_eq!(Columns::of(&style(None, Some(150.0)), 600.0), Some(Columns { count: 3, width: (600.0 + 20.0) / 3.0 - 20.0, gap: 20.0 }));
        // A count is a maximum when there is a width too.
        assert_eq!(Columns::of(&style(Some(2), Some(150.0)), 600.0).map(|c| c.count), Some(2));
        assert_eq!(Columns::of(&style(Some(8), Some(150.0)), 600.0).map(|c| c.count), Some(3));
        // Never fewer than one, however narrow.
        assert_eq!(Columns::of(&style(None, Some(900.0)), 600.0), Some(Columns { count: 1, width: 600.0, gap: 20.0 }));
    }
}
