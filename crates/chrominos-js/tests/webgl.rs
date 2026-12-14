//! WebGL against Chrome (SRS FR-WEBGL-1, ADR-0056): contexts and their
//! attributes, the interfaces' shape, parameters, extensions, errors,
//! shaders and programs, drawing, blending, depth, stencil, textures from
//! arrays, images and canvases, framebuffers, readPixels and WebGL 2.
//!
//! Evaluates every expression in `tests/webgl/cases.js` and compares the
//! results with `tests/webgl/expected.json`, recorded from Chrome with its
//! GPU by `scripts/js-oracle.py webgl --gpu`. Skipped where the process has
//! no GPU (`CHROMINOS_NO_WEBGL` or no adapter), where WebGL is null.

mod common;

#[test]
fn webgl_matches_chrome() {
    if chrominos_webgl::gpu().is_none() {
        return;
    }
    // Every readPixels waits for the GPU, which a loaded machine slows.
    let opts = chrominos_js::ScriptOptions { script_budget: std::time::Duration::from_secs(30), page_budget: std::time::Duration::from_secs(60), ..Default::default() };
    common::check_async_with("webgl", include_str!("webgl/cases.js"), include_str!("webgl/expected.json"), "https://example.test/", &opts);
}
