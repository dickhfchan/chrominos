//! Images script loads, with layout read in between, against Chrome: a box
//! sized by its image follows each new size, a box of fixed size keeps
//! its own, and an image outside the document changes nothing on the
//! page until it is inserted. An image's data discards the layout only
//! when a box's image changes size (NFR-PERF-35): Facebook's feed forced
//! 554 whole-page layouts in one session for images arriving.
//!
//! The expected lines are Chrome's (`tests/imglayout/chrome.txt`, the same
//! files served over HTTP and read over DevTools once the title was
//! `done`).

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn serve(dir: PathBuf) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let dir = dir.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).map_or(true, |n| n <= 2) {
                        break;
                    }
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").split(['?', '#']).next().unwrap_or("/").trim_start_matches('/').to_owned();
                let (ctype, body) = match std::fs::read(dir.join(&path)) {
                    Ok(b) if path.ends_with(".png") => ("image/png", b),
                    Ok(b) => ("text/html; charset=utf-8", b),
                    Err(_) => ("text/plain", Vec::new()),
                };
                let mut out = &stream;
                let _ = write!(out, "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = out.write_all(&body);
            });
        }
    });
    port
}

#[test]
fn images_size_their_boxes_as_in_chrome() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/imglayout");
    let port = serve(dir.clone());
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
    for (g, w) in got.lines().zip(want.lines()) {
        assert_eq!(g, w, "first differing case");
    }
    assert_eq!(got.trim_end(), want.trim_end());
}
