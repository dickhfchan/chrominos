//! A page reaches into a same-origin frame's document (HTML §7.2.3.1,
//! SRS FR-FRAME-1, ADR-0080), against Chrome: it reads the frame's
//! `location`, builds a form in its document, and a blank `<iframe>` it
//! adds there gets `load` as it is inserted, whose handler submits the
//! form, so the frame loads the form's page with the frame's page as its
//! referrer (its `Referer`). Facebook's two-step verification page loads its content
//! into a frame that way (`ControlledReferer`); the frame's `location`
//! threw `SecurityError`, as it does for a frame of another origin, and
//! the frame stayed empty.
//!
//! The expected lines are Chrome's (`tests/sameorigin/chrome*.txt`).

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Serves the pages; `referers` gets each request's path and `Referer`.
fn serve(referers: Arc<Mutex<Vec<(String, String)>>>) -> u16 {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sameorigin");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let dir = dir.clone();
            let referers = referers.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(&stream);
                let mut first = String::new();
                let _ = reader.read_line(&mut first);
                let mut referer = String::new();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).map_or(true, |n| n <= 2) {
                        break;
                    }
                    if let Some(v) = h.strip_prefix("Referer:").or_else(|| h.strip_prefix("referer:")) {
                        referer = v.trim().to_owned();
                    }
                }
                let path = first.split_whitespace().nth(1).unwrap_or("/").split('?').next().unwrap_or("/").trim_start_matches('/').to_owned();
                referers.lock().unwrap().push((path.clone(), referer));
                let body = std::fs::read_to_string(dir.join(&path)).unwrap_or_default();
                let mut out = &stream;
                let _ = write!(out, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            });
        }
    });
    port
}

fn run(page: &str, port: u16) -> String {
    let url = Url::parse(&format!("http://127.0.0.1:{port}/{page}")).unwrap();
    let mut p = Page::load(&url, Viewport::new(800, 600)).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    while p.title() != "done" && Instant::now() < end {
        p.poll_scripts();
        std::thread::sleep(Duration::from_millis(5));
    }
    let doc = p.document();
    doc.descendants(doc.root())
        .find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out")))
        .map_or_else(|| "no #out: the page did not finish".to_owned(), |n| doc.text_content(n))
}

fn check(got: &str, chrome: &str) {
    let want = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sameorigin").join(chrome)).unwrap();
    assert_eq!(got.trim_end(), want.trim_end(), "ours, then Chrome's");
}

#[test]
fn a_page_builds_and_submits_a_form_in_a_same_origin_frame() {
    let referers = Arc::new(Mutex::new(Vec::new()));
    let port = serve(referers.clone());
    check(&run("parent.html", port), "chrome.txt");
    let dest = referers.lock().unwrap().iter().find(|(p, _)| p == "dest.html").map(|(_, r)| r.clone());
    assert_eq!(dest.as_deref(), Some(format!("http://127.0.0.1:{port}/ref.html").as_str()), "the frame's page is the form's referrer");
}

#[test]
fn a_cross_origin_frame_stays_closed() {
    let port = serve(Arc::default());
    check(&run(&format!("parent.html?http://localhost:{port}"), port), "chrome-cross.txt");
}

/// claude.ai shows "Couldn't load this artifact" over a frame that has no
/// document when it has just been added.
#[test]
fn a_loading_frame_has_an_initial_document() {
    let port = serve(Arc::default());
    check(&run(&format!("loading.html?http://localhost:{port}"), port), "chrome-loading.txt");
}

/// A frame's messages to a frame of its own reach it: the page collected
/// them with the ones meant for itself and dropped them, and the
/// spreadsheet inside claude.ai's artifact viewer never heard back.
#[test]
fn a_frame_posts_to_its_own_frames() {
    let port = serve(Arc::default());
    check(&run("relay.html", port), "chrome-relay.txt");
    check(&run(&format!("relay.html?http://localhost:{port}"), port), "chrome-relay.txt");
}
