//! # chrominos-devtools
//!
//! The Chrome DevTools Protocol server (ADR-0041): Chrome's own DevTools
//! front-end, or any CDP client (Puppeteer, the scripts that probe Chrome),
//! inspects Chrominos pages over the same HTTP and WebSocket endpoints
//! Chrome serves with `--remote-debugging-port`:
//!
//! * `GET /json/version`, `GET /json` (`/json/list`): the browser and its
//!   pages;
//! * `ws://…/devtools/page/<id>`: one page's protocol session.
//!
//! Domains are served where their data lives: Runtime, Log and the console
//! by an agent in the page's script context (`chrominos-js`'s prelude); DOM,
//! CSS, Overlay and Page here, on the page's thread, through a [`Backend`]
//! the browser supplies; Network from `chrominos-net`'s observers for the
//! tab's network context (ADR-0072).

pub mod client;
mod dom;
mod network;
mod session;
pub mod ws;

use chrominos_engine::{Page, PageAction};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;

/// A page the browser shows (a tab), as DevTools lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// Stable across navigations (the tab's).
    pub id: String,
    /// The page's title.
    pub title: String,
    /// The page's URL.
    pub url: String,
    /// The page shown now: changes when the tab navigates.
    pub page: u64,
}

/// Work for a page's thread; what it returns is what the page asks of
/// the browser (a repaint, a navigation).
pub type Job = Box<dyn FnOnce(&mut Page) -> PageAction + Send>;

/// What the browser gives the server.
pub trait Backend: Send + Sync + 'static {
    /// The tabs.
    fn targets(&self) -> Vec<Target>;
    /// Runs `job` on the thread of the page `target` shows now. False when
    /// there is no such tab or it has no page yet.
    fn run(&self, target: &str, job: Job) -> bool;
    /// Loads `url` in the tab (Page.navigate).
    fn navigate(&self, target: &str, url: &str);
    /// Reloads the tab (Page.reload).
    fn reload(&self, target: &str);
    /// The network context the tab's requests are made in
    /// ([`chrominos_net::observe`]), for the Network domain; `None` when
    /// they cannot be observed. By default the target id read as a
    /// hexadecimal tab id, as the browser writes target ids.
    fn network_context(&self, target: &str) -> Option<u64> {
        u64::from_str_radix(target, 16).ok()
    }
    /// Page.printToPDF: `page` (on its thread) printed with Chrome's
    /// parameters, as PDF bytes.
    ///
    /// # Errors
    /// The browser cannot print.
    fn print_to_pdf(&self, page: &mut Page, params: &serde_json::Value) -> Result<Vec<u8>, String> {
        let _ = (page, params);
        Err("Printing is not available".into())
    }
}

/// The browser's name and version, as `/json/version` and
/// Browser.getVersion give them.
pub const PRODUCT: &str = concat!("Chrominos/", env!("CARGO_PKG_VERSION"));
/// The protocol version Chrome speaks.
pub const PROTOCOL_VERSION: &str = "1.3";

/// A running server.
pub struct Server {
    addr: SocketAddr,
}

impl Server {
    /// Listens on `127.0.0.1:port` (`0`: any free port) and serves
    /// clients on threads of their own.
    ///
    /// # Errors
    /// When the port cannot be bound.
    pub fn start(port: u16, backend: Arc<dyn Backend>) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let addr = listener.local_addr()?;
        std::thread::Builder::new().name("devtools".into()).spawn(move || {
            for stream in listener.incoming().flatten() {
                let backend = Arc::clone(&backend);
                let _ = std::thread::Builder::new().name("devtools-client".into()).spawn(move || serve(stream, addr, &backend));
            }
        })?;
        Ok(Self { addr })
    }

    /// Where it listens.
    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The address DevTools' front-end connects to for `target`.
    #[must_use]
    pub fn ws_url(&self, target: &str) -> String {
        format!("ws://{}/devtools/page/{target}", self.addr)
    }

    /// The URL that opens Chrome's DevTools on `target`.
    #[must_use]
    pub fn frontend_url(&self, target: &str) -> String {
        frontend_url(self.addr, target)
    }
}

fn frontend_url(addr: SocketAddr, target: &str) -> String {
    format!("devtools://devtools/bundled/devtools_app.html?ws={addr}/devtools/page/{target}")
}

/// One connection: an HTTP request, or a WebSocket session after the
/// upgrade.
fn serve(stream: TcpStream, addr: SocketAddr, backend: &Arc<dyn Backend>) {
    let Ok(read) = stream.try_clone() else { return };
    let mut reader = BufReader::new(read);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_owned()));
        }
    }
    let header = |name: &str| headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let path = request_line.split_whitespace().nth(1).unwrap_or("/").to_owned();
    let mut out = stream;
    if let Some(key) = header("sec-websocket-key") {
        let Some(target) = path.strip_prefix("/devtools/page/").map(str::to_owned) else {
            let _ = respond(&mut out, "404 Not Found", "text/plain", "No such target id");
            return;
        };
        if !backend.targets().iter().any(|t| t.id == target) {
            let _ = respond(&mut out, "404 Not Found", "text/plain", &format!("No such target id: {target}"));
            return;
        }
        let accept = ws::accept_key(key);
        let hello = format!("HTTP/1.1 101 WebSocket Protocol Handshake\r\nUpgrade: WebSocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n");
        if out.write_all(hello.as_bytes()).is_err() {
            return;
        }
        session::run(reader, out, &target, Arc::clone(backend));
        return;
    }
    let path = path.split('?').next().unwrap_or("/");
    let body = match path {
        "/json/version" => serde_json::json!({
            "Browser": PRODUCT,
            "Protocol-Version": PROTOCOL_VERSION,
            "User-Agent": PRODUCT,
            "webSocketDebuggerUrl": format!("ws://{addr}/devtools/browser"),
        }),
        "/json" | "/json/list" => backend
            .targets()
            .iter()
            .map(|t| {
                serde_json::json!({
                    "description": "",
                    "devtoolsFrontendUrl": frontend_url(addr, &t.id),
                    "id": t.id,
                    "title": t.title,
                    "type": "page",
                    "url": t.url,
                    "webSocketDebuggerUrl": format!("ws://{addr}/devtools/page/{}", t.id),
                })
            })
            .collect(),
        _ => {
            let _ = respond(&mut out, "404 Not Found", "text/plain", "Unknown path");
            return;
        }
    };
    let _ = respond(&mut out, "200 OK", "application/json; charset=UTF-8", &serde_json::to_string_pretty(&body).unwrap_or_default());
}

fn respond(out: &mut TcpStream, status: &str, ty: &str, body: &str) -> std::io::Result<()> {
    write!(out, "HTTP/1.1 {status}\r\nContent-Type: {ty}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())?;
    out.flush()
}
