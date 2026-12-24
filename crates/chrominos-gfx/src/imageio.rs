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

/// The most decodes the system runs at once. ImageIO hands AVIF and HEIC
/// to the media decoding service, which serves a few requests at a time:
/// a page with a hundred AVIF pictures (Amazon's deals grid) decoding all
/// at once left every decode waiting on the service, and the page never
/// reached `load`. Chrome too decodes on a few worker threads.
fn max_decodes() -> usize {
    std::thread::available_parallelism().map_or(2, std::num::NonZero::get).clamp(1, 4)
}

/// Decodes running now, and the condition decoders wait on for a turn.
static RUNNING: (std::sync::Mutex<usize>, std::sync::Condvar) = (std::sync::Mutex::new(0), std::sync::Condvar::new());

/// A turn at the system's decoder: taken by [`Turn::take`], given back
/// when dropped.
struct Turn;

impl Turn {
    fn take() -> Self {
        let (count, freed) = &RUNNING;
        let mut n = count.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        while *n >= max_decodes() {
            n = freed.wait(n).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        *n += 1;
        Self
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let (count, freed) = &RUNNING;
        *count.lock().unwrap_or_else(std::sync::PoisonError::into_inner) -= 1;
        freed.notify_one();
    }
}

/// Decodes `bytes` to `(width, height, premultiplied sRGB RGBA rows from
/// the top)`, if the system can read the format. At most
/// [`max_decodes`] run at once; the others wait their turn.
pub(crate) fn decode(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let _turn = Turn::take();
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Many pictures decoded at once all finish, never more than
    /// [`max_decodes`] at a time.
    #[test]
    fn many_decodes_at_once_take_turns() {
        let avif = include_bytes!("../testdata/red-blue.avif");
        let peak = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..64 {
                s.spawn(|| {
                    assert!(decode(avif).is_some());
                    let now = *RUNNING.0.lock().unwrap();
                    peak.fetch_max(now, std::sync::atomic::Ordering::Relaxed);
                });
            }
        });
        assert!(peak.load(std::sync::atomic::Ordering::Relaxed) <= max_decodes());
        // Other tests decode at the same time: theirs end soon, a turn not
        // given back never does.
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while *RUNNING.0.lock().unwrap() != 0 {
            assert!(std::time::Instant::now() < end, "every turn was given back");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}
