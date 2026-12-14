//! Browsing history (Chrome's `HistoryService`, ADR-0044): a visit for
//! each page a tab commits, kept in the profile (`History.json`; Chrome
//! keeps an SQLite database) for 90 days, and none in Incognito. Shown by
//! `chrominos://history`, which reaches it through
//! `chrominos.send('history.*')`.

use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};
use chrominos_net::Url;

/// How long visits are kept (Chrome's `kExpireDaysThreshold`).
const KEEP_DAYS: u64 = 90;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Debug)]
struct Visit {
    id: u64,
    url: String,
    title: String,
    /// Milliseconds since the epoch.
    time: u64,
}

#[derive(Default)]
struct Store {
    /// Oldest first.
    visits: Vec<Visit>,
    next: u64,
    file: Option<PathBuf>,
    /// History is kept at all (not in Incognito).
    enabled: bool,
    /// Opens URLs in new tabs (the page's "Open").
    opener: Option<Box<dyn Fn(Vec<Url>) + Send + Sync>>,
}

fn store() -> std::sync::MutexGuard<'static, Store> {
    static S: OnceLock<Mutex<Store>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Store { next: 1, ..Store::default() })).lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Starts history: kept in `file`, or not at all without one
/// (Incognito); `opener` opens URLs in new tabs.
pub fn init(file: Option<PathBuf>, opener: Box<dyn Fn(Vec<Url>) + Send + Sync>) {
    let mut s = store();
    s.enabled = file.is_some();
    s.opener = Some(opener);
    let oldest = now_ms().saturating_sub(KEEP_DAYS * DAY_MS);
    if let Some(path) = &file
        && let Ok(text) = std::fs::read_to_string(path)
        && let Ok(Value::Array(list)) = serde_json::from_str::<Value>(&text)
    {
        for v in list {
            let time = v["time"].as_u64().unwrap_or(0);
            if time < oldest {
                continue;
            }
            let id = s.next;
            s.next += 1;
            s.visits.push(Visit { id, url: v["url"].as_str().unwrap_or_default().to_owned(), title: v["title"].as_str().unwrap_or_default().to_owned(), time });
        }
    }
    s.file = file;
}

fn save(s: &Store) {
    let Some(path) = &s.file else { return };
    let list: Vec<Value> = s.visits.iter().map(|v| json!({"url": v.url, "title": v.title, "time": v.time})).collect();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, Value::Array(list).to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// Whether Chrome keeps visits to `url` (`CanAddURL`): web pages and
/// files, not the browser's own pages, `about:`, `data:` or `javascript:`.
#[must_use]
pub fn can_add(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https" | "file" | "ftp")
}

/// Records a visit to `url`, now.
pub fn add_visit(url: &Url, title: &str) {
    if !can_add(url) {
        return;
    }
    let mut s = store();
    if !s.enabled {
        return;
    }
    let id = s.next;
    s.next += 1;
    s.visits.push(Visit { id, url: url.to_string(), title: title.to_owned(), time: now_ms() });
    save(&s);
}

/// The page at `url` changed its title: its latest visit gets it (Chrome
/// updates the title after load, as scripts set it).
pub fn set_title(url: &Url, title: &str) {
    let mut s = store();
    let key = url.as_str();
    let Some(v) = s.visits.iter_mut().rev().find(|v| v.url == key) else { return };
    if v.title == title {
        return;
    }
    title.clone_into(&mut v.title);
    save(&s);
}

/// The local day `ms` falls in, as a number to compare.
fn day_of(ms: u64, offset_ms: i64) -> i64 {
    #[allow(clippy::cast_possible_wrap)]
    let local = ms as i64 + offset_ms;
    local.div_euclid(DAY_MS as i64)
}

/// The entries the history page shows: per local day, each URL once, at
/// its latest visit (Chrome's "by date" list), newest first; `query`
/// matches titles and URLs; `host` keeps one site's ("More from this
/// site"). Each entry carries the ids of the visits it stands for.
fn entries(s: &Store, query: &str, host: Option<&str>, offset_ms: i64) -> Vec<Value> {
    let query = query.trim().to_lowercase();
    let mut seen: HashSet<(i64, &str)> = HashSet::new();
    let mut out: Vec<(Value, i64, &str)> = Vec::new();
    for v in s.visits.iter().rev() {
        if !query.is_empty() && !v.title.to_lowercase().contains(&query) && !v.url.to_lowercase().contains(&query) {
            continue;
        }
        let parsed = Url::parse(&v.url).ok();
        if let Some(h) = host
            && parsed.as_ref().and_then(Url::host_str) != Some(h)
        {
            continue;
        }
        let day = day_of(v.time, offset_ms);
        if !seen.insert((day, v.url.as_str())) {
            continue;
        }
        let domain = parsed.as_ref().map_or_else(String::new, |u| match u.port() {
            Some(p) => format!("{}:{p}", u.host_str().unwrap_or_default()),
            None => u.host_str().unwrap_or(u.as_str()).to_owned(),
        });
        let title = if v.title.trim().is_empty() { v.url.clone() } else { v.title.clone() };
        out.push((json!({"url": v.url, "title": title, "domain": domain, "host": parsed.as_ref().and_then(Url::host_str), "time": v.time, "visits": []}), day, v.url.as_str()));
    }
    // Each entry stands for all its visits that day.
    for (entry, day, url) in &mut out {
        let ids: Vec<u64> = s.visits.iter().filter(|v| v.url == *url && day_of(v.time, offset_ms) == *day).map(|v| v.id).collect();
        entry["visits"] = json!(ids);
    }
    out.into_iter().map(|(e, _, _)| e).collect()
}

/// What Delete browsing data counts: the entries the page would show for
/// visits in the range.
fn count_since(since_ms: u64, offset_ms: i64) -> usize {
    let s = store();
    let set: HashSet<(i64, &str)> = s.visits.iter().filter(|v| v.time >= since_ms).map(|v| (day_of(v.time, offset_ms), v.url.as_str())).collect();
    set.len()
}

/// Forgets visits at or after `since`.
fn delete_since(since_ms: u64) {
    let mut s = store();
    s.visits.retain(|v| v.time < since_ms);
    save(&s);
}

/// Opens `urls` in new background tabs.
pub fn open_tabs(urls: Vec<Url>) {
    if let Some(open) = &store().opener {
        open(urls);
    }
}

/// `chrominos.send` messages for `chrominos://history` and Delete browsing
/// data's browsing history. The page passes its time zone offset
/// (`offset`, minutes east of UTC) so days are its local days.
pub fn webui(name: &str, args: &Value) -> Option<Value> {
    let offset_ms = args["offset"].as_i64().unwrap_or(0) * 60_000;
    Some(match name {
        "history.query" => {
            let s = store();
            Value::Array(entries(&s, args["query"].as_str().unwrap_or(""), args["host"].as_str(), offset_ms))
        }
        "history.remove" => {
            let ids: HashSet<u64> = args["visits"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
            let mut s = store();
            s.visits.retain(|v| !ids.contains(&v.id));
            save(&s);
            json!({})
        }
        "history.open" => {
            let urls: Vec<Url> = args["urls"].as_array().map(|a| a.iter().filter_map(|u| u.as_str().and_then(|u| Url::parse(u).ok())).filter(can_add).collect()).unwrap_or_default();
            if let Some(open) = &store().opener {
                open(urls);
            }
            json!({})
        }
        "browsingData.count" => {
            let mut v = crate::downloads::webui(name, args).unwrap_or_else(|| json!({}));
            v["history"] = json!(count_since(args["since"].as_u64().unwrap_or(0), offset_ms));
            v
        }
        "browsingData.delete" => {
            let v = crate::downloads::webui(name, args).unwrap_or_else(|| json!({}));
            if args["history"].as_bool() == Some(true) {
                delete_since(args["since"].as_u64().unwrap_or(0));
            }
            v
        }
        _ => return crate::downloads::webui(name, args),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(id: u64, url: &str, time: u64) -> Visit {
        Visit { id, url: url.into(), title: format!("T{id}"), time }
    }

    /// Chrome's "by date" list: each URL once a day, at its latest visit,
    /// newest first; the entry stands for all that day's visits.
    #[test]
    fn each_url_shows_once_a_day_at_its_latest_visit() {
        let day = 20_000 * DAY_MS;
        let s = Store {
            // Oldest first, as visits are added.
            visits: vec![
                visit(4, "http://a.test/", day - 5000), // the day before
                visit(1, "http://a.test/", day + 1000),
                visit(2, "http://b.test/", day + 2000),
                visit(3, "http://a.test/", day + 3000),
            ],
            ..Store::default()
        };
        let e = entries(&s, "", None, 0);
        let urls: Vec<&str> = e.iter().map(|e| e["url"].as_str().unwrap()).collect();
        assert_eq!(urls, ["http://a.test/", "http://b.test/", "http://a.test/"]);
        assert_eq!(e[0]["time"], json!(day + 3000));
        assert_eq!(e[0]["visits"], json!([1, 3]));
        assert_eq!(e[2]["visits"], json!([4]));
        assert_eq!(entries(&s, "b.TEST", None, 0).len(), 1);
        assert_eq!(entries(&s, "", Some("a.test"), 0).len(), 2);
        // In a time zone a day ahead the late visit is the same day.
        assert_eq!(entries(&s, "", None, 10_000).len(), 2);
    }

    #[test]
    fn only_web_pages_and_files_are_kept() {
        for (u, kept) in [("https://a.test/", true), ("file:///tmp/a.html", true), ("chrominos://downloads", false), ("about:blank", false), ("data:text/html,x", false)] {
            assert_eq!(can_add(&Url::parse(u).unwrap()), kept, "{u}");
        }
    }
}
