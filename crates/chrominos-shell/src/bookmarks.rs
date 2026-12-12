//! Bookmarks (Chrome's `BookmarkModel`, ADR-0046): a tree under three
//! roots (Bookmarks bar, Other bookmarks, Mobile bookmarks), kept in the
//! profile as `Bookmarks` in Chrome's own JSON format (ids, GUIDs, times
//! in microseconds since 1601), and none in Incognito beyond the session.
//! The star and ⌘D add to and edit it; `chrominos://bookmarks` manages it
//! through `chrominos.send('bookmarks.*')`.

use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds from 1601 (Chrome's time origin) to 1970.
const WINDOWS_EPOCH_OFFSET: u64 = 11_644_473_600;

/// A bookmark or a folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: u64,
    guid: String,
    pub name: String,
    /// The URL; `None` for a folder.
    pub url: Option<String>,
    pub children: Vec<Node>,
    /// Microseconds since 1601, as Chrome stores them.
    date_added: u64,
}

/// The three roots' ids (Chrome's).
pub const BAR: u64 = 1;
pub const OTHER: u64 = 2;
pub const MOBILE: u64 = 3;

#[derive(Default)]
struct Store {
    roots: Vec<Node>,
    next: u64,
    file: Option<PathBuf>,
    /// Told when bookmarks change (the star, the bar).
    changed: Option<Box<dyn Fn() + Send + Sync>>,
    /// Chrome's `bookmark_bar.show_on_all_tabs` (⇧⌘B).
    show_bar: bool,
}

fn store() -> std::sync::MutexGuard<'static, Store> {
    static S: OnceLock<Mutex<Store>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Store { roots: empty_roots(), next: 4, ..Store::default() })).lock().unwrap_or_else(PoisonError::into_inner)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX)) + WINDOWS_EPOCH_OFFSET * 1_000_000
}

/// A random version-4 GUID, as Chrome gives each node.
fn guid() -> String {
    let mut b = [0u8; 16];
    // Time and a counter, mixed: unique within a profile, which is what
    // the GUID is for here (no sync).
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seed = now() ^ (N.fetch_add(1, std::sync::atomic::Ordering::Relaxed).wrapping_mul(0x9e37_79b9_7f4a_7c15)) ^ u64::from(std::process::id()) << 32;
    let mut x = seed | 1;
    for byte in &mut b {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *byte = (x >> 24) as u8;
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|v| format!("{v:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

fn folder(id: u64, name: &str) -> Node {
    Node { id, guid: guid(), name: name.to_owned(), url: None, children: Vec::new(), date_added: now() }
}

fn empty_roots() -> Vec<Node> {
    vec![folder(BAR, "Bookmarks bar"), folder(OTHER, "Other bookmarks"), folder(MOBILE, "Mobile bookmarks")]
}

fn from_json(v: &Value, next: &mut u64) -> Node {
    let id = v["id"].as_str().and_then(|s| s.parse().ok()).unwrap_or_else(|| {
        *next += 1;
        *next
    });
    *next = (*next).max(id + 1);
    Node {
        id,
        guid: v["guid"].as_str().map_or_else(guid, str::to_owned),
        name: v["name"].as_str().unwrap_or_default().to_owned(),
        url: (v["type"] == "url").then(|| v["url"].as_str().unwrap_or_default().to_owned()),
        children: v["children"].as_array().map(|c| c.iter().map(|c| from_json(c, next)).collect()).unwrap_or_default(),
        date_added: v["date_added"].as_str().and_then(|s| s.parse().ok()).unwrap_or_else(now),
    }
}

fn to_json(n: &Node) -> Value {
    let mut v = json!({"date_added": n.date_added.to_string(), "date_last_used": "0", "guid": n.guid, "id": n.id.to_string(), "name": n.name});
    match &n.url {
        Some(u) => {
            v["type"] = json!("url");
            v["url"] = json!(u);
        }
        None => {
            v["type"] = json!("folder");
            v["date_modified"] = json!(n.date_added.to_string());
            v["children"] = Value::Array(n.children.iter().map(to_json).collect());
        }
    }
    v
}

/// Starts bookmarks: kept in `file` (Chrome's `Bookmarks` file; none in
/// Incognito); `changed` is called after every change.
pub fn init(file: Option<PathBuf>, changed: Box<dyn Fn() + Send + Sync>) {
    let mut s = store();
    if let Some(path) = &file
        && let Ok(text) = std::fs::read_to_string(path)
        && let Ok(v) = serde_json::from_str::<Value>(&text)
    {
        let mut next = 4;
        let roots: Vec<Node> = ["bookmark_bar", "other", "synced"].iter().map(|k| from_json(&v["roots"][k], &mut next)).collect();
        if roots.iter().map(|r| r.id).eq([BAR, OTHER, MOBILE]) {
            s.roots = roots;
            s.next = next;
        }
    }
    s.show_bar = file.as_deref().and_then(read_prefs).is_some_and(|p| p["bookmark_bar"]["show_on_all_tabs"] == true);
    s.file = file;
    s.changed = Some(changed);
}

/// The profile's `Preferences` (Chrome's file, beside `Bookmarks`).
fn prefs_path(bookmarks: &std::path::Path) -> PathBuf {
    bookmarks.with_file_name("Preferences")
}

fn read_prefs(bookmarks: &std::path::Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(prefs_path(bookmarks)).ok()?).ok()
}

/// Whether the bar is shown on every page (⇧⌘B; Chrome's
/// `bookmark_bar.show_on_all_tabs`).
#[must_use]
pub fn show_bar() -> bool {
    store().show_bar
}

/// Shows or hides the bar on every page, kept in `Preferences` with the
/// profile's other keys left as they are.
pub fn set_show_bar(show: bool) {
    let mut s = store();
    s.show_bar = show;
    if let Some(path) = &s.file {
        let prefs = with_show_bar(read_prefs(path), show);
        let target = prefs_path(path);
        let tmp = target.with_extension("tmp");
        if serde_json::to_string(&prefs).is_ok_and(|text| std::fs::write(&tmp, text).is_ok()) {
            let _ = std::fs::rename(&tmp, target);
        }
    }
    if let Some(f) = &s.changed {
        f();
    }
}

/// `prefs` with `bookmark_bar.show_on_all_tabs` set, its other keys kept.
fn with_show_bar(prefs: Option<Value>, show: bool) -> Value {
    let mut prefs = prefs.filter(Value::is_object).unwrap_or_else(|| json!({}));
    if !prefs["bookmark_bar"].is_object() {
        prefs["bookmark_bar"] = json!({});
    }
    prefs["bookmark_bar"]["show_on_all_tabs"] = json!(show);
    prefs
}

fn bar_item(n: &Node) -> chrominos_ui::BarItem {
    // A bookmark without a title shows its URL, as Chrome's do.
    let title = if n.name.is_empty() { n.url.clone().unwrap_or_default() } else { n.name.clone() };
    chrominos_ui::BarItem { id: n.id, title, folder: n.url.is_none() }
}

/// What folder `id` holds, for the bar and its drop-downs.
#[must_use]
pub fn children(id: u64) -> Vec<chrominos_ui::BarItem> {
    find(&store().roots, id).map(|n| n.children.iter().map(bar_item).collect()).unwrap_or_default()
}

/// What "All Bookmarks" opens: Other bookmarks' items, then Mobile
/// bookmarks as a folder when it holds anything.
#[must_use]
pub fn all_bookmarks() -> Vec<chrominos_ui::BarItem> {
    let s = store();
    let mut out: Vec<_> = s.roots[1].children.iter().map(bar_item).collect();
    if !s.roots[2].children.is_empty() {
        out.push(chrominos_ui::BarItem { id: MOBILE, title: s.roots[2].name.clone(), folder: true });
    }
    out
}

/// The bar's contents: the Bookmarks bar folder's items, whether there
/// are bookmarks elsewhere (for "All Bookmarks"), and whether there are
/// any at all (the New Tab page shows the bar then).
#[must_use]
pub fn bar() -> (Vec<chrominos_ui::BarItem>, bool, bool) {
    let s = store();
    let items: Vec<_> = s.roots[0].children.iter().map(bar_item).collect();
    let elsewhere = s.roots[1..].iter().any(|r| !r.children.is_empty());
    let any = elsewhere || !items.is_empty();
    (items, elsewhere, any)
}

/// The URL of bookmark `id` (`None` for a folder).
#[must_use]
pub fn url_of(id: u64) -> Option<String> {
    find(&store().roots, id).and_then(|n| n.url.clone())
}

fn save_and_tell(s: &Store) {
    if let Some(path) = &s.file {
        let v = json!({"checksum": "", "roots": {"bookmark_bar": to_json(&s.roots[0]), "other": to_json(&s.roots[1]), "synced": to_json(&s.roots[2])}, "version": 1});
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("tmp");
        if serde_json::to_string_pretty(&v).is_ok_and(|text| std::fs::write(&tmp, text).is_ok()) {
            let _ = std::fs::rename(&tmp, path);
        }
    }
    if let Some(f) = &s.changed {
        f();
    }
}

fn find(nodes: &[Node], id: u64) -> Option<&Node> {
    nodes.iter().find_map(|n| if n.id == id { Some(n) } else { find(&n.children, id) })
}

fn find_mut(nodes: &mut [Node], id: u64) -> Option<&mut Node> {
    for n in nodes {
        if n.id == id {
            return Some(n);
        }
        if let Some(f) = find_mut(&mut n.children, id) {
            return Some(f);
        }
    }
    None
}

/// Takes node `id` out of the tree (not a root).
fn take(nodes: &mut Vec<Node>, id: u64) -> Option<Node> {
    if let Some(i) = nodes.iter().position(|n| n.id == id) {
        return Some(nodes.remove(i));
    }
    nodes.iter_mut().find_map(|n| take(&mut n.children, id))
}

fn parent_of(nodes: &[Node], id: u64) -> Option<&Node> {
    nodes.iter().find_map(|n| if n.children.iter().any(|c| c.id == id) { Some(n) } else { parent_of(&n.children, id) })
}

fn first_with_url<'a>(nodes: &'a [Node], url: &str) -> Option<&'a Node> {
    nodes.iter().find_map(|n| if n.url.as_deref() == Some(url) { Some(n) } else { first_with_url(&n.children, url) })
}

/// The bookmark for `url`, if there is one: its id, name and folder.
#[must_use]
pub fn lookup(url: &str) -> Option<(u64, String, u64)> {
    let s = store();
    let n = first_with_url(&s.roots, url)?;
    let parent = parent_of(&s.roots, n.id).map_or(BAR, |p| p.id);
    Some((n.id, n.name.clone(), parent))
}

/// Bookmarks `url` named `title` at the end of `parent`'s children; its id.
pub fn add(parent: u64, title: &str, url: &str) -> Option<u64> {
    let mut s = store();
    let id = s.next;
    let node = Node { id, guid: guid(), name: title.to_owned(), url: Some(url.to_owned()), children: Vec::new(), date_added: now() };
    let p = find_mut(&mut s.roots, parent).filter(|p| p.url.is_none())?;
    p.children.push(node);
    s.next += 1;
    save_and_tell(&s);
    Some(id)
}

/// A new folder named `name` at the end of `parent`; its id.
pub fn add_folder(parent: u64, name: &str) -> Option<u64> {
    let mut s = store();
    let id = s.next;
    let mut node = folder(id, name);
    node.guid = guid();
    let p = find_mut(&mut s.roots, parent).filter(|p| p.url.is_none())?;
    p.children.push(node);
    s.next += 1;
    save_and_tell(&s);
    Some(id)
}

/// Renames node `id` and, for a bookmark, changes its URL.
pub fn edit(id: u64, name: &str, url: Option<&str>) {
    let mut s = store();
    let Some(n) = find_mut(&mut s.roots, id) else { return };
    name.clone_into(&mut n.name);
    if let (Some(u), Some(new)) = (&mut n.url, url) {
        new.clone_into(u);
    }
    save_and_tell(&s);
}

/// Moves node `id` to the end of folder `parent` (not into itself; in
/// place if it is already there).
pub fn move_to(id: u64, parent: u64) {
    let mut s = store();
    if id <= MOBILE || find(&s.roots, id).is_some_and(|n| find(std::slice::from_ref(n), parent).is_some()) {
        return;
    }
    if find(&s.roots, parent).is_none_or(|p| p.url.is_some()) || parent_of(&s.roots, id).is_some_and(|p| p.id == parent) {
        return;
    }
    let Some(node) = take(&mut s.roots, id) else { return };
    if let Some(p) = find_mut(&mut s.roots, parent) {
        p.children.push(node);
    }
    save_and_tell(&s);
}

/// Deletes node `id` (and what a folder holds); roots stay.
pub fn remove(id: u64) {
    let mut s = store();
    if id <= MOBILE {
        return;
    }
    if take(&mut s.roots, id).is_some() {
        save_and_tell(&s);
    }
}

/// Every folder, in tree order, with its depth: what the bubble's
/// drop-down offers (Mobile bookmarks only when it holds something).
#[must_use]
pub fn folders() -> Vec<(u64, String, usize)> {
    fn walk(n: &Node, depth: usize, out: &mut Vec<(u64, String, usize)>) {
        out.push((n.id, n.name.clone(), depth));
        for c in n.children.iter().filter(|c| c.url.is_none()) {
            walk(c, depth + 1, out);
        }
    }
    let s = store();
    let mut out = Vec::new();
    for r in s.roots.iter().filter(|r| r.id != MOBILE || !r.children.is_empty()) {
        walk(r, 0, &mut out);
    }
    out
}

/// The URLs bookmarked under folder `id`, in order (what "Open all"
/// opens).
fn urls_under(n: &Node, out: &mut Vec<String>) {
    for c in &n.children {
        match &c.url {
            Some(u) => out.push(u.clone()),
            None => urls_under(c, out),
        }
    }
}

/// A node for the bookmark manager: as Chrome's `chrome.bookmarks` API
/// gives it.
fn describe(n: &Node, depth: usize) -> Value {
    let mut v = json!({"id": n.id, "title": n.name, "dateAdded": (n.date_added / 1000).saturating_sub(WINDOWS_EPOCH_OFFSET * 1000)});
    match &n.url {
        Some(u) => v["url"] = json!(u),
        None if depth > 0 => v["children"] = Value::Array(n.children.iter().map(|c| describe(c, depth - 1)).collect()),
        None => v["folder"] = json!(true),
    }
    v
}

fn search(nodes: &[Node], q: &str, out: &mut Vec<Value>) {
    for n in nodes {
        if n.name.to_lowercase().contains(q) || n.url.as_deref().is_some_and(|u| u.to_lowercase().contains(q)) {
            out.push(describe(n, 0));
        }
        search(&n.children, q, out);
    }
}

/// `chrominos.send` messages of `chrominos://bookmarks`.
pub fn webui(name: &str, args: &Value) -> Option<Value> {
    let id = args["id"].as_u64().unwrap_or(0);
    let text = |k: &str| args[k].as_str().unwrap_or_default().to_owned();
    Some(match name {
        "bookmarks.tree" => {
            let s = store();
            Value::Array(s.roots.iter().map(|r| describe(r, usize::MAX)).collect())
        }
        "bookmarks.search" => {
            let s = store();
            let mut out = Vec::new();
            let q = text("query").trim().to_lowercase();
            if !q.is_empty() {
                search(&s.roots, &q, &mut out);
            }
            Value::Array(out)
        }
        "bookmarks.edit" => {
            let url = args["url"].as_str();
            edit(id, &text("title"), url);
            json!({})
        }
        "bookmarks.add" => json!(add(args["parent"].as_u64().unwrap_or(BAR), &text("title"), &text("url"))),
        "bookmarks.addFolder" => json!(add_folder(args["parent"].as_u64().unwrap_or(BAR), &text("title"))),
        "bookmarks.remove" => {
            remove(id);
            json!({})
        }
        "bookmarks.move" => {
            move_to(id, args["parent"].as_u64().unwrap_or(BAR));
            json!({})
        }
        "bookmarks.sortByName" => {
            let mut s = store();
            if let Some(f) = find_mut(&mut s.roots, id) {
                f.children.sort_by_key(|c| c.name.to_lowercase());
            }
            save_and_tell(&s);
            json!({})
        }
        "bookmarks.openInNewTab" => {
            let urls = {
                let s = store();
                match find(&s.roots, id) {
                    Some(n) if n.url.is_some() => n.url.iter().cloned().collect(),
                    Some(n) => {
                        let mut out = Vec::new();
                        urls_under(n, &mut out);
                        out
                    }
                    None => Vec::new(),
                }
            };
            crate::history::open_tabs(urls.iter().filter_map(|u| chrominos_net::Url::parse(u).ok()).collect());
            json!({})
        }
        "bookmarks.copyUrl" => {
            let url = find(&store().roots, id).and_then(|n| n.url.clone());
            if let Some(url) = url {
                let _ = arboard::Clipboard::new().and_then(|mut c| c.set_text(url));
            }
            json!({})
        }
        _ => return crate::history::webui(name, args),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> Vec<Node> {
        let mut roots = empty_roots();
        roots[0].children.push(Node { id: 4, guid: guid(), name: "A".into(), url: Some("https://a.test/".into()), children: vec![], date_added: 1 });
        let mut f = folder(5, "F");
        f.children.push(Node { id: 6, guid: guid(), name: "B".into(), url: Some("https://b.test/".into()), children: vec![], date_added: 1 });
        roots[0].children.push(f);
        roots
    }

    /// The file is Chrome's: three named roots, string ids and times, url
    /// and folder types; and it reads back the same.
    #[test]
    fn bookmarks_round_trip_through_chromes_format() {
        let roots = tree();
        let v = json!({"roots": {"bookmark_bar": to_json(&roots[0]), "other": to_json(&roots[1]), "synced": to_json(&roots[2])}});
        assert_eq!(v["roots"]["bookmark_bar"]["children"][0]["type"], "url");
        assert_eq!(v["roots"]["bookmark_bar"]["children"][1]["type"], "folder");
        assert_eq!(v["roots"]["bookmark_bar"]["id"], "1");
        assert!(v["roots"]["bookmark_bar"]["children"][0]["date_added"].is_string());
        let mut next = 4;
        let back: Vec<Node> = ["bookmark_bar", "other", "synced"].iter().map(|k| from_json(&v["roots"][k], &mut next)).collect();
        assert_eq!(back, roots);
        assert_eq!(next, 7, "new ids continue after the highest");
    }

    /// ⇧⌘B is kept where Chrome keeps it, the profile's other preferences
    /// untouched.
    #[test]
    fn the_bar_setting_is_chromes_preference() {
        let prefs = with_show_bar(Some(json!({"bookmark_bar": {"other": 1}, "browser": {"x": 2}})), true);
        assert_eq!(prefs, json!({"bookmark_bar": {"other": 1, "show_on_all_tabs": true}, "browser": {"x": 2}}));
        assert_eq!(with_show_bar(None, false), json!({"bookmark_bar": {"show_on_all_tabs": false}}));
        let mut roots = tree();
        roots[0].children[0].name.clear();
        assert_eq!(bar_item(&roots[0].children[0]).title, "https://a.test/", "untitled bookmarks show their URL");
        assert!(bar_item(&roots[0].children[1]).folder);
    }

    #[test]
    fn nodes_are_found_moved_and_taken() {
        let mut roots = tree();
        assert_eq!(first_with_url(&roots, "https://b.test/").map(|n| n.id), Some(6));
        assert_eq!(parent_of(&roots, 6).map(|n| n.id), Some(5));
        let b = take(&mut roots, 6).unwrap();
        assert!(find(&roots, 6).is_none());
        find_mut(&mut roots, OTHER).unwrap().children.push(b);
        assert_eq!(parent_of(&roots, 6).map(|n| n.id), Some(OTHER));
        let mut urls = Vec::new();
        urls_under(&roots[0], &mut urls);
        assert_eq!(urls, ["https://a.test/"]);
        assert_ne!(guid(), guid());
        assert_eq!(guid().len(), 36);
    }
}
