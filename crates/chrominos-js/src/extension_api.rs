//! What extensions do at run time (ADR-0060, ADR-0061): their content
//! scripts' injections, the `chrome.*` calls their scripts make (the
//! script side is `extension.js`), messages between their contexts, their
//! storage, their background service workers, and what the browser shows
//! of them (the toolbar button's badge).
//!
//! Every script context that can call `chrome.*` is known here by its
//! [`crate::mail`] id: extension pages (`chrome-extension://`, the popup,
//! the options page), background workers, and pages with content scripts
//! (one isolated world per extension). Replies, messages and events reach
//! a context as [`Mail::Extension`], handled at its next task.

use crate::extensions::{self, Extension, RunAt};
use crate::mail::{self, Mail};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;
use url::Url;

/// The script side of the API, evaluated on first use in a context.
pub(crate) const SOURCE: &str = include_str!("extension.js");

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a context is to extensions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A web page (content scripts' worlds live here) or an extension
    /// page.
    #[default]
    Page,
    /// An extension's background service worker.
    Background,
}

#[derive(Clone, Debug, Default)]
struct Context {
    kind: Kind,
    /// The browser tab the document is in.
    tab: Option<u64>,
    /// In a frame, not the tab's top document.
    framed: bool,
    url: Option<Url>,
    /// The extension the context belongs to (its pages and worker).
    ext: Option<String>,
    /// The extensions with a world here (content scripts).
    worlds: Vec<String>,
}

static CONTEXTS: Mutex<Option<HashMap<u64, Context>>> = Mutex::new(None);

fn contexts<R>(f: impl FnOnce(&mut HashMap<u64, Context>) -> R) -> R {
    f(lock(&CONTEXTS).get_or_insert_with(HashMap::new))
}

thread_local! {
    static THREAD_TAB: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// The browser tab whose documents this thread loads (the embedder's
/// loader thread sets it before loading): content scripts' messages carry
/// it as `sender.tab`. DevTools' Network panel lists the thread's
/// requests under the same tab (ADR-0072).
pub fn set_thread_tab(tab: Option<u64>) {
    THREAD_TAB.with(|t| t.set(tab));
    chrominos_net::observe::set_context(tab);
}

/// Records context `ctx` (a document at `url`, or a worker); returns the
/// extension it belongs to, if any.
pub(crate) fn register(ctx: u64, url: Option<&Url>, framed: bool, worker: bool) -> Option<String> {
    let ext = url.filter(|u| u.scheme() == "chrome-extension").and_then(|u| u.host_str()).filter(|id| extensions::enabled(id).is_some()).map(str::to_owned);
    let c = Context { kind: if worker { Kind::Background } else { Kind::Page }, tab: THREAD_TAB.with(std::cell::Cell::get), framed, url: url.cloned(), ext: ext.clone(), worlds: Vec::new() };
    contexts(|m| m.insert(ctx, c));
    ext
}

/// Context `ctx` has ended.
pub(crate) fn forget(ctx: u64) {
    contexts(|m| m.remove(&ctx));
    // Its unanswered messages no longer hold their receivers.
    let asked: Vec<u64> = lock(&PENDING).as_mut().map(|p| {
        let ports = p.iter().filter(|(_, x)| x.sender == ctx).map(|(&k, _)| k).collect::<Vec<_>>();
        p.retain(|_, x| x.sender != ctx);
        ports
    }).unwrap_or_default();
    if let Some(a) = lock(&AWAITING).as_mut() {
        a.remove(&ctx);
        a.values_mut().for_each(|w| w.retain(|(port, _)| !asked.contains(port)));
    }
    drop_ends(|e| e.0 == ctx);
}

/// The extension whose context `ctx` is (for its uncaught errors).
pub(crate) fn owner(ctx: u64) -> Option<String> {
    contexts(|m| m.get(&ctx).and_then(|c| c.ext.clone()))
}

/// A content script entry's scripts for one document.
pub(crate) struct Injection {
    /// The extension asking.
    pub ext: String,
    /// When the scripts run.
    pub run_at: RunAt,
    /// `(URL, source)` of each script, in order.
    pub js: Vec<(String, String)>,
    /// Stylesheets' text.
    pub css: Vec<String>,
}

/// The content scripts that run in the document at `url`, read from the
/// extensions' folders now.
pub(crate) fn injections(url: &Url, framed: bool) -> Vec<Injection> {
    let mut out = Vec::new();
    for e in extensions::installed().into_iter().filter(|e| e.enabled) {
        let ext = &e.extension;
        for cs in ext.content_scripts.iter().filter(|cs| cs.applies(url, framed)) {
            let read = |p: &String| ext.file(p).and_then(|f| std::fs::read_to_string(f).ok());
            out.push(Injection {
                ext: ext.id.clone(),
                run_at: cs.run_at,
                js: cs.js.iter().filter_map(|p| Some((ext.url(p)?.to_string(), read(p)?))).collect(),
                css: cs.css.iter().filter_map(read).collect(),
            });
        }
    }
    out
}

/// Extension `ext` has an isolated world in context `ctx`.
pub(crate) fn add_world(ctx: u64, ext: &str) {
    contexts(|m| {
        if let Some(c) = m.get_mut(&ctx)
            && !c.worlds.iter().any(|w| w == ext) {
                c.worlds.push(ext.to_owned());
            }
    });
}

fn post(ctx: u64, v: &Value) {
    touch(ctx);
    mail::send(ctx, Mail::Extension(v.to_string()));
}

/// The profile folder storage is kept in.
static PROFILE: OnceLock<PathBuf> = OnceLock::new();

/// Keeps `chrome.storage.local` and `sync` in `dir` (the profile), in
/// Chrome's folders (`Local Extension Settings`, `Sync Extension
/// Settings`), one JSON file per extension.
pub fn set_profile_dir(dir: PathBuf) {
    let _ = PROFILE.set(dir);
}

/// Storage areas in memory: `(extension, area)` → items. `local` and
/// `sync` are read from the profile on first use and written through.
/// Items by `(extension, area)`.
type Areas = HashMap<(String, String), Map<String, Value>>;
static STORAGE: Mutex<Option<Areas>> = Mutex::new(None);

fn storage_file(ext: &str, area: &str) -> Option<PathBuf> {
    let folder = match area {
        "local" => "Local Extension Settings",
        "sync" => "Sync Extension Settings",
        _ => return None,
    };
    Some(PROFILE.get()?.join(folder).join(format!("{ext}.json")))
}

fn with_area<R>(ext: &str, area: &str, f: impl FnOnce(&mut Map<String, Value>) -> R) -> R {
    let mut s = lock(&STORAGE);
    let m = s.get_or_insert_with(HashMap::new);
    let items = m.entry((ext.to_owned(), area.to_owned())).or_insert_with(|| {
        storage_file(ext, area).and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    });
    f(items)
}

fn save_area(ext: &str, area: &str) {
    let Some(file) = storage_file(ext, area) else { return };
    let text = with_area(ext, area, |items| Value::Object(items.clone()).to_string());
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = file.with_extension("tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, &file);
    }
}

/// Removes extension `id`'s storage (it was removed).
pub fn delete_storage(id: &str) {
    if let Some(m) = lock(&STORAGE).as_mut() {
        m.retain(|(e, _), _| e != id);
    }
    for area in ["local", "sync"] {
        if let Some(f) = storage_file(id, area) {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// `chrome.storage.<area>.get(keys)`.
fn storage_get(ext: &str, area: &str, keys: &Value) -> Value {
    with_area(ext, area, |items| {
        let pick = |names: &mut dyn Iterator<Item = &str>| Value::Object(names.filter_map(|k| Some((k.to_owned(), items.get(k)?.clone()))).collect());
        match keys {
            Value::Null => Value::Object(items.clone()),
            Value::String(k) => pick(&mut std::iter::once(k.as_str())),
            Value::Array(a) => pick(&mut a.iter().filter_map(Value::as_str)),
            Value::Object(defaults) => Value::Object(defaults.iter().map(|(k, d)| (k.clone(), items.get(k).unwrap_or(d).clone())).collect()),
            _ => json!({}),
        }
    })
}

/// Applies `change` to an area and tells the extension's contexts
/// (`chrome.storage.onChanged`), as `{key: {oldValue, newValue}}`.
fn storage_change(ext: &str, area: &str, change: impl FnOnce(&mut Map<String, Value>) -> Vec<(String, Option<Value>)>) {
    let changes: Map<String, Value> = with_area(ext, area, |items| {
        change(items)
            .into_iter()
            .filter_map(|(k, old)| {
                let new = items.get(&k).cloned();
                if old == new {
                    return None;
                }
                let mut c = Map::new();
                if let Some(o) = old {
                    c.insert("oldValue".into(), o);
                }
                if let Some(n) = new {
                    c.insert("newValue".into(), n);
                }
                Some((k, Value::Object(c)))
            })
            .collect()
    });
    save_area(ext, area);
    if !changes.is_empty() {
        event_to_extension(ext, "storage.onChanged", &json!([changes, area]), true);
    }
}

/// Sends event `name` to every context of extension `ext`: its worker and
/// pages, and with `worlds` its content scripts' worlds too.
fn event_to_extension(ext: &str, name: &str, args: &Value, worlds: bool) {
    revive(ext, name);
    let targets: Vec<(u64, bool)> = contexts(|m| {
        m.iter()
            .filter_map(|(&ctx, c)| {
                if c.ext.as_deref() == Some(ext) {
                    Some((ctx, false))
                } else if worlds && c.worlds.iter().any(|w| w == ext) {
                    Some((ctx, true))
                } else {
                    None
                }
            })
            .collect()
    });
    for (ctx, world) in targets {
        let mut m = json!({"t": "event", "name": name, "args": args});
        if world {
            m["world"] = json!(ext);
        }
        post(ctx, &m);
    }
}

/// A message or script run waiting for its answers.
struct Pending {
    /// Who asked, and their request number.
    sender: u64,
    req: u64,
    /// Receivers yet to answer.
    outstanding: usize,
    /// Whether any receiver had an `onMessage` listener.
    listener: bool,
    /// `executeScript`: every frame's result, gathered.
    gather: Option<Vec<Value>>,
}

static PENDING: Mutex<Option<HashMap<u64, Pending>>> = Mutex::new(None);
static NEXT_PORT: AtomicU64 = AtomicU64::new(1);

fn reply(ctx: u64, req: u64, outcome: Result<Value, String>) {
    match outcome {
        Ok(v) => post(ctx, &json!({"t": "reply", "req": req, "value": v})),
        Err(e) => post(ctx, &json!({"t": "reply", "req": req, "error": e})),
    }
}

const NO_RECEIVER: &str = "Could not establish connection. Receiving end does not exist.";
const PORT_CLOSED: &str = "The message port closed before a response was received.";

/// Sends `message` to `targets` (contexts, with the world to deliver to),
/// answering `sender`'s request `req` with the first response.
fn send_message(sender: u64, req: u64, targets: Vec<(u64, Option<String>)>, message: &Value, from: &Value) {
    if targets.is_empty() {
        reply(sender, req, Err(NO_RECEIVER.into()));
        return;
    }
    let port = NEXT_PORT.fetch_add(1, Ordering::Relaxed);
    lock(&PENDING).get_or_insert_with(HashMap::new).insert(port, Pending { sender, req, outstanding: targets.len(), listener: false, gather: None });
    for (ctx, world) in targets {
        lock(&AWAITING).get_or_insert_with(HashMap::new).entry(ctx).or_default().push((port, std::time::Instant::now()));
        let mut m = json!({"t": "message", "msg": message, "sender": from, "port": port});
        if let Some(w) = world {
            m["world"] = json!(w);
        }
        post(ctx, &m);
    }
}

/// A receiver's answer on `port`: a response, an error, or that it closed
/// without one.
fn respond(args: &Value) {
    let Some(port) = args["port"].as_u64() else { return };
    let mut pending = lock(&PENDING);
    let map = pending.get_or_insert_with(HashMap::new);
    let Some(p) = map.get_mut(&port) else { return };
    p.outstanding = p.outstanding.saturating_sub(1);
    p.listener |= args["listener"].as_bool() == Some(true);
    if let Some(results) = &mut p.gather {
        if let Some(e) = args["error"].as_str() {
            let (sender, req) = (p.sender, p.req);
            map.remove(&port);
            drop(pending);
            reply(sender, req, Err(e.to_owned()));
            return;
        }
        if !args["closed"].as_bool().unwrap_or(false) {
            results.push(args["value"].clone());
        }
        if p.outstanding == 0 {
            let p = map.remove(&port).unwrap_or_else(|| unreachable!());
            drop(pending);
            reply(p.sender, p.req, Ok(Value::Array(p.gather.unwrap_or_default())));
        }
        return;
    }
    let (sender, req) = (p.sender, p.req);
    if let Some(e) = args["error"].as_str() {
        map.remove(&port);
        drop(pending);
        reply(sender, req, Err(e.to_owned()));
    } else if args["closed"].as_bool() == Some(true) {
        if p.outstanding == 0 {
            let listener = p.listener;
            map.remove(&port);
            drop(pending);
            if listener {
                post(sender, &json!({"t": "reply", "req": req, "closed": PORT_CLOSED}));
            } else {
                reply(sender, req, Err(NO_RECEIVER.into()));
            }
        }
    } else {
        map.remove(&port);
        drop(pending);
        post(sender, &json!({"t": "reply", "req": req, "value": args.get("value").cloned().unwrap_or(Value::Null), "has": args.get("value").is_some()}));
    }
}

/// One end of a port: a context, and the extension's world there (a
/// content script) or none (the extension's own page or worker).
type End = (u64, Option<String>);

/// A long-lived connection (`runtime.connect`, `tabs.connect`): the end
/// that opened it, and every context it was offered to that has not
/// declined it. Messages from the opener reach every receiver; a
/// receiver's reach the opener. `disconnect()` at any end closes it for
/// all, as Chrome's `MessageService` does.
struct Channel {
    opener: End,
    receivers: Vec<End>,
    /// Receivers yet to say whether they had an `onConnect` listener.
    undecided: Vec<End>,
}

static CHANNELS: Mutex<Option<HashMap<u64, Channel>>> = Mutex::new(None);

fn channels<R>(f: impl FnOnce(&mut HashMap<u64, Channel>) -> R) -> R {
    f(lock(&CHANNELS).get_or_insert_with(HashMap::new))
}

fn post_to(end: &End, mut m: Value) {
    if let Some(w) = &end.1 {
        m["world"] = json!(w);
    }
    post(end.0, &m);
}

/// Opens a channel from `opener` to `targets` named `name`; `sender` is
/// what the receivers' `port.sender` says. Returns the port's id. With no
/// one to receive it, the opener's port disconnects with Chrome's
/// "Receiving end does not exist".
fn open_channel(opener: End, targets: Vec<End>, name: &str, sender: &Value) -> u64 {
    let port = NEXT_PORT.fetch_add(1, Ordering::Relaxed);
    if targets.is_empty() {
        post_to(&opener, json!({"t": "portClosed", "port": port, "error": NO_RECEIVER}));
        return port;
    }
    channels(|m| m.insert(port, Channel { opener, receivers: targets.clone(), undecided: targets.clone() }));
    for t in &targets {
        post_to(t, json!({"t": "connect", "port": port, "name": name, "sender": sender}));
    }
    port
}

/// Receiver `end` said whether it took port `port` (had an `onConnect`
/// listener); once none has, the opener is told no one receives it.
fn accept_channel(port: u64, end: &End, took: bool) {
    let closed = channels(|m| {
        let c = m.get_mut(&port)?;
        c.undecided.retain(|r| r != end);
        if !took {
            c.receivers.retain(|r| r != end);
        }
        if c.undecided.is_empty() && c.receivers.is_empty() {
            return m.remove(&port).map(|c| c.opener);
        }
        None
    });
    if let Some(opener) = closed {
        post_to(&opener, json!({"t": "portClosed", "port": port, "error": NO_RECEIVER}));
    }
}

/// `port.postMessage` from `end`: to every receiver, or to the opener.
fn post_on_channel(port: u64, end: &End, msg: &Value) {
    let to: Vec<End> = channels(|m| match m.get(&port) {
        Some(c) if c.opener == *end => c.receivers.clone(),
        Some(c) if c.receivers.contains(end) => vec![c.opener.clone()],
        _ => Vec::new(),
    });
    for t in &to {
        post_to(t, json!({"t": "portMessage", "port": port, "msg": msg}));
    }
}

/// `port.disconnect()` at `end`: every other end's `onDisconnect` fires.
fn close_channel(port: u64, end: &End) {
    let Some(c) = channels(|m| m.remove(&port)) else { return };
    for t in std::iter::once(&c.opener).chain(&c.receivers).filter(|t| *t != end) {
        post_to(t, json!({"t": "portClosed", "port": port}));
    }
}

/// Ends that went away (their document closed or navigated): those for
/// which `gone` holds. A gone opener closes its channels; a channel whose
/// receivers are all gone disconnects its opener, without an error as in
/// Chrome.
fn drop_ends(gone: impl Fn(&End) -> bool) {
    let mut notes: Vec<(End, u64)> = Vec::new();
    channels(|m| {
        m.retain(|&port, c| {
            if gone(&c.opener) {
                notes.extend(c.receivers.iter().filter(|r| !gone(r)).map(|r| (r.clone(), port)));
                return false;
            }
            let before = c.receivers.len();
            c.receivers.retain(|r| !gone(r));
            c.undecided.retain(|r| !gone(r));
            if before > 0 && c.receivers.is_empty() {
                notes.push((c.opener.clone(), port));
                return false;
            }
            true
        });
    });
    for (end, port) in notes {
        post_to(&end, json!({"t": "portClosed", "port": port}));
    }
}

/// A browser tab, as the embedder reports it ([`update_tabs`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabInfo {
    /// The 32-letter id.
    pub id: u64,
    /// The window.
    pub window_id: u64,
    /// Its place in the tab strip.
    pub index: usize,
    /// The URL shown.
    pub url: String,
    /// The title shown.
    pub title: String,
    /// Whether it is the selected tab.
    pub active: bool,
    /// Whether a load is under way.
    pub loading: bool,
    /// The page's width in CSS pixels.
    pub width: u32,
    /// The page's height in CSS pixels.
    pub height: u32,
    /// The page's icon URL.
    pub fav_icon_url: Option<String>,
}

static TABS: Mutex<Vec<TabInfo>> = Mutex::new(Vec::new());

/// The `tabs.Tab` object extension `ext` sees for `t` (`url`, `title` and
/// `favIconUrl` only with the `tabs` permission or host access).
fn tab_json(t: &TabInfo, ext: Option<&Extension>) -> Value {
    let mut v = json!({
        "active": t.active, "audible": false, "autoDiscardable": true, "discarded": false, "frozen": false, "groupId": -1,
        "height": t.height, "highlighted": t.active, "id": t.id, "incognito": false, "index": t.index, "lastAccessed": 0,
        "mutedInfo": {"muted": false}, "pinned": false, "selected": t.active, "splitViewId": -1,
        "status": if t.loading { "loading" } else { "complete" }, "width": t.width, "windowId": t.window_id,
    });
    let url = Url::parse(&t.url).ok();
    if ext.is_none_or(|e| e.has_permission("tabs") || url.as_ref().is_some_and(|u| e.has_host(u))) {
        v["url"] = json!(t.url);
        v["title"] = json!(t.title);
        if let Some(f) = &t.fav_icon_url {
            v["favIconUrl"] = json!(f);
        }
    }
    v
}

/// The embedder's tabs now. Changes since the last report reach
/// extensions as `tabs.onCreated`, `onUpdated`, `onActivated` and
/// `onRemoved`.
pub fn update_tabs(tabs: Vec<TabInfo>) {
    let old = std::mem::replace(&mut *lock(&TABS), tabs.clone());
    if old == tabs {
        return;
    }
    type Args = Box<dyn Fn(Option<&Extension>) -> Value>;
    let mut events: Vec<(&str, Args)> = Vec::new();
    for t in &tabs {
        match old.iter().find(|o| o.id == t.id) {
            None => {
                let t = t.clone();
                events.push(("tabs.onCreated", Box::new(move |e| json!([tab_json(&t, e)]))));
            }
            Some(o) => {
                let mut change = Map::new();
                if o.loading != t.loading {
                    change.insert("status".into(), json!(if t.loading { "loading" } else { "complete" }));
                }
                if o.url != t.url {
                    change.insert("url".into(), json!(t.url));
                }
                if o.title != t.title {
                    change.insert("title".into(), json!(t.title));
                }
                if o.fav_icon_url != t.fav_icon_url && t.fav_icon_url.is_some() {
                    change.insert("favIconUrl".into(), json!(t.fav_icon_url));
                }
                if !change.is_empty() {
                    let t = t.clone();
                    events.push((
                        "tabs.onUpdated",
                        Box::new(move |e| {
                            let tab = tab_json(&t, e);
                            // Without access to the tab, the URL and title changes are not told.
                            let mut change = change.clone();
                            change.retain(|k, _| k == "status" || tab.get(k).is_some());
                            json!([t.id, change, tab])
                        }),
                    ));
                }
            }
        }
        if t.active && !old.iter().any(|o| o.id == t.id && o.active) {
            let (id, window) = (t.id, t.window_id);
            events.push(("tabs.onActivated", Box::new(move |_| json!([{"tabId": id, "windowId": window}]))));
        }
    }
    let closed: Vec<u64> = old.iter().filter(|o| !tabs.iter().any(|t| t.id == o.id)).map(|o| o.id).collect();
    for o in old.iter().filter(|o| closed.contains(&o.id)) {
        let (id, window) = (o.id, o.window_id);
        events.push(("tabs.onRemoved", Box::new(move |_| json!([id, {"windowId": window, "isWindowClosing": false}]))));
    }
    // Ports into a closed tab's documents disconnect as it closes (in
    // Chrome without an error).
    if !closed.is_empty() {
        let in_closed: Vec<u64> = contexts(|m| m.iter().filter(|(_, c)| c.tab.is_some_and(|t| closed.contains(&t))).map(|(&k, _)| k).collect());
        drop_ends(|e| in_closed.contains(&e.0));
    }
    for e in extensions::installed().into_iter().filter(|e| e.enabled) {
        for (name, args) in &events {
            let args = args(Some(&e.extension));
            // onUpdated without anything this extension may see.
            if *name == "tabs.onUpdated" && args[1].as_object().is_some_and(Map::is_empty) {
                continue;
            }
            event_to_extension(&e.extension.id, name, &args, false);
        }
    }
}

/// The browser window, as the embedder reports it ([`update_window`]).
/// Chrominos has one window; its tabs carry its id as `windowId`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    /// The window's id (the tabs' `window_id`).
    pub id: u64,
    /// Its outer frame on screen, in CSS pixels.
    pub left: i32,
    /// Top edge.
    pub top: i32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
    /// Whether it has the keyboard focus.
    pub focused: bool,
    /// `normal`, `minimized`, `maximized` or `fullscreen`.
    pub state: String,
}

static WINDOW: Mutex<Option<WindowInfo>> = Mutex::new(None);

/// Chrome's `windows.WINDOW_ID_NONE` and `WINDOW_ID_CURRENT`.
const WINDOW_ID_NONE: i64 = -1;
const WINDOW_ID_CURRENT: i64 = -2;

/// The window now: the embedder's, or, before it reports one, the window
/// its tabs name.
fn current_window() -> Option<WindowInfo> {
    if let Some(w) = lock(&WINDOW).clone() {
        return Some(w);
    }
    let tabs = lock(&TABS);
    let t = tabs.first()?;
    Some(WindowInfo { id: t.window_id, left: 0, top: 0, width: t.width, height: t.height, focused: true, state: "normal".into() })
}

/// The `windows.Window` extension `ext` sees; with `populate`, its tabs.
fn window_json(w: &WindowInfo, populate: bool, ext: Option<&Extension>) -> Value {
    let mut v = json!({
        "alwaysOnTop": false, "focused": w.focused, "height": w.height, "id": w.id, "incognito": false,
        "left": w.left, "state": w.state, "top": w.top, "type": "normal", "width": w.width,
    });
    if populate {
        v["tabs"] = Value::Array(lock(&TABS).iter().filter(|t| t.window_id == w.id).map(|t| tab_json(t, ext)).collect());
    }
    v
}

/// The embedder's window now. A change of focus reaches extensions as
/// `windows.onFocusChanged` (`WINDOW_ID_NONE` when the browser loses it),
/// a change of bounds as `windows.onBoundsChanged`.
pub fn update_window(w: WindowInfo) {
    let old = lock(&WINDOW).replace(w.clone());
    if old.as_ref() == Some(&w) {
        return;
    }
    let mut events: Vec<(&str, Value)> = Vec::new();
    if old.as_ref().is_some_and(|o| o.focused != w.focused) {
        #[allow(clippy::cast_possible_wrap)]
        events.push(("windows.onFocusChanged", json!([if w.focused { w.id as i64 } else { WINDOW_ID_NONE }])));
    }
    if old.as_ref().is_some_and(|o| (o.left, o.top, o.width, o.height) != (w.left, w.top, w.width, w.height)) {
        events.push(("windows.onBoundsChanged", Value::Null));
    }
    for e in extensions::installed().into_iter().filter(|e| e.enabled) {
        for (name, args) in &events {
            let args = if args.is_null() { json!([window_json(&w, false, Some(&e.extension))]) } else { args.clone() };
            event_to_extension(&e.extension.id, name, &args, false);
        }
    }
}

type TabsDone = Box<dyn FnOnce(Result<Vec<Value>, String>) + Send>;

/// Asks the embedder for `reqs` (`tabs` operations) one after another;
/// `done` gets the tabs they gave.
fn open_tabs(ext: String, mut reqs: std::collections::VecDeque<(&'static str, Value)>, mut tabs: Vec<Value>, done: TabsDone) {
    let Some((op, args)) = reqs.pop_front() else { return done(Ok(tabs)) };
    let Some(browser) = BROWSER.get() else { return done(Err("No browser".into())) };
    let id = ext.clone();
    browser(BrowserRequest {
        ext,
        op: op.into(),
        args,
        done: Box::new(move |r| match r {
            Ok(v) => {
                tabs.push(v.as_u64().and_then(|t| tab(t, &id)).unwrap_or(v));
                open_tabs(id, reqs, tabs, done);
            }
            Err(e) => done(Err(e)),
        }),
    });
}

/// The window `id` names (`WINDOW_ID_CURRENT` is the current one).
fn window_by_id(id: i64) -> Option<WindowInfo> {
    current_window().filter(|w| id == WINDOW_ID_CURRENT || i64::try_from(w.id).is_ok_and(|i| i == id))
}

/// Whether `t` passes a `tabs.query` filter.
fn tab_matches(t: &TabInfo, q: &Value, ext: &Extension) -> bool {
    let bool_is = |k: &str, v: bool| q[k].as_bool().is_none_or(|want| want == v);
    let url_ok = match &q["url"] {
        Value::Null => true,
        Value::String(p) => url_matches(p, &t.url),
        Value::Array(a) => a.iter().filter_map(Value::as_str).any(|p| url_matches(p, &t.url)),
        _ => false,
    };
    let url_ok = url_ok && (q["url"].is_null() || ext.has_permission("tabs") || Url::parse(&t.url).is_ok_and(|u| ext.has_host(&u)));
    bool_is("active", t.active)
        && bool_is("highlighted", t.active)
        && bool_is("currentWindow", true)
        && bool_is("lastFocusedWindow", true)
        && bool_is("pinned", false)
        && bool_is("audible", false)
        && bool_is("muted", false)
        && bool_is("discarded", false)
        && q["status"].as_str().is_none_or(|s| s == if t.loading { "loading" } else { "complete" })
        && q["index"].as_u64().is_none_or(|i| i == t.index as u64)
        && q["windowId"].as_i64().is_none_or(|w| w == -2 || w == t.window_id as i64)
        && q["title"].as_str().is_none_or(|p| extensions::glob(p, &t.title))
        && url_ok
}

fn url_matches(pattern: &str, url: &str) -> bool {
    let schemes = ["http", "https", "file", "ftp", "ws", "wss", "chrome-extension"];
    extensions::MatchPattern::parse(pattern, &schemes).is_ok_and(|p| Url::parse(url).is_ok_and(|u| p.matches(&u)))
}

/// What the embedder does for `chrome.tabs`: `op` is `create`, `update`,
/// `remove` or `reload`, with the call's arguments; `done` gets the tab
/// (or an error).
pub struct BrowserRequest {
    /// The extension asking.
    pub ext: String,
    /// What to do.
    pub op: String,
    /// The call's arguments.
    pub args: Value,
    /// Gets the answer.
    pub done: Box<dyn FnOnce(Result<Value, String>) + Send>,
}

type BrowserHandler = Box<dyn Fn(BrowserRequest) + Send + Sync>;
static BROWSER: OnceLock<BrowserHandler> = OnceLock::new();

/// Sets the embedder's handler for tab operations. The first call wins.
pub fn set_browser(handler: impl Fn(BrowserRequest) + Send + Sync + 'static) {
    let _ = BROWSER.set(Box::new(handler));
}

/// The tab `id` as extension `ext` sees it.
#[must_use]
pub fn tab(id: u64, ext: &str) -> Option<Value> {
    let ext = extensions::enabled(ext);
    lock(&TABS).iter().find(|t| t.id == id).map(|t| tab_json(t, ext.as_deref()))
}

/// The toolbar button's state that script set (`chrome.action`), for all
/// tabs and per tab.
#[derive(Clone, Debug, Default)]
struct ActionSettings {
    text: Option<String>,
    color: Option<[u8; 4]>,
    title: Option<String>,
    popup: Option<String>,
}

/// Settings by `(extension, tab)`; no tab for every tab.
type Actions = HashMap<(String, Option<u64>), ActionSettings>;
static ACTIONS: Mutex<Option<Actions>> = Mutex::new(None);

/// What an extension's toolbar button shows in a tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionState {
    /// The badge's text.
    pub badge_text: String,
    /// The badge's background colour (RGBA).
    pub badge_color: [u8; 4],
    /// The title shown.
    pub title: String,
    /// The popup page's path, if clicking opens one.
    pub popup: Option<String>,
}

/// Chrome's badge colour when none is set (`getBadgeBackgroundColor`):
/// transparent, drawn in the toolbar's light grey.
pub const DEFAULT_BADGE_COLOR: [u8; 4] = [0, 0, 0, 0];

/// Extension `id`'s button in tab `tab`.
#[must_use]
pub fn action_state(id: &str, tab: Option<u64>) -> ActionState {
    let ext = extensions::get(id).map(|e| e.extension);
    let a = lock(&ACTIONS);
    let empty = HashMap::new();
    let m = a.as_ref().unwrap_or(&empty);
    let global = m.get(&(id.to_owned(), None)).cloned().unwrap_or_default();
    let per = tab.and_then(|t| m.get(&(id.to_owned(), Some(t)))).cloned().unwrap_or_default();
    let action = ext.as_ref().and_then(|e| e.action.clone()).unwrap_or_default();
    ActionState {
        badge_text: per.text.or(global.text).unwrap_or_default(),
        badge_color: per.color.or(global.color).unwrap_or(DEFAULT_BADGE_COLOR),
        title: per.title.or(global.title).or(action.default_title).unwrap_or_else(|| ext.as_ref().map(|e| e.name.clone()).unwrap_or_default()),
        popup: per.popup.or(global.popup).or(action.default_popup).filter(|p| !p.is_empty()),
    }
}

static CHANGED: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// `changed` is called when what the browser shows of an extension
/// changes: its badge, title or popup, or its errors.
pub fn on_change(changed: impl Fn() + Send + Sync + 'static) {
    let _ = CHANGED.set(Box::new(changed));
}

fn changed() {
    if let Some(f) = CHANGED.get() {
        f();
    }
}

fn set_action(ext: &str, details: &Value, f: impl FnOnce(&mut ActionSettings, &Value)) {
    let tab = details["tabId"].as_u64();
    let mut a = lock(&ACTIONS);
    f(a.get_or_insert_with(HashMap::new).entry((ext.to_owned(), tab)).or_default(), details);
    drop(a);
    changed();
}

/// A CSS colour or `[r, g, b, a]` as RGBA.
fn color(v: &Value) -> Option<[u8; 4]> {
    if let Some(a) = v.as_array() {
        let c: Vec<u8> = a.iter().filter_map(|x| x.as_u64().and_then(|x| u8::try_from(x).ok())).collect();
        return (c.len() == 4).then(|| [c[0], c[1], c[2], c[3]]);
    }
    let s = v.as_str()?.trim();
    let hex = s.strip_prefix('#')?;
    let n = |i: usize, w: usize| u8::from_str_radix(&hex[i..i + w], 16).ok();
    match hex.len() {
        3 => Some([n(0, 1)? * 17, n(1, 1)? * 17, n(2, 1)? * 17, 255]),
        6 => Some([n(0, 2)?, n(2, 2)?, n(4, 2)?, 255]),
        8 => Some([n(0, 2)?, n(2, 2)?, n(4, 2)?, n(6, 2)?]),
        _ => None,
    }
}

/// The user clicked extension `id`'s toolbar button, with no popup to
/// open: `chrome.action.onClicked` in its worker.
pub fn action_clicked(id: &str, tab_id: u64) {
    if let Some(t) = tab(tab_id, id) {
        event_to_extension(id, "action.onClicked", &json!([t]), false);
    }
}

/// Uncaught errors by extension, newest last, for its card.
static ERRORS: Mutex<Option<HashMap<String, Vec<String>>>> = Mutex::new(None);

/// Records an uncaught error in extension `id`'s scripts.
pub fn record_error(id: &str, message: &str) {
    let mut e = lock(&ERRORS);
    let list = e.get_or_insert_with(HashMap::new).entry(id.to_owned()).or_default();
    list.push(message.to_owned());
    if list.len() > 100 {
        list.remove(0);
    }
    drop(e);
    changed();
}

/// Extension `id`'s errors.
#[must_use]
pub fn errors(id: &str) -> Vec<String> {
    lock(&ERRORS).as_ref().and_then(|m| m.get(id).cloned()).unwrap_or_default()
}

/// Clears extension `id`'s errors.
pub fn clear_errors(id: &str) {
    if let Some(m) = lock(&ERRORS).as_mut() {
        m.remove(id);
    }
    changed();
}

/// A running background worker.
struct Background {
    ctx: u64,
    stop: Arc<AtomicBool>,
    thread: std::thread::Thread,
    /// When it last had an event, a message or a call of its own.
    active: Arc<Mutex<std::time::Instant>>,
}

static BACKGROUNDS: Mutex<Option<HashMap<String, Background>>> = Mutex::new(None);

/// Workers stopped for being idle, started again by the next event they
/// listen to.
static STOPPED: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);

/// The events each extension's worker has listeners for (Chrome's lazy
/// listeners): what wakes it once stopped.
static LISTENING: Mutex<Option<HashMap<String, std::collections::HashSet<String>>>> = Mutex::new(None);

/// Messages sent to a context and not yet answered: `(port, since)` by
/// context. A worker with one keeps running (Chrome: up to five minutes).
type Awaiting = HashMap<u64, Vec<(u64, std::time::Instant)>>;
static AWAITING: Mutex<Option<Awaiting>> = Mutex::new(None);

/// How long a worker may be idle before it is stopped, in ms (Chrome's
/// 30 s).
static IDLE_MS: AtomicU64 = AtomicU64::new(30_000);

/// The longest an unanswered message keeps a worker running (Chrome's
/// five minutes for one event).
const EVENT_LIMIT: Duration = Duration::from_secs(300);

/// Sets how long a background worker may be idle before it is stopped
/// (30 s, as Chrome; tests shorten it).
pub fn set_worker_idle_timeout(idle: Duration) {
    IDLE_MS.store(u64::try_from(idle.as_millis()).unwrap_or(u64::MAX), Ordering::Relaxed);
}

fn idle_timeout() -> Duration {
    Duration::from_millis(IDLE_MS.load(Ordering::Relaxed))
}

/// Context `ctx` had something to do: if it is a worker, its idle time
/// starts again.
fn touch(ctx: u64) {
    if let Some(b) = lock(&BACKGROUNDS).as_ref().and_then(|m| m.values().find(|b| b.ctx == ctx)) {
        *lock(&b.active) = std::time::Instant::now();
    }
}

/// Wakes the thread running the worker that is context `ctx`, if it is
/// one, to take the mail just sent to it.
pub(crate) fn wake(ctx: u64) {
    let thread = lock(&BACKGROUNDS).as_ref().and_then(|m| m.values().find(|b| b.ctx == ctx).map(|b| b.thread.clone()));
    if let Some(t) = thread {
        t.unpark();
    }
}

/// Starts extension `ext`'s worker again if it was stopped for being idle
/// and listens to `event`, before the event is sent.
fn revive(ext: &str, event: &str) {
    if !lock(&STOPPED).as_ref().is_some_and(|s| s.contains(ext)) {
        return;
    }
    let listens = lock(&LISTENING).as_ref().and_then(|l| l.get(ext)).is_some_and(|l| {
        l.contains(event) || (event == "storage.onChanged" && l.iter().any(|e| e.starts_with("storage.")))
    });
    if listens {
        start_worker(ext, None);
    }
}

/// Whether the worker that is context `ctx` is idle: nothing for the idle
/// timeout, no mail waiting, no message it has yet to answer.
fn idle(ctx: u64, active: &Mutex<std::time::Instant>) -> bool {
    let answering = lock(&AWAITING).as_ref().and_then(|a| a.get(&ctx)).is_some_and(|w| w.iter().any(|(_, since)| since.elapsed() < EVENT_LIMIT));
    lock(active).elapsed() >= idle_timeout() && !answering && !mail::has_mail(ctx)
}

/// Starts extension `id`'s background service worker, if it has one, and
/// keeps it running until [`stop_background`]. `installed` is
/// `runtime.onInstalled`'s reason (`install`, `update`), when it fires.
/// As in Chrome, a worker idle for 30 s stops; the next event it listens
/// to starts it again.
pub fn start_background(id: &str, installed: Option<&str>) {
    stop_background(id);
    start_worker(id, installed);
}

fn start_worker(id: &str, installed: Option<&str>) {
    if let Some(s) = lock(&STOPPED).as_mut() {
        s.remove(id);
    }
    let Some(ext) = extensions::enabled(id) else { return };
    let Some(url) = ext.background.as_deref().and_then(|p| ext.url(p)) else {
        return;
    };
    let module = ext.background_module;
    let ctx = mail::new_context();
    // Known now, so what is sent to it while it starts reaches it.
    contexts(|m| m.insert(ctx, Context { kind: Kind::Background, url: Some(url.clone()), ext: Some(id.to_owned()), ..Context::default() }));
    let stop = Arc::new(AtomicBool::new(false));
    let active = Arc::new(Mutex::new(std::time::Instant::now()));
    let first = installed.map(|reason| json!({"t": "event", "name": "runtime.onInstalled", "args": [{"reason": reason}]}));
    let (stop2, id2, active2) = (Arc::clone(&stop), id.to_owned(), Arc::clone(&active));
    let spawned = std::thread::Builder::new().name(format!("extension-{id}")).spawn(move || {
        set_thread_tab(None);
        let echo = std::env::var("CHROMINOS_JS_LOG").map_or(true, |v| v != "0");
        let mut worker = crate::worker::WorkerHandle::spawn(0, ctx, url, None, String::new(), module, None, echo, (Duration::from_secs(600), Duration::from_secs(24 * 3600)));
        if let Some(m) = first {
            post(ctx, &m);
        }
        let mut stopped_idle = false;
        while !stop2.load(Ordering::Relaxed) && !worker.ended() {
            let next = worker.pump(true).unwrap_or(Duration::from_millis(500));
            if idle(ctx, &active2) {
                stopped_idle = true;
                break;
            }
            let check = idle_timeout().saturating_sub(lock(&active2).elapsed()).max(Duration::from_millis(10));
            std::thread::park_timeout(next.min(check).min(Duration::from_millis(500)));
        }
        drop(worker);
        if stopped_idle {
            stopped(&id2, ctx);
        }
    });
    if let Ok(handle) = spawned {
        lock(&BACKGROUNDS).get_or_insert_with(HashMap::new).insert(id.to_owned(), Background { ctx, stop, thread: handle.thread().clone(), active });
        changed();
    }
}

/// Extension `id`'s worker (context `ctx`) stopped for being idle: its
/// ports disconnect, and it waits for its next event.
fn stopped(id: &str, ctx: u64) {
    let mut b = lock(&BACKGROUNDS);
    if let Some(m) = b.as_mut()
        && m.get(id).is_some_and(|w| w.ctx == ctx)
    {
        m.remove(id);
        lock(&STOPPED).get_or_insert_with(std::collections::HashSet::new).insert(id.to_owned());
    }
    drop(b);
    mail::end_context(ctx);
    changed();
}

/// Stops extension `id`'s background worker (it was turned off or
/// removed): it does not start again until [`start_background`].
pub fn stop_background(id: &str) {
    if let Some(s) = lock(&STOPPED).as_mut() {
        s.remove(id);
    }
    if let Some(l) = lock(&LISTENING).as_mut() {
        l.remove(id);
    }
    let bg = lock(&BACKGROUNDS).as_mut().and_then(|m| m.remove(id));
    if let Some(bg) = bg {
        bg.stop.store(true, Ordering::Relaxed);
        bg.thread.unpark();
        mail::end_context(bg.ctx);
    }
}

/// Whether extension `id`'s background worker is running.
#[must_use]
pub fn background_running(id: &str) -> bool {
    lock(&BACKGROUNDS).as_ref().is_some_and(|m| m.contains_key(id))
}

/// The page contexts showing tab `tab` (its top document first) where
/// extension `ext` may act.
fn tab_contexts(tab: u64, all_frames: bool) -> Vec<u64> {
    let mut v: Vec<(bool, u64)> = contexts(|m| m.iter().filter(|(_, c)| c.kind == Kind::Page && c.tab == Some(tab) && (all_frames || !c.framed)).map(|(&ctx, c)| (c.framed, ctx)).collect());
    v.sort_unstable();
    v.into_iter().map(|(_, c)| c).collect()
}

/// The `documentId` extensions see for the document that is context `c`.
fn document_id(c: &Context) -> String {
    format!("{:032X}", c.url.as_ref().map_or(0, |u| u.as_str().len()))
}

/// The sender object a message from context `c` carries.
fn sender_of(c: &Context, ext: &str, world: bool) -> Value {
    let mut s = json!({"id": ext});
    if let Some(u) = &c.url {
        s["url"] = json!(u.as_str());
        s["origin"] = json!(match u.scheme() {
            "file" => "file://".to_owned(),
            "chrome-extension" => format!("chrome-extension://{}", u.host_str().unwrap_or_default()),
            _ => u.origin().ascii_serialization(),
        });
    }
    if world {
        if let Some(t) = c.tab.and_then(|t| tab(t, ext)) {
            s["tab"] = t;
        }
        s["frameId"] = json!(if c.framed { 1 } else { 0 });
        s["documentLifecycle"] = json!("active");
        s["documentId"] = json!(document_id(c));
    }
    s
}

/// A `chrome.*` call from context `ctx`: `name` with its JSON arguments.
/// Calls answered later take `args.req`; their answer arrives as mail.
pub(crate) fn call(ctx: u64, name: &str, args: &Value) -> Value {
    let Some(c) = contexts(|m| m.get(&ctx).cloned()) else { return Value::Null };
    touch(ctx);
    if name == "info" {
        return match (&c.ext, c.kind) {
            (Some(id), kind) => json!({"id": id, "kind": if kind == Kind::Background { "background" } else { "page" }}),
            _ => Value::Null,
        };
    }
    // The extension this call is from: the context's, or one with a world
    // here.
    let id = args["ext"].as_str().unwrap_or_default();
    let world = c.ext.as_deref() != Some(id);
    if world && !c.worlds.iter().any(|w| w == id) {
        return Value::Null;
    }
    let Some(ext) = extensions::enabled(id) else { return Value::Null };
    let req = args["req"].as_u64().unwrap_or(0);
    match name {
        "manifest" => ext.manifest.clone(),
        "storage.get" => storage_get(id, args["area"].as_str().unwrap_or("local"), &args["keys"]),
        "storage.set" => {
            let items = args["items"].as_object().cloned().unwrap_or_default();
            storage_change(id, args["area"].as_str().unwrap_or("local"), |m| items.into_iter().map(|(k, v)| (k.clone(), m.insert(k, v))).collect());
            Value::Null
        }
        "storage.remove" => {
            let keys: Vec<String> = match &args["keys"] {
                Value::String(k) => vec![k.clone()],
                Value::Array(a) => a.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
                _ => Vec::new(),
            };
            storage_change(id, args["area"].as_str().unwrap_or("local"), |m| keys.into_iter().map(|k| (k.clone(), m.remove(&k))).collect());
            Value::Null
        }
        "storage.clear" => {
            storage_change(id, args["area"].as_str().unwrap_or("local"), |m| std::mem::take(m).into_iter().map(|(k, v)| (k, Some(v))).collect());
            Value::Null
        }
        "storage.getBytesInUse" => {
            let all = storage_get(id, args["area"].as_str().unwrap_or("local"), &args["keys"]);
            json!(all.as_object().map_or(0, |m| m.iter().map(|(k, v)| k.len() + v.to_string().len()).sum::<usize>()))
        }
        "runtime.sendMessage" => {
            revive(id, "runtime.onMessage");
            // To the extension's worker and pages, not to content scripts
            // and not back to the sender.
            let targets: Vec<(u64, Option<String>)> = contexts(|m| m.iter().filter(|(k, x)| **k != ctx && x.ext.as_deref() == Some(id)).map(|(&k, _)| (k, None)).collect());
            send_message(ctx, req, targets, &args["message"], &sender_of(&c, id, world));
            Value::Null
        }
        "tabs.sendMessage" => {
            let tab = args["tabId"].as_u64().unwrap_or(u64::MAX);
            let frames = contexts(|m| {
                m.iter()
                    .filter(|(_, x)| x.kind == Kind::Page && x.tab == Some(tab) && x.worlds.iter().any(|w| w == id))
                    .filter(|(_, x)| args["frameId"].as_u64().is_none_or(|f| (f == 0) != x.framed))
                    .map(|(&k, _)| (k, Some(id.to_owned())))
                    .collect()
            });
            send_message(ctx, req, frames, &args["message"], &sender_of(&c, id, world));
            Value::Null
        }
        "respond" => {
            if let (Some(a), Some(port)) = (lock(&AWAITING).as_mut().and_then(|a| a.get_mut(&ctx)), args["port"].as_u64()) {
                a.retain(|(p, _)| *p != port);
            }
            respond(args);
            Value::Null
        }
        "listen" => {
            if c.kind == Kind::Background {
                let event = args["event"].as_str().unwrap_or_default().to_owned();
                lock(&LISTENING).get_or_insert_with(HashMap::new).entry(id.to_owned()).or_default().insert(event);
            }
            Value::Null
        }
        "runtime.connect" => {
            revive(id, "runtime.onConnect");
            // Another extension's `onConnectExternal` is not offered: no one
            // receives.
            let targets: Vec<End> = if args["target"].as_str().is_none_or(|t| t == id) {
                contexts(|m| m.iter().filter(|(k, x)| **k != ctx && x.ext.as_deref() == Some(id)).map(|(&k, _)| (k, None)).collect())
            } else {
                Vec::new()
            };
            json!(open_channel((ctx, world.then(|| id.to_owned())), targets, args["name"].as_str().unwrap_or_default(), &sender_of(&c, id, world)))
        }
        "tabs.connect" => {
            let tab = args["tabId"].as_u64().unwrap_or(u64::MAX);
            let doc = args["documentId"].as_str();
            let frames: Vec<End> = contexts(|m| {
                m.iter()
                    .filter(|(_, x)| x.kind == Kind::Page && x.tab == Some(tab) && x.worlds.iter().any(|w| w == id))
                    .filter(|(_, x)| args["frameId"].as_u64().is_none_or(|f| (f == 0) != x.framed))
                    .filter(|(_, x)| doc.is_none_or(|d| d == document_id(x)))
                    .map(|(&k, _)| (k, Some(id.to_owned())))
                    .collect()
            });
            json!(open_channel((ctx, world.then(|| id.to_owned())), frames, args["name"].as_str().unwrap_or_default(), &sender_of(&c, id, world)))
        }
        "port.accept" | "port.post" | "port.close" => {
            let (port, end) = (args["port"].as_u64().unwrap_or(0), (ctx, world.then(|| id.to_owned())));
            match name {
                "port.accept" => accept_channel(port, &end, args["took"].as_bool() == Some(true)),
                "port.post" => post_on_channel(port, &end, &args["msg"]),
                _ => close_channel(port, &end),
            }
            Value::Null
        }
        "error" => {
            record_error(id, args["message"].as_str().unwrap_or_default());
            Value::Null
        }
        "tabs.query" => {
            let q = &args["query"];
            Value::Array(lock(&TABS).iter().filter(|t| tab_matches(t, q, &ext)).map(|t| tab_json(t, Some(&ext))).collect())
        }
        "tabs.get" => args["tabId"].as_u64().and_then(|t| tab(t, id)).unwrap_or(Value::Null),
        "tabs.getCurrent" => c.tab.filter(|_| !world).and_then(|t| tab(t, id)).unwrap_or(Value::Null),
        "tabs.create" | "tabs.update" | "tabs.remove" | "tabs.reload" => {
            let Some(browser) = BROWSER.get() else {
                reply(ctx, req, Err("No browser".into()));
                return Value::Null;
            };
            let mut a = args.clone();
            // Relative URLs are the extension's.
            if let Some(u) = a["props"]["url"].as_str()
                && Url::parse(u).is_err()
                    && let Some(abs) = ext.url(u) {
                        a["props"]["url"] = json!(abs.as_str());
                    }
            let ext_id = id.to_owned();
            browser(BrowserRequest { ext: id.to_owned(), op: name["tabs.".len()..].to_owned(), args: a, done: Box::new(move |r| reply(ctx, req, r.map(|v| v.as_u64().and_then(|t| tab(t, &ext_id)).unwrap_or(v)))) });
            Value::Null
        }
        "action.setBadgeText" => {
            set_action(id, args, |s, d| s.text = d["text"].as_str().map(str::to_owned));
            Value::Null
        }
        "action.setBadgeBackgroundColor" => {
            set_action(id, args, |s, d| s.color = color(&d["color"]));
            Value::Null
        }
        "action.setTitle" => {
            set_action(id, args, |s, d| s.title = d["title"].as_str().map(str::to_owned));
            Value::Null
        }
        "action.setPopup" => {
            set_action(id, args, |s, d| s.popup = d["popup"].as_str().map(str::to_owned));
            Value::Null
        }
        "action.get" => {
            let s = action_state(id, args["tabId"].as_u64());
            json!({"text": s.badge_text, "color": s.badge_color, "title": s.title, "popup": s.popup.and_then(|p| ext.url(&p)).map_or(String::new(), |u| u.to_string())})
        }
        "scripting.executeScript" | "scripting.insertCSS" | "scripting.removeCSS" => {
            let target = &args["target"];
            let Some(tab) = target["tabId"].as_u64() else {
                reply(ctx, req, Err("No tab with id: undefined.".into()));
                return Value::Null;
            };
            let frames = tab_contexts(tab, target["allFrames"].as_bool() == Some(true));
            if frames.is_empty() {
                reply(ctx, req, Err(format!("No tab with id: {tab}.")));
                return Value::Null;
            }
            let read = |list: &Value| -> Result<Vec<(String, String)>, String> {
                list.as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|f| ext.file(f).and_then(|p| std::fs::read_to_string(p).ok()).map(|s| (ext.url(f).map_or_else(String::new, |u| u.to_string()), s)).ok_or_else(|| format!("Could not load file: '{f}'.")))
                    .collect()
            };
            let files = match read(&args["files"]) {
                Ok(f) => f,
                Err(e) => {
                    reply(ctx, req, Err(e));
                    return Value::Null;
                }
            };
            let port = NEXT_PORT.fetch_add(1, Ordering::Relaxed);
            let gather = (name == "scripting.executeScript").then(Vec::new);
            lock(&PENDING).get_or_insert_with(HashMap::new).insert(port, Pending { sender: ctx, req, outstanding: frames.len(), listener: true, gather });
            for f in frames {
                add_world(f, id);
                let mut m = json!({"t": if name == "scripting.executeScript" { "exec" } else { "css" }, "world": id, "port": port, "files": files, "func": args["func"], "args": args["args"], "css": args["css"]});
                if name == "scripting.removeCSS" {
                    m["remove"] = json!(true);
                }
                post(f, &m);
            }
            Value::Null
        }
        // Chrome 127+: opens the popup as a click on the button would.
        "action.openPopup" => {
            let tab = lock(&TABS).iter().find(|t| t.active).map(|t| t.id);
            match (BROWSER.get(), action_state(id, tab).popup) {
                (Some(browser), Some(_)) => browser(BrowserRequest { ext: id.to_owned(), op: "openPopup".into(), args: json!({}), done: Box::new(move |r| reply(ctx, req, r.map(|_| Value::Null))) }),
                (None, _) => reply(ctx, req, Err("Could not find an active browser window.".into())),
                (_, None) => reply(ctx, req, Err("Extension does not have a popup on the active tab.".into())),
            }
            Value::Null
        }
        "windows.get" | "windows.getCurrent" | "windows.getLastFocused" => {
            let w = if name == "windows.get" { args["windowId"].as_i64().and_then(window_by_id) } else { current_window() };
            w.map_or(Value::Null, |w| window_json(&w, args["populate"] == true, Some(&ext)))
        }
        "windows.getAll" => {
            let normal = args["windowTypes"].as_array().is_none_or(|t| t.iter().any(|t| t == "normal"));
            Value::Array(current_window().filter(|_| normal).map(|w| window_json(&w, args["populate"] == true, Some(&ext))).into_iter().collect())
        }
        "windows.create" => {
            let props = &args["props"];
            // Chrominos has one window: the new window's tabs open in it.
            let urls: Vec<Value> = match &props["url"] {
                Value::String(u) => vec![json!(u)],
                Value::Array(a) => a.clone(),
                _ => vec![Value::Null],
            };
            let reqs = if props["tabId"].is_u64() {
                std::iter::once(("update", json!({"tabId": props["tabId"], "props": {"active": true}}))).collect()
            } else {
                urls.into_iter()
                    .map(|u| u.as_str().filter(|u| Url::parse(u).is_err()).and_then(|u| ext.url(u)).map_or(u, |abs| json!(abs.as_str())))
                    .map(|u| ("create", json!({"props": {"url": u, "active": true}})))
                    .collect()
            };
            let ext_id = id.to_owned();
            open_tabs(id.to_owned(), reqs, Vec::new(), Box::new(move |r| {
                let ext = extensions::enabled(&ext_id);
                reply(ctx, req, r.and_then(|tabs| {
                    let w = current_window().ok_or_else(|| "No current window".to_owned())?;
                    let mut v = window_json(&w, false, ext.as_deref());
                    v["tabs"] = Value::Array(tabs);
                    Ok(v)
                }));
            }));
            Value::Null
        }
        "windows.update" | "windows.remove" => {
            let wid = args["windowId"].as_i64().unwrap_or(WINDOW_ID_NONE);
            let (Some(browser), Some(w)) = (BROWSER.get(), window_by_id(wid)) else {
                reply(ctx, req, Err(format!("No window with id: {wid}.")));
                return Value::Null;
            };
            let op = if name == "windows.update" { "windowUpdate" } else { "windowRemove" };
            let ext_id = id.to_owned();
            browser(BrowserRequest {
                ext: id.to_owned(),
                op: op.into(),
                args: json!({"windowId": w.id, "props": args["props"]}),
                done: Box::new(move |r| {
                    let ext = extensions::enabled(&ext_id);
                    reply(ctx, req, r.map(|_| if op == "windowUpdate" { current_window().map_or(Value::Null, |w| window_json(&w, false, ext.as_deref())) } else { Value::Null }));
                }),
            });
            Value::Null
        }
        "runtime.openOptionsPage" => {
            if let (Some(browser), Some(url)) = (BROWSER.get(), ext.options_page.as_deref().and_then(|p| ext.url(p))) {
                browser(BrowserRequest { ext: id.to_owned(), op: "create".into(), args: json!({"props": {"url": url.as_str()}}), done: Box::new(move |_| reply(ctx, req, Ok(Value::Null))) });
            } else {
                reply(ctx, req, Err("Could not create an options page.".into()));
            }
            Value::Null
        }
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Installs an extension made of `files` (with `manifest.json`).
    fn install(name: &str, files: &[(&str, &str)]) -> String {
        let dir = std::env::temp_dir().join(format!("chrominos-ext-api-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (f, text) in files {
            std::fs::write(dir.join(f), text).unwrap();
        }
        let ext = extensions::load(&dir).unwrap();
        let id = ext.id.clone();
        extensions::install(ext, true);
        id
    }

    /// Runs `html` at `url` and returns the text of `#out` once its
    /// timers have run.
    fn page(url: &str, html: &str) -> (String, chrominos_dom::Document) {
        let mut doc = chrominos_html::parse_with_scripting(html, true);
        let report = crate::run_scripts(&mut doc, Some(&Url::parse(url).unwrap()), &crate::ScriptOptions { echo_console: true, ..crate::ScriptOptions::default() });
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let out = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out")));
        (out.map(|n| doc.text_content(n)).unwrap_or_default(), doc)
    }

    /// The comparison page's results, as Chrome gave them: when each
    /// `run_at` runs, listeners shared with the page in the order they
    /// were added, each world's own globals, the injected stylesheet
    /// before the page's.
    #[test]
    fn content_scripts_run_as_in_chrome() {
        // Isolated worlds are V8 realms (ADR-0061).
        if std::env::var_os("CHROMINOS_JS_ENGINE").is_some_and(|v| v == "quickjs") {
            return;
        }
        install("timing", &[
            ("manifest.json", r#"{ "manifest_version": 3, "name": "Timing", "version": "1", "content_scripts": [
                { "matches": ["file:///chrominos-ext-timing/*"], "js": ["start.js"], "css": ["c.css"], "run_at": "document_start" },
                { "matches": ["file:///chrominos-ext-timing/*"], "js": ["end.js"], "run_at": "document_end" },
                { "matches": ["file:///chrominos-ext-timing/*"], "js": ["idle.js"] },
                { "matches": ["file:///chrominos-ext-timing/*"], "exclude_matches": ["file:///*/excluded*"], "js": ["excluded.js"] } ] }"#),
            ("start.js", r#"var order = (window.order = []); const log = (s) => { (document.documentElement.dataset.log ||= ""); document.documentElement.dataset.log += s + ","; }; log("start:" + document.readyState + ":" + !!document.head + ":" + !!document.body); document.addEventListener("DOMContentLoaded", () => log("cs-dcl")); window.addEventListener("load", () => log("cs-load")); function shared1() { return 1; } document.addEventListener("click", (e) => log("cs-click:" + e.isTrusted));"#),
            ("end.js", r#"log("end:" + document.readyState + ":" + typeof shared1 + ":" + typeof pageVar); window.expando = 5;"#),
            ("idle.js", r#"log("idle:" + document.readyState);"#),
            ("excluded.js", r#"log("excluded-ran");"#),
            ("c.css", "#t { color: rgb(255, 0, 0); } #u { color: rgb(255, 0, 0) !important; }"),
        ]);
        let html = r#"<!DOCTYPE html><title>Q</title><style>#t { color: rgb(0, 0, 255); } #u { color: rgb(0, 0, 255); }</style>
<script>var pageVar = 1; const plog = (s) => { document.documentElement.dataset.log = (document.documentElement.dataset.log || '') + s + ','; }; plog('page-inline'); document.addEventListener('DOMContentLoaded', () => plog('page-dcl')); addEventListener('load', () => plog('page-load'));</script>
<p id=t>T</p><p id=u>U</p><p id=out></p>
<script>setTimeout(() => { document.body.click(); document.getElementById('out').textContent = [document.documentElement.dataset.log, typeof window.expando, typeof window.order, typeof chrome.runtime, document.styleSheets.length, document.querySelectorAll('style').length].join(' | '); }, 100);</script>"#;
        let (out, doc) = page("file:///chrominos-ext-timing/q.html", html);
        // Chrome's, with the fourth entry's script after the idle one.
        assert_eq!(out, "start:loading:false:false,page-inline,cs-dcl,page-dcl,end:interactive:function:undefined,idle:interactive,excluded-ran,cs-load,page-load,cs-click:false, | undefined | undefined | undefined | 1 | 1");
        assert_eq!(doc.injected_sheets, ["#t { color: rgb(255, 0, 0); } #u { color: rgb(255, 0, 0) !important; }"]);
        let (out, _) = page("file:///chrominos-ext-timing/excluded.html", "<p id=out></p><script>setTimeout(() => document.getElementById('out').textContent = document.documentElement.dataset.log, 10)</script>");
        assert!(!out.contains("excluded-ran") && out.contains("idle:"), "{out}");
        let (out, _) = page("file:///elsewhere/q.html", "<p id=out></p><script>document.getElementById('out').textContent = String(document.documentElement.dataset.log)</script>");
        assert_eq!(out, "undefined");
    }

    /// Loads `html` at `url` as a live page in tab `tab` and polls it
    /// until `#out` has text (or five seconds pass).
    fn live_page(url: &str, html: &str, tab: u64) -> String {
        set_thread_tab(Some(tab));
        let mut doc = chrominos_html::parse_with_scripting(html, true);
        let opts = crate::ScriptOptions { virtual_time_ms: 0.0, echo_console: true, ..crate::ScriptOptions::default() };
        let (_, session) = crate::start_session(&mut doc, Some(&Url::parse(url).unwrap()), &opts);
        set_thread_tab(None);
        let session = session.unwrap();
        let out = |doc: &chrominos_dom::Document| {
            doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out"))).map(|n| doc.text_content(n)).unwrap_or_default()
        };
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while out(&doc).is_empty() && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
            session.poll(&mut doc);
        }
        out(&doc)
    }

    /// Messages, storage and the runtime API between a content script and
    /// its background worker, compared with Chrome's answers to the same
    /// calls.
    #[test]
    fn messages_and_storage_as_in_chrome() {
        let _serial = lock(&TAB_TESTS);
        let id = install("messages", &[
            ("manifest.json", r#"{ "manifest_version": 3, "name": "Msg", "version": "1", "permissions": ["storage", "tabs"], "background": { "service_worker": "bg.js" },
                "content_scripts": [{ "matches": ["file:///chrominos-ext-messages/*"], "js": ["cs.js"] }] }"#),
            ("bg.js", r#"let installed = 'no', changes = [];
                chrome.runtime.onInstalled.addListener((d) => { installed = d.reason; });
                chrome.storage.onChanged.addListener((c, area) => changes.push([c, area]));
                chrome.runtime.onMessage.addListener((m, sender, reply) => {
                  if (m === 'sync') reply('sync-reply');
                  else if (m === 'async') { setTimeout(() => reply('async-reply'), 50); return true; }
                  else if (m === 'late') { setTimeout(() => reply('late-reply'), 50); }
                  else if (m === 'twice') { reply(1); reply(2); }
                  else if (m === 'promise') return Promise.resolve('promise-reply');
                  else if (m === 'throw') throw new Error('boom');
                  else if (m === 'sender') reply([Object.keys(sender).sort().join(','), sender.tab.id, sender.frameId, sender.origin, sender.url, Object.keys(sender.tab).sort().join(',')].join(' '));
                  else if (m === 'state') reply([installed, JSON.stringify(changes)].join(' '));
                });"#),
            ("cs.js", r#"(async () => {
                const out = [];
                const tryMsg = async (m) => { try { out.push(m + '=' + JSON.stringify(await chrome.runtime.sendMessage(m))); } catch (e) { out.push(m + '!' + e.message); } };
                for (const m of ['sync', 'async', 'late', 'twice', 'none', 'promise', 'throw', 'sender']) await tryMsg(m);
                await new Promise((r) => chrome.runtime.sendMessage('none', (x) => { out.push('cb:' + JSON.stringify(x) + ':' + (chrome.runtime.lastError && chrome.runtime.lastError.message)); r(); }));
                await chrome.storage.local.set({ a: 1, b: { c: [1, 2] } });
                out.push('get=' + JSON.stringify(await chrome.storage.local.get(['a', 'b', 'zz'])));
                out.push('getall=' + JSON.stringify(await chrome.storage.local.get(null)));
                out.push('getdef=' + JSON.stringify(await chrome.storage.local.get({ a: 5, q: 7 })));
                await chrome.storage.local.remove('a');
                out.push('after=' + JSON.stringify(await chrome.storage.local.get()));
                await new Promise((r) => setTimeout(r, 100));
                await tryMsg('state');
                out.push('url=' + chrome.runtime.getURL('/x/y.html'));
                out.push('keys=' + Object.keys(chrome).sort().join(','));
                out.push('types=' + typeof chrome.storage.sync + typeof chrome.storage.session + typeof chrome.tabs);
                document.getElementById('out').textContent = out.join(' ;; ');
              })();"#),
        ]);
        update_tabs(vec![TabInfo { id: 7, window_id: 1, index: 0, url: "file:///chrominos-ext-messages/r.html".into(), title: "none".into(), active: true, loading: false, width: 800, height: 600, fav_icon_url: None }]);
        start_background(&id, Some("install"));
        let out = live_page("file:///chrominos-ext-messages/r.html", "<title>none</title><p id=out></p>", 7);
        stop_background(&id);
        let lines: Vec<&str> = out.split(" ;; ").collect();
        assert_eq!(
            lines,
            [
                "sync=\"sync-reply\"",
                "async=\"async-reply\"",
                "late=undefined",
                "twice=1",
                "none=undefined",
                "promise=\"promise-reply\"",
                "throw!boom",
                "sender=\"documentId,documentLifecycle,frameId,id,origin,tab,url 7 0 file:// file:///chrominos-ext-messages/r.html active,audible,autoDiscardable,discarded,frozen,groupId,height,highlighted,id,incognito,index,lastAccessed,mutedInfo,pinned,selected,splitViewId,status,title,url,width,windowId\"",
                "cb:undefined:The message port closed before a response was received.",
                "get={\"a\":1,\"b\":{\"c\":[1,2]}}",
                "getall={\"a\":1,\"b\":{\"c\":[1,2]}}",
                "getdef={\"a\":1,\"q\":7}",
                "after={\"b\":{\"c\":[1,2]}}",
                "state=\"install [[{\\\"a\\\":{\\\"newValue\\\":1},\\\"b\\\":{\\\"newValue\\\":{\\\"c\\\":[1,2]}}},\\\"local\\\"],[{\\\"a\\\":{\\\"oldValue\\\":1}},\\\"local\\\"]]\"",
                &format!("url=chrome-extension://{id}/x/y.html"),
                "keys=csi,dom,extension,i18n,loadTimes,runtime,storage",
                "types=objectobjectundefined",
            ]
        );
        // No worker: nobody receives.
        let id2 = install("nobg", &[
            ("manifest.json", r#"{ "manifest_version": 3, "name": "NoBg", "version": "1", "content_scripts": [{ "matches": ["file:///chrominos-ext-nobg/*"], "js": ["cs.js"] }] }"#),
            ("cs.js", "chrome.runtime.sendMessage('x').then((r) => document.getElementById('out').textContent = 'ok:' + r, (e) => document.getElementById('out').textContent = 'err:' + e.message);"),
        ]);
        assert_eq!(live_page("file:///chrominos-ext-nobg/r.html", "<p id=out></p>", 8), "err:Could not establish connection. Receiving end does not exist.");
        extensions::uninstall(&id2);
        extensions::uninstall(&id);
    }

    /// The ports comparison extension (`tests/extensions/ports`).
    fn install_ports() -> String {
        install("ports", &[
            ("manifest.json", include_str!("../tests/extensions/ports/manifest.json")),
            ("bg.js", include_str!("../tests/extensions/ports/bg.js")),
            ("cs.js", include_str!("../tests/extensions/ports/cs.js")),
            ("ep.js", include_str!("../tests/extensions/ports/ep.js")),
        ])
    }

    fn tab_info(id: u64, url: &str) -> TabInfo {
        TabInfo { id, window_id: 1, index: 0, url: url.into(), title: "P".into(), active: true, loading: false, width: 800, height: 600, fav_icon_url: None }
    }

    /// `runtime.connect`, `tabs.connect` and their ports, case for case
    /// as Chrome answered them (`expected*.txt`, recorded with the same
    /// extension in Chrome).
    #[test]
    fn ports_as_in_chrome() {
        let _serial = lock(&TAB_TESTS);
        let id = install_ports();
        let url = "file:///chrominos-ext-ports/portpage/p.html";
        update_tabs(vec![tab_info(31, url)]);
        start_background(&id, None);
        let out = live_page(url, "<title>P</title><pre id=out></pre>", 31);
        assert_eq!(out.lines().collect::<Vec<_>>(), include_str!("../tests/extensions/ports/expected.txt").lines().collect::<Vec<_>>());

        // Two receivers: the worker and an extension page.
        let ep = format!("chrome-extension://{id}/ep.html");
        let page = std::thread::spawn(move || live_page(&ep, &format!("<title>EP</title><script>{}</script>", include_str!("../tests/extensions/ports/ep.js")), 0));
        std::thread::sleep(Duration::from_millis(500));
        let out = live_page(&format!("{url}?2#multi"), "<title>P</title><pre id=out></pre>", 31);
        assert_eq!(out.lines().collect::<Vec<_>>(), include_str!("../tests/extensions/ports/expected-multi.txt").lines().collect::<Vec<_>>());
        let _ = page.join();
        stop_background(&id);
        extensions::uninstall(&id);
    }

    /// A port into a tab that closes: the opener hears that the receiving
    /// end is gone.
    #[test]
    fn port_into_closed_tab_as_in_chrome() {
        let _serial = lock(&TAB_TESTS);
        let id = install_ports();
        let url = "file:///chrominos-ext-ports/portpage/p.html#close";
        update_tabs(vec![tab_info(32, url)]);
        start_background(&id, None);
        set_thread_tab(Some(32));
        let mut doc = chrominos_html::parse_with_scripting("<p id=stage></p><pre id=out></pre>", true);
        let opts = crate::ScriptOptions { virtual_time_ms: 0.0, echo_console: true, ..crate::ScriptOptions::default() };
        let (_, session) = crate::start_session(&mut doc, Some(&Url::parse(url).unwrap()), &opts);
        set_thread_tab(None);
        let session = session.unwrap();
        let text = |doc: &chrominos_dom::Document, id: &str| {
            doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some(id))).map(|n| doc.text_content(n)).unwrap_or_default()
        };
        let end = std::time::Instant::now() + Duration::from_secs(10);
        let mut closed = false;
        while text(&doc, "out").is_empty() && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
            session.poll(&mut doc);
            if !closed && text(&doc, "stage") == "armed" {
                closed = true;
                update_tabs(Vec::new());
            }
        }
        assert_eq!(text(&doc, "out"), include_str!("../tests/extensions/ports/expected-close.txt").trim_end());
        stop_background(&id);
        extensions::uninstall(&id);
    }

    /// A browser of one window for `chrome.tabs` and `chrome.windows`,
    /// as the shell answers them.
    fn fake_browser() {
        set_browser(|r| {
            let result = match r.op.as_str() {
                "create" => {
                    let url = r.args["props"]["url"].as_str().unwrap_or("chrome://newtab/").to_owned();
                    let mut tabs = lock(&TABS).clone();
                    let id = 100 + tabs.iter().map(|t| t.id).max().unwrap_or(0);
                    tabs.iter_mut().for_each(|t| t.active = false);
                    tabs.push(TabInfo { id, index: tabs.len(), url: url.clone(), active: true, ..tab_info(id, &url) });
                    update_tabs(tabs);
                    let mut t = tab(id, &r.ext).unwrap_or_default();
                    t["pendingUrl"] = json!(url);
                    t["status"] = json!("loading");
                    t["url"] = json!("");
                    Ok(t)
                }
                "remove" => {
                    let ids: Vec<u64> = r.args["tabIds"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
                    let mut tabs = lock(&TABS).clone();
                    tabs.retain(|t| !ids.contains(&t.id));
                    update_tabs(tabs);
                    Ok(Value::Null)
                }
                "update" => Ok(r.args["tabId"].clone()),
                "windowUpdate" => {
                    if r.args["props"]["focused"] == true {
                        update_window(WindowInfo { focused: true, ..current_window().unwrap_or_else(|| unreachable!()) });
                    }
                    Ok(Value::Null)
                }
                _ => Ok(Value::Null),
            };
            (r.done)(result);
        });
    }

    /// `chrome.windows`, case for case as Chrome answered them
    /// (`tests/extensions/windows/expected.txt`), but for what a browser
    /// of one window does differently: `windows.create` opens its tabs in
    /// that window, so no window is created or removed.
    #[test]
    fn windows_as_in_chrome() {
        let _serial = lock(&TAB_TESTS);
        fake_browser();
        let id = install("windows", &[
            ("manifest.json", include_str!("../tests/extensions/windows/manifest.json")),
            ("bg.js", include_str!("../tests/extensions/windows/bg.js")),
        ]);
        update_tabs(vec![tab_info(41, "file:///chrominos-ext-windows/w.html")]);
        let window = WindowInfo { id: 1, left: 0, top: 0, width: 1200, height: 860, focused: true, state: "normal".into() };
        update_window(window.clone());
        start_background(&id, None);
        let page = std::thread::spawn({
            let id = id.clone();
            move || {
                live_page(&format!("chrome-extension://{id}/run.html"), "<p id=stage></p><pre id=out></pre><script>chrome.runtime.sendMessage('run').then(async (r) => { document.getElementById('stage').textContent = 'ran'; let e = ''; while (!e.includes('focus')) { await new Promise((ok) => setTimeout(ok, 20)); e = await chrome.runtime.sendMessage('events'); } document.getElementById('out').textContent = r + '\\nfocus-events=' + e; });</script>", 0)
            }
        });
        // Once the cases have run, the window loses the focus.
        std::thread::sleep(Duration::from_millis(1500));
        update_window(WindowInfo { focused: false, ..window });
        let out = page.join().unwrap_or_default();
        let one_window = [
            ("create keys=", "create keys=alwaysOnTop,focused,height,id,incognito,left,state,tabs,top,type,width tabs=1 tabWindow=true type=normal new=false pendingUrl=about:blank#w active=true index=1"),
            ("after-create ", "after-create all=1 events="),
            ("after-remove ", "after-remove all=1 events="),
            ("remove-again", "remove-again=undefined"),
        ];
        let mut expected: Vec<String> = include_str!("../tests/extensions/windows/expected.txt")
            .lines()
            .map(|l| one_window.iter().find(|(p, _)| l.starts_with(p)).map_or(l, |(_, ours)| ours).to_owned())
            .collect();
        expected.push("focus-events=focus:none".into());
        assert_eq!(out.lines().collect::<Vec<_>>(), expected);
        stop_background(&id);
        extensions::uninstall(&id);
        *lock(&WINDOW) = None;
    }

    /// The worker stops when idle and starts again for its next event, as
    /// Chrome's (`tests/extensions/lifetime/expected.txt`, recorded with
    /// Chrome's 30 s; here the idle time is 400 ms): a port held without
    /// messages does not keep it, an unanswered message or a port in use
    /// does.
    #[test]
    fn worker_stops_when_idle_as_in_chrome() {
        let _serial = lock(&TAB_TESTS);
        set_worker_idle_timeout(Duration::from_millis(400));
        let id = install("lifetime", &[
            ("manifest.json", include_str!("../tests/extensions/lifetime/manifest.json")),
            ("bg.js", include_str!("../tests/extensions/lifetime/bg.js")),
        ]);
        start_background(&id, None);
        assert!(background_running(&id));
        let html = format!(
            "<pre id=out></pre><script>{}</script><script>lifetime(400).then((out) => {{ document.getElementById('out').textContent = out.join('\\n'); }});</script>",
            include_str!("../tests/extensions/lifetime/page.js")
        );
        let out = live_page(&format!("chrome-extension://{id}/run.html"), &html, 0);
        assert_eq!(out.lines().collect::<Vec<_>>(), include_str!("../tests/extensions/lifetime/expected.txt").lines().collect::<Vec<_>>());
        // Left alone, it stops; its extension card says so.
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while background_running(&id) && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!background_running(&id));
        stop_background(&id);
        set_worker_idle_timeout(Duration::from_secs(30));
        extensions::uninstall(&id);
    }

    /// Tests that set the tab list (and share the ports extension) take
    /// turns.
    static TAB_TESTS: Mutex<()> = Mutex::new(());

    #[test]
    fn badge_colours_read_as_chromes() {
        assert_eq!(color(&json!("#f00")), Some([255, 0, 0, 255]));
        assert_eq!(color(&json!("#4688F1")), Some([0x46, 0x88, 0xf1, 255]));
        assert_eq!(color(&json!([1, 2, 3, 4])), Some([1, 2, 3, 4]));
        assert_eq!(color(&json!("red")), None);
    }
}
