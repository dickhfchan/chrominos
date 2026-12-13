//! `localStorage` kept between runs (HTML §12.2.3, FR-JS-24): one area per
//! origin, shared by every page of that origin in the process and written
//! to a file in the profile, as Chrome keeps it. Sites keep what they
//! learnt there (YouTube its bandwidth estimate, so a session's first video
//! starts at the quality the connection allows).
//!
//! Only `http(s)` origins are kept. Without [`enable_local_storage`]
//! (headless renders, comparisons, tests) each page's area is its own and
//! in memory, so runs do not depend on each other.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Each origin's items, in the order they were first set.
type Areas = HashMap<String, Vec<(String, String)>>;

static STORE: OnceLock<PathBuf> = OnceLock::new();
static DIRTY: AtomicBool = AtomicBool::new(false);

fn areas() -> &'static Mutex<Areas> {
    static AREAS: OnceLock<Mutex<Areas>> = OnceLock::new();
    AREAS.get_or_init(Mutex::default)
}

fn lock() -> std::sync::MutexGuard<'static, Areas> {
    areas().lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Keeps `localStorage` in the file `path` (its directory created if
/// needed): loads what it holds, and writes changes back from then on. The
/// first call wins.
pub fn enable_local_storage(path: &std::path::Path) {
    if STORE.set(path.to_owned()).is_err() {
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = std::fs::read_to_string(path) {
        *lock() = parse(&text);
    }
    let _ = std::thread::Builder::new().name("local-storage".into()).spawn(|| {
        loop {
            std::thread::sleep(Duration::from_secs(1));
            save_local_storage();
        }
    });
}

/// Writes `localStorage` to its file if it changed (also at exit).
pub fn save_local_storage() {
    let Some(path) = STORE.get() else { return };
    if !DIRTY.swap(false, Ordering::AcqRel) {
        return;
    }
    let text = serialise(&lock());
    // Written whole and renamed into place: a crash leaves the old file.
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, path)).is_err() {
        DIRTY.store(true, Ordering::Release);
    }
}

fn parse(text: &str) -> Areas {
    let Ok(serde_json::Value::Object(origins)) = serde_json::from_str(text) else { return Areas::new() };
    origins
        .into_iter()
        .map(|(origin, items)| {
            let items = items
                .as_array()
                .map(|a| a.iter().filter_map(|p| Some((p.get(0)?.as_str()?.to_owned(), p.get(1)?.as_str()?.to_owned()))).collect())
                .unwrap_or_default();
            (origin, items)
        })
        .collect()
}

fn serialise(areas: &Areas) -> String {
    let map: serde_json::Map<String, serde_json::Value> = areas
        .iter()
        .filter(|(_, items)| !items.is_empty())
        .map(|(o, items)| (o.clone(), serde_json::Value::Array(items.iter().map(|(k, v)| serde_json::json!([k, v])).collect())))
        .collect();
    serde_json::Value::Object(map).to_string()
}

/// Whether `origin`'s area is kept (the store is on, and it is a network
/// origin).
fn kept(origin: &str) -> bool {
    STORE.get().is_some() && (origin.starts_with("https://") || origin.starts_with("http://"))
}

/// `origin`'s items as JSON pairs, or `None` when its area is the page's
/// own.
pub(crate) fn load(origin: &str) -> Option<String> {
    kept(origin).then(|| {
        serde_json::Value::Array(
            lock().get(origin).map_or_else(Vec::new, |items| items.iter().map(|(k, v)| serde_json::json!([k, v])).collect()),
        )
        .to_string()
    })
}

/// Sets an item.
pub(crate) fn set(origin: &str, key: &str, value: &str) {
    if !kept(origin) {
        return;
    }
    let mut a = lock();
    let items = a.entry(origin.to_owned()).or_default();
    match items.iter_mut().find(|(k, _)| k == key) {
        Some(item) if item.1 == value => return,
        Some(item) => value.clone_into(&mut item.1),
        None => items.push((key.to_owned(), value.to_owned())),
    }
    DIRTY.store(true, Ordering::Release);
}

/// Removes an item, or all of them with `key` `None`.
pub(crate) fn remove(origin: &str, key: Option<&str>) {
    if !kept(origin) {
        return;
    }
    let mut a = lock();
    let Some(items) = a.get_mut(origin) else { return };
    let before = items.len();
    match key {
        Some(key) => items.retain(|(k, _)| k != key),
        None => items.clear(),
    }
    if items.len() != before {
        DIRTY.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_survive_a_round_trip_through_the_file_format() {
        let mut a = Areas::new();
        a.insert(
            "https://www.youtube.com".into(),
            vec![("yt-player-bandwidth".into(), "{\"data\":\"x\"}".into()), ("b".into(), "é\n".into())],
        );
        a.insert("https://empty.test".into(), Vec::new());
        let back = parse(&serialise(&a));
        assert_eq!(back.get("https://www.youtube.com"), a.get("https://www.youtube.com"));
        assert!(!back.contains_key("https://empty.test"), "empty areas are not written");
        assert!(parse("not json").is_empty());
    }
}
