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
const CHROME: &str = "f:true,true,/child.html,hello,child,true,true,true,true,complete,true,false | inner:1,2,true | x:true,object | later:1 | nav:child2,/child2.html?a=1,second";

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
                let target = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let path = target.split(['?', '#']).next().unwrap_or("/").to_owned();
                // `?ms=N`: the answer comes N ms late.
                if let Some(ms) = target.split(['?', '&']).find_map(|p| p.strip_prefix("ms=")).and_then(|v| v.parse::<u64>().ok()) {
                    std::thread::sleep(Duration::from_millis(ms));
                }
                let body = (!path.contains("..")).then(|| std::fs::read(dir.join(path.trim_start_matches('/'))).ok()).flatten();
                let mut out = &stream;
                match body {
                    Some(body) => {
                        let _ = write!(
                            out,
                            "HTTP/1.1 200 OK\r\nContent-Type: {}; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            if path.ends_with(".js") {
                                "text/javascript"
                            } else if path.ends_with(".css") {
                                "text/css"
                            } else {
                                "text/html"
                            },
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

/// Loads `page` from `dir` and waits until its scripts set the title to
/// `done`; returns the text of its `#out` element, the server's port as
/// `PORT`.
fn probe_output(dir: PathBuf, page: &str) -> String {
    let port = serve(dir);
    let url = Url::parse(&format!("http://127.0.0.1:{port}/{page}")).unwrap();
    let mut page = Page::load(&url, Viewport::new(1200, 774)).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    while page.title() != "done" && Instant::now() < end {
        page.poll_scripts();
        std::thread::sleep(Duration::from_millis(5));
    }
    let doc = page.document();
    let out = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out"))).expect("#out");
    doc.text_content(out).replace(&format!("127.0.0.1:{port}"), "127.0.0.1:PORT")
}

/// Compares `<probe>.html`'s lines with Chrome's in `<probe>.chrome.txt`,
/// allowing the lines in `gaps` and in `<probe>.gaps.txt` (ours where we
/// still differ, ADR-0070 "what remains"; each must still be ours).
fn check_probe(probe: &str, gaps: &[&str]) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames");
    let expected = std::fs::read_to_string(dir.join(format!("{probe}.chrome.txt"))).unwrap();
    let got = probe_output(dir.clone(), &format!("{probe}.html"));
    let file = std::fs::read_to_string(dir.join(format!("{probe}.gaps.txt"))).unwrap_or_default();
    let gaps: Vec<&str> = gaps.iter().copied().chain(file.lines().filter(|l| !l.is_empty())).collect();
    compare_probe(probe, &expected, &got, &gaps);
}

/// The comparison of [`check_probe`]: line by line.
fn compare_probe(probe: &str, expected: &str, got: &str, gaps: &[&str]) {
    // `CHROMINOS_PROBE_OUT=<dir>`: our lines go to `<dir>/<probe>.txt`.
    if let Some(to) = std::env::var_os("CHROMINOS_PROBE_OUT") {
        let _ = std::fs::write(Path::new(&to).join(format!("{probe}.txt")), got);
    }
    // Our own frames in a stack (a known gap) without their lines, which
    // move with every change to the prelude.
    let got = without_prelude_lines(got);
    let ours: Vec<&str> = got.lines().collect();
    let want: Vec<&str> = expected.lines().collect();
    // Lines named `key=value`, each key once: matched by key, so a section
    // with fewer lines does not shift the rest; else line by line.
    let key = |l: &str| l.split_once('=').map(|(k, _)| k.to_owned());
    let keys: Vec<Option<String>> = want.iter().map(|l| key(l)).collect();
    let keyed = keys.iter().all(Option::is_some) && keys.iter().collect::<std::collections::HashSet<_>>().len() == keys.len();
    let mine: std::collections::HashMap<String, &str> = if keyed { ours.iter().rev().filter_map(|l| Some((key(l)?, *l))).collect() } else { Default::default() };
    let pairs: Vec<(&str, String)> = want
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let have = if keyed {
                let k = keys[i].clone().unwrap_or_default();
                mine.get(&k).map_or_else(|| format!("(missing) {k}"), |h| (*h).to_owned())
            } else {
                ours.get(i).map_or_else(|| "(missing)".to_owned(), |h| (*h).to_owned())
            };
            (*w, have)
        })
        .collect();
    let extra: Vec<&str> = if keyed {
        let known: std::collections::HashSet<&String> = keys.iter().flatten().collect();
        ours.iter().copied().filter(|l| key(l).is_none_or(|k| !known.contains(&k))).collect()
    } else {
        ours.get(want.len()..).map(<[&str]>::to_vec).unwrap_or_default()
    };
    // `CHROMINOS_PROBE_GAPS=1`: the lines that differ go to the gaps file.
    if std::env::var_os("CHROMINOS_PROBE_GAPS").is_some() {
        let differing: Vec<&str> = pairs.iter().filter(|(w, h)| w != h).map(|(_, h)| h.as_str()).chain(extra.iter().copied()).collect();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames");
        let file = dir.join(format!("{probe}.gaps.txt"));
        let _ = if differing.is_empty() { std::fs::remove_file(file) } else { std::fs::write(file, differing.join("\n") + "\n") };
    }
    let mut diffs: Vec<String> = pairs
        .iter()
        .filter(|(w, h)| w != h && !gaps.contains(&h.as_str()))
        .map(|(w, h)| format!("Chrome: {w}\n  ours: {h}"))
        .collect();
    diffs.extend(extra.iter().filter(|l| !gaps.contains(l)).map(|l| format!("extra line: {l}")));
    // A gap closed: its line leaves the list.
    for gap in gaps {
        assert!(pairs.iter().any(|(_, h)| h == gap) || extra.contains(gap), "{gap:?} is no longer ours: take it off the known gaps");
    }
    assert!(diffs.is_empty(), "{probe}: {} differences from Chrome:\n{}", diffs.len(), diffs.join("\n"));
}

/// `text` with `chrominos:prelude.js:L:C` read as `chrominos:prelude.js`.
fn without_prelude_lines(text: &str) -> String {
    const AT: &str = "chrominos:prelude.js";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(AT) {
        out.push_str(&rest[..i + AT.len()]);
        rest = rest[i + AT.len()..].trim_start_matches(|c: char| c == ':' || c.is_ascii_digit());
    }
    out.push_str(rest);
    out
}

/// Where Chrominos still differs from Chrome's lines (ADR-0070, "what
/// remains"): a frame with a URL inside a same-origin frame's document is
/// not yet held by the top-level page, so its window is the cross-context
/// proxy (its `parent` is the top window, and it has no document).
const KNOWN_GAPS: &[&str] = &[];

/// What a script sees of same-origin frames' windows (`probe.html`): a
/// blank frame, a frame without scripts, one whose scripts run, nested
/// frames, messages both ways, objects across realms and a removed frame.
/// Each window is a realm of its own, as in Chrome (ADR-0070). The
/// expected lines are Chrome's, recorded by `record_frame_probe`
/// (chrominos-devtools' tests, which drive Chrome over the DevTools
/// protocol) into `probe.chrome.txt`.
#[test]
fn same_origin_frame_windows_are_chromes() {
    if !chrominos_js::same_origin_frames() {
        return; // QuickJS keeps frames isolated (ADR-0070)
    }
    check_probe("probe", KNOWN_GAPS);
}

/// What a parent reads of a same-origin frame's document and window
/// (`docprobe.html`, a frame without scripts held in the parent's tree):
/// its URL, referrer, cookies, focus, `location`, navigation timing, and
/// its own styles and layout at the `<iframe>`'s size. Chrome's lines are
/// in `docprobe.chrome.txt`.
#[test]
fn a_held_frames_document_reads_as_chromes() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    check_probe("docprobe", &[]);
}

/// A click in a same-origin frame whose scripts run in the parent's
/// runtime (ADR-0070) reaches the frame's listeners, as a trusted click
/// at the element under the pointer.
#[test]
fn clicks_in_a_same_origin_frame_reach_its_scripts() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    let port = serve(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames"));
    let url = Url::parse(&format!("http://127.0.0.1:{port}/click.html")).unwrap();
    let mut page = Page::load(&url, Viewport::new(400, 300)).unwrap();
    // Clicks until the frame has loaded and its listener has run.
    let end = Instant::now() + Duration::from_secs(20);
    while page.title() != "clicked,b,true" && Instant::now() < end {
        page.poll_scripts();
        page.pointer_down(50.0, 50.0);
        page.pointer_up(50.0, 50.0);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(page.title(), "clicked,b,true");
}

/// The page's URL state stays its own while same-origin frames' windows
/// run timers, events and messages (`history.html`): `pushState` and
/// `replaceState` with relative and absolute same-origin URLs, `location`,
/// `document.URL`, `baseURI` and URL resolution. Chrome's lines are in
/// `history.chrome.txt`.
#[test]
fn the_pages_url_state_is_its_own_beside_frame_windows() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    check_probe("history", &[]);
}

/// Web Animations as `document.timeline` implies them (`animations.html`):
/// `Animation`, `KeyframeEffect`, `Element.animate`, `getAnimations`, their
/// states, promises and events on the page's clock. Chrome's lines are in
/// `animations.chrome.txt`.
#[test]
fn web_animations_time_as_chromes() {
    check_probe("animations", &[]);
}

/// A same-origin frame's scripts as its parser reaches them
/// (`parse.html`, its frame `parseframe.html`): the document they see,
/// `document.write` (inline and external scripts written), `defer`,
/// inline and external module scripts, `readyState` and the events, in
/// Chrome's order (`parse.chrome.txt`).
#[test]
fn frame_scripts_run_as_the_parser_reaches_them() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    check_probe("parse", &[]);
}

/// Typing into a same-origin frame's field (`type.html`, ADR-0070): a
/// click at (20, 20), then a, b, Backspace, c and Enter. The frame's
/// listeners see each key, the edits and the submission as Chrome's do
/// (`type.chrome.txt`), and what its script writes into the field and the
/// frame's document is what the frame shows.
#[test]
fn typing_in_a_same_origin_frame_reaches_its_scripts() {
    use chrominos_engine::EditKey;
    if !chrominos_js::same_origin_frames() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames");
    let expected = std::fs::read_to_string(dir.join("type.chrome.txt")).unwrap();
    let port = serve(dir);
    let url = Url::parse(&format!("http://127.0.0.1:{port}/type.html")).unwrap();
    let mut page = Page::load(&url, Viewport::new(1200, 774)).unwrap();
    let wait = |page: &mut Page, title: &str| {
        let end = Instant::now() + Duration::from_secs(20);
        while page.title() != title && Instant::now() < end {
            page.poll_scripts();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(page.title(), title);
    };
    wait(&mut page, "ready");
    page.pointer_down(20.0, 20.0);
    page.pointer_up(20.0, 20.0);
    // What the frame shows after each key: the typed text with what the
    // frame's `input` listener made of it, the caret where Chrome puts it.
    let shown = [("a", 1), ("abX", 3), ("abX", 3), ("abXc", 4)];
    for (key, shown) in [EditKey::Text("a".into()), EditKey::Text("b".into()), EditKey::Backspace, EditKey::Text("c".into())].into_iter().zip(shown) {
        page.edit(key);
        page.poll_scripts();
        assert_eq!(page.focused_field(), Some((shown.0.to_owned(), shown.1)));
    }
    page.edit(EditKey::Enter);
    wait(&mut page, "done");
    let doc = page.document();
    let out = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out"))).expect("#out");
    let got = doc.text_content(out);
    let diffs: Vec<String> = expected
        .lines()
        .zip(got.lines().chain(std::iter::repeat("(missing)")))
        .filter(|(w, h)| w != h)
        .map(|(w, h)| format!("Chrome: {w}\n  ours: {h}"))
        .collect();
    assert!(diffs.is_empty() && got.lines().count() == expected.lines().count(), "type: differences from Chrome:\n{}\n--- ours:\n{got}", diffs.join("\n"));
}

/// Clicks and typing in a frame inside a same-origin frame
/// (`clicknest.html`, ADR-0070): both documents are held by the page's
/// runtime, and the events, focus moves and values are Chrome's
/// (`clicknest.chrome.txt`).
#[test]
fn clicks_in_frames_inside_held_frames_reach_their_scripts() {
    use chrominos_engine::EditKey;
    if !chrominos_js::same_origin_frames() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames");
    let expected = std::fs::read_to_string(dir.join("clicknest.chrome.txt")).unwrap();
    let port = serve(dir);
    let url = Url::parse(&format!("http://127.0.0.1:{port}/clicknest.html")).unwrap();
    let mut page = Page::load(&url, Viewport::new(1200, 774)).unwrap();
    let wait = |page: &mut Page, title: &str| {
        let end = Instant::now() + Duration::from_secs(20);
        while page.title() != title && Instant::now() < end {
            page.poll_scripts();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(page.title(), title);
    };
    wait(&mut page, "ready");
    let click = |page: &mut Page, x: f32, y: f32| {
        page.pointer_down(x, y);
        page.pointer_up(x, y);
        page.poll_scripts();
    };
    click(&mut page, 40.0, 70.0);
    click(&mut page, 40.0, 110.0);
    page.edit(EditKey::Text("x".into()));
    page.edit(EditKey::Text("y".into()));
    assert_eq!(page.focused_field(), Some(("xy".to_owned(), 2)));
    click(&mut page, 40.0, 20.0);
    wait(&mut page, "done");
    let doc = page.document();
    let out = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out"))).expect("#out");
    let got = doc.text_content(out);
    let diffs: Vec<String> = expected
        .lines()
        .zip(got.lines().chain(std::iter::repeat("(missing)")))
        .filter(|(w, h)| w != h)
        .map(|(w, h)| format!("Chrome: {w}\n  ours: {h}"))
        .collect();
    assert!(diffs.is_empty() && got.lines().count() == expected.lines().count(), "clicknest: differences from Chrome:\n{}\n--- ours:\n{got}", diffs.join("\n"));
}

/// A same-origin frame's document scrolls (`scroll.html`, ADR-0070): by
/// its scripts (`scrollTo`, `scrollBy`, `documentElement.scrollTop`),
/// with `scroll` events in its window, then by the wheel over the frame,
/// as in Chrome (`scroll.chrome.txt`).
#[test]
fn a_same_origin_frames_document_scrolls() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames");
    let expected = std::fs::read_to_string(dir.join("scroll.chrome.txt")).unwrap();
    let port = serve(dir);
    let url = Url::parse(&format!("http://127.0.0.1:{port}/scroll.html")).unwrap();
    let mut page = Page::load(&url, Viewport::new(1200, 774)).unwrap();
    let wait = |page: &mut Page, title: &str| {
        let end = Instant::now() + Duration::from_secs(20);
        while page.title() != title && Instant::now() < end {
            page.poll_scripts();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(page.title(), title);
    };
    wait(&mut page, "ready");
    assert!(page.scroll_regions().iter().any(|r| r.contains(100.0, 75.0, 0.0)), "the frame takes the wheel");
    page.wheel(100.0, 75.0, 0.0, 100.0, 0);
    assert_eq!(page.viewport_scroll(), (0.0, 0.0), "the frame took the wheel's scroll");
    wait(&mut page, "done");
    let doc = page.document();
    let out = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out"))).expect("#out");
    let got = doc.text_content(out);
    let diffs: Vec<String> = expected
        .lines()
        .zip(got.lines().chain(std::iter::repeat("(missing)")))
        .filter(|(w, h)| w != h)
        .map(|(w, h)| format!("Chrome: {w}\n  ours: {h}"))
        .collect();
    assert!(diffs.is_empty() && got.lines().count() == expected.lines().count(), "scroll: differences from Chrome:\n{}\n--- ours:\n{got}", diffs.join("\n"));
}

/// Loading with a sheet a script inserts (`loadtimers.html`, FR-JS-3):
/// the window's `load` waits for the sheet and the sheet it `@import`s,
/// and timers that come due meanwhile run before `load`, as in Chrome
/// (`loadtimers.chrome.txt`). Works without frames too (QuickJS).
#[test]
fn timers_run_while_a_script_inserted_sheet_delays_load() {
    check_probe("loadtimers", &[]);
}

/// Windows script opens (`popup.html`, HTML §7.2.2.1, §7.3.1.7): `_blank`
/// and unmatched names open new windows (tabs, here as the shell does:
/// [`Page::take_popup_requests`]) and return their `WindowProxy`s;
/// messages both ways, `closed`, `close()`, a name finding the window
/// again, `noopener`/`noreferrer`, and frames renaming their windows for
/// targets; the lines and requests are Chrome's.
#[test]
fn window_open_opens_windows_as_chromes() {
    use chrominos_js::popup::PopupRequest;
    if !chrominos_js::same_origin_frames() {
        return; // window.open's new windows are V8's alone (ADR-0070)
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames");
    let site = nav_server::Site::start(dir.clone());
    let vp = Viewport::new(1200, 774);
    let url = Url::parse(&format!("http://127.0.0.1:{}/popup.html", site.port)).unwrap();
    let mut page = Page::load(&url, vp).unwrap();
    // The other tabs, as the shell keeps them.
    let mut tabs: Vec<Page> = Vec::new();
    let end = Instant::now() + Duration::from_secs(40);
    while page.title() != "done" && Instant::now() < end {
        page.poll_scripts();
        for t in &mut tabs {
            t.poll_scripts();
        }
        let mut requests = page.take_popup_requests();
        for t in &mut tabs {
            requests.extend(t.take_popup_requests());
        }
        for r in requests {
            match r {
                PopupRequest::Open { id, url, referrer, activated } => tabs.push(Page::load_popup(&url, id, referrer.as_ref(), activated, vp).unwrap()),
                PopupRequest::Navigate { id, url, referrer, activated } => {
                    if let Some(t) = tabs.iter_mut().find(|t| t.popup_id() == Some(id)) {
                        *t = Page::load_popup(&url, id, referrer.as_ref(), activated, vp).unwrap();
                    }
                }
                PopupRequest::Close { id } => {
                    tabs.retain(|t| t.popup_id() != Some(id));
                    chrominos_js::popup::close(id);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    // `history.length` counts only the document's own entries here, not
    // the tab's session history (FR-FRAME-4).
    let history = (
        "message from w2 origin=http://127.0.0.1:P: hello n=3 name=pname opener=true referrer=http://127.0.0.1:P/ history=2 parent=true top=true",
        "message from w2 origin=http://127.0.0.1:P: hello n=3 name=pname opener=true referrer=http://127.0.0.1:P/ history=1 parent=true top=true",
    );
    nav_compare(&dir, "popup", &site, &page, &[history]);
}

/// A cross-origin frame's `load` and its messages (`pmorder.html`): the
/// frame posts to the page as it is parsed, the page answers and posts in
/// the frame's onload, and a MessageChannel goes both ways. In Chrome the
/// `<iframe>`'s `load` comes first, then the frame's message, then the
/// answers in the order they were posted (`pmorder.chrome.txt`, in order).
#[test]
fn a_cross_origin_frames_load_comes_before_its_messages() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames");
    let site = nav_server::Site::start(dir.clone());
    let url = Url::parse(&format!("http://127.0.0.1:{}/pmorder.html", site.port)).unwrap();
    let mut page = Page::load(&url, Viewport::new(1200, 774)).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while page.title() != "done" && Instant::now() < end {
        page.poll_scripts();
        std::thread::sleep(Duration::from_millis(5));
    }
    let doc = page.document();
    let out = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out"))).expect("#out");
    let want = std::fs::read_to_string(dir.join("pmorder.chrome.txt")).unwrap();
    assert_eq!(site.normalize(&doc.text_content(out)).trim_end(), want.trim_end());
}

#[path = "frames/server.rs"]
mod nav_server;

/// Runs navigation probe `probe` (`<probe>.html`) on a server of its own,
/// following the page's own navigations as the shell does (a form's POST
/// with its body, from the page's URL), and compares what it shows and
/// the requests made with Chrome's (`<probe>.chrome.txt`,
/// `<probe>.requests.txt`).
fn check_nav_probe(probe: &str) {
    use chrominos_engine::{NavigationContext, PageAction};
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames");
    let site = nav_server::Site::start(dir.clone());
    let url = Url::parse(&format!("http://127.0.0.1:{}/{probe}.html", site.port)).unwrap();
    let mut page = Page::load(&url, Viewport::new(1200, 774)).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    while page.title() != "done" && Instant::now() < end {
        let (to, body) = match page.poll_scripts() {
            PageAction::Navigate(u) => (u, None),
            PageAction::Post { url, body } => (url, Some(body)),
            _ => {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
        };
        // As the shell: from the document that asked, else the page.
        let nav = NavigationContext::from_page(page.navigation_initiator().or(page.url()));
        page = Page::load_navigation(&to, body.as_deref(), &nav, Viewport::new(1200, 774), |_| {}).unwrap();
    }
    nav_compare(&dir, probe, &site, &page, &[]);
}

/// The probe's lines and its server's request log against Chrome's, in
/// any order.
/// `gaps`: Chrome's line and ours where Chrominos still differs.
fn nav_compare(dir: &Path, probe: &str, site: &nav_server::Site, page: &Page, gaps: &[(&str, &str)]) {
    let doc = page.document();
    let out = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out"))).expect("#out");
    let mut diffs = Vec::new();
    for (ext, got) in [("chrome.txt", site.normalize(&doc.text_content(out))), ("requests.txt", site.requests())] {
        let want = std::fs::read_to_string(dir.join(format!("{probe}.{ext}"))).unwrap();
        let (mut want, mut ours): (Vec<&str>, Vec<&str>) = (want.lines().collect(), got.lines().collect());
        for (chrome, us) in gaps.iter().filter(|_| ext == "chrome.txt") {
            if let (Some(w), Some(o)) = (want.iter().position(|l| l == chrome), ours.iter().position(|l| l == us)) {
                want.remove(w);
                ours.remove(o);
            } else {
                diffs.push(format!("{ext}: known gap closed or changed, update it: {chrome}"));
            }
        }
        for w in &want {
            if !ours.contains(w) {
                diffs.push(format!("{ext}: Chrome's, not ours: {w}"));
            }
        }
        for o in &ours {
            if !want.contains(o) {
                diffs.push(format!("{ext}: ours, not Chrome's: {o}"));
            }
        }
        let (mut a, mut b) = (want.clone(), ours.clone());
        a.sort_unstable();
        b.sort_unstable();
        if diffs.is_empty() && a != b {
            diffs.push(format!("{ext}: the same lines, other counts:\n{}\n--\n{}", want.join("\n"), ours.join("\n")));
        }
    }
    assert!(diffs.is_empty(), "{probe}: {} differences from Chrome:\n{}", diffs.len(), diffs.join("\n"));
}

/// Frames navigated by name, keyword and reference (HTML §7.3.1.7), from
/// the page and from frames' documents (`nav.html`): forms (GET and POST,
/// `submit()`, `requestSubmit()`, a submit button, `formtarget`), links
/// (`target`, `<base target>`), `window.open(url, name)` returning the
/// frame's window, same-origin frames held by the page, a cross-origin
/// frame, and frames' frames targeting their parent, a sibling of it, and
/// being targeted from the page.
#[test]
fn named_targets_navigate_as_chromes() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    check_nav_probe("nav");
}

/// A frame's frame submits a POST form to `_top`; a form in a held frame's
/// document targets `_parent`: the response replaces the page.
#[test]
fn frames_forms_replace_the_page_as_chromes() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    check_nav_probe("navtop");
    check_nav_probe("navparent");
}

/// Same-origin frames' windows made each way a page makes them
/// (`realms.html`, its battery `realms-battery.js`): markup, script,
/// `srcdoc`, `about:blank`, a `javascript:` URL and a `data:` frame (an
/// opaque origin), then reloaded and navigated. Identity, prototype
/// chains, Web IDL property shapes, natives' source text, the globals
/// each realm has, errors' realms and clones, as Chrome's
/// (`realms.chrome.txt`).
#[test]
fn frame_realms_are_chromes() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    check_probe("realms", &[]);
}

/// [`check_probe`] for a probe served by the navigation probes' server
/// (`frames/server.rs`: two origins, `/headers`), its lines in order.
fn check_site_probe(probe: &str, gaps: &[&str]) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames");
    let site = nav_server::Site::start(dir.clone());
    let url = Url::parse(&format!("http://127.0.0.1:{}/{probe}.html", site.port)).unwrap();
    let mut page = Page::load(&url, Viewport::new(1200, 774)).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    while page.title() != "done" && Instant::now() < end {
        page.poll_scripts();
        std::thread::sleep(Duration::from_millis(5));
    }
    let doc = page.document();
    let out = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out"))).expect("#out");
    let got = site.normalize(&doc.text_content(out));
    if let Some(to) = std::env::var_os("CHROMINOS_PROBE_OUT") {
        let _ = std::fs::write(Path::new(&to).join(format!("{probe}.txt")), &got);
    }
    let expected = std::fs::read_to_string(dir.join(format!("{probe}.chrome.txt"))).unwrap();
    let file = std::fs::read_to_string(dir.join(format!("{probe}.gaps.txt"))).unwrap_or_default();
    let gaps: Vec<&str> = gaps.iter().copied().chain(file.lines().filter(|l| !l.is_empty())).collect();
    compare_probe(probe, &expected, &got, &gaps);
}

/// What script sees of `fetch()`'s responses in each request mode, within
/// the origin and across two (`fetchmode.html`): a `no-cors` request
/// succeeds whatever the other origin allows, with an opaque response.
/// The mode was ignored, so a page that tests its connection with one
/// took itself to be offline.
#[test]
fn fetch_modes_are_chromes() {
    check_site_probe("fetchmode", &[]);
}

/// Declarations through script (`styledecl.html`): custom properties keep
/// the case of their names, priorities, iteration, values that hold
/// semicolons (Chrome's in `styledecl.chrome.txt`). The names were
/// lower-cased, so `flex-basis: var(--x-flexBasis)` found nothing and
/// Facebook's row of reels collapsed to no width.
#[test]
fn style_declarations_are_chromes() {
    check_site_probe("styledecl", &[]);
}

/// SVG's element interfaces and `getBBox()` (`svgdom.html`; Chrome's in
/// `svgdom.chrome.txt`). Facebook's posts asked for `SVGGraphicsElement`
/// while rendering, and each one failed on the missing name.
#[test]
fn svg_interfaces_and_bounding_boxes_are_chromes() {
    check_site_probe("svgdom", &[]);
}

/// What same-origin frames share with their parent and what their
/// requests carry (`storage.html`): cookies, `localStorage` and
/// `sessionStorage` (and `storage` events), IndexedDB, BroadcastChannel;
/// `navigator`, `screen` and media queries; `Referer`, `Origin`,
/// `Sec-Fetch-*` and cookies of the frame's navigations, of `fetch` and
/// XHR from its realm and of a form targeting it (Chrome's in
/// `storage.chrome.txt`).
#[test]
fn frames_share_storage_and_send_chromes_headers() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    check_site_probe("storage", &[]);
}

/// The lifecycle of same-origin frames as their parent sees it
/// (`lifecycle.html`, frames `life-frame.html`): the documents' events in
/// order, the initial `about:blank` document and its replacement,
/// `document.open`/`write`/`close` into a blank frame, the events of a
/// removed and a navigated frame, timers and promises of a removed
/// frame, microtasks across realms, and hidden frames' animation frames,
/// visibility, sizes and intersections (Chrome's in
/// `lifecycle.chrome.txt`).
#[test]
fn frame_lifecycles_are_chromes() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    check_probe("lifecycle", &[]);
}

/// Events and errors across a page and its same-origin frame
/// (`events.html`, frame `ev-frame.html`): which window's `onerror` and
/// `unhandledrejection` a realm's errors reach, events made in one realm
/// and dispatched in another, messages' sources, trust and order,
/// observers of the frame's document, focus, stacks and `currentScript`
/// (Chrome's in `events.chrome.txt`).
#[test]
fn frame_events_and_errors_are_chromes() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    check_probe("events", &[]);
}

/// `<iframe sandbox>` (`sandbox.html`, HTML §7.1.5): what the parent
/// reaches in the frame and what the frame may do, by the sandbox's tokens
/// (Chrome's lines in `sandbox.chrome.txt`).
#[test]
fn sandboxed_frames_are_kept_apart_as_chrome_does() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    check_probe("sandbox", &[]);
}

/// `srcdoc` frames and `javascript:` URL frames (`srcdoc.html`, HTML
/// §4.8.5, §7.4.6): in markup and made by script, `srcdoc` winning over
/// `src` and loading again when changed, nested, with scripts and errors;
/// a `javascript:` URL's string result as the frame's document (Chrome's
/// lines in `srcdoc.chrome.txt`).
#[test]
fn srcdoc_and_javascript_url_frames_are_chromes() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    check_probe("srcdoc", &[]);
}

/// Uncaught errors and stacks (`errors.html`): `ErrorEvent`'s place is
/// the `throw`'s (timers, listeners, handlers, microtasks, observers,
/// values that are not errors, errors from the platform's functions), and
/// stacks hold the page's frames only, also for a page's
/// `Error.prepareStackTrace` (Chrome's lines in `errors.chrome.txt`).
#[test]
fn uncaught_errors_and_stacks_are_chromes() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    check_probe("errors", &[]);
}

/// The incumbent window (`incumbent.html`): a message's `source` is the
/// window of the script that called `postMessage`, through functions of
/// one realm called by another's, `call`, `bind`, timers and microtasks
/// (Chrome's lines in `incumbent.chrome.txt`).
#[test]
fn a_messages_source_is_the_incumbent_window() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    check_probe("incumbent", &[]);
}

/// `globals.html`'s lines: `owner=name:kind name:kind…`, by owner.
fn names_by_owner(text: &str) -> std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(owner, names)| (owner.to_owned(), names.split(' ').filter_map(|n| n.rsplit_once(':')).map(|(n, k)| (n.to_owned(), k.to_owned())).collect()))
        .collect()
}

/// The window's names and every interface's members (`globals.html`): those
/// Chrome has and we do not are exactly `globals.missing.txt`'s (`owner:
/// names`; `+name` is one only we have, `name:kind` one of another kind,
/// as `globals.html` writes kinds), so a name lost, or one added without
/// Chrome having it, shows. `CHROMINOS_PROBE_GAPS=1` rewrites the list.
#[test]
fn the_names_a_page_finds_are_chromes_but_for_a_known_list() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames");
    let want = names_by_owner(&std::fs::read_to_string(dir.join("globals.chrome.txt")).unwrap());
    let got = probe_output(dir.clone(), "globals.html");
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

/// The window's own names come in Chrome's order (`names.html`).
#[test]
fn the_windows_names_are_in_chromes_order() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames");
    let want = std::fs::read_to_string(dir.join("names.chrome.txt")).unwrap();
    let got = probe_output(dir, "names.html");
    let ours: Vec<&str> = got.lines().filter(|l| want.lines().any(|w| w == *l)).collect();
    let theirs: Vec<&str> = want.lines().filter(|w| ours.contains(w)).collect();
    assert!(ours.len() > 400, "{} names", ours.len());
    assert_eq!(ours, theirs);
}

/// The window's own properties (`winprops.html`): key order, child
/// windows by index, the immutable prototype, and attributes and
/// operations on another window or a wrong receiver (Chrome's lines in
/// `winprops.chrome.txt`).
#[test]
fn window_properties_are_chromes() {
    if !chrominos_js::same_origin_frames() {
        return;
    }
    check_probe("winprops", &[]);
}

/// Media queries on the device's resolution, and ranges
/// (`resolution.html`), in `matchMedia` and in sheets.
#[test]
fn resolution_media_queries_are_chromes() {
    check_probe("resolution", &[]);
}

/// `navigator.userActivation` before any input (`activation.html`).
#[test]
fn user_activation_is_chromes() {
    check_probe("activation", &[]);
}

/// User activation and `Sec-Fetch-User` (`gesture.html`): a press and
/// release on each of its ten targets in turn, the windows opened loaded
/// as the shell does. Chrome's lines are in `gesture.chrome.txt`.
#[test]
fn user_activation_and_its_header_are_chromes() {
    use chrominos_js::popup::PopupRequest;
    if !chrominos_js::same_origin_frames() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames");
    let site = nav_server::Site::start(dir.clone());
    let url = Url::parse(&format!("http://127.0.0.1:{}/gesture.html", site.port)).unwrap();
    let vp = Viewport::new(1200, 774);
    let mut page = Page::load(&url, vp).unwrap();
    let end = Instant::now() + Duration::from_secs(40);
    let mut step = 0u8;
    while page.title() != "done" && Instant::now() < end {
        page.poll_scripts();
        if page.title() == if step == 0 { "ready".to_owned() } else { format!("step{step}") } {
            let y = 20.0 + 40.0 * f32::from(step);
            page.pointer_down(50.0, y);
            page.pointer_up(50.0, y);
            step += 1;
        }
        for r in page.take_popup_requests() {
            if let PopupRequest::Open { id, url, referrer, activated } = r {
                Page::load_popup(&url, id, referrer.as_ref(), activated, vp).unwrap();
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let doc = page.document();
    let out = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out"))).expect("#out");
    let want = std::fs::read_to_string(dir.join("gesture.chrome.txt")).unwrap();
    compare_probe("gesture", &want, &site.normalize(&doc.text_content(out)), &[]);
}

/// The IDL attributes that reflect content attributes (`reflect.html`).
#[test]
fn reflected_attributes_are_chromes() {
    check_probe("reflect", &[]);
}

/// XPath, `XMLSerializer`, static ranges, rectangle lists, quads,
/// doctypes, `DOMException` and an input's number and date values
/// (`dommisc.html`).
#[test]
fn dom_and_form_interfaces_are_chromes() {
    check_probe("dommisc", &[]);
}

/// Positioned boxes at one stacking level are hit in tree order
/// (`stackorder.html`; Chrome's in `stackorder.chrome.txt`). Absolutely
/// positioned boxes were attached after their in-flow siblings, so a
/// translucent cover that came first in Facebook's video player lay over
/// the player's controls and took their clicks.
#[test]
fn positioned_boxes_stack_in_tree_order() {
    check_site_probe("stackorder", &[]);
}

/// Loads a scroll-anchoring probe, clicks to start it, and returns its lines.
fn anchored(name: &str) -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames");
    let site = nav_server::Site::start(dir.clone());
    let url = Url::parse(&format!("http://127.0.0.1:{}/{name}.html", site.port)).unwrap();
    let mut page = Page::load(&url, Viewport::new(1200, 774)).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    let mut clicked = false;
    while page.title() != "done" && Instant::now() < end {
        page.poll_scripts();
        if !clicked && page.title() == "ready" {
            page.pointer_down(50.0, 50.0);
            page.pointer_up(50.0, 50.0);
            clicked = true;
        }
        // The embedder follows the scrolls the page asks for.
        page.take_scroll_request();
        std::thread::sleep(Duration::from_millis(5));
    }
    let doc = page.document();
    let out = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some("out"))).expect("#out");
    site.normalize(&doc.text_content(out))
}


/// Scroll anchoring (`scrollanchor.html`; Chrome's in
/// `scrollanchor.chrome.txt`): the view stays on what it shows when the
/// content above changes height. Without it Facebook's feed slid several
/// posts on whenever posts far above were swapped for placeholders.
#[test]
fn the_viewport_is_anchored_as_chromes() {
    let want = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames/scrollanchor.chrome.txt")).unwrap();
    compare_probe("scrollanchor", &want, &anchored("scrollanchor"), &[]);
}

/// An anchor replaced in the task that moved it is stood in for by the
/// box around it (`anchorgone.html`): Facebook re-renders a post in view
/// while it drops posts far above.
#[test]
fn a_replaced_anchor_is_followed_by_the_box_around_it() {
    assert_eq!(anchored("anchorgone").trim(), "scrolled | scrollY=2800 | p8.top=-100\nanchor replaced | scrollY=2600 | p8.top=-100");
}
