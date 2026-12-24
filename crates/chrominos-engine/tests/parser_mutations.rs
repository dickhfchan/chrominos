//! The HTML parser's insertions are DOM insertions: MutationObservers
//! hear of each, before the parser runs the next script (DOM §4.2.3,
//! HTML §13.2.6.4.4), as in Chrome. Facebook's bootstrap watches `<html>`
//! this way to attach `load` listeners to its async scripts; without the
//! records its loader never learned they had loaded, and the feed's posts
//! stayed placeholders.
//!
//! The expected log is Chrome's: `tests/parser-mutations` served with
//! `python3 -m http.server 8794 --bind 127.0.0.1` and
//! `chrome --headless=new --virtual-time-budget=3000 --dump-dom
//! http://127.0.0.1:8794/index.html`.

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const CHROME: &str = "SCRIPT<HEAD,SCRIPT<HEAD,SCRIPT<HEAD,META#m<HEAD,SCRIPT<HEAD,inline1,BODY<HTML,DIV#d<BODY,P#p<DIV,SCRIPT<BODY,inline2,SPAN#s<BODY,SCRIPT<BODY | ABM! ab";

/// Serves `dir` over HTTP on a free port of 127.0.0.1, uncached.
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
                let mut out = &stream;
                match body {
                    Some(body) => {
                        let _ = write!(
                            out,
                            "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            if path.ends_with(".js") { "text/javascript" } else { "text/html; charset=utf-8" },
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
fn parser_insertions_reach_mutation_observers_before_the_next_script() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parser-mutations");
    let port = serve(dir);
    let url = Url::parse(&format!("http://127.0.0.1:{port}/index.html")).unwrap();
    let mut page = Page::load(&url, Viewport::new(400, 300)).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while page.title().is_empty() && Instant::now() < end {
        page.poll_scripts();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(page.title(), CHROME);
}
