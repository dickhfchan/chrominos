//! Web components against Chrome (SRS FR-JS-17): custom elements and
//! their reactions, shadow roots, slots, event retargeting, templates,
//! constructed stylesheets and `createHTMLDocument`.
//!
//! Evaluates every expression in `tests/components/cases.js` and compares
//! the result with `tests/components/expected.json`, recorded from Chrome
//! by `scripts/js-oracle.py components`.

mod common;

#[test]
fn components_match_chrome() {
    common::check(
        "components",
        include_str!("components/cases.js"),
        include_str!("components/expected.json"),
        chrominos_js::ScriptOptions::default(),
    );
}
