//! Named access on the Window object against Chrome (SRS FR-JS-25,
//! ADR-0063): ids, and the names of embed, form, img and object elements,
//! as window properties and globals; HTMLCollections for repeated names;
//! named iframes as their windows; child windows by index; `Location`.
//!
//! Evaluates every expression in `tests/named/cases.js` and compares the
//! result with `tests/named/expected.json`, recorded from Chrome by
//! `scripts/js-oracle.py named`. Named access is V8's only: on QuickJS a
//! proxy in the global's prototype chain would hide ReferenceErrors.

mod common;

#[test]
fn named_access_matches_chrome() {
    if std::env::var_os("CHROMINOS_JS_ENGINE").is_some_and(|v| v == "quickjs") {
        return;
    }
    common::check_async("named", include_str!("named/cases.js"), include_str!("named/expected.json"), "https://example.test/");
}
