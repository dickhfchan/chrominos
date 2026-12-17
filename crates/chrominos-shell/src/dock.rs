//! DevTools docked in the window (ADR-0041): Chrome's own front-end runs
//! in a headless Chrome started for it, which draws it at the pane's size
//! and sends each new picture (`Page.startScreencast`); the pane shows the
//! latest, and the pointer and keys over it go back as input events
//! (`Input.dispatch*`). One front-end per tab, as in Chrome; only the
//! active tab's draws.

use crate::app::UserEvent;
use chrominos_devtools::client::{self, Connection};
use chrominos_gfx::Bitmap;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use winit::event::{ElementState, KeyEvent};
use winit::event_loop::EventLoopProxy;
use winit::keyboard::{Key, ModifiersState, NamedKey, PhysicalKey};

/// The smallest the pane or the page beside it gets, in CSS px.
const MIN_WIDTH: f32 = 200.0;

/// Shows the close button (✕) Chrome's front-end makes for docked DevTools
/// and keeps hidden when it is not docked by Chrome itself, and reports a
/// press of it to [`CLOSE_BINDING`]. (`can_dock=true` shows it too, but
/// lays out room for the page within the pane.) Waits for the toolbar.
const SHOW_CLOSE: &str = "(async () => {
  for (let i = 0; i < 100; i++) {
    try {
      const { DockController } = (await import('devtools://devtools/bundled/ui/legacy/legacy.js')).DockController;
      const button = DockController.instance().closeButton;
      if (button.element.isConnected) {
        const send = DevToolsAPI.sendMessageToEmbedder;
        DevToolsAPI.sendMessageToEmbedder = function (method, ...rest) {
          if (method === 'closeWindow') chrominosClose('');
          else send.call(this, method, ...rest);
        };
        button.setVisible(true);
        return true;
      }
    } catch {}
    await new Promise(done => setTimeout(done, 100));
  }
  return false;
})()";

/// The function [`SHOW_CLOSE`] calls.
const CLOSE_BINDING: &str = "chrominosClose";

/// The headless Chrome: its debugging port, process and profile.
static CHROME: Mutex<Option<(u16, std::process::Child, std::path::PathBuf)>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The headless Chrome's debugging port, starting it if it is not running.
/// It draws at device scale `scale` (Emulation's scale does not reach
/// the screencast).
fn chrome(scale: f32) -> std::io::Result<u16> {
    let mut running = lock(&CHROME);
    if running.as_mut().is_some_and(|(_, child, _)| child.try_wait().ok().flatten().is_some()) {
        *running = None;
    }
    if let Some((port, ..)) = running.as_ref() {
        return Ok(*port);
    }
    let exe = crate::devtools::chrome_path().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "Chrome is not installed"))?;
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
    remove_stale_profiles();
    // A profile of its own for this process, never the user's.
    let profile = std::env::temp_dir().join(format!("chrominos-devtools-{}", std::process::id()));
    // Through a shell that stops Chrome once this process is gone, however
    // it ends (a crash or a signal skips `shutdown`), or when told to.
    let watch = format!(
        "\"$@\" >/dev/null 2>&1 & c=$!; trap 'kill $c 2>/dev/null; wait $c; exit' TERM; \
         while kill -0 {} 2>/dev/null && kill -0 $c 2>/dev/null; do sleep 1; done; kill $c 2>/dev/null; wait $c",
        std::process::id()
    );
    let child = std::process::Command::new("/bin/sh")
        .args(["-c", &watch, "sh"])
        .arg(exe)
        .arg("--headless=new")
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg(format!("--remote-debugging-port={port}"))
        .arg(format!("--force-device-scale-factor={scale}"))
        .args(["--no-first-run", "--no-default-browser-check", "--disable-extensions", "about:blank"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    *running = Some((port, child, profile));
    drop(running);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while client::http_get(port, "/json/version").is_err() {
        if std::time::Instant::now() > deadline {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "Chrome did not start"));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Ok(port)
}

/// Removes the profiles of Chrominos processes that ended without
/// [`shutdown`] (killed, or crashed).
fn remove_stale_profiles() {
    let Ok(dir) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for entry in dir.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.strip_prefix("chrominos-devtools-")).and_then(|p| p.parse::<u32>().ok()) else { continue };
        let alive = std::process::Command::new("kill").args(["-0", &pid.to_string()]).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        if !alive {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Stops the headless Chrome and removes its profile (the window closed).
pub fn shutdown() {
    if let Some((_, mut child, profile)) = lock(&CHROME).take() {
        // The watching shell stops Chrome and waits for it.
        let _ = std::process::Command::new("kill").arg(child.id().to_string()).status();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(profile);
    }
}

/// One tab's front-end.
struct Docked {
    tab: u64,
    /// Its page in the headless Chrome, once it is up.
    conn: Mutex<Option<Arc<Connection>>>,
    target: Mutex<Option<(u16, String)>>,
    /// Whether it is the active tab's (and draws).
    visible: AtomicBool,
    closed: AtomicBool,
    /// CSS width and height and device scale it draws at.
    size: Mutex<(f32, f32, f32)>,
    /// The last picture and the CSS size it shows.
    frame: Mutex<Option<(Arc<Bitmap>, f32, f32)>>,
}

impl Docked {
    fn new(tab: u64, size: (f32, f32, f32)) -> Self {
        Self {
            tab,
            conn: Mutex::new(None),
            target: Mutex::new(None),
            visible: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            size: Mutex::new(size),
            frame: Mutex::new(None),
        }
    }

    fn send(&self, method: &str, params: Value) {
        if let Some(c) = lock(&self.conn).as_ref() {
            let _ = c.send(method, params);
        }
    }

    fn metrics(&self) {
        let (w, h, scale) = *lock(&self.size);
        // Whole CSS px that fit the pane: a frame larger than the pane
        // would be cut, never scaled.
        self.send("Emulation.setDeviceMetricsOverride", json!({"width": w.floor(), "height": h.floor(), "deviceScaleFactor": scale, "mobile": false}));
    }

    fn screencast(&self, on: bool) {
        if on {
            // Never scaled to fit: Chrome draws at the window's device
            // scale (`--force-device-scale-factor`), and a frame resampled
            // by even a pixel blurs.
            self.send("Page.startScreencast", json!({"format": "png", "maxWidth": 16384, "maxHeight": 16384, "everyNthFrame": 1}));
        } else {
            self.send("Page.stopScreencast", json!({}));
        }
    }

    /// Starts the front-end at `url` (on a thread of its own: Chrome may
    /// take a second to start).
    fn start(self: &Arc<Self>, url: String, proxy: EventLoopProxy<UserEvent>) {
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let notify = move |event| {
                let _ = proxy.send_event(event);
            };
            if let Err(e) = me.connect(&url, notify) {
                eprintln!("[devtools] could not open DevTools ({e}); in Chrome, chrome://inspect lists this page");
            }
        });
    }

    fn connect(self: &Arc<Self>, url: &str, notify: impl Fn(UserEvent) + Send + 'static) -> std::io::Result<()> {
        let scale = lock(&self.size).2;
        let port = chrome(if scale > 0.0 { scale } else { 1.0 })?;
        let created: Value = serde_json::from_str(&client::http(port, "PUT", "/json/new?about:blank")?).map_err(std::io::Error::other)?;
        let id = created["id"].as_str().unwrap_or_default().to_owned();
        *lock(&self.target) = Some((port, id.clone()));
        let me = Arc::downgrade(self);
        let tab = self.tab;
        let conn = Connection::open(port, &format!("/devtools/page/{id}"), move |conn, msg| {
            match msg["method"].as_str() {
                Some("Page.screencastFrame") => {}
                // The front-end is there (again: it reloads to reconnect).
                Some("Page.loadEventFired") => {
                    let _ = conn.send("Runtime.evaluate", json!({"expression": SHOW_CLOSE}));
                    return;
                }
                Some("Runtime.bindingCalled") if msg["params"]["name"] == CLOSE_BINDING => {
                    notify(UserEvent::DevToolsClose { tab });
                    return;
                }
                _ => return,
            }
            let p = &msg["params"];
            let _ = conn.send("Page.screencastFrameAck", json!({"sessionId": p["sessionId"]}));
            let Some(me) = me.upgrade() else { return };
            if !me.visible.load(Ordering::Relaxed) {
                return;
            }
            let bitmap = chrominos_net::base64_decode(p["data"].as_str().unwrap_or_default().as_bytes()).and_then(|png| Bitmap::decode(&png).ok());
            if let Some(b) = bitmap {
                #[allow(clippy::cast_possible_truncation)]
                let css = |k: &str| p["metadata"][k].as_f64().unwrap_or_default() as f32;
                *lock(&me.frame) = Some((Arc::new(b), css("deviceWidth"), css("deviceHeight")));
                notify(UserEvent::DevToolsFrame { tab });
            }
        })?;
        *lock(&self.conn) = Some(conn);
        if self.closed.load(Ordering::Relaxed) {
            self.close();
            return Ok(());
        }
        self.send("Emulation.setFocusEmulationEnabled", json!({"enabled": true}));
        self.metrics();
        self.send("Page.enable", json!({}));
        self.send("Runtime.enable", json!({}));
        self.send("Runtime.addBinding", json!({"name": CLOSE_BINDING}));
        self.send("Page.navigate", json!({"url": url}));
        if self.visible.load(Ordering::Relaxed) {
            self.screencast(true);
        }
        Ok(())
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        if let Some(c) = lock(&self.conn).take() {
            c.close();
        }
        if let Some((port, id)) = lock(&self.target).take() {
            std::thread::spawn(move || client::http_get(port, &format!("/json/close/{id}")));
        }
    }
}

/// The window's docked DevTools: which tabs have it open, the pane's
/// width, and where the pointer and keyboard are.
pub struct Dock {
    pages: HashMap<u64, Arc<Docked>>,
    /// The pane's width in CSS px (shared by the tabs, as in Chrome).
    width: Option<f32>,
    /// The keyboard goes to the front-end (it was clicked last).
    pub focused: bool,
    /// The primary button went down in the pane.
    pub pressed: bool,
    /// The divider is being dragged.
    pub resizing: bool,
    clicks: (std::time::Instant, f32, f32, u32),
    proxy: EventLoopProxy<UserEvent>,
}

/// CDP's modifier bits: Alt 1, Ctrl 2, Meta 4, Shift 8.
fn modifiers(m: ModifiersState) -> u8 {
    u8::from(m.alt_key()) | u8::from(m.control_key()) << 1 | u8::from(m.super_key()) << 2 | u8::from(m.shift_key()) << 3
}

impl Dock {
    #[must_use]
    pub fn new(proxy: EventLoopProxy<UserEvent>) -> Self {
        Self { pages: HashMap::new(), width: None, focused: false, pressed: false, resizing: false, clicks: (std::time::Instant::now(), 0.0, 0.0, 0), proxy }
    }

    /// Whether `tab` has DevTools open.
    #[must_use]
    pub fn is_open(&self, tab: u64) -> bool {
        self.pages.contains_key(&tab)
    }

    /// The pane's width in a window `window_width` CSS px wide: a third of
    /// it at first, then as the divider was left, leaving the page and the
    /// pane at least [`MIN_WIDTH`] each.
    #[must_use]
    pub fn width(&self, window_width: f32) -> f32 {
        let w = self.width.unwrap_or(window_width / 3.0);
        w.min(window_width - MIN_WIDTH).max(MIN_WIDTH.min(window_width / 2.0)).round()
    }

    /// Opens DevTools for `tab` (the front-end at `url`, drawn at device
    /// scale `scale`), or closes it.
    pub fn toggle(&mut self, tab: u64, url: String, scale: f32) {
        if self.close(tab) {
            return;
        }
        let d = Arc::new(Docked::new(tab, (0.0, 0.0, scale)));
        d.start(url, self.proxy.clone());
        self.pages.insert(tab, d);
    }

    /// Closes `tab`'s DevTools; whether it was open.
    pub fn close(&mut self, tab: u64) -> bool {
        let Some(d) = self.pages.remove(&tab) else { return false };
        d.close();
        self.focused = false;
        true
    }

    /// Closes the front-ends of tabs that are gone.
    pub fn retain(&mut self, tabs: &[u64]) {
        self.pages.retain(|tab, d| {
            let keep = tabs.contains(tab);
            if !keep {
                d.close();
            }
            keep
        });
    }

    /// The active tab is `active` and the pane `width`×`height` CSS px at
    /// device scale `scale`: its front-end draws at that size; the others
    /// stop drawing.
    pub fn sync(&self, active: u64, width: f32, height: f32, scale: f32) {
        for (tab, d) in &self.pages {
            let visible = *tab == active;
            let size = (width, height, scale);
            let resized = visible && std::mem::replace(&mut *lock(&d.size), size) != size;
            let was = d.visible.swap(visible, Ordering::Relaxed);
            if resized {
                d.metrics();
            }
            if visible != was {
                d.screencast(visible);
            }
        }
    }

    /// What `tab`'s front-end last drew.
    #[must_use]
    pub fn frame(&self, tab: u64) -> Option<(Arc<Bitmap>, f32, f32)> {
        self.pages.get(&tab).and_then(|d| lock(&d.frame).clone())
    }

    /// The divider was dragged to `x` in a window `window_width` CSS px
    /// wide.
    pub fn drag_divider(&mut self, x: f32, window_width: f32) {
        self.width = Some(window_width - x);
    }

    /// The pointer at `(x, y)` in the pane's front-end (CSS px): `kind` is
    /// `mouseMoved`, `mousePressed` or `mouseReleased`.
    pub fn mouse(&mut self, tab: u64, kind: &str, x: f32, y: f32, m: ModifiersState) {
        let Some(d) = self.pages.get(&tab) else { return };
        if kind == "mousePressed" {
            // Presses close in time and place count up, as clicks do.
            let (t, px, py, n) = self.clicks;
            let again = t.elapsed().as_millis() < 500 && (px - x).abs() < 4.0 && (py - y).abs() < 4.0;
            self.clicks = (std::time::Instant::now(), x, y, if again { n + 1 } else { 1 });
        }
        let pressed = self.pressed || kind == "mousePressed";
        let button = if kind == "mouseMoved" && !self.pressed { "none" } else { "left" };
        d.send(
            "Input.dispatchMouseEvent",
            json!({"type": kind, "x": x, "y": y, "button": button, "buttons": u8::from(pressed && kind != "mouseReleased"), "clickCount": if kind == "mouseMoved" { 0 } else { self.clicks.3 }, "modifiers": modifiers(m)}),
        );
    }

    /// The wheel over the pane's front-end at `(x, y)`, by `(dx, dy)` CSS px.
    pub fn wheel(&self, tab: u64, x: f32, y: f32, dx: f32, dy: f32, m: ModifiersState) {
        if let Some(d) = self.pages.get(&tab) {
            d.send("Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy, "modifiers": modifiers(m)}));
        }
    }

    /// Text pasted into the front-end.
    pub fn insert_text(&self, tab: u64, text: &str) {
        if let Some(d) = self.pages.get(&tab) {
            d.send("Input.insertText", json!({"text": text}));
        }
    }

    /// A key went down or up while the front-end has the keyboard.
    pub fn key(&self, tab: u64, event: &KeyEvent, m: ModifiersState) {
        let Some(d) = self.pages.get(&tab) else { return };
        let code = match event.physical_key {
            PhysicalKey::Code(c) => format!("{c:?}"),
            PhysicalKey::Unidentified(_) => String::new(),
        };
        let (key, vk, text) = match &event.logical_key {
            Key::Named(n) => {
                let (name, vk, text) = match n {
                    NamedKey::Enter => ("Enter", 13, Some("\r")),
                    NamedKey::Tab => ("Tab", 9, None),
                    NamedKey::Backspace => ("Backspace", 8, None),
                    NamedKey::Escape => ("Escape", 27, None),
                    NamedKey::Delete => ("Delete", 46, None),
                    NamedKey::ArrowLeft => ("ArrowLeft", 37, None),
                    NamedKey::ArrowUp => ("ArrowUp", 38, None),
                    NamedKey::ArrowRight => ("ArrowRight", 39, None),
                    NamedKey::ArrowDown => ("ArrowDown", 40, None),
                    NamedKey::Home => ("Home", 36, None),
                    NamedKey::End => ("End", 35, None),
                    NamedKey::PageUp => ("PageUp", 33, None),
                    NamedKey::PageDown => ("PageDown", 34, None),
                    NamedKey::Space => (" ", 32, Some(" ")),
                    NamedKey::Shift => ("Shift", 16, None),
                    NamedKey::Control => ("Control", 17, None),
                    NamedKey::Alt => ("Alt", 18, None),
                    NamedKey::Super => ("Meta", 91, None),
                    _ => return,
                };
                (name.to_owned(), vk, text.map(str::to_owned))
            }
            Key::Character(c) => {
                let vk = c.chars().next().filter(char::is_ascii_alphanumeric).map_or(0, |ch| u32::from(ch.to_ascii_uppercase()));
                let text = event.text.as_ref().map(ToString::to_string).filter(|t| !t.chars().any(char::is_control));
                (c.to_string(), vk, text)
            }
            _ => return,
        };
        let mods = modifiers(m);
        let mut params = json!({"key": key, "code": code, "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk, "modifiers": mods});
        if event.state == ElementState::Released {
            params["type"] = json!("keyUp");
        } else if mods & 0b110 != 0 {
            // ⌘ (or Ctrl) shortcuts: the editing commands macOS gives them.
            params["type"] = json!("rawKeyDown");
            let command = match key.as_str() {
                "a" => Some("selectAll"),
                "c" => Some("copy"),
                "x" => Some("cut"),
                "z" if mods & 8 != 0 => Some("redo"),
                "z" => Some("undo"),
                _ => None,
            };
            if let Some(c) = command {
                params["commands"] = json!([c]);
            }
        } else if let Some(t) = text {
            params["type"] = json!("keyDown");
            params["text"] = json!(t);
            params["unmodifiedText"] = json!(t);
        } else {
            params["type"] = json!("rawKeyDown");
        }
        d.send("Input.dispatchKeyEvent", params);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Chrome's own ✕ shows at the pane's top right, and pressing it asks
    /// for the pane to be closed; pressing beside it does not.
    #[test]
    fn the_close_button_shows_and_closes() {
        if crate::devtools::chrome_path().is_none() {
            return;
        }
        let d = Arc::new(Docked::new(7, (600.0, 500.0, 1.0)));
        let (tx, rx) = std::sync::mpsc::channel();
        d.connect("devtools://devtools/bundled/devtools_app.html", move |e| {
            if let UserEvent::DevToolsClose { tab } = e {
                let _ = tx.send(tab);
            }
        })
        .unwrap();
        let press = |x: f32| {
            for (kind, count) in [("mouseMoved", 0), ("mousePressed", 1), ("mouseReleased", 1)] {
                d.send("Input.dispatchMouseEvent", json!({"type": kind, "x": x, "y": 13, "button": if count == 0 { "none" } else { "left" }, "clickCount": count}));
            }
        };
        let (port, id) = lock(&d.target).clone().unwrap();
        let shown = json!({"awaitPromise": true, "returnByValue": true, "expression": "(async () => {
            const { DockController } = (await import('devtools://devtools/bundled/ui/legacy/legacy.js')).DockController;
            const r = DockController.instance().closeButton.element.getBoundingClientRect();
            return r.width ? r.x + r.width / 2 : 0;
        })()"});
        let start = Instant::now();
        let mut at = 0.0;
        while at == 0.0 && start.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(200));
            let reply = client::call(port, &format!("/devtools/page/{id}"), "Runtime.evaluate", &shown).unwrap_or_default();
            let value = reply.pointer("/result/value").or_else(|| reply.pointer("/result/result/value"));
            at = value.and_then(Value::as_f64).unwrap_or_default();
        }
        assert!(at > 570.0 && at < 600.0, "the ✕ is at the top right, not at {at}");
        #[allow(clippy::cast_possible_truncation)]
        let at = at as f32;
        // The toolbar's empty part, left of its last buttons.
        press(495.0);
        assert!(rx.recv_timeout(Duration::from_secs(1)).is_err(), "nothing closes it but the ✕");
        press(at);
        let closed = rx.recv_timeout(Duration::from_secs(10)).ok();
        d.close();
        shutdown();
        assert_eq!(closed, Some(7), "a press on the ✕ closes the pane of its tab");
    }
}
