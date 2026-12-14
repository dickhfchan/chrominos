//! The download manager (Chrome's `DownloadManager`, ADR-0043): each
//! download is written to `<name>.crdownload` in the downloads folder on a
//! thread of its own and renamed when complete; the list is kept in the
//! profile (`Downloads.json`; Chrome keeps it in its History database) and
//! shown by `chrominos://downloads`, which reaches it through
//! `chrominos.send('downloads.*')`.

use chrominos_net::download::{self, Incoming};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Where a download is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    InProgress,
    Complete,
    Cancelled,
    /// It failed (network or file error).
    Interrupted,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            Self::InProgress => "IN_PROGRESS",
            Self::Complete => "COMPLETE",
            Self::Cancelled => "CANCELLED",
            Self::Interrupted => "INTERRUPTED",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "COMPLETE" => Self::Complete,
            "CANCELLED" => Self::Cancelled,
            _ => Self::Interrupted, // in progress when the browser closed
        }
    }
}

#[derive(Clone, Debug)]
struct Item {
    id: u64,
    url: String,
    path: PathBuf,
    total: Option<u64>,
    received: u64,
    state: State,
    /// Milliseconds since the epoch.
    started: u64,
    /// Bytes a second, recently.
    speed: f64,
}

impl Item {
    fn file_name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id, "url": self.url, "fileName": self.file_name(), "path": self.path.to_string_lossy(),
            "total": self.total, "received": self.received, "state": self.state.name(), "started": self.started,
            "speed": self.speed, "exists": self.state != State::Complete || self.path.exists(),
        })
    }
}

#[derive(Default)]
struct Manager {
    /// Oldest first.
    items: Vec<Item>,
    next: u64,
    store: Option<PathBuf>,
    cancel: HashMap<u64, Arc<AtomicBool>>,
    waker: Option<Box<dyn Fn() + Send + Sync>>,
}

fn manager() -> std::sync::MutexGuard<'static, Manager> {
    static M: OnceLock<Mutex<Manager>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(Manager { next: 1, ..Manager::default() })).lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Starts the manager: the list kept in `store` (none in Incognito), and
/// `waker` called when a download starts, progresses or ends.
pub fn init(store: Option<PathBuf>, waker: Box<dyn Fn() + Send + Sync>) {
    let mut m = manager();
    if let Some(path) = &store
        && let Ok(text) = std::fs::read_to_string(path)
        && let Ok(Value::Array(list)) = serde_json::from_str::<Value>(&text)
    {
        for v in list {
            let id = m.next;
            m.next += 1;
            m.items.push(Item {
                id,
                url: v["url"].as_str().unwrap_or_default().to_owned(),
                path: PathBuf::from(v["path"].as_str().unwrap_or_default()),
                total: v["total"].as_u64(),
                received: v["received"].as_u64().unwrap_or(0),
                state: State::parse(v["state"].as_str().unwrap_or_default()),
                started: v["started"].as_u64().unwrap_or(0),
                speed: 0.0,
            });
        }
    }
    m.store = store;
    m.waker = Some(waker);
}

/// Writes the list to the profile (not while bytes arrive: on starts,
/// ends and removals).
fn save(m: &Manager) {
    let Some(path) = &m.store else { return };
    let list: Vec<Value> = m
        .items
        .iter()
        .map(|i| json!({"url": i.url, "path": i.path.to_string_lossy(), "total": i.total, "received": i.received, "state": i.state.name(), "started": i.started}))
        .collect();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, Value::Array(list).to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn wake(m: &Manager) {
    if let Some(w) = &m.waker {
        w();
    }
}

/// The name `incoming` would be saved under (`suggested` if it had one).
#[must_use]
pub fn name_for(incoming: &Incoming, suggested: Option<&str>) -> String {
    suggested.filter(|s| !s.trim().is_empty()).map_or_else(|| incoming.file_name(), |s| download::file_name(&incoming.url, Some(&format!("attachment; filename=\"{}\"", s.replace('"', ""))), &incoming.mime))
}

/// Downloads `incoming` (a navigation's response, or a link's with a
/// `download` attribute, named `suggested` if it had a name) into the
/// download folder (ADR-0048), or to `chosen` when the save panel asked.
pub fn start(mut incoming: Incoming, suggested: Option<&str>, chosen: Option<PathBuf>) {
    let cancel = Arc::new(AtomicBool::new(false));
    let (id, part, path) = {
        let mut m = manager();
        let path = chosen.unwrap_or_else(|| {
            let dir = crate::prefs::download_dir();
            let _ = std::fs::create_dir_all(&dir);
            download::unique_path(&dir, &name_for(&incoming, suggested))
        });
        let part = path.with_file_name(format!("{}.crdownload", path.file_name().unwrap_or_default().to_string_lossy()));
        let id = m.next;
        m.next += 1;
        m.items.push(Item { id, url: incoming.url.to_string(), path: path.clone(), total: incoming.total, received: 0, state: State::InProgress, started: now_ms(), speed: 0.0 });
        m.cancel.insert(id, Arc::clone(&cancel));
        // Reserve the name now, so another download does not take it.
        let _ = std::fs::File::create(&part);
        save(&m);
        wake(&m);
        (id, part, path)
    };
    eprintln!("[downloads] {} → {}", incoming.url, path.display());
    std::thread::Builder::new()
        .name(format!("download-{id}"))
        .spawn(move || {
            let result = write(&mut incoming, &part, id, &cancel);
            let mut m = manager();
            m.cancel.remove(&id);
            let state = match result {
                Ok(()) if std::fs::rename(&part, &path).is_ok() => State::Complete,
                Ok(()) => State::Interrupted,
                Err(cancelled) => {
                    let _ = std::fs::remove_file(&part);
                    if cancelled { State::Cancelled } else { State::Interrupted }
                }
            };
            if let Some(item) = m.items.iter_mut().find(|i| i.id == id) {
                item.state = state;
                item.speed = 0.0;
                if state == State::Complete {
                    item.total = Some(item.received);
                }
            }
            save(&m);
            wake(&m);
        })
        .ok();
}

/// A file the browser makes itself (Create QR code's Download): saved as
/// `name` (made unique) in the download folder by `write`, and listed as
/// a finished download of `url`. Where it went, if `write` succeeded.
pub fn save_generated(url: &str, name: &str, write: impl FnOnce(&std::path::Path) -> bool) -> Option<PathBuf> {
    let dir = crate::prefs::download_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = download::unique_path(&dir, name);
    if !write(&path) {
        return None;
    }
    let size = std::fs::metadata(&path).map(|m| m.len()).ok();
    let mut m = manager();
    let id = m.next;
    m.next += 1;
    m.items.push(Item { id, url: url.to_owned(), path: path.clone(), total: size, received: size.unwrap_or(0), state: State::Complete, started: now_ms(), speed: 0.0 });
    save(&m);
    wake(&m);
    Some(path)
}

/// Writes the body to `part`; `Err(true)` when cancelled, `Err(false)` on
/// a network or file error.
fn write(incoming: &mut Incoming, part: &std::path::Path, id: u64, cancel: &AtomicBool) -> Result<(), bool> {
    use std::io::Write;
    let mut file = std::fs::File::create(part).map_err(|_| false)?;
    let (mut window_start, mut window_bytes) = (Instant::now(), 0u64);
    let mut last_wake = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(true);
        }
        let Some(chunk) = incoming.next_chunk().map_err(|_| false)? else { break };
        file.write_all(&chunk).map_err(|_| false)?;
        window_bytes += chunk.len() as u64;
        let mut m = manager();
        if let Some(item) = m.items.iter_mut().find(|i| i.id == id) {
            item.received += chunk.len() as u64;
            let secs = window_start.elapsed().as_secs_f64();
            if secs >= 1.0 {
                #[allow(clippy::cast_precision_loss)]
                let rate = window_bytes as f64 / secs;
                item.speed = rate;
                (window_start, window_bytes) = (Instant::now(), 0);
            } else if item.speed == 0.0 && secs > 0.2 {
                #[allow(clippy::cast_precision_loss)]
                let rate = window_bytes as f64 / secs;
                item.speed = rate;
            }
        }
        if last_wake.elapsed().as_millis() >= 100 {
            last_wake = Instant::now();
            wake(&m);
        }
    }
    file.flush().map_err(|_| false)
}

/// The toolbar button: `None` before any download in this window, else
/// the share of what is downloading received (`None` inside when idle).
#[must_use]
pub fn button(started_here: bool) -> Option<Option<f32>> {
    if !started_here {
        return None;
    }
    let m = manager();
    let active: Vec<&Item> = m.items.iter().filter(|i| i.state == State::InProgress).collect();
    if active.is_empty() {
        return Some(None);
    }
    let total: u64 = active.iter().map(|i| i.total.unwrap_or(0)).sum();
    let received: u64 = active.iter().map(|i| i.received).sum();
    #[allow(clippy::cast_precision_loss)]
    Some(Some(if total == 0 { 0.0 } else { (received as f64 / total as f64) as f32 }))
}

/// How many downloads started at or after `since` (Delete browsing data).
fn count_since(since_ms: u64) -> usize {
    manager().items.iter().filter(|i| i.started >= since_ms && i.state != State::InProgress).count()
}

/// Forgets downloads started at or after `since` (not their files), as
/// Delete browsing data's "Download history" does.
fn delete_since(since_ms: u64) {
    let mut m = manager();
    m.items.retain(|i| i.started < since_ms || i.state == State::InProgress);
    save(&m);
}

/// `chrominos.send` messages for `chrominos://downloads` and Delete
/// browsing data's download history.
pub fn webui(name: &str, args: &Value) -> Option<Value> {
    let id = args["id"].as_u64().unwrap_or(0);
    let since = args["since"].as_u64().unwrap_or(0);
    Some(match name {
        "downloads.list" => {
            let m = manager();
            Value::Array(m.items.iter().rev().map(Item::to_json).collect())
        }
        "downloads.cancel" => {
            if let Some(c) = manager().cancel.get(&id) {
                c.store(true, Ordering::Relaxed);
            }
            json!({})
        }
        "downloads.remove" => {
            let mut m = manager();
            if let Some(c) = m.cancel.get(&id) {
                c.store(true, Ordering::Relaxed);
            }
            m.items.retain(|i| i.id != id);
            save(&m);
            wake(&m);
            json!({})
        }
        "downloads.clearAll" => {
            let mut m = manager();
            m.items.retain(|i| i.state == State::InProgress);
            save(&m);
            wake(&m);
            json!({})
        }
        "downloads.open" | "downloads.show" => {
            let path = manager().items.iter().find(|i| i.id == id && i.state == State::Complete).map(|i| i.path.clone());
            if let Some(path) = path.filter(|p| p.exists()) {
                let mut cmd = std::process::Command::new("/usr/bin/open");
                if name == "downloads.show" {
                    cmd.arg("-R"); // reveal in Finder
                }
                let _ = cmd.arg(path).spawn();
            }
            json!({})
        }
        "downloads.copyLink" => {
            let url = manager().items.iter().find(|i| i.id == id).map(|i| i.url.clone());
            if let Some(url) = url {
                let _ = arboard::Clipboard::new().and_then(|mut c| c.set_text(url));
            }
            json!({})
        }
        "browsingData.count" => {
            let mut v = chrominos_engine::webui::builtin(name, args);
            v["downloads"] = json!(count_since(since));
            v
        }
        "browsingData.delete" => {
            let v = chrominos_engine::webui::builtin(name, args);
            if args["downloads"].as_bool() == Some(true) {
                delete_since(since);
            }
            v
        }
        _ => return None,
    })
}
