//! Driving Google Chrome / Chromium headless to produce reference screenshots.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Locates a Chrome or Chromium executable.
///
/// Order: `$CHROME_PATH`, the standard macOS app bundles, then common binary
/// names on `$PATH`.
#[must_use]
pub fn find_chrome() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("CHROME_PATH") {
        return Some(PathBuf::from(p));
    }
    let mac = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
    ];
    if let Some(p) = mac.iter().map(PathBuf::from).find(|p| p.exists()) {
        return Some(p);
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for name in ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "chrome"] {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// The Chrome version string, e.g. `Google Chrome 158.0.8127.108`.
#[must_use]
pub fn chrome_version(chrome: &Path) -> Option<String> {
    let out = Command::new(chrome).arg("--version").output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Captures a viewport screenshot of `url` at `width`×`height`.
///
/// Flags pin everything that would otherwise vary between runs: device
/// scale factor 1, no scrollbars, white default background, a fresh profile,
/// and a virtual-time budget so the load completes deterministically.
///
/// # Errors
/// Returns a description if Chrome fails or produces no file.
pub fn screenshot(chrome: &Path, url: &str, width: u32, height: u32, out: &Path, profile_dir: &Path) -> Result<(), String> {
    let _ = std::fs::remove_file(out);
    let status = Command::new(chrome)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--hide-scrollbars",
            "--force-device-scale-factor=1",
            "--default-background-color=ffffffff",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-extensions",
            "--disable-sync",
            "--mute-audio",
            "--virtual-time-budget=3000",
            "--run-all-compositor-stages-before-draw",
        ])
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg(format!("--window-size={width},{height}"))
        .arg(format!("--screenshot={}", out.display()))
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("failed to launch Chrome: {e}"))?;
    if !out.exists() {
        return Err(format!("Chrome exited with {status} without writing a screenshot"));
    }
    Ok(())
}
