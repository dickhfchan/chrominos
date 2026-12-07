//! CSSOM against Chrome (SRS FR-CSSOM-1): `sheet`, `document.styleSheets`,
//! rule lists and their serialisation, `insertRule`/`deleteRule`.
//!
//! Evaluates every expression in `tests/cssom/cases.js` and compares the
//! result with `tests/cssom/expected.json`, recorded from Chrome by
//! `scripts/js-oracle.py cssom`.

mod common;

#[test]
fn cssom_matches_chrome() {
    common::check("cssom", include_str!("cssom/cases.js"), include_str!("cssom/expected.json"), chrominos_js::ScriptOptions::default());
}
