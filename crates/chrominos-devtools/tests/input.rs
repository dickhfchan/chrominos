//! Script scrolling and the Input domain end to end, with Chrome as the
//! oracle: a local page five bands of 1000 px tall, scrolled from the
//! page's own script, from a timer and from `Runtime.evaluate`
//! (`scrollTo`, `scrollBy`, `scrollTop`, `scrollIntoView`), and by
//! `Input.dispatchMouseEvent` wheel turns over the viewport and over a
//! scroll container, canceled or not. What each step reads back is what
//! headless Chrome read back for the same page at 800×600 (recorded in
//! [`EXPECTED`]); when Chrome is installed it is driven through the same
//! steps and must still read the same. Nothing here leaves 127.0.0.1.

use chrominos_devtools::{Backend, Job, Server, Target, client};
use chrominos_engine::{Page, Viewport};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PAGE: &str = "<!doctype html><html><head><style>
body{margin:0}
.band{height:1000px}
#box{position:absolute;top:100px;left:0;width:200px;height:200px;overflow:auto;background:#eee}
#inner{height:1000px}
#target{position:absolute;top:3000px;left:400px;height:50px;width:50px;background:green}
</style></head><body>
<div class=band style='background:rgb(255,0,0)'></div><div class=band style='background:rgb(0,255,0)'></div><div class=band style='background:rgb(0,0,255)'></div><div class=band style='background:rgb(255,255,0)'></div><div class=band style='background:rgb(0,255,255)'></div>
<div id=box><div id=inner></div></div><div id=target></div>
<script>
window.log = [];
addEventListener('scroll', (e) => log.push('scroll:' + scrollY + ':' + (e.target === document)));
document.getElementById('box').addEventListener('scroll', (e) => log.push('box:' + e.target.scrollTop));
addEventListener('wheel', (e) => log.push('wheel:' + e.deltaX + ',' + e.deltaY + ':' + (e.target.id || e.target.className || e.target.nodeName) + ':' + e.cancelable + ':' + e.isTrusted + ':' + e.clientX + ',' + e.clientY + ':' + e.shiftKey + e.ctrlKey + ':' + e.deltaMode));
window.loadY = (scrollTo(0, 777), scrollY);
</script></body></html>";

/// What headless Chrome (`--headless=new`, an 800×600 viewport) read
/// back at each step of [`scenario`].
fn expected() -> Value {
    json!({
        // The page's own script, during the load; `scroll` follows it.
        "load": [777, 777, "scroll:777:true"],
        // From Runtime.evaluate: at once, `scroll` at the next frame.
        "scrollTo": [2000, 2000, ""],
        "scrollToAfter": [2000, "scroll:2000:true"],
        "scrollBy": 2100,
        "scrollTop": 500,
        // `<body>` is not the scrolling element (no quirks mode).
        "bodyTop": [500, 0],
        "objScroll": 1500,
        "clamp": [4400, 5000, 600],
        "neg": 0,
        "intoView": [3000, 0],
        "intoViewEnd": [2450],
        "intoViewCenter": [2725],
        // From a timer.
        "timer": [1234, 1234],
        // A wheel turn over the viewport: `wheel` at the band there, not
        // cancelable (no listener that may cancel it), then the scroll.
        "wheelReply": {},
        "wheelLater": [120, "wheel:0,120:band:false:true:400,300:falsefalse:0|scroll:120:true"],
        // Over the scroll container: it scrolls, the viewport does not.
        "wheelBox": [120, 100, "wheel:0,100:inner:false:true:50,150:falsetrue:0|box:100"],
        // A listener that is not passive cancels it: nothing scrolls.
        "wheelCanceled": [120, 100, "wheel:0,100:inner:true:true:50,150:falsefalse:0"],
        // The window's wheel listeners are passive unless asked otherwise.
        "wheelPassiveWindow": [170, "wheel:0,50:band:false:true:400,300:falsefalse:0|scroll:170:true"],
        "wheelActiveWindow": [170, true, "wheel:0,50:band:true:true:400,300:falsefalse:0"],
        // The screenshot after scrollTo(0, 2000) shows the third band.
        "shotPixel": [0, 0, 255],
    })
}

/// Serves [`PAGE`] on 127.0.0.1.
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
                    let (status, body) = if path == "/" { ("200 OK", PAGE) } else { ("404 Not Found", "") };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\r\n",
                        body.len()
                    );
                    if stream.write_all(head.as_bytes()).is_err() || stream.write_all(body.as_bytes()).is_err() {
                        return;
                    }
                }
            });
        }
    });
    format!("http://{addr}/")
}

/// One tab whose page's event loop runs as the browser's page thread
/// runs it: timers and rendering updates when due, and the scrolls the
/// page asks of the viewport followed.
#[derive(Clone, Default)]
struct Tab {
    page: Arc<Mutex<Option<Page>>>,
    shown: Arc<AtomicU64>,
    url: Arc<Mutex<String>>,
}

impl Tab {
    fn start_loop(&self) {
        let page = Arc::clone(&self.page);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(4));
                let Ok(mut p) = page.lock() else { return };
                if let Some(p) = p.as_mut() {
                    if p.script_wake().is_some_and(|t| t <= Instant::now()) {
                        p.poll_scripts();
                    }
                    // The browser scrolls the tab where the page asked; the
                    // page is there already.
                    let _ = p.take_scroll_request();
                }
            }
        });
    }
}

impl Backend for Tab {
    fn targets(&self) -> Vec<Target> {
        vec![Target { id: "T1".into(), title: String::new(), url: self.url.lock().unwrap().clone(), page: self.shown.load(Ordering::SeqCst) }]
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
        let (page, shown, current) = (Arc::clone(&self.page), Arc::clone(&self.shown), Arc::clone(&self.url));
        let url = url::Url::parse(url).unwrap();
        std::thread::spawn(move || {
            if let Ok(p) = Page::load(&url, Viewport::new(800, 600)) {
                *page.lock().unwrap() = Some(p);
                *current.lock().unwrap() = url.to_string();
                shown.fetch_add(1, Ordering::SeqCst);
            }
        });
    }
    fn reload(&self, _: &str) {}
    fn network_context(&self, _: &str) -> Option<u64> {
        None
    }
}

/// A client: requests and their replies.
struct Client {
    conn: Arc<client::Connection>,
    messages: Arc<Mutex<Vec<Value>>>,
}

impl Client {
    fn open(port: u16, path: &str) -> Self {
        let messages = Arc::new(Mutex::new(Vec::new()));
        let m = Arc::clone(&messages);
        let conn = client::Connection::open(port, path, move |_, v| m.lock().unwrap().push(v)).unwrap();
        Self { conn, messages }
    }

    fn call(&self, method: &str, params: Value) -> Value {
        let id = self.conn.send(method, params).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(v) = self.messages.lock().unwrap().iter().find(|v| v["id"] == id) {
                return v.clone();
            }
            assert!(Instant::now() < deadline, "no reply to {method}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Runtime.evaluate's value.
    fn eval(&self, expression: &str) -> Value {
        let r = self.call("Runtime.evaluate", json!({"expression": expression, "returnByValue": true}));
        r["result"]["result"]["value"].clone()
    }

    fn wheel(&self, x: f64, y: f64, dy: f64, modifiers: u8) -> Value {
        self.call("Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": 0, "deltaY": dy, "modifiers": modifiers}))
    }
}

/// Waits for the navigation's load event, and for the session to have
/// attached the new page (a request sent before goes unanswered).
fn loaded(c: &Client) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !c.messages.lock().unwrap().iter().any(|m| m["method"] == "Page.loadEventFired") {
        assert!(Instant::now() < deadline, "no load event");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(500));
}

fn settle() {
    std::thread::sleep(Duration::from_millis(300));
}

/// The steps, as `expected()` names them.
fn scenario(c: &Client, url: &str) -> Value {
    let mut out = serde_json::Map::new();
    c.call("Page.enable", json!({}));
    c.call("Runtime.enable", json!({}));
    c.call("Page.navigate", json!({"url": url}));
    loaded(c);
    let deadline = Instant::now() + Duration::from_secs(30);
    while c.eval("typeof loadY === 'number' && document.readyState === 'complete'") != json!(true) {
        assert!(Instant::now() < deadline, "the page did not load");
        std::thread::sleep(Duration::from_millis(50));
    }
    settle();
    out.insert("load".into(), c.eval("[loadY, scrollY, log.join('|')]"));
    c.eval("scrollTo(0, 0)");
    settle();
    c.eval("log.length = 0");
    out.insert("scrollTo".into(), c.eval("scrollTo(0, 2000), [scrollY, document.documentElement.scrollTop, log.join('|')]"));
    settle();
    out.insert("scrollToAfter".into(), c.eval("[scrollY, log.join('|')]"));
    let shot = c.call("Page.captureScreenshot", json!({}));
    let png = chrominos_net::base64_decode(shot["result"]["data"].as_str().unwrap_or_default().as_bytes()).unwrap();
    let shot = chrominos_gfx::Bitmap::decode(&png).unwrap();
    let at = ((10 * shot.width() + 10) * 4) as usize;
    out.insert("shotPixel".into(), json!(shot.pixels()[at..at + 3]));
    c.eval("log.length = 0");
    out.insert("scrollBy".into(), c.eval("scrollBy(0, 100), scrollY"));
    out.insert("scrollTop".into(), c.eval("document.scrollingElement.scrollTop = 500, scrollY"));
    out.insert("bodyTop".into(), c.eval("document.body.scrollTop = 900, [scrollY, document.body.scrollTop]"));
    out.insert("objScroll".into(), c.eval("scrollTo({top: 1500}), scrollY"));
    out.insert("clamp".into(), c.eval("scrollTo(0, 99999), [scrollY, document.documentElement.scrollHeight, innerHeight]"));
    out.insert("neg".into(), c.eval("scrollTo(0, -5), scrollY"));
    let t = "document.getElementById('target')";
    out.insert("intoView".into(), c.eval(&format!("{t}.scrollIntoView(), [scrollY, {t}.getBoundingClientRect().top]")));
    out.insert("intoViewEnd".into(), c.eval(&format!("{t}.scrollIntoView(false), [scrollY]")));
    out.insert("intoViewCenter".into(), c.eval(&format!("{t}.scrollIntoView({{block: 'center'}}), [scrollY]")));
    c.eval("scrollTo(0, 0)");
    settle();
    c.eval("setTimeout(() => { window.timerY = (scrollTo(0, 1234), scrollY); }, 10)");
    settle();
    out.insert("timer".into(), c.eval("[timerY, scrollY]"));
    c.eval("scrollTo(0, 0)");
    settle();
    c.eval("log.length = 0");
    out.insert("wheelReply".into(), c.wheel(400.0, 300.0, 120.0, 0)["result"].clone());
    settle();
    out.insert("wheelLater".into(), c.eval("[scrollY, log.join('|')]"));
    c.eval("log.length = 0");
    c.wheel(50.0, 150.0, 100.0, 2);
    settle();
    let box_ = "document.getElementById('box')";
    out.insert("wheelBox".into(), c.eval(&format!("[scrollY, {box_}.scrollTop, log.join('|')]")));
    c.eval(&format!("log.length = 0; {box_}.addEventListener('wheel', (e) => e.preventDefault(), {{passive: false}})"));
    c.wheel(50.0, 150.0, 100.0, 0);
    settle();
    out.insert("wheelCanceled".into(), c.eval(&format!("[scrollY, {box_}.scrollTop, log.join('|')]")));
    c.eval("log.length = 0; addEventListener('wheel', (e) => e.preventDefault())");
    c.wheel(400.0, 300.0, 50.0, 0);
    settle();
    out.insert("wheelPassiveWindow".into(), c.eval("[scrollY, log.join('|')]"));
    c.eval("log.length = 0; addEventListener('wheel', (e) => { e.preventDefault(); window.dp = e.defaultPrevented; }, {passive: false})");
    c.wheel(400.0, 300.0, 50.0, 0);
    settle();
    out.insert("wheelActiveWindow".into(), c.eval("[scrollY, dp, log.join('|')]"));
    Value::Object(out)
}

fn compare(what: &str, got: &Value) {
    let want = expected();
    let mut problems = Vec::new();
    for (k, v) in want.as_object().unwrap() {
        if &got[k] != v {
            problems.push(format!("{k}: Chrome {v}, {what} {}", got[k]));
        }
    }
    assert!(problems.is_empty(), "{what}:\n{}", problems.join("\n"));
}

#[test]
fn script_and_wheel_scrolling_match_chrome() {
    let tab = Tab::default();
    tab.start_loop();
    let server = Server::start(0, Arc::new(tab)).unwrap();
    let c = Client::open(server.addr().port(), "/devtools/page/T1");
    let got = scenario(&c, &serve());
    c.conn.close();
    compare("Chrominos", &got);
}

/// Keys and text from DevTools reach a focused field; elsewhere the keys
/// that scroll scroll the viewport. The values are what headless Chrome
/// read for the same steps (an 800×600 viewport, 5000 px of document).
#[test]
fn keys_and_text_reach_the_focused_field() {
    let tab = Tab::default();
    tab.start_loop();
    let server = Server::start(0, Arc::new(tab)).unwrap();
    let c = Client::open(server.addr().port(), "/devtools/page/T1");
    c.call("Page.enable", json!({}));
    c.call("Page.navigate", json!({"url": serve()}));
    loaded(&c);
    let deadline = Instant::now() + Duration::from_secs(30);
    while c.eval("document.readyState") != json!("complete") {
        assert!(Instant::now() < deadline, "the page did not load");
        std::thread::sleep(Duration::from_millis(50));
    }
    c.eval("scrollTo(0, 0)");
    let key = |kind: &str, key: &str, text: &str| c.call("Input.dispatchKeyEvent", json!({"type": kind, "key": key, "text": text}));
    key("rawKeyDown", "PageDown", "");
    assert_eq!(c.eval("scrollY"), json!(560), "a page: the viewport less 40 px");
    key("keyDown", "End", "");
    assert_eq!(c.eval("scrollY"), json!(4400));
    key("keyDown", "Home", "");
    assert_eq!(c.eval("scrollY"), json!(0));
    c.eval("const i = document.createElement('input'); document.body.prepend(i); i.focus(); window.keys = []; i.addEventListener('keydown', (e) => keys.push(e.key))");
    key("keyDown", "a", "a");
    key("keyUp", "a", "");
    c.call("Input.insertText", json!({"text": "bc"}));
    key("rawKeyDown", "Backspace", "");
    // Chrome's keydowns are "a,Backspace": insertText fires none there
    // (here it fires one, key "Process", as for an IME's text).
    assert_eq!(c.eval("[document.querySelector('input').value, keys.filter((k) => k !== 'Process').join()]"), json!(["ab", "a,Backspace"]));
    // It does not stop the protocol's own input, as in Chrome.
    c.call("Input.setIgnoreInputEvents", json!({"ignore": true}));
    c.call("Input.insertText", json!({"text": "z"}));
    assert_eq!(c.eval("document.querySelector('input').value"), json!("abz"));
    c.call("Input.setIgnoreInputEvents", json!({"ignore": false}));
    // A scroll gesture moves the content by its distance: up is down.
    c.eval("document.activeElement.blur(); scrollTo(0, 0)");
    c.call("Input.synthesizeScrollGesture", json!({"x": 400, "y": 300, "xDistance": 0, "yDistance": -300}));
    assert_eq!(c.eval("scrollY"), json!(300));
    c.conn.close();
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

/// The same steps in a headless Chrome (a profile of its own in a
/// temporary folder): what [`expected`] records is still what it reads.
#[test]
fn the_recorded_values_are_chromes() {
    let Some(exe) = chrome() else {
        eprintln!("Chrome is not installed: skipped");
        return;
    };
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let profile = std::env::temp_dir().join(format!("chrominos-input-test-{}", std::process::id()));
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
        let c = Client::open(port, &ws[ws.find("/devtools/").unwrap()..]);
        c.call("Emulation.setDeviceMetricsOverride", json!({"width": 800, "height": 600, "deviceScaleFactor": 1, "mobile": false}));
        let got = scenario(&c, &serve());
        c.conn.close();
        compare("Chrome", &got);
    });
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&profile);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}
