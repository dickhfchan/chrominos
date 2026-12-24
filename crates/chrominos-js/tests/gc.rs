//! Wrapper lifetime against Chrome (ADR-0075): what script stored on a node
//! survives garbage collection while the node or any node of its tree is
//! reachable, and removed content nothing reaches is collected.
//!
//! Evaluates every expression in `tests/gc/cases.js` (with V8's
//! `--expose-gc`) and compares the result with `tests/gc/expected.json`,
//! recorded from Chrome by `scripts/js-oracle.py gc`.

mod common;

#[test]
#[ignore = "testing_gg_fb: the prelude is the facebook branch's, whose wrappers are kept by its own scheme (tests/wrappers.rs), not ADR-0075's groups"]
fn wrapper_lifetime_matches_chrome() {
    chrominos_js::v8::set_flags("--expose-gc");
    common::check_async("gc", include_str!("gc/cases.js"), include_str!("gc/expected.json"), "https://example.test/");
}
