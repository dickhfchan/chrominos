//! Platform font defaults, matching Chromium's per-OS settings
//! (`chrome/app/resources/locale_settings_*.grd` and
//! `platform/fonts/<os>/font_cache_<os>`).

use crate::FamilyName;

/// Sets the families that CSS generic names map to.
pub(crate) fn configure_generic_families(db: &mut fontdb::Database) {
    if cfg!(target_os = "macos") {
        db.set_serif_family("Times");
        db.set_sans_serif_family("Helvetica");
        // Recent Chrome releases on macOS resolve generic monospace to Menlo
        // (verified with the metrics probe in docs/testing/TESTING.md).
        db.set_monospace_family("Menlo");
        db.set_cursive_family("Apple Chancery");
        db.set_fantasy_family("Papyrus");
    } else if cfg!(target_os = "windows") {
        db.set_serif_family("Times New Roman");
        db.set_sans_serif_family("Arial");
        db.set_monospace_family("Consolas");
        db.set_cursive_family("Comic Sans MS");
        db.set_fantasy_family("Impact");
    } else {
        // Linux: what fontconfig typically resolves to on a stock distro.
        db.set_serif_family("DejaVu Serif");
        db.set_sans_serif_family("DejaVu Sans");
        db.set_monospace_family("DejaVu Sans Mono");
    }
}

/// What stands in for `system-ui` when the system font itself cannot be
/// loaded (see `FontContext::system_face`): on macOS Helvetica Neue, the
/// closest face that can be matched by name.
pub(crate) fn system_ui_substitute() -> FamilyName {
    if cfg!(target_os = "macos") { FamilyName::Named("Helvetica Neue".into()) } else { FamilyName::SystemUi }
}

/// Families tried, in order, for characters the selected face lacks.
pub(crate) const FALLBACK_FAMILIES: &[&str] = &[
    "Helvetica",
    "Arial Unicode MS",
    "PingFang SC",
    "Hiragino Sans",
    "Apple SD Gothic Neo",
    "Apple Symbols",
    "Menlo",
    "Segoe UI Symbol",
    "Noto Sans",
    "Noto Sans CJK SC",
    "DejaVu Sans",
];

/// Resolves names that platforms treat as aliases (as Blink's
/// `FontCache::GetFamilyNameForCharacter` / alias tables do).
pub(crate) fn resolve_alias(f: &FamilyName) -> FamilyName {
    match f {
        FamilyName::Named(n) => {
            let lower = n.to_ascii_lowercase();
            match lower.as_str() {
                "-apple-system" | "blinkmacsystemfont" | "system-ui" => resolve_alias(&FamilyName::SystemUi),
                _ => f.clone(),
            }
        }
        _ => f.clone(),
    }
}
