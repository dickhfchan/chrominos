//! A worker's scripts are requested with the metadata Chrome sends
//! (Fetch §3.1.7, HTML §10.2.4): `Sec-Fetch-Dest: worker`, mode
//! `same-origin` and the starting document as `Referer` for the worker's
//! own script, `cors` for a module worker's imports, `script`/`no-cors`
//! for `importScripts`. They went out as page loads, and Facebook's
//! server refused its module worker's script (400).
//!
//! The expected lines are Chrome's (`tests/worker-headers/chrome.txt`):
//! the same files behind a server that logs these headers, opened with
//! `chrome --headless=new --virtual-time-budget=3000 --dump-dom`.

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Serves `dir`, logging each request with a query: the query, then the
/// headers this test checks.
fn serve(dir: PathBuf, log: Arc<Mutex<Vec<String>>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (dir, log) = (dir.clone(), Arc::clone(&log));
            std::thread::spawn(move || {
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                let mut seen = Vec::new();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).map_or(true, |n| n <= 2) {
                        break;
                    }
                    if let Some((k, v)) = h.trim_end().split_once(':') {
                        seen.push((k.trim().to_ascii_lowercase(), v.trim().to_owned()));
                    }
                }
                let target = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                if !query.is_empty() {
                    let get = |k: &str| seen.iter().find(|(n, _)| n == k).map_or("-", |(_, v)| v.as_str()).to_owned();
                    let fields: Vec<String> = ["sec-fetch-dest", "sec-fetch-mode", "sec-fetch-site", "referer"].iter().map(|k| format!("{k}={}", get(k))).collect();
                    log.lock().unwrap().push(format!("{query} {}", fields.join(" ")));
                }
                let body = (!path.contains("..")).then(|| std::fs::read(dir.join(path.trim_start_matches('/'))).ok()).flatten();
                let mut out = &stream;
                match body {
                    Some(body) => {
                        let ctype = if path.ends_with(".js") { "text/javascript" } else { "text/html; charset=utf-8" };
                        let _ = write!(out, "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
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
fn worker_scripts_carry_chromes_request_metadata() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/worker-headers");
    let log = Arc::new(Mutex::new(Vec::new()));
    let port = serve(dir.clone(), Arc::clone(&log));
    let url = Url::parse(&format!("http://127.0.0.1:{port}/page.html")).unwrap();
    let mut page = Page::load(&url, Viewport::new(400, 300)).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    while page.title() != "done" && Instant::now() < end {
        page.poll_scripts();
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut got = log.lock().unwrap().clone();
    got.sort();
    let got = got.join("\n").replace(&format!("127.0.0.1:{port}"), "127.0.0.1:PORT");
    let want = std::fs::read_to_string(dir.join("chrome.txt")).unwrap();
    assert_eq!(got.trim_end(), want.trim_end());
}
