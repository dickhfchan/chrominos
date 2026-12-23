//! Copying a document costs what was written since, not its size
//! (NFR-PERF-31, ADR-0076): the page copies the document for every script task, and
//! a long-running page's arena only grows.

use chrominos_dom::Document;
use std::time::{Duration, Instant};

fn big(n: usize) -> Document {
    let mut d = Document::new();
    let root = d.root();
    let body = d.create_element("body", Vec::new());
    d.append_child(root, body);
    for i in 0..n {
        let p = d.create_element("p", Vec::new());
        let t = d.create_text(&format!("item {i}"));
        d.append_child(p, t);
        // Half of them left out, as a page that rebuilds itself leaves removed nodes.
        if i % 2 == 0 {
            d.append_child(body, p);
        }
    }
    d
}

#[test]
fn copying_a_large_document_is_cheap() {
    let mut d = big(500_000);
    let rounds = 50;
    let start = Instant::now();
    for _ in 0..rounds {
        let copy = d.clone();
        // A task's worth of writes to the original.
        let n = d.create_element("i", Vec::new());
        let root = d.root();
        d.append_child(root, n);
        drop(copy);
    }
    let each = start.elapsed() / rounds;
    eprintln!("copy + drop of a {}-node document: {:?}", d.len(), each);
    assert!(each < Duration::from_millis(2), "copying took {each:?}");
}
