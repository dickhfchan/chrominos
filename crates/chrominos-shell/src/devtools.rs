//! The browser's side of the DevTools server (ADR-0041): which tabs there
//! are, a way onto their pages' threads, and navigations the client asks
//! for, carried out on the UI thread.

use crate::app::UserEvent;
use chrominos_devtools::{Backend, Job, Server, Target};
use std::sync::{Arc, Mutex, PoisonError};
use winit::event_loop::EventLoopProxy;

/// What the UI thread publishes for the server's threads.
pub struct ShellBackend {
    targets: Mutex<Vec<Target>>,
    proxy: Mutex<EventLoopProxy<UserEvent>>,
}

/// A tab's target id: its id as Chrome writes target ids (32 hex digits).
#[must_use]
pub fn target_id(tab: u64) -> String {
    format!("{tab:032X}")
}

fn tab_of(target: &str) -> Option<u64> {
    u64::from_str_radix(target, 16).ok()
}

impl ShellBackend {
    /// Starts the server on `port` (9222, as Chrome's
    /// `--remote-debugging-port` is usually given, or the next free one).
    ///
    /// # Errors
    /// When no port can be bound.
    pub fn start(port: u16, proxy: EventLoopProxy<UserEvent>) -> std::io::Result<(Server, Arc<Self>)> {
        let backend = Arc::new(Self { targets: Mutex::new(Vec::new()), proxy: Mutex::new(proxy) });
        let as_dyn: Arc<dyn Backend> = backend.clone();
        let server = Server::start(port, Arc::clone(&as_dyn)).or_else(|_| Server::start(0, as_dyn))?;
        eprintln!("DevTools listening on ws://{}", server.addr());
        Ok((server, backend))
    }

    /// The tabs as they are now.
    pub fn publish(&self, targets: Vec<Target>) {
        *self.targets.lock().unwrap_or_else(PoisonError::into_inner) = targets;
    }

    fn post(&self, event: UserEvent) {
        let _ = self.proxy.lock().unwrap_or_else(PoisonError::into_inner).send_event(event);
    }
}

impl Backend for ShellBackend {
    fn targets(&self) -> Vec<Target> {
        self.targets.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn run(&self, target: &str, job: Job) -> bool {
        let Some(page) = self.targets().into_iter().find(|t| t.id == target).map(|t| t.page) else { return false };
        page != 0 && crate::renderer::run_on(page, move |p, _| job(p))
    }

    fn navigate(&self, target: &str, url: &str) {
        if let (Some(tab), Ok(url)) = (tab_of(target), chrominos_engine::fixup_url(url)) {
            self.post(UserEvent::DevToolsNavigate { tab, url: Some(url) });
        }
    }

    fn reload(&self, target: &str) {
        if let Some(tab) = tab_of(target) {
            self.post(UserEvent::DevToolsNavigate { tab, url: None });
        }
    }
}

/// Where Chrome is: `CHROMINOS_CHROME`, else the usual places.
fn chrome_path() -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("CHROMINOS_CHROME") {
        return Some(p.into());
    }
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    [
        std::path::PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
        home.join("Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
        std::path::PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"),
        std::path::PathBuf::from("/usr/bin/google-chrome"),
        std::path::PathBuf::from("/usr/bin/chromium"),
    ]
    .into_iter()
    .find(|p| p.exists())
}

/// The Chrome started to show DevTools: its debugging port and process.
static FRONTEND: Mutex<Option<(u16, std::process::Child)>> = Mutex::new(None);

/// Where that Chrome keeps its profile: apart from the user's own Chrome,
/// which is never touched.
fn frontend_profile() -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("CHROMINOS_PROFILE_DIR") {
        return std::path::PathBuf::from(dir).join("DevTools");
    }
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    if cfg!(target_os = "macos") { home.join("Library/Application Support/Chrominos/DevTools") } else { home.join(".local/share/chrominos/DevTools") }
}

/// Opens DevTools' front-end at `url` in a Chrome window of its own,
/// started with a debugging port and a profile of its own (Chrome takes
/// `devtools://` URLs from the protocol, not from its command line). The
/// window is reused while it is open. Runs off the UI thread.
pub fn open_frontend(url: &str) {
    let url = url.to_owned();
    std::thread::spawn(move || {
        if let Err(e) = show_frontend(&url) {
            eprintln!("[devtools] could not open DevTools ({e}); in Chrome, chrome://inspect lists this page");
        }
    });
}

fn show_frontend(url: &str) -> std::io::Result<()> {
    use chrominos_devtools::client;
    let mut running = FRONTEND.lock().unwrap_or_else(PoisonError::into_inner);
    if running.as_mut().is_some_and(|(_, child)| child.try_wait().ok().flatten().is_some()) {
        *running = None; // its window was closed
    }
    if running.is_none() {
        let chrome = chrome_path().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "Chrome is not installed"))?;
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
        let child = std::process::Command::new(chrome)
            .arg(format!("--user-data-dir={}", frontend_profile().display()))
            .arg(format!("--remote-debugging-port={port}"))
            .args(["--no-first-run", "--no-default-browser-check", "--window-size=1000,720", "--app=data:text/html,<title>DevTools</title>"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        *running = Some((port, child));
    }
    let port = running.as_ref().map_or(0, |(p, _)| *p);
    drop(running);
    // The window's page, once Chrome is up.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let path = loop {
        let list = client::http_get(port, "/json/list").unwrap_or_default();
        let targets: serde_json::Value = serde_json::from_str(&list).unwrap_or_default();
        let page = targets.as_array().and_then(|a| a.iter().find(|t| t["type"] == "page")).and_then(|t| t["webSocketDebuggerUrl"].as_str());
        if let Some(ws) = page {
            break ws.split_once("/devtools/").map(|(_, p)| format!("/devtools/{p}")).unwrap_or_default();
        }
        if std::time::Instant::now() > deadline {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "Chrome did not start"));
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    client::call(port, &path, "Page.navigate", &serde_json::json!({"url": url}))?;
    client::call(port, &path, "Page.bringToFront", &serde_json::json!({}))?;
    Ok(())
}
