//! The names a page finds (SRS FR-JS-36): the window's own properties and
//! every interface's members, statics and prototype, with the kind of each
//! (`tests/globals/globals.html`), against Chrome's
//! (`globals.chrome.txt`). What differs is a known list
//! (`globals.missing.txt`), so the gap is measured, shrinks on purpose,
//! and a name lost, or one added that Chrome does not have, shows.

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

fn serve(page: String) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let page = page.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(&stream);
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).map_or(true, |n| n <= 2) {
                        break;
                    }
                }
                let mut out = &stream;
                let _ = write!(out, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
            });
        }
    });
    port
}

/// `globals.html`'s lines: `owner=name:kind name:kind…`, by owner.
fn names_by_owner(text: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(owner, names)| (owner.to_owned(), names.split(' ').filter_map(|n| n.rsplit_once(':')).map(|(n, k)| (n.to_owned(), k.to_owned())).collect()))
        .collect()
}

/// The names Chrome has and we do not are exactly `globals.missing.txt`'s
/// (`owner: names`; `+name` is one only we have, `name:kind` one of
/// another kind, as `globals.html` writes kinds; an interface we lack
/// altogether is on the `window` line). `CHROMINOS_PROBE_GAPS=1` rewrites
/// the list; `CHROMINOS_PROBE_OUT=DIR` keeps our lines.
#[test]
fn the_names_a_page_finds_are_chromes_but_for_a_known_list() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/globals");
    let want = names_by_owner(&std::fs::read_to_string(dir.join("globals.chrome.txt")).unwrap());
    let port = serve(std::fs::read_to_string(dir.join("globals.html")).unwrap());
    let url = Url::parse(&format!("http://127.0.0.1:{port}/globals.html")).unwrap();
    let mut page = Page::load(&url, Viewport::new(1200, 687)).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    while page.title() != "done" && Instant::now() < end {
        page.poll_scripts();
        std::thread::sleep(Duration::from_millis(5));
    }
    let doc = page.document();
    let out = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out"))).expect("#out");
    let got = doc.text_content(out);
    if let Some(to) = std::env::var_os("CHROMINOS_PROBE_OUT") {
        let _ = std::fs::write(Path::new(&to).join("globals.txt"), &got);
    }
    let have = names_by_owner(&got);
    let mut list = String::new();
    for (owner, names) in &want {
        let Some(ours) = have.get(owner) else { continue }; // the window's line says the interface is missing
        let mut differ: Vec<String> = names
            .iter()
            .filter_map(|(n, kind)| match ours.get(n) {
                None => Some(n.clone()),
                Some(k) if k != kind => Some(format!("{n}:{k}")),
                Some(_) => None,
            })
            .collect();
        differ.extend(ours.keys().filter(|n| !names.contains_key(*n)).map(|n| format!("+{n}")));
        if !differ.is_empty() {
            list.push_str(&format!("{owner}: {}\n", differ.join(" ")));
        }
    }
    let file = dir.join("globals.missing.txt");
    if std::env::var_os("CHROMINOS_PROBE_GAPS").is_some() {
        std::fs::write(&file, &list).unwrap();
    }
    let known = std::fs::read_to_string(&file).unwrap_or_default();
    let changed: Vec<&str> = list.lines().filter(|l| !known.lines().any(|k| k == *l)).chain(known.lines().filter(|k| !list.lines().any(|l| l == *k))).collect();
    assert!(changed.is_empty(), "not as globals.missing.txt says:\n{}", changed.join("\n"));
}
