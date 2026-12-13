//! WebAssembly against Chrome (SRS FR-WASM-1, ADR-0055): the namespace,
//! synchronous and promise compilation, instantiation with imports, error
//! messages, streaming from a `Response`, Memory, Table and Global.
//!
//! Evaluates every expression in `tests/wasm/cases.js` and compares the
//! settled results with `tests/wasm/expected.json`, recorded from Chrome by
//! `scripts/js-oracle.py wasm`. WebAssembly is V8's: the QuickJS backend
//! has none.

mod common;

#[test]
fn webassembly_matches_chrome() {
    if std::env::var_os("CHROMINOS_JS_ENGINE").is_some_and(|v| v == "quickjs") {
        return;
    }
    common::check_async("wasm", include_str!("wasm/cases.js"), include_str!("wasm/expected.json"), "https://example.test/");
}
