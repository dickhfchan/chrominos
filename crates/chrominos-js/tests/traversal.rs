//! DOM traversal against Chrome (SRS FR-JS-16): node constants,
//! `compareDocumentPosition`, `NodeFilter`, `TreeWalker`, `NodeIterator`,
//! `importNode`/`adoptNode`, and the shapes of `ResizeObserver` and
//! `IntersectionObserver`.
//!
//! Evaluates every expression in `tests/traversal/cases.js` and compares
//! the result with `tests/traversal/expected.json`, recorded from Chrome by
//! `scripts/js-oracle.py traversal`.

mod common;

#[test]
fn traversal_matches_chrome() {
    common::check(
        "traversal",
        include_str!("traversal/cases.js"),
        include_str!("traversal/expected.json"),
        chrominos_js::ScriptOptions::default(),
    );
}
