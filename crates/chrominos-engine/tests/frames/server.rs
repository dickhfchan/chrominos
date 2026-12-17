//! The test server of the navigation probes (`nav*.html`), shared by the
//! engine's tests and the Chrome oracle (chrominos-devtools' tests): the
//! fixtures over HTTP on two ports of 127.0.0.1 (two origins; `{{X}}` in a
//! page is the second's origin), `/echo` answering with the request, and
//! a log of the requests, which the probes' `<probe>.requests.txt` holds
//! as Chrome made them. `/headers` answers with the request's
//! `Referer`, `Origin`, `Sec-Fetch-*` and `Cookie` headers, one a line
//! (`name: value`, `-` when absent), in a page's `<pre id=h>`, and lets
//! any origin read it (`Access-Control-Allow-Origin`). `/seen?X` answers
//! with the `Sec-Fetch-User` (or `-`) of the last `/headers?X` request.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The two servers' ports, and their request log.
pub struct Site {
    pub port: u16,
    pub xport: u16,
    log: Arc<Mutex<Vec<String>>>,
}

impl Site {
    /// Serves `dir` on two free ports.
    pub fn start(dir: PathBuf) -> Self {
        let log = Arc::new(Mutex::new(Vec::new()));
        let a = TcpListener::bind("127.0.0.1:0").unwrap();
        let x = TcpListener::bind("127.0.0.1:0").unwrap();
        let (port, xport) = (a.local_addr().unwrap().port(), x.local_addr().unwrap().port());
        for (listener, tag) in [(a, "a"), (x, "x")] {
            let (dir, log) = (dir.clone(), Arc::clone(&log));
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let (dir, log) = (dir.clone(), Arc::clone(&log));
                    std::thread::spawn(move || answer(&stream, &dir, &log, tag, xport));
                }
            });
        }
        Self { port, xport, log }
    }

    /// `text` with the ports as `PORT` and `XPORT`.
    pub fn normalize(&self, text: &str) -> String {
        text.replace(&format!("127.0.0.1:{}", self.port), "127.0.0.1:PORT").replace(&format!("127.0.0.1:{}", self.xport), "127.0.0.1:XPORT")
    }

    /// The requests so far, sorted (frames load in parallel), one a line:
    /// server, method, path and query, body, and the `Content-Type`,
    /// `Origin` and `Referer` headers.
    pub fn requests(&self) -> String {
        let mut lines: Vec<String> = self.log.lock().unwrap().iter().filter(|l| !l.starts_with('#')).map(|l| self.normalize(l)).collect();
        lines.sort();
        lines.join("\n")
    }
}

fn answer(stream: &std::net::TcpStream, dir: &std::path::Path, log: &Mutex<Vec<String>>, tag: &str, xport: u16) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() || line.is_empty() {
        return;
    }
    let (mut length, mut ty, mut origin, mut referer) = (0usize, None, None, None);
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut header = String::new();
    while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
        if let Some((k, v)) = header.split_once(':') {
            let v = v.trim().to_owned();
            seen.push((k.trim().to_ascii_lowercase(), v.clone()));
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => length = v.parse().unwrap_or(0),
                "content-type" => ty = Some(v),
                "origin" => origin = Some(v),
                "referer" => referer = Some(v),
                _ => {}
            }
        }
        header.clear();
    }
    let mut body = vec![0; length];
    if reader.read_exact(&mut body).is_err() {
        return;
    }
    let body = String::from_utf8_lossy(&body).into_owned();
    let mut words = line.split_whitespace();
    let method = words.next().unwrap_or("GET").to_owned();
    let target = words.next().unwrap_or("/").to_owned();
    let path = target.split(['?', '#']).next().unwrap_or("/").to_owned();
    if path != "/favicon.ico" {
        let or = |v: Option<String>| v.unwrap_or_else(|| "-".into());
        log.lock().unwrap().push(format!(
            "{tag} {method} {target} body={body:?} type={} origin={} referer={}",
            or(ty),
            or(origin),
            or(referer)
        ));
    }
    let page = if path == "/seen" {
        let asked = format!("# {} ", target.replacen("/seen", "/headers", 1));
        let seen = log.lock().unwrap().iter().rev().find_map(|l| l.strip_prefix(&asked).map(str::to_owned));
        Some(seen.unwrap_or_else(|| "none".into()).into_bytes())
    } else if path == "/headers" {
        let user = seen.iter().find(|(k, _)| k == "sec-fetch-user").map_or("-", |(_, v)| v.as_str());
        log.lock().unwrap().push(format!("# {target} {user}"));
        let lines: Vec<String> = ["referer", "origin", "sec-fetch-site", "sec-fetch-mode", "sec-fetch-dest", "sec-fetch-user", "cookie"]
            .iter()
            .map(|h| format!("{h}: {}", seen.iter().find(|(k, _)| k == h).map_or("-", |(_, v)| v.as_str())))
            .collect();
        let text = format!("{method} {target} {body}\n{}", lines.join("\n")).replace('&', "&amp;").replace('<', "&lt;");
        Some(format!("<!DOCTYPE html><title>headers</title><pre id=h>{text}</pre>").into_bytes())
    } else if path == "/echo" {
        let text = format!("{method} {target} {body}").replace('&', "&amp;").replace('<', "&lt;");
        Some(format!("<!DOCTYPE html><title>done</title><pre id=out>{text}</pre>").into_bytes())
    } else {
        (!path.contains("..")).then(|| std::fs::read(dir.join(path.trim_start_matches('/'))).ok()).flatten().map(|b| {
            String::from_utf8_lossy(&b).replace("{{X}}", &format!("http://127.0.0.1:{xport}")).into_bytes()
        })
    };
    let mut out = stream;
    match page {
        Some(page) => {
            let _ = write!(
                out,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n",
                if path == "/headers" { "Access-Control-Allow-Origin: *\r\n" } else { "" },
                page.len()
            );
            let _ = out.write_all(&page);
        }
        None => {
            let _ = write!(out, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    }
}
