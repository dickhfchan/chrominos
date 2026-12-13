//! Chrome extensions, Manifest V3, loaded unpacked (ADR-0060): reading an
//! extension's folder as Chrome does (its id, its `manifest.json`, with
//! Chrome's own error messages), match patterns, and the process-wide
//! list of installed extensions that pages, workers and the browser share.
//! What extensions may do at run time is in [`crate::extension_api`].

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use url::Url;

/// An unpacked extension's id: the first 128 bits of the SHA-256 of its
/// folder's absolute path, each hex digit mapped to `a`–`p` (Chrome's
/// `crx_file::id_util::GenerateIdForPath`).
#[must_use]
pub fn id_for_path(path: &Path) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, path.as_os_str().as_encoded_bytes());
    digest.as_ref()[..16].iter().flat_map(|b| [b >> 4, b & 15]).map(|n| char::from(b'a' + n)).collect()
}

/// When a content script runs (`run_at`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunAt {
    /// Before the document is parsed: no `<head>`, no `<body>`.
    DocumentStart,
    /// After `DOMContentLoaded`'s listeners.
    DocumentEnd,
    /// After `document_end`, before `load` (the default).
    DocumentIdle,
}

/// One entry of `content_scripts`.
#[derive(Clone, Debug)]
pub struct ContentScript {
    /// Where the scripts run.
    pub matches: Vec<MatchPattern>,
    /// Where they do not, though `matches` says so.
    pub exclude_matches: Vec<MatchPattern>,
    /// Paths in the extension's folder, in order.
    pub js: Vec<String>,
    /// Stylesheet paths in the extension's folder, in order.
    pub css: Vec<String>,
    /// When the scripts run.
    pub run_at: RunAt,
    /// Whether they run in frames too, not only the top document.
    pub all_frames: bool,
}

impl ContentScript {
    /// Whether this entry runs in the document at `url` (in a frame when
    /// `framed`).
    #[must_use]
    pub fn applies(&self, url: &Url, framed: bool) -> bool {
        (self.all_frames || !framed) && self.matches.iter().any(|p| p.matches(url)) && !self.exclude_matches.iter().any(|p| p.matches(url))
    }
}

/// `action` (the toolbar button).
#[derive(Clone, Debug, Default)]
pub struct Action {
    /// The page shown in a bubble when the button is clicked.
    pub default_popup: Option<String>,
    /// The button's tooltip.
    pub default_title: Option<String>,
    /// Icon paths by size.
    pub default_icon: Vec<(u32, String)>,
}

/// An installed unpacked extension.
#[derive(Clone, Debug)]
pub struct Extension {
    /// The 32-letter id.
    pub id: String,
    /// The folder, absolute.
    pub path: PathBuf,
    /// `manifest.json` as written.
    pub manifest: Value,
    /// `name`.
    pub name: String,
    /// `version`.
    pub version: String,
    /// `description`.
    pub description: String,
    /// Icon paths by size (`icons`).
    pub icons: Vec<(u32, String)>,
    /// API permissions Chrome knows.
    pub permissions: Vec<String>,
    /// `host_permissions`.
    pub host_permissions: Vec<MatchPattern>,
    /// `content_scripts`.
    pub content_scripts: Vec<ContentScript>,
    /// `background.service_worker`.
    pub background: Option<String>,
    /// `background.type` is `module`: the service worker is a module
    /// worker (ADR-0068).
    pub background_module: bool,
    /// `action` (the toolbar button).
    pub action: Option<Action>,
    /// `options_page` (or `options_ui.page`).
    pub options_page: Option<String>,
    /// `web_accessible_resources[].resources` globs.
    pub web_accessible: Vec<String>,
    /// Chrome's install warnings (shown on the card, the extension loads).
    pub warnings: Vec<String>,
}

impl Extension {
    /// `chrome-extension://<id>/<path>`.
    #[must_use]
    pub fn url(&self, path: &str) -> Option<Url> {
        Url::parse(&format!("chrome-extension://{}/", self.id)).ok()?.join(path.trim_start_matches('/')).ok()
    }

    /// The icon closest above `size` pixels (or the largest), from
    /// `icons`, else `action.default_icon`.
    #[must_use]
    pub fn icon(&self, size: u32) -> Option<&str> {
        fn pick(icons: &[(u32, String)], size: u32) -> Option<&str> {
            icons.iter().filter(|(s, _)| *s >= size).min_by_key(|(s, _)| *s).or_else(|| icons.iter().max_by_key(|(s, _)| *s)).map(|(_, p)| p.as_str())
        }
        pick(&self.icons, size).or_else(|| self.action.as_ref().and_then(|a| pick(&a.default_icon, size)))
    }

    /// Whether the extension holds `permission` (an API name).
    #[must_use]
    pub fn has_permission(&self, permission: &str) -> bool {
        self.permissions.iter().any(|p| p == permission)
    }

    /// Whether its host permissions cover `url`.
    #[must_use]
    pub fn has_host(&self, url: &Url) -> bool {
        self.host_permissions.iter().any(|p| p.matches(url))
    }

    /// The file a path of the extension names, if it is inside the folder.
    #[must_use]
    pub fn file(&self, rel: &str) -> Option<PathBuf> {
        file_in(&self.path, rel)
    }
}

/// The file `rel` names inside `root`, if it stays inside.
fn file_in(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = percent_decode(rel.trim_start_matches('/'));
    let mut out = root.to_path_buf();
    for part in rel.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            p => out.push(p),
        }
    }
    Some(out)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Replaces comments in `text` with spaces (Chrome's manifest reader takes
/// `//` and `/* */` comments), keeping line and column numbers.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                while let Some(&n) = chars.peek() {
                    if n == '\n' {
                        break;
                    }
                    out.push(' ');
                    chars.next();
                }
                out.push(' ');
            }
            ('/', Some('*')) => {
                chars.next();
                out.push_str("  ");
                let mut last = ' ';
                for n in chars.by_ref() {
                    out.push(if n == '\n' { '\n' } else { ' ' });
                    if last == '*' && n == '/' {
                        break;
                    }
                    last = n;
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// `e` in Chrome's words: its JSON reader names the innermost container
/// a text ends inside, where serde_json says "a value".
fn json_error(text: &str, e: &serde_json::Error) -> String {
    let msg = e.to_string();
    let Some(rest) = msg.strip_prefix("EOF while parsing a value") else { return msg };
    let mut open = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    for c in text.chars() {
        match (in_string, c) {
            (true, _) if escaped => escaped = false,
            (true, '\\') => escaped = true,
            (true, '"') | (false, '"') => in_string = !in_string,
            (false, '{' | '[') => open.push(c),
            (false, '}' | ']') => {
                open.pop();
            }
            _ => {}
        }
    }
    match open.last() {
        Some('{') => format!("EOF while parsing an object{rest}"),
        Some('[') => format!("EOF while parsing a list{rest}"),
        _ => msg,
    }
}

/// Whether `v` is a valid extension version: one to four dot-separated
/// integers, each at most 65536 (Chrome takes 65536, as its message says).
fn valid_version(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    (1..=4).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u32>().is_ok_and(|n| n <= 65536))
}

/// Icon paths by size from a `{"16": "a.png", …}` object, or one path for
/// every size.
fn icon_set(v: &Value) -> Vec<(u32, String)> {
    match v {
        Value::String(p) => vec![(16, p.clone())],
        Value::Object(m) => {
            let mut out: Vec<(u32, String)> = m.iter().filter_map(|(k, p)| Some((k.parse().ok()?, p.as_str()?.to_owned()))).collect();
            out.sort();
            out
        }
        _ => Vec::new(),
    }
}

/// API permissions Chrome knows (the ones an unpacked extension commonly
/// asks for; others load with Chrome's "unknown" warning).
const KNOWN_PERMISSIONS: [&str; 46] = [
    "activeTab", "alarms", "background", "bookmarks", "browsingData", "clipboardRead", "clipboardWrite", "contentSettings", "contextMenus", "cookies", "debugger",
    "declarativeContent", "declarativeNetRequest", "declarativeNetRequestFeedback", "declarativeNetRequestWithHostAccess", "desktopCapture", "downloads", "favicon",
    "fontSettings", "gcm", "geolocation", "history", "identity", "idle", "management", "nativeMessaging", "notifications", "offscreen", "pageCapture", "power",
    "privacy", "proxy", "readingList", "scripting", "search", "sessions", "sidePanel", "storage", "system.cpu", "system.display", "system.memory", "tabGroups",
    "tabs", "topSites", "unlimitedStorage", "webNavigation",
];

/// Reads the unpacked extension in `dir`, as Chrome's "Load unpacked" does.
///
/// # Errors
/// Chrome's message for the first problem that stops it loading.
pub fn load(dir: &Path) -> Result<Extension, String> {
    let path = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let text = std::fs::read_to_string(path.join("manifest.json")).map_err(|_| "Manifest file is missing or unreadable".to_owned())?;
    let text = strip_comments(&text);
    let manifest: Value = serde_json::from_str(&text).map_err(|e| format!("Manifest is not valid JSON.  {}", json_error(&text, &e)))?;
    if !manifest.is_object() {
        return Err("Manifest is not valid JSON.".into());
    }
    let mv = &manifest["manifest_version"];
    match mv {
        Value::Null => return Err("Missing 'manifest_version' key. Its value must be an integer either 2 or 3. See developer.chrome.com/extensions/manifestVersion for details.".into()),
        Value::Number(n) if n.as_u64() == Some(2) => return Err("Cannot install extension because it uses an unsupported manifest version.".into()),
        Value::Number(n) if n.as_u64().is_some_and(|v| v >= 3) => {}
        _ => return Err("Invalid value for 'manifest_version'. Must be an integer either 2 or 3. See developer.chrome.com/extensions/manifestVersion for details.".into()),
    }
    let name = manifest["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).ok_or("Required value 'name' is missing or invalid.")?.to_owned();
    let version = manifest["version"]
        .as_str()
        .filter(|v| valid_version(v))
        .ok_or("Required value 'version' is missing or invalid. It must be between 1-4 dot-separated integers each between 0 and 65536.")?
        .to_owned();
    let mut ext = Extension {
        id: id_for_path(&path),
        manifest: manifest.clone(),
        name,
        version,
        description: manifest["description"].as_str().unwrap_or_default().to_owned(),
        icons: icon_set(&manifest["icons"]),
        permissions: Vec::new(),
        host_permissions: Vec::new(),
        content_scripts: Vec::new(),
        background: None,
        background_module: false,
        action: None,
        options_page: None,
        web_accessible: Vec::new(),
        warnings: Vec::new(),
        path,
    };
    let root = ext.path.clone();
    let exists = |p: &str| file_in(&root, p).is_some_and(|f| f.is_file());
    for (_, icon) in &ext.icons {
        if !exists(icon) {
            return Err(format!("Could not load icon '{icon}' specified in 'icons'."));
        }
    }
    // Permissions: API names, and (a Manifest V2 habit) host patterns,
    // which Manifest V3 takes in `host_permissions`.
    for p in manifest["permissions"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if KNOWN_PERMISSIONS.contains(&p) {
            ext.permissions.push(p.to_owned());
        } else {
            ext.warnings.push(format!("Permission '{p}' is unknown or URL pattern is malformed."));
        }
    }
    for p in manifest["host_permissions"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        match MatchPattern::parse(p, HOST_SCHEMES) {
            Ok(m) => ext.host_permissions.push(m),
            Err(_) => ext.warnings.push(format!("Permission '{p}' is unknown or URL pattern is malformed.")),
        }
    }
    if let Some(list) = manifest.get("content_scripts") {
        let list = list.as_array().ok_or("Invalid value for 'content_scripts'.")?;
        for (i, entry) in list.iter().enumerate() {
            ext.content_scripts.push(content_script(i, entry, &exists)?);
        }
    }
    match &manifest["background"]["service_worker"] {
        Value::Null => {}
        Value::String(sw) if exists(sw) => ext.background = Some(sw.clone()),
        // Chrome names no file here.
        Value::String(_) => return Err("Could not load background script ''.".into()),
        _ => return Err("Invalid value for 'background.service_worker'.".into()),
    }
    ext.background_module = manifest["background"]["type"].as_str() == Some("module");
    if let Some(a) = manifest.get("action").filter(|a| a.is_object()) {
        let action = Action {
            default_popup: a["default_popup"].as_str().filter(|p| !p.is_empty()).map(str::to_owned),
            default_title: a["default_title"].as_str().map(str::to_owned),
            default_icon: icon_set(&a["default_icon"]),
        };
        for (_, icon) in &action.default_icon {
            if !exists(icon) {
                return Err(format!("Could not load icon '{icon}' specified in 'action'."));
            }
        }
        ext.action = Some(action);
    }
    if let Some(page) = manifest["options_page"].as_str().or_else(|| manifest["options_ui"]["page"].as_str()) {
        if !exists(page) {
            return Err(format!("Could not load options page '{page}'."));
        }
        ext.options_page = Some(page.to_owned());
    }
    for entry in manifest["web_accessible_resources"].as_array().into_iter().flatten() {
        ext.web_accessible.extend(entry["resources"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned));
    }
    Ok(ext)
}

fn content_script(i: usize, entry: &Value, exists: &dyn Fn(&str) -> bool) -> Result<ContentScript, String> {
    let at = |what: &str| format!("Error at key 'content_scripts'. Parsing array failed at index {i}: {what}");
    let strings = |key: &str| -> Vec<String> { entry[key].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect() };
    let matches = entry.get("matches").and_then(Value::as_array).ok_or_else(|| at("'matches' is required"))?;
    let run_at = match entry.get("run_at") {
        None => RunAt::DocumentIdle,
        Some(v) => match v.as_str() {
            Some("document_start") => RunAt::DocumentStart,
            Some("document_end") => RunAt::DocumentEnd,
            Some("document_idle") => RunAt::DocumentIdle,
            _ => return Err(at(&format!("'RunAt': expected \"document_start\" or \"document_end\" or \"document_idle\", got {v}"))),
        },
    };
    let parse = |key: &str, list: &[Value]| -> Result<Vec<MatchPattern>, String> {
        list.iter()
            .enumerate()
            .map(|(j, p)| MatchPattern::parse(p.as_str().unwrap_or_default(), CONTENT_SCHEMES).map_err(|e| format!("Invalid value for 'content_scripts[{i}].{key}[{j}]': {e}")))
            .collect()
    };
    let script = ContentScript {
        matches: parse("matches", matches)?,
        exclude_matches: parse("exclude_matches", entry["exclude_matches"].as_array().map_or(&[][..], Vec::as_slice))?,
        js: strings("js"),
        css: strings("css"),
        run_at,
        all_frames: entry["all_frames"].as_bool() == Some(true),
    };
    if script.js.is_empty() && script.css.is_empty() {
        return Err(format!("At least one js or css file is required for 'content_scripts[{i}]'."));
    }
    if let Some(js) = script.js.iter().find(|f| !exists(f)) {
        return Err(format!("Could not load javascript '{js}' for script."));
    }
    if let Some(css) = script.css.iter().find(|f| !exists(f)) {
        return Err(format!("Could not load css '{css}' for script."));
    }
    Ok(script)
}

/// The schemes content scripts may match.
const CONTENT_SCHEMES: &[&str] = &["http", "https", "file", "ftp"];
/// The schemes host permissions may name.
const HOST_SCHEMES: &[&str] = &["http", "https", "file", "ftp", "ws", "wss"];

/// A match pattern (`<scheme>://<host>/<path>`, or `<all_urls>`), as
/// Chrome's `URLPattern` reads and matches them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchPattern {
    /// The schemes matched (`*` is http and https).
    schemes: Vec<String>,
    /// Any host (`<all_urls>`, `*`).
    any_host: bool,
    /// The host, lowercase (empty for `file:`).
    host: String,
    /// `*.host`: the host and its subdomains.
    subdomains: bool,
    /// A port, or any (`None`, `*`).
    port: Option<u16>,
    /// The path glob (`*` any run of characters), matched against the
    /// path and query.
    path: String,
    /// The pattern as written.
    source: String,
}

impl MatchPattern {
    /// The pattern as the manifest wrote it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.source
    }

    /// Parses `s`, allowing `schemes`.
    ///
    /// # Errors
    /// Chrome's words for what is wrong.
    pub fn parse(s: &str, schemes: &[&str]) -> Result<Self, &'static str> {
        if s == "<all_urls>" {
            return Ok(Self { schemes: schemes.iter().map(|&s| s.to_owned()).collect(), any_host: true, host: String::new(), subdomains: false, port: None, path: "/*".into(), source: s.to_owned() });
        }
        let Some(colon) = s.find(':') else { return Err("Missing scheme separator.") };
        let scheme = &s[..colon];
        let schemes: Vec<String> = match scheme {
            "*" => vec!["http".into(), "https".into()],
            s if schemes.contains(&s) => vec![s.to_owned()],
            _ => return Err("Invalid scheme."),
        };
        let Some(rest) = s[colon + 1..].strip_prefix("//") else { return Err("Wrong scheme type.") };
        let file = schemes == ["file"];
        let (host_port, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => return Err("Empty path."),
        };
        if host_port.is_empty() && !file {
            return Err("Host can not be empty.");
        }
        // A port follows the last colon (after an IPv6 literal's `]`).
        let (host, port) = match host_port.rfind(':').filter(|&i| !host_port[i..].contains(']')) {
            Some(i) => (&host_port[..i], Some(&host_port[i + 1..])),
            None => (host_port, None),
        };
        let port = match port {
            None | Some("*") => None,
            Some(p) => Some(p.parse::<u16>().map_err(|_| "Invalid port.")?),
        };
        let (any_host, subdomains, host) = if host == "*" {
            (true, false, "")
        } else if let Some(h) = host.strip_prefix("*.") {
            (false, true, h)
        } else {
            (false, false, host)
        };
        if host.contains('*') {
            return Err("Invalid host wildcard.");
        }
        Ok(Self { schemes, any_host: any_host || (file && host.is_empty()), host: host.to_ascii_lowercase(), subdomains, port, path: path.to_owned(), source: s.to_owned() })
    }

    /// Whether `url` matches.
    #[must_use]
    pub fn matches(&self, url: &Url) -> bool {
        if !self.schemes.iter().any(|s| s == url.scheme()) {
            return false;
        }
        let host = url.host_str().unwrap_or("").to_ascii_lowercase();
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let host_ok = self.any_host
            || host == self.host.trim_start_matches('[').trim_end_matches(']')
            || (self.subdomains && host.strip_suffix(self.host.as_str()).is_some_and(|h| h.ends_with('.')));
        if !host_ok {
            return false;
        }
        if self.port.is_some_and(|p| url.port_or_known_default() != Some(p)) {
            return false;
        }
        let path = match url.query() {
            Some(q) => format!("{}?{q}", url.path()),
            None => url.path().to_owned(),
        };
        glob(&self.path, &path)
    }
}

/// Whether `text` matches `pattern`, where `*` stands for any run of
/// characters.
pub(crate) fn glob(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == b'*')
}

/// An installed extension and whether it is on.
#[derive(Clone, Debug)]
pub struct Installed {
    /// The extension.
    pub extension: Arc<Extension>,
    /// Whether it is on.
    pub enabled: bool,
}

static INSTALLED: RwLock<Vec<Installed>> = RwLock::new(Vec::new());

/// The installed extensions, in the order they were added.
#[must_use]
pub fn installed() -> Vec<Installed> {
    INSTALLED.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// The extension `id`, if installed (on or off).
#[must_use]
pub fn get(id: &str) -> Option<Installed> {
    installed().into_iter().find(|e| e.extension.id == id)
}

/// The extension `id` if installed and on.
#[must_use]
pub fn enabled(id: &str) -> Option<Arc<Extension>> {
    get(id).filter(|e| e.enabled).map(|e| e.extension)
}

/// Adds `ext`, or replaces the one with its id in place (Reload).
pub fn install(ext: Extension, enabled: bool) {
    net_resolver();
    let mut list = INSTALLED.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    let entry = Installed { extension: Arc::new(ext), enabled };
    match list.iter_mut().find(|e| e.extension.id == entry.extension.id) {
        Some(e) => *e = entry,
        None => list.push(entry),
    }
}

/// Removes extension `id`.
pub fn uninstall(id: &str) {
    INSTALLED.write().unwrap_or_else(std::sync::PoisonError::into_inner).retain(|e| e.extension.id != id);
}

/// Turns extension `id` on or off.
pub fn set_enabled(id: &str, on: bool) {
    if let Some(e) = INSTALLED.write().unwrap_or_else(std::sync::PoisonError::into_inner).iter_mut().find(|e| e.extension.id == id) {
        e.enabled = on;
    }
}

/// Serves `chrome-extension://` URLs from the extensions' folders.
fn net_resolver() {
    chrominos_net::set_extension_resolver(|url| enabled(url.host_str()?)?.file(url.path()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, files: &[(&str, &str)]) {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
    }

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("chrominos-ext-test-{}-{name}", std::process::id()))
    }

    /// The id Chrome gave the folder of the comparison's test extension.
    #[test]
    fn ids_are_chromes() {
        assert_eq!(id_for_path(Path::new("/private/tmp/claude-501/s/896375717077/scratchpad/ext/t1")), "nhcmkieigpmjblhdodeimjobhdlokpbd");
    }

    /// Chrome's messages, as its `Extensions.loadUnpacked` gave them.
    #[test]
    fn manifest_errors_are_chromes() {
        let cases: &[(&str, &str)] = &[
            (r#"{ "manifest_version": 3, "name": "x", "#, "Manifest is not valid JSON.  EOF while parsing an object at line 1 column 38"),
            (r#"{"manifest_version":3,"version":"1"}"#, "Required value 'name' is missing or invalid."),
            (r#"{"manifest_version":3,"name":"","version":"1"}"#, "Required value 'name' is missing or invalid."),
            (r#"{"manifest_version":3,"name":"x"}"#, "Required value 'version' is missing or invalid. It must be between 1-4 dot-separated integers each between 0 and 65536."),
            (r#"{"manifest_version":3,"name":"x","version":"1.2.3.4.5"}"#, "Required value 'version' is missing or invalid. It must be between 1-4 dot-separated integers each between 0 and 65536."),
            (r#"{"manifest_version":2,"name":"x","version":"1"}"#, "Cannot install extension because it uses an unsupported manifest version."),
            (r#"{"name":"x","version":"1"}"#, "Missing 'manifest_version' key. Its value must be an integer either 2 or 3. See developer.chrome.com/extensions/manifestVersion for details."),
            (r#"{"manifest_version":"3","name":"x","version":"1"}"#, "Invalid value for 'manifest_version'. Must be an integer either 2 or 3. See developer.chrome.com/extensions/manifestVersion for details."),
            (r#"{"manifest_version":3,"name":"x","version":"1","content_scripts":[{"js":["a.js"]}]}"#, "Error at key 'content_scripts'. Parsing array failed at index 0: 'matches' is required"),
            (r#"{"manifest_version":3,"name":"x","version":"1","content_scripts":[{"matches":["<all_urls>"],"js":["nope.js"]}]}"#, "Could not load javascript 'nope.js' for script."),
            (r#"{"manifest_version":3,"name":"x","version":"1","content_scripts":[{"matches":["<all_urls>"],"css":["n.css"]}]}"#, "Could not load css 'n.css' for script."),
            (r#"{"manifest_version":3,"name":"x","version":"1","content_scripts":[{"matches":["<all_urls>"]}]}"#, "At least one js or css file is required for 'content_scripts[0]'."),
            (r#"{"manifest_version":3,"name":"x","version":"1","content_scripts":[{"matches":["http://*foo/*"],"js":["a.js"]}]}"#, "Invalid value for 'content_scripts[0].matches[0]': Invalid host wildcard."),
            (r#"{"manifest_version":3,"name":"x","version":"1","content_scripts":[{"matches":["chrome://*/*"],"js":["a.js"]}]}"#, "Invalid value for 'content_scripts[0].matches[0]': Invalid scheme."),
            (r#"{"manifest_version":3,"name":"x","version":"1","content_scripts":[{"matches":["http://foo.com"],"js":["a.js"]}]}"#, "Invalid value for 'content_scripts[0].matches[0]': Empty path."),
            (r#"{"manifest_version":3,"name":"x","version":"1","content_scripts":[{"matches":["http:///foo"],"js":["a.js"]}]}"#, "Invalid value for 'content_scripts[0].matches[0]': Host can not be empty."),
            (r#"{"manifest_version":3,"name":"x","version":"1","content_scripts":[{"matches":["http://foo.com:abc/*"],"js":["a.js"]}]}"#, "Invalid value for 'content_scripts[0].matches[0]': Invalid port."),
            (r#"{"manifest_version":3,"name":"x","version":"1","content_scripts":[{"matches":["http:foo.com/*"],"js":["a.js"]}]}"#, "Invalid value for 'content_scripts[0].matches[0]': Wrong scheme type."),
            (r#"{"manifest_version":3,"name":"x","version":"1","content_scripts":[{"matches":["ws://foo.com/*"],"js":["a.js"]}]}"#, "Invalid value for 'content_scripts[0].matches[0]': Invalid scheme."),
            (r#"{"manifest_version":3,"name":"x","version":"1","content_scripts":[{"matches":["<all_urls>"],"js":["a.js"],"run_at":"later"}]}"#, "Error at key 'content_scripts'. Parsing array failed at index 0: 'RunAt': expected \"document_start\" or \"document_end\" or \"document_idle\", got \"later\""),
            (r#"{"manifest_version":3,"name":"x","version":"1","background":{"service_worker":"nope.js"}}"#, "Could not load background script ''."),
            (r#"{"manifest_version":3,"name":"x","version":"1","background":{"service_worker":5}}"#, "Invalid value for 'background.service_worker'."),
            (r#"{"manifest_version":3,"name":"x","version":"1","icons":{"16":"i.png"}}"#, "Could not load icon 'i.png' specified in 'icons'."),
            (r#"{"manifest_version":3,"name":"x","version":"1","action":{"default_icon":"n.png"}}"#, "Could not load icon 'n.png' specified in 'action'."),
            (r#"{"manifest_version":3,"name":"x","version":"1","options_page":"o.html"}"#, "Could not load options page 'o.html'."),
            (r#"{"manifest_version":3,"name":"x","version":"1",}"#, "Manifest is not valid JSON.  trailing comma at line 1 column 48"),
        ];
        let dir = scratch("errors");
        for (manifest, error) in cases {
            write(&dir, &[("manifest.json", manifest), ("a.js", "")]);
            assert_eq!(load(&dir).err().as_deref(), Some(*error), "{manifest}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(load(&scratch("missing")).err().as_deref(), Some("Manifest file is missing or unreadable"));
    }

    /// What Chrome loads: comments, version 65536 and leading zeros,
    /// Manifest V4, unknown permissions (with a warning), a missing popup.
    #[test]
    fn what_chrome_loads() {
        let dir = scratch("loads");
        for manifest in [
            "{\"manifest_version\":3, // c\n\"name\":\"x\",\"version\":\"1\" /* d */}",
            r#"{"manifest_version":3,"name":"x","version":"65536"}"#,
            r#"{"manifest_version":3,"name":"x","version":"1.01"}"#,
            r#"{"manifest_version":4,"name":"x","version":"1"}"#,
            r#"{"manifest_version":3,"name":"x","version":"1","action":{"default_popup":"p.html"}}"#,
            r#"{"manifest_version":3,"name":"x","version":"1","content_scripts":[{"matches":["ftp://foo.com/*","file://host/*"],"js":["a.js"]}]}"#,
        ] {
            write(&dir, &[("manifest.json", manifest), ("a.js", "")]);
            assert!(load(&dir).is_ok(), "{manifest}: {:?}", load(&dir).err());
        }
        write(&dir, &[("manifest.json", r#"{"manifest_version":3,"name":" Test ","version":"1.2.3","description":"d","permissions":["storage","bogus"],"host_permissions":["<all_urls>"],"background":{"service_worker":"bg.js"},"action":{"default_title":"T","default_popup":"p.html"}}"#), ("bg.js", "")]);
        let e = load(&dir).unwrap();
        assert_eq!((e.name.as_str(), e.version.as_str(), e.description.as_str()), ("Test", "1.2.3", "d"));
        assert_eq!(e.permissions, ["storage"]);
        assert_eq!(e.warnings, ["Permission 'bogus' is unknown or URL pattern is malformed."]);
        assert_eq!(e.background.as_deref(), Some("bg.js"));
        assert!(!e.background_module);
        write(&dir, &[("manifest.json", r#"{"manifest_version":3,"name":"m","version":"1","background":{"service_worker":"bg.js","type":"module"}}"#), ("bg.js", "")]);
        assert!(load(&dir).unwrap().background_module);
        write(&dir, &[("manifest.json", r#"{"manifest_version":3,"name":" Test ","version":"1.2.3","description":"d","permissions":["storage","bogus"],"host_permissions":["<all_urls>"],"background":{"service_worker":"bg.js"},"action":{"default_title":"T","default_popup":"p.html"}}"#), ("bg.js", "")]);
        let e = load(&dir).unwrap();
        assert_eq!(e.action.as_ref().and_then(|a| a.default_popup.as_deref()), Some("p.html"));
        assert_eq!(e.id, id_for_path(&std::fs::canonicalize(&dir).unwrap()));
        assert_eq!(e.url("/x/y.html").unwrap().as_str(), format!("chrome-extension://{}/x/y.html", e.id));
        assert_eq!(e.file("../etc/passwd"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn match_patterns_match_as_chromes() {
        let m = |p: &str, u: &str| MatchPattern::parse(p, CONTENT_SCHEMES).unwrap().matches(&Url::parse(u).unwrap());
        assert!(m("<all_urls>", "https://a.com/x"));
        assert!(m("<all_urls>", "file:///tmp/x.html"));
        assert!(!m("<all_urls>", "data:text/html,x"));
        assert!(m("*://*/*", "http://a.com/"));
        assert!(!m("*://*/*", "file:///a"));
        assert!(m("https://*.example.com/*", "https://example.com/a"));
        assert!(m("https://*.example.com/*", "https://www.example.com/a"));
        assert!(!m("https://*.example.com/*", "https://badexample.com/a"));
        assert!(m("http://a.com/foo*", "http://a.com/foo?bar=1"));
        assert!(!m("http://a.com/foo", "http://a.com/foo?bar=1"));
        assert!(m("http://a.com/*/b", "http://a.com/x/y/b"));
        assert!(m("http://a.com:8080/*", "http://a.com:8080/"));
        assert!(!m("http://a.com:8080/*", "http://a.com/"));
        assert!(m("http://a.com/*", "http://a.com:8080/"));
        assert!(m("file:///*", "file:///Users/x/a.html"));
        assert!(!m("file:///tmp/*", "file:///Users/x/a.html"));
    }
}
