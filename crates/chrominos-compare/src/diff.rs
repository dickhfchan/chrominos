//! Pixel comparison.

use chrominos_gfx::Image;

/// Comparison metrics between a reference and a candidate image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DiffStats {
    /// Pixels compared (intersection of both sizes).
    pub pixels: u64,
    /// Pixels whose largest channel difference exceeds the tolerance.
    pub mismatched: u64,
    /// Pixels that differ at all, in any RGBA channel (FR-CMP-7's count).
    pub changed: u64,
    /// `mismatched / pixels * 100`.
    pub mismatch_percent: f64,
    /// Mean absolute channel error over all pixels (0–255).
    pub mean_abs_error: f64,
    /// Whether the images had different dimensions.
    pub size_mismatch: bool,
}

/// Compares `a` (reference) with `b`; returns stats and a visualisation:
/// matching pixels are shown faded, mismatches in magenta.
#[must_use]
pub fn diff(a: &Image, b: &Image, tolerance: u8) -> (DiffStats, Image) {
    let w = a.width.min(b.width);
    let h = a.height.min(b.height);
    let mut out = Image { width: w, height: h, rgba: vec![0; (w * h * 4) as usize] };
    let mut mismatched = 0u64;
    let mut changed = 0u64;
    let mut total_err = 0u64;
    for y in 0..h {
        for x in 0..w {
            let pa = a.pixel(x, y);
            let pb = b.pixel(x, y);
            let mut max_d = 0u8;
            for c in 0..3 {
                let d = pa[c].abs_diff(pb[c]);
                total_err += u64::from(d);
                max_d = max_d.max(d);
            }
            if pa != pb {
                changed += 1;
            }
            let i = ((y * w + x) * 4) as usize;
            if max_d > tolerance {
                mismatched += 1;
                out.rgba[i..i + 4].copy_from_slice(&[255, 0, 255, 255]);
            } else {
                // Faded greyscale of the reference for context.
                let l = (u16::from(pa[0]) * 3 + u16::from(pa[1]) * 6 + u16::from(pa[2])) / 10;
                let faded = u8::try_from(200 + l * 55 / 255).unwrap_or(255);
                out.rgba[i..i + 4].copy_from_slice(&[faded, faded, faded, 255]);
            }
        }
    }
    let pixels = u64::from(w) * u64::from(h);
    #[allow(clippy::cast_precision_loss)]
    let stats = DiffStats {
        pixels,
        mismatched,
        changed,
        mismatch_percent: if pixels == 0 { 100.0 } else { mismatched as f64 * 100.0 / pixels as f64 },
        mean_abs_error: if pixels == 0 { 255.0 } else { total_err as f64 / (pixels * 3) as f64 },
        size_mismatch: a.width != b.width || a.height != b.height,
    };
    (stats, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, c: [u8; 4]) -> Image {
        Image { width: w, height: h, rgba: c.repeat((w * h) as usize) }
    }

    #[test]
    fn identical_images_match() {
        let a = solid(4, 4, [10, 20, 30, 255]);
        let (s, _) = diff(&a, &a, 0);
        assert_eq!(s.mismatched, 0);
        assert_eq!(s.changed, 0);
        assert_eq!(s.mean_abs_error, 0.0);
    }

    #[test]
    fn tolerance_and_mismatch() {
        let a = solid(2, 1, [100, 100, 100, 255]);
        let mut b = a.clone();
        b.rgba[0] = 105; // within tolerance
        b.rgba[4] = 200; // beyond
        let (s, vis) = diff(&a, &b, 8);
        assert_eq!(s.mismatched, 1);
        assert_eq!(s.changed, 2);
        assert_eq!(s.mismatch_percent, 50.0);
        assert_eq!(vis.pixel(1, 0), [255, 0, 255, 255]);
    }

    #[test]
    fn alpha_alone_counts_as_a_change() {
        let a = solid(1, 1, [1, 2, 3, 255]);
        let b = solid(1, 1, [1, 2, 3, 254]);
        assert_eq!(diff(&a, &b, 24).0.changed, 1);
    }
}
