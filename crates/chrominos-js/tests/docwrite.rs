//! `document.write`, `document.open` and `close`, and when parser-inserted
//! scripts run, against Chrome (SRS FR-JS-1, FR-JS-28, ADR-0067): each page
//! in `tests/docwrite/pages` is loaded from file:// with its source, so the
//! document is parsed as its scripts run, and the document it ends with is
//! compared with the one Chrome ended with.
//!
//! `tests/docwrite/expected.json` is recorded from Chrome by
//! `scripts/page-oracle.py docwrite`.

use chrominos_js::{ScriptOptions, outer_html, start_session};
use std::path::Path;

#[test]
fn document_write_matches_chrome() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/docwrite");
    let expected: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("expected.json")).unwrap()).unwrap();
    let mut failures = Vec::new();
    let pages = expected["pages"].as_object().unwrap();
    for (name, want) in pages {
        let path = dir.join("pages").join(name);
        let html = std::fs::read_to_string(&path).unwrap();
        let url = url::Url::from_file_path(&path).unwrap();
        let mut doc = chrominos_html::parse_with_scripting(&html, true);
        let opts = ScriptOptions { source: Some(html.as_str().into()), ..ScriptOptions::default() };
        let (_, session) = start_session(&mut doc, Some(&url), &opts);
        // Let timers set after load run (pages 10 and 12 write from one).
        if let Some(s) = &session {
            for _ in 0..3 {
                s.poll(&mut doc);
            }
        }
        let root = doc.document_element().unwrap();
        let ours = outer_html(&doc, root);
        if ours != want.as_str().unwrap() {
            failures.push(format!("{name}\n    chrome:    {}\n    chrominos: {ours}", want.as_str().unwrap()));
        }
    }
    assert!(failures.is_empty(), "{} of {} docwrite pages differ from Chrome:\n{}", failures.len(), pages.len(), failures.join("\n"));
}
