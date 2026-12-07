//! `<video>`/`<audio>` API against Chrome (SRS FR-MEDIA-1): what pages see
//! synchronously, for an engine that decodes no media.
//!
//! Evaluates every expression in `tests/media/cases.js` and compares the
//! result with `tests/media/expected.json`, recorded from Chrome by
//! `scripts/js-oracle.py media`.

mod common;

#[test]
fn media_matches_chrome() {
    common::check("media", include_str!("media/cases.js"), include_str!("media/expected.json"), chrominos_js::ScriptOptions::default());
}
