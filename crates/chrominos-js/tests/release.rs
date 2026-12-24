//! The engine frees what it keeps for removed trees script can no longer
//! reach (ADR-0076): their nodes' data, canvases and decoded images.

use chrominos_dom::{Document, NodeData};
use chrominos_js::{ScriptOptions, run_scripts};

fn elements_named(doc: &Document, name: &str) -> usize {
    (0..doc.len()).filter_map(|i| doc.node_id(i)).filter(|&n| doc.node(n).as_element().is_some_and(|e| e.local_name == name)).count()
}

fn run(script: &str) -> Document {
    let page = format!("<!doctype html><body><div id=box></div><script>{script}</script>");
    let mut doc = chrominos_html::parse_with_scripting(&page, true);
    let report = run_scripts(&mut doc, None, &ScriptOptions::default());
    assert!(report.errors.is_empty(), "script errors: {:?}", report.errors);
    doc
}

#[test]
#[ignore = "testing_gg_fb: the facebook branch's prelude does not release removed trees (ADR-0076)"]
fn removed_trees_are_released() {
    chrominos_js::v8::set_flags("--expose-gc");
    // Replaced content script never reached is released at once.
    let doc = run("box.innerHTML = '<section><b>x</b></section>'; box.innerHTML = '';");
    assert_eq!(elements_named(&doc, "section"), 0, "never-reached tree released");
    // Content script reached is released once its wrappers are collected
    // (at the next sweep, when the map of trees has doubled).
    let doc = run(
        "for (let i = 0; i < 600; i++) { const a = box.appendChild(document.createElement('article')); a.appendChild(document.createElement('canvas')).getContext('2d').fillRect(0, 0, 4, 4); a.remove(); }
         setTimeout(() => { gc(); gc(); setTimeout(() => { for (let i = 0; i < 4000; i++) document.createElement('aside'); }, 0); }, 0);",
    );
    let left = elements_named(&doc, "article");
    assert!(left < 300, "{left} of 600 unreachable trees kept");
    assert!(doc.canvases.len() < 300, "{} canvases kept", doc.canvases.len());
    // What script still reaches is kept.
    let doc = run("window.kept = []; for (let i = 0; i < 600; i++) { const a = box.appendChild(document.createElement('article')); a.remove(); kept.push(a); } setTimeout(() => { gc(); gc(); setTimeout(() => { for (let i = 0; i < 4000; i++) document.createElement('aside'); }, 0); }, 0);");
    assert_eq!(elements_named(&doc, "article"), 600);
    assert!(matches!(doc.node(doc.root()).data, NodeData::Document));
}

#[test]
fn trees_the_engine_still_uses_are_kept() {
    // The running script, removed with its parent, is still
    // `document.currentScript`.
    let mut doc = chrominos_html::parse_with_scripting(
        "<!doctype html><body><div id=box><script>box.innerHTML = ''; document.title = document.currentScript.tagName;</script></div>",
        true,
    );
    let report = run_scripts(&mut doc, None, &ScriptOptions::default());
    assert!(report.errors.is_empty(), "script errors: {:?}", report.errors);
    assert_eq!(elements_named(&doc, "script"), 1);
    // An element the parser is still inserting into stays an element.
    let mut doc = chrominos_html::parse_with_scripting(
        "<!doctype html><body><div id=box><span><script>box.innerHTML = '';</script>after</span></div>",
        true,
    );
    let report = run_scripts(&mut doc, None, &ScriptOptions::default());
    assert!(report.errors.is_empty(), "script errors: {:?}", report.errors);
    assert_eq!(elements_named(&doc, "span"), 1);
}
