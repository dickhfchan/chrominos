//! Table layout: CSS 2 §17 with the automatic table layout algorithm
//! (§17.5.2.2, as CSS Tables 3 and Blink's `TableLayoutAlgorithmAuto`
//! refine it), in the separated borders model.
//!
//! The box tree has already completed the table structure (see
//! [`crate::box_tree`]): a table's children are captions, row groups and
//! rows, a row group's are rows and a row's are cells. Here:
//!
//! 1. Cells are placed on a column grid (`colspan` widens a cell).
//! 2. Each column gets min-/max-content widths from its cells; spanning
//!    cells spread what they need over their columns.
//! 3. The table's width (shrink-to-fit unless specified) is shared out:
//!    first every column's minimum, then towards its maximum, then any
//!    excess in proportion to the maxima.
//! 4. Cells are laid out at their column widths; a row is as tall as its
//!    tallest cell (or its specified height), with `vertical-align`
//!    (`baseline`, `top`, `middle`, `bottom`) placing each cell's content.
//!    A specified table height larger than the rows is shared among them.
//!
//! Not yet: `rowspan`, `<col>` widths, `table-layout: fixed` (laid out as `auto`), the collapsing border model
//! (`border-collapse: collapse` only drops the spacing), `visibility:
//! collapse`.

use crate::LayoutContext;
use crate::block::{self, BlockInput, ContainingBlock};
use crate::box_tree::{LayoutBox, LayoutBoxKind};
use crate::float::ExclusionSpace;
use crate::fragment::{BoxFragment, BoxKind, Fragment, Rect};
use crate::positioned::{self, OofCandidate};
use chrominos_css::properties::BorderCollapse;
use chrominos_css::properties::Display;
use chrominos_style::{LengthPercentageAuto, VerticalAlign};
use std::sync::Arc;

/// The table's content box, as known before its rows are laid out.
pub(crate) struct TableInput {
    pub x: f32,
    pub y: f32,
    /// Content-box width (the used table width minus border and padding).
    pub width: f32,
    /// Specified content-box height, if any: rows grow to fill it.
    pub height: Option<f32>,
    pub min_height: f32,
    /// The table's border plus padding on each side (top, right, bottom,
    /// left): captions lie outside them, in the table wrapper box
    /// (CSS 2 §17.4).
    pub edges: [f32; 4],
}

pub(crate) struct TableOutput<'b> {
    pub fragments: Vec<Fragment>,
    /// The height the table's content needs, at least the specified height.
    pub content_height: f32,
    pub first_baseline: Option<f32>,
    pub oof: Vec<OofCandidate<'b>>,
}

struct Cell<'b> {
    b: &'b LayoutBox,
    col: usize,
    span: usize,
    /// Rows spanned (within the row group).
    rows: usize,
}

struct Row<'b> {
    b: &'b LayoutBox,
    cells: Vec<Cell<'b>>,
}

/// Rows in a row group, or rows placed directly in the table (`group` is
/// `None`).
struct Group<'b> {
    group: Option<&'b LayoutBox>,
    rows: Vec<Row<'b>>,
}

struct Grid<'b> {
    captions: Vec<&'b LayoutBox>,
    groups: Vec<Group<'b>>,
    cols: usize,
}

fn is_row_group(d: Display) -> bool {
    matches!(d, Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup)
}

/// The slots a row's cells take (HTML §4.9.12, "forming a table"):
/// `carry[c]` is how many more rows a cell from a row above still covers
/// column `c`. Returns (first column, columns, rows) per cell; a
/// `rowspan` of 0 is `usize::MAX` rows (to the end of the group).
pub(crate) fn place(spans: &[(u16, u16)], carry: &mut Vec<usize>) -> Vec<(usize, usize, usize)> {
    let blocked: Vec<bool> = carry.iter().map(|&n| n > 0).collect();
    let is_blocked = |c: usize| blocked.get(c).copied().unwrap_or(false);
    let mut col = 0;
    let mut out = Vec::with_capacity(spans.len());
    let mut fresh: Vec<(usize, usize)> = Vec::new();
    for &(colspan, rowspan) in spans {
        while is_blocked(col) {
            col += 1;
        }
        let span = usize::from(colspan.max(1));
        let rows = if rowspan == 0 { usize::MAX } else { usize::from(rowspan) };
        out.push((col, span, rows));
        for c in col..col + span {
            fresh.push((c, rows - 1));
        }
        col += span;
    }
    for (c, n) in carry.iter_mut().enumerate() {
        if blocked[c] {
            *n -= 1;
        }
    }
    for (c, n) in fresh {
        if carry.len() <= c {
            carry.resize(c + 1, 0);
        }
        carry[c] = carry[c].max(n);
    }
    out
}

fn is_cell(c: &LayoutBox) -> bool {
    c.style.display == Display::TableCell && !c.style.is_out_of_flow()
}

fn row<'b>(b: &'b LayoutBox, cols: &mut usize, carry: &mut Vec<usize>) -> Row<'b> {
    let boxes: Vec<&LayoutBox> = b.children.iter().filter(|c| is_cell(c)).collect();
    let spans: Vec<(u16, u16)> = boxes.iter().map(|c| (c.colspan, c.rowspan)).collect();
    let cells: Vec<Cell<'b>> =
        boxes.iter().zip(place(&spans, carry)).map(|(c, (col, span, rows))| Cell { b: c, col, span, rows }).collect();
    *cols = (*cols).max(cells.iter().map(|c| c.col + c.span).max().unwrap_or(0));
    Row { b, cells }
}

/// A row group's rows; spans end with the group.
fn group_rows<'b>(boxes: impl Iterator<Item = &'b LayoutBox>, cols: &mut usize) -> Vec<Row<'b>> {
    let mut carry = Vec::new();
    let mut rows: Vec<Row<'b>> = boxes.map(|r| row(r, cols, &mut carry)).collect();
    let n = rows.len();
    for (i, r) in rows.iter_mut().enumerate() {
        for c in &mut r.cells {
            c.rows = c.rows.clamp(1, n - i);
        }
    }
    rows
}

/// The table's grid. `<thead>` rows go first and `<tfoot>` rows last
/// (CSS 2 §17.2: the first header group and the first footer group).
fn grid(t: &LayoutBox) -> Grid<'_> {
    let mut cols = 0;
    let (mut head, mut body, mut foot) = (None, Vec::new(), None);
    let mut captions = Vec::new();
    let relevant = |c: &&LayoutBox| !c.style.is_out_of_flow() && !matches!(c.kind, LayoutBoxKind::Text(_));
    let kids: Vec<&LayoutBox> = t.children.iter().filter(relevant).collect();
    let mut i = 0;
    while i < kids.len() {
        let c = kids[i];
        let d = c.style.display;
        i += 1;
        if d == Display::TableCaption {
            captions.push(c);
        } else if is_row_group(d) {
            let rows = group_rows(c.children.iter().filter(|r| r.style.display == Display::TableRow), &mut cols);
            let g = Group { group: Some(c), rows };
            match d {
                Display::TableHeaderGroup if head.is_none() => head = Some(g),
                Display::TableFooterGroup if foot.is_none() => foot = Some(g),
                _ => body.push(g),
            }
        } else if d == Display::TableRow {
            // Consecutive rows directly in the table are one group.
            let start = i - 1;
            while i < kids.len() && kids[i].style.display == Display::TableRow {
                i += 1;
            }
            body.push(Group { group: None, rows: group_rows(kids[start..i].iter().copied(), &mut cols) });
        }
    }
    let groups = head.into_iter().chain(body).chain(foot).collect();
    Grid { captions, groups, cols }
}

/// The space around (`edge`) and between (`gap`) columns, and rows.
#[derive(Clone, Copy)]
struct Spacing {
    edge_h: f32,
    gap_h: f32,
    edge_v: f32,
    gap_v: f32,
}

/// `border-spacing`; none in the collapsing model (§17.6.2), where the
/// cells already carry half of each shared border (`collapse`).
fn spacing(t: &LayoutBox, _g: &Grid<'_>) -> Spacing {
    match t.style.border_collapse {
        BorderCollapse::Separate => {
            let (h, v) = t.style.border_spacing;
            Spacing { edge_h: h, gap_h: h, edge_v: v, gap_v: v }
        }
        BorderCollapse::Collapse => Spacing { edge_h: 0.0, gap_h: 0.0, edge_v: 0.0, gap_v: 0.0 },
    }
}

/// The width the spacing takes across `n` columns (or the height across
/// `n` rows).
#[allow(clippy::cast_precision_loss)]
fn spacing_total(n: usize, edge: f32, gap: f32) -> f32 {
    if n == 0 { 0.0 } else { 2.0 * edge + (n - 1) as f32 * gap }
}

/// Min- and max-content widths of each column (cell border boxes).
fn column_widths(ctx: &LayoutContext<'_>, g: &Grid<'_>, gap: f32) -> (Vec<f32>, Vec<f32>) {
    let (min, max, _) = columns(ctx, g, gap);
    (min, max)
}

/// How a column's width was asked for (CSS Tables 3 §3.8.3): by a cell's
/// percentage `width`, by a cell's length, or not at all.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ColumnKind {
    Auto,
    Fixed,
    Percent(f32),
}

/// [`column_widths`] with each column's kind.
fn columns(ctx: &LayoutContext<'_>, g: &Grid<'_>, gap: f32) -> (Vec<f32>, Vec<f32>, Vec<ColumnKind>) {
    let mut min = vec![0.0f32; g.cols];
    let mut max = vec![0.0f32; g.cols];
    let mut kinds = vec![ColumnKind::Auto; g.cols];
    let cells = || g.groups.iter().flat_map(|gr| &gr.rows).flat_map(|r| &r.cells);
    for c in cells().filter(|c| c.span == 1) {
        let (cmin, cmax) = block::cell_contribution(ctx, c.b);
        min[c.col] = min[c.col].max(cmin);
        max[c.col] = max[c.col].max(cmax.max(cmin));
        // A percentage beats a length; the largest percentage counts.
        match c.b.style.width {
            LengthPercentageAuto::Percent(_) => {
                let p = c.b.style.width.resolve(100.0).unwrap_or(0.0);
                kinds[c.col] = match kinds[c.col] {
                    ColumnKind::Percent(q) => ColumnKind::Percent(q.max(p)),
                    _ => ColumnKind::Percent(p),
                };
            }
            LengthPercentageAuto::Px(_) if kinds[c.col] == ColumnKind::Auto => kinds[c.col] = ColumnKind::Fixed,
            _ => {}
        }
    }
    // Spanning cells, narrowest span first: what the spanned columns
    // (with the gaps between them) lack is spread over them in proportion
    // to their max-content widths, evenly if those are all zero.
    let mut spanning: Vec<&Cell<'_>> = cells().filter(|c| c.span > 1).collect();
    spanning.sort_by_key(|c| c.span);
    for c in spanning {
        let (cmin, cmax) = block::cell_contribution(ctx, c.b);
        let cols = c.col..(c.col + c.span).min(g.cols);
        #[allow(clippy::cast_precision_loss)]
        let (n, gaps) = (cols.len().max(1) as f32, cols.len().saturating_sub(1) as f32 * gap);
        let weights: Vec<f32> = max[cols.clone()].to_vec();
        let total: f32 = weights.iter().sum();
        for (want, have) in [(cmin - gaps, &mut min), (cmax.max(cmin) - gaps, &mut max)] {
            let sum: f32 = have[cols.clone()].iter().sum();
            if want > sum {
                for (w, weight) in have[cols.clone()].iter_mut().zip(&weights) {
                    *w += (want - sum) * if total > 0.0 { weight / total } else { 1.0 / n };
                }
            }
        }
    }
    for (mx, mn) in max.iter_mut().zip(&min) {
        *mx = mx.max(*mn);
    }
    (min, max, kinds)
}

/// Min-/max-content widths of a table's content box.
pub(crate) fn intrinsic(ctx: &LayoutContext<'_>, t: &LayoutBox) -> (f32, f32) {
    let g = grid(t);
    let sp = spacing(t, &g);
    let (min, max) = column_widths(ctx, &g, sp.gap_h);
    let gaps = spacing_total(g.cols, sp.edge_h, sp.gap_h);
    let (mut lo, mut hi) = (min.iter().sum::<f32>() + gaps, max.iter().sum::<f32>() + gaps);
    // A caption spans the table's border box, not its content box.
    let st = &t.style;
    let edges = st.border_width[1] + st.border_width[3] + st.padding[1].resolve(0.0) + st.padding[3].resolve(0.0);
    for c in &g.captions {
        let (cmin, _) = block::contribution(ctx, c);
        lo = lo.max(cmin - edges);
        hi = hi.max(cmin - edges);
    }
    (lo, hi)
}

/// The used content width of a block-level table in a containing block
/// `avail` wide: its specified width (never below the minimum), else
/// shrink-to-fit (CSS 2 §17.5.2.2).
pub(crate) fn used_width(ctx: &LayoutContext<'_>, t: &LayoutBox, avail: f32) -> f32 {
    let s = &t.style;
    let bp = s.border_width[1] + s.border_width[3] + s.padding[1].resolve(avail) + s.padding[3].resolve(avail);
    let margins = s.margin[1].resolve(avail).unwrap_or(0.0) + s.margin[3].resolve(avail).unwrap_or(0.0);
    let (min, max) = intrinsic(ctx, t);
    let specified = match s.width {
        LengthPercentageAuto::Auto => None,
        w => w.resolve(avail).map(|v| if s.box_sizing == chrominos_css::properties::BoxSizing::BorderBox { (v - bp).max(0.0) } else { v }),
    };
    match specified {
        Some(w) => w.max(min),
        None => (avail - bp - margins).min(max.max(percent_width(ctx, t))).max(min),
    }
}

/// The content width an auto-width table needs for its percentage
/// columns to be their share of it (CSS Tables 3 §3.9.2; Blink's
/// `ComputeMaxWithPercent`): each as wide as its content, and the other
/// columns fitting in what the percentages leave. Zero without any.
fn percent_width(ctx: &LayoutContext<'_>, t: &LayoutBox) -> f32 {
    // Blink's `kTableMaxWidth`: percentages that leave no room for the
    // other columns ask for as much as there is.
    const UNBOUNDED: f32 = 1_000_000.0;
    let g = grid(t);
    let sp = spacing(t, &g);
    let (_, max, kinds) = columns(ctx, &g, sp.gap_h);
    let (mut total, mut need, mut others) = (0.0f32, 0.0f32, 0.0f32);
    for (m, k) in max.iter().zip(&kinds) {
        match k {
            ColumnKind::Percent(p) if *p > 0.0 => {
                total += p;
                need = need.max(m * 100.0 / p);
            }
            _ => others += m,
        }
    }
    if total <= 0.0 {
        return 0.0;
    }
    if others > 0.0 {
        need = need.max(if total < 100.0 { others * 100.0 / (100.0 - total) } else { UNBOUNDED });
    }
    need + spacing_total(g.cols, sp.edge_h, sp.gap_h)
}

/// Shares `avail` (the width left for columns) out among the columns
/// (CSS Tables 3 §3.9.3, Blink's `TableLayoutAlgorithmAuto`): percentage
/// columns take their share of the width; then columns with a specified
/// width grow to it before the others grow towards their max-content
/// width; what is left over goes to the columns that asked for no width,
/// in proportion to their max-content widths (to the others only when
/// there are none).
fn distribute(min: &[f32], max: &[f32], kinds: &[ColumnKind], avail: f32) -> Vec<f32> {
    let tmin: f32 = min.iter().sum();
    if avail <= tmin {
        return min.to_vec();
    }
    let n = min.len();
    let mut w = min.to_vec();
    let mut left = avail - tmin;
    // Grows the columns `pick` chooses from their minimum towards
    // `target`, all by the same fraction if `left` is not enough.
    let grow = |w: &mut Vec<f32>, left: &mut f32, target: &dyn Fn(usize) -> Option<f32>| {
        let wants: Vec<f32> = (0..n).map(|i| target(i).map_or(0.0, |t| (t - w[i]).max(0.0))).collect();
        let total: f32 = wants.iter().sum();
        if total <= 0.0 {
            return;
        }
        let f = (*left / total).min(1.0);
        for (wi, want) in w.iter_mut().zip(&wants) {
            *wi += want * f;
        }
        *left -= total * f;
    };
    grow(&mut w, &mut left, &|i| match kinds[i] {
        ColumnKind::Percent(p) => Some(avail * p.min(100.0) / 100.0),
        _ => None,
    });
    grow(&mut w, &mut left, &|i| (kinds[i] == ColumnKind::Fixed).then_some(max[i]));
    grow(&mut w, &mut left, &|i| (kinds[i] == ColumnKind::Auto).then_some(max[i]));
    if left <= 0.01 {
        return w;
    }
    // The excess.
    let share = |pick: &dyn Fn(usize) -> f32| -> Option<Vec<f32>> {
        let weights: Vec<f32> = (0..n).map(pick).collect();
        let total: f32 = weights.iter().sum();
        (total > 0.0).then(|| weights.iter().map(|x| x / total).collect())
    };
    #[allow(clippy::cast_precision_loss)]
    let shares = share(&|i| if kinds[i] == ColumnKind::Auto { max[i] } else { 0.0 })
        .or_else(|| share(&|i| if kinds[i] == ColumnKind::Fixed { max[i] } else { 0.0 }))
        .or_else(|| share(&|i| if let ColumnKind::Percent(p) = kinds[i] { p } else { 0.0 }))
        .unwrap_or_else(|| vec![1.0 / n.max(1) as f32; n]);
    for (wi, sh) in w.iter_mut().zip(&shares) {
        *wi += left * sh;
    }
    w
}

/// A cell laid out at its column width, before row alignment.
struct LaidCell<'b> {
    fragment: BoxFragment,
    oof: Vec<OofCandidate<'b>>,
    /// Border-box height of the content.
    height: f32,
    /// The border-box height the cell asks for (its `height`), which the
    /// row must give it.
    min_height: f32,
    /// The cell's baseline, from its border-box top.
    baseline: f32,
    align: VerticalAlign,
}

fn layout_cell<'b>(ctx: &LayoutContext<'_>, c: &'b LayoutBox, x: f32, y: f32, width: f32) -> LaidCell<'b> {
    let s = &c.style;
    let bp = s.border_width[1] + s.border_width[3] + s.padding[1].resolve(width) + s.padding[3].resolve(width);
    let input = BlockInput {
        cb: ContainingBlock { x, width, height: None },
        cursor_y: y,
        bfc_root: true,
        width_override: Some((width - bp).max(0.0)),
        natural_height: true,
        ..BlockInput::default()
    };
    let out = block::layout_block(ctx, c, input, &mut ExclusionSpace::default());
    let mut fragment = out.fragment;
    // Cells have no margins (CSS 2 §17.5): put the border box on the grid.
    let (dx, dy) = (x - fragment.border_box.x, y - fragment.border_box.y);
    fragment.translate(dx, dy);
    let mut oof = out.oof;
    positioned::translate_all(&mut oof, dx, dy);
    let bb = fragment.border_box;
    // No line box: the baseline is the bottom of the content box (§17.5.3).
    let content_bottom = bb.height - s.border_width[2] - s.padding[2].resolve(width);
    let baseline = out.first_baseline.map_or(content_bottom, |b| b + dy - bb.y);
    let bp_v = s.border_width[0] + s.border_width[2] + s.padding[0].resolve(width) + s.padding[2].resolve(width);
    let min_height = match s.height {
        LengthPercentageAuto::Px(v) if s.box_sizing == chrominos_css::properties::BoxSizing::BorderBox => v,
        LengthPercentageAuto::Px(v) => v + bp_v,
        _ => 0.0,
    };
    LaidCell { fragment, oof, height: bb.height, min_height, baseline, align: s.vertical_align }
}

fn specified_height(b: &LayoutBox) -> f32 {
    match b.style.height {
        LengthPercentageAuto::Px(v) => v,
        _ => 0.0,
    }
}

fn fragment_of(b: &LayoutBox, rect: Rect, children: Vec<Fragment>) -> Fragment {
    Fragment::Box(BoxFragment {
        node: b.node,
        style: Arc::clone(&b.style),
        kind: if b.node.is_some() { BoxKind::Block } else { BoxKind::Anonymous },
        border_box: rect,
        children,
        replaced_content: None,
        control: None,
    })
}

/// Lays out table `t`'s captions, rows and cells in its content box.
#[allow(clippy::too_many_lines)]
pub(crate) fn layout<'b>(ctx: &LayoutContext<'_>, t: &'b LayoutBox, input: &TableInput) -> TableOutput<'b> {
    let g = grid(t);
    let sp = spacing(t, &g);
    let mut fragments = Vec::new();
    let mut oof = Vec::new();
    let mut y = input.y;

    // Captions are as wide as the table's border box and outside its
    // border: above the grid, or below it with `caption-side: bottom`
    // (CSS 2 §17.4, §17.4.1).
    let [edge_top, edge_right, edge_bottom, edge_left] = input.edges;
    let caption = |c: &'b LayoutBox, y: f32, fragments: &mut Vec<Fragment>, oof: &mut Vec<OofCandidate<'b>>| -> f32 {
        let cb = ContainingBlock { x: input.x - edge_left, width: input.width + edge_left + edge_right, height: None };
        let bi = BlockInput { cb, cursor_y: y, bfc_root: true, ..BlockInput::default() };
        let out = block::layout_block(ctx, c, bi, &mut ExclusionSpace::default());
        let bottom = out.fragment.border_box.bottom() + c.style.margin[2].resolve(input.width).unwrap_or(0.0);
        oof.extend(out.oof);
        fragments.push(Fragment::Box(out.fragment));
        bottom
    };
    let has_top = g.captions.iter().any(|c| !c.style.caption_bottom);
    if has_top {
        y -= edge_top;
        for c in g.captions.iter().filter(|c| !c.style.caption_bottom) {
            y = caption(c, y, &mut fragments, &mut oof);
        }
        y += edge_top;
    }
    let grid_top = y;

    let (min, max, kinds) = columns(ctx, &g, sp.gap_h);
    let widths = distribute(&min, &max, &kinds, (input.width - spacing_total(g.cols, sp.edge_h, sp.gap_h)).max(0.0));
    let mut col_x = Vec::with_capacity(g.cols + 1);
    let mut x = input.x + sp.edge_h;
    for w in &widths {
        col_x.push(x);
        x += w + sp.gap_h;
    }
    col_x.push(x);
    #[allow(clippy::cast_precision_loss)]
    let span_width = |c: &Cell<'_>| {
        let end = (c.col + c.span).min(g.cols);
        widths[c.col..end].iter().sum::<f32>() + sp.gap_h * (end - c.col).saturating_sub(1) as f32
    };

    // Lay out every cell, then size the rows.
    let mut laid: Vec<Vec<Vec<LaidCell<'b>>>> = Vec::new();
    let mut heights: Vec<Vec<f32>> = Vec::new();
    let mut baselines: Vec<Vec<Option<f32>>> = Vec::new();
    for gr in &g.groups {
        let (mut gl, mut gh, mut gb) = (Vec::new(), Vec::new(), Vec::new());
        for r in &gr.rows {
            let cells: Vec<LaidCell<'b>> = r.cells.iter().map(|c| layout_cell(ctx, c.b, col_x[c.col], 0.0, span_width(c))).collect();
            let base = cells.iter().filter(|c| c.align == VerticalAlign::Baseline).map(|c| c.baseline).reduce(f32::max);
            let mut h = specified_height(r.b);
            for (c, _) in cells.iter().zip(&r.cells).filter(|(_, at)| at.rows == 1) {
                let need = match (c.align, base) {
                    (VerticalAlign::Baseline, Some(b)) => b - c.baseline + c.height,
                    _ => c.height,
                }
                .max(c.min_height);
                h = h.max(need);
            }
            gl.push(cells);
            gh.push(h);
            gb.push(base);
        }
        // A cell that spans rows: what those rows (and the gaps between
        // them) lack is shared among them, in proportion to their
        // heights; among empty rows, the last takes it.
        for (ri, r) in gr.rows.iter().enumerate() {
            for (ci, at) in r.cells.iter().enumerate().filter(|(_, at)| at.rows > 1) {
                let c = &gl[ri][ci];
                let span = ri..ri + at.rows;
                #[allow(clippy::cast_precision_loss)]
                let have: f32 = gh[span.clone()].iter().sum::<f32>() + sp.gap_v * (at.rows - 1) as f32;
                let extra = c.height.max(c.min_height) - have;
                if extra <= 0.0 {
                    continue;
                }
                let total: f32 = gh[span.clone()].iter().sum();
                if total > 0.0 {
                    for h in &mut gh[span] {
                        *h += extra * *h / total;
                    }
                } else {
                    gh[span.end - 1] += extra;
                }
            }
        }
        laid.push(gl);
        heights.push(gh);
        baselines.push(gb);
    }
    let rows: usize = heights.iter().map(Vec::len).sum();
    let natural = heights.iter().flatten().sum::<f32>() + spacing_total(rows, sp.edge_v, sp.gap_v);
    // A taller specified table height is shared among the rows, in
    // proportion to their heights (equally if they are all empty).
    // The height is the grid's: captions are outside it (CSS 2 §17.4).
    let target = input.height.unwrap_or(0.0).max(input.min_height);
    if target > natural && rows > 0 {
        let extra = target - natural;
        let total: f32 = heights.iter().flatten().sum();
        #[allow(clippy::cast_precision_loss)]
        let n = rows as f32;
        for h in heights.iter_mut().flatten() {
            *h += if total > 0.0 { extra * *h / total } else { extra / n };
        }
    }

    let mut first_baseline = None;
    let mut cursor = grid_top + if rows > 0 { sp.edge_v } else { 0.0 };
    let (row_x, row_w) = (input.x + sp.edge_h, (input.width - 2.0 * sp.edge_h).max(0.0));
    for (gi, gr) in g.groups.iter().enumerate() {
        let group_top = cursor;
        let mut row_frags = Vec::new();
        for (ri, r) in gr.rows.iter().enumerate() {
            let h = heights[gi][ri];
            let base = baselines[gi][ri];
            let mut cell_frags = Vec::new();
            for (c, at) in std::mem::take(&mut laid[gi][ri]).into_iter().zip(&r.cells) {
                // A spanning cell is as tall as its rows and the gaps
                // between them.
                #[allow(clippy::cast_precision_loss)]
                let h = if at.rows > 1 { heights[gi][ri..ri + at.rows].iter().sum::<f32>() + sp.gap_v * (at.rows - 1) as f32 } else { h };
                let dy = match c.align {
                    VerticalAlign::Middle => (h - c.height) / 2.0,
                    VerticalAlign::Bottom => h - c.height,
                    VerticalAlign::Baseline => base.map_or(0.0, |b| b - c.baseline),
                    _ => 0.0,
                };
                let mut f = c.fragment;
                // The cell's box fills the row; its content moves by `dy`.
                f.border_box.y += cursor;
                f.border_box.height = h;
                for ch in &mut f.children {
                    ch.translate(0.0, cursor + dy);
                }
                let mut more = c.oof;
                positioned::translate_all(&mut more, 0.0, cursor + dy);
                oof.extend(more);
                cell_frags.push(Fragment::Box(f));
            }
            if first_baseline.is_none() {
                first_baseline = base.map(|b| cursor + b);
            }
            row_frags.push(fragment_of(r.b, Rect::new(row_x, cursor, row_w, h), cell_frags));
            cursor += h + sp.gap_v;
        }
        match gr.group {
            Some(group) => {
                let bottom = if gr.rows.is_empty() { group_top } else { cursor - sp.gap_v };
                fragments.push(fragment_of(group, Rect::new(row_x, group_top, row_w, bottom - group_top), row_frags));
            }
            None => fragments.extend(row_frags),
        }
    }
    // The last row is followed by the edge spacing, not a gap.
    if rows > 0 {
        cursor += sp.edge_v - sp.gap_v;
    }
    let mut content_height = (cursor - input.y).max(target.max(0.0) + (grid_top - input.y));
    for c in g.captions.iter().filter(|c| c.style.caption_bottom) {
        content_height = caption(c, input.y + content_height + edge_bottom, &mut fragments, &mut oof) - edge_bottom - input.y;
    }
    TableOutput { fragments, content_height, first_baseline, oof }
}
