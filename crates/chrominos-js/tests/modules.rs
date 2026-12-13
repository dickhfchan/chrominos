//! Module scripts, import maps, dynamic `import()` and `import.meta`,
//! against Chrome (SRS FR-JS-1, FR-JS-29, ADR-0068): each page in
//! `tests/modules/pages` is served over HTTP (Chrome loads no module
//! script from file://) and loaded with its source; the `data-log` its
//! scripts leave on `<html>`, and the rest of the document, are compared
//! with what Chrome ended with.
//!
//! `tests/modules/expected.json` is recorded from Chrome by
//! `scripts/page-oracle.py modules`.

use chrominos_js::{ScriptOptions, outer_html, start_session};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};

/// Serves `dir` over HTTP on a free port of 127.0.0.1 (GET only, a 404
/// for what is not there), as Python's http.server does for the oracle.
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
                // The rest of the request head.
                let mut header = String::new();
                while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
                    header.clear();
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").split(['?', '#']).next().unwrap_or("/").to_owned();
                let file = dir.join(path.trim_start_matches('/'));
                let body = (!path.contains("..")).then(|| std::fs::read(&file).ok()).flatten();
                let mut out = &stream;
                match body {
                    Some(body) => {
                        let mime = match file.extension().and_then(|e| e.to_str()) {
                            Some("html") => "text/html; charset=utf-8",
                            Some("js" | "mjs") => "text/javascript",
                            Some("json") => "application/json",
                            _ => "application/octet-stream",
                        };
                        let _ = write!(out, "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                        let _ = out.write_all(&body);
                    }
                    None => {
                        let _ = write!(out, "HTTP/1.1 404 Not Found\r\nContent-Type: text/html\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found");
                    }
                }
            });
        }
    });
    port
}

#[test]
fn module_scripts_match_chrome() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/modules");
    let expected: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("expected.json")).unwrap()).unwrap();
    let port = serve(dir.join("pages"));
    let mut failures = Vec::new();
    let pages = expected["pages"].as_object().unwrap();
    for (name, want) in pages {
        let html = std::fs::read_to_string(dir.join("pages").join(name)).unwrap();
        let url = url::Url::parse(&format!("http://127.0.0.1:{port}/{name}")).unwrap();
        let mut doc = chrominos_html::parse_with_scripting(&html, true);
        let opts = ScriptOptions { source: Some(html.as_str().into()), ..ScriptOptions::default() };
        let (_, session) = start_session(&mut doc, Some(&url), &opts);
        // Let timers set after load run (top-level await waits on one),
        // and workers answer: up to five seconds (QuickJS debug builds are slow), until the page matches.
        let want = want.as_str().unwrap();
        let ours = |doc: &chrominos_dom::Document| outer_html(doc, doc.document_element().unwrap()).replace(&format!("http://127.0.0.1:{port}/"), "./");
        if let Some(s) = &session {
            for _ in 0..100 {
                s.poll(&mut doc);
                if ours(&doc) == want {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
        let ours = ours(&doc);
        if ours != want {
            failures.push(format!("{name}\n    chrome:    {want}\n    chrominos: {ours}"));
        }
    }
    assert!(failures.is_empty(), "{} of {} module pages differ from Chrome:\n{}", failures.len(), pages.len(), failures.join("\n"));
}
