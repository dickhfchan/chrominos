//! The browser's side of extensions (ADR-0062): which are installed, kept
//! in the profile as Chrome keeps them, `chrominos://extensions` (Chrome's
//! `chrome://extensions`), the toolbar's buttons and the action popup.
//!
//! | What | Where | As Chrome |
//! |---|---|---|
//! | Installed extensions | `Secure Preferences` › `extensions.settings.<id>` | `path`, `location` 4 (unpacked), `disable_reasons` (`[1]`: turned off), `first_install_time`, permissions |
//! | Pinned buttons | `Preferences` › `extensions.pinned_extensions` | ids, in toolbar order |
//! | Developer mode | `Preferences` › `extensions.ui.developer_mode` | bool |
//! | `chrome.storage` | `Local Extension Settings/<id>.json`, `Sync Extension Settings/<id>.json` | (Chrome: LevelDB folders) |
//!
//! Incognito has no profile folder and runs no extensions, as Chrome
//! runs none there unless allowed.

use chrominos_engine::extension_api as api;
use chrominos_engine::extensions::{self as ext, Extension};
use chrominos_engine::{Page, Viewport};
use chrominos_gfx::{Bitmap, Canvas, Color};
use chrominos_ui::ToolbarExtension;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

type Callback = Box<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Store {
    /// The profile folder; none in Incognito.
    dir: Option<PathBuf>,
    /// `Secure Preferences`, all of it (keys this build does not know are
    /// kept).
    secure: Value,
    /// Installed extensions' ids, oldest first.
    order: Vec<String>,
    /// Folders that failed to load and why (Chrome's "Failed to load
    /// extension" dialog, and the error card of one that was installed).
    failed: Vec<(String, String)>,
    /// Toolbar icons, decoded once.
    icons: HashMap<String, Option<Arc<Bitmap>>>,
    /// The window follows changes.
    changed: Option<Callback>,
    /// Wakes the main thread to show the folder chooser.
    pick: Option<Callback>,
}

fn store() -> std::sync::MutexGuard<'static, Store> {
    static S: OnceLock<Mutex<Store>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Store { secure: json!({}), ..Store::default() })).lock().unwrap_or_else(PoisonError::into_inner)
}

fn changed() {
    if let Some(f) = &store().changed {
        f();
    }
}

fn read(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn save(s: &Store) {
    let Some(dir) = &s.dir else { return };
    let path = dir.join("Secure Preferences");
    let tmp = path.with_extension("tmp");
    let _ = std::fs::create_dir_all(dir);
    if serde_json::to_string(&s.secure).is_ok_and(|t| std::fs::write(&tmp, t).is_ok()) {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Now as Chrome writes times: microseconds since 1601, as a string.
fn chrome_time() -> String {
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros());
    (unix + 11_644_473_600_000_000).to_string()
}

/// Extension `e`'s entry in `extensions.settings`, as Chrome writes an
/// unpacked one (keeping what `old` had).
fn entry(e: &Extension, old: &Value, enabled: bool) -> Value {
    let scriptable: Vec<&str> = e.content_scripts.iter().flat_map(|c| &c.matches).map(ext::MatchPattern::as_str).collect();
    let hosts: Vec<&str> = e.host_permissions.iter().map(ext::MatchPattern::as_str).collect();
    let permissions = json!({"api": e.permissions, "explicit_host": hosts, "manifest_permissions": [], "scriptable_host": scriptable});
    let now = chrome_time();
    let mut v = if old.is_object() { old.clone() } else { json!({}) };
    for (k, x) in [
        ("account_extension_type", json!(0)),
        ("active_permissions", permissions.clone()),
        ("granted_permissions", permissions),
        ("creation_flags", json!(38)),
        ("disable_reasons", if enabled { json!([]) } else { json!([1]) }),
        ("from_webstore", json!(false)),
        ("last_update_time", json!(now)),
        ("location", json!(4)),
        ("path", json!(e.path.to_string_lossy())),
        ("was_installed_by_default", json!(false)),
        ("was_installed_by_oem", json!(false)),
        ("withholding_permissions", json!(false)),
    ] {
        v[k] = x;
    }
    if v["first_install_time"].is_null() {
        v["first_install_time"] = json!(now);
    }
    for k in ["commands", "preferences", "regular_only_preferences", "incognito_preferences"] {
        if v[k].is_null() {
            v[k] = json!({});
        }
    }
    v
}

fn settings(s: &mut Store) -> &mut serde_json::Map<String, Value> {
    if !s.secure["extensions"]["settings"].is_object() {
        if !s.secure["extensions"].is_object() {
            s.secure["extensions"] = json!({});
        }
        s.secure["extensions"]["settings"] = json!({});
    }
    s.secure["extensions"]["settings"].as_object_mut().expect("an object")
}

fn pinned() -> Vec<String> {
    crate::prefs::value("extensions.pinned_extensions").as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

fn set_pinned(id: &str, pin: bool) {
    let mut p = pinned();
    p.retain(|x| x != id);
    if pin {
        p.push(id.to_owned());
    }
    crate::prefs::set_value("extensions.pinned_extensions", json!(p));
    changed();
}

/// Reads the profile's extensions and starts them: their content scripts
/// apply from now on and their service workers run. `changed` is told
/// when what the window shows of them changes; `pick` asks the main
/// thread for "Load unpacked"'s folder chooser.
pub fn init(dir: Option<PathBuf>, changed: Callback, pick: Callback) {
    let changed: Arc<Callback> = Arc::new(changed);
    let told = Arc::clone(&changed);
    api::on_change(move || told());
    let mut s = store();
    s.changed = Some(Box::new(move || changed()));
    s.pick = Some(pick);
    let Some(dir) = dir else { return };
    api::set_profile_dir(dir.clone());
    s.secure = read(&dir.join("Secure Preferences")).filter(Value::is_object).unwrap_or_else(|| json!({}));
    s.dir = Some(dir);
    let mut found: Vec<(String, String, bool, String)> = settings(&mut s)
        .iter()
        .filter(|(_, v)| v["location"] == 4)
        .filter_map(|(id, v)| Some((v["first_install_time"].as_str().unwrap_or("0").to_owned(), id.clone(), v["disable_reasons"].as_array().is_none_or(Vec::is_empty), v["path"].as_str()?.to_owned())))
        .collect();
    found.sort_by_key(|f| f.0.parse::<u128>().unwrap_or(0));
    let mut start = Vec::new();
    for (_, id, enabled, path) in found {
        match ext::load(Path::new(&path)) {
            Ok(e) if e.id == id => {
                s.order.push(id.clone());
                ext::install(e, enabled);
                if enabled {
                    start.push(id);
                }
            }
            Ok(_) => {}
            Err(err) => s.failed.push((path, err)),
        }
    }
    drop(s);
    for id in start {
        api::start_background(&id, None);
    }
}

/// "Load unpacked": installs the extension in `dir` (again, if it is
/// installed: Chrome reloads it), on and pinned as Chrome leaves an
/// unpacked one. Returns its id, or Chrome's error.
///
/// # Errors
/// The manifest's error, as Chrome words it.
pub fn load_unpacked(dir: &Path) -> Result<String, String> {
    load(dir, true)
}

/// `--load-extension`: installs the extension in `dir` for this run only
/// (Chromium's command-line location: not kept in the profile).
///
/// # Errors
/// The manifest's error, as Chrome words it.
pub fn load_for_run(dir: &Path) -> Result<String, String> {
    load(dir, false)
}

fn load(dir: &Path, keep: bool) -> Result<String, String> {
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_owned());
    let path = dir.to_string_lossy().into_owned();
    let e = match ext::load(&dir) {
        Ok(e) => e,
        Err(err) => {
            let mut s = store();
            s.failed.retain(|f| f.0 != path);
            s.failed.push((path, err.clone()));
            drop(s);
            changed();
            return Err(err);
        }
    };
    let id = e.id.clone();
    let mut s = store();
    s.failed.retain(|f| f.0 != path);
    let old = settings(&mut s).get(&id).cloned().unwrap_or(Value::Null);
    let again = old.is_object() || s.order.contains(&id);
    if keep || old.is_object() {
        settings(&mut s).insert(id.clone(), entry(&e, &old, true));
    }
    if !s.order.contains(&id) {
        s.order.push(id.clone());
    }
    s.icons.remove(&id);
    save(&s);
    drop(s);
    ext::install(e, true);
    api::clear_errors(&id);
    if !again && pin_new() {
        set_pinned(&id, true);
    }
    api::start_background(&id, Some(if again { "update" } else { "install" }));
    changed();
    Ok(id)
}

/// "Pin new extensions to Toolbar" (on unless turned off; the key is
/// ours).
fn pin_new() -> bool {
    crate::prefs::value("extensions.ui.pin_new_to_toolbar") != false
}

/// Turns extension `id` on or off.
pub fn set_enabled(id: &str, on: bool) {
    let Some(installed) = ext::get(id) else { return };
    ext::set_enabled(id, on);
    let mut s = store();
    // Only what the profile keeps is written (not `--load-extension`'s).
    if let Some(old) = settings(&mut s).get(id).cloned() {
        settings(&mut s).insert(id.to_owned(), entry(&installed.extension, &old, on));
        save(&s);
    }
    drop(s);
    if on {
        api::start_background(id, None);
    } else {
        api::stop_background(id);
    }
    changed();
}

/// Removes extension `id`, its settings and its storage.
pub fn remove(id: &str) {
    api::stop_background(id);
    ext::uninstall(id);
    api::delete_storage(id);
    api::clear_errors(id);
    let mut s = store();
    settings(&mut s).remove(id);
    s.order.retain(|x| x != id);
    s.icons.remove(id);
    save(&s);
    drop(s);
    if pinned().iter().any(|p| p == id) {
        set_pinned(id, false);
    }
    changed();
}

/// Reloads extension `id` from its folder (the card's ↻).
pub fn reload(id: &str) {
    if let Some(i) = ext::get(id) {
        let _ = load_unpacked(&i.extension.path);
    }
}

/// Shows or hides extension `id`'s button in the toolbar.
pub fn pin(id: &str, on: bool) {
    set_pinned(id, on);
}

/// The installed extensions, oldest first, with whether each is on.
fn installed() -> Vec<(Arc<Extension>, bool)> {
    let order = store().order.clone();
    order.iter().filter_map(|id| ext::get(id)).map(|i| (i.extension, i.enabled)).collect()
}

/// An extension's icon as Chrome shows it at `size` px (twice that, for
/// the window's scale).
fn icon_bytes(e: &Extension, size: u32) -> Option<Vec<u8>> {
    std::fs::read(e.file(e.icon(size)?)?).ok()
}

/// What the toolbar and the puzzle menu show: the extensions that are
/// on, as tab `tab` sees their buttons.
#[must_use]
pub fn toolbar(tab: Option<u64>) -> Vec<ToolbarExtension> {
    let pinned = pinned();
    let mut items: Vec<ToolbarExtension> = installed()
        .into_iter()
        .filter(|(_, on)| *on)
        .map(|(e, _)| {
            let state = api::action_state(&e.id, tab);
            let icon = store().icons.entry(e.id.clone()).or_insert_with(|| icon_bytes(&e, 32).and_then(|b| Bitmap::decode_icon(&b, 32).ok()).map(Arc::new)).clone();
            let [r, g, b, a] = state.badge_color;
            ToolbarExtension {
                id: e.id.clone(),
                name: e.name.clone(),
                icon,
                pinned: pinned.contains(&e.id),
                badge_text: state.badge_text,
                badge_color: (a > 0).then(|| Color::rgba(r, g, b, a)),
                title: state.title,
            }
        })
        .collect();
    // The menu lists by name; pinned buttons go in the order they were
    // pinned ([`pinned_order`]).
    items.sort_by_key(|i| i.name.to_lowercase());
    items
}

/// The order pinned buttons appear in: their places in `items`.
#[must_use]
pub fn pinned_order(items: &[ToolbarExtension]) -> Vec<usize> {
    pinned().iter().filter_map(|id| items.iter().position(|i| &i.id == id)).collect()
}

/// The page extension `id`'s button opens in tab `tab`, if any.
#[must_use]
pub fn popup_url(id: &str, tab: Option<u64>) -> Option<chrominos_net::Url> {
    let path = api::action_state(id, tab).popup?;
    ext::enabled(id)?.url(&path)
}

/// Lays `page` out at the size Chrome gives a popup: as narrow as its
/// content lets it be (Blink's auto-resize takes the document's minimum
/// width), as tall as its content, from 25 × 25 to 800 × 600.
pub fn fit_popup(page: &mut Page) -> (u32, u32) {
    page.set_viewport(Viewport::new(25, 25));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let w = (page.layout().document_width.ceil() as u32).clamp(25, 800);
    page.set_viewport(Viewport::new(w, 25));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let h = (page.document_height().ceil() as u32).clamp(25, 600);
    page.set_viewport(Viewport::new(w, h));
    (w, h)
}

/// The popup's picture at `scale` device px per CSS px.
#[must_use]
pub fn paint_popup(page: &Page, scale: f32) -> Option<Arc<Bitmap>> {
    let v = page.viewport();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
    let (w, h) = ((v.width as f32 * scale).ceil() as u32, (v.height as f32 * scale).ceil() as u32);
    let mut c = Canvas::new(w.max(1), h.max(1)).ok()?;
    c.set_scale(scale);
    page.paint_into(&mut c, 0.0, 0.0, 0.0);
    Bitmap::from_rgba(c.width(), c.height(), c.to_rgba()).ok().map(Arc::new)
}

/// What the extensions page shows.
fn state() -> Value {
    let dev = crate::prefs::value("extensions.ui.developer_mode") == true;
    let items: Vec<Value> = installed()
        .into_iter()
        .map(|(e, on)| {
            let icon = icon_bytes(&e, 48).map(|b| format!("data:{};base64,{}", if b.starts_with(b"<") { "image/svg+xml" } else { "image/png" }, crate::print::base64(&b)));
            let worker = e.background.is_some().then(|| json!({"running": api::background_running(&e.id)}));
            json!({
                "id": e.id, "name": e.name, "version": e.version, "description": e.description, "path": e.path.to_string_lossy(),
                "enabled": on, "icon": icon, "worker": worker, "errors": api::errors(&e.id), "warnings": e.warnings,
                "options": e.options_page.as_deref().and_then(|p| e.url(p)).map(|u| u.to_string()),
            })
        })
        .collect();
    let failed: Vec<Value> = store().failed.iter().map(|(p, e)| json!({"path": p, "error": e})).collect();
    json!({"devMode": dev, "pinNew": pin_new(), "items": items, "failed": failed})
}

/// `chrominos.send('extensions.*')` for `chrominos://extensions`; the rest
/// goes on down the chain.
pub fn webui(name: &str, args: &Value) -> Option<Value> {
    let id = args["id"].as_str().unwrap_or_default();
    match name {
        "extensions.get" => {}
        "extensions.setDevMode" => crate::prefs::set_value("extensions.ui.developer_mode", json!(args["value"] == true)),
        "extensions.setPinNew" => crate::prefs::set_value("extensions.ui.pin_new_to_toolbar", json!(args["value"] == true)),
        "extensions.setEnabled" => set_enabled(id, args["value"] == true),
        "extensions.remove" => remove(id),
        "extensions.reload" => reload(id),
        "extensions.clearErrors" => api::clear_errors(id),
        "extensions.loadUnpacked" => {
            if let Some(f) = &store().pick {
                f();
            }
        }
        "extensions.retry" => {
            let _ = load_unpacked(Path::new(args["path"].as_str().unwrap_or_default()));
        }
        "extensions.dismiss" => {
            let path = args["path"].as_str().unwrap_or_default();
            store().failed.retain(|f| f.0 != path);
        }
        _ => return crate::print::webui(name, args),
    }
    Some(state())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chrome's entry for an unpacked extension: location 4, on, the
    /// folder, permissions granted, the first install time kept.
    #[test]
    fn entries_are_chromes() {
        let dir = std::env::temp_dir().join(format!("chrominos-ext-entry-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("manifest.json"), r#"{"manifest_version":3,"name":"E","version":"1","permissions":["storage"],"content_scripts":[{"matches":["https://*/*"],"js":["c.js"]}]}"#).unwrap();
        std::fs::write(dir.join("c.js"), "").unwrap();
        let e = ext::load(&dir).unwrap();
        let v = entry(&e, &json!({"first_install_time": "1", "other": 2}), false);
        assert_eq!(v["location"], 4);
        assert_eq!(v["disable_reasons"], json!([1]));
        assert_eq!(v["first_install_time"], "1");
        assert_eq!(v["other"], 2);
        assert_eq!(v["path"], e.path.to_string_lossy().as_ref());
        assert_eq!(v["granted_permissions"]["api"], json!(["storage"]));
        assert_eq!(v["active_permissions"]["scriptable_host"], json!(["https://*/*"]));
        assert_eq!(entry(&e, &Value::Null, true)["disable_reasons"], json!([]));
        assert!(entry(&e, &Value::Null, true)["first_install_time"].as_str().unwrap().len() >= 17);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A 240 px wide body with 16 px padding: a 272 px popup, as tall as
    /// its content, as Chrome sizes it; a page of words wraps to its
    /// longest word.
    #[test]
    fn popups_take_their_contents_size() {
        let html = r#"<style>body{width:240px;margin:0;padding:16px;font:14px system-ui}</style><h3 style="margin:0 0 8px">Popup</h3><p>x</p>"#;
        let mut p = Page::from_html(html, None, Viewport::new(800, 600));
        let (w, h) = fit_popup(&mut p);
        assert_eq!(w, 272);
        assert!((50..200).contains(&h), "{h}");
        let mut p = Page::from_html("<p>a few short words</p>", None, Viewport::new(800, 600));
        let (w, _) = fit_popup(&mut p);
        assert!(w < 120, "{w}");
    }
}
