//! Vector icons drawn on a 20 DIP grid centred in their button, in the
//! spirit of Chromium's `.icon` vector assets (`components/vector_icons`).
//! All are drawn from primitives: no bitmaps, crisp at any scale.

use chrominos_gfx::{Color, DisplayItem, DisplayList, RectF};
use std::f32::consts::PI;

const STROKE: f32 = 1.6;

fn center(r: RectF) -> (f32, f32) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}

fn line(dl: &mut DisplayList, points: Vec<(f32, f32)>, width: f32, color: Color) {
    dl.push(DisplayItem::StrokePolyline { points, width, color });
}

fn ring(dl: &mut DisplayList, cx: f32, cy: f32, rx: f32, ry: f32, width: f32, color: Color) {
    let rect = RectF::new(cx - rx, cy - ry, 2.0 * rx, 2.0 * ry);
    dl.push(DisplayItem::StrokeRoundedRect { rect, radius: rx.min(ry), width, color });
}

fn arc(cx: f32, cy: f32, r: f32, from_deg: f32, sweep_deg: f32, steps: u16) -> Vec<(f32, f32)> {
    (0..=steps)
        .map(|i| {
            let a = (from_deg + sweep_deg * f32::from(i) / f32::from(steps)).to_radians();
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

/// Back (`dir = -1`) or forward (`dir = 1`) arrow.
pub fn arrow(dl: &mut DisplayList, r: RectF, dir: f32, c: Color) {
    let (cx, cy) = center(r);
    line(dl, vec![(cx - 6.0 * dir, cy), (cx + 6.0 * dir, cy)], STROKE, c);
    line(dl, vec![(cx + 0.5 * dir, cy - 5.5), (cx + 6.0 * dir, cy), (cx + 0.5 * dir, cy + 5.5)], STROKE, c);
}

/// Circular reload arrow, open at the top right with the arrowhead there.
pub fn reload(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    let rad = 6.0;
    line(dl, arc(cx, cy, rad, -40.0, -280.0, 28), STROKE, c);
    let tip = (cx + rad * (-40.0f32).to_radians().cos(), cy + rad * (-40.0f32).to_radians().sin());
    dl.push(DisplayItem::FillPolygon {
        points: vec![(tip.0 + 3.0, tip.1 - 5.0), (tip.0 + 3.0, tip.1 + 1.5), (tip.0 - 3.5, tip.1 + 1.5)],
        color: c,
    });
}

/// Down chevron (tab search).
pub fn chevron_down(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    line(dl, vec![(cx - 4.5, cy - 2.0), (cx, cy + 2.5), (cx + 4.5, cy - 2.0)], 2.0, c);
}

/// "×" close glyph of half-size `s`.
pub fn cross(dl: &mut DisplayList, r: RectF, s: f32, c: Color) {
    let (cx, cy) = center(r);
    line(dl, vec![(cx - s, cy - s), (cx + s, cy + s)], 1.5, c);
    line(dl, vec![(cx + s, cy - s), (cx - s, cy + s)], 1.5, c);
}

/// "+" (new tab).
pub fn plus(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    line(dl, vec![(cx - 6.0, cy), (cx + 6.0, cy)], 1.6, c);
    line(dl, vec![(cx, cy - 6.0), (cx, cy + 6.0)], 1.6, c);
}

/// Default favicon: a globe.
pub fn globe(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    ring(dl, cx, cy, 7.0, 7.0, 1.4, c);
    ring(dl, cx, cy, 3.0, 7.0, 1.2, c);
    line(dl, vec![(cx - 7.0, cy), (cx + 7.0, cy)], 1.2, c);
}

/// Loading indicator: a partial ring.
pub fn spinner(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    line(dl, arc(cx, cy, 6.5, -90.0, 270.0, 24), 2.0, c);
}

/// Page info "ⓘ".
pub fn info(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    ring(dl, cx, cy, 7.0, 7.0, 1.4, c);
    dl.push(DisplayItem::FillCircle { cx, cy: cy - 3.5, r: 1.0, color: c });
    line(dl, vec![(cx, cy - 1.0), (cx, cy + 4.0)], 1.5, c);
}

/// Page info for non-file pages: two slider lines ("tune").
pub fn tune(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    line(dl, vec![(cx - 6.0, cy - 3.0), (cx + 6.0, cy - 3.0)], 1.4, c);
    line(dl, vec![(cx - 6.0, cy + 3.0), (cx + 6.0, cy + 3.0)], 1.4, c);
    ring(dl, cx - 2.5, cy - 3.0, 2.0, 2.0, 1.4, c);
    ring(dl, cx + 2.5, cy + 3.0, 2.0, 2.0, 1.4, c);
}

/// Outlined five-point star (bookmark).
pub fn star(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    #[allow(clippy::cast_precision_loss)]
    let mut pts: Vec<(f32, f32)> = (0..10)
        .map(|i| {
            let rad = if i % 2 == 0 { 8.0 } else { 3.6 };
            let a = -PI / 2.0 + i as f32 * PI / 5.0;
            (cx + rad * a.cos(), cy + 0.6 + rad * a.sin())
        })
        .collect();
    pts.push(pts[0]);
    line(dl, pts, 1.5, c);
}

/// Profile avatar: a head and shoulders inside a circle.
pub fn avatar(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    ring(dl, cx, cy, 9.0, 9.0, 1.5, c);
    ring(dl, cx, cy - 2.5, 3.0, 3.0, 1.5, c);
    line(dl, arc(cx, cy + 8.5, 6.0, 205.0, 130.0, 16), 1.5, c);
}

/// Vertical "⋮" menu.
pub fn kebab(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    for dy in [-5.0, 0.0, 5.0] {
        dl.push(DisplayItem::FillCircle { cx, cy: cy + dy, r: 1.7, color: c });
    }
}
