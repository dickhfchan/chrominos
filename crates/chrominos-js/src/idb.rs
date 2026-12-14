//! IndexedDB's backing store (ADR-0071, FR-JS-30): per origin, a set of
//! databases, each a JSON metadata record (written by the prelude: version,
//! object stores, indexes, key generators) and named tables of ordered
//! records. The prelude encodes keys so that the byte order of the encoded
//! strings is IndexedDB's key order (IndexedDB 3 §2.3 "compare two keys"),
//! which makes ranges, cursors and indexes ordered lookups here; values are
//! structured-clone records serialized by the prelude.
//!
//! The store is shared by every page and worker of an origin in the
//! process. With [`enable_indexed_db`] (the browser) each origin's
//! databases are kept in a file of the profile and written back a second
//! after they change; without it (headless renders, comparisons, tests)
//! each page and its workers have their own store in memory, so runs do
//! not depend on each other. Only `http(s)` origins are kept.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Bound;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// One database: its metadata and its tables (an object store's records,
/// an index's entries).
#[derive(Default)]
struct Database {
    meta: String,
    tables: HashMap<String, BTreeMap<String, String>>,
}

/// An origin's databases, by name.
type Databases = BTreeMap<String, Database>;

static DIR: OnceLock<PathBuf> = OnceLock::new();

fn origins() -> std::sync::MutexGuard<'static, HashMap<String, Databases>> {
    static O: OnceLock<Mutex<HashMap<String, Databases>>> = OnceLock::new();
    O.get_or_init(Mutex::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn dirty() -> std::sync::MutexGuard<'static, HashSet<String>> {
    static D: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    D.get_or_init(Mutex::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Keeps IndexedDB databases in the directory `dir` (one file per origin),
/// loading an origin's when a page first uses it and writing changes back.
/// The first call wins.
pub fn enable_indexed_db(dir: &std::path::Path) {
    if DIR.set(dir.to_owned()).is_err() {
        return;
    }
    let _ = std::fs::create_dir_all(dir);
    let _ = std::thread::Builder::new().name("indexed-db".into()).spawn(|| {
        loop {
            std::thread::sleep(Duration::from_secs(1));
            save_indexed_db();
        }
    });
}

/// Whether `origin` is kept in the profile.
fn kept(origin: &str) -> bool {
    DIR.get().is_some() && (origin.starts_with("https://") || origin.starts_with("http://"))
}

/// The store's name for `origin` as seen from the page or worker whose
/// owning page is context `page`: the origin when kept, else the page's
/// own.
pub(crate) fn namespace(origin: &str, page: u64) -> String {
    if kept(origin) { origin.to_owned() } else { format!("{origin}#{page}") }
}

/// The file `origin`'s databases are kept in.
fn file_of(origin: &str) -> Option<PathBuf> {
    let name: String = origin.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    Some(DIR.get()?.join(format!("{name}.json")))
}

/// Runs `f` on `ns`'s databases, loading them from the profile first.
fn with<R>(ns: &str, f: impl FnOnce(&mut Databases) -> R) -> R {
    let mut all = origins();
    if !all.contains_key(ns) {
        let loaded = if kept(ns) { file_of(ns).and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse(&t)).unwrap_or_default() } else { Databases::new() };
        all.insert(ns.to_owned(), loaded);
    }
    f(all.get_mut(ns).expect("inserted above"))
}

fn changed(ns: &str) {
    if kept(ns) {
        dirty().insert(ns.to_owned());
        modified().insert(ns.to_owned(), secs(std::time::SystemTime::now()));
    }
}

/// When each kept origin's databases last changed in this run (Unix
/// seconds); origins only on disk count from their file's time.
fn modified() -> std::sync::MutexGuard<'static, HashMap<String, u64>> {
    static M: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    M.get_or_init(Mutex::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn secs(t: std::time::SystemTime) -> u64 {
    t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The origins whose kept databases changed at or after `since` (Delete
/// browsing data's "site data").
#[must_use]
pub fn origins_since(since: std::time::SystemTime) -> Vec<String> {
    let Some(dir) = DIR.get() else { return Vec::new() };
    let since = secs(since);
    let mut out: Vec<String> = modified().iter().filter(|(_, t)| **t >= since).map(|(o, _)| o.clone()).collect();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let when = entry.metadata().and_then(|m| m.modified()).map_or(0, secs);
        if when < since {
            continue;
        }
        if let Some(origin) = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| v.get("origin")?.as_str().map(str::to_owned)) {
            out.push(origin);
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Deletes the kept databases of origins that changed at or after
/// `since`, files included. Pages already open keep what they hold.
pub fn delete_since(since: std::time::SystemTime) {
    delete_origins(&origins_since(since));
}

/// Writes the databases of the origins that changed to their files (also
/// at exit).
pub fn save_indexed_db() {
    let names: Vec<String> = dirty().drain().collect();
    for ns in names {
        let Some(path) = file_of(&ns) else { continue };
        let text = with(&ns, |dbs| serialise(&ns, dbs));
        // Written whole and renamed into place: a crash leaves the old file.
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &path)).is_err() {
            dirty().insert(ns);
        }
    }
}

/// Deletes every kept database of the origins in `gone` (Delete browsing
/// data), files included.
pub fn delete_origins(gone: &[String]) {
    let mut all = origins();
    for o in gone {
        all.remove(o);
        dirty().remove(o);
        modified().remove(o);
        if let Some(p) = file_of(o) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// An origin's file: `{"origin": …, "databases": {name: {meta, tables}}}`.
fn serialise(origin: &str, dbs: &Databases) -> String {
    let map: serde_json::Map<String, serde_json::Value> = dbs
        .iter()
        .map(|(name, db)| {
            let tables: serde_json::Map<String, serde_json::Value> = db
                .tables
                .iter()
                .map(|(t, rows)| (t.clone(), serde_json::Value::Array(rows.iter().map(|(k, v)| serde_json::json!([k, v])).collect())))
                .collect();
            (name.clone(), serde_json::json!({ "meta": db.meta, "tables": tables }))
        })
        .collect();
    serde_json::json!({ "origin": origin, "databases": map }).to_string()
}

fn parse(text: &str) -> Databases {
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(text) else { return Databases::new() };
    let Some(serde_json::Value::Object(map)) = v.get_mut("databases").map(serde_json::Value::take) else { return Databases::new() };
    map.into_iter()
        .map(|(name, db)| {
            let meta = db.get("meta").and_then(serde_json::Value::as_str).unwrap_or_default().to_owned();
            let tables = db
                .get("tables")
                .and_then(serde_json::Value::as_object)
                .map(|t| {
                    t.iter()
                        .map(|(name, rows)| {
                            let rows = rows
                                .as_array()
                                .map(|a| a.iter().filter_map(|r| Some((r.get(0)?.as_str()?.to_owned(), r.get(1)?.as_str()?.to_owned()))).collect())
                                .unwrap_or_default();
                            (name.clone(), rows)
                        })
                        .collect()
                })
                .unwrap_or_default();
            (name, Database { meta, tables })
        })
        .collect()
}

/// A key range of encoded keys: `None` is unbounded.
pub(crate) struct Range<'a> {
    pub lower: Option<&'a str>,
    pub upper: Option<&'a str>,
    pub lower_open: bool,
    pub upper_open: bool,
}

impl Range<'_> {
    fn bounds(&self) -> (Bound<&str>, Bound<&str>) {
        fn b(k: Option<&str>, open: bool) -> Bound<&str> {
            match k {
                None => Bound::Unbounded,
                Some(k) if open => Bound::Excluded(k),
                Some(k) => Bound::Included(k),
            }
        }
        (b(self.lower, self.lower_open), b(self.upper, self.upper_open))
    }

    /// Whether the range holds no key (BTreeMap::range panics on those).
    fn is_empty(&self) -> bool {
        match (self.lower, self.upper) {
            (Some(l), Some(u)) => l > u || (l == u && (self.lower_open || self.upper_open)),
            _ => false,
        }
    }
}

/// `[name, meta]` of each of `ns`'s databases.
pub(crate) fn databases(ns: &str) -> Vec<(String, String)> {
    with(ns, |dbs| dbs.iter().map(|(n, d)| (n.clone(), d.meta.clone())).collect())
}

pub(crate) fn meta(ns: &str, db: &str) -> Option<String> {
    with(ns, |dbs| dbs.get(db).map(|d| d.meta.clone()))
}

/// Sets a database's metadata, creating the database.
pub(crate) fn set_meta(ns: &str, db: &str, meta: &str) {
    with(ns, |dbs| dbs.entry(db.to_owned()).or_default().meta = meta.to_owned());
    changed(ns);
}

pub(crate) fn delete_database(ns: &str, db: &str) {
    with(ns, |dbs| dbs.remove(db));
    changed(ns);
}

pub(crate) fn drop_table(ns: &str, db: &str, table: &str) {
    with(ns, |dbs| dbs.get_mut(db).map(|d| d.tables.remove(table)));
    changed(ns);
}

pub(crate) fn rename_table(ns: &str, db: &str, from: &str, to: &str) {
    with(ns, |dbs| {
        if let Some(d) = dbs.get_mut(db)
            && let Some(t) = d.tables.remove(from)
        {
            d.tables.insert(to.to_owned(), t);
        }
    });
    changed(ns);
}

pub(crate) fn put(ns: &str, db: &str, table: &str, key: &str, value: &str) {
    with(ns, |dbs| dbs.entry(db.to_owned()).or_default().tables.entry(table.to_owned()).or_default().insert(key.to_owned(), value.to_owned()));
    changed(ns);
}

pub(crate) fn get(ns: &str, db: &str, table: &str, key: &str) -> Option<String> {
    with(ns, |dbs| dbs.get(db)?.tables.get(table)?.get(key).cloned())
}

/// Deletes the records in `range`; the deleted `[key, value]`s, for the
/// transaction's undo log.
pub(crate) fn delete(ns: &str, db: &str, table: &str, range: &Range<'_>) -> Vec<(String, String)> {
    if range.is_empty() {
        return Vec::new();
    }
    let gone = with(ns, |dbs| {
        let Some(t) = dbs.get_mut(db).and_then(|d| d.tables.get_mut(table)) else { return Vec::new() };
        let keys: Vec<String> = t.range::<str, _>(range.bounds()).map(|(k, _)| k.clone()).collect();
        keys.into_iter().filter_map(|k| t.remove(&k).map(|v| (k, v))).collect()
    });
    if !gone.is_empty() {
        changed(ns);
    }
    gone
}

/// Up to `limit` records of `range` (0: all), in key order or reversed.
pub(crate) fn scan(ns: &str, db: &str, table: &str, range: &Range<'_>, reverse: bool, limit: usize) -> Vec<(String, String)> {
    if range.is_empty() {
        return Vec::new();
    }
    let limit = if limit == 0 { usize::MAX } else { limit };
    with(ns, |dbs| {
        let Some(t) = dbs.get(db).and_then(|d| d.tables.get(table)) else { return Vec::new() };
        let it = t.range::<str, _>(range.bounds()).map(|(k, v)| (k.clone(), v.clone()));
        if reverse { it.rev().take(limit).collect() } else { it.take(limit).collect() }
    })
}

/// The number of records in `range`.
pub(crate) fn count(ns: &str, db: &str, table: &str, range: &Range<'_>) -> usize {
    if range.is_empty() {
        return 0;
    }
    with(ns, |dbs| dbs.get(db).and_then(|d| d.tables.get(table)).map_or(0, |t| t.range::<str, _>(range.bounds()).count()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all<'a>() -> Range<'a> {
        Range { lower: None, upper: None, lower_open: false, upper_open: false }
    }

    #[test]
    fn records_are_ordered_and_ranged() {
        let ns = namespace("https://idb.test", 1);
        for k in ["b", "a", "d", "c"] {
            put(&ns, "db", "t", k, &k.to_uppercase());
        }
        let keys = |v: Vec<(String, String)>| v.into_iter().map(|(k, _)| k).collect::<Vec<_>>().join("");
        assert_eq!(keys(scan(&ns, "db", "t", &all(), false, 0)), "abcd");
        assert_eq!(keys(scan(&ns, "db", "t", &all(), true, 2)), "dc");
        let r = Range { lower: Some("a"), upper: Some("c"), lower_open: true, upper_open: false };
        assert_eq!(keys(scan(&ns, "db", "t", &r, false, 0)), "bc");
        assert_eq!(count(&ns, "db", "t", &r), 2);
        let empty = Range { lower: Some("c"), upper: Some("a"), lower_open: false, upper_open: false };
        assert_eq!(count(&ns, "db", "t", &empty), 0);
        assert_eq!(delete(&ns, "db", "t", &r).len(), 2);
        assert_eq!(keys(scan(&ns, "db", "t", &all(), false, 0)), "ad");
    }

    #[test]
    fn databases_round_trip_through_their_file_format() {
        let mut dbs = Databases::new();
        let mut d = Database { meta: "{\"version\":2}".into(), ..Default::default() };
        d.tables.entry("s".into()).or_default().insert("k".into(), "v\"x".into());
        dbs.insert("db".into(), d);
        let text = serialise("https://a.test", &dbs);
        assert!(text.contains("\"origin\":\"https://a.test\""));
        let back = parse(&text);
        assert_eq!(back["db"].meta, "{\"version\":2}");
        assert_eq!(back["db"].tables["s"]["k"], "v\"x");
    }
}
