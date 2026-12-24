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

/// Loading indicator: a partial ring, turning once a second (the shell
/// repaints while a tab loads, see `UserEvent::SpinnerTick`).
pub fn spinner(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    line(dl, arc(cx, cy, 6.5, spinner_angle() - 90.0, 270.0, 24), 2.0, c);
}

/// The spinner's rotation now, in degrees.
fn spinner_angle() -> f32 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let ms = START.get_or_init(std::time::Instant::now).elapsed().as_millis() % 1000;
    #[allow(clippy::cast_precision_loss)]
    let a = ms as f32 * 0.36;
    a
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

/// Filled five-point star (the page is bookmarked).
pub fn star_filled(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    #[allow(clippy::cast_precision_loss)]
    let points: Vec<(f32, f32)> = (0..10)
        .map(|i| {
            let rad = if i % 2 == 0 { 8.6 } else { 4.0 };
            let a = -PI / 2.0 + i as f32 * PI / 5.0;
            (cx + rad * a.cos(), cy + 0.6 + rad * a.sin())
        })
        .collect();
    dl.push(DisplayItem::FillPolygon { points, color: c });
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

// Menu icons (≈ `vector_icons` used by `AppMenuModel`), drawn in a 20 DIP
// box centred in `r`, with Chrome's 1.6 DIP Material Symbols weight.

/// "›" pointing right (submenu rows).
pub fn chevron_right(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    line(dl, vec![(cx - 2.0, cy - 4.5), (cx + 2.5, cy), (cx - 2.0, cy + 4.5)], STROKE, c);
}

/// A key (passwords).
pub fn key(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    ring(dl, cx - 4.5, cy, 3.5, 3.5, STROKE, c);
    line(dl, vec![(cx - 1.0, cy), (cx + 7.0, cy), (cx + 7.0, cy + 3.0)], STROKE, c);
    line(dl, vec![(cx + 4.0, cy), (cx + 4.0, cy + 2.5)], STROKE, c);
}

/// A clock with a counter-clockwise arrow (history).
pub fn history(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    line(dl, arc(cx, cy, 7.0, 200.0, 300.0, 30), STROKE, c);
    let a = 200.0f32.to_radians();
    let tip = (cx + 7.0 * a.cos(), cy + 7.0 * a.sin());
    line(dl, vec![(tip.0 - 2.5, tip.1 - 2.5), tip, (tip.0 + 2.5, tip.1 - 2.0)], STROKE, c);
    line(dl, vec![(cx, cy - 4.0), (cx, cy), (cx + 3.0, cy + 2.0)], STROKE, c);
}

/// An arrow into a tray (downloads).
pub fn download(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    line(dl, vec![(cx, cy - 7.0), (cx, cy + 2.0)], STROKE, c);
    line(dl, vec![(cx - 4.0, cy - 2.0), (cx, cy + 2.0), (cx + 4.0, cy - 2.0)], STROKE, c);
    line(dl, vec![(cx - 6.5, cy + 3.0), (cx - 6.5, cy + 6.5), (cx + 6.5, cy + 6.5), (cx + 6.5, cy + 3.0)], STROKE, c);
}

/// The toolbar's downloads button: the arrow, in a ring that fills with
/// `progress` while something downloads (Chrome's download toolbar button).
pub fn download_progress(dl: &mut DisplayList, r: RectF, c: Color, track: Color, accent: Color, progress: Option<f32>) {
    let (cx, cy) = center(r);
    match progress {
        Some(f) => {
            ring(dl, cx, cy, 9.0, 9.0, 2.0, track);
            let sweep = 360.0 * f.clamp(0.0, 1.0);
            if sweep > 0.5 {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                line(dl, arc(cx, cy, 9.0, -90.0, sweep, (sweep / 8.0).ceil().max(2.0) as u16), 2.0, accent);
            }
            line(dl, vec![(cx, cy - 4.5), (cx, cy + 3.0)], STROKE, c);
            line(dl, vec![(cx - 3.0, cy), (cx, cy + 3.0), (cx + 3.0, cy)], STROKE, c);
        }
        None => download(dl, r, c),
    }
}

/// Four rounded squares (tab groups).
pub fn grid(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    for (dx, dy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        let rect = RectF::new(cx + dx * 4.0 - 2.8, cy + dy * 4.0 - 2.8, 5.6, 5.6);
        dl.push(DisplayItem::StrokeRoundedRect { rect, radius: 1.2, width: STROKE, color: c });
    }
}

/// A puzzle piece (extensions).
pub fn puzzle(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    let (x0, y0, x1, y1) = (cx - 6.5, cy - 4.0, cx + 5.0, cy + 7.0);
    let mut pts = vec![(x0, y0), (cx - 2.0, y0)];
    pts.extend(arc(cx, y0 - 1.0, 2.0, 180.0, 180.0, 8));
    pts.extend([(cx + 2.0, y0), (x1, y0), (x1, cy - 1.0)]);
    pts.extend(arc(x1 + 1.0, cy + 1.5, 2.0, 270.0, 180.0, 8));
    pts.extend([(x1, cy + 4.0), (x1, y1), (x0, y1), (x0, y0)]);
    line(dl, pts, STROKE, c);
}

/// A bin (delete browsing data).
pub fn trash(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    line(dl, vec![(cx - 6.5, cy - 5.0), (cx + 6.5, cy - 5.0)], STROKE, c);
    line(dl, vec![(cx - 2.0, cy - 5.0), (cx - 2.0, cy - 7.0), (cx + 2.0, cy - 7.0), (cx + 2.0, cy - 5.0)], STROKE, c);
    line(dl, vec![(cx - 5.0, cy - 5.0), (cx - 4.5, cy + 7.0), (cx + 4.5, cy + 7.0), (cx + 5.0, cy - 5.0)], STROKE, c);
    line(dl, vec![(cx - 1.5, cy - 2.0), (cx - 1.5, cy + 4.0)], STROKE, c);
    line(dl, vec![(cx + 1.5, cy - 2.0), (cx + 1.5, cy + 4.0)], STROKE, c);
}

/// A magnifier with a plus (zoom).
pub fn zoom(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    ring(dl, cx - 1.5, cy - 1.5, 5.5, 5.5, STROKE, c);
    line(dl, vec![(cx + 2.5, cy + 2.5), (cx + 7.0, cy + 7.0)], STROKE, c);
    line(dl, vec![(cx - 4.0, cy - 1.5), (cx + 1.0, cy - 1.5)], STROKE, c);
    line(dl, vec![(cx - 1.5, cy - 4.0), (cx - 1.5, cy + 1.0)], STROKE, c);
}

/// A printer.
pub fn print(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    line(dl, vec![(cx - 4.5, cy - 3.0), (cx - 4.5, cy - 7.0), (cx + 4.5, cy - 7.0), (cx + 4.5, cy - 3.0)], STROKE, c);
    let body = RectF::new(cx - 7.5, cy - 3.0, 15.0, 7.5);
    dl.push(DisplayItem::StrokeRoundedRect { rect: body, radius: 1.5, width: STROKE, color: c });
    line(dl, vec![(cx - 4.5, cy + 1.5), (cx - 4.5, cy + 7.0), (cx + 4.5, cy + 7.0), (cx + 4.5, cy + 1.5)], STROKE, c);
}

/// Two overlapping speech cards (translate).
pub fn translate(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    dl.push(DisplayItem::StrokeRoundedRect { rect: RectF::new(cx - 7.5, cy - 7.5, 10.0, 10.0), radius: 1.5, width: STROKE, color: c });
    dl.push(DisplayItem::StrokeRoundedRect { rect: RectF::new(cx - 1.5, cy - 1.5, 9.0, 9.0), radius: 1.5, width: STROKE, color: c });
    line(dl, vec![(cx - 5.0, cy - 0.5), (cx - 2.5, cy - 5.5), (cx, cy - 0.5)], 1.3, c);
    line(dl, vec![(cx + 1.0, cy + 3.0), (cx + 5.0, cy + 3.0)], 1.3, c);
}

/// A page with a magnifier (find and edit).
pub fn find_page(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    line(dl, vec![(cx + 5.5, cy - 3.0), (cx + 5.5, cy + 7.5), (cx - 5.5, cy + 7.5), (cx - 5.5, cy - 7.5), (cx + 1.0, cy - 7.5), (cx + 5.5, cy - 3.0)], STROKE, c);
    ring(dl, cx - 0.5, cy + 0.5, 2.5, 2.5, 1.4, c);
    line(dl, vec![(cx + 1.3, cy + 2.3), (cx + 3.0, cy + 4.0)], 1.4, c);
}

/// A page with a downward arrow (cast, save, and share).
pub fn save_page(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    line(dl, vec![(cx + 1.0, cy + 7.5), (cx - 5.5, cy + 7.5), (cx - 5.5, cy - 7.5), (cx + 1.0, cy - 7.5), (cx + 5.5, cy - 3.0), (cx + 5.5, cy + 0.5)], STROKE, c);
    line(dl, vec![(cx + 4.5, cy + 2.0), (cx + 4.5, cy + 7.5)], STROKE, c);
    line(dl, vec![(cx + 2.0, cy + 5.0), (cx + 4.5, cy + 7.5), (cx + 7.0, cy + 5.0)], STROKE, c);
}

/// A toolbox (more tools).
pub fn toolbox(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    dl.push(DisplayItem::StrokeRoundedRect { rect: RectF::new(cx - 7.5, cy - 4.0, 15.0, 10.5), radius: 1.5, width: STROKE, color: c });
    line(dl, vec![(cx - 3.0, cy - 4.0), (cx - 3.0, cy - 6.5), (cx + 3.0, cy - 6.5), (cx + 3.0, cy - 4.0)], STROKE, c);
    line(dl, vec![(cx - 7.5, cy + 0.5), (cx + 7.5, cy + 0.5)], STROKE, c);
}

/// A gear (settings).
pub fn gear(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    #[allow(clippy::cast_precision_loss)]
    let mut pts: Vec<(f32, f32)> = (0..=48)
        .map(|i| {
            let a = i as f32 * PI / 24.0;
            // Eight teeth: outer radius on a quarter of each 45° step.
            let phase = (i % 6) as f32;
            let rad = if (1.0..=3.0).contains(&phase) { 7.5 } else { 5.8 };
            (cx + rad * a.cos(), cy + rad * a.sin())
        })
        .collect();
    pts.push(pts[0]);
    line(dl, pts, 1.4, c);
    ring(dl, cx, cy, 2.5, 2.5, 1.4, c);
}

/// A window (new tab tile).
pub fn tab_window(dl: &mut DisplayList, r: RectF, c: Color, plus_badge: bool) {
    let (cx, cy) = center(r);
    let w = RectF::new(cx - 8.0, cy - 7.0, 16.0, 14.0);
    dl.push(DisplayItem::StrokeRoundedRect { rect: w, radius: 2.0, width: STROKE, color: c });
    if plus_badge {
        // New window: a plus breaking the top right corner.
        dl.push(DisplayItem::FillRect { rect: RectF::new(w.x + w.w - 6.0, w.y - 2.0, 8.0, 8.0), color: Color::WHITE });
        line(dl, vec![(w.x + w.w - 2.0, w.y - 2.5), (w.x + w.w - 2.0, w.y + 5.5)], STROKE, c);
        line(dl, vec![(w.x + w.w - 6.0, w.y + 1.5), (w.x + w.w + 2.0, w.y + 1.5)], STROKE, c);
    } else {
        dl.push(DisplayItem::FillRect { rect: RectF::new(w.x + 7.0, w.y, w.w - 7.0, 4.5), color: c });
    }
}

/// The incognito figure: a hat over glasses.
pub fn incognito(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    dl.push(DisplayItem::FillPolygon { points: vec![(cx - 5.0, cy - 2.0), (cx - 3.5, cy - 7.5), (cx + 3.5, cy - 7.5), (cx + 5.0, cy - 2.0)], color: c });
    line(dl, vec![(cx - 8.0, cy - 1.5), (cx + 8.0, cy - 1.5)], STROKE, c);
    ring(dl, cx - 4.0, cy + 4.0, 2.8, 2.8, STROKE, c);
    ring(dl, cx + 4.0, cy + 4.0, 2.8, 2.8, STROKE, c);
    line(dl, vec![(cx - 1.2, cy + 3.5), (cx + 1.2, cy + 3.5)], STROKE, c);
}

/// Full-screen corners.
pub fn full_screen(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = center(r);
    for (sx, sy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let (x0, y0) = (cx + sx * 6.0, cy + sy * 6.0);
        line(dl, vec![(x0, y0 - sy * 3.5), (x0, y0), (x0 - sx * 3.5, y0)], STROKE, c);
    }
}

/// "−" or "+".
pub fn minus_plus(dl: &mut DisplayList, r: RectF, plus: bool, c: Color) {
    let (cx, cy) = center(r);
    line(dl, vec![(cx - 5.5, cy), (cx + 5.5, cy)], STROKE, c);
    if plus {
        line(dl, vec![(cx, cy - 5.5), (cx, cy + 5.5)], STROKE, c);
    }
}
