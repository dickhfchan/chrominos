//! The system's file dialogs, as Chrome uses them (ADR-0048): the folder
//! chooser behind Settings › Downloads › Change, and the save panel when
//! "Ask where to save each file" is on. AppKit's `NSOpenPanel` and
//! `NSSavePanel`, run modally on the main thread; elsewhere, none.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Wakes the main thread to show the folder chooser (pages ask from their
/// own threads).
static REQUEST: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// How a page's request reaches the main thread.
pub fn on_request(f: Box<dyn Fn() + Send + Sync>) {
    let _ = REQUEST.set(f);
}

/// Asks the main thread to show the download folder chooser.
pub fn request_download_dir() {
    if let Some(f) = REQUEST.get() {
        f();
    }
}

// AppKit is reached through Objective-C messages: each call below names
// a method of the class it is sent to, with the argument types AppKit
// declares, on the main thread, inside an autorelease pool.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod mac {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use std::ffi::{CStr, CString, c_char};
    use std::path::{Path, PathBuf};

    /// `NSModalResponseOK`.
    const OK: isize = 1;

    fn class(name: &CStr) -> Option<&'static AnyClass> {
        AnyClass::get(name)
    }

    /// An autoreleased `NSString`.
    unsafe fn ns_string(s: &str) -> *mut AnyObject {
        let c = CString::new(s.replace('\0', "")).unwrap_or_default();
        let Some(cls) = class(c"NSString") else { return std::ptr::null_mut() };
        unsafe { msg_send![cls, stringWithUTF8String: c.as_ptr()] }
    }

    /// An autoreleased file `NSURL` for directory `dir`.
    unsafe fn dir_url(dir: &Path) -> *mut AnyObject {
        let Some(cls) = class(c"NSURL") else { return std::ptr::null_mut() };
        unsafe {
            let path = ns_string(&dir.to_string_lossy());
            msg_send![cls, fileURLWithPath: path, isDirectory: Bool::YES]
        }
    }

    /// Runs `panel` modally; the chosen path.
    unsafe fn run(panel: *mut AnyObject) -> Option<PathBuf> {
        unsafe {
            let response: isize = msg_send![panel, runModal];
            if response != OK {
                return None;
            }
            let url: *mut AnyObject = msg_send![panel, URL];
            if url.is_null() {
                return None;
            }
            let path: *mut AnyObject = msg_send![url, path];
            if path.is_null() {
                return None;
            }
            let utf8: *const c_char = msg_send![path, UTF8String];
            (!utf8.is_null()).then(|| PathBuf::from(CStr::from_ptr(utf8).to_string_lossy().into_owned()))
        }
    }

    pub fn choose_folder(start: &Path) -> Option<PathBuf> {
        objc2::rc::autoreleasepool(|_| unsafe {
            let panel: *mut AnyObject = msg_send![class(c"NSOpenPanel")?, openPanel];
            let _: () = msg_send![panel, setCanChooseFiles: Bool::NO];
            let _: () = msg_send![panel, setCanChooseDirectories: Bool::YES];
            let _: () = msg_send![panel, setCanCreateDirectories: Bool::YES];
            let _: () = msg_send![panel, setAllowsMultipleSelection: Bool::NO];
            let _: () = msg_send![panel, setPrompt: ns_string("Select")];
            let _: () = msg_send![panel, setDirectoryURL: dir_url(start)];
            run(panel)
        })
    }

    /// The paper the system's print settings default to: `NSPrintInfo`'s
    /// paper name, e.g. "iso-a4" or "na-letter".
    pub fn default_paper() -> Option<String> {
        objc2::rc::autoreleasepool(|_| unsafe {
            let info: *mut AnyObject = msg_send![class(c"NSPrintInfo")?, sharedPrintInfo];
            if info.is_null() {
                return None;
            }
            let name: *mut AnyObject = msg_send![info, paperName];
            if name.is_null() {
                return None;
            }
            let utf8: *const c_char = msg_send![name, UTF8String];
            (!utf8.is_null()).then(|| CStr::from_ptr(utf8).to_string_lossy().into_owned())
        })
    }

    /// Puts a PNG image on the general pasteboard.
    pub fn copy_png(png: &[u8]) -> bool {
        let (Some(pb_cls), Some(data_cls)) = (class(c"NSPasteboard"), class(c"NSData")) else { return false };
        // SAFETY: AppKit's documented methods with their declared types.
        unsafe {
            let pb: *mut AnyObject = msg_send![pb_cls, generalPasteboard];
            if pb.is_null() {
                return false;
            }
            let _: isize = msg_send![pb, clearContents];
            let data: *mut AnyObject = msg_send![data_cls, dataWithBytes: png.as_ptr().cast::<std::ffi::c_void>(), length: png.len()];
            let ok: Bool = msg_send![pb, setData: data, forType: ns_string("public.png")];
            ok.as_bool()
        }
    }

    pub fn save_file(dir: &Path, name: &str) -> Option<PathBuf> {
        objc2::rc::autoreleasepool(|_| unsafe {
            let panel: *mut AnyObject = msg_send![class(c"NSSavePanel")?, savePanel];
            let _: () = msg_send![panel, setCanCreateDirectories: Bool::YES];
            let _: () = msg_send![panel, setDirectoryURL: dir_url(dir)];
            let _: () = msg_send![panel, setNameFieldStringValue: ns_string(name)];
            run(panel)
        })
    }
}

/// Asks for a folder, starting in `start`; `None` if cancelled. Main
/// thread only.
#[must_use]
pub fn choose_folder(start: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    return mac::choose_folder(start);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = start;
        None
    }
}

/// Copies a PNG image to the clipboard (Create QR code › Copy). Main
/// thread only.
pub fn copy_png(png: &[u8]) -> bool {
    #[cfg(target_os = "macos")]
    return mac::copy_png(png);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = png;
        false
    }
}

/// Asks where to save `name`, starting in `dir`; `None` if cancelled.
/// Main thread only.
#[must_use]
pub fn save_file(dir: &Path, name: &str) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    return mac::save_file(dir, name);
    #[cfg(not(target_os = "macos"))]
    Some(dir.join(name))
}

/// The system's default paper name, e.g. "iso-a4"; looked up once, on
/// the first call (make it on the main thread).
#[must_use]
pub fn default_paper() -> Option<String> {
    static PAPER: OnceLock<Option<String>> = OnceLock::new();
    PAPER
        .get_or_init(|| {
            #[cfg(target_os = "macos")]
            return mac::default_paper();
            #[cfg(not(target_os = "macos"))]
            None
        })
        .clone()
}
