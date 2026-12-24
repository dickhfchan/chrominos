//! A stylesheet still loading delays the window's `load` event (HTML
//! §4.2.4 "delay the load event", SRS FR-JS-5): its `load` fires first,
//! and the layout `load` listeners read is the styled one. Amazon's
//! carousels insert their sheet from script and measure their cards when
//! the page has loaded; measured unstyled, the cards were their natural
//! content's height and the carousels stretched far too tall.
//!
//! The expected log is Chrome's: `tests/stylesheet-load` served with a
//! server that answers `card.css?ms=300` after 300 ms, loaded in
//! `chrome --headless=new` over the DevTools protocol, `document.title`
//! read after the load.

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const CHROME: &str = "dcl 0 | link load true | window load 1 cards 175/175 viewport 175";

/// Serves `dir` over HTTP on a free port of 127.0.0.1, uncached, its
/// stylesheets 300 ms late.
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
                let mut header = String::new();
                while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
                    header.clear();
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").split(['?', '#']).next().unwrap_or("/").to_owned();
                let body = (!path.contains("..")).then(|| std::fs::read(dir.join(path.trim_start_matches('/'))).ok()).flatten();
                let css = path.ends_with(".css");
                if css {
                    std::thread::sleep(Duration::from_millis(300));
                }
                let mut out = &stream;
                match body {
                    Some(body) => {
                        let _ = write!(
                            out,
                            "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            if css { "text/css" } else { "text/html; charset=utf-8" },
                            body.len()
                        );
                        let _ = out.write_all(&body);
                    }
                    None => {
                        let _ = write!(out, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                }
            });
        }
    });
    port
}

#[test]
fn a_loading_stylesheet_delays_the_window_load_event() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/stylesheet-load");
    let port = serve(dir);
    let url = Url::parse(&format!("http://127.0.0.1:{port}/index.html")).unwrap();
    let mut page = Page::load(&url, Viewport::new(800, 600)).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while page.title().is_empty() && Instant::now() < end {
        page.poll_scripts();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(page.title(), CHROME);
}
