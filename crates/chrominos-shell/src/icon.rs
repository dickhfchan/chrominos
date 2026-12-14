//! The app's icon: Chrominos's own mark (`assets/logo.svg`, four colour
//! tiles around a domino), rendered at startup. It is the window icon
//! where the platform shows one (Windows, X11), and on macOS the Dock's
//! application icon.

use winit::window::Icon;

/// The logo's SVG source.
pub const LOGO_SVG: &str = include_str!("../assets/logo.svg");

/// The logo at `size`×`size` pixels.
fn render(size: u32) -> Option<chrominos_gfx::Bitmap> {
    chrominos_gfx::Bitmap::from_svg(LOGO_SVG, size, size).ok()
}

/// The window icon (256 px; platforms scale it down).
pub fn window_icon() -> Option<Icon> {
    let b = render(256)?;
    Icon::from_rgba(b.to_rgba(), b.width(), b.height()).ok()
}

/// Sets the Dock icon. A bare binary has no bundle icon, so macOS would
/// show a generic one; this replaces it for as long as the app runs.
#[cfg(target_os = "macos")]
pub fn set_dock_icon() {
    if let Some(png) = render(512).and_then(|b| b.png().ok()) {
        mac::set_application_icon(&png);
    }
}

// AppKit through Objective-C messages, as in `dialogs.rs`: on the main
// thread, with the argument types AppKit declares.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod mac {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};

    pub fn set_application_icon(png: &[u8]) {
        let (Some(data_cls), Some(image_cls), Some(app_cls)) =
            (AnyClass::get(c"NSData"), AnyClass::get(c"NSImage"), AnyClass::get(c"NSApplication"))
        else {
            return;
        };
        // SAFETY: each message names a method these classes declare, with
        // its argument types; `png` outlives the `NSData` copy made from it.
        unsafe {
            let data: *mut AnyObject = msg_send![data_cls, dataWithBytes: png.as_ptr().cast::<std::ffi::c_void>(), length: png.len()];
            if data.is_null() {
                return;
            }
            let image: *mut AnyObject = msg_send![image_cls, alloc];
            let image: *mut AnyObject = msg_send![image, initWithData: data];
            if image.is_null() {
                return;
            }
            let app: *mut AnyObject = msg_send![app_cls, sharedApplication];
            let () = msg_send![app, setApplicationIconImage: image];
            let () = msg_send![image, release];
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_logo_renders_round_and_opaque_inside() {
        let b = super::render(64).expect("logo.svg renders");
        let px = b.to_rgba();
        let at = |x: usize, y: usize| px[(y * 64 + x) * 4 + 3];
        assert_eq!(at(0, 0), 0, "corners outside the disc are transparent");
        assert_eq!(at(32, 2), 255, "the disc is opaque");
        assert!(super::window_icon().is_some());
    }
}
