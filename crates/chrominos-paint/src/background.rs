//! Background image layers painted into their `background-clip` area,
//! positioned by `background-origin` (CSS Backgrounds 3 §3.7, §3.10):
//! `url()` images sized, positioned and tiled (§3.4–3.9), and gradients
//! (CSS Images 3 §3). The same geometry places `mask-*` layers (CSS
//! Masking 1 §7).
//!
//! Simplifications: a gradient covers its positioning area whatever its
//! size, position and repeat, and its edge colours extend over the rest of
//! the clip area; `space` and `round` tile like `repeat`.

use crate::CssImages;
use chrominos_gfx::{Color, DisplayItem, DisplayList, Gradient, GradientShape as GfxShape, MaskLayer, MaskSource, RRect, RectF};
use chrominos_layout::BoxFragment;
use chrominos_style::{
    BgBox, BgSize, ComputedGradient, ComputedImage, GradientShape, ImageLayers, LengthPercentage, LinearDirection, RadialExtent,
};

/// The rectangle of `which` box of `f`, and its rounded shape when `outer`
/// (the border box's rounded rectangle) is given.
pub(crate) fn box_shape(f: &BoxFragment, which: BgBox, outer: Option<RRect>) -> RRect {
    let s = &f.style;
    let bb = f.border_box;
    let border = std::array::from_fn::<f32, 4, _>(|i| s.border_width[i].round());
    let inset: [f32; 4] = match which {
        // Text clips within the border box, by a text mask around it.
        BgBox::BorderBox | BgBox::Text => [0.0; 4],
        BgBox::PaddingBox => border,
        BgBox::ContentBox => std::array::from_fn(|i| border[i] + s.padding[i].resolve(bb.width)),
    };
    let base = outer.unwrap_or_else(|| RRect::new(RectF::new(bb.x, bb.y, bb.width, bb.height).snapped(), [(0.0, 0.0); 4]));
    base.inset(inset)
}

/// Paints `f`'s image layers, bottom layer first.
pub(crate) fn paint_layers(dl: &mut DisplayList, f: &BoxFragment, outer: Option<RRect>, images: &CssImages) {
    let s = &f.style;
    let pick = |v: &[BgBox], i: usize, d: BgBox| if v.is_empty() { d } else { v[i % v.len()] };
    for (i, layer) in s.background_image.iter().enumerate().rev() {
        let Some(img) = layer else { continue };
        let clip = box_shape(f, pick(&s.background_clip, i, BgBox::BorderBox), outer);
        let area = box_shape(f, pick(&s.background_origin, i, BgBox::PaddingBox), outer).rect;
        if clip.rect.w <= 0.0 || clip.rect.h <= 0.0 {
            continue;
        }
        match img {
            ComputedImage::Gradient(g) => {
                if let Some(gradient) = layout_gradient(g, area) {
                    dl.push(DisplayItem::FillGradient { rrect: clip, gradient });
                }
            }
            ComputedImage::Url(u) => {
                let Some(image) = images.get(u) else { continue };
                let (size, pos, repeat) = s.background_layers.layer(i);
                let tile = tile_rect(size, pos, area, (image.width, image.height));
                let rounded = clip.radii.iter().any(|&(x, y)| x > 0.0 || y > 0.0);
                if rounded {
                    dl.push(DisplayItem::PushClipRRect(clip));
                }
                dl.push(DisplayItem::ImageTiles { area: clip.rect, tile, repeat, bitmap: std::sync::Arc::clone(&image.bitmap) });
                if rounded {
                    dl.push(DisplayItem::PopClip);
                }
            }
        }
    }
}

/// The mask layers of `f` (CSS Masking 1 §7), positioned in its border
/// box: `None` when it has no mask; an empty list when its images have not
/// loaded (an unloaded mask image is transparent, so nothing shows).
pub(crate) fn mask_layers(f: &BoxFragment, images: &CssImages) -> Option<Vec<MaskLayer>> {
    let m: &ImageLayers = &f.style.mask;
    if !m.any() {
        return None;
    }
    let bb = f.border_box;
    let area = RectF::new(bb.x, bb.y, bb.width, bb.height);
    let mut out = Vec::new();
    for (i, layer) in m.image.iter().enumerate() {
        match layer {
            None => {}
            Some(ComputedImage::Gradient(g)) => {
                if let Some(g) = layout_gradient(g, area) {
                    out.push(MaskLayer { area, source: MaskSource::Gradient(g) });
                }
            }
            Some(ComputedImage::Url(u)) => {
                let Some(image) = images.get(crate::mask_key(u).as_str()) else { continue };
                let (size, pos, repeat) = m.layer(i);
                let tile = tile_rect(size, pos, area, (image.width, image.height));
                out.push(MaskLayer { area, source: MaskSource::Image { tile, repeat, bitmap: std::sync::Arc::clone(&image.bitmap) } });
            }
        }
    }
    Some(out)
}

/// One tile of an image in positioning area `area` (CSS Backgrounds 3
/// §3.9 sizing, §3.6 positioning). An image without an intrinsic size
/// (`0×0`) is sized as the area.
pub(crate) fn tile_rect(size: BgSize, pos: (LengthPercentage, LengthPercentage), area: RectF, intrinsic: (f32, f32)) -> RectF {
    let (iw, ih) = if intrinsic.0 > 0.0 && intrinsic.1 > 0.0 { intrinsic } else { (area.w, area.h) };
    let ratio = if ih > 0.0 { iw / ih } else { 1.0 };
    let (w, h) = match size {
        BgSize::Cover | BgSize::Contain => {
            let (sx, sy) = (area.w / iw.max(1e-6), area.h / ih.max(1e-6));
            let k = if matches!(size, BgSize::Cover) { sx.max(sy) } else { sx.min(sy) };
            (iw * k, ih * k)
        }
        BgSize::Explicit(w, h) => match (w.map(|l| l.resolve(area.w)), h.map(|l| l.resolve(area.h))) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, w / ratio),
            (None, Some(h)) => (h * ratio, h),
            (None, None) => (iw, ih),
        },
    };
    let x = area.x + pos.0.resolve(area.w - w);
    let y = area.y + pos.1.resolve(area.h - h);
    RectF::new(x, y, w.max(0.0), h.max(0.0))
}

/// Places a gradient in its positioning area.
pub(crate) fn layout_gradient(g: &ComputedGradient, r: RectF) -> Option<Gradient> {
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let (shape, length) = match &g.shape {
        GradientShape::Linear(dir) => {
            // §3.1.1: the gradient line passes through the centre; its
            // length makes the corners take the end colours.
            let angle = match *dir {
                LinearDirection::Angle(a) => a,
                LinearDirection::To(h, v) if h != 0 && v != 0 => {
                    // "Magic corners": perpendicular to the diagonal that
                    // joins the two neighbouring corners.
                    f32::atan2(f32::from(h) * r.h, -f32::from(v) * r.w)
                }
                LinearDirection::To(h, v) => f32::atan2(f32::from(h), -f32::from(v)),
            };
            let (sin, cos) = angle.sin_cos();
            let len = (r.w * sin).abs() + (r.h * cos).abs();
            let (dx, dy) = (sin * len / 2.0, -cos * len / 2.0);
            (GfxShape::Linear { start: (cx - dx, cy - dy), end: (cx + dx, cy + dy) }, len)
        }
        GradientShape::Radial { circle, size, at } => {
            let (px, py) = (r.x + at.0.resolve(r.w), r.y + at.1.resolve(r.h));
            let (dl, dr, dt, db) = ((px - r.x).abs(), (r.x + r.w - px).abs(), (py - r.y).abs(), (r.y + r.h - py).abs());
            let corner = |pick: fn(f32, f32) -> f32| (pick(dl, dr), pick(dt, db));
            let (rx, ry) = match (size, circle) {
                (RadialExtent::ClosestSide, true) => {
                    let m = dl.min(dr).min(dt).min(db);
                    (m, m)
                }
                (RadialExtent::FarthestSide, true) => {
                    let m = dl.max(dr).max(dt).max(db);
                    (m, m)
                }
                (RadialExtent::ClosestCorner, true) => {
                    let (x, y) = corner(f32::min);
                    let d = x.hypot(y);
                    (d, d)
                }
                (RadialExtent::FarthestCorner, true) => {
                    let (x, y) = corner(f32::max);
                    let d = x.hypot(y);
                    (d, d)
                }
                (RadialExtent::ClosestSide, false) => corner(f32::min),
                (RadialExtent::FarthestSide, false) => corner(f32::max),
                // §3.2.2: the side ellipse scaled by √2 to reach the corner.
                (RadialExtent::ClosestCorner, false) => {
                    let (x, y) = corner(f32::min);
                    (x * std::f32::consts::SQRT_2, y * std::f32::consts::SQRT_2)
                }
                (RadialExtent::FarthestCorner, false) => {
                    let (x, y) = corner(f32::max);
                    (x * std::f32::consts::SQRT_2, y * std::f32::consts::SQRT_2)
                }
                (RadialExtent::Explicit(a, _), true) => {
                    let d = a.resolve(r.w);
                    (d, d)
                }
                (RadialExtent::Explicit(a, b), false) => (a.resolve(r.w), b.resolve(r.h)),
            };
            (GfxShape::Radial { center: (px, py), rx, ry }, rx)
        }
    };
    Some(Gradient { shape, stops: resolve_stops(&g.stops, length), repeat: g.repeating })
}

/// Stop offsets along a gradient line of `length` px (§3.4.3): the first
/// and last default to 0 and 1, each is at least the largest before it,
/// and runs without positions are spread evenly between their neighbours.
fn resolve_stops(stops: &[(chrominos_css::Rgba, Option<chrominos_style::LengthPercentage>)], length: f32) -> Vec<(f32, Color)> {
    let n = stops.len();
    let mut pos: Vec<Option<f32>> =
        stops.iter().map(|(_, p)| p.as_ref().map(|p| if length > 0.0 { p.resolve(length) / length } else { 0.0 })).collect();
    if let Some(first) = pos.first_mut() {
        first.get_or_insert(0.0);
    }
    if let Some(last) = pos.last_mut() {
        last.get_or_insert(1.0);
    }
    let mut max = f32::NEG_INFINITY;
    for p in pos.iter_mut().flatten() {
        max = max.max(*p);
        *p = max;
    }
    let mut i = 0;
    while i < n {
        if pos[i].is_some() {
            i += 1;
            continue;
        }
        let start = i - 1; // the first stop always has a position
        let end = (i..n).find(|&j| pos[j].is_some()).expect("the last stop has a position");
        let (a, b) = (pos[start].unwrap_or(0.0), pos[end].unwrap_or(1.0));
        #[allow(clippy::cast_precision_loss)]
        for (k, slot) in pos.iter_mut().enumerate().take(end).skip(i) {
            *slot = Some(a + (b - a) * (k - start) as f32 / (end - start) as f32);
        }
        i = end;
    }
    stops.iter().zip(pos).map(|((c, _), p)| (p.unwrap_or(0.0), Color::rgba(c.r, c.g, c.b, c.a))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrominos_css::Rgba;
    use chrominos_style::LengthPercentage;

    #[test]
    fn stop_positions() {
        let c = Rgba::WHITE;
        let offsets = |stops: Vec<Option<LengthPercentage>>| -> Vec<f32> {
            resolve_stops(&stops.into_iter().map(|p| (c, p)).collect::<Vec<_>>(), 200.0).into_iter().map(|(o, _)| o).collect()
        };
        assert_eq!(offsets(vec![None, None, None]), [0.0, 0.5, 1.0]);
        assert_eq!(offsets(vec![None, Some(LengthPercentage::Px(50.0)), None, None]), [0.0, 0.25, 0.625, 1.0]);
        // Out-of-order positions are raised to the largest before them.
        assert_eq!(
            offsets(vec![None, Some(LengthPercentage::Percent(60.0)), Some(LengthPercentage::Percent(20.0)), None]),
            [0.0, 0.6, 0.6, 1.0]
        );
    }

    #[test]
    fn linear_geometry() {
        let r = RectF::new(0.0, 0.0, 200.0, 100.0);
        let g = |dir| ComputedGradient {
            shape: GradientShape::Linear(dir),
            stops: vec![(Rgba::WHITE, None), (Rgba::WHITE, None)],
            repeating: false,
        };
        let line = |dir| match layout_gradient(&g(dir), r).unwrap().shape {
            GfxShape::Linear { start, end } => (start, end),
            GfxShape::Radial { .. } => unreachable!(),
        };
        let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3;
        // Default: top to bottom.
        let (s, e) = line(LinearDirection::To(0, 1));
        assert!(near(s, (100.0, 0.0)) && near(e, (100.0, 100.0)));
        // 90deg = to right.
        let (s, e) = line(LinearDirection::Angle(90f32.to_radians()));
        assert!(near(s, (0.0, 50.0)) && near(e, (200.0, 50.0)), "{s:?} {e:?}");
        // To a corner: the corners themselves get the end colours, so the
        // top-right and bottom-left corners lie on the 50% line.
        let (s, e) = line(LinearDirection::To(1, 1));
        let along = |p: (f32, f32)| ((p.0 - s.0) * (e.0 - s.0) + (p.1 - s.1) * (e.1 - s.1)) / ((e.0 - s.0).powi(2) + (e.1 - s.1).powi(2));
        assert!((along((0.0, 0.0))).abs() < 1e-3 && (along((200.0, 100.0)) - 1.0).abs() < 1e-3);
        assert!((along((200.0, 0.0)) - 0.5).abs() < 1e-3 && (along((0.0, 100.0)) - 0.5).abs() < 1e-3);
    }
}
