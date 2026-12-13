//! NodeList, HTMLCollection, HTMLFormControlsCollection and RadioNodeList
//! against Chrome (SRS FR-JS-26, ADR-0065): the interfaces, indexed and
//! named properties with their descriptors and traps, liveness, identity,
//! iteration, and which members return which kind.
//!
//! Compares with `tests/collections/expected.json`, recorded from Chrome
//! by `scripts/js-oracle.py collections`.

mod common;

#[test]
fn collections_match_chrome() {
    common::check_async("collections", include_str!("collections/cases.js"), include_str!("collections/expected.json"), "https://example.test/");
}
