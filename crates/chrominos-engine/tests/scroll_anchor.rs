//! Scroll anchoring for the viewport (CSS Scroll Anchoring 1; SRS
//! FR-LAYOUT-22), against Chrome: the view stays on what it shows when
//! content above it changes height, is removed or added; not at offset
//! zero, and not for content under `overflow-anchor: none`. Without it
//! Facebook's feed slid several posts on whenever posts far above were
//! swapped for placeholders.
//!
//! The expected lines are Chrome's (`tests/scrollanchor/chrome.txt`).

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

/// Loads a probe, clicks to start it, scrolls where its title asks (as
/// the window does for the user), and returns its lines.
fn anchored(file: &str) -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scrollanchor");
    let port = serve(std::fs::read_to_string(dir.join(file)).unwrap());
    let url = Url::parse(&format!("http://127.0.0.1:{port}/{file}")).unwrap();
    let mut page = Page::load(&url, Viewport::new(1200, 774)).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    let (mut clicked, mut asked) = (false, String::new());
    while page.title() != "done" && Instant::now() < end {
        page.poll_scripts();
        let title = page.title();
        if !clicked && title == "ready" {
            page.pointer_down(50.0, 50.0);
            page.pointer_up(50.0, 50.0);
            clicked = true;
        }
        // The embedder follows the scrolls the page asks for.
        page.take_scroll_request();
        if title != asked
            && let Some(y) = title.strip_prefix("scroll:").and_then(|y| y.parse::<f32>().ok())
        {
            page.set_viewport_scroll(0.0, y);
            asked = title;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let doc = page.document();
    let out = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out"))).expect("#out");
    doc.text_content(out)
}

#[test]
fn the_viewport_is_anchored_as_chromes() {
    let want = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scrollanchor/chrome.txt")).unwrap();
    assert_eq!(anchored("index.html").trim(), want.trim());
}

/// An anchor replaced in the task that moved it is stood in for by the
/// box around it (`gone.html`): Facebook re-renders a post in view while
/// it drops posts far above. The lines are Chrome's too.
#[test]
fn a_replaced_anchor_is_followed_by_the_box_around_it() {
    assert_eq!(anchored("gone.html").trim(), "scrolled | scrollY=2800 | p8.top=-100\nanchor replaced | scrollY=2600 | p8.top=-100");
}
