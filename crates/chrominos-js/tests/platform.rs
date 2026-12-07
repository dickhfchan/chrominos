//! Platform APIs against Chrome (SRS FR-JS-14): events with their members
//! on the prototypes, Web Crypto, the worker global, `ProgressEvent` and
//! `DOMRect`.
//!
//! Evaluates every expression in `tests/platform/cases.js` (some settle
//! later: Web Crypto, workers) and compares the result with
//! `tests/platform/expected.json`, recorded from Chrome by
//! `scripts/js-oracle.py platform`.

mod common;

#[test]
fn platform_matches_chrome() {
    common::check_async("platform", include_str!("platform/cases.js"), include_str!("platform/expected.json"), "https://example.test/");
}
