//! Canvas 2D API semantics against Chrome (SRS FR-CANVAS-1): style
//! serialisation, ignored invalid values, exceptions, pixel read-back.
//!
//! Evaluates every expression in `tests/canvas/cases.js` and compares the
//! result with `tests/canvas/expected.json`, recorded from Chrome by
//! `scripts/js-oracle.py canvas`. Rendering itself is compared as pixels by
//! `tests/pages/095-canvas.html`.

mod common;

#[test]
fn canvas_matches_chrome() {
    let opts = chrominos_js::ScriptOptions { page_budget: std::time::Duration::from_secs(60), ..chrominos_js::ScriptOptions::default() };
    common::check("canvas", include_str!("canvas/cases.js"), include_str!("canvas/expected.json"), opts);
}
