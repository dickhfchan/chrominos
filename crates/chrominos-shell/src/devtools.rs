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

    fn print_to_pdf(&self, page: &mut chrominos_engine::Page, params: &serde_json::Value) -> Result<Vec<u8>, String> {
        crate::print::print_to_pdf(page, params)
    }

    fn reload(&self, target: &str) {
        if let Some(tab) = tab_of(target) {
            self.post(UserEvent::DevToolsNavigate { tab, url: None });
        }
    }
}

/// Where Chrome is: `CHROMINOS_CHROME`, else the usual places.
pub fn chrome_path() -> Option<std::path::PathBuf> {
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
