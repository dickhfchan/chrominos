//! A response read as it arrives, against Chrome: `fetch()` bodies through
//! `getReader()`, async iteration and `TextDecoderStream`, `text()`, and
//! `XMLHttpRequest` progress, over a chunked body sent in timed pieces
//! with two- and three-byte characters split across them. Facebook's feed
//! reads its GraphQL parts this way (JSON objects between CRLFs).
//!
//! Read in the window's way of loading (the responses arrive while the
//! page is in use), set for this whole test binary.
//!
//! The expected lines are Chrome's (`tests/streamfetch/chrome.txt`, the
//! page served the same way and read over DevTools once its title was
//! `done`).

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::time::{Duration, Instant};

/// The body's pieces, sent 150 ms apart.
const PIECES: [&[u8]; 5] = [b"{\"n\":1,\"s\":\"a\"}\r\n", b"{\"n\":2,\"s\":\"\xc3", b"\xa9\"}\r\n{\"n\":3,\"s\":\"z\"}\r\n", b"{\"n\":4,\"s\":\"\xe2\x82", b"\xac\"}"];

fn serve(page: String) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let page = page.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                let mut length = 0;
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).map_or(true, |n| n <= 2) {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':')
                        && k.trim().eq_ignore_ascii_case("content-length")
                    {
                        length = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0; length];
                let _ = reader.read_exact(&mut body);
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let mut out = &stream;
                if path.starts_with("/stream") {
                    let _ = write!(
                        out,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nTransfer-Encoding: chunked\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
                    );
                    for p in PIECES {
                        let _ = write!(out, "{:x}\r\n", p.len());
                        let _ = out.write_all(p);
                        let _ = out.write_all(b"\r\n");
                        let _ = out.flush();
                        std::thread::sleep(Duration::from_millis(150));
                    }
                    let _ = out.write_all(b"0\r\n\r\n");
                } else {
                    let _ = write!(
                        out,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                        page.len()
                    );
                }
            });
        }
    });
    port
}

#[test]
fn streamed_bodies_are_read_as_chrome_reads_them() {
    chrominos_engine::set_interactive_loads(true);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/streamfetch");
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
    for (g, w) in got.lines().zip(want.lines()) {
        assert_eq!(g, w, "first differing case");
    }
    assert_eq!(got.trim_end(), want.trim_end());
}
