//! Same-origin frames (ADR-0070, SRS FR-FRAME-2): the parent's scripts
//! read and change a same-origin frame's document, and the frame shows
//! what they wrote; another origin's document stays out of reach.
//!
//! `tests/frames/parent.html` logs what its scripts see into its title.
//! The expected log is Chrome's: the directory served with
//! `python3 -m http.server 8765 --bind 127.0.0.1` and
//! `chrome --headless=new --virtual-time-budget=5000 --dump-dom
//! http://127.0.0.1:8765/parent.html`. The frames load in parallel, so
//! the log's parts are compared in any order.

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Chrome's log for `parent.html`.
const CHROME: &str = "f:true,true,/child.html,hello,child,true,true,true,true,complete,true,false | form:1,true | x:true,object | nav:child2,/child2.html?a=1,second | kept:2,child2";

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
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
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

fn sorted(log: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = log.split(" | ").collect();
    parts.sort_unstable();
    parts
}

#[test]
fn same_origin_frames_are_the_parents_to_read_and_write() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames");
    let port = serve(dir);
    let url = Url::parse(&format!("http://127.0.0.1:{port}/parent.html")).unwrap();
    let mut page = Page::load(&url, Viewport::new(400, 300)).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while page.title().is_empty() && Instant::now() < end {
        page.poll_scripts();
        std::thread::sleep(Duration::from_millis(10));
    }
    let title = page.title();
    if chrominos_js::same_origin_frames() {
        assert_eq!(sorted(&title), sorted(CHROME), "{title}");
        // The frame shows the page it was navigated to by the form the
        // parent's script submitted in it.
        let shot = page.render_viewport(0.0).unwrap();
        let at = ((50 * shot.width() + 100) * 4) as usize;
        assert_eq!(&shot.data()[at..at + 4], &[0, 0, 255, 255], "the frame shows child2.html");
    } else {
        // QuickJS keeps every frame out of reach (ADR-0070).
        assert!(title.is_empty() || title.contains("x:true,object"), "{title}");
    }
}
