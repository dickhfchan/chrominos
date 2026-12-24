//! The Network domain end to end (ADR-0072): a local server's page with a
//! stylesheet, a script, an image and a `fetch()`, loaded in a tab while a
//! client has `Network.enable`d; the events and bodies it gets, and, when
//! Chrome is installed, the same page in a headless Chrome to compare the
//! fields its events carry. Nothing here leaves 127.0.0.1.

use chrominos_devtools::{Backend, Job, Server, Target, client};
use chrominos_engine::{Page, Viewport};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A 1×1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00,
    0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63,
    0xf8, 0xcf, 0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44,
    0xae, 0x42, 0x60, 0x82,
];
const CSS: &str = "body { color: rgb(1, 2, 3); }\n";
const JS: &str = "fetch('/data.json').then(r => r.text()).then(t => { document.title = t; });\n";
const HTML: &str = "<!doctype html><html><head><link rel=stylesheet href=style.css><script src=app.js></script></head>\
                    <body><p>Network</p><img src=img.png></body></html>";
const JSON_BODY: &str = "{\"ok\":true}";

/// Serves the page's five resources over HTTP/1.1 on 127.0.0.1.
fn serve() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut stream = stream;
                let mut r = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    loop {
                        let mut h = String::new();
                        if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                            break;
                        }
                    }
                    let (ty, body): (&str, &[u8]) = match path.as_str() {
                        "/" => ("text/html; charset=utf-8", HTML.as_bytes()),
                        "/style.css" => ("text/css", CSS.as_bytes()),
                        "/app.js" => ("text/javascript", JS.as_bytes()),
                        "/img.png" => ("image/png", PNG),
                        "/data.json" => ("application/json", JSON_BODY.as_bytes()),
                        _ => ("text/plain", b"" as &[u8]),
                    };
                    let status = if body.is_empty() { "404 Not Found" } else { "200 OK" };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {ty}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\r\n",
                        body.len()
                    );
                    if stream.write_all(head.as_bytes()).is_err() || stream.write_all(body).is_err() {
                        return;
                    }
                }
            });
        }
    });
    format!("http://{addr}/")
}

/// Network contexts for the tests' tabs, one each (the tests run at
/// once, in one process).
static CONTEXTS: AtomicU64 = AtomicU64::new(0x7e57_0001);

/// One tab: its page, loaded on a thread of its own as the browser's
/// loader threads load, in the tab's network context.
struct Tab {
    context: u64,
    page: Arc<Mutex<Option<Page>>>,
    shown: Arc<AtomicU64>,
    url: Arc<Mutex<String>>,
}

impl Backend for Tab {
    fn targets(&self) -> Vec<Target> {
        vec![Target {
            id: "T1".into(),
            title: String::new(),
            url: self.url.lock().unwrap().clone(),
            page: self.shown.load(Ordering::SeqCst),
        }]
    }
    fn run(&self, target: &str, job: Job) -> bool {
        let mut page = self.page.lock().unwrap();
        match page.as_mut() {
            Some(p) if target == "T1" => {
                job(p);
                true
            }
            _ => false,
        }
    }
    fn navigate(&self, _: &str, url: &str) {
        let (page, shown, current, context) = (Arc::clone(&self.page), Arc::clone(&self.shown), Arc::clone(&self.url), self.context);
        let url = url::Url::parse(url).unwrap();
        std::thread::spawn(move || {
            chrominos_net::observe::set_context(Some(context));
            if let Ok(p) = Page::load(&url, Viewport::new(800, 600)) {
                *page.lock().unwrap() = Some(p);
                *current.lock().unwrap() = url.to_string();
                shown.fetch_add(1, Ordering::SeqCst);
            }
        });
    }
    fn reload(&self, _: &str) {}
    fn network_context(&self, _: &str) -> Option<u64> {
        Some(self.context)
    }
}

/// A client's messages, as they arrive.
struct Recorder {
    conn: Arc<client::Connection>,
    messages: Arc<Mutex<Vec<Value>>>,
}

impl Recorder {
    fn open(port: u16, path: &str) -> Self {
        let messages = Arc::new(Mutex::new(Vec::new()));
        let m = Arc::clone(&messages);
        let conn = client::Connection::open(port, path, move |_, v| m.lock().unwrap().push(v)).unwrap();
        Self { conn, messages }
    }

    fn wait_for(&self, what: &str, done: impl Fn(&[Value]) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(&self.messages.lock().unwrap()) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn call(&self, method: &str, params: Value) -> Value {
        let id = self.conn.send(method, params).unwrap();
        self.wait_for(method, |m| m.iter().any(|v| v["id"] == id));
        self.messages.lock().unwrap().iter().find(|v| v["id"] == id).cloned().unwrap()
    }

    fn events(&self) -> Vec<Value> {
        self.messages.lock().unwrap().iter().filter(|v| v["method"].as_str().is_some_and(|m| m.starts_with("Network."))).cloned().collect()
    }
}

fn path_of(url: &str) -> String {
    url::Url::parse(url).map(|u| u.path().to_owned()).unwrap_or_default()
}

/// Network events by the path of the request they are about.
fn by_path(events: &[Value]) -> HashMap<String, Vec<Value>> {
    let mut paths: HashMap<String, String> = HashMap::new();
    let mut out: HashMap<String, Vec<Value>> = HashMap::new();
    for e in events {
        let p = &e["params"];
        let id = p["requestId"].as_str().unwrap_or_default().to_owned();
        if e["method"] == "Network.requestWillBeSent" {
            paths.insert(id.clone(), path_of(p["request"]["url"].as_str().unwrap_or_default()));
        }
        if let Some(path) = paths.get(&id) {
            out.entry(path.clone()).or_default().push(e.clone());
        }
    }
    out
}

fn finished(events: &[Value], path: &str) -> bool {
    by_path(events).get(path).is_some_and(|es| es.iter().any(|e| e["method"] == "Network.loadingFinished"))
}

const PATHS: [(&str, &str); 5] =
    [("/", "Document"), ("/style.css", "Stylesheet"), ("/app.js", "Script"), ("/img.png", "Image"), ("/data.json", "Fetch")];

/// Loads the page in Chrominos with Network enabled; the client.
fn chrominos_load(base: &str, context: u64) -> Recorder {
    let tab = Tab { context, page: Arc::default(), shown: Arc::default(), url: Arc::default() };
    let server = Server::start(0, Arc::new(tab)).unwrap();
    let rec = Recorder::open(server.addr().port(), "/devtools/page/T1");
    assert_eq!(rec.call("Network.enable", json!({"maxPostDataSize": 65536}))["result"], json!({}));
    rec.call("Page.enable", json!({}));
    rec.call("Page.navigate", json!({"url": base}));
    rec.wait_for("every resource", |m| {
        let events: Vec<Value> = m.iter().filter(|v| v["method"].as_str().is_some_and(|x| x.starts_with("Network."))).cloned().collect();
        PATHS.iter().all(|(p, _)| finished(&events, p))
    });
    rec
}

#[test]
fn a_page_load_is_reported_as_chrome_reports_it() {
    let base = serve();
    let context = CONTEXTS.fetch_add(2, Ordering::SeqCst);
    // A request in another tab's context is not this tab's.
    let other = std::thread::spawn({
        let base = base.clone();
        move || {
            chrominos_net::observe::set_context(Some(context + 1));
            std::thread::sleep(Duration::from_millis(300));
            let _ = chrominos_net::fetch(&url::Url::parse(&format!("{base}style.css?other")).unwrap());
        }
    });
    let rec = chrominos_load(&base, context);
    other.join().unwrap();
    let events = rec.events();
    let paths = by_path(&events);
    assert!(
        !events.iter().any(|e| e["params"]["request"]["url"].as_str().is_some_and(|u| u.contains("?other"))),
        "another context's request is not reported"
    );
    let doc = &paths["/"][0]["params"];
    let loader = doc["loaderId"].as_str().unwrap().to_owned();
    assert_eq!(doc["requestId"], doc["loaderId"], "a document's request id is its loader id");
    assert_eq!(doc["initiator"]["type"], "other");
    for (path, kind) in PATHS {
        let es = &paths[path];
        let names: Vec<&str> = es.iter().map(|e| e["method"].as_str().unwrap()).collect();
        let at = |m: &str| names.iter().position(|n| *n == m).unwrap_or_else(|| panic!("{path}: no {m} in {names:?}"));
        assert!(at("Network.requestWillBeSent") < at("Network.responseReceived"), "{path}: {names:?}");
        assert!(at("Network.responseReceived") < at("Network.loadingFinished"), "{path}: {names:?}");
        assert_eq!(names.iter().filter(|n| **n == "Network.requestWillBeSent").count(), 1, "{path}: listed once, preloaded or not");
        let sent = &es[at("Network.requestWillBeSent")]["params"];
        assert_eq!(sent["type"], kind, "{path}");
        assert_eq!(sent["loaderId"], loader.as_str(), "{path}");
        assert_eq!(sent["request"]["method"], "GET");
        assert!(sent["timestamp"].as_f64().unwrap() > 0.0 && sent["wallTime"].as_f64().unwrap() > 1.0e9, "{path}");
        let resp = &es[at("Network.responseReceived")]["params"];
        assert_eq!(resp["type"], kind, "{path}");
        assert_eq!(resp["response"]["status"], 200, "{path}");
        assert_eq!(resp["response"]["remoteIPAddress"], "127.0.0.1", "{path}");
        assert!(resp["response"]["timing"]["requestTime"].as_f64().unwrap() > 0.0, "{path}");
        assert!(resp["response"]["headers"]["content-type"].is_string(), "{path}");
        let done = &es[at("Network.loadingFinished")]["params"];
        assert!(done["encodedDataLength"].as_f64().unwrap() > 0.0, "{path}");
        assert!(done["timestamp"].as_f64() >= sent["timestamp"].as_f64(), "{path}");
        assert!(names.contains(&"Network.requestWillBeSentExtraInfo"), "{path}: the headers sent");
        assert!(names.contains(&"Network.responseReceivedExtraInfo"), "{path}: the headers received");
    }
    assert_eq!(paths["/style.css"][0]["params"]["initiator"]["type"], "parser");
    assert_eq!(paths["/data.json"][0]["params"]["initiator"]["type"], "script");
    let id = |path: &str| paths[path][0]["params"]["requestId"].clone();
    let css = rec.call("Network.getResponseBody", json!({"requestId": id("/style.css")}));
    assert_eq!(css["result"], json!({"body": CSS, "base64Encoded": false}));
    let json_body = rec.call("Network.getResponseBody", json!({"requestId": id("/data.json")}));
    assert_eq!(json_body["result"]["body"], JSON_BODY);
    let png = rec.call("Network.getResponseBody", json!({"requestId": id("/img.png")}));
    assert_eq!(png["result"]["base64Encoded"], true);
    assert_eq!(chrominos_net::base64_decode(png["result"]["body"].as_str().unwrap().as_bytes()).unwrap(), PNG);
    let none = rec.call("Network.getResponseBody", json!({"requestId": "nope"}));
    assert_eq!(none["error"]["message"], "No resource with given identifier found");
    rec.conn.close();
}

/// Where Chrome is, if installed.
fn chrome() -> Option<std::path::PathBuf> {
    std::env::var_os("CHROMINOS_CHROME")
        .map(Into::into)
        .into_iter()
        .chain(
            ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/usr/bin/google-chrome", "/usr/bin/chromium"].map(Into::into),
        )
        .find(|p: &std::path::PathBuf| p.exists())
}

/// The keys of an object.
fn keys(v: &Value) -> BTreeSet<String> {
    v.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default()
}

/// The same page in a headless Chrome (a profile of its own in a
/// temporary folder): the events carry the fields Chrome's carry, and
/// each resource is the same type and goes through the same steps.
#[test]
fn the_fields_are_chromes() {
    let Some(exe) = chrome() else {
        eprintln!("Chrome is not installed: skipped");
        return;
    };
    let base = serve();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let profile = std::env::temp_dir().join(format!("chrominos-network-test-{}", std::process::id()));
    let mut child = std::process::Command::new(exe)
        .arg("--headless=new")
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg(format!("--remote-debugging-port={port}"))
        .args(["--no-first-run", "--no-default-browser-check", "--disable-extensions", "about:blank"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let result = std::panic::catch_unwind(|| {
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
        let page = list.as_array().unwrap().iter().find(|t| t["type"] == "page").unwrap();
        let ws = page["webSocketDebuggerUrl"].as_str().unwrap();
        let path = &ws[ws.find("/devtools/").unwrap()..];
        let chrome = Recorder::open(port, path);
        chrome.call("Network.enable", json!({}));
        chrome.call("Page.enable", json!({}));
        chrome.call("Page.navigate", json!({"url": base}));
        chrome.wait_for("every resource in Chrome", |m| {
            let events: Vec<Value> =
                m.iter().filter(|v| v["method"].as_str().is_some_and(|x| x.starts_with("Network."))).cloned().collect();
            PATHS.iter().all(|(p, _)| finished(&events, p))
        });
        let chrome_events = chrome.events();
        chrome.conn.close();

        let ours = chrominos_load(&serve(), CONTEXTS.fetch_add(2, Ordering::SeqCst)).events();
        let (theirs, mine) = (by_path(&chrome_events), by_path(&ours));
        let dump = std::env::var_os("CHROMINOS_NETWORK_VERBOSE").is_some();
        if let Some(file) = std::env::var_os("CHROMINOS_NETWORK_DUMP") {
            let _ = std::fs::write(&file, serde_json::to_string_pretty(&json!({"chrome": chrome_events, "chrominos": ours})).unwrap());
        }
        let mut problems = Vec::new();
        for (path, kind) in PATHS {
            let first = |es: &[Value], m: &str| es.iter().find(|e| e["method"] == m).map(|e| e["params"].clone()).unwrap_or_default();
            for m in ["Network.requestWillBeSent", "Network.responseReceived", "Network.loadingFinished"] {
                let (c, o) = (first(&theirs[path], m), first(&mine[path], m));
                assert_eq!(c["type"], o["type"], "{path} {m}");
                if m != "Network.loadingFinished" {
                    assert_eq!(c["type"], kind, "{path} {m} in Chrome");
                }
                let missing: Vec<String> = keys(&c).difference(&keys(&o)).cloned().collect();
                if !missing.is_empty() {
                    problems.push(format!("{path} {m}: Chrome's fields missing: {missing:?}"));
                }
                for part in ["request", "response"] {
                    let missing: Vec<String> = keys(&c[part]).difference(&keys(&o[part])).cloned().collect();
                    if !missing.is_empty() {
                        problems.push(format!("{path} {m}.{part}: Chrome's fields missing: {missing:?}"));
                    }
                    if dump {
                        eprintln!("{path} {m}.{part}: extra here {:?}", keys(&o[part]).difference(&keys(&c[part])).collect::<Vec<_>>());
                    }
                }
                if part_has_timing(&c) {
                    let missing: Vec<String> =
                        keys(&c["response"]["timing"]).difference(&keys(&o["response"]["timing"])).cloned().collect();
                    if !missing.is_empty() {
                        problems.push(format!("{path} timing: Chrome's fields missing: {missing:?}"));
                    }
                }
            }
            // The main steps in Chrome's order.
            let steps = |es: &[Value]| -> Vec<String> {
                es.iter()
                    .map(|e| e["method"].as_str().unwrap().to_owned())
                    .filter(|m| matches!(m.as_str(), "Network.requestWillBeSent" | "Network.responseReceived" | "Network.loadingFinished"))
                    .collect()
            };
            assert_eq!(steps(&theirs[path]), steps(&mine[path]), "{path}");
            if dump {
                for e in &theirs[path] {
                    eprintln!("chrome {path} {}", e["method"]);
                }
                for e in &mine[path] {
                    eprintln!("chrominos {path} {}", e["method"]);
                }
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
        // Chrome's initiators for the same resources.
        for path in ["/", "/style.css", "/data.json"] {
            assert_eq!(theirs[path][0]["params"]["initiator"]["type"], mine[path][0]["params"]["initiator"]["type"], "{path}");
        }
    });
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&profile);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

fn part_has_timing(params: &Value) -> bool {
    params["response"]["timing"].is_object()
}
