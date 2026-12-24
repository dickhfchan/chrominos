//! Dexie (an IndexedDB wrapper; `tests/dexie/dexie.js` and `dexie.mjs`,
//! version 4.4.7 as published on npm, Apache-2.0: `LICENSE.dexie`) against
//! Chrome, in a window, a classic worker (`importScripts`) and a module
//! worker (`import`): `tests/dexie/suite.js` opens a database with a
//! schema, writes, queries through indexes (multi-entry, compound),
//! modifies, runs transactions that await native promises, rolls one back,
//! nests one, follows a `liveQuery`, and deletes the database.
//!
//! The expected line is Chrome's: `tests/dexie` served with
//! `python3 -m http.server 8732 --bind 127.0.0.1` and the page opened in
//! headless Chrome through the DevTools protocol, the title read once set.

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const CHROME: &str = "window open=1/friends,kv bulkAdd=3 put=x get={name=ann,age=31,tags=[a,b],id=1} getBy={name=bob,age=25,tags=[b],id=2} above=[ann,cy] anyOf=[1,3] multi=[ann,bob] compound=[ann,bob] orderBy=[cy,bob,ann] filter=2 modify=1 sortBy=[ann,bob,cy] tx=4:readwrite afterTx={k=n,v=4} rollback=4:nope nested=4:1 liveQuery=4,5 delete=1 bulkGet=[ann,undef,undef] toCollection=[ann,cy] each=[22,31,40,50] dexiePromise=1+2 names=true deleteDb=undef exists=false | classic open=1/friends,kv bulkAdd=3 put=x get={name=ann,age=31,tags=[a,b],id=1} getBy={name=bob,age=25,tags=[b],id=2} above=[ann,cy] anyOf=[1,3] multi=[ann,bob] compound=[ann,bob] orderBy=[cy,bob,ann] filter=2 modify=1 sortBy=[ann,bob,cy] tx=4:readwrite afterTx={k=n,v=4} rollback=4:nope nested=4:1 liveQuery=4,5 delete=1 bulkGet=[ann,undef,undef] toCollection=[ann,cy] each=[22,31,40,50] dexiePromise=1+2 names=true deleteDb=undef exists=false | module open=1/friends,kv bulkAdd=3 put=x get={name=ann,age=31,tags=[a,b],id=1} getBy={name=bob,age=25,tags=[b],id=2} above=[ann,cy] anyOf=[1,3] multi=[ann,bob] compound=[ann,bob] orderBy=[cy,bob,ann] filter=2 modify=1 sortBy=[ann,bob,cy] tx=4:readwrite afterTx={k=n,v=4} rollback=4:nope nested=4:1 liveQuery=4,5 delete=1 bulkGet=[ann,undef,undef] toCollection=[ann,cy] each=[22,31,40,50] dexiePromise=1+2 names=true deleteDb=undef exists=false";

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
                            if path.ends_with(".js") || path.ends_with(".mjs") { "text/javascript" } else { "text/html; charset=utf-8" },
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
fn dexie_matches_chrome_in_windows_and_workers() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/dexie");
    let port = serve(dir);
    let url = Url::parse(&format!("http://127.0.0.1:{port}/index.html")).unwrap();
    let mut page = Page::load(&url, Viewport::new(400, 300)).unwrap();
    let end = Instant::now() + Duration::from_secs(90);
    while page.title().is_empty() && Instant::now() < end {
        page.poll_scripts();
        std::thread::sleep(Duration::from_millis(5));
    }
    let title = page.title();
    for (got, want) in title.split(" | ").zip(CHROME.split(" | ")) {
        for (g, w) in got.split(' ').zip(want.split(' ')) {
            assert_eq!(g, w, "first differing step in {:?}", &got[..got.find(' ').unwrap_or(got.len())]);
        }
        assert_eq!(got, want);
    }
    assert_eq!(title, CHROME);
}
