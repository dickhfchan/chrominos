//! The HTTP cache: an in-memory stand-in for Chromium's `HttpCache`
//! (SRS FR-NET-9).
//!
//! * **Freshness** follows RFC 9111 §4.2: `Cache-Control: max-age`, else
//!   `Expires` minus `Date`, else the heuristic Chrome uses for responses
//!   with only `Last-Modified` (10% of their age, §4.2.2). `no-store` and
//!   `no-cache` responses are not reused; there is no revalidation yet.
//! * **In-flight sharing**: a GET for a URL that is already being fetched
//!   waits for that fetch instead of starting another, so a resource the
//!   preload scanner requested early is downloaded once (Chrome's cache
//!   lock, `HttpCache::Transaction`).
//!   A preload claims its URL before its thread starts ([`claim`]), so
//!   the page's own request waits for it however late that thread runs.
//! * **Disk**: when enabled ([`crate::enable_disk_cache`]), a miss in
//!   memory looks on disk before the network, and fresh responses are
//!   written there too ([`crate::disk`]).
//! * **Preloads** ([`crate::preload`]) are kept until first use even when
//!   HTTP forbids reuse, like a document's preloaded resources in Blink's
//!   memory cache: the page that asked for them gets them once.

use crate::{NetError, Resource};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// Total body bytes kept; the cache is emptied when it grows past this.
const MAX_BYTES: usize = 256 * 1024 * 1024;
/// How long an unused preload is kept.
const PRELOAD_LIFETIME: Duration = Duration::from_secs(300);
/// Upper bound for heuristic freshness.
const MAX_HEURISTIC: Duration = Duration::from_secs(24 * 3600);

struct Entry {
    res: Resource,
    expires: Instant,
    /// A preload HTTP would not let us reuse: removed on first use.
    single_use: bool,
}

type Slot = Arc<(Mutex<Option<Result<Resource, String>>>, Condvar)>;

#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    bytes: usize,
    in_flight: HashMap<String, Slot>,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Mutex::default)
}

/// Bytes the memory cache holds.
pub(crate) fn memory_bytes() -> usize {
    state().lock().unwrap_or_else(std::sync::PoisonError::into_inner).bytes
}

/// Empties the memory cache (Delete browsing data; its entries keep no
/// time, so any range empties it). Loads in flight finish.
pub(crate) fn clear_memory() {
    let mut s = state().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    s.entries.clear();
    s.bytes = 0;
}

/// How a GET was answered, for the request log.
pub(crate) enum Source {
    Network,
    Cache,
    Shared,
    Disk,
}

/// The right to load a URL into the cache: whoever holds it is the load
/// in flight that later requests for the URL wait for ([`fill`]).
pub(crate) struct Claim {
    url: String,
    slot: Slot,
}

/// What the cache has for a URL.
enum Lookup {
    /// A usable response.
    Hit(Resource),
    /// A load in flight, to wait for.
    Wait(Slot),
    /// Nothing: the caller is now the load in flight.
    Mine(Claim),
}

fn lookup(url: &str, preload: bool) -> Lookup {
    let mut st = state().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(e) = st.entries.get(url) {
        if e.expires > Instant::now() && !(preload && e.single_use) {
            let res = e.res.clone();
            if e.single_use {
                let used = st.entries.remove(url).map_or(0, |e| e.res.body.len());
                st.bytes -= used;
            }
            return Lookup::Hit(res);
        }
        if e.expires <= Instant::now() {
            let stale = st.entries.remove(url).map_or(0, |e| e.res.body.len());
            st.bytes -= stale;
        } else {
            // A second preload of a pending single-use entry: nothing to do.
            return Lookup::Hit(e.res.clone());
        }
    }
    if let Some(slot) = st.in_flight.get(url) {
        return Lookup::Wait(Arc::clone(slot));
    }
    let slot: Slot = Arc::default();
    st.in_flight.insert(url.to_owned(), Arc::clone(&slot));
    Lookup::Mine(Claim { url: url.to_owned(), slot })
}

/// Claims `url` for a preload when the cache neither has it nor is
/// loading it: requests for it from now on wait for the preload's
/// [`fill`], even before the preload's thread has started (Blink's
/// preload scanner issues its requests as it scans, before the parser
/// reaches the elements, so the parser's request always finds them).
pub(crate) fn claim(url: &str) -> Option<Claim> {
    match lookup(url, true) {
        Lookup::Mine(claim) => Some(claim),
        Lookup::Hit(_) | Lookup::Wait(_) => None,
    }
}

/// Fetches `url` with GET through the cache. `load` performs the network
/// fetch and returns the resource with its freshness lifetime.
/// With `preload`, the result is kept for one later use even if it is
/// not fresh.
pub(crate) fn get(
    url: &str,
    preload: bool,
    load: impl FnOnce() -> Result<(Resource, Duration), NetError>,
) -> (Result<Resource, NetError>, Source) {
    match lookup(url, preload) {
        Lookup::Hit(res) => (Ok(res), Source::Cache),
        Lookup::Wait(slot) => {
            let (lock, cvar) = &*slot;
            let mut done = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            while done.is_none() {
                done = cvar.wait(done).unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            let r = done.clone().expect("set before notify").map_err(NetError::Http);
            (r, Source::Shared)
        }
        Lookup::Mine(claim) => fill(claim, preload, load),
    }
}

/// Loads a claimed URL (from disk, else with `load`), keeps the response
/// as [`get`] does and hands it to the requests that waited for it.
pub(crate) fn fill(
    claim: Claim,
    preload: bool,
    load: impl FnOnce() -> Result<(Resource, Duration), NetError>,
) -> (Result<Resource, NetError>, Source) {
    let Claim { url, slot } = claim;
    let url = url.as_str();
    let (result, source) = match crate::disk::load(url) {
        Some((res, fresh)) => (Ok((res, fresh)), Source::Disk),
        None => {
            let r = load();
            if let Ok((res, fresh)) = &r
                && !fresh.is_zero()
            {
                crate::disk::store(url, res, *fresh);
            }
            (r, Source::Network)
        }
    };
    let mut st = state().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    st.in_flight.remove(url);
    if let Ok((res, fresh)) = &result
        && (preload || !fresh.is_zero())
    {
        if st.bytes + res.body.len() > MAX_BYTES {
            st.entries.clear();
            st.bytes = 0;
        }
        st.bytes += res.body.len();
        let single_use = fresh.is_zero();
        let lifetime = if single_use { PRELOAD_LIFETIME } else { *fresh };
        if let Some(old) = st.entries.insert(url.to_owned(), Entry { res: res.clone(), expires: Instant::now() + lifetime, single_use }) {
            st.bytes -= old.res.body.len();
        }
    }
    drop(st);
    let result = result.map(|(res, _)| res);
    let (lock, cvar) = &*slot;
    *lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(result.as_ref().map(Clone::clone).map_err(ToString::to_string));
    cvar.notify_all();
    (result, source)
}

/// The response for `url` if the cache holds a usable one, without
/// waiting or fetching. A single-use preload is taken.
pub(crate) fn peek(url: &str) -> Option<Resource> {
    let mut st = state().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let e = st.entries.get(url).filter(|e| e.expires > Instant::now())?;
    let res = e.res.clone();
    if e.single_use {
        st.entries.remove(url);
        st.bytes -= res.body.len();
    }
    Some(res)
}

/// The response for `url` if the cache still holds one, without using it
/// up (a single-use preload stays) or fetching.
pub(crate) fn look(url: &str) -> Option<Resource> {
    let st = state().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    st.entries.get(url).filter(|e| e.expires > Instant::now()).map(|e| e.res.clone())
}

/// Freshness lifetime of a response (RFC 9111 §4.2.1–4.2.2), zero when it
/// must not be reused. `header` looks up a lower-cased response header.
pub(crate) fn freshness(status: u16, header: &dyn Fn(&str) -> Option<String>) -> Duration {
    // Cacheable by default: 200, 203, 204, 300, 301, 404, 410 (§4.2.2).
    if !matches!(status, 200 | 203 | 204 | 300 | 301 | 404 | 410) {
        return Duration::ZERO;
    }
    let cc = header("cache-control").unwrap_or_default().to_ascii_lowercase();
    let directive = |name: &str| {
        cc.split(',').map(str::trim).find_map(|d| {
            let (k, v) = d.split_once('=').map_or((d, None), |(k, v)| (k.trim(), Some(v.trim().trim_matches('"'))));
            (k == name).then_some(v)
        })
    };
    if directive("no-store").is_some() || directive("no-cache").is_some() {
        return Duration::ZERO;
    }
    if let Some(Some(v)) = directive("max-age") {
        return v.parse::<u64>().map_or(Duration::ZERO, Duration::from_secs);
    }
    let date = header("date").and_then(|d| httpdate::parse_http_date(&d).ok()).unwrap_or_else(SystemTime::now);
    if let Some(expires) = header("expires") {
        return httpdate::parse_http_date(&expires).ok().and_then(|e| e.duration_since(date).ok()).unwrap_or(Duration::ZERO);
    }
    if let Some(modified) = header("last-modified").and_then(|m| httpdate::parse_http_date(&m).ok())
        && let Ok(age) = date.duration_since(modified)
    {
        return (age / 10).min(MAX_HEURISTIC);
    }
    Duration::ZERO
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(status: u16, headers: &[(&str, &str)]) -> Duration {
        let h: HashMap<String, String> = headers.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        freshness(status, &|k| h.get(k).cloned())
    }

    #[test]
    fn freshness_rules() {
        assert_eq!(fresh(200, &[("cache-control", "public, max-age=600")]), Duration::from_secs(600));
        assert_eq!(fresh(200, &[("cache-control", "max-age=600, no-cache")]), Duration::ZERO);
        assert_eq!(fresh(200, &[("cache-control", "no-store")]), Duration::ZERO);
        assert_eq!(fresh(500, &[("cache-control", "max-age=600")]), Duration::ZERO);
        let date = "Sat, 05 Dec 2026 10:00:00 GMT";
        assert_eq!(fresh(200, &[("date", date), ("expires", "Sat, 05 Dec 2026 11:00:00 GMT")]), Duration::from_secs(3600));
        assert_eq!(fresh(200, &[("date", date), ("expires", "0")]), Duration::ZERO);
        // Heuristic: 10% of the time since modification, capped at a day.
        assert_eq!(fresh(200, &[("date", date), ("last-modified", "Sat, 05 Dec 2026 00:00:00 GMT")]), Duration::from_secs(3600));
        assert_eq!(fresh(200, &[("date", date), ("last-modified", "Sat, 05 Dec 2020 00:00:00 GMT")]), MAX_HEURISTIC);
        assert_eq!(fresh(200, &[]), Duration::ZERO);
    }

    #[test]
    fn concurrent_gets_share_one_load() {
        let loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let url = "https://cache.test/shared";
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let loads = Arc::clone(&loads);
                std::thread::spawn(move || {
                    get(url, false, || {
                        loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(100));
                        let res = Resource {
                            url: url::Url::parse(url).unwrap(),
                            mime_type: "text/plain".into(),
                            body: b"x".to_vec(),
                            status: 200,
                            charset: None,
                        };
                        Ok((res, Duration::ZERO))
                    })
                    .0
                    .unwrap()
                    .body
                })
            })
            .collect();
        for h in handles {
            assert_eq!(h.join().unwrap(), b"x");
        }
        assert_eq!(loads.load(std::sync::atomic::Ordering::SeqCst), 1, "one network load for concurrent requests");
        // Not fresh: the next request loads again.
        let (r, _) = get(url, false, || Err(NetError::Http("offline".into())));
        assert!(r.is_err());
    }

    #[test]
    fn fresh_entries_are_reused() {
        let url = "https://cache.test/fresh";
        let res = Resource {
            url: url::Url::parse(url).unwrap(),
            mime_type: "text/css".into(),
            body: b"a{}".to_vec(),
            status: 200,
            charset: None,
        };
        let r2 = res.clone();
        assert!(matches!(get(url, false, move || Ok((r2, Duration::from_secs(60)))).1, Source::Network));
        let (r, src) = get(url, false, || panic!("must come from the cache"));
        assert!(matches!(src, Source::Cache));
        assert_eq!(r.unwrap(), res);
    }

    #[test]
    fn preloads_are_kept_for_one_use() {
        let url = "https://cache.test/preload";
        let res = Resource {
            url: url::Url::parse(url).unwrap(),
            mime_type: "image/png".into(),
            body: b"png".to_vec(),
            status: 200,
            charset: None,
        };
        let r2 = res.clone();
        // Not cacheable by HTTP, but preloaded: the first real use gets it.
        get(url, true, move || Ok((r2, Duration::ZERO))).0.unwrap();
        assert!(matches!(get(url, true, || panic!("preloaded once")).1, Source::Cache));
        assert_eq!(get(url, false, || panic!("taken from the preload")).0.unwrap(), res);
        let (r, src) = get(url, false, || Err(NetError::Http("gone".into())));
        assert!(r.is_err() && matches!(src, Source::Network), "single use");
    }

    #[test]
    fn a_claimed_preload_is_waited_for_before_it_starts() {
        let url = "https://cache.test/claimed";
        let res = Resource {
            url: url::Url::parse(url).unwrap(),
            mime_type: "text/css".into(),
            body: b"b{}".to_vec(),
            status: 200,
            charset: None,
        };
        let mine = claim(url).expect("nothing has it");
        assert!(claim(url).is_none(), "claimed once");
        // The page's own request comes before the preload's thread runs:
        // it waits for the preload rather than loading again.
        let page = std::thread::spawn(move || get(url, false, || panic!("loaded twice")));
        std::thread::sleep(Duration::from_millis(50));
        let r2 = res.clone();
        assert!(matches!(fill(mine, true, move || Ok((r2, Duration::ZERO))).1, Source::Network));
        let (r, src) = page.join().unwrap();
        assert!(matches!(src, Source::Shared));
        assert_eq!(r.unwrap(), res);
    }
}
