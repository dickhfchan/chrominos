//! Dashed, dotted and double borders, as Blink's `BoxBorderPainter` and
//! `StyledStrokeData` draw them: the lengths of dashes and gaps, where
//! the pattern starts, and the stripes of a double border.

use chrominos_gfx::{Color, DisplayItem, RRect, RectF};

type Point = (f32, f32);

/// How a dashed or dotted line of `thickness` is laid along `length`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Pattern {
    /// No room for a pattern: one solid stroke.
    Solid,
    /// Dashes of `dash` every `dash + gap`, from the line's start.
    Dashes { dash: f32, gap: f32 },
    /// Round dots, their centres `step` apart.
    Dots { step: f32 },
}

/// Blink's `StyledStrokeData::SetupPaintDashPathEffect`. `closed`: the
/// pattern runs round a closed path (a rounded border).
pub(crate) fn pattern(dotted: bool, thickness: f32, length: f32, closed: bool) -> Pattern {
    if !dotted || thickness <= 3.0 {
        let (mut dash, mut gap) = (thickness, thickness);
        if !dotted {
            dash *= if thickness >= 3.0 { 2.0 } else { 3.0 };
            gap *= if thickness >= 3.0 { 1.0 } else { 2.0 };
        }
        if length <= dash * 2.0 {
            Pattern::Solid
        } else if length <= 2.0 * dash + gap {
            // Exactly two dashes, in proportion.
            let m = length / (2.0 * dash + gap);
            Pattern::Dashes { dash: dash * m, gap: gap * m }
        } else {
            if !dotted {
                gap = best_gap(length, dash, gap, closed);
            }
            Pattern::Dashes { dash, gap }
        }
    } else if length < thickness * 2.0 {
        // One dot only.
        Pattern::Dots { step: thickness * 2.0 + length }
    } else {
        Pattern::Dots { step: best_gap(length, thickness, thickness, closed) + thickness - 0.01 }
    }
}

/// Blink's `SelectBestDashGap`: the gap nearest to `gap` with which a
/// whole number of dashes fills the line.
fn best_gap(length: f32, dash: f32, gap: f32, closed: bool) -> f32 {
    let available = if closed { length } else { length + gap };
    let min_dashes = (available / (dash + gap)).floor();
    let max_dashes = min_dashes + 1.0;
    let (min_gaps, max_gaps) = if closed { (min_dashes, max_dashes) } else { (min_dashes - 1.0, max_dashes - 1.0) };
    let min_gap = (length - min_dashes * dash) / min_gaps;
    let max_gap = (length - max_dashes * dash) / max_gaps;
    if max_gap <= 0.0 || (min_gap - gap).abs() < (max_gap - gap).abs() { min_gap } else { max_gap }
}

/// The stripes of a double border of `width` (Blink's
/// `BorderEdge::GetDoubleBorderStripeWidths`): the outer stripe's width,
/// and where the inner one starts.
pub(crate) fn double_stripes(width: f32) -> (f32, f32) {
    #[allow(clippy::cast_possible_truncation)]
    let full = width.round() as i32;
    let (mut outer, mut inner) = (full / 3, full * 2 / 3);
    if full % 3 == 2 {
        outer += 1;
    }
    if full % 3 == 1 {
        inner += 1;
    }
    #[allow(clippy::cast_precision_loss)]
    (outer as f32, inner as f32)
}

/// `subject` cut to the convex polygon `clip` (Sutherland–Hodgman).
fn clip_polygon(subject: &[Point], clip: &[Point]) -> Vec<Point> {
    let area: f32 = (0..clip.len())
        .map(|i| {
            let (a, b) = (clip[i], clip[(i + 1) % clip.len()]);
            a.0 * b.1 - b.0 * a.1
        })
        .sum();
    let sign = if area >= 0.0 { 1.0 } else { -1.0 };
    let mut out = subject.to_vec();
    for i in 0..clip.len() {
        let (a, b) = (clip[i], clip[(i + 1) % clip.len()]);
        if (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6 {
            continue;
        }
        let side = |p: Point| sign * ((b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0));
        let input = std::mem::take(&mut out);
        for j in 0..input.len() {
            let (p, q) = (input[j], input[(j + 1) % input.len()]);
            let (sp, sq) = (side(p), side(q));
            if sp >= 0.0 {
                out.push(p);
            }
            if (sp >= 0.0) != (sq >= 0.0) {
                let t = sp / (sp - sq);
                out.push((p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t));
            }
        }
        if out.is_empty() {
            break;
        }
    }
    out
}

fn circle(cx: f32, cy: f32, r: f32) -> Vec<Point> {
    const N: usize = 32;
    #[allow(clippy::cast_precision_loss)]
    (0..N)
        .map(|i| {
            let a = i as f32 / N as f32 * std::f32::consts::TAU;
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

/// Whether every point lies in the convex polygon `clip`.
fn inside(points: &[Point], clip: &[Point]) -> bool {
    let area: f32 = (0..clip.len())
        .map(|i| {
            let (a, b) = (clip[i], clip[(i + 1) % clip.len()]);
            a.0 * b.1 - b.0 * a.1
        })
        .sum();
    let sign = if area >= 0.0 { 1.0 } else { -1.0 };
    (0..clip.len()).all(|i| {
        let (a, b) = (clip[i], clip[(i + 1) % clip.len()]);
        points.iter().all(|p| sign * ((b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)) >= -1e-3)
    })
}

/// One straight side of a dashed or dotted border: the pattern along the
/// whole side, cut to `trapezoid` (the side's mitred shape, or squared
/// off at a corner it shares with a side like it: `shared_corners`, at
/// the side's start and end, for a horizontal side). `side`: 0 top,
/// 1 right, 2 bottom, 3 left; `rect` is the border box.
#[allow(clippy::too_many_arguments)]
pub(crate) fn dashed_side(
    out: &mut Vec<DisplayItem>,
    dotted: bool,
    side: usize,
    rect: RectF,
    thickness: f32,
    trapezoid: &[Point; 4],
    shared_corners: [bool; 2],
    color: Color,
) {
    let horizontal = side == 0 || side == 2;
    let length = if horizontal { rect.w } else { rect.h };
    // The band the stroke covers.
    let band = match side {
        0 => RectF::new(rect.x, rect.y, rect.w, thickness),
        1 => RectF::new(rect.x + rect.w - thickness, rect.y, thickness, rect.h),
        2 => RectF::new(rect.x, rect.y + rect.h - thickness, rect.w, thickness),
        _ => RectF::new(rect.x, rect.y, thickness, rect.h),
    };
    let piece = |from: f32, to: f32| {
        if horizontal { RectF::new(band.x + from, band.y, to - from, band.h) } else { RectF::new(band.x, band.y + from, band.w, to - from) }
    };
    let mut push = |points: Vec<Point>, r: Option<RectF>| {
        if inside(&points, trapezoid) {
            match r {
                Some(r) => out.push(DisplayItem::FillRect { rect: r, color }),
                None => out.push(DisplayItem::FillPolygon { points, color }),
            }
        } else {
            let cut = clip_polygon(&points, trapezoid);
            if cut.len() >= 3 {
                out.push(DisplayItem::FillPolygon { points: cut, color });
            }
        }
    };
    let corners = |r: RectF| vec![(r.x, r.y), (r.x + r.w, r.y), (r.x + r.w, r.y + r.h), (r.x, r.y + r.h)];
    if dotted && thickness <= 3.0 && length > thickness * 2.0 {
        // Thin dots are squares, and Blink's `GraphicsContext::DrawLine`
        // puts a whole one on each end of the line. Where the ones
        // between start, by the length modulo the period, is measured in
        // Chrome (it is right within a pixel).
        const START: [&[f32]; 3] = [&[1.0, 0.0], &[3.0, 3.0, 0.0, 1.0], &[1.0, 5.0, 5.0, 0.0, 1.0, 1.0]];
        let period = thickness * 2.0;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let table = START[(thickness.round() as usize).clamp(1, 3) - 1];
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let mut at = table[(length.round() as usize) % table.len()] - period;
        let ends = [piece(0.0, thickness), piece(length - thickness, length)];
        for r in ends {
            push(corners(r), Some(r));
        }
        while at < length - thickness {
            let (from, to) = (at.max(thickness), (at + thickness).min(length - thickness));
            if to > from {
                let r = piece(from, to);
                push(corners(r), Some(r));
            }
            at += period;
        }
        return;
    }
    match pattern(dotted, thickness, length, false) {
        Pattern::Solid => {
            let r = piece(0.0, length);
            push(corners(r), Some(r));
        }
        Pattern::Dashes { dash, gap } => {
            let mut at = 0.0;
            while at < length {
                let r = piece(at, (at + dash).min(length));
                push(corners(r), Some(r));
                at += dash + gap;
            }
        }
        Pattern::Dots { step } => {
            let r = thickness / 2.0;
            let mut at = r;
            while at <= length - r + 0.02 {
                let (cx, cy) = if horizontal { (band.x + at, band.y + r) } else { (band.x + r, band.y + at) };
                let c = circle(cx, cy, r);
                if inside(&c, trapezoid) {
                    out.push(DisplayItem::FillCircle { cx, cy, r, color });
                    // Chrome draws a corner's dot once for each side, and
                    // the edge is the darker for it.
                    let corner = (shared_corners[0] && at <= r + 0.01) || (shared_corners[1] && at + step > length - r + 0.02);
                    if corner {
                        out.push(DisplayItem::FillCircle { cx, cy, r, color });
                    }
                } else {
                    let cut = clip_polygon(&c, trapezoid);
                    if cut.len() >= 3 {
                        out.push(DisplayItem::FillPolygon { points: cut, color });
                    }
                }
                at += step;
            }
        }
    }
}

/// The outline of `r` as points with the distance along it, clockwise
/// from the left end of the top edge (where Blink starts a rounded
/// rectangle's path).
fn outline(r: &RRect) -> Vec<(Point, f32)> {
    let (x0, y0, x1, y1) = (r.rect.x, r.rect.y, r.rect.x + r.rect.w, r.rect.y + r.rect.h);
    let [tl, tr, br, bl] = r.radii;
    let mut pts: Vec<Point> = Vec::new();
    let arc = |pts: &mut Vec<Point>, cx: f32, cy: f32, rx: f32, ry: f32, from: f32| {
        if rx <= 0.0 || ry <= 0.0 {
            pts.push((cx, cy));
            return;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let n = ((rx.max(ry) * std::f32::consts::FRAC_PI_2).ceil() as usize).max(4) * 2;
        for i in 0..=n {
            #[allow(clippy::cast_precision_loss)]
            let a = from + std::f32::consts::FRAC_PI_2 * i as f32 / n as f32;
            pts.push((cx + rx * a.cos(), cy + ry * a.sin()));
        }
    };
    let pi = std::f32::consts::PI;
    pts.push((x0 + tl.0, y0));
    arc(&mut pts, x1 - tr.0, y0 + tr.1, tr.0, tr.1, pi * 1.5);
    arc(&mut pts, x1 - br.0, y1 - br.1, br.0, br.1, 0.0);
    arc(&mut pts, x0 + bl.0, y1 - bl.1, bl.0, bl.1, pi * 0.5);
    arc(&mut pts, x0 + tl.0, y0 + tl.1, tl.0, tl.1, pi);
    let mut out: Vec<(Point, f32)> = Vec::with_capacity(pts.len());
    let mut d = 0.0;
    for p in pts {
        if let Some((q, _)) = out.last() {
            let step = ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt();
            if step < 1e-4 {
                continue;
            }
            d += step;
        }
        out.push((p, d));
    }
    out
}

/// A dashed or dotted border with rounded corners: the pattern runs
/// round the middle of the border (`mid`, a closed path) in a stroke of
/// `thickness`; `wedge` keeps one side's part of it.
pub(crate) fn dashed_ring(out: &mut Vec<DisplayItem>, dotted: bool, mid: &RRect, thickness: f32, wedge: Option<&[Point; 4]>, color: Color) {
    let line = outline(mid);
    let Some(&(first, _)) = line.first() else { return };
    let (last, mut total) = *line.last().expect("not empty");
    total += ((first.0 - last.0).powi(2) + (first.1 - last.1).powi(2)).sqrt();
    if total <= 0.0 {
        return;
    }
    let mut closed = line.clone();
    closed.push((first, total));
    let at = |d: f32| -> (Point, Point) {
        let d = d.clamp(0.0, total);
        let i = closed.partition_point(|(_, s)| *s < d).clamp(1, closed.len() - 1);
        let ((a, sa), (b, sb)) = (closed[i - 1], closed[i]);
        let t = if sb > sa { (d - sa) / (sb - sa) } else { 0.0 };
        let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt().max(1e-6);
        ((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t), ((b.0 - a.0) / len, (b.1 - a.1) / len))
    };
    // A strip bends, and only convex shapes can be cut to the wedge: one
    // that crosses the wedge's edge is cut piece by piece (`points` has
    // the left side forwards, then the right side backwards).
    let mut emit = |points: Vec<Point>, convex: bool| match wedge {
        Some(w) if !inside(&points, w) => {
            if convex {
                let cut = clip_polygon(&points, w);
                if cut.len() >= 3 {
                    out.push(DisplayItem::FillPolygon { points: cut, color });
                }
                return;
            }
            let n = points.len() / 2;
            for k in 0..n.saturating_sub(1) {
                let quad = [points[k], points[k + 1], points[2 * n - 2 - k], points[2 * n - 1 - k]];
                let cut = clip_polygon(&quad, w);
                if cut.len() >= 3 {
                    out.push(DisplayItem::FillPolygon { points: cut, color });
                }
            }
        }
        _ => out.push(DisplayItem::FillPolygon { points, color }),
    };
    let h = thickness / 2.0;
    let strip = |from: f32, to: f32| -> Vec<Point> {
        let mut ds = vec![from];
        ds.extend(closed.iter().map(|(_, s)| *s).filter(|s| *s > from && *s < to));
        ds.push(to);
        let mut left = Vec::with_capacity(ds.len());
        let mut right = Vec::with_capacity(ds.len());
        for (k, d) in ds.iter().enumerate() {
            // The direction at a vertex: of the segment after it, except
            // at the strip's end.
            let (p, t) = if k + 1 == ds.len() {
                at(*d)
            } else {
                let (p, _) = at(*d);
                (p, at((*d + 1e-3).min(total)).1)
            };
            left.push((p.0 + t.1 * h, p.1 - t.0 * h));
            right.push((p.0 - t.1 * h, p.1 + t.0 * h));
        }
        right.reverse();
        left.extend(right);
        left
    };
    match pattern(dotted, thickness, total, true) {
        Pattern::Solid => emit(strip(0.0, total), false),
        Pattern::Dashes { dash, gap } => {
            let mut d = 0.0;
            while d < total - 1e-3 {
                emit(strip(d, (d + dash).min(total)), false);
                d += dash + gap;
            }
        }
        Pattern::Dots { step } => {
            let mut d = 0.0;
            // The step is a hair short (as Blink's is), so a last dot
            // lands just before the first.
            while d < total {
                let (p, _) = at(d);
                emit(circle(p.0, p.1, h), true);
                d += step;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dash_patterns_follow_blink() {
        // Thin dashes are 3 wide with a gap of 2; thick ones 2 and 1.
        assert_eq!(pattern(false, 1.0, 100.0, false), Pattern::Dashes { dash: 3.0, gap: best_gap(100.0, 3.0, 2.0, false) });
        let Pattern::Dashes { dash, gap } = pattern(false, 4.0, 100.0, false) else { panic!() };
        assert_eq!(dash, 8.0);
        // A whole number of dashes fills the side.
        let n = ((100.0 + gap) / (dash + gap)).round();
        assert!((n * dash + (n - 1.0) * gap - 100.0).abs() < 1e-3);
        // Thin dots are squares; a short side is solid.
        assert_eq!(pattern(true, 2.0, 100.0, false), Pattern::Dashes { dash: 2.0, gap: 2.0 });
        assert_eq!(pattern(false, 4.0, 12.0, false), Pattern::Solid);
        assert!(matches!(pattern(true, 6.0, 100.0, false), Pattern::Dots { .. }));
    }

    #[test]
    fn double_stripes_round_as_blink() {
        assert_eq!([3.0, 4.0, 5.0, 6.0, 7.0].map(double_stripes), [(1.0, 2.0), (1.0, 3.0), (2.0, 3.0), (2.0, 4.0), (2.0, 5.0)]);
    }

    #[test]
    fn clipping_cuts_to_the_trapezoid() {
        let trapezoid = [(0.0, 0.0), (20.0, 0.0), (16.0, 4.0), (4.0, 4.0)];
        let cut = clip_polygon(&[(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)], &trapezoid);
        let area: f32 = (0..cut.len())
            .map(|i| {
                let (a, b) = (cut[i], cut[(i + 1) % cut.len()]);
                a.0 * b.1 - b.0 * a.1
            })
            .sum::<f32>()
            .abs()
            / 2.0;
        assert!((area - 8.0).abs() < 1e-3, "half the corner square: {area}");
    }
}
