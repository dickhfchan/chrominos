//! `fetch()`'s request modes (Fetch §5.3, §4.1), against Chrome: what
//! script sees of same-origin, CORS and `no-cors` responses within one
//! origin and across two. A `no-cors` request to another origin succeeds
//! with an opaque response whatever that origin allows, and a
//! `same-origin` one is refused there. The mode was ignored (every request
//! was `cors`), so Facebook's `no-cors` requests to its gateway failed.
//!
//! The expected lines are Chrome's (`tests/fetchmode/chrome.txt`, the page
//! served by the same two servers, ports written `PORT` and `XPORT`).

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::time::{Duration, Instant};

/// A server on a free port, as the Chrome oracle's: `/index.html` (with
/// `{{X}}` replaced by `cross`), `/headers` (the request's `Referer`,
/// `Origin` and `Sec-Fetch-*` headers, `-` when absent, readable by any
/// origin), `/echo` (the request line and body, readable by no other),
/// anything else 404.
fn serve(page: String, cross: Option<String>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (page, cross) = (page.clone(), cross.clone());
            std::thread::spawn(move || {
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                let mut headers = Vec::new();
                let mut length = 0;
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).map_or(true, |n| n <= 2) {
                        break;
                    }
                    let h = h.trim_end().to_owned();
                    if let Some((k, v)) = h.split_once(':') {
                        let k = k.trim().to_ascii_lowercase();
                        if k == "content-length" {
                            length = v.trim().parse().unwrap_or(0);
                        }
                        headers.push(format!("{k}: {}", v.trim()));
                    }
                }
                let mut body = vec![0; length];
                let _ = reader.read_exact(&mut body);
                let mut parts = line.split_whitespace();
                let method = parts.next().unwrap_or("GET").to_owned();
                let path = parts.next().unwrap_or("/").split(['?', '#']).next().unwrap_or("/").to_owned();
                let seen = |h: &str| headers.iter().find_map(|l| l.strip_prefix(&format!("{h}: ")).map(str::to_owned)).unwrap_or_else(|| "-".into());
                let target = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let body = String::from_utf8_lossy(&body).into_owned();
                let (status, allow, text) = match path.as_str() {
                    "/index.html" => ("200 OK", false, page.replace("{{X}}", cross.as_deref().unwrap_or(""))),
                    "/headers" => {
                        let lines: Vec<String> = ["referer", "origin", "sec-fetch-site", "sec-fetch-mode", "sec-fetch-dest", "sec-fetch-user", "cookie"]
                            .iter()
                            .map(|h| format!("{h}: {}", seen(h)))
                            .collect();
                        ("200 OK", true, format!("<!DOCTYPE html><title>headers</title><pre id=h>{method} {target} {body}\n{}</pre>", lines.join("\n")))
                    }
                    "/echo" => ("200 OK", false, format!("<!DOCTYPE html><title>done</title><pre id=out>{method} {target} {body}</pre>")),
                    _ => ("404 Not Found", false, String::new()),
                };
                let ctype = "text/html; charset=utf-8";
                let text = if method == "HEAD" { String::new() } else { text };
                let allow = if allow { "Access-Control-Allow-Origin: *\r\n" } else { "" };
                let mut out = &stream;
                let _ = write!(
                    out,
                    "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\n{allow}Cache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
            });
        }
    });
    port
}

#[test]
fn fetch_modes_are_chromes() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fetchmode");
    let page = std::fs::read_to_string(dir.join("index.html")).unwrap();
    let xport = serve(page.clone(), None);
    let port = serve(page, Some(format!("http://127.0.0.1:{xport}")));
    let url = Url::parse(&format!("http://127.0.0.1:{port}/index.html")).unwrap();
    let mut p = Page::load(&url, Viewport::new(800, 600)).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    while p.title() != "done" && Instant::now() < end {
        p.poll_scripts();
        std::thread::sleep(Duration::from_millis(5));
    }
    let doc = p.document();
    let out = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out"))).expect("#out");
    let got = doc.text_content(out).replace(&format!(":{xport}"), ":XPORT").replace(&format!(":{port}"), ":PORT");
    let want = std::fs::read_to_string(dir.join("chrome.txt")).unwrap();
    for (g, w) in got.lines().zip(want.lines()) {
        assert_eq!(g, w, "first differing case");
    }
    assert_eq!(got.trim_end(), want.trim_end());
}
