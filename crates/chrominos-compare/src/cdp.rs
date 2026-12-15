//! Headless Chrome driven over the DevTools protocol, for the site
//! comparison (FR-CMP-7): it records a page's network traffic with
//! `Fetch` interception at the response stage, or replays a recording to
//! Chrome at the request stage, under a fixed viewport, DPR and virtual
//! time, then takes screenshots at given scroll offsets.

use chrominos_devtools::client::{self, Connection};
use chrominos_net::Url;
use chrominos_net::replay::{self, Recorded};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

type Replies = Arc<(Mutex<HashMap<u64, Value>>, Condvar)>;

/// A headless Chrome with one page under control.
pub struct Chrome {
    child: Child,
    conn: Arc<Connection>,
    replies: Replies,
    events: Receiver<Value>,
    profile: PathBuf,
}

/// What the page's network goes to.
pub enum Mode<'a> {
    /// The network, writing every response into the directory.
    Record(&'a Path),
    /// Only the recording in the directory; nothing reaches the network.
    Replay(&'a Path),
}

/// What a load produced.
pub struct Loaded {
    /// Requests the recording could not answer (replay), or responses that
    /// could not be read (record).
    pub misses: Vec<String>,
    /// Responses written (record) or answered (replay).
    pub answered: usize,
}

impl Chrome {
    /// Starts Chrome headless with a fresh profile at `width`×`height`, DPR 1.
    /// When replaying, every host resolves to nothing, so a request the
    /// interception misses fails instead of reaching the network.
    ///
    /// # Errors
    /// Chrome failing to start or to open its DevTools endpoint.
    pub fn launch(chrome: &Path, width: u32, height: u32, offline: bool) -> Result<Self, String> {
        let profile = std::env::temp_dir().join(format!("chrominos-sites-{}-{}", std::process::id(), Instant::now().elapsed().as_nanos()));
        let _ = std::fs::remove_dir_all(&profile);
        let mut cmd = Command::new(chrome);
        cmd.args([
            "--headless=new",
            "--remote-debugging-port=0",
            "--hide-scrollbars",
            "--force-device-scale-factor=1",
            "--default-background-color=ffffffff",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-extensions",
            "--disable-sync",
            "--disable-background-networking",
            "--disable-component-update",
            "--mute-audio",
            "--run-all-compositor-stages-before-draw",
        ])
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg(format!("--window-size={width},{height}"));
        if offline {
            cmd.arg("--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1");
        }
        let mut child = cmd
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to launch Chrome: {e}"))?;
        let stderr = child.stderr.take().ok_or("no stderr")?;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut tx = Some(tx);
            // Keep draining, or Chrome blocks on a full pipe.
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Some(rest) = line.strip_prefix("DevTools listening on ws://127.0.0.1:")
                    && let Some(t) = tx.take()
                {
                    let _ = t.send(rest.split('/').next().and_then(|p| p.parse::<u16>().ok()));
                }
            }
        });
        let port = match rx.recv_timeout(Duration::from_secs(30)) {
            Ok(Some(p)) => p,
            _ => {
                let _ = child.kill();
                return Err("Chrome opened no DevTools endpoint".into());
            }
        };
        // A tab of our own: headless Chrome does not always list the one
        // it opened with.
        let wait = Instant::now();
        let path = loop {
            let opened = client::http(port, "PUT", "/json/new?about:blank").ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
            if let Some(p) = opened
                .as_ref()
                .and_then(|t| t["webSocketDebuggerUrl"].as_str())
                .and_then(|u| u.find("/devtools/").map(|i| u[i..].to_owned()))
            {
                break p;
            }
            if wait.elapsed() > Duration::from_secs(15) {
                let _ = child.kill();
                return Err("Chrome opened no tab".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let replies: Replies = Arc::new((Mutex::new(HashMap::new()), Condvar::new()));
        let (etx, events) = std::sync::mpsc::channel();
        let r = Arc::clone(&replies);
        let conn = Connection::open(port, &path, move |_, v: Value| {
            if let Some(id) = v["id"].as_u64() {
                r.0.lock().unwrap_or_else(PoisonError::into_inner).insert(id, v);
                r.1.notify_all();
            } else {
                let _ = etx.send(v);
            }
        })
        .map_err(|e| e.to_string())?;
        Ok(Self { child, conn, replies, events, profile })
    }

    fn send(&self, method: &str, params: Value) -> Result<u64, String> {
        self.conn.send(method, params).map_err(|e| format!("{method}: {e}"))
    }

    /// Sends a command and waits for its result (events queue meanwhile).
    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.send(method, params)?;
        let deadline = Instant::now() + Duration::from_secs(60);
        let (lock, cv) = &*self.replies;
        let mut map = lock.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(v) = map.remove(&id) {
                return if v["error"].is_null() { Ok(v["result"].clone()) } else { Err(format!("{method}: {}", v["error"])) };
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!("{method}: no reply"));
            }
            map = cv.wait_timeout(map, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Loads `url` with its network going where `mode` says, at virtual
    /// time `start_ms` (milliseconds since the epoch), and lets
    /// `budget_ms` of virtual time pass once the network is idle, as
    /// `--virtual-time-budget` does.
    ///
    /// # Errors
    /// Protocol failures and timeouts.
    pub fn load(&self, url: &str, width: u32, height: u32, mode: &Mode<'_>, start_ms: f64, budget_ms: u32) -> Result<Loaded, String> {
        self.call("Page.enable", json!({}))?;
        self.call("Network.enable", json!({}))?;
        self.call("Network.setCacheDisabled", json!({"cacheDisabled": true}))?;
        self.call("Network.setBypassServiceWorker", json!({"bypass": true}))?;
        self.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width": width, "height": height, "deviceScaleFactor": 1, "mobile": false}),
        )?;
        let stage = if matches!(mode, Mode::Record(_)) { "Response" } else { "Request" };
        self.call("Fetch.enable", json!({"patterns": [{"urlPattern": "*", "requestStage": stage}]}))?;
        self.send("Page.navigate", json!({"url": url}))?;
        let mut out = Loaded { misses: Vec::new(), answered: 0 };
        // Real time: virtual time stands still while fetches are pending,
        // and a recording goes at the speed of this machine's link.
        let deadline = Instant::now() + Duration::from_secs(300);
        let mut started = false;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let ev = match self.events.recv_timeout(left) {
                Ok(ev) => {
                    if std::env::var_os("CDP_DEBUG").is_some() {
                        eprintln!(
                            "[cdp] {} {}",
                            ev["method"],
                            if ev["params"]["request"].is_null() {
                                ev["params"].to_string()
                            } else {
                                ev["params"]["request"]["url"].to_string()
                            }
                        );
                    }
                    ev
                }
                Err(RecvTimeoutError::Timeout) => return Err("the page did not settle in 300 s".into()),
                Err(RecvTimeoutError::Disconnected) => return Err("Chrome closed the connection".into()),
            };
            match ev["method"].as_str().unwrap_or("") {
                // Virtual time starts when the navigation commits (Chrome's
                // own `waitForNavigation` lets an about:blank tab spend it
                // first, and a policy set while the navigation swaps
                // renderers takes the new one down).
                "Page.frameNavigated" if !started && ev["params"]["frame"]["parentId"].is_null() => {
                    started = true;
                    self.send(
                        "Emulation.setVirtualTimePolicy",
                        json!({"policy": "pauseIfNetworkFetchesPending", "budget": budget_ms, "initialVirtualTime": start_ms / 1000.0}),
                    )?;
                }
                "Emulation.virtualTimeBudgetExpired" => break,
                "Fetch.requestPaused" => match mode {
                    Mode::Record(dir) => self.record(dir, &ev["params"], &mut out)?,
                    Mode::Replay(dir) => self.replay(dir, &ev["params"], &mut out)?,
                },
                // A redirect hop the interception may not show: the
                // response that sent the request on.
                "Network.requestWillBeSent" => {
                    if let Mode::Record(dir) = mode
                        && let Some(redirect) = ev["params"]["redirectResponse"].as_object()
                    {
                        let p = &ev["params"];
                        let method = p["request"]["method"].as_str().unwrap_or("GET");
                        if let Some(u) = redirect.get("url").and_then(Value::as_str).and_then(|u| Url::parse(u).ok()) {
                            let status = redirect.get("status").and_then(Value::as_u64).and_then(|s| u16::try_from(s).ok()).unwrap_or(302);
                            let headers = headers_from_object(redirect.get("headers").unwrap_or(&Value::Null));
                            let method = if status == 303 { "GET" } else { method };
                            replay::write_to(dir, method, &u, None, &Recorded { url: u.clone(), status, headers, body: Vec::new() });
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }

    fn record(&self, dir: &Path, p: &Value, out: &mut Loaded) -> Result<(), String> {
        let id = p["requestId"].as_str().unwrap_or_default().to_owned();
        let (method, url, body) = request_of(p);
        if p["responseErrorReason"].is_string() || p["responseStatusCode"].is_null() {
            return self.call("Fetch.continueRequest", json!({"requestId": id})).map(drop);
        }
        let status = p["responseStatusCode"].as_u64().and_then(|s| u16::try_from(s).ok()).unwrap_or(200);
        let headers = headers_from_array(&p["responseHeaders"]);
        let is_redirect = matches!(status, 301 | 302 | 303 | 307 | 308) && headers.iter().any(|(k, _)| k == "location");
        let content = if is_redirect {
            Some(Vec::new())
        } else {
            self.call("Fetch.getResponseBody", json!({"requestId": id})).ok().map(|r| {
                let text = r["body"].as_str().unwrap_or_default();
                if r["base64Encoded"].as_bool() == Some(true) {
                    chrominos_net::base64_decode(text.as_bytes()).unwrap_or_default()
                } else {
                    text.as_bytes().to_vec()
                }
            })
        };
        match (Url::parse(&url), content) {
            (Ok(u), Some(content)) => {
                replay::write_to(dir, &method, &u, body.as_deref(), &Recorded { url: u.clone(), status, headers, body: content });
                out.answered += 1;
            }
            _ => out.misses.push(format!("{method} {url}")),
        }
        self.call("Fetch.continueRequest", json!({"requestId": id})).map(drop)
    }

    fn replay(&self, dir: &Path, p: &Value, out: &mut Loaded) -> Result<(), String> {
        let id = p["requestId"].as_str().unwrap_or_default().to_owned();
        let (method, url, body) = request_of(p);
        // One hop at a time: Chrome follows a recorded redirect itself, so
        // the page knows its final URL.
        let found = Url::parse(&url).ok().and_then(|u| replay::load_entry(dir, &method, &u, body.as_deref()));
        let Some(r) = found else {
            out.misses.push(format!("{method} {url}"));
            return self.call("Fetch.failRequest", json!({"requestId": id, "errorReason": "InternetDisconnected"})).map(drop);
        };
        out.answered += 1;
        let headers: Vec<Value> = r.headers.iter().map(|(k, v)| json!({"name": k, "value": v})).collect();
        self.call(
            "Fetch.fulfillRequest",
            json!({"requestId": id, "responseCode": r.status, "responseHeaders": headers, "body": base64(&r.body)}),
        )
        .map(drop)
    }

    /// Scrolls to `y` (Chrome clamps it to the document) and captures the
    /// viewport as PNG into `out`; the scroll offset reached.
    ///
    /// # Errors
    /// Protocol failures.
    pub fn screenshot(&self, y: u32, out: &Path) -> Result<f64, String> {
        let r = self
            .call("Runtime.evaluate", json!({"expression": format!("window.scrollTo(0, {y}); window.scrollY"), "returnByValue": true}))?;
        let reached = r["result"]["value"].as_f64().unwrap_or(0.0);
        let shot = self.call("Page.captureScreenshot", json!({"format": "png"}))?;
        let png = chrominos_net::base64_decode(shot["data"].as_str().unwrap_or_default().as_bytes()).ok_or("bad screenshot data")?;
        std::fs::write(out, png).map_err(|e| e.to_string())?;
        Ok(reached)
    }
}

impl Drop for Chrome {
    fn drop(&mut self) {
        self.conn.close();
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

/// A paused request's method, URL (with its fragment dropped, as it goes
/// on the wire) and body.
fn request_of(p: &Value) -> (String, String, Option<Vec<u8>>) {
    let req = &p["request"];
    let method = req["method"].as_str().unwrap_or("GET").to_owned();
    let url = req["url"].as_str().unwrap_or_default().to_owned();
    let body = req["postData"].as_str().map(|s| s.as_bytes().to_vec()).or_else(|| {
        let entries = req["postDataEntries"].as_array()?;
        Some(entries.iter().filter_map(|e| chrominos_net::base64_decode(e["bytes"].as_str()?.as_bytes())).flatten().collect())
    });
    (method, url, body)
}

/// Headers as the recording keeps them: lower-case names, one value each
/// (Chrome joins repeated headers with newlines), and nothing about the
/// transfer, since bodies are stored decoded.
fn clean_headers(pairs: impl Iterator<Item = (String, String)>) -> Vec<(String, String)> {
    pairs
        .flat_map(|(k, v)| {
            let k = k.to_ascii_lowercase();
            v.split('\n').map(|v| (k.clone(), v.to_owned())).collect::<Vec<_>>()
        })
        .filter(|(k, _)| !matches!(k.as_str(), "content-encoding" | "content-length" | "transfer-encoding"))
        .collect()
}

fn headers_from_array(v: &Value) -> Vec<(String, String)> {
    let pairs = v.as_array().into_iter().flatten().filter_map(|h| Some((h["name"].as_str()?.to_owned(), h["value"].as_str()?.to_owned())));
    clean_headers(pairs)
}

fn headers_from_object(v: &Value) -> Vec<(String, String)> {
    let pairs = v.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())));
    clean_headers(pairs)
}

/// Standard base64 with padding.
fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                s.push(char::from(A[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                s.push('=');
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips() {
        for input in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar", &[0, 255, 128, 7]] {
            assert_eq!(chrominos_net::base64_decode(base64(input).as_bytes()).as_deref(), Some(input));
        }
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(b"fo"), "Zm8=");
    }

    #[test]
    fn headers_lose_transfer_details_and_split() {
        let h = headers_from_array(&json!([
            {"name": "Content-Type", "value": "text/html"},
            {"name": "Content-Encoding", "value": "br"},
            {"name": "Set-Cookie", "value": "a=1\nb=2"},
        ]));
        assert_eq!(
            h,
            vec![("content-type".into(), "text/html".into()), ("set-cookie".into(), "a=1".into()), ("set-cookie".into(), "b=2".into())]
        );
    }
}
