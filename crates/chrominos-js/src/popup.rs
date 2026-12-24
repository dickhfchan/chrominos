//! Windows a page opens (HTML §7.2.2.1 `window.open`, §7.3.1.7 the rules
//! for choosing a navigable): `_blank` and names that match no frame
//! create a new top-level navigable, which the embedder shows as a tab.
//! Its id names it across threads: the opener's script holds a
//! `WindowProxy` for it (the cross-context proxy: `postMessage`,
//! `closed`, `close()`, setting `location`), the popup's document gets
//! `window.opener` (unless `noopener`) and the name, and a later
//! `window.open(url, name)` with that name navigates it again.
//!
//! The registry is process-wide, as the mail registry is ([`crate::mail`]):
//! messages to and from a popup are mail to the script context showing
//! its document now.

use std::collections::HashMap;
use std::sync::Mutex;

/// One window opened by script or a link.
#[derive(Clone, Debug)]
struct Popup {
    /// Its navigable's name (`window.name`).
    name: String,
    /// Whether a lookup by name from another window may find it (not for
    /// `noopener`, whose popup is in a browsing context group of its own).
    findable: bool,
    /// The script context of its document now, once one runs.
    ctx: Option<u64>,
    /// Its opener's script context (`None`: `noopener`/`noreferrer`).
    opener: Option<u64>,
    /// Its document's origin, serialised, once known.
    origin: Option<String>,
    /// Closed by script or by the user.
    closed: bool,
}

#[derive(Default)]
struct Registry {
    last: u64,
    popups: HashMap<u64, Popup>,
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Registry) -> T) -> T {
    let mut r = REGISTRY.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    f(r.get_or_insert_with(Registry::default))
}

/// A new window named `name`, opened by script context `opener` (`None`
/// for `noopener`). Returns its id.
#[must_use]
pub fn open(name: &str, opener: Option<u64>, findable: bool) -> u64 {
    with(|r| {
        r.last += 1;
        let id = r.last;
        r.popups.insert(id, Popup { name: name.to_owned(), findable, ctx: None, opener, origin: None, closed: false });
        id
    })
}

/// The open window named `name` that a lookup may find, if any.
pub(crate) fn find(name: &str) -> Option<u64> {
    if name.is_empty() {
        return None;
    }
    with(|r| r.popups.iter().filter(|(_, p)| !p.closed && p.findable && p.name == name).map(|(&id, _)| id).min())
}

/// [`find`], for the embedder (links and forms with a target).
#[must_use]
pub fn find_named(name: &str) -> Option<u64> {
    find(name)
}

/// A document of window `id` started its script context `ctx`, of
/// `origin`: what `name` and `opener` are there.
pub(crate) fn bind(id: u64, ctx: u64, origin: &str) -> Option<(String, Option<u64>)> {
    with(|r| {
        let p = r.popups.get_mut(&id)?;
        p.ctx = Some(ctx);
        p.origin = Some(origin.to_owned());
        Some((p.name.clone(), p.opener))
    })
}

/// Script in window `id` set its `window.name`.
pub(crate) fn rename(id: u64, name: &str) {
    with(|r| {
        if let Some(p) = r.popups.get_mut(&id) {
            p.name = name.to_owned();
        }
    });
}

/// The script context showing window `id`'s document, and its origin.
pub(crate) fn context(id: u64) -> Option<(u64, Option<String>)> {
    with(|r| r.popups.get(&id).filter(|p| !p.closed).and_then(|p| Some((p.ctx?, p.origin.clone()))))
}

/// The opener context of window `id`.
pub(crate) fn opener(id: u64) -> Option<u64> {
    with(|r| r.popups.get(&id).and_then(|p| p.opener))
}

/// Whether window `id` is closed (`WindowProxy.closed`).
#[must_use]
pub fn is_closed(id: u64) -> bool {
    with(|r| r.popups.get(&id).is_none_or(|p| p.closed))
}

/// Window `id` was closed (by script, or the user closed its tab).
pub fn close(id: u64) {
    with(|r| {
        if let Some(p) = r.popups.get_mut(&id) {
            p.closed = true;
            p.ctx = None;
        }
    });
}

/// What a page asks its embedder to do with a window it opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PopupRequest {
    /// Show new window `id` (a tab) loading `url`, with `referrer` as the
    /// document that asked (`None` for `noreferrer`).
    Open {
        /// The window's id ([`open`]).
        id: u64,
        /// Where it goes (`about:blank` for an empty URL).
        url: url::Url,
        /// The opener's document, for the request's `Referer`.
        referrer: Option<url::Url>,
        /// The user's doing (a click within 5 s): `Sec-Fetch-User`.
        activated: bool,
    },
    /// Navigate window `id`, already open, to `url`.
    Navigate {
        /// The window.
        id: u64,
        /// Where to.
        url: url::Url,
        /// The document that asked.
        referrer: Option<url::Url>,
        /// As in [`PopupRequest::Open`].
        activated: bool,
    },
    /// Close window `id` (`close()` by its opener, or by itself).
    Close {
        /// The window.
        id: u64,
    },
}

impl PopupRequest {
    /// Says whether the request is the user's doing (the engine knows; the
    /// scripts' host does not).
    pub fn set_activated(&mut self, on: bool) {
        if let Self::Open { activated, .. } | Self::Navigate { activated, .. } = self {
            *activated = on;
        }
    }
}
