//! What module scripts need from the page, whichever engine runs them
//! (ADR-0068): import maps (HTML §8.1.5.3), resolving module specifiers
//! with them (§8.1.5.4 "resolve a module specifier"), and fetching module
//! scripts with the checks Chrome makes (an ok status and a JavaScript, or
//! JSON, MIME type).

use crate::engine::ModuleHost;
use crate::host::Host;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};
use url::Url;

/// A specifier map: (key, address) pairs, longest key first (HTML
/// §8.1.5.3 "sort and normalize a module specifier map"). A `None`
/// address blocks the key.
type SpecifierMap = Vec<(String, Option<Url>)>;

/// The document's import map, merged from every `<script type=importmap>`
/// it has had (Chrome merges them: a key already mapped keeps its first
/// address).
#[derive(Default)]
pub(crate) struct ImportMap {
    imports: SpecifierMap,
    /// (scope prefix, its map), longest prefix first.
    scopes: Vec<(String, SpecifierMap)>,
}

impl ImportMap {
    /// Adds the map in `text`, parsed against `base` (the document's base
    /// URL).
    ///
    /// # Errors
    /// The `SyntaxError` or `TypeError` Chrome reports for text that is not
    /// an import map.
    pub(crate) fn register(&mut self, text: &str, base: &Url) -> Result<(), String> {
        let json: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("SyntaxError: Failed to parse import map: {e}"))?;
        let Some(top) = json.as_object() else { return Err("TypeError: Failed to parse import map: the top-level value needs to be a JSON object.".into()) };
        if let Some(imports) = top.get("imports") {
            let Some(o) = imports.as_object() else { return Err("TypeError: Failed to parse import map: the \"imports\" top-level key needs to be a JSON object.".into()) };
            merge(&mut self.imports, normalize(o, base));
        }
        if let Some(scopes) = top.get("scopes") {
            let Some(o) = scopes.as_object() else { return Err("TypeError: Failed to parse import map: the \"scopes\" top-level key needs to be a JSON object.".into()) };
            for (prefix, map) in o {
                let (Ok(prefix), Some(map)) = (base.join(prefix), map.as_object()) else { continue };
                let map = normalize(map, base);
                match self.scopes.iter_mut().find(|(p, _)| *p == prefix.as_str()) {
                    Some((_, existing)) => merge(existing, map),
                    None => self.scopes.push((prefix.to_string(), map)),
                }
            }
            self.scopes.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
        }
        Ok(())
    }

    /// HTML §8.1.5.4 "resolve a module specifier": `specifier` from a
    /// script at `base`.
    ///
    /// # Errors
    /// Chrome's `TypeError` message for a specifier nothing maps.
    pub(crate) fn resolve(&self, specifier: &str, base: &Url) -> Result<Url, String> {
        let as_url = url_like(specifier, base);
        let normalized = as_url.as_ref().map_or_else(|| specifier.to_owned(), ToString::to_string);
        for (prefix, map) in &self.scopes {
            if (prefix == base.as_str() || (prefix.ends_with('/') && base.as_str().starts_with(prefix.as_str())))
                && let Some(r) = resolve_imports_match(&normalized, as_url.as_ref(), map)
            {
                return r.map_err(|()| blocked(specifier));
            }
        }
        if let Some(r) = resolve_imports_match(&normalized, as_url.as_ref(), &self.imports) {
            return r.map_err(|()| blocked(specifier));
        }
        as_url.ok_or_else(|| {
            format!("Failed to resolve module specifier \"{specifier}\". Relative references must start with either \"/\", \"./\", or \"../\".")
        })
    }
}

fn blocked(specifier: &str) -> String {
    format!("Failed to resolve module specifier \"{specifier}\": the import map blocks it.")
}

/// HTML §8.1.5.4 "resolve a URL-like module specifier".
fn url_like(specifier: &str, base: &Url) -> Option<Url> {
    if specifier.starts_with('/') || specifier.starts_with("./") || specifier.starts_with("../") {
        return base.join(specifier).ok();
    }
    Url::parse(specifier).ok()
}

/// HTML §8.1.5.4 "resolve an imports match": `None` when no key matches,
/// `Some(Err)` when the matching key is blocked.
fn resolve_imports_match(normalized: &str, as_url: Option<&Url>, map: &SpecifierMap) -> Option<Result<Url, ()>> {
    for (key, address) in map {
        if key == normalized {
            return Some(address.clone().ok_or(()));
        }
        let special = as_url.is_none_or(|u| matches!(u.scheme(), "http" | "https" | "file" | "ftp" | "ws" | "wss"));
        if key.ends_with('/') && normalized.starts_with(key.as_str()) && special {
            let Some(address) = address else { return Some(Err(())) };
            let after = &normalized[key.len()..];
            return Some(address.join(after).ok().filter(|u| u.as_str().starts_with(address.as_str())).ok_or(()));
        }
    }
    None
}

/// HTML §8.1.5.3 "sort and normalize a module specifier map".
fn normalize(map: &serde_json::Map<String, serde_json::Value>, base: &Url) -> SpecifierMap {
    let mut out: SpecifierMap = map
        .iter()
        .filter(|(k, _)| !k.is_empty())
        .map(|(k, v)| {
            let key = url_like(k, base).map_or_else(|| k.clone(), |u| u.to_string());
            let address = v.as_str().and_then(|a| url_like(a, base)).filter(|a| !key.ends_with('/') || a.as_str().ends_with('/'));
            (key, address)
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out
}

/// Adds `new` to `map`; keys already there keep their address.
fn merge(map: &mut SpecifierMap, new: SpecifierMap) {
    for (k, v) in new {
        if !map.iter().any(|(key, _)| *key == k) {
            map.push((k, v));
        }
    }
    map.sort_by(|a, b| b.0.cmp(&a.0));
}

/// The document's base URL: its `<base href>` against its URL.
pub(crate) fn document_base(host: &Host) -> Option<Url> {
    let base = host.base.as_ref();
    host.doc.base_href().and_then(|h| match base {
        Some(b) => b.join(h.trim()).ok(),
        None => Url::parse(h.trim()).ok(),
    }).or_else(|| base.cloned())
}

/// Fetches a module script: an ok status, and a JavaScript MIME type (a
/// JSON one when `json`), as Chrome requires of modules.
///
/// # Errors
/// What Chrome's console says of a module it could not load.
pub(crate) fn fetch_module(url: &Url, json: bool) -> Result<String, String> {
    let r = chrominos_net::observe::with_urgency("u=1", || chrominos_net::fetch(url)).map_err(|e| format!("Failed to load module script {url}: {e}"))?;
    if !(200..300).contains(&r.status) {
        return Err(format!("Failed to load module script {url}: the server responded with a status of {}", r.status));
    }
    module_mime_ok(&r.mime_type, json)?;
    Ok(r.text())
}

/// A module script's MIME type checked as Chrome checks it: a JavaScript
/// one, or a JSON one for a JSON module.
fn module_mime_ok(mime: &str, json: bool) -> Result<(), String> {
    let ok = if json {
        mime == "application/json" || mime == "text/json" || mime.ends_with("+json")
    } else {
        is_javascript_mime(mime)
    };
    if !ok {
        let want = if json { "a JSON" } else { "a JavaScript-or-Wasm" };
        return Err(format!("Failed to load module script: Expected {want} module script but the server responded with a MIME type of \"{mime}\". Strict MIME type checking is enforced for module scripts per HTML spec."));
    }
    Ok(())
}

/// MIME Sniffing §4.6 "JavaScript MIME type".
fn is_javascript_mime(mime: &str) -> bool {
    matches!(
        mime,
        "application/ecmascript"
            | "application/javascript"
            | "application/x-ecmascript"
            | "application/x-javascript"
            | "text/ecmascript"
            | "text/javascript"
            | "text/javascript1.0"
            | "text/javascript1.1"
            | "text/javascript1.2"
            | "text/javascript1.3"
            | "text/javascript1.4"
            | "text/javascript1.5"
            | "text/jscript"
            | "text/livescript"
            | "text/x-ecmascript"
            | "text/x-javascript"
    )
}

/// A page's [`ModuleHost`]: its import map and base URL, and fetches that
/// do not count against the running script's time (as `netTake` does
/// not).
pub(crate) struct PageModules {
    pub host: Rc<RefCell<Host>>,
    pub deadline: Rc<Cell<Instant>>,
    pub net_wait: Rc<Cell<Duration>>,
}

impl ModuleHost for PageModules {
    fn resolve(&mut self, referrer: &str, specifier: &str) -> Result<String, String> {
        let h = self.host.borrow();
        // A classic script's or module's URL; the document's base URL for
        // inline scripts and the prelude's own code.
        let base = Url::parse(referrer).ok().filter(|u| u.scheme() != "chrominos" && referrer != h.base.as_ref().map_or("", Url::as_str)).or_else(|| document_base(&h));
        let Some(base) = base else { return Err(format!("Failed to resolve module specifier \"{specifier}\"")) };
        h.import_map.resolve(specifier, &base).map(String::from)
    }

    fn fetch(&mut self, url: &str, json: bool) -> Result<String, String> {
        let url = Url::parse(url).map_err(|e| format!("Failed to load module script {url}: {e}"))?;
        let t = Instant::now();
        // In a module worker the whole graph is fetched as the worker's
        // (HTML §10.2.4 "fetch a module worker script graph"): destination
        // `worker`; the worker's own script in mode `same-origin` with the
        // starting document as referrer, its imports in mode `cors`.
        let in_worker = {
            let h = self.host.borrow();
            h.worker.as_ref().map(|w| {
                let top = h.base.as_ref() == Some(&url);
                (top, if top { w.owner_url.clone() } else { h.base.clone() })
            })
        };
        let r = match in_worker {
            Some((top, initiator)) => crate::fetch_script_as(&url, "worker", if top { "same-origin" } else { "cors" }, initiator.as_ref())
                .map_err(|e| format!("Failed to load module script {url}: {e}"))
                .and_then(|(mime, text)| module_mime_ok(&mime, json).map(|()| text)),
            None => fetch_module(&url, json),
        };
        let w = t.elapsed();
        self.deadline.set(self.deadline.get() + w);
        self.net_wait.set(self.net_wait.get() + w);
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(json: &str) -> (ImportMap, Url) {
        let base = Url::parse("https://a.test/app/page.html").unwrap();
        let mut m = ImportMap::default();
        m.register(json, &base).unwrap();
        (m, base)
    }

    #[test]
    fn bare_specifiers_resolve_through_imports_and_scopes() {
        let (m, base) = map(r#"{"imports": {"x": "./x.js", "pkg/": "/lib/pkg/", "gone": null}, "scopes": {"/lib/": {"x": "/lib/x2.js"}}}"#);
        assert_eq!(m.resolve("x", &base).unwrap().as_str(), "https://a.test/app/x.js");
        assert_eq!(m.resolve("pkg/a/b.js", &base).unwrap().as_str(), "https://a.test/lib/pkg/a/b.js");
        let lib = Url::parse("https://a.test/lib/pkg/a/b.js").unwrap();
        assert_eq!(m.resolve("x", &lib).unwrap().as_str(), "https://a.test/lib/x2.js");
        assert!(m.resolve("gone", &base).is_err());
        assert_eq!(m.resolve("./y.js", &base).unwrap().as_str(), "https://a.test/app/y.js");
        assert!(m.resolve("y", &base).unwrap_err().contains("Relative references must start with"));
    }

    #[test]
    fn url_keys_remap_urls_and_later_maps_do_not_override() {
        let (mut m, base) = map(r#"{"imports": {"/v1/": "/v2/"}}"#);
        m.register(r#"{"imports": {"/v1/": "/v3/", "z": "./z.js"}}"#, &base).unwrap();
        assert_eq!(m.resolve("../v1/q.js", &base).unwrap().as_str(), "https://a.test/v2/q.js");
        assert_eq!(m.resolve("z", &base).unwrap().as_str(), "https://a.test/app/z.js");
        assert!(ImportMap::default().register("[]", &base).is_err());
    }
}
