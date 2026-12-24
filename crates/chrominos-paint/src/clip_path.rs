//! `clip-path` geometry (CSS Masking 1 §5.1, CSS Shapes 1 §3): a box's
//! basic shape resolved against its reference box, as a rectangle, a
//! rounded rectangle or a path, for painting and for hit testing (a point
//! outside the shape does not hit the box, as in Blink's
//! `ClipPathClipper::HitTest`).

use std::sync::Arc;

use chrominos_css::shapes::{GeometryBox, PathSegment};
use chrominos_gfx::{PathCmd, RRect, RectF};
use chrominos_layout::BoxFragment;
use chrominos_style::{BasicShape, ClipPath, LengthPercentage, ShapeRadius};

/// The area a `clip-path` leaves visible, in document coordinates.
#[derive(Clone, Debug, PartialEq)]
pub enum ClipShape {
    /// A rectangle (`inset()` without rounding, or a bare reference box).
    Rect(RectF),
    /// A rounded rectangle (`inset(… round …)`).
    RRect(RRect),
    /// Any other shape.
    Path {
        /// The outline.
        cmds: Arc<[PathCmd]>,
        /// The `evenodd` fill rule.
        evenodd: bool,
        /// A rectangle containing the outline.
        bounds: RectF,
    },
}

/// Cubic Bézier control-point distance for a quarter ellipse.
const K: f32 = 0.552_284_8;

impl ClipShape {
    /// Whether `(x, y)` is inside the shape.
    #[must_use]
    pub fn contains(&self, x: f32, y: f32) -> bool {
        match self {
            Self::Rect(r) => x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h,
            Self::RRect(rr) => {
                let r = rr.rect;
                if !(x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h) {
                    return false;
                }
                if rr.is_rect() {
                    return true;
                }
                winding(&rrect_cmds(rr), x, y) != 0
            }
            Self::Path { cmds, evenodd, bounds } => {
                if !(x >= bounds.x && x <= bounds.x + bounds.w && y >= bounds.y && y <= bounds.y + bounds.h) {
                    return false;
                }
                let w = winding(cmds, x, y);
                if *evenodd { w % 2 != 0 } else { w != 0 }
            }
        }
    }
}

/// The reference box of `f` (CSS Masking 1 §5.1: for CSS boxes,
/// `fill-box` is the content box and `stroke-box`/`view-box` the border
/// box). Percentage margins and padding resolve against 0, as the
/// fragment does not record its containing block's width.
fn reference_box(f: &BoxFragment, b: Option<GeometryBox>) -> RectF {
    let s = &f.style;
    let bb = f.border_box;
    let border = RectF::new(bb.x, bb.y, bb.width, bb.height);
    let shrink = |r: RectF, [t, rt, bt, l]: [f32; 4]| RectF::new(r.x + l, r.y + t, (r.w - l - rt).max(0.0), (r.h - t - bt).max(0.0));
    match b.unwrap_or(GeometryBox::BorderBox) {
        GeometryBox::BorderBox | GeometryBox::StrokeBox | GeometryBox::ViewBox => border,
        GeometryBox::PaddingBox => shrink(border, s.border_width),
        GeometryBox::ContentBox | GeometryBox::FillBox => {
            let pad = s.padding.map(|p| p.resolve(0.0));
            shrink(shrink(border, s.border_width), pad)
        }
        GeometryBox::MarginBox => {
            let m = s.margin.map(|m| m.resolve(0.0).unwrap_or(0.0).max(0.0));
            shrink(border, m.map(|v| -v))
        }
    }
}

/// The shape `f`'s `clip-path` clips it to; `None` when it has none (or
/// one this does not draw: a `url()` reference).
#[must_use]
pub fn clip_path_shape(f: &BoxFragment) -> Option<ClipShape> {
    let ClipPath::Shape { shape, reference } = f.style.clip_path.as_deref()? else { return None };
    let r = reference_box(f, *reference);
    let Some(shape) = shape else { return Some(ClipShape::Rect(r)) };
    let at = |a: &Option<(LengthPercentage, LengthPercentage)>| match a {
        Some((x, y)) => (r.x + x.resolve(r.w), r.y + y.resolve(r.h)),
        None => (r.x + r.w / 2.0, r.y + r.h / 2.0),
    };
    // Distances from a centre to the sides, horizontally and vertically.
    let sides = |cx: f32, cy: f32| ([(cx - r.x).abs(), (r.x + r.w - cx).abs()], [(cy - r.y).abs(), (r.y + r.h - cy).abs()]);
    match shape {
        BasicShape::Circle { radius, at: a } => {
            let (cx, cy) = at(a);
            let (h, v) = sides(cx, cy);
            let rad = match radius {
                ShapeRadius::ClosestSide => h[0].min(h[1]).min(v[0]).min(v[1]),
                ShapeRadius::FarthestSide => h[0].max(h[1]).max(v[0]).max(v[1]),
                ShapeRadius::Length(l) => l.resolve((r.w * r.w + r.h * r.h).sqrt() / std::f32::consts::SQRT_2),
            };
            Some(ellipse(cx, cy, rad.max(0.0), rad.max(0.0)))
        }
        BasicShape::Ellipse { rx, ry, at: a } => {
            let (cx, cy) = at(a);
            let (h, v) = sides(cx, cy);
            let one = |s: &ShapeRadius, d: [f32; 2], basis: f32| match s {
                ShapeRadius::ClosestSide => d[0].min(d[1]),
                ShapeRadius::FarthestSide => d[0].max(d[1]),
                ShapeRadius::Length(l) => l.resolve(basis),
            };
            Some(ellipse(cx, cy, one(rx, h, r.w).max(0.0), one(ry, v, r.h).max(0.0)))
        }
        BasicShape::Polygon { evenodd, points } => {
            let mut cmds = Vec::with_capacity(points.len() + 1);
            for (i, (x, y)) in points.iter().enumerate() {
                let p = (r.x + x.resolve(r.w), r.y + y.resolve(r.h));
                cmds.push(if i == 0 { PathCmd::Move(p.0, p.1) } else { PathCmd::Line(p.0, p.1) });
            }
            cmds.push(PathCmd::Close);
            Some(path(cmds, *evenodd))
        }
        BasicShape::Inset { sides, radii } => {
            let [mut t, mut rt, mut b, mut l] = [sides[0].resolve(r.h), sides[1].resolve(r.w), sides[2].resolve(r.h), sides[3].resolve(r.w)];
            // Insets that add up to more than the box shrink in proportion
            // (CSS Shapes 1 §3.1).
            if l + rt > r.w && l + rt > 0.0 {
                let k = r.w / (l + rt);
                (l, rt) = (l * k, rt * k);
            }
            if t + b > r.h && t + b > 0.0 {
                let k = r.h / (t + b);
                (t, b) = (t * k, b * k);
            }
            let rect = RectF::new(r.x + l, r.y + t, (r.w - l - rt).max(0.0), (r.h - t - b).max(0.0));
            let radii = radii.map(|(h, v)| (h.resolve(r.w), v.resolve(r.h)));
            let rr = RRect::new(rect, radii);
            Some(if rr.is_rect() { ClipShape::Rect(rect) } else { ClipShape::RRect(rr) })
        }
        BasicShape::Path { evenodd, segments } => Some(path(svg_path(segments, r.x, r.y), *evenodd)),
    }
}

fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> ClipShape {
    let (kx, ky) = (rx * K, ry * K);
    let cmds = vec![
        PathCmd::Move(cx + rx, cy),
        PathCmd::Cubic(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry),
        PathCmd::Cubic(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy),
        PathCmd::Cubic(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry),
        PathCmd::Cubic(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy),
        PathCmd::Close,
    ];
    ClipShape::Path { cmds: Arc::from(cmds), evenodd: false, bounds: RectF::new(cx - rx, cy - ry, 2.0 * rx, 2.0 * ry) }
}

fn path(cmds: Vec<PathCmd>, evenodd: bool) -> ClipShape {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut add = |x: f32, y: f32| {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    };
    for c in &cmds {
        match *c {
            PathCmd::Move(x, y) | PathCmd::Line(x, y) => add(x, y),
            PathCmd::Quad(a, b, x, y) => {
                add(a, b);
                add(x, y);
            }
            PathCmd::Cubic(a, b, c, d, x, y) => {
                add(a, b);
                add(c, d);
                add(x, y);
            }
            PathCmd::Close => {}
        }
    }
    let bounds = if x0.is_finite() { RectF::new(x0, y0, x1 - x0, y1 - y0) } else { RectF::new(0.0, 0.0, 0.0, 0.0) };
    ClipShape::Path { cmds: Arc::from(cmds), evenodd, bounds }
}

/// The outline of a rounded rectangle.
fn rrect_cmds(rr: &RRect) -> Vec<PathCmd> {
    let r = rr.rect;
    let (x0, y0, x1, y1) = (r.x, r.y, r.x + r.w, r.y + r.h);
    let [tl, tr, br, bl] = rr.radii;
    vec![
        PathCmd::Move(x0 + tl.0, y0),
        PathCmd::Line(x1 - tr.0, y0),
        PathCmd::Cubic(x1 - tr.0 + tr.0 * K, y0, x1, y0 + tr.1 - tr.1 * K, x1, y0 + tr.1),
        PathCmd::Line(x1, y1 - br.1),
        PathCmd::Cubic(x1, y1 - br.1 + br.1 * K, x1 - br.0 + br.0 * K, y1, x1 - br.0, y1),
        PathCmd::Line(x0 + bl.0, y1),
        PathCmd::Cubic(x0 + bl.0 - bl.0 * K, y1, x0, y1 - bl.1 + bl.1 * K, x0, y1 - bl.1),
        PathCmd::Line(x0, y0 + tl.1),
        PathCmd::Cubic(x0, y0 + tl.1 - tl.1 * K, x0 + tl.0 - tl.0 * K, y0, x0 + tl.0, y0),
        PathCmd::Close,
    ]
}

/// SVG path data (absolute, in the reference box's coordinates) as
/// moves, lines and Béziers in document coordinates: `H`/`V` become
/// lines, `S`/`T` reflect the previous control point, arcs become cubics
/// (SVG 2 §9.5 and Appendix B.2.4).
fn svg_path(segments: &[PathSegment], ox: f32, oy: f32) -> Vec<PathCmd> {
    let mut out = Vec::with_capacity(segments.len() + 1);
    let (mut cx, mut cy) = (0.0f32, 0.0f32);
    let (mut sx, mut sy) = (0.0f32, 0.0f32);
    // The last control point of a cubic / quadratic segment, for S / T.
    let mut last_cubic: Option<(f32, f32)> = None;
    let mut last_quad: Option<(f32, f32)> = None;
    let mut open = false;
    for seg in segments {
        let (mut nc, mut nq) = (None, None);
        match *seg {
            PathSegment::Move(x, y) => {
                if open {
                    out.push(PathCmd::Close);
                }
                out.push(PathCmd::Move(x + ox, y + oy));
                (cx, cy, sx, sy) = (x, y, x, y);
                open = true;
            }
            PathSegment::Line(x, y) => {
                out.push(PathCmd::Line(x + ox, y + oy));
                (cx, cy) = (x, y);
            }
            PathSegment::Horizontal(x) => {
                out.push(PathCmd::Line(x + ox, cy + oy));
                cx = x;
            }
            PathSegment::Vertical(y) => {
                out.push(PathCmd::Line(cx + ox, y + oy));
                cy = y;
            }
            PathSegment::Cubic([x1, y1, x2, y2, x, y]) => {
                out.push(PathCmd::Cubic(x1 + ox, y1 + oy, x2 + ox, y2 + oy, x + ox, y + oy));
                nc = Some((x2, y2));
                (cx, cy) = (x, y);
            }
            PathSegment::SmoothCubic([x2, y2, x, y]) => {
                let (x1, y1) = last_cubic.map_or((cx, cy), |(px, py)| (2.0 * cx - px, 2.0 * cy - py));
                out.push(PathCmd::Cubic(x1 + ox, y1 + oy, x2 + ox, y2 + oy, x + ox, y + oy));
                nc = Some((x2, y2));
                (cx, cy) = (x, y);
            }
            PathSegment::Quad([x1, y1, x, y]) => {
                out.push(PathCmd::Quad(x1 + ox, y1 + oy, x + ox, y + oy));
                nq = Some((x1, y1));
                (cx, cy) = (x, y);
            }
            PathSegment::SmoothQuad(x, y) => {
                let (x1, y1) = last_quad.map_or((cx, cy), |(px, py)| (2.0 * cx - px, 2.0 * cy - py));
                out.push(PathCmd::Quad(x1 + ox, y1 + oy, x + ox, y + oy));
                nq = Some((x1, y1));
                (cx, cy) = (x, y);
            }
            PathSegment::Arc { rx, ry, angle, large, sweep, x, y } => {
                arc(&mut out, (cx, cy), (rx, ry), angle, large, sweep, (x, y), (ox, oy));
                (cx, cy) = (x, y);
            }
            PathSegment::Close => {
                out.push(PathCmd::Close);
                (cx, cy) = (sx, sy);
                open = false;
            }
        }
        (last_cubic, last_quad) = (nc, nq);
    }
    out
}

/// An elliptical arc as cubic Béziers (SVG 2 Appendix B.2.4, endpoint to
/// centre parameterisation), appended to `out`.
#[allow(clippy::too_many_arguments, clippy::many_single_char_names)]
fn arc(out: &mut Vec<PathCmd>, from: (f32, f32), (rx, ry): (f32, f32), angle: f32, large: bool, sweep: bool, to: (f32, f32), (ox, oy): (f32, f32)) {
    let (x1, y1) = (f64::from(from.0), f64::from(from.1));
    let (x2, y2) = (f64::from(to.0), f64::from(to.1));
    if (x1 - x2).abs() < 1e-9 && (y1 - y2).abs() < 1e-9 {
        return;
    }
    let (mut rx, mut ry) = (f64::from(rx).abs(), f64::from(ry).abs());
    if rx == 0.0 || ry == 0.0 {
        out.push(PathCmd::Line(to.0 + ox, to.1 + oy));
        return;
    }
    let phi = f64::from(angle).to_radians();
    let (sin, cos) = phi.sin_cos();
    let (dx, dy) = ((x1 - x2) / 2.0, (y1 - y2) / 2.0);
    let (x1p, y1p) = (cos * dx + sin * dy, -sin * dx + cos * dy);
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }
    let num = (rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p).max(0.0);
    let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let mut coef = if den == 0.0 { 0.0 } else { (num / den).sqrt() };
    if large == sweep {
        coef = -coef;
    }
    let (cxp, cyp) = (coef * rx * y1p / ry, -coef * ry * x1p / rx);
    let (cx, cy) = (cos * cxp - sin * cyp + (x1 + x2) / 2.0, sin * cxp + cos * cyp + (y1 + y2) / 2.0);
    let ang = |ux: f64, uy: f64, vx: f64, vy: f64| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    let theta1 = ang(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
    let mut delta = ang((x1p - cxp) / rx, (y1p - cyp) / ry, (-x1p - cxp) / rx, (-y1p - cyp) / ry);
    if !sweep && delta > 0.0 {
        delta -= std::f64::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f64::consts::TAU;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let n = (delta.abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    #[allow(clippy::cast_precision_loss)]
    let step = delta / n as f64;
    let t = 4.0 / 3.0 * (step / 4.0).tan();
    let point = |a: f64| {
        let (s, c) = a.sin_cos();
        (cx + rx * c * cos - ry * s * sin, cy + rx * c * sin + ry * s * cos)
    };
    let deriv = |a: f64| {
        let (s, c) = a.sin_cos();
        (-rx * s * cos - ry * c * sin, -rx * s * sin + ry * c * cos)
    };
    let mut a0 = theta1;
    #[allow(clippy::cast_possible_truncation)]
    for i in 0..n {
        let a1 = if i + 1 == n { theta1 + delta } else { a0 + step };
        let (p0, d0) = (point(a0), deriv(a0));
        let (p1, d1) = (if i + 1 == n { (x2, y2) } else { point(a1) }, deriv(a1));
        let f = |v: f64, o: f32| v as f32 + o;
        out.push(PathCmd::Cubic(
            f(p0.0 + t * d0.0, ox),
            f(p0.1 + t * d0.1, oy),
            f(p1.0 - t * d1.0, ox),
            f(p1.1 - t * d1.1, oy),
            f(p1.0, ox),
            f(p1.1, oy),
        ));
        a0 = a1;
    }
}

/// The winding number of the outline around `(x, y)` (curves flattened).
fn winding(cmds: &[PathCmd], x: f32, y: f32) -> i32 {
    let mut w = 0;
    let (mut cx, mut cy, mut sx, mut sy) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let mut edge = |a: (f32, f32), b: (f32, f32)| {
        if (a.1 <= y) != (b.1 <= y) {
            let t = (y - a.1) / (b.1 - a.1);
            if a.0 + t * (b.0 - a.0) > x {
                w += if b.1 > a.1 { 1 } else { -1 };
            }
        }
    };
    const N: usize = 16;
    for c in cmds {
        match *c {
            PathCmd::Move(nx, ny) => {
                edge((cx, cy), (sx, sy));
                (cx, cy, sx, sy) = (nx, ny, nx, ny);
            }
            PathCmd::Line(nx, ny) => {
                edge((cx, cy), (nx, ny));
                (cx, cy) = (nx, ny);
            }
            PathCmd::Quad(x1, y1, nx, ny) => {
                let mut p = (cx, cy);
                for i in 1..=N {
                    #[allow(clippy::cast_precision_loss)]
                    let t = i as f32 / N as f32;
                    let u = 1.0 - t;
                    let q = (u * u * cx + 2.0 * u * t * x1 + t * t * nx, u * u * cy + 2.0 * u * t * y1 + t * t * ny);
                    edge(p, q);
                    p = q;
                }
                (cx, cy) = (nx, ny);
            }
            PathCmd::Cubic(x1, y1, x2, y2, nx, ny) => {
                let mut p = (cx, cy);
                for i in 1..=N {
                    #[allow(clippy::cast_precision_loss)]
                    let t = i as f32 / N as f32;
                    let u = 1.0 - t;
                    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    let q = (a * cx + b * x1 + c * x2 + d * nx, a * cy + b * y1 + c * y2 + d * ny);
                    edge(p, q);
                    p = q;
                }
                (cx, cy) = (nx, ny);
            }
            PathCmd::Close => {
                edge((cx, cy), (sx, sy));
                (cx, cy) = (sx, sy);
            }
        }
    }
    edge((cx, cy), (sx, sy));
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winding_of_shapes() {
        let ClipShape::Path { cmds, .. } = ellipse(50.0, 50.0, 50.0, 50.0) else { panic!() };
        assert_ne!(winding(&cmds, 50.0, 50.0), 0);
        assert_eq!(winding(&cmds, 5.0, 5.0), 0);
        let tri = path(vec![PathCmd::Move(0.0, 0.0), PathCmd::Line(100.0, 0.0), PathCmd::Line(0.0, 100.0), PathCmd::Close], false);
        assert!(tri.contains(10.0, 10.0));
        assert!(!tri.contains(90.0, 90.0));
        assert!(!ellipse(5.0, 5.0, 0.0, 0.0).contains(5.0, 5.0));
    }

    #[test]
    fn arcs_end_where_asked() {
        let cmds = svg_path(&[PathSegment::Move(0.0, 0.0), PathSegment::Arc { rx: 5.0, ry: 5.0, angle: 0.0, large: false, sweep: true, x: 10.0, y: 0.0 }], 0.0, 0.0);
        let Some(PathCmd::Cubic(.., x, y)) = cmds.last() else { panic!("{cmds:?}") };
        assert!((x - 10.0).abs() < 1e-4 && y.abs() < 1e-4);
        // Sweep (clockwise on screen) from left to right: over the top.
        let half = path(cmds, false);
        assert!(half.contains(5.0, -3.0) && !half.contains(5.0, 3.0));
    }
}
