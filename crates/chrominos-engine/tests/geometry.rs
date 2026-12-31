//! Layout for scripts against Chrome (SRS FR-JS-5): geometry (CSSOM View:
//! `getBoundingClientRect`, `getClientRects`, `offset*`, `client*`,
//! `scroll*`, `elementFromPoint`) and `getComputedStyle` (CSSOM §9), laid
//! out and styled by the engine for the page's scripts.
//!
//! Each suite evaluates every expression in `tests/SUITE/cases.js` in a
//! page with an 800×600 viewport and compares the results with
//! `tests/SUITE/expected.json`, recorded from Chrome by
//! `scripts/js-oracle.py SUITE`.

use chrominos_engine::{Page, Viewport};

/// The oracle's runner: each result as JSON, errors as "throws <name>",
/// with the cases' sources for the report.
const RUNNER: &str = r#"
const results = CASES.map((src) => {
  try {
    const v = (0, eval)(src);
    return JSON.stringify(v === undefined ? '(undefined)' : v);
  } catch (e) {
    return JSON.stringify('throws ' + e.name);
  }
});
document.getElementById('out').textContent = JSON.stringify({ results, sources: CASES });
"#;

#[test]
fn geometry_matches_chrome() {
    check("geometry", include_str!("geometry/cases.js"), include_str!("geometry/expected.json"));
}

#[test]
fn grid_layout_matches_chrome() {
    check("grid", include_str!("grid/cases.js"), include_str!("grid/expected.json"));
}

#[test]
fn computed_style_matches_chrome() {
    check("computed", include_str!("computed/cases.js"), include_str!("computed/expected.json"));
}

/// `-webkit-line-clamp` and `-webkit-box` (FR-CSS-31).
#[test]
fn line_clamp_and_webkit_box_match_chrome() {
    check("clamp", include_str!("clamp/cases.js"), include_str!("clamp/expected.json"));
}

/// A caret's rectangle in scrolled, sticky and fixed editable text
/// (FR-JS-5): where the text is drawn, not where layout first put it.
#[test]
fn caret_rectangles_match_chrome() {
    check("caret", include_str!("caret/cases.js"), include_str!("caret/expected.json"));
}

/// Web Animations' object and timing model (FR-JS-39).
#[test]
fn web_animations_match_chrome() {
    check("animation", include_str!("animation/cases.js"), include_str!("animation/expected.json"));
}

/// Colour emoji advances and line heights (FR-TEXT-7). The expected
/// values are Apple Color Emoji's, so the suite runs on macOS only.
#[test]
#[cfg(target_os = "macos")]
fn emoji_metrics_match_chrome() {
    check("emoji", include_str!("emoji/cases.js"), include_str!("emoji/expected.json"));
}

fn check(suite: &str, cases: &str, expected: &str) {
    let html =
        format!("<!doctype html><pre id=out></pre><script>{}</script><script>{RUNNER}</script>", cases.replace("</script", "<\\/script"));
    let page = Page::from_html(&html, None, Viewport::new(800, 600));
    let doc = page.document();
    let pre = doc.first_child(doc.body().unwrap()).unwrap();
    let out: serde_json::Value = serde_json::from_str(doc.text_content(pre).trim()).expect("runner output");
    let expected: serde_json::Value = serde_json::from_str(expected).unwrap();
    let (ours, want, sources) =
        (out["results"].as_array().unwrap(), expected["results"].as_array().unwrap(), out["sources"].as_array().unwrap());
    assert_eq!(ours.len(), want.len(), "case count: re-record with scripts/js-oracle.py {suite}");
    let mut bad = Vec::new();
    for (i, (got, want)) in ours.iter().zip(want).enumerate() {
        let got: serde_json::Value = serde_json::from_str(got.as_str().unwrap()).unwrap();
        if &got != want {
            bad.push(format!("#{i} {}\n    chrome:    {want}\n    chrominos: {got}", sources[i].as_str().unwrap_or("?")));
        }
    }
    if let Ok(path) = std::env::var("JS_ORACLE_REPORT") {
        std::fs::write(format!("{path}.{suite}"), bad.join("\n")).unwrap();
    }
    assert!(bad.is_empty(), "{} of {} {suite} cases differ from Chrome:\n{}", bad.len(), want.len(), bad.join("\n"));
}
