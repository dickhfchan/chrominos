//! Glyph rasterisation with a process-wide coverage-mask cache.
//!
//! Glyphs are rasterised from their outlines with tiny-skia's anti-aliased
//! path filler at one of four horizontal sub-pixel phases (as Skia does with
//! `kSubpixelRounding`), so text can be positioned at fractional x without
//! blurring or rasterising every glyph instance. Baselines are snapped to
//! whole device pixels, matching Chromium's behaviour for horizontal text.
//!
//! On Linux Chrome draws text as fontconfig asks: hinted vertically
//! (`hintslight`, FreeType's light auto-hinting) with RGB sub-pixel (LCD)
//! anti-aliasing. The CPU path does the same there: hinted outlines are
//! rasterised at three times the horizontal resolution and put through
//! FreeType's default LCD filter.
//!
//! Colour glyphs (emoji) are images: an `sbix` (or `CBDT`) strike's PNG,
//! decoded and scaled to the size drawn, or a `COLR` glyph painted in
//! colour; they keep their own colours, drawn with the text colour's
//! alpha only, as Skia draws them. Their pixels are held in the same
//! cache, within a byte budget of their own ([`COLOR_BUDGET`]).

use crate::{Color, PositionedGlyph, RectF};
use chrominos_text::{FaceId, FontContext, OutlineBuilder};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Horizontal sub-pixel phases per pixel.
const SUBPIXEL_STEPS: f32 = 4.0;

/// Whether glyphs get RGB sub-pixel coverage (`CHROMINOS_LCD_TEXT=0` turns
/// it off): on Linux, as Chrome with fontconfig's default `rgba` setting.
fn lcd_text() -> bool {
    static LCD: OnceLock<bool> = OnceLock::new();
    *LCD.get_or_init(|| {
        let default = !cfg!(any(target_os = "macos", target_os = "windows"));
        std::env::var("CHROMINOS_LCD_TEXT").map_or(default, |v| v != "0")
    })
}

/// FreeType's default LCD filter (`FT_LCD_FILTER_DEFAULT`), in 256ths.
const LCD_FILTER: [u32; 5] = [0x08, 0x4D, 0x56, 0x4D, 0x08];

/// Coverage gamma. Chromium on macOS renders text through CoreText with
/// font smoothing, which visibly thickens stems compared with a plain
/// analytic rasteriser. Boosting coverage with `c^(1/gamma)` approximates
/// that; the default was tuned with `chrominos-compare` against Chrome.
/// Override with `CHROMINOS_TEXT_GAMMA` for experiments.
fn coverage_lut() -> &'static [u8; 256] {
    static LUT: OnceLock<[u8; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        let default = if cfg!(target_os = "macos") { DEFAULT_TEXT_GAMMA_MAC } else { 1.0 };
        let gamma: f32 = std::env::var("CHROMINOS_TEXT_GAMMA").ok().and_then(|v| v.parse().ok()).unwrap_or(default);
        let mut lut = [0u8; 256];
        for (i, v) in lut.iter_mut().enumerate() {
            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            {
                *v = ((i as f32 / 255.0).powf(1.0 / gamma) * 255.0).round() as u8;
            }
        }
        lut
    })
}

const DEFAULT_TEXT_GAMMA_MAC: f32 = 1.3;

/// A rasterised glyph: 8-bit coverage plus its offset from the pen position.
#[derive(Debug)]
pub struct GlyphMask {
    /// Offset of the mask's left edge from the (whole-pixel) pen x.
    pub left: i32,
    /// Offset of the mask's top edge from the baseline.
    pub top: i32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Coverage, row-major, gamma-adjusted as drawn.
    pub coverage: Vec<u8>,
    /// Per-channel (R, G, B) coverage for LCD text, row-major, the same
    /// size; `None` for greyscale text.
    pub lcd: Option<Vec<[u8; 3]>>,
    /// A colour glyph's premultiplied pixels, the same size (`coverage` is
    /// then their alpha).
    pub color: Option<Arc<tiny_skia::Pixmap>>,
}

/// Bytes of colour glyph pixels the cache holds at most: past it, they
/// are dropped (and drawn again from the font when met).
pub const COLOR_BUDGET: usize = 32 << 20;

/// What identifies a rasterised glyph: face, glyph, device size (bits)
/// and sub-pixel phase.
pub type Key = (FaceId, u16, u32, u8);

/// The coverage mask a glyph at device position `(g.x, g.y)` and device
/// `size` is drawn with, its cache key, and the device pixel its top left
/// lands on: what [`draw_glyph`] blends, for another rasteriser to draw
/// the same pixels.
pub fn glyph_mask(fonts: &FontContext, g: &PositionedGlyph, size: f32) -> Option<(Key, Arc<GlyphMask>, (i32, i32))> {
    let (ix, phase) = pen(g.x);
    let key = (g.face, g.glyph_id, size.to_bits(), phase);
    let mask = cached(fonts, key)?;
    #[allow(clippy::cast_possible_truncation)]
    let at = (ix as i32 + mask.left, g.y.round() as i32 + mask.top);
    Some((key, mask, at))
}

/// The whole pixel a pen at device `x` starts at, and its sub-pixel phase.
fn pen(x: f32) -> (f32, u8) {
    let mut ix = x.floor();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let mut phase = ((x - ix) * SUBPIXEL_STEPS).round() as u8;
    if f32::from(phase) >= SUBPIXEL_STEPS {
        phase = 0;
        ix += 1.0;
    }
    (ix, phase)
}

fn cache() -> &'static Mutex<HashMap<Key, Option<Arc<GlyphMask>>>> {
    static CACHE: OnceLock<Mutex<HashMap<Key, Option<Arc<GlyphMask>>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Bytes of colour pixels in the cache.
static COLOR_BYTES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The cached mask for `key`, rasterised on first use.
fn cached(fonts: &FontContext, key: Key) -> Option<Arc<GlyphMask>> {
    use std::sync::atomic::Ordering;
    let mut c = cache().lock().expect("glyph cache poisoned");
    if let Some(m) = c.get(&key) {
        return m.clone();
    }
    let (face, glyph, size, phase) = key;
    let mask = rasterize(fonts, face, glyph, f32::from_bits(size), phase).map(Arc::new);
    if let Some(p) = mask.as_ref().and_then(|m| m.color.as_ref()) {
        let bytes = p.data().len();
        if COLOR_BYTES.fetch_add(bytes, Ordering::Relaxed) + bytes > COLOR_BUDGET {
            c.retain(|_, m| m.as_ref().is_none_or(|m| m.color.is_none()));
            COLOR_BYTES.store(bytes, Ordering::Relaxed);
        }
    }
    c.insert(key, mask.clone());
    mask
}

/// Converts ttf-parser outline callbacks into a tiny-skia path (font units,
/// y up).
struct PathSink(tiny_skia::PathBuilder);

impl OutlineBuilder for PathSink {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

fn rasterize(fonts: &FontContext, face: FaceId, glyph: u16, size: f32, phase: u8) -> Option<GlyphMask> {
    if let Some(img) = fonts.raster_glyph(face, glyph, size) {
        return raster_image(&img, f32::from(phase) / SUBPIXEL_STEPS);
    }
    if fonts.is_color_glyph(face, glyph) {
        return crate::color_glyph::paint(fonts, face, glyph, size, f32::from(phase) / SUBPIXEL_STEPS);
    }
    // Hinted outlines come in pixels, the others in font units.
    let mut sink = PathSink(tiny_skia::PathBuilder::new());
    let hinted = lcd_text() && fonts.outline_glyph_hinted(face, glyph, size, &mut sink);
    if !hinted {
        sink = PathSink(tiny_skia::PathBuilder::new());
        if !fonts.outline_glyph(face, glyph, size, &mut sink) {
            return None;
        }
    }
    let path = sink.0.finish()?;
    let scale = if hinted { 1.0 } else { size / f32::from(fonts.units_per_em(face)) };
    let shift = f32::from(phase) / SUBPIXEL_STEPS;
    // Font units (y up) → pixels (y down), pen at (shift, 0).
    let to_px = tiny_skia::Transform::from_row(scale, 0.0, 0.0, -scale, shift, 0.0);
    let bounds = path.clone().transform(to_px)?.bounds();
    #[allow(clippy::cast_possible_truncation)]
    let (left, top) = (bounds.left().floor() as i32 - 1, bounds.top().floor() as i32 - 1);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (width, height) =
        ((bounds.right().ceil() as i32 - left + 1).max(1) as u32, (bounds.bottom().ceil() as i32 - top + 1).max(1) as u32);
    let lut = coverage_lut();
    if lcd_text() {
        return Some(rasterize_lcd(&path, to_px, (left, top, width, height), lut));
    }
    let mut mask = tiny_skia::Mask::new(width, height)?;
    #[allow(clippy::cast_precision_loss)]
    let t = to_px.post_translate(-left as f32, -top as f32);
    mask.fill_path(&path, tiny_skia::FillRule::Winding, true, t);
    let coverage = mask.take().into_iter().map(|c| lut[usize::from(c)]).collect();
    Some(GlyphMask { left, top, width, height, coverage, lcd: None, color: None })
}

/// Rasterises `path` at three samples per pixel across, filters them as
/// FreeType does for LCD text, and gives each pixel's R, G and B coverage
/// (and their mean, for greyscale drawing).
fn rasterize_lcd(
    path: &tiny_skia::Path,
    to_px: tiny_skia::Transform,
    (left, top, width, height): (i32, i32, u32, u32),
    lut: &[u8; 256],
) -> GlyphMask {
    // The filter spreads each sample over two neighbours each side.
    let (left, width) = (left - 1, width + 2);
    let sub_w = width * 3;
    #[allow(clippy::cast_precision_loss)]
    let t = to_px.post_translate(-left as f32, -top as f32).post_scale(3.0, 1.0);
    let samples = tiny_skia::Mask::new(sub_w, height).map(|mut m| {
        m.fill_path(path, tiny_skia::FillRule::Winding, true, t);
        m.take()
    });
    let samples = samples.unwrap_or_else(|| vec![0; (sub_w * height) as usize]);
    let (w, sw) = (width as usize, sub_w as usize);
    let mut lcd = vec![[0u8; 3]; w * height as usize];
    let mut coverage = vec![0u8; w * height as usize];
    for y in 0..height as usize {
        let row = &samples[y * sw..(y + 1) * sw];
        for x in 0..w {
            let mut px = [0u8; 3];
            for (c, out) in px.iter_mut().enumerate() {
                let centre = x * 3 + c;
                let v: u32 = LCD_FILTER
                    .iter()
                    .enumerate()
                    .filter_map(|(k, f)| (centre + k).checked_sub(2).and_then(|i| row.get(i)).map(|s| f * u32::from(*s)))
                    .sum();
                *out = lut[usize::try_from((v + 128) >> 8).unwrap_or(255).min(255)];
            }
            lcd[y * w + x] = px;
            coverage[y * w + x] = u8::try_from((u32::from(px[0]) + u32::from(px[1]) + u32::from(px[2]) + 1) / 3).unwrap_or(255);
        }
    }
    GlyphMask { left, top, width, height, coverage, lcd: Some(lcd), color: None }
}

/// A strike's image, decoded and scaled from its pixels per em to the em
/// it is drawn for, its left edge `shift` px right of the pen.
fn raster_image(img: &chrominos_text::RasterGlyph, shift: f32) -> Option<GlyphMask> {
    let decoded = image::load_from_memory_with_format(&img.png, image::ImageFormat::Png).ok()?.into_rgba8();
    let (sw, sh) = decoded.dimensions();
    if sw == 0 || sh == 0 || img.ppem == 0 {
        return None;
    }
    let mut src = decoded.into_raw();
    for px in src.as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        for c in &mut px[..3] {
            *c = u8::try_from((u32::from(*c) * a + 127) / 255).unwrap_or(255);
        }
    }
    let scale = img.em / f32::from(img.ppem);
    // The image's top left from the pen and baseline, in device pixels.
    #[allow(clippy::cast_precision_loss)]
    let (x0, y0) = (f32::from(img.x) * scale + shift, -(f32::from(img.y) + sh as f32) * scale + img.dy);
    let (left, top) = (x0.floor(), y0.floor());
    let (fx, fy) = (x0 - left, y0 - top);
    let (w, h, rgba) = resample(&src, sw, sh, scale, fx, fy);
    let mut pixmap = tiny_skia::Pixmap::new(w, h)?;
    pixmap.data_mut().copy_from_slice(&rgba);
    let coverage = rgba.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
    #[allow(clippy::cast_possible_truncation)]
    Some(GlyphMask { left: left as i32, top: top as i32, width: w, height: h, coverage, lcd: None, color: Some(Arc::new(pixmap)) })
}

/// Scales premultiplied RGBA pixels by `scale`, the image's top left at
/// `(fx, fy)` within the first pixel: each pixel the average of the source
/// area it covers (smooth when shrinking, as Core Text draws emoji), and
/// bilinear when growing.
fn resample(src: &[u8], sw: u32, sh: u32, scale: f32, fx: f32, fy: f32) -> (u32, u32, Vec<u8>) {
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (w, h) = (((fx + sw as f32 * scale).ceil() as u32).max(1), ((fy + sh as f32 * scale).ceil() as u32).max(1));
    let (swu, shu) = (sw as usize, sh as usize);
    let mut out = vec![0u8; (w * h * 4) as usize];
    let px = |x: usize, y: usize| &src[(y * swu + x) * 4..(y * swu + x) * 4 + 4];
    for dy in 0..h as usize {
        for dx in 0..w as usize {
            let mut acc = [0f32; 4];
            #[allow(clippy::cast_precision_loss)]
            if scale < 1.0 {
                // The source rectangle under this pixel.
                let (sx0, sx1) = (((dx as f32 - fx) / scale).max(0.0), ((dx as f32 + 1.0 - fx) / scale).min(sw as f32));
                let (sy0, sy1) = (((dy as f32 - fy) / scale).max(0.0), ((dy as f32 + 1.0 - fy) / scale).min(sh as f32));
                if sx1 <= sx0 || sy1 <= sy0 {
                    continue;
                }
                let area = 1.0 / (scale * scale);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                for y in sy0.floor() as usize..(sy1.ceil() as usize).min(shu) {
                    let wy = (sy1.min(y as f32 + 1.0) - sy0.max(y as f32)).max(0.0);
                    for x in sx0.floor() as usize..(sx1.ceil() as usize).min(swu) {
                        let wx = (sx1.min(x as f32 + 1.0) - sx0.max(x as f32)).max(0.0);
                        let p = px(x, y);
                        for c in 0..4 {
                            acc[c] += f32::from(p[c]) * wx * wy;
                        }
                    }
                }
                for a in &mut acc {
                    *a /= area;
                }
            } else {
                // Bilinear, from the centre of this pixel.
                let sx = (dx as f32 + 0.5 - fx) / scale - 0.5;
                let sy = (dy as f32 + 0.5 - fy) / scale - 0.5;
                let (x0, y0) = (sx.floor(), sy.floor());
                let (tx, ty) = (sx - x0, sy - y0);
                for (ox, oy, wgt) in [(0.0, 0.0, (1.0 - tx) * (1.0 - ty)), (1.0, 0.0, tx * (1.0 - ty)), (0.0, 1.0, (1.0 - tx) * ty), (1.0, 1.0, tx * ty)] {
                    let (x, y) = (x0 + ox, y0 + oy);
                    if x < 0.0 || y < 0.0 || x >= sw as f32 || y >= sh as f32 {
                        continue;
                    }
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let p = px(x as usize, y as usize);
                    for c in 0..4 {
                        acc[c] += f32::from(p[c]) * wgt;
                    }
                }
            }
            let i = (dy * w as usize + dx) * 4;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let a = acc[3].round().clamp(0.0, 255.0) as u8;
            for c in 0..3 {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    out[i + c] = (acc[c].round().clamp(0.0, 255.0) as u8).min(a);
                }
            }
            out[i + 3] = a;
        }
    }
    (w, h, out)
}

/// Draws one glyph (device coordinates) into `pixmap`, source-over.
pub(crate) fn draw_glyph(pixmap: &mut tiny_skia::Pixmap, fonts: &FontContext, g: &PositionedGlyph, size: f32, color: Color, clip: RectF) {
    if color.a == 0 {
        return;
    }
    let y = g.y.round();
    let (ix, phase) = pen(g.x);
    let key = (g.face, g.glyph_id, size.to_bits(), phase);
    let Some(mask) = cached(fonts, key) else { return };

    #[allow(clippy::cast_possible_truncation)]
    let (ox, oy) = (ix as i32 + mask.left, y as i32 + mask.top);
    #[allow(clippy::cast_possible_wrap)]
    let (pw, ph) = (pixmap.width() as i32, pixmap.height() as i32);
    #[allow(clippy::cast_possible_truncation)]
    let (cx0, cy0, cx1, cy1) = (
        (clip.x.floor() as i32).max(0),
        (clip.y.floor() as i32).max(0),
        ((clip.x + clip.w).ceil() as i32).min(pw),
        ((clip.y + clip.h).ceil() as i32).min(ph),
    );
    let data = pixmap.data_mut();
    let (sr, sg, sb, sa) = (u32::from(color.r), u32::from(color.g), u32::from(color.b), u32::from(color.a));
    for my in 0..mask.height {
        #[allow(clippy::cast_possible_wrap)]
        let py = oy + my as i32;
        if py < cy0 || py >= cy1 {
            continue;
        }
        for mx in 0..mask.width {
            #[allow(clippy::cast_possible_wrap)]
            let px = ox + mx as i32;
            if px < cx0 || px >= cx1 {
                continue;
            }
            let m = (my * mask.width + mx) as usize;
            let cov = u32::from(mask.coverage[m]);
            if cov == 0 {
                continue;
            }
            let a = cov * sa / 255; // source alpha 0..255
            #[allow(clippy::cast_sign_loss)]
            let i = ((py * pw + px) * 4) as usize;
            if let Some(color) = &mask.color {
                // A colour glyph: its own pixels, faded by the text's alpha.
                let src = &color.data()[m * 4..m * 4 + 4];
                let a = u32::from(src[3]) * sa / 255;
                for c in 0..3 {
                    let s = u32::from(src[c]) * sa / 255;
                    let d = u32::from(data[i + c]);
                    data[i + c] = u8::try_from(s + (d * (255 - a) + 127) / 255).unwrap_or(255);
                }
                let d = u32::from(data[i + 3]);
                data[i + 3] = u8::try_from(a + (d * (255 - a) + 127) / 255).unwrap_or(255);
                continue;
            }
            // Premultiplied source-over, per channel for LCD text over an
            // opaque pixel (Chrome draws it greyscale over a transparent
            // one, where the sub-pixel order is unknown).
            let lcd = mask.lcd.as_ref().filter(|_| data[i + 3] == 255).map(|l| l[m]);
            for (c, s) in [(0, sr), (1, sg), (2, sb)] {
                let a = lcd.map_or(a, |l| u32::from(l[c]) * sa / 255);
                let d = u32::from(data[i + c]);
                data[i + c] = u8::try_from((s * a + d * (255 - a) + 127) / 255).unwrap_or(255);
            }
            let d = u32::from(data[i + 3]);
            data[i + 3] = u8::try_from(a + (d * (255 - a) + 127) / 255).unwrap_or(255);
        }
    }
}
