//! `Intl` against Chrome (SRS FR-JS-12).
//!
//! Evaluates every expression in `tests/intl/cases.js` and compares the
//! result with `tests/intl/expected.json`, recorded from Chrome by
//! `scripts/js-oracle.py intl` with `TZ=UTC`; the test sets the same default
//! zone through `ScriptOptions::time_zone`.

mod common;

#[test]
fn intl_matches_chrome() {
    let opts = chrominos_js::ScriptOptions {
        page_budget: std::time::Duration::from_secs(60),
        script_budget: std::time::Duration::from_secs(30),
        time_zone: Some("UTC".into()),
        ..chrominos_js::ScriptOptions::default()
    };
    common::check("intl", include_str!("intl/cases.js"), include_str!("intl/expected.json"), opts);
}
