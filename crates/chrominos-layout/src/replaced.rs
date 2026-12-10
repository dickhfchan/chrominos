//! Sizing of replaced elements (`<img>`): CSS 2 §10.3.2 / §10.6.2 with the
//! §10.4 min/max constraint table, and CSS Sizing 3's aspect-ratio transfer
//! when only one dimension is specified. Blink: `LayoutReplaced::ComputeReplacedLogicalWidth`
//! / `ComputeReplacedLogicalHeight`.

use chrominos_css::properties::BoxSizing;
use chrominos_style::{ComputedStyle, LengthPercentageAuto};

/// The used content-box size of a replaced box with natural size `natural`,
/// or, when `natural.0` is negative, no natural size but the aspect ratio
/// `-natural.0 / natural.1` (an `<svg>` with only a `viewBox`), in a containing block of `cb_width` × `cb_height` (`None` = indefinite:
/// percentages behave as `auto`, as for intrinsic sizing).
pub(crate) fn used_size(style: &ComputedStyle, natural: (f32, f32), cb_width: Option<f32>, cb_height: Option<f32>) -> (f32, f32) {
    let basis = cb_width.unwrap_or(0.0);
    let bp_h = style.border_width[1] + style.border_width[3] + style.padding[1].resolve(basis) + style.padding[3].resolve(basis);
    let bp_v = style.border_width[0] + style.border_width[2] + style.padding[0].resolve(basis) + style.padding[2].resolve(basis);
    let content = |v: LengthPercentageAuto, cb: Option<f32>, bp: f32| {
        v.resolve_opt(cb).map(|v| match style.box_sizing {
            BoxSizing::ContentBox => v,
            BoxSizing::BorderBox => (v - bp).max(0.0),
        })
    };
    let w = content(style.width, cb_width, bp_h);
    let h = content(style.height, cb_height, bp_v);
    let min_w = content(style.min_width, cb_width, bp_h).unwrap_or(0.0);
    let max_w = content(style.max_width, cb_width, bp_h).unwrap_or(f32::INFINITY).max(min_w);
    let min_h = content(style.min_height, cb_height, bp_v).unwrap_or(0.0);
    let max_h = content(style.max_height, cb_height, bp_v).unwrap_or(f32::INFINITY).max(min_h);
    let clamp_w = |v: f32| v.min(max_w).max(min_w);
    let clamp_h = |v: f32| v.min(max_h).max(min_h);

    let (mut nw, mut nh) = natural;
    if nw < 0.0 && nh > 0.0 {
        // No natural size: `auto` fills the containing block's width
        // (CSS 2 §10.3.2, as Blink sizes an outer `<svg>`), or is 300px
        // when that is unknown; the height follows the ratio.
        let r = -nw / nh;
        let margins = style.margin[1].resolve(basis).unwrap_or(0.0) + style.margin[3].resolve(basis).unwrap_or(0.0);
        nw = cb_width.map_or(300.0, |cb| (cb - margins - bp_h).max(0.0));
        nh = nw / r;
    }
    // `aspect-ratio` (CSS Sizing 4 §5.1): a bare ratio replaces the
    // natural one; with `auto` it serves only when there is none (an
    // image that has not loaded keeps the room its attributes ask for).
    let natural_ratio = (nw > 0.0 && nh > 0.0).then(|| nw / nh);
    let ratio = match style.aspect_ratio {
        Some((false, r)) => Some(r),
        Some((true, r)) => natural_ratio.or(Some(r)),
        None => natural_ratio,
    };
    match (w, h) {
        (Some(w), Some(h)) => (clamp_w(w), clamp_h(h)),
        (Some(w), None) => {
            let w = clamp_w(w);
            (w, clamp_h(ratio.map_or(nh, |r| w / r)))
        }
        (None, Some(h)) => {
            let h = clamp_h(h);
            (clamp_w(ratio.map_or(nw, |r| h * r)), h)
        }
        (None, None) if ratio.is_none() => (clamp_w(nw), clamp_h(nh)),
        (None, None) => constrain(nw, nh, (min_w, max_w), (min_h, max_h)),
    }
}

/// The CSS 2 §10.4 table for `width: auto; height: auto` with an aspect
/// ratio: resolve min/max violations while keeping the ratio if possible.
fn constrain(w: f32, h: f32, (min_w, max_w): (f32, f32), (min_h, max_h): (f32, f32)) -> (f32, f32) {
    let (over_w, under_w, over_h, under_h) = (w > max_w, w < min_w, h > max_h, h < min_h);
    match (over_w, under_w, over_h, under_h) {
        (true, _, true, _) if max_w / w <= max_h / h => (max_w, min_h.max(max_w * h / w)),
        (true, _, true, _) => (min_w.max(max_h * w / h), max_h),
        (_, true, _, true) if min_w / w <= min_h / h => (max_w.min(min_h * w / h), min_h),
        (_, true, _, true) => (min_w, max_h.min(min_w * h / w)),
        (_, true, true, _) => (min_w, max_h),
        (true, _, _, true) => (max_w, min_h),
        (true, ..) => (max_w, min_h.max(max_w * h / w)),
        (_, true, ..) => (min_w, max_h.min(min_w * h / w)),
        (_, _, true, _) => (min_w.max(max_h * w / h), max_h),
        (_, _, _, true) => (max_w.min(min_h * w / h), min_h),
        _ => (w, h),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(f: impl FnOnce(&mut ComputedStyle)) -> ComputedStyle {
        let mut s = ComputedStyle::default();
        f(&mut s);
        s
    }

    #[test]
    fn natural_and_ratio_transfer() {
        let s = style(|_| {});
        assert_eq!(used_size(&s, (200.0, 100.0), Some(800.0), None), (200.0, 100.0));
        let s = style(|s| s.width = LengthPercentageAuto::Px(100.0));
        assert_eq!(used_size(&s, (200.0, 100.0), Some(800.0), None), (100.0, 50.0));
        let s = style(|s| s.height = LengthPercentageAuto::Px(30.0));
        assert_eq!(used_size(&s, (200.0, 100.0), Some(800.0), None), (60.0, 30.0));
        let s = style(|s| s.width = LengthPercentageAuto::Percent(50.0));
        assert_eq!(used_size(&s, (200.0, 100.0), Some(300.0), None), (150.0, 75.0));
        assert_eq!(used_size(&s, (200.0, 100.0), None, None), (200.0, 100.0), "indefinite % → auto");
        // Ratio only: fill the containing block.
        let s = style(|_| {});
        assert_eq!(used_size(&s, (-2.0, 1.0), Some(300.0), None), (300.0, 150.0));
        assert_eq!(used_size(&s, (-1.0, 1.0), None, None), (300.0, 300.0));
        let s = style(|s| s.height = LengthPercentageAuto::Px(30.0));
        assert_eq!(used_size(&s, (-2.0, 1.0), Some(800.0), None), (60.0, 30.0));
    }

    #[test]
    fn min_max_keep_ratio() {
        let s = style(|s| s.max_width = LengthPercentageAuto::Px(100.0));
        assert_eq!(used_size(&s, (400.0, 200.0), Some(800.0), None), (100.0, 50.0));
        let s = style(|s| s.min_height = LengthPercentageAuto::Px(100.0));
        assert_eq!(used_size(&s, (40.0, 20.0), Some(800.0), None), (200.0, 100.0));
        let s = style(|s| {
            s.max_width = LengthPercentageAuto::Px(100.0);
            s.max_height = LengthPercentageAuto::Px(20.0);
        });
        assert_eq!(used_size(&s, (400.0, 200.0), Some(800.0), None), (40.0, 20.0));
    }
}
