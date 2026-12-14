//! What the browser's own pages (`chrominos://`, Chrome's `chrome://`
//! WebUI) may ask of it through `chrominos.send(name, args)`, Chrominos's
//! `chrome.send`. Only documents the browser loaded from a `chrominos:`
//! URL get `chrominos`; web pages cannot navigate there (ADR-0042).

use serde_json::{Value, json};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Answers messages the browser handles itself (its downloads, …), before
/// the ones answered here; `None` passes a message on.
pub type Handler = fn(&str, &Value) -> Option<Value>;

static HANDLER: OnceLock<Handler> = OnceLock::new();

/// Sets the browser's [`Handler`]. The first call wins.
pub fn set_handler(handler: Handler) {
    let _ = HANDLER.set(handler);
}

/// The time `args.since` names: milliseconds since the epoch, 0 for all
/// time.
fn since(args: &Value) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(args["since"].as_u64().unwrap_or(0))
}

/// Answers the message `name` with `args`; `null` for an unknown one.
pub(crate) fn call(name: &str, args: &Value) -> Value {
    if let Some(answer) = HANDLER.get().and_then(|h| h(name, args)) {
        return answer;
    }
    builtin(name, args)
}

/// The messages answered here (the browser's [`Handler`] may build on
/// them).
#[must_use]
pub fn builtin(name: &str, args: &Value) -> Value {
    match name {
        // Delete browsing data's counters: the sites with cookies or site
        // data, and the bytes of cache, from `since` on.
        "browsingData.count" => {
            let since = since(args);
            let mut sites = chrominos_net::cookies::sites_since(since);
            for origin in crate::storage::origins_since(since).into_iter().chain(crate::idb::origins_since(since)) {
                if let Some(host) = url::Url::parse(&origin).ok().and_then(|u| u.host_str().map(chrominos_net::cookies::site_of)) {
                    sites.push(host);
                }
            }
            sites.sort();
            sites.dedup();
            json!({"sites": sites.len(), "cacheBytes": chrominos_net::cache_size_since(since)})
        }
        // Delete browsing data: what is ticked, from `since` on.
        "browsingData.delete" => {
            let since = since(args);
            if args["cookies"].as_bool() == Some(true) {
                chrominos_net::cookies::delete_since(since);
                crate::storage::delete_since(since);
                crate::idb::delete_since(since);
            }
            if args["cache"].as_bool() == Some(true) {
                chrominos_net::delete_cache_since(since);
            }
            json!({})
        }
        _ => Value::Null,
    }
}
