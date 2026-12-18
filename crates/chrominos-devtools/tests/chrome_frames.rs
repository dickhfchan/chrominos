//! The Chrome oracle for same-origin frames (ADR-0070, SRS FR-FRAME-2,
//! FR-FRAME-3): the probes in `chrominos-engine/tests/frames/`
//! (`probe.html`, frames' windows; `docprobe.html`, what a parent reads of
//! a frame's document and window) loaded in a headless Chrome (a profile
//! of its own in a temporary folder), driven over the DevTools protocol.
//! Their answers must be the ones recorded in `<probe>.chrome.txt`, which
//! the engine's tests hold Chrominos to. The test server's port reads as
//! `PORT` in them. With `CHROMINOS_RECORD=1` the file is written from
//! Chrome instead. Skipped when Chrome is not installed. Nothing here
//! leaves 127.0.0.1.

use chrominos_devtools::client;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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

/// Where Chrome is, if installed.
fn chrome() -> Option<PathBuf> {
    std::env::var_os("CHROMINOS_CHROME")
        .map(Into::into)
        .into_iter()
        .chain(
            ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/usr/bin/google-chrome", "/usr/bin/chromium"].map(Into::into),
        )
        .find(|p: &PathBuf| p.exists())
}

/// A DevTools connection to one Chrome page.
struct Tab {
    conn: Arc<client::Connection>,
    messages: Arc<Mutex<Vec<Value>>>,
}

impl Tab {
    fn call(&self, method: &str, params: Value) -> Value {
        let id = self.conn.send(method, params).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(v) = self.messages.lock().unwrap().iter().find(|v| v["id"] == id) {
                return v.clone();
            }
            assert!(Instant::now() < deadline, "timed out waiting for {method}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The value of `expression` in the page, as a string.
    fn eval(&self, expression: &str) -> String {
        let r = self.call("Runtime.evaluate", json!({"expression": expression, "returnByValue": true}));
        r["result"]["result"]["value"].as_str().unwrap_or_default().to_owned()
    }
}

/// Runs `probe` (`<probe>.html`, served on port `site`) in a Chrome of
/// its own, so its session history starts with it, and returns the text
/// of its `#out` element with the port as `PORT`.
fn chrome_answers(exe: &Path, site: u16, probe: &str) -> String {
    chrome_answers_driven(exe, site, probe, None)
}

/// [`chrome_answers`], with `drive` given the tab once the probe's title
/// is `ready` (user input over the protocol).
fn chrome_answers_driven(exe: &Path, site: u16, probe: &str, drive: Option<&dyn Fn(&Tab)>) -> String {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let profile = std::env::temp_dir().join(format!("chrominos-frames-oracle-{}-{probe}", std::process::id()));
    let mut child = std::process::Command::new(exe)
        .arg("--headless=new")
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg(format!("--remote-debugging-port={port}"))
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-extensions",
            "--window-size=1200,774",
            "--force-device-scale-factor=1",
            // `popup.html` opens windows outside a user gesture; the
            // blocker would refuse them (Chrominos has none yet).
            "--disable-popup-blocking",
        ])
        .arg(format!("http://127.0.0.1:{site}/{probe}.html"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let deadline = Instant::now() + Duration::from_secs(20);
        let list = loop {
            if let Ok(l) = client::http_get(port, "/json/list")
                && let Ok(v) = serde_json::from_str::<Value>(&l)
                && v.as_array().is_some_and(|a| a.iter().any(|t| t["type"] == "page"))
            {
                break v;
            }
            assert!(Instant::now() < deadline, "Chrome did not start");
            std::thread::sleep(Duration::from_millis(100));
        };
        // The probe's own tab (popups it opens are pages too).
        let page = list
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["type"] == "page" && t["url"].as_str().is_some_and(|u| u.contains(&format!("/{probe}.html"))))
            .or_else(|| list.as_array().unwrap().iter().find(|t| t["type"] == "page"))
            .unwrap();
        let ws = page["webSocketDebuggerUrl"].as_str().unwrap();
        let messages = Arc::new(Mutex::new(Vec::new()));
        let m = Arc::clone(&messages);
        let conn = client::Connection::open(port, &ws[ws.find("/devtools/").unwrap()..], move |_, v| m.lock().unwrap().push(v)).unwrap();
        let tab = Tab { conn, messages };
        if let Some(drive) = drive {
            let deadline = Instant::now() + Duration::from_secs(30);
            while tab.eval("document.title") != "ready" {
                assert!(Instant::now() < deadline, "{probe} did not get ready in Chrome");
                std::thread::sleep(Duration::from_millis(50));
            }
            drive(&tab);
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        while tab.eval("document.title") != "done" {
            assert!(Instant::now() < deadline, "{probe} did not finish in Chrome");
            std::thread::sleep(Duration::from_millis(50));
        }
        let answers = tab.eval("document.getElementById('out').textContent");
        tab.conn.close();
        answers.replace(&format!("127.0.0.1:{site}"), "127.0.0.1:PORT")
    }));
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&profile);
    result.unwrap_or_else(|e| std::panic::resume_unwind(e))
}

#[test]
fn the_frame_probe_answers_are_chromes() {
    let Some(exe) = chrome() else {
        eprintln!("Chrome is not installed: skipped");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../chrominos-engine/tests/frames");
    let site = serve(dir.clone());
    for probe in ["probe", "docprobe", "history", "animations", "parse", "loadtimers", "realms", "lifecycle", "events"] {
        let answers = chrome_answers(&exe, site, probe);
        let expected_file = dir.join(format!("{probe}.chrome.txt"));
        if std::env::var_os("CHROMINOS_RECORD").is_some() {
            std::fs::write(&expected_file, format!("{answers}\n")).unwrap();
            continue;
        }
        let recorded = std::fs::read_to_string(&expected_file).unwrap();
        assert_eq!(
            recorded.trim_end(),
            answers.trim_end(),
            "Chrome's answers differ from {probe}.chrome.txt (CHROMINOS_RECORD=1 records them)"
        );
    }
}

/// The probes of the third sweep (ADR-0070): `srcdoc` and `javascript:`
/// URL frames (`srcdoc.html`), uncaught errors' positions and stacks
/// (`errors.html`), the incumbent window of messages (`incumbent.html`),
/// the window's own properties (`winprops.html`), media queries and user
/// activation (`activation.html`). Each is recorded on its own with
/// `CHROMINOS_RECORD=<probe>` (or `1` for all).
#[test]
fn the_third_sweep_probe_answers_are_chromes() {
    let Some(exe) = chrome() else {
        eprintln!("Chrome is not installed: skipped");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../chrominos-engine/tests/frames");
    let site = serve(dir.clone());
    let record = std::env::var("CHROMINOS_RECORD").ok();
    for probe in ["srcdoc", "errors", "incumbent", "globals", "winprops", "names", "resolution", "activation", "reflect", "dommisc"] {
        if !dir.join(format!("{probe}.html")).exists() {
            continue;
        }
        let answers = chrome_answers(&exe, site, probe);
        let expected_file = dir.join(format!("{probe}.chrome.txt"));
        if record.as_deref().is_some_and(|r| r == "1" || r == probe) {
            std::fs::write(&expected_file, format!("{answers}\n")).unwrap();
            continue;
        }
        let recorded = std::fs::read_to_string(&expected_file).unwrap();
        assert_eq!(recorded.trim_end(), answers.trim_end(), "Chrome's answers differ from {probe}.chrome.txt (CHROMINOS_RECORD={probe} records them)");
    }
}

#[path = "../../chrominos-engine/tests/frames/server.rs"]
mod nav_server;

/// The navigation probes (`nav.html`: frames navigated by name, keyword
/// and reference, from the page and from frames' documents; `navtop.html`
/// and `navparent.html`: a frame's form replacing the page): Chrome's
/// answers, and the requests Chrome made, in `<probe>.chrome.txt` and
/// `<probe>.requests.txt`. Each probe has a server (two origins) of its own.
#[test]
fn the_navigation_probe_answers_are_chromes() {
    let Some(exe) = chrome() else {
        eprintln!("Chrome is not installed: skipped");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../chrominos-engine/tests/frames");
    for probe in ["nav", "navtop", "navparent", "popup", "pmorder"] {
        let site = nav_server::Site::start(dir.clone());
        let answers = site.normalize(&chrome_answers(&exe, site.port, probe));
        let requests = site.requests();
        for (ext, got) in [("chrome.txt", answers), ("requests.txt", requests)] {
            let file = dir.join(format!("{probe}.{ext}"));
            if std::env::var_os("CHROMINOS_RECORD").is_some() {
                std::fs::write(&file, format!("{got}\n")).unwrap();
                continue;
            }
            let recorded = std::fs::read_to_string(&file).unwrap();
            assert_eq!(recorded.trim_end(), got.trim_end(), "Chrome's answers differ from {probe}.{ext} (CHROMINOS_RECORD=1 records them)");
        }
    }
}

/// What same-origin frames share and send (`storage.html`): storage,
/// cookies, BroadcastChannel, and the headers of their requests, which
/// the server's `/headers` page shows. Chrome's answers are in
/// `storage.chrome.txt`.
#[test]
fn the_storage_probe_answers_are_chromes() {
    let Some(exe) = chrome() else {
        eprintln!("Chrome is not installed: skipped");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../chrominos-engine/tests/frames");
    let site = nav_server::Site::start(dir.clone());
    let answers = site.normalize(&chrome_answers(&exe, site.port, "storage"));
    let file = dir.join("storage.chrome.txt");
    if std::env::var_os("CHROMINOS_RECORD").is_some() {
        std::fs::write(&file, format!("{answers}\n")).unwrap();
        return;
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap().trim_end(), answers.trim_end(), "Chrome's answers differ from storage.chrome.txt (CHROMINOS_RECORD=1 records them)");
}

/// `fetch()`'s request modes within the origin and across two
/// (`fetchmode.html`); Chrome's answers are in `fetchmode.chrome.txt`.
#[test]
fn the_fetch_mode_probe_answers_are_chromes() {
    let Some(exe) = chrome() else {
        eprintln!("Chrome is not installed: skipped");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../chrominos-engine/tests/frames");
    let site = nav_server::Site::start(dir.clone());
    let answers = site.normalize(&chrome_answers(&exe, site.port, "fetchmode"));
    let file = dir.join("fetchmode.chrome.txt");
    if std::env::var_os("CHROMINOS_RECORD").is_some() {
        std::fs::write(&file, format!("{answers}\n")).unwrap();
        return;
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap().trim_end(), answers.trim_end(), "Chrome's answers differ from fetchmode.chrome.txt (CHROMINOS_RECORD=1 records them)");
}

/// Typing into a same-origin frame's field (`type.html`): a click at
/// (20, 20), then a, b, Backspace, c and Enter as key events, as a user
/// types them. Chrome's answers are in `type.chrome.txt`.
#[test]
fn the_typing_probe_answers_are_chromes() {
    let Some(exe) = chrome() else {
        eprintln!("Chrome is not installed: skipped");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../chrominos-engine/tests/frames");
    let site = serve(dir.clone());
    let drive = |tab: &Tab| {
        for t in ["mousePressed", "mouseReleased"] {
            tab.call("Input.dispatchMouseEvent", json!({"type": t, "x": 20, "y": 20, "button": "left", "clickCount": 1}));
        }
        let key = |key: &str, code: &str, text: Option<&str>, vk: u32| {
            let mut down = json!({"type": "keyDown", "key": key, "code": code, "windowsVirtualKeyCode": vk});
            if let Some(t) = text {
                down["text"] = json!(t);
            }
            tab.call("Input.dispatchKeyEvent", down);
            tab.call("Input.dispatchKeyEvent", json!({"type": "keyUp", "key": key, "code": code, "windowsVirtualKeyCode": vk}));
        };
        key("a", "KeyA", Some("a"), 65);
        key("b", "KeyB", Some("b"), 66);
        key("Backspace", "Backspace", None, 8);
        key("c", "KeyC", Some("c"), 67);
        key("Enter", "Enter", Some("\r"), 13);
    };
    let answers = chrome_answers_driven(&exe, site, "type", Some(&drive));
    let file = dir.join("type.chrome.txt");
    if std::env::var_os("CHROMINOS_RECORD").is_some() {
        std::fs::write(&file, format!("{answers}\n")).unwrap();
        return;
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap().trim_end(), answers.trim_end(), "Chrome's answers differ from type.chrome.txt");
}

/// Clicks and typing in a frame inside a same-origin frame
/// (`clicknest.html`). Chrome's answers are in `clicknest.chrome.txt`.
#[test]
fn the_nested_click_probe_answers_are_chromes() {
    let Some(exe) = chrome() else {
        eprintln!("Chrome is not installed: skipped");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../chrominos-engine/tests/frames");
    let site = serve(dir.clone());
    let drive = |tab: &Tab| {
        let click = |x: u32, y: u32| {
            for t in ["mousePressed", "mouseReleased"] {
                tab.call("Input.dispatchMouseEvent", json!({"type": t, "x": x, "y": y, "button": "left", "clickCount": 1}));
            }
            std::thread::sleep(Duration::from_millis(600));
        };
        click(40, 70);
        click(40, 110);
        for (key, code, vk) in [("x", "KeyX", 88), ("y", "KeyY", 89)] {
            tab.call("Input.dispatchKeyEvent", json!({"type": "keyDown", "key": key, "code": code, "windowsVirtualKeyCode": vk, "text": key}));
            tab.call("Input.dispatchKeyEvent", json!({"type": "keyUp", "key": key, "code": code, "windowsVirtualKeyCode": vk}));
        }
        click(40, 20);
    };
    let answers = chrome_answers_driven(&exe, site, "clicknest", Some(&drive));
    // Chrome now and then activates its window as it starts, before any
    // input: `focus` lines at the head that the probe did not cause.
    let answers = answers.lines().skip_while(|l| *l == "top window focus").collect::<Vec<_>>().join("\n");
    let file = dir.join("clicknest.chrome.txt");
    if std::env::var_os("CHROMINOS_RECORD").is_some() {
        std::fs::write(&file, format!("{answers}\n")).unwrap();
        return;
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap().trim_end(), answers.trim_end(), "Chrome's answers differ from clicknest.chrome.txt");
}

/// A same-origin frame's document scrolls (`scroll.html`): by its
/// scripts, then by the wheel, 100 px down over the frame. Chrome's
/// answers are in `scroll.chrome.txt`.
#[test]
fn the_frame_scroll_probe_answers_are_chromes() {
    let Some(exe) = chrome() else {
        eprintln!("Chrome is not installed: skipped");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../chrominos-engine/tests/frames");
    let site = serve(dir.clone());
    let drive = |tab: &Tab| {
        tab.call("Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": 100, "y": 75, "deltaX": 0, "deltaY": 100}));
    };
    let answers = chrome_answers_driven(&exe, site, "scroll", Some(&drive));
    let file = dir.join("scroll.chrome.txt");
    if std::env::var_os("CHROMINOS_RECORD").is_some() {
        std::fs::write(&file, format!("{answers}\n")).unwrap();
        return;
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap().trim_end(), answers.trim_end(), "Chrome's answers differ from scroll.chrome.txt");
}

/// User activation and `Sec-Fetch-User` (`gesture.html`): a click on each
/// of its ten targets in turn. Chrome's answers are in
/// `gesture.chrome.txt`.
#[test]
fn the_user_activation_answers_are_chromes() {
    let Some(exe) = chrome() else {
        eprintln!("Chrome is not installed: skipped");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../chrominos-engine/tests/frames");
    let site = nav_server::Site::start(dir.clone());
    let drive = |tab: &Tab| {
        for step in 0..10 {
            let title = if step == 0 { "ready".to_owned() } else { format!("step{step}") };
            let deadline = Instant::now() + Duration::from_secs(15);
            while tab.eval("document.title") != title {
                assert!(Instant::now() < deadline, "{title} did not come: {}", tab.eval("document.getElementById('out').textContent"));
                std::thread::sleep(Duration::from_millis(20));
            }
            for t in ["mousePressed", "mouseReleased"] {
                tab.call("Input.dispatchMouseEvent", json!({"type": t, "x": 50, "y": 20 + 40 * step, "button": "left", "clickCount": 1}));
            }
        }
    };
    let answers = site.normalize(&chrome_answers_driven(&exe, site.port, "gesture", Some(&drive)));
    let file = dir.join("gesture.chrome.txt");
    if std::env::var("CHROMINOS_RECORD").is_ok_and(|r| r == "1" || r == "gesture") {
        std::fs::write(&file, format!("{answers}\n")).unwrap();
        return;
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap().trim_end(), answers.trim_end(), "Chrome's answers differ from gesture.chrome.txt");
}

/// Style declarations through script (`styledecl.html`); Chrome's answers
/// are in `styledecl.chrome.txt`.
#[test]
fn the_style_declaration_probe_answers_are_chromes() {
    let Some(exe) = chrome() else {
        eprintln!("Chrome is not installed: skipped");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../chrominos-engine/tests/frames");
    let site = nav_server::Site::start(dir.clone());
    let answers = site.normalize(&chrome_answers(&exe, site.port, "styledecl"));
    let file = dir.join("styledecl.chrome.txt");
    if std::env::var_os("CHROMINOS_RECORD").is_some() {
        std::fs::write(&file, format!("{answers}\n")).unwrap();
        return;
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap().trim_end(), answers.trim_end(), "Chrome's answers differ from styledecl.chrome.txt (CHROMINOS_RECORD=1 records them)");
}

/// SVG interfaces and bounding boxes (`svgdom.html`); Chrome's answers
/// are in `svgdom.chrome.txt`.
#[test]
fn the_svg_dom_probe_answers_are_chromes() {
    let Some(exe) = chrome() else {
        eprintln!("Chrome is not installed: skipped");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../chrominos-engine/tests/frames");
    let site = nav_server::Site::start(dir.clone());
    let answers = site.normalize(&chrome_answers(&exe, site.port, "svgdom"));
    let file = dir.join("svgdom.chrome.txt");
    if std::env::var_os("CHROMINOS_RECORD").is_some() {
        std::fs::write(&file, format!("{answers}\n")).unwrap();
        return;
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap().trim_end(), answers.trim_end(), "Chrome's answers differ from svgdom.chrome.txt (CHROMINOS_RECORD=1 records them)");
}

/// Stacking order of positioned boxes (`stackorder.html`); Chrome's answers
/// are in `stackorder.chrome.txt`.
#[test]
fn the_stacking_order_probe_answers_are_chromes() {
    let Some(exe) = chrome() else {
        eprintln!("Chrome is not installed: skipped");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../chrominos-engine/tests/frames");
    let site = nav_server::Site::start(dir.clone());
    let answers = site.normalize(&chrome_answers(&exe, site.port, "stackorder"));
    let file = dir.join("stackorder.chrome.txt");
    if std::env::var_os("CHROMINOS_RECORD").is_some() {
        std::fs::write(&file, format!("{answers}\n")).unwrap();
        return;
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap().trim_end(), answers.trim_end(), "Chrome's answers differ from stackorder.chrome.txt (CHROMINOS_RECORD=1 records them)");
}

/// Scroll anchoring (`scrollanchor.html`); Chrome's answers
/// are in `scrollanchor.chrome.txt`.
#[test]
fn the_scroll_anchoring_probe_answers_are_chromes() {
    let Some(exe) = chrome() else {
        eprintln!("Chrome is not installed: skipped");
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../chrominos-engine/tests/frames");
    let site = nav_server::Site::start(dir.clone());
    let drive = |tab: &Tab| {
        for t in ["mousePressed", "mouseReleased"] {
            tab.call("Input.dispatchMouseEvent", json!({"type": t, "x": 50, "y": 50, "button": "left", "clickCount": 1}));
        }
    };
    let answers = site.normalize(&chrome_answers_driven(&exe, site.port, "scrollanchor", Some(&drive)));
    let file = dir.join("scrollanchor.chrome.txt");
    if std::env::var_os("CHROMINOS_RECORD").is_some() {
        std::fs::write(&file, format!("{answers}\n")).unwrap();
        return;
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap().trim_end(), answers.trim_end(), "Chrome's answers differ from scrollanchor.chrome.txt (CHROMINOS_RECORD=1 records them)");
}
