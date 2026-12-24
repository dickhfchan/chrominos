//! Scrolling the viewport from script (CSSOM View §4, §6; SRS FR-JS-35),
//! against Chrome: `window.scrollTo`, `scroll` and `scrollBy`, the root
//! element's `scrollTop`, and `Element.scrollIntoView`. The position
//! reads back in the task that set it, within the document, and one
//! `scroll` event follows at the next rendering update.
//!
//! The expected lines are Chrome's (`tests/scrollto/chrome.txt`), from a
//! 1200×687 viewport.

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
fn script_scrolls_the_viewport_as_chrome_does() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scrollto");
    let port = serve(std::fs::read_to_string(dir.join("index.html")).unwrap());
    let url = Url::parse(&format!("http://127.0.0.1:{port}/index.html")).unwrap();
    let mut page = Page::load(&url, Viewport::new(1200, 687)).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    let mut clicked = false;
    while page.title() != "done" && Instant::now() < end {
        page.poll_scripts();
        // The embedder follows the scrolls the page asks for.
        page.take_scroll_request();
        if !clicked && page.title() == "ready" {
            page.pointer_down(50.0, 50.0);
            page.pointer_up(50.0, 50.0);
            clicked = true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let doc = page.document();
    let out = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out"))).expect("#out");
    let (got, want) = (doc.text_content(out), std::fs::read_to_string(dir.join("chrome.txt")).unwrap());
    let differ: Vec<String> =
        got.trim().lines().zip(want.trim().lines()).filter(|(g, w)| g != w).map(|(g, w)| format!("ours:   {g}\nchrome: {w}")).collect();
    assert!(differ.is_empty() && got.trim().lines().count() == want.trim().lines().count(), "{} differ:\n{}", differ.len(), differ.join("\n"));
}
