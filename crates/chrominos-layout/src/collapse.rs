//! The collapsing border model (CSS 2 §17.6.2), resolved on the box tree
//! before layout, as Blink's `NGTableBorders` does it: every edge of the
//! grid gets the border that wins there; each cell is laid out with half
//! of its edges' borders (so neighbours meet on the middle of a shared
//! border), and the table with half of the widest border on each side.
//! The cells' styles carry the winning style and colour, and paint draws
//! each cell's edges centred on its border box's sides.

use crate::box_tree::{LayoutBox, LayoutBoxKind};
use chrominos_css::Rgba;
use chrominos_css::properties::{BorderCollapse, BorderStyle, Display};
use chrominos_style::ComputedStyle;
use std::sync::Arc;

#[derive(Clone, Copy)]
struct Border {
    width: f32,
    style: BorderStyle,
    color: Rgba,
}

fn side(s: &ComputedStyle, i: usize) -> Border {
    Border { width: s.border_width[i], style: s.border_style[i], color: s.border_color[i] }
}

/// §17.6.2.1: a later style in this list wins over an earlier one of the
/// same width.
fn rank(s: BorderStyle) -> u8 {
    match s {
        BorderStyle::None | BorderStyle::Hidden => 0,
        BorderStyle::Inset => 1,
        BorderStyle::Groove => 2,
        BorderStyle::Outset => 3,
        BorderStyle::Ridge => 4,
        BorderStyle::Dotted => 5,
        BorderStyle::Dashed => 6,
        BorderStyle::Solid => 7,
        BorderStyle::Double => 8,
    }
}

/// The border that wins among `candidates`, given in the order that
/// settles a tie (cell, row, row group, table; the left or top one
/// first): `hidden` beats everything, then the wider, then the style.
fn winner(candidates: &[Border]) -> Border {
    let none = Border { width: 0.0, style: BorderStyle::None, color: Rgba::BLACK };
    if candidates.iter().any(|b| b.style == BorderStyle::Hidden) {
        return Border { style: BorderStyle::Hidden, ..none };
    }
    let mut best = none;
    for b in candidates {
        if b.style != BorderStyle::None && (b.width, rank(b.style)) > (best.width, rank(best.style)) {
            best = *b;
        }
    }
    best
}

/// Where a row is: its group's index among the table's children (if it
/// is in one), its own index there or in the group, and its cells' child
/// indices with their first column and span.
struct RowAt {
    group: Option<usize>,
    index: usize,
    cells: Vec<(usize, usize, usize)>,
}

fn is_row_group(d: Display) -> bool {
    matches!(d, Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup)
}

fn rows_of(t: &LayoutBox) -> Vec<RowAt> {
    let row_at = |group: Option<usize>, index: usize, r: &LayoutBox| {
        let mut col = 0;
        let mut cells = Vec::new();
        for (k, c) in r.children.iter().enumerate() {
            if c.style.display == Display::TableCell && !c.style.is_out_of_flow() {
                let span = usize::from(c.colspan.max(1));
                cells.push((k, col, span));
                col += span;
            }
        }
        RowAt { group, index, cells }
    };
    let (mut head, mut body, mut foot): (Option<Vec<RowAt>>, Vec<RowAt>, Option<Vec<RowAt>>) = (None, Vec::new(), None);
    for (gi, c) in t.children.iter().enumerate() {
        let d = c.style.display;
        if c.style.is_out_of_flow() || matches!(c.kind, LayoutBoxKind::Text(_)) {
            continue;
        }
        if is_row_group(d) {
            let rows: Vec<RowAt> =
                c.children.iter().enumerate().filter(|(_, r)| r.style.display == Display::TableRow).map(|(ri, r)| row_at(Some(gi), ri, r)).collect();
            match d {
                Display::TableHeaderGroup if head.is_none() => head = Some(rows),
                Display::TableFooterGroup if foot.is_none() => foot = Some(rows),
                _ => body.extend(rows),
            }
        } else if d == Display::TableRow {
            body.push(row_at(None, gi, c));
        }
    }
    head.into_iter().flatten().chain(body).chain(foot.into_iter().flatten()).collect()
}

/// Resolves the collapsed borders of every table in the tree.
pub(crate) fn resolve(b: &mut LayoutBox) {
    for c in &mut b.children {
        resolve(c);
    }
    if matches!(b.style.display, Display::Table | Display::InlineTable) && b.style.border_collapse == BorderCollapse::Collapse {
        resolve_table(b);
    }
}

#[allow(clippy::too_many_lines)]
fn resolve_table(t: &mut LayoutBox) {
    let rows = rows_of(t);
    let cols = rows.iter().flat_map(|r| &r.cells).map(|(_, c, s)| c + s).max().unwrap_or(0);
    if rows.is_empty() || cols == 0 {
        return;
    }
    let row_box = |r: &RowAt| -> &LayoutBox {
        match r.group {
            Some(g) => &t.children[g].children[r.index],
            None => &t.children[r.index],
        }
    };
    let group_box = |r: &RowAt| r.group.map(|g| &t.children[g]);
    // The cell at each grid position.
    let at = |r: usize, c: usize| -> Option<&LayoutBox> {
        let row = rows.get(r)?;
        let (k, _, _) = row.cells.iter().find(|(_, c0, s)| *c0 <= c && c < c0 + s)?;
        Some(&row_box(row).children[*k])
    };
    let n = rows.len();
    let mut resolved: Vec<Vec<[Border; 4]>> = Vec::with_capacity(n);
    let mut outer = [0.0f32; 4];
    for (r, row) in rows.iter().enumerate() {
        let rb = row_box(row);
        let gb = group_box(row);
        // Whether this row starts or ends its group (rows directly in the
        // table: nothing to add).
        let first_in_group = r == 0 || rows[r - 1].group != row.group;
        let last_in_group = r + 1 == n || rows[r + 1].group != row.group;
        let mut out_row = Vec::with_capacity(row.cells.len());
        for (i, &(k, c0, span)) in row.cells.iter().enumerate() {
            let cell = &rb.children[k];
            let c1 = c0 + span;
            let mut top = Vec::new();
            if r > 0 {
                let mut last: Option<*const LayoutBox> = None;
                for c in c0..c1 {
                    if let Some(a) = at(r - 1, c)
                        && last != Some(std::ptr::from_ref(a))
                    {
                        top.push(side(&a.style, 2));
                        last = Some(std::ptr::from_ref(a));
                    }
                }
            }
            top.push(side(&cell.style, 0));
            if r > 0 {
                top.push(side(&row_box(&rows[r - 1]).style, 2));
            }
            top.push(side(&rb.style, 0));
            if first_in_group {
                if r > 0
                    && let Some(g) = group_box(&rows[r - 1])
                {
                    top.push(side(&g.style, 2));
                }
                if let Some(g) = gb {
                    top.push(side(&g.style, 0));
                }
            }
            if r == 0 {
                top.push(side(&t.style, 0));
            }

            let mut bottom = vec![side(&cell.style, 2)];
            if r + 1 < n {
                let mut last: Option<*const LayoutBox> = None;
                for c in c0..c1 {
                    if let Some(a) = at(r + 1, c)
                        && last != Some(std::ptr::from_ref(a))
                    {
                        bottom.push(side(&a.style, 0));
                        last = Some(std::ptr::from_ref(a));
                    }
                }
            }
            bottom.push(side(&rb.style, 2));
            if r + 1 < n {
                bottom.push(side(&row_box(&rows[r + 1]).style, 0));
            }
            if last_in_group {
                if let Some(g) = gb {
                    bottom.push(side(&g.style, 2));
                }
                if r + 1 < n
                    && let Some(g) = group_box(&rows[r + 1])
                {
                    bottom.push(side(&g.style, 0));
                }
            }
            if r + 1 == n {
                bottom.push(side(&t.style, 2));
            }

            let mut left = Vec::new();
            if i > 0 {
                left.push(side(&rb.children[row.cells[i - 1].0].style, 1));
            }
            left.push(side(&cell.style, 3));
            if c0 == 0 {
                left.push(side(&rb.style, 3));
                if let Some(g) = gb {
                    left.push(side(&g.style, 3));
                }
                left.push(side(&t.style, 3));
            }

            let mut right = vec![side(&cell.style, 1)];
            if let Some(&(k2, _, _)) = row.cells.get(i + 1) {
                right.push(side(&rb.children[k2].style, 3));
            }
            if c1 >= cols || i + 1 == row.cells.len() {
                right.push(side(&rb.style, 1));
                if let Some(g) = gb {
                    right.push(side(&g.style, 1));
                }
                right.push(side(&t.style, 1));
            }

            let edges = [winner(&top), winner(&right), winner(&bottom), winner(&left)];
            if r == 0 {
                outer[0] = outer[0].max(edges[0].width);
            }
            if r + 1 == n {
                outer[2] = outer[2].max(edges[2].width);
            }
            if c0 == 0 {
                outer[3] = outer[3].max(edges[3].width);
            }
            if c1 >= cols {
                outer[1] = outer[1].max(edges[1].width);
            }
            out_row.push(edges);
        }
        resolved.push(out_row);
    }

    // Write the halves into the cells, and the table's own.
    for (row, edges) in rows.iter().zip(resolved) {
        let rb = match row.group {
            Some(g) => &mut t.children[g].children[row.index],
            None => &mut t.children[row.index],
        };
        for (&(k, _, _), e) in row.cells.iter().zip(edges) {
            let cell = &mut rb.children[k];
            let mut s = (*cell.style).clone();
            for (i, edge) in e.iter().enumerate() {
                s.border_width[i] = edge.width / 2.0;
                // In this model the 3-D styles of a box's edge read as
                // grooves and ridges (§17.6.3).
                s.border_style[i] = match edge.style {
                    BorderStyle::Inset => BorderStyle::Ridge,
                    BorderStyle::Outset => BorderStyle::Groove,
                    other => other,
                };
                s.border_color[i] = edge.color;
                s.border_color_current[i] = false;
            }
            cell.style = Arc::new(s);
        }
    }
    let mut s = (*t.style).clone();
    for (width, edge) in s.border_width.iter_mut().zip(outer) {
        *width = edge / 2.0;
    }
    // The table has no padding in this model (§17.6.2).
    s.padding = ComputedStyle::initial().padding;
    t.style = Arc::new(s);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(width: f32, style: BorderStyle) -> Border {
        Border { width, style, color: Rgba::BLACK }
    }

    #[test]
    fn conflicts_resolve_as_css2_17_6_2() {
        let w = winner(&[b(1.0, BorderStyle::Solid), b(5.0, BorderStyle::Hidden), b(3.0, BorderStyle::Dashed)]);
        assert_eq!((w.width, w.style), (0.0, BorderStyle::Hidden), "hidden wins over everything");
        let w = winner(&[b(1.0, BorderStyle::Double), b(3.0, BorderStyle::Dotted), b(0.0, BorderStyle::None)]);
        assert_eq!((w.width, w.style), (3.0, BorderStyle::Dotted), "then the wider border");
        let w = winner(&[b(2.0, BorderStyle::Dashed), b(2.0, BorderStyle::Double), b(2.0, BorderStyle::Solid)]);
        assert_eq!(w.style, BorderStyle::Double, "then the style: double, solid, dashed, dotted, ridge, outset, groove, inset");
        let w = winner(&[b(2.0, BorderStyle::Inset), b(2.0, BorderStyle::Groove)]);
        assert_eq!(w.style, BorderStyle::Groove);
        let w = winner(&[b(4.0, BorderStyle::None), b(1.0, BorderStyle::Solid)]);
        assert_eq!((w.width, w.style), (1.0, BorderStyle::Solid), "a border with no style has no width");
    }
}
