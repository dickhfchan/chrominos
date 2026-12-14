//! The profile's settings (Chrome's `PrefService`, ADR-0048), kept in its
//! `Preferences` file: JSON, dotted keys as nested objects, keys this build
//! does not know kept as they are. Where Chrome has a key for a setting it
//! is Chrome's, so a Chrome profile's file means the same here:
//!
//! | Setting | Key | Values |
//! |---|---|---|
//! | Bookmarks bar: Always show | `bookmark_bar.show_on_all_tabs` | bool |
//! | Bookmarks bar: Always hide | `bookmark_bar.show_on_new_tab_page` (ours) | bool, default true |
//! | Page zoom | `partition.default_zoom_level.x` | Chrome's zoom level: log₁.₂ of the factor |
//! | Search engine | `default_search_provider_data.template_url_data` | `short_name`, `keyword`, `url` with `{searchTerms}` |
//! | On startup | `session.restore_on_startup` | 5 New Tab page, 1 continue, 4 pages |
//! | Startup pages | `session.startup_urls` | URLs |
//! | Download location | `download.default_directory` | path |
//! | Ask where to save | `download.prompt_for_download` | bool |
//!
//! "Continue where you left off" reads the tabs `Session.json` keeps (the
//! URLs open at the last change; Chrome keeps its `Sessions` folder).
//! Incognito has no file: its settings start from the defaults and last
//! the session.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

/// A search engine Chrome offers: its name, keyword and URL template.
pub struct Engine {
    pub name: &'static str,
    keyword: &'static str,
    url: &'static str,
}

/// The engines Chrome's choice dialog offers here, in its order (Chrome
/// picks the list by country; this is the one the oracle shows).
pub const ENGINES: [Engine; 5] = [
    Engine { name: "Google", keyword: "google.com", url: "https://www.google.com/search?q={searchTerms}" },
    Engine { name: "百度", keyword: "baidu.com", url: "https://www.baidu.com/s?ie=utf-8&wd={searchTerms}" },
    Engine { name: "Brave", keyword: "search.brave.com", url: "https://search.brave.com/search?q={searchTerms}" },
    Engine { name: "Microsoft Bing", keyword: "bing.com", url: "https://www.bing.com/search?q={searchTerms}" },
    Engine { name: "네이버", keyword: "naver.com", url: "https://search.naver.com/search.naver?ie=utf8&query={searchTerms}" },
];

/// Chrome's page zoom choices (the settings page's list).
pub const ZOOMS: [f32; 17] = [0.25, 0.333, 0.5, 0.666, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0];

/// What happens at startup (`session.restore_on_startup`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Startup {
    NewTabPage,
    Continue,
    Pages,
}

#[derive(Default)]
struct Store {
    prefs: Value,
    file: Option<PathBuf>,
    /// Told after every change, from the thread that made it.
    changed: Option<Box<dyn Fn() + Send + Sync>>,
    /// The tabs open now, for "Continue where you left off".
    session: Vec<String>,
}

fn store() -> std::sync::MutexGuard<'static, Store> {
    static S: OnceLock<Mutex<Store>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Store { prefs: json!({}), ..Store::default() })).lock().unwrap_or_else(PoisonError::into_inner)
}

/// Reads the profile's `Preferences` (none in Incognito).
pub fn init(file: Option<PathBuf>) {
    let mut s = store();
    s.prefs = file.as_deref().and_then(read).filter(Value::is_object).unwrap_or_else(|| json!({}));
    s.session = file.as_deref().and_then(|f| read(&f.with_file_name("Session.json"))).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    s.file = file;
}

/// `changed` is called after every change (the window follows).
pub fn on_change(changed: Box<dyn Fn() + Send + Sync>) {
    store().changed = Some(changed);
}

fn read(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn write(path: &Path, v: &Value) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("tmp");
    if serde_json::to_string(v).is_ok_and(|text| std::fs::write(&tmp, text).is_ok()) {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// The value at dotted `key`.
fn get_in<'a>(prefs: &'a Value, key: &str) -> &'a Value {
    key.split('.').fold(prefs, |v, k| &v[k])
}

/// Sets dotted `key`, making the objects on the way; `Null` removes it.
fn set_in(prefs: &mut Value, key: &str, value: Value) {
    let mut parts: Vec<&str> = key.split('.').collect();
    let last = parts.pop().unwrap_or_default();
    let mut v = prefs;
    for k in parts {
        if !v[k].is_object() {
            v[k] = json!({});
        }
        v = &mut v[k];
    }
    if value.is_null() {
        if let Some(o) = v.as_object_mut() {
            o.remove(last);
        }
    } else {
        v[last] = value;
    }
}

fn get(key: &str) -> Value {
    get_in(&store().prefs, key).clone()
}

/// Sets `key`, saves, and tells the window.
fn set(key: &str, value: Value) {
    let mut s = store();
    set_in(&mut s.prefs, key, value);
    if let Some(f) = &s.file {
        write(f, &s.prefs);
    }
    if let Some(f) = &s.changed {
        f();
    }
}

/// The setting at dotted `key` (for other modules' own keys, such as
/// the extensions'.)
#[must_use]
pub fn value(key: &str) -> Value {
    get(key)
}

/// Sets dotted `key` and saves; `Null` removes it.
pub fn set_value(key: &str, value: Value) {
    set(key, value);
}

/// Whether the bookmarks bar is shown on every page (⇧⌘B).
#[must_use]
pub fn show_bookmarks_bar() -> bool {
    get("bookmark_bar.show_on_all_tabs") == true
}

/// Shows the bookmarks bar on every page, or not.
pub fn set_show_bookmarks_bar(show: bool) {
    set("bookmark_bar.show_on_all_tabs", json!(show));
}

/// Whether the New Tab page shows the bar ("Always hide" turns it off).
#[must_use]
pub fn bookmarks_bar_on_new_tab_page() -> bool {
    get("bookmark_bar.show_on_new_tab_page") != false
}

/// The default page zoom, as a factor (Chrome keeps the zoom level,
/// log₁.₂ of it).
#[must_use]
pub fn default_zoom() -> f32 {
    let level = get("partition.default_zoom_level.x").as_f64().unwrap_or(0.0);
    #[allow(clippy::cast_possible_truncation)]
    let factor = 1.2f64.powf(level) as f32;
    // Snapped to Chrome's choices, as its page shows it.
    ZOOMS.iter().copied().min_by(|a, b| (a - factor).abs().total_cmp(&(b - factor).abs())).unwrap_or(1.0)
}

fn set_default_zoom(factor: f32) {
    let level = f64::from(factor).ln() / 1.2f64.ln();
    set("partition.default_zoom_level.x", if level.abs() < 1e-9 { Value::Null } else { json!(level) });
}

/// The address bar's search engine (an index into [`ENGINES`]).
#[must_use]
pub fn search_engine() -> usize {
    let keyword = get("default_search_provider_data.template_url_data.keyword");
    ENGINES.iter().position(|e| keyword == e.keyword).unwrap_or(0)
}

/// The URL that searches for `query` with the chosen engine.
#[must_use]
pub fn search_url(query: &str) -> String {
    let terms: String = form_urlencode(query.trim());
    ENGINES[search_engine()].url.replace("{searchTerms}", &terms)
}

/// `application/x-www-form-urlencoded`, as Chrome encodes search terms.
fn form_urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b' ' => out.push('+'),
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => out.push(char::from(b)),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// What to open at startup.
#[must_use]
pub fn startup() -> (Startup, Vec<String>) {
    let urls = |v: Value| v.as_array().map(|a| a.iter().filter_map(|u| u.as_str().map(str::to_owned)).collect()).unwrap_or_default();
    match get("session.restore_on_startup").as_i64() {
        Some(1) => (Startup::Continue, store().session.clone()),
        Some(4) => (Startup::Pages, urls(get("session.startup_urls"))),
        _ => (Startup::NewTabPage, Vec::new()),
    }
}

/// Keeps the tabs open now, for the next start (none in Incognito).
pub fn set_session(urls: Vec<String>) {
    let mut s = store();
    if s.session == urls {
        return;
    }
    s.session = urls;
    if let Some(f) = &s.file {
        write(&f.with_file_name("Session.json"), &json!(s.session));
    }
}

/// Where downloads go: `CHROMINOS_DOWNLOAD_DIR`, else the setting, else
/// `~/Downloads`.
#[must_use]
pub fn download_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("CHROMINOS_DOWNLOAD_DIR") {
        return d.into();
    }
    if let Some(d) = get("download.default_directory").as_str().filter(|d| !d.is_empty()) {
        return d.into();
    }
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Downloads")
}

/// Sets where downloads go.
pub fn set_download_dir(dir: &Path) {
    set("download.default_directory", json!(dir.to_string_lossy()));
}

/// Whether each download asks where to save it.
#[must_use]
pub fn prompt_for_download() -> bool {
    get("download.prompt_for_download") == true
}

/// The keys "Reset settings" restores (Chrome's reset restores these and
/// more it has).
const RESET: [&str; 8] = [
    "bookmark_bar.show_on_all_tabs",
    "bookmark_bar.show_on_new_tab_page",
    "partition.default_zoom_level",
    "default_search_provider_data",
    "session.restore_on_startup",
    "session.startup_urls",
    "download.default_directory",
    "download.prompt_for_download",
];

/// The settings page's view of them.
fn state() -> Value {
    let (startup, _) = startup();
    let bar = if show_bookmarks_bar() {
        "always"
    } else if bookmarks_bar_on_new_tab_page() {
        "ntp"
    } else {
        "never"
    };
    let pages = get("session.startup_urls");
    json!({
        "bookmarksBar": bar,
        "zoom": default_zoom(),
        "zooms": ZOOMS,
        "engine": search_engine(),
        "engines": ENGINES.iter().map(|e| e.name).collect::<Vec<_>>(),
        "startup": match startup { Startup::NewTabPage => 5, Startup::Continue => 1, Startup::Pages => 4 },
        "startupUrls": if pages.is_array() { pages } else { json!([]) },
        "downloadDir": download_dir().to_string_lossy(),
        "promptForDownload": prompt_for_download(),
        "version": env!("CARGO_PKG_VERSION"),
        "incognito": store().file.is_none(),
    })
}

/// `chrominos.send('settings.*')` for `chrominos://settings`; the rest
/// goes on down the chain.
pub fn webui(name: &str, args: &Value) -> Option<Value> {
    match name {
        "settings.get" => {}
        "settings.setBookmarksBar" => {
            let v = args["value"].as_str().unwrap_or_default();
            let mut s = store();
            set_in(&mut s.prefs, "bookmark_bar.show_on_new_tab_page", if v == "never" { json!(false) } else { Value::Null });
            drop(s);
            set("bookmark_bar.show_on_all_tabs", json!(v == "always"));
        }
        "settings.setZoom" => {
            #[allow(clippy::cast_possible_truncation)]
            let z = args["value"].as_f64().unwrap_or(1.0) as f32;
            if let Some(z) = ZOOMS.iter().copied().find(|v| (v - z).abs() < 0.001) {
                set_default_zoom(z);
            }
        }
        "settings.setEngine" => {
            if let Some(e) = args["value"].as_u64().and_then(|i| ENGINES.get(usize::try_from(i).ok()?)) {
                set("default_search_provider_data.template_url_data", json!({"short_name": e.name, "keyword": e.keyword, "url": e.url}));
            }
        }
        "settings.setStartup" => {
            if let Some(v @ (1 | 4 | 5)) = args["value"].as_i64() {
                set("session.restore_on_startup", json!(v));
            }
        }
        "settings.setStartupUrls" => {
            let urls: Vec<String> = args["value"].as_array().map(|a| a.iter().filter_map(|u| u.as_str()).filter_map(|u| chrominos_engine::fixup_url(u).ok()).map(|u| u.to_string()).collect()).unwrap_or_default();
            set("session.startup_urls", json!(urls));
        }
        "settings.useCurrentPages" => {
            let open: Vec<String> = store().session.iter().filter(|u| !u.starts_with("chrominos://")).cloned().collect();
            set("session.startup_urls", json!(open));
        }
        "settings.setPromptForDownload" => set("download.prompt_for_download", json!(args["value"] == true)),
        "settings.chooseDownloadDir" => crate::dialogs::request_download_dir(),
        "settings.reset" => {
            let mut s = store();
            for k in RESET {
                set_in(&mut s.prefs, k, Value::Null);
            }
            drop(s);
            set("session.restore_on_startup", Value::Null);
        }
        _ => return crate::bookmarks::webui(name, args),
    }
    Some(state())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotted_keys_nest_and_other_keys_stay() {
        let mut p = json!({"download": {"other": 1}, "x": 2});
        set_in(&mut p, "download.default_directory", json!("/d"));
        set_in(&mut p, "partition.default_zoom_level.x", json!(1.0));
        assert_eq!(p, json!({"download": {"other": 1, "default_directory": "/d"}, "x": 2, "partition": {"default_zoom_level": {"x": 1.0}}}));
        assert_eq!(get_in(&p, "download.default_directory"), "/d");
        assert!(get_in(&p, "no.such.key").is_null());
        set_in(&mut p, "download.default_directory", Value::Null);
        assert_eq!(p["download"], json!({"other": 1}));
    }

    /// Search terms as Chrome puts them in the URL.
    #[test]
    fn searches_are_form_encoded() {
        assert_eq!(form_urlencode("rust lang"), "rust+lang");
        assert_eq!(form_urlencode("a&b=c/d?"), "a%26b%3Dc%2Fd%3F");
        assert_eq!(form_urlencode("百"), "%E7%99%BE");
        assert_eq!(ENGINES[0].url.replace("{searchTerms}", &form_urlencode("hello world")), "https://www.google.com/search?q=hello+world");
    }

    /// Chrome keeps the zoom level, log₁.₂ of the factor: 1.25 is about
    /// 1.2239.
    #[test]
    fn zoom_is_kept_as_chromes_level() {
        let level = 1.25f64.ln() / 1.2f64.ln();
        assert!((level - 1.2239).abs() < 1e-3);
        assert!((1.2f64.powf(level) - 1.25).abs() < 1e-9);
    }
}
