//! WebGPU against Chrome (SRS FR-WEBGPU-1, ADR-0057): the interfaces,
//! adapters and devices with their limits, buffers and mapping, error
//! scopes, shader compilation info, compute and render pipelines, textures,
//! the canvas context and device loss.
//!
//! Evaluates every expression in `tests/webgpu/cases.js` and compares the
//! settled results with `tests/webgpu/expected.json`, recorded from Chrome
//! with its GPU by `node scripts/gpu-oracle.mjs webgpu`. Skipped without a
//! GPU adapter.

mod common;

#[test]
fn webgpu_matches_chrome() {
    if chrominos_webgl::gpu().is_none() {
        return;
    }
    let opts = chrominos_js::ScriptOptions { script_budget: std::time::Duration::from_secs(30), page_budget: std::time::Duration::from_secs(60), ..Default::default() };
    common::check_async_with("webgpu", include_str!("webgpu/cases.js"), include_str!("webgpu/expected.json"), "https://example.test/", &opts);
}
