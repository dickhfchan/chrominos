//! Positioned boxes at one stacking level are hit in tree order (CSS 2
//! Appendix E; SRS FR-PAINT-18), against Chrome: an absolutely positioned
//! box is under a positioned box that comes later in the tree, wherever
//! each one's parent is. Absolutely positioned boxes were attached after
//! their in-flow siblings, so a translucent cover that came first in
//! Facebook's video player lay over the player's controls and took their
//! clicks.
//!
//! The expected lines are Chrome's (`tests/stackorder/chrome.txt`).

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::time::{Duration, Instant};

fn serve(page: String) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let page = page.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(&stream);
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).map_or(true, |n| n <= 2) {
                        break;
                    }
                }
                let mut out = &stream;
                let _ = write!(out, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
            });
        }
    });
    port
}

#[test]
fn positioned_boxes_stack_in_tree_order() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/stackorder");
    let port = serve(std::fs::read_to_string(dir.join("index.html")).unwrap());
    let url = Url::parse(&format!("http://127.0.0.1:{port}/index.html")).unwrap();
    let mut p = Page::load(&url, Viewport::new(800, 600)).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    while p.title() != "done" && Instant::now() < end {
        p.poll_scripts();
        std::thread::sleep(Duration::from_millis(5));
    }
    let doc = p.document();
    let out = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out"))).expect("#out");
    let got = doc.text_content(out);
    let want = std::fs::read_to_string(dir.join("chrome.txt")).unwrap();
    let mut wrong = Vec::new();
    for (g, w) in got.lines().zip(want.lines()) {
        if g != w {
            wrong.push(format!("  ours   {g}\n  chrome {w}"));
        }
    }
    assert!(wrong.is_empty(), "{} lines differ:\n{}", wrong.len(), wrong.join("\n"));
    assert_eq!(got.lines().count(), want.lines().count());
}
