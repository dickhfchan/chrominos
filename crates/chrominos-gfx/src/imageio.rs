//! Decoding with macOS's ImageIO the image formats the `image` crate does
//! not read: AVIF and HEIC (ADR-0028). Chrome decodes AVIF itself (with
//! dav1d); the pictures are the same, and the system's decoder needs no
//! AV1 decoder built in.
//!
//! This module is the gfx crate's only `unsafe` code: ImageIO and Core
//! Graphics are C APIs. Each call states why it is sound.
#![allow(unsafe_code)]

use objc2_core_foundation::{CFData, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo, kCGColorSpaceSRGB};
use objc2_image_io::CGImageSource;

/// The largest picture decoded, in pixels (a guard against a header that
/// claims an enormous size).
const MAX_PIXELS: usize = 64 << 20;

/// Decodes `bytes` to `(width, height, premultiplied sRGB RGBA rows from
/// the top)`, if the system can read the format.
pub(crate) fn decode(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let data = CFData::from_bytes(bytes);
    // SAFETY: `data` is a valid CFData for the call; no options.
    let source = unsafe { CGImageSource::with_data(&data, None) }?;
    // SAFETY: `source` is valid; index 0 of a source without one gives
    // null, which is `None`; no options.
    let image = unsafe { source.image_at_index(0, None) }?;
    let (w, h) = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
    if w == 0 || h == 0 || w.checked_mul(h)? > MAX_PIXELS {
        return None;
    }
    let mut pixels = vec![0u8; w * h * 4];
    // SAFETY: the constant is a static CFString of Core Graphics.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    // SAFETY: `pixels` holds `h` rows of `w * 4` bytes, the layout asked
    // for (8 bits per component, RGBA, premultiplied), and outlives the
    // context, which is dropped at the end of this function, before
    // `pixels` is moved out.
    let context =
        unsafe { CGBitmapContextCreate(pixels.as_mut_ptr().cast(), w, h, 8, w * 4, Some(&space), CGImageAlphaInfo::PremultipliedLast.0) }?;
    #[allow(clippy::cast_precision_loss)]
    let rect = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: w as f64, height: h as f64 } };
    CGContext::draw_image(Some(&context), rect, Some(&image));
    drop(context);
    Some((u32::try_from(w).ok()?, u32::try_from(h).ok()?, pixels))
}
