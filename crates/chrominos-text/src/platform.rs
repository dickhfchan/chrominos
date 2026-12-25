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
        // Linux: Chrome's defaults (`locale_settings_linux.grd`) are Times
        // New Roman, Arial and fontconfig's "Monospace", each accepted
        // only as itself or a metric-compatible stand-in (Liberation,
        // Croscore); cursive and fantasy are rarely installed and then fall
        // back to the standard font, as in Chrome.
        let installed = |name: &str| db.faces().any(|f| f.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)));
        let first = |names: &[&str], fallback: &str| {
            names.iter().copied().find(|n| installed(n)).map_or_else(|| fallback.to_owned(), str::to_owned)
        };
        let serif = first(substitutes("Times New Roman"), "DejaVu Serif");
        let sans = first(substitutes("Arial"), "DejaVu Sans");
        let mono = fontconfig_match("monospace").filter(|n| installed(n)).unwrap_or_else(|| "DejaVu Sans Mono".to_owned());
        db.set_serif_family(serif);
        db.set_sans_serif_family(sans);
        db.set_monospace_family(mono);
        db.set_cursive_family("Comic Sans MS");
        db.set_fantasy_family("Impact");
    }
}

/// The families tried, in order, for a named family on Linux: the name
/// itself, Blink's alternate name for it (`AlternateFamilyName`: Arial and
/// Helvetica, Times and Times New Roman, Courier and Courier New), and the
/// metric-compatible stand-ins Skia accepts from fontconfig
/// (`IsMetricCompatibleReplacement`). Elsewhere only the name itself.
pub(crate) fn substitutes(name: &str) -> &'static [&'static str] {
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        return &[];
    }
    match name.to_ascii_lowercase().as_str() {
        "arial" | "helvetica" | "arimo" | "liberation sans" => &["Arial", "Liberation Sans", "Arimo"],
        "times new roman" | "times" | "tinos" | "liberation serif" => &["Times New Roman", "Liberation Serif", "Tinos"],
        "courier new" | "courier" | "cousine" | "liberation mono" => &["Courier New", "Liberation Mono", "Cousine"],
        "calibri" | "carlito" => &["Calibri", "Carlito"],
        "cambria" | "caladea" => &["Cambria", "Caladea"],
        _ => &[],
    }
}

/// The family fontconfig picks for `pattern` (`fc-match`), as Chrome asks
/// it for generic and system fonts on Linux; `None` without fontconfig.
fn fontconfig_match(pattern: &str) -> Option<String> {
    let out = std::process::Command::new("fc-match").args(["-f", "%{family[0]}", pattern]).output().ok()?;
    let family = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !family.is_empty()).then_some(family)
}

/// What stands in for `system-ui` when the system font itself cannot be
/// loaded (see `FontContext::system_face`): on macOS Helvetica Neue, the
/// closest face that can be matched by name; on Linux fontconfig's choice.
pub(crate) fn system_ui_substitute() -> FamilyName {
    if cfg!(target_os = "macos") {
        FamilyName::Named("Helvetica Neue".into())
    } else if cfg!(target_os = "windows") {
        FamilyName::SystemUi
    } else {
        // Linux: Chrome's UI font, which fontconfig gives for system-ui.
        static FAMILY: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        FAMILY.get_or_init(|| fontconfig_match("system-ui")).clone().map_or(FamilyName::SystemUi, FamilyName::Named)
    }
}

/// Families tried, in order, for characters the selected face lacks.
pub(crate) const FALLBACK_FAMILIES: &[&str] = &[
    "Helvetica",
    // Dingbats (`❤`, `✂`) as Core Text's cascade gives them, before
    // Arial Unicode MS's copies with its taller line metrics.
    "Zapf Dingbats",
    // Han, kana and Hangul from the fonts Core Text's cascade gives
    // Chrome (PingFang's metrics make a line of Chinese 22px tall at
    // 16px, as in Chrome), before Arial Unicode MS's.
    "PingFang SC",
    "Hiragino Sans",
    "Apple SD Gothic Neo",
    "Arial Unicode MS",
    "Apple Symbols",
    "Menlo",
    "Segoe UI Symbol",
    "Noto Sans",
    "Noto Sans CJK SC",
    "DejaVu Sans",
];

/// The colour emoji fonts, in order: the first installed is the emoji
/// font (Chrome's on each platform).
pub(crate) const EMOJI_FAMILIES: &[&str] = &["Apple Color Emoji", "Segoe UI Emoji", "Noto Color Emoji"];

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
