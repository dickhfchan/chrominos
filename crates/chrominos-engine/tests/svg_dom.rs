//! SVG's element interfaces and `getBBox()` (SVG 2 §4.6; SRS FR-JS-34),
//! against Chrome: each SVG element's interface chain (parsed and made
//! with `createElementNS`), bounding boxes of shapes, groups, transforms,
//! `<use>`, images, `foreignObject` and text by its character cells,
//! `ownerSVGElement`, and the constructors that are not callable.
//! Facebook's posts asked `e instanceof SVGGraphicsElement` while
//! rendering, and each one failed on the missing name.
//!
//! The expected lines are Chrome's (`tests/svgdom/chrome.txt`).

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
fn svg_interfaces_and_bounding_boxes_are_chromes() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/svgdom");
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
