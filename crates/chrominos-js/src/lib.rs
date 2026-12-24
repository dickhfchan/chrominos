//! # chrominos-js
//!
//! JavaScript for Chrominos (SRS FR-JS-*, ADR-0010): runs a document's
//! classic scripts against a DOM binding, then fires `DOMContentLoaded` and
//! `load` and runs timers on virtual time, before style and layout see the
//! document — the state Chrome's headless screenshot captures with
//! `--virtual-time-budget`.
//!
//! | module | responsibility | Blink counterpart |
//! |---|---|---|
//! | [`engine`] | engine-agnostic boundary (`ScriptEngine`, `HostValue`) | `bindings/core/v8` |
//! | [`v8`] | the V8 backend | V8 itself |
//! | `quickjs` | the QuickJS backend, with the `quickjs` feature (ADR-0069) | — |
//! | `host` | DOM operations behind `__host(op, …)` | `core/dom` |
//! | `net` | `fetch` / `XMLHttpRequest` transport, CORS check, URL parsing | `core/fetch`, `core/xmlhttprequest` |
//! | `prelude.js` | DOM classes, events, timers in JavaScript | IDL-generated bindings |
//!
//! **Milestone-1 simplifications** (SRS §6): the document is parsed whole
//! before scripts run, but each parser-blocking script sees only the part
//! parsed up to it (`ParserView`); `defer` and `async` external scripts run
//! after parsing, in document order; module scripts (ADR-0068) run after
//! parsing, or once fetched if `async`; there is no layout
//! information for scripts (`getBoundingClientRect` returns zeros).
//!
//! ```
//! use chrominos_js::{ScriptOptions, run_scripts};
//! let mut doc = chrominos_html::parse_with_scripting(
//!     "<body><p id=p>old</p><script>document.getElementById('p').textContent = 'new'</script>", true);
//! let report = run_scripts(&mut doc, None, &ScriptOptions::default());
//! assert!(report.errors.is_empty());
//! assert!(chrominos_html::parse("").body().is_some());
//! let body = doc.body().unwrap();
//! assert!(doc.text_content(body).starts_with("new"));
//! ```

#[cfg(feature = "quickjs")]
mod bytecode;
mod canvas;
mod compression;
mod crypto;
pub mod engine;
pub mod extension_api;
pub mod extensions;
mod host;
mod idb;
mod layout;
mod mail;
mod modules;
mod net;
pub mod popup;
#[cfg(feature = "quickjs")]
pub mod quickjs;
mod sandbox;
mod storage;
pub mod v8;
mod websocket;
pub mod webui;

/// Stack size of the thread scripts run on: the engines' recursion caps
/// (V8's default, QuickJS's 4 MB) plus room for host calls, the prelude
/// and Rust frames, whatever thread the caller is on.
const THREAD_STACK: usize = 16 * 1024 * 1024;

/// The engine scripts run on: V8, or QuickJS with
/// `CHROMINOS_JS_ENGINE=quickjs` in a build with the `quickjs` feature
/// (ADR-0030, ADR-0069).
/// V8 flags to start V8 with (`--expose-gc` for tests), if set before
/// the first script runs.
pub(crate) static V8_FLAGS: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Passes `flags` to V8 when it starts (before the first script of the
/// process; later calls do nothing). For tests: `--expose-gc`.
pub fn set_v8_flags(flags: &str) {
    let _ = V8_FLAGS.set(flags.to_owned());
}

/// Whether a page's scripts reach the documents of its same-origin frames
/// (ADR-0070, FR-FRAME-2): with V8, the default engine; QuickJS keeps
/// every frame isolated, as before.
#[must_use]
pub fn same_origin_frames() -> bool {
    // Off on this branch (`testing_gg_fb`): ADR-0070 is left out, so every
    // frame keeps a script thread of its own, as before it.
    false
}

fn new_engine(window: bool) -> Result<Box<dyn engine::ScriptEngine>, engine::ScriptError> {
    if std::env::var_os("CHROMINOS_JS_ENGINE").is_some_and(|v| v == "quickjs") {
        #[cfg(feature = "quickjs")]
        return Ok(Box::new(quickjs::QuickJs::new()?));
        #[cfg(not(feature = "quickjs"))]
        return Err(engine::ScriptError("CHROMINOS_JS_ENGINE=quickjs needs a build with the `quickjs` feature".into()));
    }
    Ok(Box::new(v8::V8::new(window)?))
}
#[cfg(feature = "quickjs")]
pub use bytecode::enable_bytecode_cache;
/// Keeps compiled scripts in `dir` from now on. The cache holds QuickJS
/// bytecode (ADR-0029), so without the `quickjs` feature there is nothing
/// to keep and this does nothing.
#[cfg(not(feature = "quickjs"))]
pub fn enable_bytecode_cache(_dir: Option<&std::path::Path>) {}
pub use storage::{enable_local_storage, save_local_storage};
pub use idb::{enable_indexed_db, save_indexed_db};
/// `localStorage` by time, for Delete browsing data.
pub mod local_storage {
    pub use crate::storage::{delete_since, origins_since};
}

/// Device pixels per CSS pixel, times 100: what `window.devicePixelRatio`
/// reports. 1 until the embedder says otherwise (headless runs and the
/// Chrome comparisons draw at 1).
static DEVICE_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100);

/// Sets the device scale pages created from now on report as
/// `devicePixelRatio`: 2 on Retina displays, as Chrome reports there.
/// YouTube picks its stream's resolution from the player's size times
/// this ratio, so at 1 it streamed half the resolution the screen shows.
pub fn set_device_scale(scale: f32) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    DEVICE_SCALE.store((scale.clamp(1.0, 4.0) * 100.0).round() as u32, std::sync::atomic::Ordering::Relaxed);
    chrominos_css::media::set_device_scale(scale.clamp(1.0, 4.0));
}

pub(crate) fn device_scale() -> f64 {
    f64::from(DEVICE_SCALE.load(std::sync::atomic::Ordering::Relaxed)) / 100.0
}
pub(crate) mod worker;

pub use layout::{ElementBoxes, LayoutHandle, LayoutProvider, PageLayout, SheetLoader, TransitionStart};
pub use mail::{clock, set_mail_waker};
pub use worker::WorkerInit;

use chrominos_dom::{Document, NodeId};
use engine::HostValue;
use host::Host;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use url::Url;

pub use sandbox::Sandbox;

/// Limits and environment for running a document's scripts.
#[derive(Clone, Debug)]
pub struct ScriptOptions {
    /// Wall-clock limit for one script, event dispatch or timer callback.
    pub script_budget: Duration,
    /// Limit on the page's total script execution time (evaluation,
    /// events and timers; waiting for the network does not count).
    pub page_budget: Duration,
    /// Virtual milliseconds of timers to run after `load` (Chrome's
    /// `--virtual-time-budget`, 3000 in the comparison harness).
    pub virtual_time_ms: f64,
    /// Maximum timer callbacks to run (zero-delay timer loops).
    pub max_timer_runs: usize,
    /// Viewport size for `innerWidth` / `innerHeight`.
    pub viewport: (f64, f64),
    /// Print console output and errors to stderr as they happen.
    pub echo_console: bool,
    /// The document is in an `<iframe>`: `window.parent` and `window.top`
    /// are the embedding page, reached through `postMessage`.
    pub framed: bool,
    /// `window.name`: in a frame, the `<iframe>`'s `name` attribute.
    pub window_name: String,
    /// The window this document is in, when script or a link opened it
    /// ([`popup`]): its name and opener come from there.
    pub popup: Option<u64>,
    /// `document.referrer` (the `Referer` its request was sent with).
    pub referrer: Option<String>,
    /// In a frame: the embedding page's origin (serialised). When it is
    /// the frame's own origin, `parent` offers the standard built-ins;
    /// otherwise other members throw SecurityError, as across origins.
    pub parent_origin: Option<String>,
    /// The document's sandboxing flags (`<iframe sandbox>`).
    pub sandbox: Sandbox,
    /// The document's URL when it is not the base URL it was given:
    /// `about:srcdoc`.
    pub document_url: Option<String>,
    /// The context is a dedicated worker (HTML §10.2), not a window: its
    /// global is a `DedicatedWorkerGlobalScope` and the document's URL is
    /// the worker's script URL.
    pub worker: Option<WorkerInit>,
    /// The default time zone (an IANA name) instead of the system's, as
    /// DevTools' `Emulation.setTimezoneOverride` sets it in Chrome.
    pub time_zone: Option<String>,
    /// Lays the document out for scripts' geometry reads (FR-JS-5). Without
    /// one, `getBoundingClientRect()` and the `offset*`/`client*`/`scroll*`
    /// members read zeros.
    pub layout: Option<LayoutHandle>,
    /// The document's video players (FR-MEDIA-2), shared with the engine
    /// that paints them. Without one, every media source fails as
    /// unsupported.
    pub media: Option<chrominos_media::Media>,
    /// The script and page limits of the workers this context starts,
    /// instead of its own. After load a worker runs beside its page and
    /// holds nothing up, so the window lets one compute far longer than a
    /// page task (Chrome stops neither).
    pub worker_budgets: Option<(Duration, Duration)>,
    /// Receives the document as the load has built it so far, between
    /// tasks and at most every [`PROGRESS_EVERY`], so the embedder can
    /// paint it while scripts and their requests are still running
    /// (Chrome renders between tasks during a load).
    pub progress: Option<Progress>,
    /// The document's HTML source. With it, the document is parsed again
    /// as the scripts run, stopping at each one, so `document.write`
    /// inserts at the parser's position (ADR-0067); the document passed in
    /// then serves only to find and fetch the scripts up front (Blink's
    /// preload scanner). Without it, the parsed document is revealed
    /// script by script instead.
    pub source: Option<std::sync::Arc<str>>,
    /// The embedder loads the document's frames once the session has run
    /// (`<iframe src>` of `http`, `https`, `data` and `file` URLs): the
    /// window's `load` then waits for them (HTML §4.8.5: a frame's load
    /// delays its parent's), and the embedder fires it with
    /// [`UserInput::WindowLoad`] once they have loaded
    /// ([`ScriptReport::load_deferred`]).
    pub frames_delay_load: bool,
    /// A page in the window (SRS NFR-PERF-27): the session is handed over
    /// once the document is parsed and `DOMContentLoaded` has fired, and
    /// the page is used while the rest loads. Scripts are waited for only
    /// when their turn to run comes, `async` ones not at all; `load` is
    /// always left to the embedder ([`ScriptReport::load_deferred`]),
    /// which sends [`UserInput::WindowLoad`] once its images are here.
    /// Needs [`ScriptOptions::source`].
    pub early: bool,
}

/// Whether `doc` has `<iframe>`s whose documents the embedder loads (a
/// `srcdoc`, or a `src` of an `http`, `https`, `data` or `file` URL), which
/// delay the window's `load`.
fn loading_frames(doc: &Document, base: Option<&Url>) -> bool {
    doc.descendants(doc.root()).any(|n| {
        let Some(el) = doc.node(n).as_element().filter(|e| e.local_name == "iframe") else { return false };
        // (`srcdoc` documents need a base URL to inherit.)
        if el.attr("srcdoc").is_some() {
            return base.is_some();
        }
        let Some(src) = el.attr("src").map(str::trim).filter(|s| !s.is_empty()) else { return false };
        let url = base.map_or_else(|| Url::parse(src), |b| b.join(src));
        url.is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "data" | "file"))
    })
}

/// A callback for [`ScriptOptions::progress`].
#[derive(Clone)]
pub struct Progress(pub std::sync::Arc<dyn Fn(Document) + Send + Sync>);

impl std::fmt::Debug for Progress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Progress")
    }
}

/// The most often [`ScriptOptions::progress`] is called.
pub const PROGRESS_EVERY: Duration = Duration::from_millis(500);

impl Default for ScriptOptions {
    fn default() -> Self {
        Self {
            script_budget: Duration::from_secs(2),
            page_budget: Duration::from_secs(10),
            virtual_time_ms: 3000.0,
            max_timer_runs: 5000,
            viewport: (800.0, 600.0),
            echo_console: false,
            framed: false,
            parent_origin: None,
            sandbox: Sandbox::default(),
            document_url: None,
            window_name: String::new(),
            popup: None,
            referrer: None,
            worker: None,
            time_zone: None,
            layout: None,
            media: None,
            worker_budgets: None,
            progress: None,
            source: None,
            frames_delay_load: false,
            early: false,
        }
    }
}

/// What happened while running a document's scripts.
#[derive(Clone, Debug, Default)]
pub struct ScriptReport {
    /// Scripts executed (parser-inserted and dynamically inserted).
    pub scripts_run: usize,
    /// The window's `load` was not fired: it waits for the document's
    /// frames ([`ScriptOptions::frames_delay_load`]).
    pub load_deferred: bool,
    /// The page was handed over before its `load` ([`ScriptOptions::early`]).
    pub early: bool,
    /// Windows script opened, navigated or closed during the load.
    pub popups: Vec<popup::PopupRequest>,
    /// `window.name` set by script during the load (see
    /// [`InputOutcome::names`]).
    pub names: Vec<(Option<NodeId>, String)>,
    /// Uncaught errors, formatted `Name: message (frame)`.
    pub errors: Vec<String>,
    /// Console output and uncaught errors, in order.
    pub console: Vec<String>,
    /// Timer callbacks run.
    pub timers_run: usize,
    /// Whether the page budget ran out.
    pub budget_exhausted: bool,
    /// Messages posted to other windows during the load.
    pub messages: Vec<OutMessage>,
    /// Scroll offsets script set on scroll containers during the load.
    pub scrolls: Vec<(NodeId, f32, f32)>,
    /// The last navigation the scripts asked for during the load (e.g.
    /// `location.replace()` after a challenge script set a cookie). The
    /// embedder performs it, replacing the history entry (HTML: the
    /// document is not completely loaded yet).
    pub navigation: Option<Navigation>,
    /// Wall-clock time waiting for script fetches (batches fetch in
    /// parallel, so this is less than the sum of the fetches).
    pub fetch_time: Duration,
    /// Time compiling and running script bodies (incl. microtasks).
    pub eval_time: Duration,
    /// Time in event dispatch and timer callbacks.
    pub event_time: Duration,
    /// The slowest scripts to evaluate, slowest first (at most 5).
    pub slowest: Vec<(String, Duration)>,
    /// How long the load held virtual time for responses in flight (at
    /// most [`LOAD_NETWORK_WAIT`]).
    pub network_hold: Duration,
    /// How long host calls waited for the network (synchronous requests).
    pub network_wait: Duration,
}

impl ScriptReport {
    /// One-line timing summary for logs.
    #[must_use]
    pub fn summary(&self) -> String {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let slow: Vec<String> = self.slowest.iter().take(3).map(|(n, d)| format!("{} {:.0} ms", short_name(n), ms(*d))).collect();
        format!(
            "{} scripts, {} timers, {} errors; fetch {:.0} ms, eval {:.0} ms, events+timers {:.0} ms, network hold {:.0} ms, network wait {:.0} ms; layouts for script {} ({:.0} ms); slowest: {}",
            self.scripts_run,
            self.timers_run,
            self.errors.len(),
            ms(self.fetch_time),
            ms(self.eval_time),
            ms(self.event_time),
            ms(self.network_hold),
            ms(self.network_wait),
            host::SCRIPT_LAYOUTS.load(std::sync::atomic::Ordering::Relaxed),
            Duration::from_micros(host::SCRIPT_LAYOUT_MICROS.load(std::sync::atomic::Ordering::Relaxed)).as_secs_f64() * 1000.0,
            slow.join(", ")
        )
    }
}

fn short_name(url: &str) -> &str {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let tail = path.rsplit('/').find(|s| !s.is_empty()).unwrap_or(path);
    if tail.len() > 40 { &tail[..40.min(tail.len())] } else { tail }
}

/// The bindings, evaluated before any page script.
const PRELUDE: &str = include_str!("prelude.js");
/// `Intl` (FR-JS-12): a stub, evaluated before the prelude (it keeps
/// `__host`, which the prelude removes), loads intl.js on first use through
/// the host op `intlSource`.
const INTL_STUB: &str = include_str!("intl-stub.js");
pub(crate) const INTL: &str = include_str!("intl.js");
/// Canvas 2D (FR-CANVAS-1): loaded by the prelude on first use through the
/// host op `canvasSource`; the source evaluates to an installer function.
pub(crate) const CANVAS: &str = include_str!("canvas.js");
/// XPath and XML serialization (`xpath.js`), loaded by the prelude on first use.
pub(crate) const XPATH: &str = include_str!("xpath.js");
/// WebGL 1 and 2 (`webgl.js`, FR-WEBGL-1), loaded by canvas.js on first use.
pub(crate) const WEBGL: &str = include_str!("webgl.js");
/// WebGPU (`webgpu.js`, FR-WEBGPU-1), loaded by canvas.js on first use.
pub(crate) const WEBGPU: &str = include_str!("webgpu.js");

/// What a `<script>` element's `type` makes it (HTML §4.12.1.1 "prepare
/// the script element": the script's type).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScriptKind {
    Classic,
    Module,
    ImportMap,
    /// A data block (or a type no browser runs): never run.
    Data,
}

/// The kind of script element `n` is. A classic script with `nomodule`
/// is a data block here: browsers that run modules skip it.
pub(crate) fn script_kind(doc: &Document, n: NodeId) -> ScriptKind {
    let Some(el) = doc.node(n).as_element() else { return ScriptKind::Data };
    let t = el.attr("type").map(|t| t.trim().to_ascii_lowercase());
    let classic = match t.as_deref() {
        None => el.attr("language").is_none_or(|l| l.is_empty() || is_javascript_type(&format!("text/{}", l.trim().to_ascii_lowercase()))),
        Some("module") => return ScriptKind::Module,
        Some("importmap") => return ScriptKind::ImportMap,
        Some(t) => is_javascript_type(t),
    };
    if classic && el.attr("nomodule").is_none() { ScriptKind::Classic } else { ScriptKind::Data }
}

/// Whether a `<script type=…>` is a classic script we run (HTML §4.12.1.1).
pub(crate) fn is_classic_script(doc: &Document, n: NodeId) -> bool {
    script_kind(doc, n) == ScriptKind::Classic
}

/// Whether script element `n` runs: a classic script, a module script or
/// an import map.
pub(crate) fn is_runnable_script(doc: &Document, n: NodeId) -> bool {
    script_kind(doc, n) != ScriptKind::Data
}

/// HTML §4.12.1.1: the types that make a classic script (an empty type
/// too).
fn is_javascript_type(t: &str) -> bool {
    {
        matches!(
            t,
            "" | "text/javascript"
                | "application/javascript"
                | "application/ecmascript"
                | "application/x-javascript"
                | "text/ecmascript"
                | "text/jscript"
                | "text/livescript"
                | "text/x-javascript"
                | "text/x-ecmascript"
                | "text/javascript1.0"
                | "text/javascript1.1"
                | "text/javascript1.2"
                | "text/javascript1.3"
                | "text/javascript1.4"
                | "text/javascript1.5"
        )
    }
}

/// With `CHROMINOS_JS_STACK=1`, the source line a `SyntaxError` points at
/// (`… (at name:LINE:COL)`), shortened, to find which script failed to
/// parse; empty otherwise.
fn syntax_error_line(message: &str, source: &str) -> String {
    if !message.starts_with("SyntaxError") || !std::env::var_os("CHROMINOS_JS_STACK").is_some_and(|v| v != "0") {
        return String::new();
    }
    let Some(pos) = message.trim_end_matches(')').rsplit(':').nth(1).and_then(|l| l.parse::<usize>().ok()) else { return String::new() };
    let Some(text) = source.lines().nth(pos.saturating_sub(1)) else { return String::new() };
    let short: String = text.trim().chars().take(160).collect();
    format!(" [line {pos}: {short}]")
}

/// A script's source: inline text or the fetched `src`.
enum Source {
    Inline(String),
    External(Url, Result<String, String>),
    /// An empty or invalid `src`: nothing runs; the element gets `error`.
    BadSrc,
    /// A module script or an import map: the engine fetches a module's
    /// graph itself when it runs (ADR-0068).
    Module,
}

/// `None` without a `src` attribute; `Some(Err)` when it is empty or not
/// a URL, which HTML §4.12.1.1 "prepare the script element" answers with
/// an `error` event and no fetch (an empty `src` must not load the page
/// itself as a script).
fn script_source(doc: &Document, n: NodeId, base: Option<&Url>) -> Option<Result<Url, ()>> {
    let src = doc.node(n).as_element()?.attr("src")?.trim().to_owned();
    if src.is_empty() {
        return Some(Err(()));
    }
    // Against the document base URL: a `<base href>` counts.
    let from_base = doc.base_href().and_then(|h| match base {
        Some(b) => b.join(h.trim()).ok(),
        None => Url::parse(h.trim()).ok(),
    });
    Some(match from_base.as_ref().or(base) {
        Some(b) => b.join(&src).map_err(drop),
        None => Url::parse(&src).map_err(drop),
    })
}

/// A script's text. A response whose status is not ok fails, as a network
/// error does (HTML §8.1.4.2 "fetch a classic script": the script gets
/// `error` and does not run). Non-HTTP schemes have no status (0).
pub(crate) fn fetch(url: &Url) -> Result<String, String> {
    match chrominos_net::fetch(url) {
        Ok(r) if r.status == 0 || (200..300).contains(&r.status) => Ok(r.text()),
        Ok(r) => Err(format!("the server responded with a status of {}", r.status)),
        Err(e) => Err(e.to_string()),
    }
}

/// A script fetched as Chrome requests a worker's scripts: `Accept: */*`
/// and the request metadata Chrome sends (Fetch §3.1.7, Fetch Metadata
/// §2): `Sec-Fetch-Dest` (`worker`, `sharedworker` or `script`),
/// `Sec-Fetch-Mode` and `Sec-Fetch-Site`, and `Referer` under the default
/// policy (strict-origin-when-cross-origin) for `initiator`, the document
/// or worker asking, through the HTTP cache as other subresources go (a
/// cached response is used without a request). A server that checks
/// these headers answers a navigation-style
/// request with an error (here a `400`), and the worker never starts.
/// Returns the response's MIME type and text; a status that is not ok
/// fails, as in [`fetch`].
pub(crate) fn fetch_script_as(url: &Url, dest: &str, mode: &str, initiator: Option<&Url>) -> Result<(String, String), String> {
    let sub = chrominos_net::Subresource { dest: dest.to_owned(), mode: mode.to_owned(), initiator: initiator.cloned() };
    match chrominos_net::fetch_subresource(url, sub) {
        Ok(r) if r.status == 0 || (200..300).contains(&r.status) => Ok((r.mime_type.clone(), r.text())),
        Ok(r) => Err(format!("the server responded with a status of {}", r.status)),
        Err(e) => Err(e.to_string()),
    }
}

/// Fetches slower than this are logged.
const SLOW_FETCH: Duration = Duration::from_millis(1500);

/// Fetches the external script at `url` on a thread of its own.
fn fetch_external(url: Url) -> std::thread::JoinHandle<Source> {
    std::thread::spawn(chrominos_net::observe::carry(move || {
        let t = Instant::now();
        let r = fetch(&url);
        if t.elapsed() > SLOW_FETCH {
            eprintln!("[js] slow script fetch: {url} took {} ms", t.elapsed().as_millis());
        }
        Source::External(url, r)
    }))
}

/// The sources of `scripts`, fetching external ones concurrently.
fn fetch_all(doc: &Document, scripts: &[NodeId], base: Option<&Url>) -> Vec<Source> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = scripts
            .iter()
            .map(|&n| match script_source(doc, n, base) {
                _ if matches!(script_kind(doc, n), ScriptKind::Module | ScriptKind::ImportMap) => scope.spawn(|| Source::Module),
                Some(Err(())) => scope.spawn(|| Source::BadSrc),
                Some(Ok(url)) => scope.spawn(chrominos_net::observe::carry(move || {
                    let t = Instant::now();
                    let r = fetch(&url);
                    if t.elapsed() > SLOW_FETCH {
                        eprintln!("[js] slow script fetch: {url} took {} ms", t.elapsed().as_millis());
                    }
                    Source::External(url.clone(), r)
                })),
                None => {
                    let text = doc.text_content(n);
                    scope.spawn(move || Source::Inline(text))
                }
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or(Source::Inline(String::new()))).collect()
    })
}

/// Runs every classic script in `doc` (in document order), then
/// `DOMContentLoaded`, `load` and timers up to the virtual-time budget.
/// Script errors are caught and reported; they never abort the page.
///
/// Parse `doc` with the scripting flag on
/// ([`chrominos_html::parse_with_scripting`]) when calling this.
pub fn run_scripts(doc: &mut Document, base: Option<&Url>, opts: &ScriptOptions) -> ScriptReport {
    // Scripts run on a thread with a known, large stack: callers (the
    // shell's loader threads, test threads) may have only 2 MB, less than
    // the engine's recursion cap, and overflowing it aborts the process.
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .name("chrominos-js".into())
            .stack_size(THREAD_STACK)
            .spawn_scoped(s, || {
                let ctx = mail::new_context();
                let (d, report, _) = boot(std::mem::take(doc), base.cloned(), opts.clone(), ctx);
                mail::end_context(ctx);
                *doc = d;
                report
            })
            .map_or_else(|_| ScriptReport::default(), |h| h.join().unwrap_or_default())
    })
}

/// Runs `doc`'s scripts like [`run_scripts`], then keeps the page's script
/// context alive for user input ([`ScriptSession::dispatch`]): the
/// listeners the page registered stay reachable, as in a browser tab.
/// There is no session when the document has no scripts.
pub fn start_session(doc: &mut Document, base: Option<&Url>, opts: &ScriptOptions) -> (ScriptReport, Option<ScriptSession>) {
    let (init_tx, init_rx) = std::sync::mpsc::channel();
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<Command>();
    let (d, base, opts) = (std::mem::take(doc), base.cloned(), opts.clone());
    let ctx = opts.worker.as_ref().map_or_else(mail::new_context, |w| w.context);
    extension_api::register(ctx, base.as_ref(), opts.framed, opts.worker.is_some());
    // The page's network context goes with it (DevTools, ADR-0072).
    let thread = std::thread::Builder::new().name("chrominos-js".into()).stack_size(THREAD_STACK);
    let spawned = thread.spawn(chrominos_net::observe::carry(move || {
        let (doc, report, runner) = boot(d, base, opts, ctx);
        let live = runner.is_some();
        if init_tx.send((doc, report, live)).is_err() {
            return;
        }
        if let Some(mut run) = runner {
            while let Ok(cmd) = cmd_rx.recv() {
                let _ = match cmd {
                    Command::Dispatch(doc, input, reply) => reply.send(run.user_input(doc, &input)),
                    Command::Poll(doc, reply) => reply.send(run.poll(doc)),
                };
            }
        }
    }));
    if spawned.is_err() {
        mail::end_context(ctx);
        return (ScriptReport::default(), None);
    }
    match init_rx.recv() {
        Ok((d, report, live)) => {
            *doc = d;
            if !live {
                mail::end_context(ctx);
            }
            (report, live.then_some(ScriptSession { tx: cmd_tx, ctx }))
        }
        Err(_) => {
            mail::end_context(ctx);
            (ScriptReport::default(), None) // the script thread died; the document is lost
        }
    }
}

/// Where script asked to go (performed by the embedder, after the event).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Navigation {
    /// `location.href = …`, `location.assign()`, a script-clicked link…
    Url(Url),
    /// `form.submit()`, an accepted `form.requestSubmit()` or user
    /// submission: the form and its submitter.
    SubmitForm(NodeId, Option<NodeId>),
    /// A script-clicked link with a `download` attribute: the URL, and
    /// the name the attribute gave (`None` when empty).
    Download(Url, Option<String>),
    /// `window.print()`: the browser's print preview (ADR-0049).
    Print,
    /// A same-origin frame's window navigated itself (its `location`):
    /// the `<iframe>` and the URL (ADR-0070).
    Frame(NodeId, Url),
    /// A navigation of the navigable a target name chooses (HTML §7.3.1
    /// "rules for choosing a navigable"): `window.open(url, name)`, a link
    /// with a `target` (or `<base target>`). `from` is the `<iframe>` of
    /// the same-origin frame window that asked (ADR-0070), `None` for
    /// this page's own window.
    Targeted {
        /// The `<iframe>` whose window asked, if not the page's.
        from: Option<NodeId>,
        /// The target name (`_parent`, `_top`, a frame's name…).
        target: String,
        /// Where to.
        url: Url,
        /// The `<iframe>` of the window whose script asked (HTML's entry
        /// settings object: the request's referrer), `None` for the page's.
        by: Option<NodeId>,
    },
}

/// A key for [`UserInput::KeyDown`] / [`UserInput::KeyUp`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Key {
    /// `KeyboardEvent.key`: the character, or a name such as `Enter`.
    pub key: String,
    /// `KeyboardEvent.code`, e.g. `KeyA` (may be empty).
    pub code: String,
    /// Shift held.
    pub shift: bool,
    /// Control held.
    pub ctrl: bool,
    /// Alt/Option held.
    pub alt: bool,
    /// Meta/Command held.
    pub meta: bool,
}

/// User input to deliver to a page's scripts as trusted DOM events.
#[derive(Clone, Debug, PartialEq)]
pub enum UserInput {
    /// A primary click on `target` at viewport position `(x, y)`:
    /// `pointerdown`, `mousedown`, focus change, `pointerup`, `mouseup`,
    /// `click`.
    Click {
        /// The hit element.
        target: NodeId,
        /// Viewport x.
        x: f32,
        /// Viewport y.
        y: f32,
    },
    /// The pointer moved to viewport position `(x, y)` (UI Events §3.4):
    /// over/out/enter/leave as the hovered element changes, then
    /// `pointermove` and `mousemove` at `target` when `moved`. `target`
    /// `None`: the pointer left this document (into a frame's document, or
    /// out of the page). `moved` is false over an `<iframe>`, whose own
    /// document gets the moves; this one only hovers the element.
    PointerMove {
        /// The hit element, if the pointer is still over this document.
        target: Option<NodeId>,
        /// Viewport x.
        x: f32,
        /// Viewport y.
        y: f32,
        /// The pressed buttons (`MouseEvent.buttons`: 1 the primary).
        buttons: u16,
        /// Whether to fire `pointermove`/`mousemove`.
        moved: bool,
    },
    /// The primary button went down over `target`: `pointerdown`,
    /// `mousedown`, and the focus moves (unless `mousedown` is canceled).
    PointerDown {
        /// The hit element.
        target: NodeId,
        /// Viewport x.
        x: f32,
        /// Viewport y.
        y: f32,
    },
    /// The primary button came up over `target`: `pointerup`, `mouseup`,
    /// then `click` at the nearest common ancestor of the pressed and
    /// released elements (and `dblclick` on a second click). The default
    /// action may run only when `click` reached `target` itself uncanceled
    /// and `mousedown` was not canceled either.
    PointerUp {
        /// The hit element.
        target: NodeId,
        /// Viewport x.
        x: f32,
        /// Viewport y.
        y: f32,
    },
    /// A wheel turn over `target` at document position `(x, y)` by
    /// `(dx, dy)` CSS px (UI Events §5.2): a cancelable `wheel`; the
    /// default action (scrolling) may run unless it was canceled.
    Wheel {
        /// The hit element.
        target: NodeId,
        /// Document x.
        x: f32,
        /// Document y.
        y: f32,
        /// `deltaX`.
        dx: f32,
        /// `deltaY`.
        dy: f32,
        /// The keys held, as DevTools' `modifiers` (Alt 1, Ctrl 2,
        /// Meta 4, Shift 8).
        modifiers: u8,
    },
    /// A frame on another thread named its window `name` (script set
    /// `window.name`): `<iframe>` `frame`'s navigable has that name now.
    FrameName {
        /// The `<iframe>`.
        frame: NodeId,
        /// Its new name.
        name: String,
    },
    /// The wheel turn sent as [`UserInput::Wheel`] has scrolled what it
    /// scrolls: its `wheel`, if no listener on its path could cancel it,
    /// fires now, as Chrome scrolls before such an event reaches the page.
    WheelDone,
    /// A link or form of the page opened a window, which uses up the
    /// user's activation (HTML §6.4.4).
    WindowOpened,
    /// `keydown` (and `keypress` for characters and Enter) at the focused
    /// element, or the body.
    KeyDown(Key),
    /// `keyup`.
    KeyUp(Key),
    /// `input` on an edited control (after the edit).
    Input {
        /// The control.
        target: NodeId,
        /// Inserted text, if any.
        data: Option<String>,
        /// `InputEvent.inputType`, e.g. `insertText`.
        input_type: &'static str,
    },
    /// The user submitted `form` (a submit button's activation, or Enter
    /// in a field): validation, then a cancelable `submit` event; an
    /// uncanceled submission comes back as [`Navigation::SubmitForm`].
    Submit {
        /// The form.
        form: NodeId,
        /// The submit button, if any.
        submitter: Option<NodeId>,
    },
    /// `change` on a control whose value was committed.
    Change {
        /// The control.
        target: NodeId,
    },
    /// The document's frames have loaded: the window's `load`, which the
    /// session left for them ([`ScriptReport::load_deferred`]).
    WindowLoad,
    /// The document in `<iframe>` `target` finished loading (or failed):
    /// fires `load` at the element (HTML §4.8.5 "iframe load event steps").
    FrameLoaded {
        /// The `<iframe>` element.
        target: NodeId,
    },
    /// The embedder scrolled the viewport of the frame of `<iframe>`
    /// `frame`, whose document the page holds (ADR-0070), to `(x, y)`.
    FrameScroll {
        /// The `<iframe>`.
        frame: NodeId,
        /// Horizontal offset (CSS px).
        x: f32,
        /// Vertical offset (CSS px).
        y: f32,
    },
    /// A key went down (`down`) or up at `target`, the focused element of
    /// a frame's document the page holds (ADR-0070).
    KeyAt {
        /// The focused element.
        target: NodeId,
        /// The key.
        key: Key,
        /// Down, else up.
        down: bool,
    },
    /// The document in `<iframe>` `target`, held in the page's tree, has
    /// arrived (ADR-0070): the frame's realm parses it, running its scripts
    /// as the parser reaches them, before the frame's `load`.
    FrameReady {
        /// The `<iframe>` element.
        target: NodeId,
    },
    /// A `postMessage` from another window: fires `message` at `window`.
    Message {
        /// The message data (JSON from [`OutMessage`]).
        data: String,
        /// The sender's origin (`event.origin`).
        origin: String,
        /// The sender (`event.source`).
        source: MessageSource,
    },
    /// The embedder focused `target` without a click (focus carried over
    /// from a page's preview): `blur`/`focus`/`focusin`/`focusout`.
    Focus {
        /// The newly focused element.
        target: NodeId,
    },
    /// The user followed a link to a fragment of this document: the URL
    /// changes and `hashchange` fires; no document is loaded.
    Fragment {
        /// The new document URL.
        url: String,
    },
    /// A Chrome DevTools Protocol message for the page's agent (ADR-0041):
    /// its replies and events come back in [`InputOutcome::devtools`].
    DevTools(String),
}

/// What the page's scripts did with one [`UserInput`].
#[derive(Clone, Debug, Default)]
pub struct InputOutcome {
    /// False when a listener called `preventDefault()`: skip the default
    /// action (focusing, inserting the character, submitting…).
    pub default_allowed: bool,
    /// Navigation script requested, if any.
    pub navigation: Option<Navigation>,
    /// Every navigation the task asked for, in order: frames' among them
    /// each happen ([`InputOutcome::navigation`] is the last).
    pub navigations: Vec<Navigation>,
    /// Windows script opened, navigated or closed (`window.open`).
    pub popups: Vec<popup::PopupRequest>,
    /// `window.name` set by script: this window's (`None`) or a frame
    /// realm's (by `<iframe>`), in order.
    pub names: Vec<(Option<NodeId>, String)>,
    /// Focus moved by script: `Some(None)` blurred everything.
    pub focus: Option<Option<NodeId>>,
    /// Whether script changed the document (it must be re-rendered).
    pub dom_changed: bool,
    /// The document's URL after `history.pushState()`/`replaceState()` or
    /// a fragment change, if it changed (no new document is loaded).
    pub url: Option<Url>,
    /// Script or the user navigated to a fragment of the document: its
    /// target is to be scrolled into view.
    pub fragment_scroll: bool,
    /// When the page next needs [`ScriptSession::poll`]: a response is in
    /// flight or a timer is due then. `None`: nothing scheduled.
    pub wake_in: Option<Duration>,
    /// `postMessage` calls to other windows, for the embedder to deliver.
    pub messages: Vec<OutMessage>,
    /// Scroll offsets script set on scroll containers (`scrollTop = …`),
    /// for the embedder to apply (it clamps them).
    pub scrolls: Vec<(NodeId, f32, f32)>,
    /// DevTools protocol replies and events (JSON) for the embedder to
    /// send to the attached client (ADR-0041).
    pub devtools: Vec<String>,
}

/// A `postMessage` to another window (HTML §9.4.3), as structured-clone
/// data serialised to JSON.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutMessage {
    /// `window.parent.postMessage()` / `window.top.postMessage()` from a
    /// framed document.
    ToParent {
        /// The message data.
        data: String,
        /// `targetOrigin`: `*` or an origin the receiver must have.
        target_origin: String,
    },
    /// `parent.frames[name].postMessage()` from a framed document: to the
    /// sibling frame called `name`.
    ToSibling {
        /// The sibling's `<iframe name>`.
        name: String,
        /// The message data.
        data: String,
        /// `targetOrigin`: `*` or an origin the receiver must have.
        target_origin: String,
    },
    /// `iframe.contentWindow.postMessage()`.
    ToFrame {
        /// The `<iframe>` element.
        frame: NodeId,
        /// The message data.
        data: String,
        /// `targetOrigin`: `*` or an origin the receiver must have.
        target_origin: String,
    },
}

/// Which window a received message came from (`event.source`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageSource {
    /// The embedding page.
    Parent,
    /// The document in this `<iframe>` element.
    Frame(NodeId),
    /// A sibling frame, by its `<iframe name>` (`parent.frames[name]`).
    Sibling(String),
}

/// A page's live script context, on its own thread ([`start_session`]).
/// Dropping it ends the thread.
pub struct ScriptSession {
    tx: std::sync::mpsc::Sender<Command>,
    /// The context's id in [`mail`]'s registry.
    ctx: u64,
}

impl Drop for ScriptSession {
    fn drop(&mut self) {
        mail::end_context(self.ctx);
    }
}

enum Command {
    Dispatch(Document, UserInput, std::sync::mpsc::Sender<(Document, InputOutcome)>),
    Poll(Document, std::sync::mpsc::Sender<(Document, InputOutcome)>),
}

impl std::fmt::Debug for ScriptSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ScriptSession")
    }
}

impl ScriptSession {
    /// Delivers `input` to the page's listeners, lending them `doc` (the
    /// page's document, with any edits the embedder made since). Runs the
    /// microtasks and inserted scripts that follow, and timers already
    /// due; later work waits for [`ScriptSession::poll`]. Responses in
    /// flight are not waited for.
    pub fn dispatch(&self, doc: &mut Document, input: UserInput) -> InputOutcome {
        self.round_trip(doc, |doc, reply| Command::Dispatch(doc, input, reply))
    }

    /// Runs what has come due since the last call: timers (on the wall
    /// clock, after load) and the handlers of responses that have arrived.
    /// Call it when [`InputOutcome::wake_in`] says so.
    pub fn poll(&self, doc: &mut Document) -> InputOutcome {
        self.round_trip(doc, Command::Poll)
    }

    /// Starts [`ScriptSession::poll`] without waiting for it: the document
    /// and the outcome arrive on the returned channel when the task is
    /// done (a worker's owner carries on meanwhile). `None`, with `doc`
    /// untouched, when the session's thread has gone.
    pub fn poll_start(&self, doc: &mut Document) -> Option<std::sync::mpsc::Receiver<(Document, InputOutcome)>> {
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        match self.tx.send(Command::Poll(std::mem::take(doc), reply_tx)) {
            Ok(()) => Some(reply_rx),
            Err(std::sync::mpsc::SendError(Command::Poll(d, _) | Command::Dispatch(d, ..))) => {
                *doc = d;
                None
            }
        }
    }

    /// Starts [`ScriptSession::dispatch`] without waiting for it, as
    /// [`ScriptSession::poll_start`] starts a poll: for inputs whose
    /// outcome nothing waits on (pointer moves).
    pub fn dispatch_start(&self, doc: &mut Document, input: UserInput) -> Option<std::sync::mpsc::Receiver<(Document, InputOutcome)>> {
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        match self.tx.send(Command::Dispatch(std::mem::take(doc), input, reply_tx)) {
            Ok(()) => Some(reply_rx),
            Err(std::sync::mpsc::SendError(Command::Poll(d, _) | Command::Dispatch(d, ..))) => {
                *doc = d;
                None
            }
        }
    }

    /// Whether another context (a worker, a frame holding one end of a
    /// transferred `MessagePort`) has sent this one a message since its
    /// last task: it needs [`ScriptSession::poll`] now.
    #[must_use]
    pub fn has_mail(&self) -> bool {
        mail::has_mail(self.ctx)
    }

    fn round_trip(
        &self,
        doc: &mut Document,
        cmd: impl FnOnce(Document, std::sync::mpsc::Sender<(Document, InputOutcome)>) -> Command,
    ) -> InputOutcome {
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        if self.tx.send(cmd(std::mem::take(doc), reply_tx)).is_err() {
            return InputOutcome { default_allowed: true, ..InputOutcome::default() };
        }
        match reply_rx.recv() {
            Ok((d, outcome)) => {
                *doc = d;
                outcome
            }
            // The script thread panicked holding the document.
            Err(_) => InputOutcome { default_allowed: true, ..InputOutcome::default() },
        }
    }
}

/// The HTML serialization of `n` (its `outerHTML`), for tests that compare
/// documents with Chrome's.
#[doc(hidden)]
#[must_use]
pub fn outer_html(doc: &Document, n: NodeId) -> String {
    let mut out = String::new();
    host::serialize(doc, n, &mut out);
    out
}

/// A JavaScript string literal for `s`.
fn js_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Parses and runs `doc`'s scripts; returns the document, the report and,
/// when there were scripts, the runner holding the live context.
fn boot(mut doc: Document, base: Option<Url>, opts: ScriptOptions, ctx: u64) -> (Document, ScriptReport, Option<Runner>) {
    let mut report = ScriptReport::default();
    // Extensions' content scripts for this document (ADR-0061): their
    // stylesheets apply from the start, whatever their `run_at`.
    let injections = match (&opts.worker, &base) {
        (None, Some(url)) => extension_api::injections(url, opts.framed),
        _ => Vec::new(),
    };
    doc.injected_sheets.extend(injections.iter().flat_map(|i| i.css.iter().cloned()));
    let injections: Vec<_> = injections.into_iter().filter(|i| !i.js.is_empty()).collect();

    // Parser-inserted scripts, in document order; external ones are
    // fetched concurrently up front (Blink's preload scanner). A worker
    // runs its one script instead (its document is empty).
    let parser_scripts: Vec<NodeId> =
        if opts.worker.is_some() { Vec::new() } else { doc.descendants(doc.root()).filter(|&n| host::is_script(&doc, n)).collect() };
    let runnable: Vec<NodeId> = match &opts.worker {
        Some(_) => vec![doc.root()],
        None => parser_scripts.iter().copied().filter(|&n| is_runnable_script(&doc, n)).collect(),
    };
    if runnable.is_empty() && injections.is_empty() {
        return (doc, report, None);
    }
    // `document_start` content scripts run before the parser adds anything
    // to `<html>`: those loads reveal the parsed document instead.
    let at_start = injections.iter().any(|i| i.run_at == extensions::RunAt::DocumentStart);
    let incremental = opts.worker.is_none() && !at_start && opts.source.is_some();
    let early = opts.early && incremental;
    report.early = early;
    let t = Instant::now();
    let sources = match (&opts.worker, &base) {
        (Some(WorkerInit { module: true, .. }), _) => vec![Source::Module],
        (Some(WorkerInit { source: Some(text), .. }), _) => vec![Source::Inline(text.clone())],
        (Some(w), Some(url)) => {
            vec![Source::External(url.clone(), fetch_script_as(url, "worker", "same-origin", w.owner_url.as_ref()).map(|(_, text)| text))]
        }
        (Some(_), None) => vec![Source::Inline(String::new())],
        // An early load waits for each script only when its turn comes.
        (None, _) if early => Vec::new(),
        (None, _) => fetch_all(&doc, &runnable, base.as_ref()),
    };
    report.fetch_time += t.elapsed();

    let mut engine = match new_engine(opts.worker.is_none()) {
        Ok(e) => e,
        Err(e) => {
            report.errors.push(e.0);
            return (doc, report, None);
        }
    };
    // External scripts fetched up front, by URL, for the incremental parse.
    let mut prefetched = Prefetched::new();
    let (doc, sources) = if incremental {
        for s in sources {
            if let Source::External(url, _) = &s {
                prefetched.entry(url.to_string()).or_default().push_back(Fetched::Here(s));
            }
        }
        for &n in runnable.iter().filter(|_| early) {
            if script_kind(&doc, n) == ScriptKind::Classic
                && let Some(Ok(url)) = script_source(&doc, n, base.as_ref())
            {
                prefetched.entry(url.to_string()).or_default().push_back(Fetched::Coming(fetch_external(url)));
            }
        }
        (Document::new(), Vec::new())
    } else {
        (doc, sources)
    };
    let host = Rc::new(RefCell::new(Host::new(doc, base, opts.viewport, opts.echo_console)));
    if incremental {
        let src = opts.source.as_deref().unwrap_or_default();
        host.borrow_mut().parser = Some(chrominos_html::IncrementalParser::new(src, true));
    }
    host.borrow_mut().limits = opts.worker_budgets.unwrap_or((opts.script_budget, opts.page_budget));
    host.borrow_mut().framed = opts.framed;
    host.borrow_mut().parent_origin = opts.parent_origin.clone();
    host.borrow_mut().sandbox = opts.sandbox;
    host.borrow_mut().net.opaque_origin = opts.sandbox.opaque_origin;
    if opts.document_url.is_some() {
        host.borrow_mut().doc_url.clone_from(&opts.document_url);
    }
    host.borrow_mut().window_name.clone_from(&opts.window_name);
    host.borrow_mut().referrer = opts.referrer.clone().unwrap_or_default();
    if let Some(id) = opts.popup {
        let origin = host.borrow().own_origin();
        if let Some((name, opener)) = popup::bind(id, ctx, &origin) {
            let mut h = host.borrow_mut();
            h.window_name = name;
            h.popup = Some(id);
            h.opener = opener;
        }
    }
    host.borrow_mut().time_zone.clone_from(&opts.time_zone);
    host.borrow_mut().layout.clone_from(&opts.layout);
    host.borrow_mut().media.clone_from(&opts.media);
    host.borrow_mut().ctx = ctx;
    host.borrow_mut().worker.clone_from(&opts.worker);
    if !incremental {
        host.borrow_mut().started.extend(parser_scripts.iter().copied());
    }
    let h2 = Rc::clone(&host);
    // Waiting for a response (`netTake` blocks during the load) is not
    // script time: it moves the running code's deadline back and is left
    // out of the page budget. Nor is waiting for a video's first frame
    // (`mediaOpen` and `mediaSeek` block in loads that end in a
    // screenshot; starting the platform decoder takes seconds).
    let net_wait = Rc::new(std::cell::Cell::new(Duration::ZERO));
    let (deadline, waited) = (engine.deadline_cell(), Rc::clone(&net_wait));
    engine.install_host(Box::new(move |op, args| {
        let t = Instant::now();
        let gpu_setup = || chrominos_webgl::setup_time() + chrominos_webgpu::setup_time();
        let setup = matches!(op, "gl" | "gpu").then(gpu_setup);
        let r = h2.borrow_mut().call(op, args);
        // So is setting up the GPU for WebGL and WebGPU: adapters, devices,
        // shaders and pipelines, which Chrome makes in its GPU process.
        let w = match setup {
            Some(s) => gpu_setup().saturating_sub(s),
            None if matches!(op, "netTake" | "importScript" | "mediaOpen" | "mediaSeek" | "fontLoad") => t.elapsed(),
            None => Duration::ZERO,
        };
        if !w.is_zero() {
            deadline.set(deadline.get() + w);
            waited.set(waited.get() + w);
        }
        r
    }));
    engine.install_modules(Box::new(modules::PageModules {
        host: Rc::clone(&host),
        deadline: engine.deadline_cell(),
        net_wait: Rc::clone(&net_wait),
    }));

    // Parser-blocking scripts see the document as parsed up to themselves
    // (HTML §13.2.6.3 "prepare the script element": the parser pauses
    // there): the rest of the parsed tree is held back and appended, as
    // the parser would, before each later script runs. Scripts find their
    // own element as the last `<script>` this way (SeaJS takes its base URL
    // from it; Taobao's identity check loaded jQuery from the wrong place).
    // `defer` and `async` external scripts run after parsing, with the
    // whole document, in document order.
    let (blocking, deferred): (Vec<_>, Vec<_>) = if incremental {
        (Vec::new(), Vec::new())
    } else {
        runnable.iter().copied().zip(sources).partition(|(n, _)| opts.worker.is_some() || !is_deferred(&host.borrow().doc, *n))
    };
    // `document_start` scripts see the document before the parser has
    // added anything to `<html>`.
    let mut parsing = if at_start {
        let root = host.borrow().doc.document_element();
        ParserView::hold_back_inside(&mut host.borrow_mut().doc, root)
    } else {
        ParserView::hold_back(&mut host.borrow_mut().doc, blocking.first().map(|(n, _)| *n))
    };
    let mut run = Runner {
        engine,
        host: Rc::clone(&host),
        report,
        opts,
        live_clock: early.then(|| (Instant::now(), 0.0)),
        handed_over: false,
        net_wait,
        load_net_waited: Duration::ZERO,
        loading: Vec::new(),
        early,
        load_due: false,
        last_progress: None,
        parsing: true,
    };
    host.borrow_mut().clock = run.live_clock;
    if let Err(e) = run.engine.eval(INTL_STUB, "chrominos:intl-stub.js", Instant::now() + Duration::from_secs(5)) {
        run.error(format!("intl: {e}"));
    }
    let booted = if let Err(e) = run.engine.eval(PRELUDE, "chrominos:prelude.js", Instant::now() + Duration::from_secs(5)) {
        run.error(format!("prelude: {e}"));
        false
    } else {
        for i in &injections {
            extension_api::add_world(ctx, &i.ext);
        }
        run.inject(&injections, extensions::RunAt::DocumentStart);
        for (n, source) in blocking {
            parsing.parse_through(&mut run.host.borrow_mut().doc, Some(n));
            run.parsing = parsing.holds_elements(&run.host.borrow().doc);
            if run.out_of_time() {
                continue;
            }
            match run.opts.worker.clone() {
                // A module worker's script (ADR-0068).
                Some(WorkerInit { module: true, source, .. }) => {
                    let url = run.host.borrow().base.as_ref().map_or_else(|| "about:blank".to_owned(), ToString::to_string);
                    run.run_module_at(None, url, source);
                }
                _ => run.execute(n, source),
            }
            run.drain_pending();
            run.progress();
        }
        parsing.parse_through(&mut run.host.borrow_mut().doc, None);
        run.parsing = false;
        if !incremental {
            run.eval_hook("__fire('interactive')");
        }
        for (n, source) in deferred {
            if run.out_of_time() {
                break;
            }
            run.execute(n, source);
            run.drain_pending();
            run.progress();
        }
        if incremental {
            run.parse_document(&mut prefetched);
        }
        run.eval_hook("__fire('DOMContentLoaded')");
        run.inject(&injections, extensions::RunAt::DocumentEnd);
        // `async` scripts not run while the parser waited run after
        // DOMContentLoaded, before `load` (as Chrome does when they
        // arrive while it parses).
        run.run_async(&mut prefetched);
        run.release_async(&mut prefetched);
        run.run_arrived_scripts();
        run.run_imports();
        run.inject(&injections, extensions::RunAt::DocumentIdle);
        if !early {
            run.await_delaying_sheets();
            if let Some(layout) = run.opts.layout.clone() {
                layout.0.before_load(&run.host.borrow().doc);
            }
        }
        if early || (run.opts.frames_delay_load && loading_frames(&run.host.borrow().doc, run.host.borrow().base.as_ref())) {
            run.report.load_deferred = true;
        } else {
            run.eval_hook("__fire('load')");
        }
        run.run_timers();
        // Debugging aid, like a DevTools console: `CHROMINOS_JS_PROBE`
        // runs after the page settles and its value is logged.
        if let Ok(code) = std::env::var("CHROMINOS_JS_PROBE") {
            run.probe(&code);
        }
        true
    };
    if booted {
        run.go_live();
    }
    {
        let mut h = host.borrow_mut();
        let h = &mut *h;
        h.canvas.flush(&mut h.doc);
    }
    let doc = std::mem::take(&mut host.borrow_mut().doc);
    let mut report = std::mem::take(&mut run.report);
    report.network_hold = run.load_net_waited;
    report.network_wait = run.net_wait.get();
    report.console = std::mem::take(&mut host.borrow_mut().console);
    {
        let mut h = host.borrow_mut();
        report.navigation = h.navigation.take();
        h.navigations.clear();
        report.popups = std::mem::take(&mut h.popups);
        report.names = std::mem::take(&mut h.names);
        report.messages = std::mem::take(&mut h.outbox);
        report.scrolls = h.take_scrolls();
        h.url_change = None;
        h.focus_request = None;
        h.dirty = false;
    }
    (doc, report, booted.then_some(run))
}

/// External scripts fetched before the incremental parse, by URL.
type Prefetched = std::collections::HashMap<String, std::collections::VecDeque<Fetched>>;

/// A script fetched up front: here, or (in an early load) on its way.
enum Fetched {
    Here(Source),
    Coming(std::thread::JoinHandle<Source>),
}

impl Fetched {
    fn is_here(&self) -> bool {
        match self {
            Self::Here(_) => true,
            Self::Coming(h) => h.is_finished(),
        }
    }
}

/// A script inserted by script, or an `async` one of the parser, whose
/// fetch holds nothing up.
struct LoadingScript {
    node: NodeId,
    fetch: std::thread::JoinHandle<Source>,
    /// `script.async = false`: such scripts run in the order they were
    /// inserted (HTML §4.12.1.1 "list of scripts that will execute in
    /// order as soon as possible").
    ordered: bool,
}

/// Whether a parser-inserted script runs after parsing: an external
/// classic script with `defer` or `async` (both are ignored on inline
/// classic scripts), and every module script (deferred unless `async`).
fn is_deferred(doc: &Document, n: NodeId) -> bool {
    if script_kind(doc, n) == ScriptKind::Module {
        return true;
    }
    doc.node(n).as_element().is_some_and(|e| e.attr("src").is_some() && (e.attr("defer").is_some() || e.attr("async").is_some()))
}

/// The document as the parser has built it so far, while parser-blocking
/// scripts run: the fully parsed tree with the nodes after the running
/// script held back (detached), each remembering the parent the parser
/// put it in.
struct ParserView {
    /// Held-back nodes in document (tree) order, with their parents.
    pending: std::collections::VecDeque<(NodeId, NodeId)>,
}

impl ParserView {
    /// Detaches every node after `first` (the first parser-blocking
    /// script) in tree order; with no such script nothing is held back.
    fn hold_back(doc: &mut Document, first: Option<NodeId>) -> Self {
        let mut pending = std::collections::VecDeque::new();
        if let Some(first) = first {
            let order: Vec<NodeId> = doc.descendants(doc.root()).collect();
            if let Some(at) = order.iter().position(|&n| n == first) {
                // The script's own contents stay.
                let rest = order[at + 1..].iter().skip_while(|&&n| doc.is_inclusive_ancestor(first, n));
                pending.extend(rest.filter_map(|&n| Some((n, doc.node(n).parent()?))));
                for &(n, _) in pending.iter().rev() {
                    doc.detach(n);
                }
            }
        }
        Self { pending }
    }

    /// Detaches everything inside `root` (the document element): the
    /// document as it is before the parser has added anything to it.
    fn hold_back_inside(doc: &mut Document, root: Option<NodeId>) -> Self {
        let mut pending = std::collections::VecDeque::new();
        if let Some(root) = root {
            let inside: Vec<NodeId> = doc.descendants(root).filter(|&n| n != root).collect();
            pending.extend(inside.iter().filter_map(|&n| Some((n, doc.node(n).parent()?))));
            for &(n, _) in pending.iter().rev() {
                doc.detach(n);
            }
        }
        Self { pending }
    }

    /// Whether elements are still held back: the parser has more of the
    /// document to add than whitespace.
    fn holds_elements(&self, doc: &Document) -> bool {
        self.pending.iter().any(|&(n, _)| doc.node(n).as_element().is_some())
    }

    /// Appends held-back nodes up to and including `node` (all of them for
    /// `None`) to their parents, as the parser inserts them: at the end of
    /// the parent, wherever a script has moved it.
    fn parse_through(&mut self, doc: &mut Document, node: Option<NodeId>) {
        // A node already in place (the first script) needs nothing.
        if node.is_some_and(|stop| !self.pending.iter().any(|&(p, _)| p == stop)) {
            return;
        }
        while let Some((n, parent)) = self.pending.pop_front() {
            doc.append_child(parent, n);
            if Some(n) == node {
                // The script's own contents (its text) come with it.
                while let Some(&(c, p)) = self.pending.front() {
                    if !doc.is_inclusive_ancestor(n, p) {
                        break;
                    }
                    self.pending.pop_front();
                    doc.append_child(p, c);
                }
                break;
            }
        }
    }
}

/// A page's script context and its budget accounting.
struct Runner {
    engine: Box<dyn engine::ScriptEngine>,
    host: Rc<RefCell<Host>>,
    report: ScriptReport,
    opts: ScriptOptions,
    /// After load, timers follow the wall clock: the instant the load
    /// ended and the virtual time it ended at.
    live_clock: Option<(Instant, f64)>,
    /// The embedder has the page ([`Self::go_live`]).
    handed_over: bool,
    /// Total time host calls spent waiting for the network.
    net_wait: Rc<std::cell::Cell<Duration>>,
    /// Time the load spent holding virtual time for the network.
    load_net_waited: Duration,
    /// Scripts inserted after load (in an early load, from its start),
    /// still being fetched.
    loading: Vec<LoadingScript>,
    /// Whether this is an early load ([`ScriptOptions::early`]).
    early: bool,
    /// The embedder is ready for `load`: it fires once the scripts and
    /// stylesheets that delay it are here.
    load_due: bool,
    /// When [`ScriptOptions::progress`] was last called.
    last_progress: Option<Instant>,
    /// Whether the document is still being parsed: no progress snapshot
    /// then (see [`Runner::progress`]).
    parsing: bool,
}

/// The longest a page load holds virtual time for responses in flight;
/// later ones are delivered after load, while the page is shown.
const LOAD_NETWORK_WAIT: Duration = Duration::from_secs(5);

/// How long one request may hold the load's virtual time.
const NETWORK_HOLD: Duration = Duration::from_secs(2);

/// How often to look for a response in flight (ms).
const NET_POLL: Duration = Duration::from_millis(16);

/// Wall-clock limit for each listener, timer or script run in response to
/// user input. Larger than the load-time per-script limit: the user is
/// waiting for this one task (Baidu's search post-processes its result
/// HTML with regular expressions, which QuickJS takes seconds over).
const INPUT_SCRIPT_BUDGET: Duration = Duration::from_secs(5);
/// How long one live task runs due timers before returning to the
/// embedder, which then paints and handles input before polling again
/// (Chrome runs one task at a time and renders between them).
const LIVE_TIMER_SLICE: Duration = Duration::from_millis(50);
/// The longest a live task waits in place for its next timer
/// (`wait_for_next_timer`): HTML's 4 ms nesting clamp, with room to spare.
const WAIT_IN_PLACE: Duration = Duration::from_millis(8);

impl Runner {
    /// Switches to the wall clock for timers (after load).
    fn go_live(&mut self) {
        self.handed_over = true;
        self.host.borrow_mut().live = true;
        if self.early {
            return; // on the wall clock from its start
        }
        let now = match self.eval_hook("__vnow()") {
            HostValue::Number(v) => v,
            _ => self.opts.virtual_time_ms,
        };
        self.live_clock = Some((Instant::now(), now));
        self.host.borrow_mut().clock = self.live_clock;
        self.host.borrow_mut().live = true;
    }

    /// Virtual time corresponding to now.
    fn live_now(&self) -> f64 {
        self.live_clock.map_or(self.opts.virtual_time_ms, |(at, v)| v + at.elapsed().as_secs_f64() * 1000.0)
    }

    /// Runs the timers (and response deliveries) that are due, with `doc`
    /// lent to the page (see [`ScriptSession::poll`]).
    fn poll(&mut self, doc: Document) -> (Document, InputOutcome) {
        self.task(doc, None)
    }

    /// Delivers one user input (see [`ScriptSession::dispatch`]).
    fn user_input(&mut self, doc: Document, input: &UserInput) -> (Document, InputOutcome) {
        self.task(doc, Some(input))
    }

    fn task(&mut self, doc: Document, input: Option<&UserInput>) -> (Document, InputOutcome) {
        {
            let mut h = self.host.borrow_mut();
            h.doc = doc;
            // The embedder may have changed the document, the viewport or
            // a scroll position since the last task.
            h.begin_task();
        }
        // Each input gets a fresh budget, like a task in its own right.
        self.report = ScriptReport::default();
        host::SCRIPT_LAYOUTS.store(0, std::sync::atomic::Ordering::Relaxed);
        host::SCRIPT_LAYOUT_MICROS.store(0, std::sync::atomic::Ordering::Relaxed);
        self.opts.script_budget = self.opts.script_budget.max(INPUT_SCRIPT_BUDGET);
        if self.live_clock.is_some() {
            self.eval_hook(&format!("__setNow({})", self.live_now()));
        }
        let allowed = input.is_none_or(|i| self.dispatch_input(i));
        self.viewport_steps();
        self.pump_workers();
        self.deliver_mail();
        self.run_arrived_scripts();
        self.run_imports();
        self.run_timers_until(self.live_now());
        self.fire_due_load(); // last: a timer may have taken what it waited for
        self.update_transitions();
        let ctx = self.host.borrow().ctx;
        // The next turn: now for mail; else the next timer, and no later
        // than NET_POLL while a response or script is on its way (a timer
        // due sooner is not held back for the network).
        let wake_in = if mail::has_mail(ctx) {
            Some(Duration::ZERO)
        } else {
            let timer = match self.eval_hook("__nextDue()") {
                HostValue::Number(due) => Some(Duration::from_secs_f64(((due - self.live_now()) / 1000.0).max(0.0))),
                _ => None,
            };
            let net = (self.host.borrow().net_busy() || !self.loading.is_empty()).then_some(NET_POLL);
            [timer, net].into_iter().flatten().min()
        };
        let workers_wake = self.host.borrow().workers.iter().filter_map(worker::WorkerHandle::wake).min();
        let style_wake = self.host.borrow().style_check_wake();
        let wake_in = [wake_in, workers_wake, style_wake].into_iter().flatten().min();
        let mut h = self.host.borrow_mut();
        h.console.clear();
        let outcome = InputOutcome {
            default_allowed: allowed,
            navigation: h.navigation.take(),
            navigations: std::mem::take(&mut h.navigations),
            popups: std::mem::take(&mut h.popups),
            names: std::mem::take(&mut h.names),
            focus: h.focus_request.take(),
            dom_changed: std::mem::take(&mut h.dirty),
            url: h.url_change.take(),
            fragment_scroll: std::mem::take(&mut h.fragment_scroll),
            wake_in,
            messages: std::mem::take(&mut h.outbox),
            scrolls: h.take_scrolls(),
            devtools: std::mem::take(&mut h.devtools_out),
        };
        let h = &mut *h;
        h.canvas.flush(&mut h.doc);
        h.end_task();
        (std::mem::take(&mut h.doc), outcome)
    }

    /// Gives each of the context's workers a turn if one is due.
    fn pump_workers(&mut self) {
        let mut workers = std::mem::take(&mut self.host.borrow_mut().workers);
        // After load a worker computes alongside its owner, as in Chrome:
        // the page stays responsive (Taobao's slider is dragged while its
        // worker computes). During the load the owner waits for each task,
        // so a load's result does not depend on thread timing.
        let wait = self.live_clock.is_none();
        for w in &mut workers {
            w.pump(wait);
        }
        workers.retain(|w| !w.ended());
        // Pumping runs no script here, so no worker was started meanwhile.
        self.host.borrow_mut().workers = workers;
    }

    /// Delivers the messages other contexts sent this one: to the global
    /// (a worker's owner posted), to `Worker` objects, to transferred
    /// `MessagePort`s. Each is a task of its own; a handler's reply to a
    /// port in this same context is delivered in a later round.
    fn deliver_mail(&mut self) {
        let ctx = self.host.borrow().ctx;
        for _ in 0..8 {
            let mail = mail::take(ctx);
            if mail.is_empty() {
                break;
            }
            mail::trace(|| format!("ctx {ctx} handles {} mail", mail.len()));
            for m in mail {
                let hook = match m {
                    mail::Mail::FromOwner(data) => format!("__message({}, '', 'owner', 0)", js_string(&data)),
                    mail::Mail::FromWorker(id, data) => format!("__workerMessage({id}, {})", js_string(&data)),
                    mail::Mail::WorkerError(id, msg) => format!("__workerError({id}, {})", js_string(&msg)),
                    mail::Mail::Port { channel, end, data } => format!("__portMessage({channel}, {end}, {})", js_string(&data)),
                    mail::Mail::Extension(data) => {
                        self.host.borrow_mut().ext_queue.push_back(data);
                        "__extMail()".to_owned()
                    }
                    mail::Mail::Window { data, origin, target_origin, kind, id, .. } => {
                        let own = {
                            let h = self.host.borrow();
                            h.base.as_ref().filter(|_| !h.sandbox.opaque_origin).map(Url::origin)
                        };
                        let allowed = target_origin == "*"
                            || Url::parse(&target_origin).is_ok_and(|t| own.as_ref().is_some_and(|o| *o == t.origin() && o.is_tuple()));
                        if !allowed {
                            continue;
                        }
                        format!("__message({}, {}, {}, {id})", js_string(&data), js_string(&origin), js_string(&kind))
                    }
                };
                self.eval_hook(&hook);
            }
        }
    }

    /// Runs the scripts inserted after load whose fetch has finished, in
    /// the order they arrived (they are async scripts).
    /// Settles the `import()` calls made so far (their fetches' tasks).
    fn run_imports(&mut self) {
        let deadline = self.deadline();
        for e in self.engine.run_imports(deadline) {
            self.error(e.0);
        }
        self.drain_pending();
    }

    /// Runs the inserted scripts that have arrived: each as it comes, but
    /// those with `async = false` in the order they were inserted.
    fn run_arrived_scripts(&mut self) {
        loop {
            let first_ordered = self.loading.iter().position(|l| l.ordered);
            let ready = self.loading.iter().enumerate().position(|(i, l)| l.fetch.is_finished() && (!l.ordered || first_ordered == Some(i)));
            let Some(i) = ready else { return };
            let l = self.loading.remove(i);
            if let Ok(source) = l.fetch.join() {
                self.execute(l.node, source);
                self.drain_pending();
            }
        }
    }

    /// Fires `load` in an early load, once the embedder has its images and
    /// frames and nothing else delays it (HTML §8.4): inserted scripts and
    /// stylesheets on their way.
    fn fire_due_load(&mut self) {
        if self.load_due && self.loading.is_empty() && self.eval_hook("__loadDelayed()") != HostValue::Bool(true) {
            self.load_due = false;
            self.eval_hook("__fire('load')");
        }
    }

    /// Waits for a script the parser needs now. `async` and inserted
    /// scripts that arrive meanwhile run, as in Chrome.
    fn wait_for(&mut self, fetched: Fetched, prefetched: &mut Prefetched) -> Source {
        let t = Instant::now();
        while !fetched.is_here() {
            self.run_async(prefetched);
            self.run_arrived_scripts();
            self.eval_hook(&format!("__setNow({})", self.live_now()));
            self.run_timers_until(self.live_now());
            self.progress();
            std::thread::sleep(Duration::from_millis(1));
        }
        let source = match fetched {
            Fetched::Here(s) => s,
            Fetched::Coming(h) => h.join().unwrap_or(Source::Inline(String::new())),
        };
        self.report.fetch_time += t.elapsed();
        source
    }

    /// Fires `input`'s DOM events; returns whether the default action may run.
    fn dispatch_input(&mut self, input: &UserInput) -> bool {
        // Pointer positions arrive in document coordinates; events carry
        // them relative to the viewport (`pageX` adds the scroll back).
        let (sx, sy) = self.host.borrow().viewport_scroll();
        let at = |x: f32, y: f32| {
            let (x, y) = (x - sx, y - sy);
            format!("clientX:{x},clientY:{y},screenX:{x},screenY:{y}")
        };
        let (kind, target, init) = match input {
            UserInput::Click { target, x, y } => ("click", Some(*target), format!("{{{}}}", at(*x, *y))),
            UserInput::PointerMove { target: None, .. } => ("leave", None, "{}".to_owned()),
            UserInput::PointerMove { target: Some(t), x, y, buttons, moved } => {
                (if *moved { "move" } else { "hover" }, Some(*t), format!("{{{},buttons:{buttons}}}", at(*x, *y)))
            }
            UserInput::PointerDown { target, x, y } => ("down", Some(*target), format!("{{{}}}", at(*x, *y))),
            UserInput::PointerUp { target, x, y } => ("up", Some(*target), format!("{{{}}}", at(*x, *y))),
            UserInput::WheelDone => ("wheeldone", None, "{}".to_owned()),
            UserInput::Wheel { target, x, y, dx, dy, modifiers: m } => (
                "wheel",
                Some(*target),
                format!(
                    "{{{},deltaX:{dx},deltaY:{dy},altKey:{},ctrlKey:{},metaKey:{},shiftKey:{}}}",
                    at(*x, *y),
                    m & 1 != 0,
                    m & 2 != 0,
                    m & 4 != 0,
                    m & 8 != 0
                ),
            ),
            UserInput::KeyDown(k) | UserInput::KeyUp(k) | UserInput::KeyAt { key: k, .. } => (
                match input {
                    UserInput::KeyDown(_) | UserInput::KeyAt { down: true, .. } => "keydown",
                    _ => "keyup",
                },
                match input {
                    UserInput::KeyAt { target, .. } => Some(*target),
                    _ => None,
                },
                format!(
                    "{{key:{},code:{},shiftKey:{},ctrlKey:{},altKey:{},metaKey:{}}}",
                    js_string(&k.key),
                    js_string(&k.code),
                    k.shift,
                    k.ctrl,
                    k.alt,
                    k.meta
                ),
            ),
            UserInput::Input { target, data, input_type } => (
                "input",
                Some(*target),
                format!("{{data:{},inputType:{}}}", data.as_deref().map_or_else(|| "null".to_owned(), js_string), js_string(input_type)),
            ),
            UserInput::Change { target } => ("change", Some(*target), "{}".to_owned()),
            UserInput::Focus { target } => ("focus", Some(*target), "{}".to_owned()),
            UserInput::Fragment { url } => {
                self.eval_hook(&format!("__fragment({})", js_string(url)));
                return true;
            }
            UserInput::FrameName { frame, name } => {
                self.host.borrow_mut().frame_names.insert(*frame, name.clone());
                return true;
            }
            UserInput::FrameScroll { frame, x, y } => {
                self.host.borrow_mut().frame_scrolled_by_user(*frame, *x, *y);
                return true;
            }
            UserInput::DevTools(message) => {
                self.devtools(message);
                return true;
            }
            UserInput::WindowOpened => {
                self.eval_hook("__windowOpened()");
                return true;
            }
            UserInput::FrameLoaded { target } => {
                self.eval_hook(&format!("__frameLoaded({})", target.index()));
                return true;
            }
            UserInput::WindowLoad => {
                if self.early {
                    self.load_due = true; // fired later in this task
                } else {
                    self.eval_hook("__fire('load')");
                }
                return true;
            }
            UserInput::FrameReady { target } => {
                self.eval_hook(&format!("__frameReady({})", target.index()));
                return true;
            }
            UserInput::Submit { form, submitter } => {
                let sub = submitter.map_or_else(|| "null".to_owned(), |n| n.index().to_string());
                self.eval_hook(&format!("__submit({}, {sub})", form.index()));
                return true;
            }
            UserInput::Message { data, origin, source } => {
                let src = match source {
                    MessageSource::Parent => "'parent', 0".to_owned(),
                    MessageSource::Frame(n) => format!("'frame', {}", n.index()),
                    MessageSource::Sibling(name) => format!("'sibling', {}", js_string(name)),
                };
                self.eval_hook(&format!("__message({}, {}, {src})", js_string(data), js_string(origin)));
                return true;
            }
        };
        let id = target.map_or_else(|| "null".to_owned(), |n| n.index().to_string());
        self.eval_hook(&format!("__user('{kind}', {id}, {init})")) != HostValue::Bool(false)
    }

    /// Hands the document built so far to [`ScriptOptions::progress`],
    /// during the load only and at most every [`PROGRESS_EVERY`], once the
    /// parser is done. Called between tasks, never inside one.
    ///
    /// The window shows the whole document parsed without scripts first;
    /// a snapshot from mid-parse (the parser waiting at a script in the
    /// head) would take that away and show a blank page until the load
    /// finished.
    fn progress(&mut self) {
        let Some(Progress(f)) = self.opts.progress.clone() else { return };
        if self.handed_over
            || self.parsing
            || self.host.borrow().parser.as_ref().is_some_and(chrominos_html::IncrementalParser::has_start_tags_left)
            || self.last_progress.is_some_and(|t| t.elapsed() < PROGRESS_EVERY)
        {
            return;
        }
        let snapshot = {
            let mut h = self.host.borrow_mut();
            let h = &mut *h;
            h.canvas.flush(&mut h.doc);
            h.doc.clone()
        };
        f(snapshot);
        self.last_progress = Some(Instant::now());
    }

    /// Script execution time used so far.
    fn used(&self) -> Duration {
        self.report.eval_time + self.report.event_time
    }

    fn out_of_time(&mut self) -> bool {
        let out = self.used() >= self.opts.page_budget;
        if out && !self.report.budget_exhausted {
            self.report.budget_exhausted = true;
            self.error("page script budget exhausted; remaining scripts skipped".to_owned());
        }
        out
    }

    fn deadline(&self) -> Instant {
        Instant::now() + self.opts.script_budget.min(self.opts.page_budget.saturating_sub(self.used()))
    }

    /// A DevTools protocol message. The console's input (Runtime.evaluate)
    /// runs as a global script, as Chrome's REPL mode runs it, so its
    /// declarations stay for later input; the agent in the prelude
    /// describes the result and answers everything else.
    fn devtools(&mut self, message: &str) {
        let m: serde_json::Value = serde_json::from_str(message).unwrap_or_default();
        let p = &m["params"];
        let evaluate = m["method"] == "Runtime.evaluate" && p["throwOnSideEffect"] != true;
        if !evaluate {
            self.eval_hook(&format!("__devtools({})", js_string(message)));
            return;
        }
        self.eval_hook(&format!("__devtoolsBefore({})", js_string(&p.to_string())));
        let expression = p["expression"].as_str().unwrap_or_default();
        let slot = "__chrominosDevtoolsResult";
        let n = self.host.borrow().devtools_out.len() + 1;
        let mut threw = match self.engine.eval_keep(expression, &format!("VM{n}"), self.deadline(), slot) {
            Ok(threw) => threw,
            Err(e) => {
                self.error(e.0);
                true
            }
        };
        // REPL mode lets console input declare a `let` or `const` again
        // (V8's REPL scripts): the declaration is an assignment then.
        if threw && p["replMode"] == true && self.eval_hook(&format!("String({slot})")).as_str().contains("has already been declared") {
            let again = redeclared(expression);
            threw = self.engine.eval_keep(&again, &format!("VM{n}"), self.deadline(), slot).unwrap_or(true);
        }
        self.jobs();
        self.eval_hook(&format!("__devtoolsEvaluated({}, {}, {threw})", js_string(message), js_string(slot)));
    }

    /// Runs the content scripts due at `at` in their extensions' isolated
    /// worlds.
    fn inject(&mut self, injections: &[extension_api::Injection], at: extensions::RunAt) {
        let due: Vec<serde_json::Value> =
            injections.iter().filter(|i| i.run_at == at).map(|i| serde_json::json!({"ext": i.ext, "js": i.js})).collect();
        if !due.is_empty() {
            self.host.borrow_mut().ext_queue.push_back(serde_json::json!({"t": "inject", "scripts": due}).to_string());
            self.eval_hook("__extMail()");
            self.drain_pending();
        }
    }

    fn error(&mut self, msg: String) {
        // An extension's worker or page: its card lists the error.
        if let Some(id) = extension_api::owner(self.host.borrow().ctx) {
            extension_api::record_error(&id, &format!("Uncaught {msg}"));
        }
        self.host.borrow_mut().log_entry("error", &format!("Uncaught {msg}"));
        self.host.borrow_mut().log(format!("Uncaught {msg}"));
        self.report.errors.push(msg);
    }

    fn jobs(&mut self) {
        let deadline = self.deadline();
        for e in self.engine.run_jobs(deadline) {
            self.error(e.0);
        }
    }

    /// Parses the document from its source, running each script as the
    /// parser reaches it (ADR-0067): parser-blocking ones at once, with the
    /// insertion point after them; `defer` ones after parsing; `async`
    /// ones when the parser next waits for the network.
    fn parse_document(&mut self, prefetched: &mut Prefetched) {
        self.host.borrow_mut().parser_driven = true;
        loop {
            let (pause, mark) = {
                let mut h = self.host.borrow_mut();
                let h = &mut *h;
                let mark = h.doc.len();
                let pause = match h.parser.as_mut() {
                    Some(p) => p.pump(&mut h.doc, false),
                    None => chrominos_html::Pause::End,
                };
                (pause, mark)
            };
            self.report_parser_insertions(mark);
            let chrominos_html::Pause::Script(n) = pause else { break };
            {
                // Where its text is in the document: its errors' and
                // stacks' lines and columns are the document's.
                let mut h = self.host.borrow_mut();
                h.started.insert(n);
                let text = h.doc.text_content(n);
                if let Some(at) = h.parser.as_ref().and_then(|p| p.script_position(&text)) {
                    h.script_positions.insert(n, at);
                }
            }
            let (classic, deferred, async_) = {
                let h = self.host.borrow();
                let async_ = h.doc.node(n).as_element().is_some_and(|e| e.attr("async").is_some());
                (is_runnable_script(&h.doc, n), is_deferred(&h.doc, n), async_)
            };
            if !classic || self.out_of_time() {
                continue;
            }
            if script_kind(&self.host.borrow().doc, n) == ScriptKind::ImportMap {
                self.execute(n, Source::Module);
                continue;
            }
            if deferred {
                let mut h = self.host.borrow_mut();
                if async_ {
                    h.parser_async.push(n)
                } else {
                    h.parser_deferred.push(n)
                }
                continue;
            }
            let mut waited = self.run_parser_blocking(n, prefetched);
            // External scripts `document.write` added block the parser too.
            loop {
                let pending = self.host.borrow_mut().parser_pending.take();
                let Some(p) = pending else { break };
                self.run_parser_blocking(p, prefetched);
                waited = true;
            }
            if waited || self.early {
                self.run_async(prefetched);
                self.run_arrived_scripts();
            }
            self.progress();
        }
        self.host.borrow_mut().parser_driven = false;
        self.eval_hook("__fire('interactive')");
        let deferred = std::mem::take(&mut self.host.borrow_mut().parser_deferred);
        for n in deferred {
            if self.out_of_time() {
                break;
            }
            let source = self.parser_source(n, prefetched);
            self.execute(n, source);
            self.drain_pending();
            self.progress();
        }
    }

    /// Reports the nodes the parser created from arena index `mark` on to
    /// the MutationObservers, then performs a microtask checkpoint, as the
    /// parser does before it runs a script (HTML §13.2.6.4.4 "an end tag
    /// whose tag name is script"): Facebook's bootstrap watches `<html>`
    /// this way to hear of each async script's `load`.
    fn report_parser_insertions(&mut self, mark: usize) {
        let flat = {
            let h = self.host.borrow();
            if !h.mo_watch {
                return;
            }
            let mut flat = Vec::new();
            for i in mark..h.doc.len() {
                let Some(n) = h.doc.node_id(i) else { continue };
                let Some(parent) = h.doc.node(n).parent() else { continue };
                if h.doc.is_connected(n) {
                    flat.push((parent.index(), i));
                }
            }
            flat
        };
        if flat.is_empty() {
            return;
        }
        let list = flat.iter().map(|(p, c)| format!("{p},{c}")).collect::<Vec<_>>().join(",");
        self.eval_hook(&format!("__parserAdded([{list}])"));
        self.jobs();
    }

    /// Runs a script the parser stopped at, with the insertion point just
    /// after it; whether it was external (the parser waited for it).
    fn run_parser_blocking(&mut self, n: NodeId, prefetched: &mut Prefetched) -> bool {
        let source = self.parser_source(n, prefetched);
        let external = matches!(source, Source::External(..) | Source::BadSrc);
        if let Some(p) = self.host.borrow_mut().parser.as_mut() {
            p.push_insertion_point();
        }
        self.execute(n, source);
        self.drain_pending();
        if let Some(p) = self.host.borrow_mut().parser.as_mut() {
            p.pop_insertion_point();
        }
        external
    }

    /// Runs the `async` scripts the parser has reached.
    fn run_async(&mut self, prefetched: &mut Prefetched) {
        let ready = std::mem::take(&mut self.host.borrow_mut().parser_async);
        for n in ready {
            if self.out_of_time() {
                break;
            }
            if self.early && !self.async_is_here(n, prefetched) {
                self.host.borrow_mut().parser_async.push(n);
                continue;
            }
            let source = self.parser_source(n, prefetched);
            self.execute(n, source);
            self.drain_pending();
        }
    }

    /// Whether the `async` script `n` can run without waiting for it.
    fn async_is_here(&self, n: NodeId, prefetched: &Prefetched) -> bool {
        let h = self.host.borrow();
        match script_source(&h.doc, n, h.base.as_ref()) {
            Some(Ok(url)) if script_kind(&h.doc, n) == ScriptKind::Classic => {
                prefetched.get(url.as_str()).and_then(std::collections::VecDeque::front).is_some_and(Fetched::is_here)
            }
            _ => true,
        }
    }

    /// Leaves the parser's `async` scripts still on their way to run when
    /// they arrive, while the page is in use.
    fn release_async(&mut self, prefetched: &mut Prefetched) {
        let coming = std::mem::take(&mut self.host.borrow_mut().parser_async);
        for n in coming {
            let url = {
                let h = self.host.borrow();
                script_source(&h.doc, n, h.base.as_ref())
            };
            let Some(Ok(url)) = url else { continue };
            let fetch = match prefetched.get_mut(url.as_str()).and_then(std::collections::VecDeque::pop_front) {
                Some(Fetched::Coming(h)) => h,
                Some(Fetched::Here(s)) => std::thread::spawn(move || s),
                None => fetch_external(url),
            };
            self.loading.push(LoadingScript { node: n, fetch, ordered: false });
        }
    }

    /// The source of a script the parser made: fetched up front if the
    /// first parse found it, else now (`document.write` added it).
    fn parser_source(&mut self, n: NodeId, prefetched: &mut Prefetched) -> Source {
        let found = {
            let h = self.host.borrow();
            if matches!(script_kind(&h.doc, n), ScriptKind::Module | ScriptKind::ImportMap) {
                return Source::Module;
            }
            script_source(&h.doc, n, h.base.as_ref()).ok_or_else(|| h.doc.text_content(n))
        };
        match found {
            Err(text) => Source::Inline(text),
            Ok(Err(())) => Source::BadSrc,
            Ok(Ok(url)) => {
                let fetched = prefetched.get_mut(url.as_str()).and_then(std::collections::VecDeque::pop_front);
                let fetched = fetched.unwrap_or_else(|| Fetched::Coming(fetch_external(url)));
                self.wait_for(fetched, prefetched)
            }
        }
    }

    /// Runs one script element's source.
    fn execute(&mut self, n: NodeId, source: Source) {
        if self.early && !self.handed_over {
            self.eval_hook(&format!("__setNow({})", self.live_now()));
        }
        let kind = script_kind(&self.host.borrow().doc, n);
        if kind == ScriptKind::ImportMap {
            self.register_import_map(n);
            return;
        }
        if kind == ScriptKind::Module || matches!(source, Source::Module) {
            self.run_module(n);
            return;
        }
        if matches!(source, Source::BadSrc) {
            self.eval_hook(&format!("__scriptDone({}, false)", n.index()));
            return;
        }
        let inline = matches!(source, Source::Inline(_));
        let (name, text) = match source {
            Source::BadSrc | Source::Module => unreachable!("handled above"),
            Source::Inline(t) => (self.host.borrow().base.as_ref().map_or_else(|| "inline".to_owned(), ToString::to_string), Ok(t)),
            Source::External(url, r) => (url.to_string(), r),
        };
        let (line, column) = if inline { self.host.borrow().script_positions.get(&n).copied().unwrap_or((0, 0)) } else { (0, 0) };
        let external = text.is_ok() && self.host.borrow().doc.node(n).as_element().is_some_and(|e| e.attr("src").is_some());
        if external {
            self.host.borrow_mut().ignore_destructive_writes += 1;
        }
        let ok = match text {
            Ok(text) => {
                self.host.borrow_mut().current_script = Some(n);
                let deadline = self.deadline();
                let t = Instant::now();
                let w0 = self.net_wait.get();
                let r = self.engine.eval_script(&text, &name, line, column, deadline);
                self.report.scripts_run += 1;
                match r {
                    Err(e) => {
                        let line = syntax_error_line(&e.0, &text);
                        self.error(e.0 + &line);
                    }
                    // Reported to the page (and logged) as uncaught.
                    Ok(Some(e)) => {
                        if let Some(id) = extension_api::owner(self.host.borrow().ctx) {
                            extension_api::record_error(&id, &format!("Uncaught {}", e.0));
                        }
                        self.host.borrow_mut().log_entry("error", &format!("Uncaught {}", e.0));
                        self.report.errors.push(e.0);
                    }
                    Ok(None) => {}
                }
                // HTML §8.1.4.4 "clean up after running script": the
                // microtask checkpoint runs before "execute the script
                // element" restores `currentScript`, so promise jobs the
                // script queued still see it (Next.js reads it there).
                self.jobs();
                self.host.borrow_mut().current_script = None;
                let took = t.elapsed().saturating_sub(self.net_wait.get() - w0);
                self.report.eval_time += took;
                let slowest = &mut self.report.slowest;
                slowest.push((name.clone(), took));
                slowest.sort_by_key(|s| std::cmp::Reverse(s.1));
                slowest.truncate(5);
                true
            }
            Err(e) => {
                self.error(format!("failed to load {name}: {e}"));
                false
            }
        };
        if external {
            self.host.borrow_mut().ignore_destructive_writes -= 1;
        }
        let is_external = self.host.borrow().doc.node(n).as_element().is_some_and(|e| e.attr("src").is_some());
        if is_external {
            self.eval_hook(&format!("__scriptDone({}, {ok})", n.index()));
        }
    }

    /// Adds an `<script type=importmap>`'s map to the document's (HTML
    /// §8.1.5.3 "register an import map"); one with a `src` gets `error`,
    /// as in Chrome, which has no external import maps.
    fn register_import_map(&mut self, n: NodeId) {
        let (external, text, base) = {
            let h = self.host.borrow();
            let external = h.doc.node(n).as_element().is_some_and(|e| e.attr("src").is_some());
            (external, h.doc.text_content(n), modules::document_base(&h))
        };
        if external {
            self.eval_hook(&format!("__scriptDone({}, false)", n.index()));
            return;
        }
        let Some(base) = base else { return };
        let registered = self.host.borrow_mut().import_map.register(&text, &base);
        if let Err(e) = registered {
            self.eval_hook(&format!("__reportErrorText({})", serde_json::Value::String(e)));
        }
    }

    /// Runs a module script (HTML §8.1.4.2 "run a module script"): its
    /// graph is fetched and linked, then evaluated; a rejection of the
    /// evaluation (a parse, resolution or link error, or what it threw) is
    /// reported as an uncaught error. A graph that could not be fetched
    /// fires `error` at the element instead; an external module script
    /// that ran fires `load`. `document.currentScript` stays null.
    fn run_module(&mut self, n: NodeId) {
        let (src, text, base) = {
            let h = self.host.borrow();
            (script_source(&h.doc, n, h.base.as_ref()), h.doc.text_content(n), modules::document_base(&h))
        };
        let (url, text) = match src {
            Some(Err(())) => {
                self.eval_hook(&format!("__scriptDone({}, false)", n.index()));
                return;
            }
            Some(Ok(url)) => (url.to_string(), None),
            None => (base.map_or_else(|| "about:blank".to_owned(), String::from), Some(text)),
        };
        self.run_module_at(Some(n), url, text);
    }

    /// Runs the module script at `url` (the source `text` for an inline
    /// one, which is not in the module map), for script element `n` or,
    /// with none, as a module worker's script.
    fn run_module_at(&mut self, n: Option<NodeId>, url: String, text: Option<String>) {
        let external = text.is_none();
        self.host.borrow_mut().current_script = None;
        let deadline = self.deadline();
        let t = Instant::now();
        let w0 = self.net_wait.get();
        let r = self.engine.eval_module(text.as_deref(), &url, deadline, "__chrominosModule");
        self.report.scripts_run += 1;
        let ok = match r {
            Ok(()) => {
                self.eval_hook("__moduleRan()");
                true
            }
            // A worker that cannot load its script says so to its owner.
            Err(engine::ModuleFailure::Fetch(message)) => {
                self.error(if n.is_some() { message } else { format!("failed to load {url}: {message}") });
                false
            }
            Err(engine::ModuleFailure::Fatal(e)) => {
                self.error(e.0);
                true
            }
        };
        self.jobs();
        let took = t.elapsed().saturating_sub(self.net_wait.get() - w0);
        self.report.eval_time += took;
        let slowest = &mut self.report.slowest;
        slowest.push((url, took));
        slowest.sort_by_key(|s| std::cmp::Reverse(s.1));
        slowest.truncate(5);
        if let Some(n) = n.filter(|_| external || !ok) {
            self.eval_hook(&format!("__scriptDone({}, {ok})", n.index()));
        }
    }

    /// Runs scripts inserted by script, until none are left. Each batch
    /// of queued scripts is fetched concurrently, then run in insertion
    /// order (they are async scripts, so any order is conforming).
    fn drain_pending(&mut self) {
        self.report.scripts_run += std::mem::take(&mut self.host.borrow_mut().inline_run);
        loop {
            if self.out_of_time() {
                return;
            }
            let batch: Vec<NodeId> = {
                let mut h = self.host.borrow_mut();
                // Inline scripts the prelude did not get to run (none, in
                // practice) are not lost.
                let mut all = std::mem::take(&mut h.inline_ready);
                all.append(&mut h.pending);
                let mut batch: Vec<NodeId> = all.into_iter().filter(|&n| is_runnable_script(&h.doc, n)).collect();
                // Inline module scripts have nothing to fetch: they run
                // before the external scripts inserted with them.
                batch.sort_by_key(|&n| h.doc.node(n).as_element().is_some_and(|e| e.attr("src").is_some()));
                batch
            };
            if batch.is_empty() {
                return;
            }
            if self.live_clock.is_some() {
                // After load (in an early load, always), an inserted
                // script's fetch never holds up the task: it runs once it has arrived (a later poll).
                for n in batch {
                    let (found, kind) = {
                        let h = self.host.borrow();
                        (script_source(&h.doc, n, h.base.as_ref()), script_kind(&h.doc, n))
                    };
                    if kind != ScriptKind::Classic {
                        self.execute(n, Source::Module);
                        continue;
                    }
                    match found {
                        Some(Err(())) => self.execute(n, Source::BadSrc),
                        Some(Ok(url)) => {
                            let ordered = self.host.borrow().ordered_scripts.contains(&n);
                            self.loading.push(LoadingScript { node: n, fetch: fetch_external(url), ordered });
                        }
                        None => {
                            let text = self.host.borrow().doc.text_content(n);
                            self.execute(n, Source::Inline(text));
                        }
                    }
                }
                continue;
            }
            // The page as built so far, before waiting for the network.
            self.progress();
            let t = Instant::now();
            let sources = {
                let h = self.host.borrow();
                fetch_all(&h.doc, &batch, h.base.as_ref())
            };
            self.report.fetch_time += t.elapsed();
            for (n, source) in batch.into_iter().zip(sources) {
                if self.out_of_time() {
                    return;
                }
                self.execute(n, source);
            }
        }
    }

    /// Evaluates a prelude hook, then microtasks and inserted scripts.
    /// Evaluates `code` outside the page budget and logs its value.
    fn probe(&mut self, code: &str) {
        let line = match self.engine.eval(code, "chrominos:probe", Instant::now() + self.opts.script_budget) {
            Ok(v) => format!("probe: {}", v.as_str()),
            Err(e) => format!("probe failed: {}", e.0),
        };
        self.host.borrow_mut().log(line);
    }

    fn eval_hook(&mut self, code: &str) -> HostValue {
        if self.out_of_time() {
            return HostValue::Undefined;
        }
        let deadline = self.deadline();
        let t = Instant::now();
        let w0 = self.net_wait.get();
        let r = match self.engine.eval_hook(code, deadline) {
            Ok(v) => v,
            Err(e) => {
                self.error(e.0);
                HostValue::Undefined
            }
        };
        self.jobs();
        self.report.event_time += t.elapsed().saturating_sub(self.net_wait.get() - w0);
        self.drain_pending();
        r
    }

    fn run_timers(&mut self) {
        self.run_timers_until(self.opts.virtual_time_ms);
    }

    /// Runs timers due by virtual time `limit` (ms).
    /// During the load, virtual time does not pass while requests are in
    /// flight (as under Chrome's `--virtual-time-budget`): before a timer
    /// that would advance it, wait until some response has arrived. Other
    /// work due now is never held up. Requests slower than
    /// [`NETWORK_HOLD`] (telemetry, ads) are not waited for, and total
    /// waiting is capped ([`LOAD_NETWORK_WAIT`]): those responses are
    /// delivered after load, while the page is already shown.
    ///
    /// Workers count as work in flight too: they run on the wall clock, so
    /// a page's timeout for a worker's answer (reCAPTCHA's RPCs) must not
    /// expire on virtual time before the worker has had the chance to
    /// reply. While a worker is booting or has messages to handle, virtual
    /// time waits and the worker runs; its answers are delivered at once.
    ///
    /// Returns whether it stopped because messages arrived for this
    /// context (to deliver, and then wait again).
    fn await_network(&mut self, limit: f64) -> bool {
        if self.live_clock.is_some() || self.load_net_waited >= LOAD_NETWORK_WAIT {
            return false;
        }
        let num = |v: HostValue| if let HostValue::Number(n) = v { Some(n) } else { None };
        let next = num(self.eval_hook("__nextDue()"));
        let now = num(self.eval_hook("__vnow()")).unwrap_or(0.0);
        if next.is_none_or(|d| d <= now || d > limit) {
            return false; // work is due now, or none is left within the budget
        }
        self.progress();
        let t = Instant::now();
        let ctx = self.host.borrow().ctx;
        let mut arrived = false;
        while self.load_net_waited + t.elapsed() < LOAD_NETWORK_WAIT {
            self.pump_workers();
            if mail::has_mail(ctx) {
                arrived = true; // an answer to deliver before time moves on
                break;
            }
            let workers_busy = self.host.borrow().workers.iter().any(worker::WorkerHandle::busy);
            if !workers_busy && !self.host.borrow().net_worth_waiting(NETWORK_HOLD) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        self.load_net_waited += t.elapsed();
        arrived
    }

    /// The resize and scroll steps of "update the rendering" (HTML
    /// §8.1.7.3): `resize` and `scroll` events for what the embedder
    /// changed since the last task (a resized window, a scroll).
    fn viewport_steps(&mut self) {
        let frames = self.host.borrow_mut().take_frame_scroll_events();
        if !frames.is_empty() {
            let ids = frames.iter().map(|n| n.index().to_string()).collect::<Vec<_>>().join(",");
            self.eval_hook(&format!("__framesScrolled([{ids}])"));
        }
        let Some((resized, scrolled, elements)) = self.host.borrow_mut().viewport_changes() else { return };
        let ids = elements.iter().map(|n| n.index().to_string()).collect::<Vec<_>>().join(",");
        self.eval_hook(&format!("__viewportSteps({resized}, {scrolled}, [{ids}])"));
    }

    /// The part of "update the rendering" scripts can observe: styles are
    /// brought up to date if the page transitions anything, and the
    /// transitions that started get their events and timers.
    fn update_transitions(&mut self) {
        let due = if self.live_clock.is_some() { None } else { Some(self.eval_hook("__nextDue()").as_number().unwrap_or(f64::INFINITY)) };
        if self.host.borrow_mut().check_transitions(due) {
            self.eval_hook("__transitions()");
        }
    }

    /// Live: when the next task is an ordinary timer due within
    /// [`WAIT_IN_PLACE`] and the slice has room, waits for it here
    /// (true) rather than handing the document back: a round trip to the
    /// window costs a layout of the whole page, and a chain of short
    /// timers paid one per timer. Not when an animation frame is due
    /// first (a render comes before it); mail arriving ends the wait.
    /// Responses are polled by a timer of their own, so arrive meanwhile.
    fn wait_for_next_timer(&mut self, started: Instant) -> bool {
        let HostValue::Number(due) = self.eval_hook("__nextDue(true)") else { return false };
        let gap = due - self.live_now();
        let gap = Duration::from_secs_f64((gap / 1000.0).max(0.0));
        if gap > WAIT_IN_PLACE || started.elapsed() + gap >= LIVE_TIMER_SLICE {
            return false;
        }
        let ctx = self.host.borrow().ctx;
        let end = Instant::now() + gap;
        while Instant::now() < end {
            if mail::has_mail(ctx) {
                return true;
            }
            std::thread::sleep((end - Instant::now()).min(Duration::from_millis(1)));
        }
        true
    }

    /// Before the window's `load`: while stylesheets a script inserted
    /// (and the sheets they import) are still loading, the event waits
    /// (HTML §4.2.4 "delay the load event"), and the event loop runs
    /// meanwhile: virtual time follows the wall clock, so the timers
    /// that come due while the sheets load run before `load`, as in
    /// Chrome. The wait shares the load's network cap
    /// ([`LOAD_NETWORK_WAIT`]); what is left then is taken at `load`.
    fn await_delaying_sheets(&mut self) {
        if self.live_clock.is_some() || self.eval_hook("__loadDelayed()") != HostValue::Bool(true) {
            return;
        }
        let num = |v: HostValue| if let HostValue::Number(n) = v { Some(n) } else { None };
        let v0 = num(self.eval_hook("__vnow()")).unwrap_or(0.0);
        let t = Instant::now();
        while self.load_net_waited + t.elapsed() < LOAD_NETWORK_WAIT && !self.out_of_time() {
            let now = v0 + t.elapsed().as_secs_f64() * 1000.0;
            self.eval_hook(&format!("__setNow({now})"));
            self.pump_workers();
            self.deliver_mail();
            self.run_imports();
            while self.report.timers_run < self.opts.max_timer_runs
                && !self.out_of_time()
                && self.eval_hook(&format!("__runNextTimer({now})")) == HostValue::Bool(true)
            {
                self.report.timers_run += 1;
            }
            if self.eval_hook("__loadDelayed()") != HostValue::Bool(true) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        self.load_net_waited += t.elapsed();
    }

    fn run_timers_until(&mut self, limit: f64) {
        let started = Instant::now();
        while self.report.timers_run < self.opts.max_timer_runs && !self.out_of_time() {
            // Live: due timers left now still are on the next poll.
            if self.live_clock.is_some() && started.elapsed() >= LIVE_TIMER_SLICE {
                return;
            }
            // The clock moves while scripts run: what they made due
            // meanwhile is due now, not at the next poll.
            let limit = if self.live_clock.is_some() { limit.max(self.live_now()) } else { limit };
            // Messages from workers and other contexts are tasks too; one
            // that arrived while waiting is handled (and may start another
            // exchange) before virtual time moves on.
            self.pump_workers();
            self.deliver_mail();
            if self.await_network(limit) {
                continue;
            }
            self.update_transitions();
            self.run_imports();
            let ran = self.eval_hook(&format!("__runNextTimer({limit})"));
            if ran != HostValue::Bool(true) {
                if self.live_clock.is_some() && self.wait_for_next_timer(started) {
                    continue;
                }
                return;
            }
            self.report.timers_run += 1;
        }
    }
}

/// Console input with its top-level `let` and `const` declarations turned
/// into assignments, for REPL mode's redeclaration (ADR-0041). Only
/// declarations that start a line or follow a `;` are changed.
fn redeclared(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut at_start = true;
    let mut rest = source;
    while !rest.is_empty() {
        let trimmed = rest.trim_start_matches([' ', '\t']);
        out.push_str(&rest[..rest.len() - trimmed.len()]);
        rest = trimmed;
        if at_start {
            for kw in ["let ", "const "] {
                if let Some(r) = rest.strip_prefix(kw) {
                    rest = r;
                    break;
                }
            }
        }
        let Some(c) = rest.chars().next() else { break };
        out.push(c);
        rest = &rest[c.len_utf8()..];
        at_start = c == ';' || c == '\n';
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(html: &str) -> (Document, ScriptReport) {
        let mut doc = chrominos_html::parse_with_scripting(html, true);
        let report = run_scripts(&mut doc, None, &ScriptOptions::default());
        (doc, report)
    }

    fn body_html(doc: &Document) -> String {
        let mut h = Host::new(doc.clone(), None, (800.0, 600.0), false);
        let body = doc.body().unwrap();
        h.call("innerHTML", &[HostValue::Number(body.index() as f64)]).as_str().into_owned()
    }

    #[test]
    fn intl_loads_on_first_use_and_keeps_page_overrides() {
        // Chrome's answers: Intl and the locale methods are non-enumerable;
        // a method replaced before Intl loads stays replaced; the host
        // function stays hidden.
        let (doc, r) = run("<body><p id=o></p><script>\
            Number.prototype.toLocaleString = function () { return 'mine'; };\
            const out = [Object.keys(window).includes('Intl'), (5).toLocaleString(), typeof Intl, \
              new Intl.NumberFormat('en-US', { style: 'percent' }).format(0.25), (5).toLocaleString(), \
              new Date(0).toLocaleDateString('en-US', { timeZone: 'UTC' }), 'a'.localeCompare('B'), typeof __host, typeof __intlHost];\
            document.getElementById('o').textContent = out.join('|');</script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(
            body_html(&doc).contains("<p id=\"o\">false|mine|object|25%|mine|1/1/1970|-1|undefined|undefined</p>"),
            "{}",
            body_html(&doc)
        );
    }

    #[test]
    fn scheduler_report_error_and_window_event_behave_as_in_chrome() {
        // Recorded from Chrome 158: scheduler.postTask order against a timer
        // and yield(); reportError() fires a cancelable ErrorEvent and
        // window.onerror gets (message, source, line, col, error);
        // window.event is set only during dispatch.
        let (doc, r) = run("<body><p id=o></p><script>\
            const order = [];\
            scheduler.postTask(() => order.push('bg'), { priority: 'background' });\
            scheduler.postTask(() => order.push('uv'), { priority: 'user-visible' });\
            scheduler.postTask(() => order.push('ub'), { priority: 'user-blocking' });\
            scheduler.postTask(() => order.push('d'), { delay: 20 });\
            setTimeout(() => order.push('t0'));\
            scheduler.yield().then(() => order.push('y'));\
            scheduler.postTask(() => 42).then((v) => order.push('v' + v));\
            const ac = new AbortController();\
            scheduler.postTask(() => order.push('aborted!'), { signal: ac.signal }).catch((e) => order.push('abort:' + e.name));\
            ac.abort();\
            const rep = [];\
            addEventListener('error', (e) => { rep.push(e.message + '/' + e.cancelable); e.preventDefault(); });\
            reportError(new Error('boom'));\
            onerror = (msg, src, line, col, err) => { rep.push('onerror ' + msg + ' ' + (err && err.message)); return true; };\
            document.body.addEventListener('click', () => { rep.push('event ' + window.event.type); throw new TypeError('in listener'); });\
            document.body.click();\
            rep.push('after ' + window.event);\
            setTimeout(() => { document.getElementById('o').textContent = order.join() + ' | ' + rep.join(); }, 100);\
            </script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let html = body_html(&doc);
        assert!(html.contains("abort:AbortError,ub,y,uv,t0,v42,bg,d | "), "{html}");
        assert!(html.contains("Uncaught Error: boom/true,event click,Uncaught TypeError: in listener/true,onerror Uncaught TypeError: in listener in listener,after undefined"), "{html}");
        assert!(!r.console.iter().any(|l| l.contains("in listener")), "cancelled errors are not logged: {:?}", r.console);
    }

    #[test]
    fn scripts_mutate_the_dom_in_order() {
        let (doc, r) = run("<body><div id=a class=x>old</div>\
            <script>var log = []; const a = document.getElementById('a'); a.textContent = 'one'; log.push(1);</script>\
            <script>a.classList.add('y'); a.classList.toggle('x'); a.style.color = 'red'; a.style.marginTop = '4px';\
              const p = document.createElement('p'); p.appendChild(document.createTextNode('two')); document.body.insertBefore(p, a);\
              a.setAttribute('data-n', document.querySelectorAll('div, p').length); log.push(2);</script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(r.scripts_run, 2);
        let html = body_html(&doc);
        assert!(
            html.starts_with("<p>two</p><div id=\"a\" class=\"y\" style=\"color: red; margin-top: 4px;\" data-n=\"2\">one</div>"),
            "{html}"
        );
    }

    #[test]
    fn errors_are_contained() {
        let (doc, r) = run("<body><script>undefinedFn()</script><script>document.body.append('ok')</script>");
        assert_eq!(r.errors.len(), 1);
        assert!(r.errors[0].starts_with("ReferenceError: undefinedFn is not defined"), "{:?}", r.errors);
        assert!(body_html(&doc).ends_with("ok"));
    }

    #[test]
    fn events_and_timers_run_on_virtual_time() {
        let (doc, r) = run("<body><script>\
            const out = []; const say = (s) => document.body.append(s + ';');\
            document.addEventListener('DOMContentLoaded', () => say('dcl:' + document.readyState));\
            window.addEventListener('load', () => say('load'));\
            setTimeout(() => say('t100'), 100); setTimeout(() => say('t0'), 0);\
            let n = 0; const iv = setInterval(() => { if (++n === 3) { clearInterval(iv); say('iv3'); } }, 500);\
            setTimeout(() => say('too-late'), 5000);\
            Promise.resolve().then(() => say('micro'));\
            </script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(body_html(&doc).ends_with("micro;dcl:interactive;load;t0;t100;iv3;"), "{}", body_html(&doc));
    }

    #[test]
    fn inserted_scripts_and_inner_html() {
        let (doc, r) = run("<body><div id=d></div><script>\
            const s = document.createElement('script'); s.textContent = \"document.body.append('dyn')\"; document.body.appendChild(s);\
            document.getElementById('d').innerHTML = '<b class=k>bold</b><script>document.body.append(\"never\")<\\/script>';\
            document.body.append(document.querySelector('#d .k').textContent);\
            </script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(r.scripts_run, 2);
        let text = doc.text_content(doc.body().unwrap());
        // The inserted script ran inside `appendChild`, before the rest.
        assert!(text.ends_with("dynbold"), "{text}");
        assert!(!text.ends_with("never"));
    }

    #[test]
    fn hostile_scripts_are_bounded() {
        let mut doc = chrominos_html::parse_with_scripting(
            "<body><script>while(true){}</script><script>document.body.append('after')</script>",
            true,
        );
        let opts = ScriptOptions { script_budget: Duration::from_millis(100), ..ScriptOptions::default() };
        let t = Instant::now();
        let r = run_scripts(&mut doc, None, &opts);
        assert!(t.elapsed() < Duration::from_secs(3));
        assert!(r.errors[0].contains("interrupted"), "{:?}", r.errors);
        assert!(doc.text_content(doc.body().unwrap()).ends_with("after"));
        // A host call past the deadline throws, uncatchably: the page's
        // `catch` never runs and the next script still does.
        let mut doc = chrominos_html::parse_with_scripting(
            "<body><script>for (;;) { try { document.title = 'x'; } catch (e) { window.caught = true; } }</script>\
             <script>document.body.append(String(window.caught))</script>",
            true,
        );
        let t = Instant::now();
        let r = run_scripts(&mut doc, None, &opts);
        assert!(t.elapsed() < Duration::from_secs(3));
        assert!(r.errors[0].contains("interrupted"), "{:?}", r.errors);
        assert!(doc.text_content(doc.body().unwrap()).ends_with("undefined"), "{:?}", r.errors);
        // Zero-delay timer loops stop at the run cap or the virtual clock.
        let mut doc = chrominos_html::parse_with_scripting("<body><script>(function f(){ setTimeout(f, 0) })()</script>", true);
        let r = run_scripts(&mut doc, None, &ScriptOptions::default());
        assert!(r.timers_run > 0 && r.timers_run <= 5000);
    }

    #[test]
    fn platform_objects_pages_feature_detect() {
        let (doc, r) = run("<body><script>document.body.append([\
            'onsubmit' in window, 'onclick' in document.body, document.body.onclick, document.location === location,\
            typeof document.fonts.load, new Image(3).getAttribute('width'),\
            JSON.stringify(structuredClone({a: [1, {b: 2}], d: new Map([[1, 2]]).size}))].join('|'));\
            document.body.onclick = () => document.body.append('|clicked'); document.body.click();</script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let t = doc.text_content(doc.body().unwrap());
        assert!(t.ends_with("true|true||true|function|3|{\"a\":[1,{\"b\":2}],\"d\":1}|clicked"), "{t}");
    }

    #[test]
    fn modules_run_and_data_blocks_and_nomodule_fallbacks_do_not() {
        let (doc, r) = run("<body><script type=module>document.body.append('m' + (this === undefined))</script>\
            <script type=application/json>{\"a\":1}</script><script nomodule>document.body.append('fallback')</script>\
            <script language=vbscript>document.body.append('vb')</script><script>document.body.append('c')</script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(r.scripts_run, 2);
        // The module script runs after parsing, as a deferred one does.
        assert!(doc.text_content(doc.body().unwrap()).ends_with("')cmtrue"));
    }

    #[test]
    fn window_environment() {
        let (doc, r) = run("<body><script>document.body.append([typeof window.document, self === window, globalThis === window,\
            navigator.userAgent.includes('Chrome/'), location.href, innerWidth, typeof document.currentScript.tagName].join(','))</script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(doc.text_content(doc.body().unwrap()).ends_with(")object,true,true,true,about:blank,800,string"));
    }

    /// A one-thread HTTP server answering `n` requests: `/echo` returns
    /// the method, an `x-test` header and the body; `/hex` returns the
    /// body's bytes in hex and its content type; `/bin` returns bytes that
    /// are not UTF-8, after a byte order mark; `/json` returns JSON;
    /// `/moved` redirects to `/json`; `/missing` is a 404.
    fn serve(n: usize) -> String {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(n) {
                let mut stream = stream.unwrap();
                let mut r = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let mut parts = line.split_whitespace();
                let (method, path) = (parts.next().unwrap_or("").to_owned(), parts.next().unwrap_or("").to_owned());
                let (mut len, mut xtest, mut ctype) = (0usize, String::new(), String::new());
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                    let (k, v) = h.split_once(':').unwrap_or((&h, ""));
                    match k.to_ascii_lowercase().as_str() {
                        "content-length" => len = v.trim().parse().unwrap_or(0),
                        "x-test" => xtest = v.trim().to_owned(),
                        "content-type" => ctype = v.trim().to_owned(),
                        _ => {}
                    }
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                let (status, extra, out) = match path.as_str() {
                    "/echo" => ("200 OK", "", format!("{method}|{xtest}|{}", String::from_utf8_lossy(&body))),
                    "/hex" => ("200 OK", "", format!("{}|{ctype}", body.iter().map(|b| format!("{b:02x}")).collect::<String>())),
                    "/bin" => {
                        let bytes = b"\xEF\xBB\xBF\x00\xFF\x80A";
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            bytes.len()
                        );
                        let _ = stream.write_all(bytes);
                        continue;
                    }
                    "/json" => ("200 OK", "Content-Type: application/json\r\n", "{\"n\":[1,2]}".to_owned()),
                    "/moved" => ("302 Found", "Location: /json\r\n", String::new()),
                    "/slow.js" => {
                        std::thread::sleep(Duration::from_millis(400));
                        ("200 OK", "Content-Type: text/javascript\r\n", "document.getElementById('out').textContent = 'ran';".to_owned())
                    }
                    "/slow" => {
                        std::thread::sleep(Duration::from_millis(400));
                        ("200 OK", "", "late".to_owned())
                    }
                    _ => ("404 Not Found", "", "nope".to_owned()),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\n{extra}X-Server: t\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                    out.len()
                );
            }
        });
        format!("http://{addr}/")
    }

    /// The body's text minus its `<script>` elements' source.
    fn output(doc: &Document) -> String {
        let body = doc.body().unwrap();
        doc.children(body).filter(|&c| !host::is_script(doc, c)).map(|c| doc.text_content(c)).collect()
    }

    fn run_at(html: &str, base: &str) -> (Document, ScriptReport) {
        let mut doc = chrominos_html::parse_with_scripting(html, true);
        let base = Url::parse(base).unwrap();
        let report = run_scripts(&mut doc, Some(&base), &ScriptOptions::default());
        (doc, report)
    }

    #[test]
    fn fetch_and_xhr_over_http() {
        let base = serve(6);
        let (doc, r) = run_at(
            "<body><script>\
            const out = (s) => document.body.append(s + ';');\
            fetch('/echo', { method: 'post', body: 'hi', headers: { 'X-Test': 'yes', 'User-Agent': 'dropped' } })\
              .then((r) => r.text().then((t) => out(`${r.status} ${r.ok} ${t} ${r.headers.get('x-server')}`)));\
            fetch('moved').then((r) => r.json().then((j) => out(`json ${j.n.length} ${r.redirected} ${new URL(r.url).pathname}`)));\
            fetch('/missing').then((r) => out(`missing ${r.status} ${r.ok}`));\
            const x = new XMLHttpRequest(); const states = [];\
            x.onreadystatechange = () => states.push(x.readyState);\
            x.open('GET', '/json'); x.responseType = 'json';\
            x.onload = () => out(`xhr ${x.status} ${x.response.n[1]} ${states.join('')} ${x.getResponseHeader('content-type')}`);\
            x.send();\
            const s = new XMLHttpRequest(); s.open('POST', '/echo', false); s.setRequestHeader('x-test', 'sync'); s.send('body');\
            out(`sync ${s.responseText}`);\
            </script>",
            &base,
        );
        assert!(r.errors.is_empty(), "{:?} {:?}", r.errors, r.console);
        let t = output(&doc);
        for part in [
            "sync POST|sync|body;",
            "200 true POST|yes|hi t;",
            "json 2 true /json;",
            "missing 404 false;",
            "xhr 200 2 1234 application/json;",
        ] {
            assert!(t.contains(part), "{part:?} missing from {t:?}");
        }
        assert!(t.starts_with("sync"), "synchronous XHR completes first: {t}");
    }

    /// A server whose `/stream` responses send `first` at once and the
    /// rest only after the page has asked for `/release` (or after 4 s):
    /// a page sees the first part before the end only if bodies stream.
    fn serve_streaming(streams: usize) -> String {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let released = std::sync::Arc::new(std::sync::Mutex::new(released));
        std::thread::spawn(move || {
            for stream in listener.incoming().take(streams * 2) {
                let mut stream = stream.unwrap();
                let (release, released) = (release.clone(), std::sync::Arc::clone(&released));
                std::thread::spawn(move || {
                    let mut r = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    loop {
                        let mut h = String::new();
                        if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                            break;
                        }
                    }
                    if line.contains("/release") {
                        let _ = release.send(());
                        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                        return;
                    }
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nfirst\r\n"
                    );
                    let _ = stream.flush();
                    let _ = released.lock().unwrap().recv_timeout(Duration::from_secs(4));
                    let _ = write!(stream, "5\r\n-rest\r\n0\r\n\r\n");
                });
            }
        });
        format!("http://{addr}/")
    }

    /// `fetch` resolves at the response's headers and its body streams, and
    /// `XMLHttpRequest` reports LOADING with the text so far, as in Chrome
    /// (Fetch §4.6 step 12, XHR §3.6.1; ADR-0033): YouTube's player feeds
    /// a video's first bytes to its decoder while the rest still arrives.
    #[test]
    fn response_bodies_stream_as_they_arrive() {
        let base = serve_streaming(2);
        let (doc, r) = run_at(
            "<body><script>\
            const out = (s) => document.body.append(s + ';');\
            (async () => {\
              const res = await fetch('/stream');\
              const reader = res.body.getReader();\
              const dec = new TextDecoder();\
              const first = await reader.read();\
              out('fetch first ' + dec.decode(first.value));\
              await fetch('/release');\
              let rest = '';\
              for (;;) { const { value, done } = await reader.read(); if (done) break; rest += dec.decode(value); }\
              out('fetch rest ' + rest);\
              await new Promise((done) => {\
                const x = new XMLHttpRequest(); const seen = [];\
                x.onprogress = () => { if (!seen.includes(x.responseText)) seen.push(x.responseText); if (x.responseText === 'first' && seen.length === 1) fetch('/release'); };\
                x.onload = () => { out('xhr ' + seen.join('|') + ' ' + x.responseText); done(); };\
                x.open('GET', '/stream'); x.send();\
              });\
            })();\
            </script>",
            &base,
        );
        assert!(r.errors.is_empty(), "{:?} {:?}", r.errors, r.console);
        assert_eq!(output(&doc), "fetch first first;fetch rest -rest;xhr first|first-rest first-rest;");
    }

    /// The last part of a body that a throttled `progress` left
    /// unreported gets its own event before `load`, as Chrome's throttle
    /// sends its deferred one (XHR §3.6.1 "handle response end-of-body").
    #[test]
    fn xhr_reports_the_last_bytes_before_load() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut stream = listener.incoming().next().unwrap().unwrap();
            let mut r = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while r.read_line(&mut line).unwrap_or(0) > 0 && !line.ends_with("\r\n\r\n") {}
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nfirst\r\n"
            );
            let _ = stream.flush();
            // Within the 50 ms throttle of the first event; the end later.
            std::thread::sleep(Duration::from_millis(30));
            let _ = write!(stream, "5\r\n-rest\r\n");
            let _ = stream.flush();
            std::thread::sleep(Duration::from_millis(150));
            let _ = write!(stream, "0\r\n\r\n");
        });
        let (doc, r) = run_at(
            "<body><script>\
            const x = new XMLHttpRequest(); let last = '';\
            x.onprogress = () => { last = x.responseText; };\
            x.onload = () => document.body.append(last + ' ' + x.responseText);\
            x.open('GET', '/stream'); x.send();\
            </script>",
            &base,
        );
        assert!(r.errors.is_empty(), "{:?} {:?}", r.errors, r.console);
        assert_eq!(output(&doc), "first-rest first-rest");
    }

    #[test]
    fn cross_origin_without_cors_is_a_network_error() {
        let other = serve(2);
        let (doc, r) = run_at(
            &format!(
                "<body><script>\
                fetch('{other}json').then(() => document.body.append('leaked'), (e) => document.body.append(e.name + ':' + e.message + ';'));\
                const x = new XMLHttpRequest(); x.open('GET', '{other}json');\
                x.onerror = () => document.body.append('xhr-error ' + x.status + ' ' + x.readyState); x.send();</script>"
            ),
            "https://page.example/",
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(r.console.iter().any(|l| l.contains("blocked by CORS policy")), "{:?}", r.console);
        // The two requests race: either may fail first.
        let out = output(&doc);
        assert!(out == "TypeError:Failed to fetch;xhr-error 0 4" || out == "xhr-error 0 4TypeError:Failed to fetch;", "{out}");
    }

    /// A server for credentials tests, answering `n` requests from pages at
    /// `page`: `/set` sets the cookie `credtest`; `/who` echoes the
    /// `credtest` cookie it received, allowing `page` with credentials;
    /// `/who-star` allows any origin (`*`); `/who-nocred` allows `page`
    /// without `Access-Control-Allow-Credentials`.
    fn serve_cookies(n: usize, page: &'static str) -> String {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(n) {
                let mut stream = stream.unwrap();
                let mut r = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
                let mut cookie = String::new();
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':')
                        && k.eq_ignore_ascii_case("cookie")
                    {
                        cookie = v.split(';').map(str::trim).filter(|c| c.starts_with("credtest=")).collect::<Vec<_>>().join(";");
                    }
                }
                let (cors, body) = match path.as_str() {
                    "/set" => (
                        format!(
                            "Set-Cookie: credtest=abc; Path=/\r\nAccess-Control-Allow-Origin: {page}\r\nAccess-Control-Allow-Credentials: true\r\n"
                        ),
                        "set".to_owned(),
                    ),
                    "/who" => (
                        format!("Access-Control-Allow-Origin: {page}\r\nAccess-Control-Allow-Credentials: true\r\n"),
                        format!("[{cookie}]"),
                    ),
                    "/who-star" => ("Access-Control-Allow-Origin: *\r\n".to_owned(), format!("[{cookie}]")),
                    _ => (format!("Access-Control-Allow-Origin: {page}\r\n"), format!("[{cookie}]")),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\n{cors}Content-Type: text/plain\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        format!("http://{addr}/")
    }

    /// Cookies go to another origin only when the page asks (`credentials:
    /// 'include'`, `withCredentials`), as logins that talk to an API host
    /// of the same site need (x.com → api.x.com; FR-NET-12); the response
    /// is readable only if that origin allows it by name with
    /// `Access-Control-Allow-Credentials: true`. The expected line is
    /// Chrome's, recorded with the same page and server paths on two ports
    /// of one host (same site, other origin).
    #[test]
    fn credentials_include_sends_cookies_across_origins() {
        let api = serve_cookies(8, "http://127.0.0.1:1");
        let (doc, r) = run_at(
            &format!(
                "<body><script>\
                const say = (s) => document.body.append(s + ';');\
                const text = (p) => p.then((r) => r.text(), (e) => e.name);\
                const xhr = (url, cred) => new Promise((done) => {{ const x = new XMLHttpRequest(); x.open('GET', url); x.withCredentials = cred;\
                  x.onload = () => done(x.responseText); x.onerror = () => done('xhr-error'); x.send(); }});\
                let bad; try {{ new Request('{api}who', {{ credentials: 'bogus' }}); }} catch (e) {{ bad = e.name + ': ' + e.message; }}\
                (async () => {{\
                  say(await text(fetch('{api}set', {{ credentials: 'include' }})));\
                  say('default ' + await text(fetch('{api}who')));\
                  say('include ' + await text(fetch('{api}who', {{ credentials: 'include' }})));\
                  say('omit ' + await text(fetch('{api}who', {{ credentials: 'omit' }})));\
                  say('star ' + await text(fetch('{api}who-star', {{ credentials: 'include' }})));\
                  say('nocred ' + await text(fetch('{api}who-nocred', {{ credentials: 'include' }})));\
                  say('xhr ' + await xhr('{api}who', true));\
                  say('xhr-plain ' + await xhr('{api}who', false));\
                  say(new Request('{api}who', {{ credentials: 'include' }}).credentials + ' ' + new Request(new Request('{api}who', {{ credentials: 'omit' }})).credentials);\
                  say(bad);\
                }})();</script>"
            ),
            "http://127.0.0.1:1/",
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(
            output(&doc),
            "set;default [];include [credtest=abc];omit [];star TypeError;nocred TypeError;xhr [credtest=abc];xhr-plain [];include omit;\
             TypeError: Failed to construct 'Request': Failed to read the 'credentials' property from 'RequestInit': The provided value 'bogus' is not a valid enum value of type RequestCredentials.;"
        );
        assert!(
            r.console.iter().any(|l| l.contains("must not be the wildcard '*' when the request's credentials mode is 'include'")),
            "{:?}",
            r.console
        );
        assert!(
            r.console.iter().any(|l| l.contains("is '' which must be 'true' when the request's credentials mode is 'include'")),
            "{:?}",
            r.console
        );
    }

    /// A server answering `n` requests with the request metadata headers
    /// it received (and `Access-Control-Allow-Origin: *`).
    fn serve_headers(n: usize) -> String {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(n) {
                let mut stream = stream.unwrap();
                let mut r = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let mut got = std::collections::HashMap::new();
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        got.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
                    }
                }
                let len: usize = got.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                let out = ["origin", "referer", "sec-fetch-site", "sec-fetch-mode", "sec-fetch-dest"]
                    .iter()
                    .map(|k| format!("{k}={}", got.get(*k).map_or("None", String::as_str)))
                    .collect::<Vec<_>>()
                    .join(" ");
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                    out.len()
                );
            }
        });
        format!("http://{addr}/")
    }

    /// Script requests carry the metadata Chrome sends: `Origin` on
    /// cross-origin requests and on POSTs, `Referer` (the page URL for
    /// same-origin requests, its origin otherwise) and Fetch Metadata.
    /// Sites check them on POSTs against cross-site forgery (Facebook
    /// answered every POST without them with error 1357054). The expected
    /// lines are Chrome's, recorded with the same page and paths.
    #[test]
    fn script_requests_carry_origin_referer_and_fetch_metadata() {
        let (same, other) = (serve_headers(2), serve_headers(2));
        let page = format!("{same}page?q=1");
        let origin = same.trim_end_matches('/');
        let (doc, r) = run_at(
            &format!(
                "<body><script>\
                const say = (s) => document.body.append(s + '|');\
                (async () => {{\
                  say('same-post ' + await (await fetch('/h', {{ method: 'POST', body: 'x' }})).text());\
                  say('same-get ' + await (await fetch('/h')).text());\
                  say('cross-get ' + await (await fetch('{other}h')).text());\
                  say('cross-post ' + await (await fetch('{other}h', {{ method: 'POST', body: 'x' }})).text());\
                }})();</script>"
            ),
            &page,
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let meta = |o: &str, referer: &str, site: &str| {
            format!("origin={o} referer={referer} sec-fetch-site={site} sec-fetch-mode=cors sec-fetch-dest=empty")
        };
        assert_eq!(
            output(&doc),
            format!(
                "same-post {}|same-get {}|cross-get {}|cross-post {}|",
                meta(origin, &page, "same-origin"),
                meta("None", &page, "same-origin"),
                meta(origin, &same, "same-site"),
                meta(origin, &same, "same-site"),
            )
        );
    }

    /// `document.fonts` (CSS Font Loading 3): the page's `@font-face`
    /// faces, matched against a `font` shorthand and loaded on request.
    /// Facebook's QR code waits (through fontfaceobserver) for
    /// `document.fonts.load()` to return its font before drawing. The
    /// expected lines are Chrome's for the same page, served over HTTP.
    #[test]
    fn document_fonts_find_and_load_font_faces() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets/fonts/").canonicalize().unwrap();
        let page = format!("{}page.html", Url::from_directory_path(&dir).unwrap());
        let (doc, r) = run_at(
            r#"<style>
            @font-face { font-family: Foo; src: url(missing.woff2) format("woff2"), url(csstest-weights-400.ttf) format("truetype"); }
            @font-face { font-family: Foo; font-weight: 700; src: url(csstest-weights-400.ttf); }
            @font-face { font-family: "Bad Font"; src: url(nothing.ttf); }
            @media print { @font-face { font-family: PrintOnly; src: url(csstest-weights-400.ttf); } }
            </style><body><script>
            const say = (s) => document.body.append(s + '|');
            const desc = (f) => `${f.family}/${f.weight}/${f.style}/${f.status}`;
            const tryLoad = async (font) => { try { const r = await document.fonts.load(font); return '[' + r.map(desc).join(',') + ']'; } catch (e) { return `${e.name}: ${e.message}`; } };
            (async () => {
              say('type ' + Object.prototype.toString.call(document.fonts) + ' ' + typeof FontFace + ' ' + typeof FontFaceSet);
              say('size ' + document.fonts.size + ' ' + [...document.fonts].map((f) => f.family).join(','));
              say('check-before ' + document.fonts.check('16px Foo') + ' ' + document.fonts.check('16px Nope'));
              say('foo ' + await tryLoad('16px Foo'));
              say('bold ' + await tryLoad('bold 16px Foo'));
              say('list ' + await tryLoad('italic 12px/2 Nope, "Foo", sans-serif'));
              say('none ' + await tryLoad('16px Nope'));
              say('generic ' + await tryLoad('16px sans-serif'));
              say('bad ' + await tryLoad('16px "Bad Font"'));
              say('print ' + await tryLoad('16px PrintOnly'));
              say('syntax ' + await tryLoad('bogus'));
              say('check-after ' + document.fonts.check('16px Foo') + ' ' + document.fonts.check('16px "Bad Font"') + ' ' + document.fonts.check('16px Nope'));
              try { document.fonts.check('bogus'); say('check-syntax none'); } catch (e) { say(`check-syntax ${e.name}: ${e.message}`); }
              const ff = new FontFace('Made', 'url(csstest-weights-400.ttf)', { weight: '300', style: 'italic' });
              say('made ' + desc(ff) + ' ' + ff.display + ' ' + ff.unicodeRange + ' ' + ff.stretch);
              document.fonts.add(ff);
              say('added ' + document.fonts.size + ' ' + document.fonts.has(ff));
              say('made-load ' + await tryLoad('italic 300 16px Made') + ' ' + ff.status);
              const lost = new FontFace('Lost', 'url(gone.ttf)');
              try { await lost.load(); say('lost ok'); } catch (e) { say(`lost ${e.name}: ${e.message} ${lost.status}`); }
              say('deleted ' + document.fonts.delete(ff) + ' ' + document.fonts.size);
              say('status ' + document.fonts.status + ' ' + (await document.fonts.ready === document.fonts));
              try { new FontFace('X'); } catch (e) { say(`ctor ${e.name}: ${e.message}`); }
            })();
            </script>"#,
            &page,
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let chrome = [
            "type [object FontFaceSet] function function",
            "size 3 Foo,Foo,Bad Font",
            "check-before false true",
            "foo [Foo/normal/normal/loaded]",
            "bold [Foo/700/normal/loaded]",
            "list [Foo/normal/normal/loaded]",
            "none []",
            "generic []",
            "bad NetworkError: A network error occurred.",
            "print []",
            "syntax SyntaxError: Could not resolve 'bogus' as a font.",
            "check-after true false true",
            "check-syntax SyntaxError: Failed to execute 'check' on 'FontFaceSet': Could not resolve 'bogus' as a font.",
            "made Made/300/italic/unloaded auto U+0-10FFFF normal",
            "added 4 true",
            "made-load [Made/300/italic/loaded] loaded",
            "lost NetworkError: A network error occurred. error",
            "deleted true 3",
            "status loaded true",
            "ctor TypeError: Failed to construct 'FontFace': 2 arguments required, but only 1 present.",
        ];
        assert_eq!(output(&doc), chrome.iter().map(|l| format!("{l}|")).collect::<String>());
    }

    /// Parser-blocking scripts see the document parsed up to themselves
    /// (so the last `<script>` is the running one: SeaJS takes its base
    /// URL from it), nodes they append land before the rest of the page,
    /// and a `defer` script runs after parsing with the whole document.
    /// The expected line is Chrome's for the same page.
    #[test]
    fn scripts_see_the_document_parsed_so_far() {
        let (doc, r) = run_at(
            r#"<!doctype html><head><script defer src="data:text/javascript,window.seen%2B%3D'defer:'%2Bdocument.scripts.length%2B(document.getElementById('later')%3F'%2Blater':'')%2B' '"></script></head><body>
<script>window.seen=(window.seen||'')+'a:'+document.scripts.length+':'+document.body.childNodes.length+':'+!!document.getElementById('later')+':'+document.scripts[1].textContent.slice(0,6)+' ';</script>
<div id=later></div>
<script>var s=document.getElementsByTagName('script'); window.seen+='b:'+s.length+':'+s[s.length-1].textContent.slice(0,3)+':'+!!document.getElementById('later')+' '; document.body.appendChild(document.createElement('span')).id='added';</script>
<p id=o></p>
<script>window.seen+='c:'+document.body.lastElementChild.tagName+':'+document.body.children.length+' '; addEventListener('DOMContentLoaded',()=>document.getElementById('o').textContent=window.seen+'end:'+[...document.body.children].map(e=>e.id||e.tagName).join(','))</script>"#,
            "http://127.0.0.1:1/t.html",
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(
            doc.text_content(by_id(&doc, "o")),
            "a:2:2:false:window b:3:var:true c:SCRIPT:6 defer:4+later end:SCRIPT,later,SCRIPT,added,o,SCRIPT"
        );
    }

    /// `element.attributes` is a live `NamedNodeMap` read by index or by
    /// name, holding one `Attr` per attribute (jQuery 1.9 feature-tests
    /// `div.attributes["onfocusin"]` while it starts; Taobao's identity
    /// check stalled when that threw). The expected lines are Chrome's.
    #[test]
    fn attributes_are_a_live_named_node_map() {
        let (doc, r) = run(r#"<p id=o></p><div id=d class=c data-x=1></div><script>
const out = []; const say = (s) => out.push(s);
const d = document.getElementById('d'), m = d.attributes;
say(Object.prototype.toString.call(m) + ' ' + typeof NamedNodeMap + ' ' + Array.isArray(m) + ' ' + (m === d.attributes) + ' ' + m.length);
say([...m].map((a) => a.name + '=' + a.value).join(',') + ' ' + m[0].name + ' ' + m.item(1).name + ' ' + m.item(9) + ' ' + m[9]);
say(m.id.value + ' ' + m['data-x'].value + ' ' + m.getNamedItem('CLASS').value + ' ' + m.nope + ' ' + ('class' in m) + ' ' + ('nope' in m) + ' ' + (1 in m) + ' ' + (5 in m));
say((m.id === d.getAttributeNode('id')) + ' ' + (m.id === m[0]) + ' ' + Object.prototype.toString.call(m.id) + ' ' + m.id.ownerElement.id + ' ' + (m.id instanceof Attr) + ' ' + (m.id instanceof Node) + ' ' + m.id.nodeType + ' ' + m.id.nodeName);
d.setAttribute('onfocusin', 't'); say(m.length + ' ' + m.onfocusin.value + ' ' + m.onfocusin.expando + ' ' + ('onfocusin' in window) + ' ' + ('onsubmit' in window) + ' ' + ('onchange' in window));
const a = m.id; d.id = 'e'; say(a.value + ' ' + (m.id === a));
d.removeAttribute('data-x'); say(m.length + ' ' + m['data-x'] + ' ' + Object.keys(m).join(','));
const r = m.removeNamedItem('class'); say(r.name + ' ' + r.value + ' ' + r.ownerElement + ' ' + d.hasAttribute('class') + ' ' + m.length);
try { m.removeNamedItem('zzz'); } catch (e) { say(e.name + ': ' + e.message); }
const n = document.createAttribute('title'); n.value = 'T'; say(m.setNamedItem(n) + ' ' + d.title + ' ' + (m.title === n) + ' ' + n.ownerElement.id);
say(Object.getOwnPropertyNames(m).join(','));
document.getElementById('o').textContent = out.join(' | ');
</script>"#);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let chrome = [
            "[object NamedNodeMap] function false true 3",
            "id=d,class=c,data-x=1 id class null undefined",
            "d 1 c undefined true false true false",
            "true true [object Attr] d true true 2 id",
            "4 t undefined false true true",
            "e true",
            "3 undefined 0,1,2",
            "class c null false 2",
            "NotFoundError: Failed to execute 'removeNamedItem' on 'NamedNodeMap': No item with name 'zzz' was found.",
            "null T true e",
            "0,1,2,id,onfocusin,title",
        ];
        assert_eq!(doc.text_content(by_id(&doc, "o")), chrome.join(" | "));
    }

    /// `DOMParser` parses an HTML string into a separate document whose
    /// scripts never run (Taobao's "My Taobao" page needs it). The
    /// expected line is Chrome's.
    #[test]
    fn dom_parser_makes_separate_html_documents() {
        let (doc, r) = run(r#"<p id=o></p><script>
const out = [];
const d = new DOMParser().parseFromString('<title>T</title><p class=a>x<script>window.ran=1<\/script><noscript><b>n</b></noscript>', 'text/html');
out.push(Object.prototype.toString.call(d) + ' ' + d.title + ' ' + d.body.innerHTML + ' ' + d.querySelectorAll('p').length + ' ' + (d === document) + ' ' + window.ran + ' ' + (d.documentElement.tagName) + ' ' + d.head.children.length);
out.push((document.querySelector('.a') === null) + ' ' + typeof DOMParser + ' ' + new DOMParser().parseFromString('', 'text/html').body.outerHTML);
try { new DOMParser().parseFromString('x', 'text/plain'); } catch (e) { out.push(e.name + ': ' + e.message); }
try { new DOMParser().parseFromString('x'); } catch (e) { out.push(e.name + ': ' + e.message); }
document.getElementById('o').textContent = out.join(' | ');
</script>"#);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(
            doc.text_content(by_id(&doc, "o")),
            "[object HTMLDocument] T <p class=\"a\">x<script>window.ran=1</script><noscript><b>n</b></noscript></p> 1 false undefined HTML 1 | true function <body></body> | TypeError: Failed to execute 'parseFromString' on 'DOMParser': The provided value 'text/plain' is not a valid enum value of type SupportedType. | TypeError: Failed to execute 'parseFromString' on 'DOMParser': 2 arguments required, but only 1 present."
        );
    }

    /// No snapshot comes from mid-parse: the window shows the whole
    /// document parsed without scripts first, and a snapshot taken while
    /// the parser waited at a script in the head blanked it (liliputing.com
    /// and google.com went blank, then came back, in a second tab).
    #[test]
    fn the_load_reports_no_half_parsed_document() {
        for incremental in [false, true] {
            half_parsed_case(incremental);
        }
    }

    fn half_parsed_case(incremental: bool) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                let Ok(mut stream) = stream else { continue };
                let mut r = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while r.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                std::thread::sleep(Duration::from_millis(300));
                let body = "window.n = (window.n || 0) + 1; \
                    if (window.n == 2) document.body.append(Object.assign(document.createElement('p'), { id: 'late' }));";
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let html = format!(
            "<head><script src='http://{addr}/head.js'></script><script>window.h = 1</script></head>\
             <body><p id='content'>x</p><script>document.body.append(Object.assign(document.createElement('script'), \
             {{ src: 'http://{addr}/late.js' }}));</script>"
        );
        let mut doc = chrominos_html::parse_with_scripting(&html, true);
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = std::sync::Arc::clone(&seen);
        let has =
            |d: &Document, id: &str| d.descendants(d.root()).any(|n| d.node(n).as_element().is_some_and(|e| e.attr("id") == Some(id)));
        let opts = ScriptOptions {
            progress: Some(Progress(std::sync::Arc::new(move |d: Document| log.lock().unwrap().push((has(&d, "content"), has(&d, "late")))))),
            source: incremental.then(|| std::sync::Arc::from(html.as_str())),
            ..ScriptOptions::default()
        };
        let r = run_scripts(&mut doc, Some(&Url::parse(&format!("http://{addr}/")).unwrap()), &opts);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(has(&doc, "late"), "both scripts ran");
        let seen = seen.lock().unwrap();
        assert!(seen.iter().all(|(content, _)| *content), "a snapshot without the body (incremental {incremental}): {seen:?}");
        assert!(seen.contains(&(true, false)), "the parsed document, while the late script loads (incremental {incremental}): {seen:?}");
    }

    /// While a load waits for a script another script inserted, the
    /// embedder receives the document built so far, to paint (the window
    /// showed only the pre-script document until Taobao's 25 s load ended).
    #[test]
    fn the_load_reports_its_progress_between_tasks() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Some(Ok(mut stream)) = listener.incoming().next() {
                let mut r = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while r.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                std::thread::sleep(Duration::from_millis(800));
                let body = "document.body.append(Object.assign(document.createElement('p'), { id: 'late' }));";
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let html = format!(
            "<body><script>document.body.append(Object.assign(document.createElement('p'), {{ id: 'early' }})); \
             document.body.append(Object.assign(document.createElement('script'), {{ src: 'http://{addr}/slow.js' }}));</script>"
        );
        let mut doc = chrominos_html::parse_with_scripting(&html, true);
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = std::sync::Arc::clone(&seen);
        let has =
            |d: &Document, id: &str| d.descendants(d.root()).any(|n| d.node(n).as_element().is_some_and(|e| e.attr("id") == Some(id)));
        let opts = ScriptOptions {
            progress: Some(Progress(std::sync::Arc::new(move |d: Document| log.lock().unwrap().push((has(&d, "early"), has(&d, "late")))))),
            ..ScriptOptions::default()
        };
        let r = run_scripts(&mut doc, Some(&Url::parse(&format!("http://{addr}/")).unwrap()), &opts);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(has(&doc, "late"), "the slow script ran");
        assert!(
            seen.lock().unwrap().contains(&(true, false)),
            "a snapshot with the first script's work, before the slow one: {:?}",
            seen.lock().unwrap()
        );
    }

    #[test]
    fn abort_controller_cancels_fetch_and_xhr() {
        let (doc, r) = run("<body><script>\
            const say = (s) => document.body.append(s + ';');\
            const ac = new AbortController(); ac.signal.onabort = () => say('onabort');\
            fetch('data:text/plain,x', { signal: ac.signal }).then(() => say('resolved'), (e) => say(e.name + ' ' + e.code));\
            ac.abort();\
            say(ac.signal.aborted + ' ' + (ac.signal.reason instanceof DOMException));\
            fetch('data:,y', { signal: AbortSignal.abort('why') }).catch((e) => say('pre ' + e));\
            const t = AbortSignal.timeout(50); t.addEventListener('abort', () => say('timeout ' + t.reason.name));\
            const x = new XMLHttpRequest(); x.open('GET', 'data:,z'); x.onabort = () => say('xhr-abort ' + x.readyState);\
            x.onload = () => say('xhr-loaded'); x.send(); x.abort();\
            </script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(output(&doc), "onabort;true true;xhr-abort 4;AbortError 20;pre why;timeout TimeoutError;");
    }

    #[test]
    fn url_and_search_params() {
        let (doc, r) = run_at(
            "<body><script>\
            const u = new URL('/a/b?x=1&y=two+words#f', location.href);\
            u.searchParams.append('z', 'a&b'); u.hash = 'g'; u.pathname = 'c';\
            const p = new URLSearchParams({ q: 'é ü', n: 1 }); p.sort();\
            document.body.append([u.href, u.hostname, u.port, u.origin, u.searchParams.get('y'), p.toString(),\
              location.hostname, URL.canParse('nope'), new URL('?q=1', 'https://x.org/p').href,\
              new TextDecoder().decode(new TextEncoder().encode('€😀')), new TextEncoder().encode('€').length].join(' | '));\
            </script>",
            "https://www.google.com:8443/start",
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(
            output(&doc),
            "https://www.google.com:8443/c?x=1&y=two+words&z=a%26b#g | www.google.com | 8443 | https://www.google.com:8443 | two words | \
             n=1&q=%C3%A9+%C3%BC | www.google.com | false | https://x.org/p?q=1 | €😀 | 3"
        );
    }

    #[test]
    fn legacy_regexp_statics() {
        let (doc, r) = run("<body><script>\
            /(\\.[a-z0-9]+)$/i.test('mod/a.js'); const ext = RegExp.$1;\
            'x=1;y=2'.replace(/y=(\\d)/, 'z'); const y = RegExp.$1 + RegExp.lastMatch + RegExp['$`'];\
            /(a)(b)?/.exec('zab'); document.body.append([ext, y, RegExp.$2, RegExp.$9 === '', RegExp.rightContext === ''].join(','));\
            </script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(output(&doc), ".js,2y=2x=1;,b,true,true");
    }

    /// `chrominos.send` is the browser's own pages' (ADR-0042): there on a
    /// `chrominos:` document, absent from web pages, and a page cannot
    /// gain it by changing its URL.
    #[test]
    fn only_the_browsers_own_pages_reach_it() {
        let page = "<body><script>\
            const has = typeof chrominos;\
            const c = has === 'object' ? chrominos.send('browsingData.count', { since: Date.now() + 1e9 }) : null;\
            document.body.append([has, c && c.sites, c && c.cacheBytes, has === 'object' && chrominos.send('no.such', {})].join(','));\
            </script>";
        let (doc, r) = run_at(page, "chrominos://settings/clearBrowserData");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(output(&doc), "object,0,0,", "nothing is newer than the future; an unknown message answers null");
        for web in ["https://example.test/", "file:///tmp/x.html"] {
            let (doc, r) = run_at(page, web);
            assert!(r.errors.is_empty(), "{:?}", r.errors);
            assert_eq!(output(&doc), "undefined,,,false", "{web}");
        }
        let (doc, _) = run_at(
            "<body><script>try { history.replaceState(null, '', 'chrominos://settings/'); } catch (e) {} document.body.append(typeof chrominos)</script>",
            "https://example.test/",
        );
        assert_eq!(output(&doc), "undefined");
    }

    #[test]
    fn web_storage_and_navigator_plugins() {
        let (doc, r) = run("<body><script>\
            localStorage.setItem('a', 1); localStorage.b = 'two'; sessionStorage.setItem('s', 'x');\
            const keys = Object.keys(localStorage).join('');\
            delete localStorage.a;\
            document.body.append([keys, localStorage.length, localStorage.getItem('b'), localStorage.a, localStorage.getItem('a'),\
              'b' in localStorage, localStorage instanceof Storage, sessionStorage.key(0),\
              navigator.mimeTypes.length, navigator.mimeTypes[0].type, navigator.plugins.length, navigator.plugins[1].name,\
              navigator.plugins instanceof PluginArray].join(','));\
            </script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(output(&doc), "ab,1,two,,,true,true,s,2,application/pdf,5,Chrome PDF Viewer,true");
    }

    #[test]
    fn navigation_timing() {
        let (doc, r) = run("<body><script>\
            const t = performance.timing, n = performance.getEntriesByType('navigation')[0];\
            performance.mark('a'); setTimeout(() => { performance.mark('b'); const m = performance.measure('ab', 'a', 'b');\
            document.body.append([t.navigationStart === performance.timeOrigin, t.responseStart > t.requestStart,\
              t.loadEventEnd >= t.domComplete, n.entryType, n.responseStart - n.requestStart > 0, performance.navigation.type,\
              m.duration, performance.getEntriesByType('mark').length, JSON.stringify(performance.toJSON().timing).includes('fetchStart')].join(',')); }, 40);\
            </script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(output(&doc), "true,true,true,navigation,true,0,40,2,true");
    }

    #[test]
    fn anchor_url_parts() {
        let (doc, r) = run_at(
            "<body><a id=l href='../x/y?q=1#h'>l</a><script>\
            const a = document.getElementById('l'), b = document.createElement('a');\
            const parts = [a.protocol, a.host, a.pathname, a.search, a.hash, a.origin];\
            a.pathname = 'z'; a.hash = 'k'; b.href = 'https://other.org:81/p';\
            document.body.append(parts.concat([a.href, b.hostname, b.port, String(b), document.createElement('a').protocol]).join(' '));\
            </script>",
            "https://site.com/a/b/c",
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(
            output(&doc),
            "l".to_owned()
                + "https: site.com /a/x/y ?q=1 #h https://site.com https://site.com/z?q=1#k other.org 81 https://other.org:81/p :"
        );
    }

    #[test]
    fn microtasks_survive_a_promise_polyfill() {
        // core-js style: a global Promise whose `then` schedules through
        // queueMicrotask must not recurse into itself.
        let (doc, r) = run("<body><script>\
            const origThen = Promise.prototype.then;\
            Promise.prototype.then = function (a, b) { queueMicrotask(() => {}); return origThen.call(this, a, b); };\
            window.Promise = function Polyfill(ex) { ex(() => {}, () => {}); };\
            </script><script>\
            queueMicrotask(() => document.body.append('ran'));\
            queueMicrotask(() => { throw new Error('boom'); });\
            </script>");
        assert!(r.console.iter().any(|l| l.contains("Error: boom")), "{:?}", r.console);
        assert!(output(&doc).contains("ran"), "{:?} {:?}", r.errors, r.console);
    }

    fn session(html: &str) -> (Document, ScriptSession) {
        let mut doc = chrominos_html::parse_with_scripting(html, true);
        let base = Url::parse("https://example.test/page").unwrap();
        let (report, session) = start_session(&mut doc, Some(&base), &ScriptOptions::default());
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        (doc, session.expect("a page with scripts keeps a session"))
    }

    #[test]
    fn a_live_poll_returns_while_timers_stay_busy() {
        // Each timer computes for a while and schedules the next: one poll
        // runs them for about LIVE_TIMER_SLICE, not the whole page budget,
        // so the window can paint and take input in between.
        let (mut doc, s) = session(
            "<button id=b>go</button><p id=out></p><script>
               let n = 0;
               const spin = () => { let x = 0; for (let i = 0; i < 300000; i++) x += i; document.getElementById('out').textContent = ++n; setTimeout(spin, 0); };
               document.getElementById('b').onclick = () => setTimeout(spin, 0);
             </script>",
        );
        let b = by_id(&doc, "b");
        s.dispatch(&mut doc, UserInput::Click { target: b, x: 5.0, y: 5.0 });
        for _ in 0..3 {
            let t = Instant::now();
            s.poll(&mut doc);
            assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
        }
        let n: u32 = doc.text_content(by_id(&doc, "out")).parse().unwrap();
        assert!(n >= 3, "{n}");
    }

    /// In the window the page's clock moves while a script runs: a loop
    /// that waits for it ends, a scheduler that works in slices of 5 ms
    /// pauses (React's, which otherwise did all its work in one task), and
    /// timers count from when they are set. It stood still during a task,
    /// and Facebook's feed ran into the script limit.
    #[test]
    fn the_page_clock_moves_while_a_script_runs() {
        let html = "<button id=b>go</button><p id=out>-</p><script>
            document.getElementById('b').onclick = () => {
              const t = performance.now(), d = Date.now();
              while (performance.now() - t < 60 && Date.now() - d < 3000);
              const e = new Event('x').timeStamp - t, spent = Date.now() - d;
              let slices = 0, left = 30;
              const mc = new MessageChannel();
              mc.port1.onmessage = () => {
                slices++;
                const s = performance.now();
                while (left > 0 && performance.now() - s < 5) { left--; const u = Date.now(); while (Date.now() - u < 2); }
                if (left > 0) mc.port2.postMessage(0);
                else document.getElementById('out').textContent = [spent < 1000, e >= 60 && e < 1000, slices > 4].join();
              };
              mc.port2.postMessage(0);
            };
          </script>";
        let mut doc = chrominos_html::parse_with_scripting(html, true);
        let window =
            ScriptOptions { script_budget: Duration::from_secs(30), page_budget: Duration::from_secs(120), ..ScriptOptions::default() };
        let (_, s) = start_session(&mut doc, None, &window);
        let s = s.unwrap();
        let b = by_id(&doc, "b");
        s.dispatch(&mut doc, UserInput::Click { target: b, x: 0.0, y: 0.0 });
        let deadline = Instant::now() + Duration::from_secs(8);
        while doc.text_content(by_id(&doc, "out")) == "-" && Instant::now() < deadline {
            let o = s.poll(&mut doc);
            std::thread::sleep(o.wake_in.unwrap_or(Duration::from_millis(5)).min(Duration::from_millis(5)));
        }
        assert_eq!(doc.text_content(by_id(&doc, "out")), "true,true,true");
    }

    fn by_id(doc: &Document, id: &str) -> NodeId {
        doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some(id))).unwrap()
    }

    #[test]
    fn fragment_navigation_stays_in_the_document() {
        let (mut doc, s) = session(
            "<p id=out></p><script>
               const out = document.getElementById('out');
               addEventListener('hashchange', (e) => out.textContent += 'hash:' + location.hash + ':' + e.oldURL.split('#')[1] + ':' + history.length + ';');
               setTimeout(() => {}, 10);
             </script>",
        );
        let text = |doc: &Document| doc.text_content(by_id(doc, "out"));
        let base = s.dispatch(&mut doc, UserInput::Fragment { url: "https://example.test/page".into() }).url;
        assert_eq!(base, None, "the same URL: nothing changes");
        // The user follows a link to a fragment.
        let o = s.dispatch(&mut doc, UserInput::Fragment { url: "https://example.test/page#a".into() });
        assert_eq!(o.url.as_ref().map(Url::as_str), Some("https://example.test/page#a"));
        assert!(o.fragment_scroll);
        assert!(o.navigation.is_none(), "no load");
        std::thread::sleep(Duration::from_millis(5));
        s.poll(&mut doc);
        assert_eq!(text(&doc), "hash:#a:undefined:2;");
        // Script does the same with `location.hash` and `location.href`.
        let (mut doc, s) = session(
            "<button id=b></button><p id=out></p><script>
               const out = document.getElementById('out');
               addEventListener('hashchange', () => out.textContent += location.hash + ';');
               let n = 0;
               document.getElementById('b').onclick = () => { if (n++) location.href = location.href.split('#')[0] + '#two'; else location.hash = 'one'; };
             </script>",
        );
        let b = by_id(&doc, "b");
        for want in ["#one;", "#one;#two;"] {
            let o = s.dispatch(&mut doc, UserInput::Click { target: b, x: 1.0, y: 1.0 });
            assert!(o.fragment_scroll && o.navigation.is_none() && o.url.is_some(), "{o:?}");
            std::thread::sleep(Duration::from_millis(5));
            s.poll(&mut doc);
            assert_eq!(doc.text_content(by_id(&doc, "out")), want);
        }
    }

    #[test]
    fn listeners_stay_live_for_user_input() {
        let (mut doc, s) = session(
            "<button id=b>go</button><input id=q><p id=out></p><script>
               const $ = (id) => document.getElementById(id);
               const out = $('out'), b = $('b'), q = $('q');
               const log = (t) => out.textContent += t + ';';
               b.addEventListener('mousedown', (e) => log('down:' + e.isTrusted));
               b.addEventListener('click', (e) => { log('click:' + e.clientX); e.preventDefault(); });
               q.addEventListener('focus', () => log('focus'));
               q.addEventListener('keydown', (e) => { log('key:' + e.key + ':' + e.keyCode); if (e.key === 'Enter') location.href = '/s?wd=' + encodeURIComponent(q.value); });
               q.addEventListener('input', (e) => log('input:' + e.data));
               setTimeout(() => {}, 10);
             </script>",
        );
        let text = |doc: &Document| doc.text_content(by_id(doc, "out"));
        let b = by_id(&doc, "b");
        let o = s.dispatch(&mut doc, UserInput::Click { target: b, x: 12.0, y: 5.0 });
        assert!(!o.default_allowed, "the listener prevented the default");
        assert!(o.dom_changed);
        assert_eq!(text(&doc), "down:true;click:12;");
        // The embedder edits the field, then reports the input.
        let q = by_id(&doc, "q");
        s.dispatch(&mut doc, UserInput::Click { target: q, x: 1.0, y: 1.0 });
        if let chrominos_dom::NodeData::Element(e) = doc.data_mut(q) {
            e.set_attr("value", "rust lang");
        }
        s.dispatch(&mut doc, UserInput::Input { target: q, data: Some("g".into()), input_type: "insertText" });
        let o = s.dispatch(&mut doc, UserInput::KeyDown(Key { key: "Enter".into(), code: "Enter".into(), ..Key::default() }));
        assert!(o.default_allowed);
        assert_eq!(o.navigation, Some(Navigation::Url(Url::parse("https://example.test/s?wd=rust%20lang").unwrap())));
        assert_eq!(text(&doc), "down:true;click:12;focus;input:g;key:Enter:13;");
    }

    #[test]
    fn script_focus_and_form_submission_reach_the_embedder() {
        let (mut doc, s) = session(
            "<form id=f action=/search><input id=q name=q></form><div id=go>search</div><script>
               const $ = (id) => document.getElementById(id);
               $('go').onclick = () => { $('q').focus(); $('f').submit(); };
             </script>",
        );
        let go = by_id(&doc, "go");
        let o = s.dispatch(&mut doc, UserInput::Click { target: go, x: 0.0, y: 0.0 });
        assert_eq!(o.focus, Some(Some(by_id(&doc, "q"))));
        assert_eq!(o.navigation, Some(Navigation::SubmitForm(by_id(&doc, "f"), None)));
        assert!(!o.dom_changed);
    }

    #[test]
    fn input_does_not_wait_for_the_network() {
        let base = serve(1);
        let mut doc = chrominos_html::parse_with_scripting(
            "<button id=b>go</button><p id=out>-</p><script>
               document.getElementById('b').onclick = () => {
                 fetch('/slow').then((r) => r.text()).then((t) => { document.getElementById('out').textContent = t; });
                 setTimeout(() => { document.getElementById('out').textContent += '+'; }, 150);
               };
             </script>",
            true,
        );
        let (_, s) = start_session(&mut doc, Some(&Url::parse(&base).unwrap()), &ScriptOptions::default());
        let s = s.unwrap();
        let b = by_id(&doc, "b");
        let t = Instant::now();
        let o = s.dispatch(&mut doc, UserInput::Click { target: b, x: 0.0, y: 0.0 });
        assert!(t.elapsed() < Duration::from_millis(300), "the click returned before the response: {:?}", t.elapsed());
        // A request in flight: polled again within NET_POLL (sooner when
        // a timer is due first).
        assert!(o.wake_in.is_some_and(|d| d <= NET_POLL), "a request is in flight: {:?}", o.wake_in);
        assert_eq!(doc.text_content(by_id(&doc, "out")), "-");
        // The embedder polls as asked; the timer fires on the wall clock and
        // the response is delivered when it arrives.
        let mut seen = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let o = s.poll(&mut doc);
            let text = doc.text_content(by_id(&doc, "out"));
            if seen.last() != Some(&text) {
                seen.push(text);
            }
            match o.wake_in {
                Some(d) if Instant::now() < deadline => std::thread::sleep(d),
                _ => break,
            }
        }
        assert_eq!(seen, ["-", "-+", "late"]);
    }

    /// A timer due sooner than NET_POLL is not held back by a request in
    /// flight: Facebook always has one open, and every task waited 16 ms.
    #[test]
    fn a_request_in_flight_does_not_delay_a_sooner_timer() {
        let base = serve(1);
        let mut doc = chrominos_html::parse_with_scripting(
            "<button id=b>go</button><script>
               document.getElementById('b').onclick = () => {
                 fetch('/slow').then((r) => r.text());
                 setTimeout(() => {}, 12);
               };
             </script>",
            true,
        );
        // Live, as in the window: a timer within WAIT_IN_PLACE would be waited
        // for inside the task, so this one is due after that, before NET_POLL.
        let (_, s) = start_session(&mut doc, Some(&Url::parse(&base).unwrap()), &ScriptOptions { early: true, ..ScriptOptions::default() });
        let s = s.unwrap();
        let b = by_id(&doc, "b");
        let o = s.dispatch(&mut doc, UserInput::Click { target: b, x: 0.0, y: 0.0 });
        assert!(o.wake_in.is_some_and(|d| d <= Duration::from_millis(12)), "the timer is due in 12 ms: {:?}", o.wake_in);
    }

    /// A worker gets the limits of the context that starts it: in the
    /// window, a worker's 2.5 s task finishes (Taobao's slider computes in
    /// a worker, and was cut off at the headless 2 s).
    /// A blank `<iframe>` has a window at once, same-origin, with built-ins
    /// of its own (HTML §7.3.1) and an empty document; the page's own
    /// variables and patches are not in it.
    #[test]
    fn a_blank_frame_has_a_window_of_its_own() {
        let (doc, report) = run("<p id=out></p><script>
            window.pageVar = 1; const origFetch = fetch; window.fetch = () => 0;
            const f = document.createElement('iframe');
            const before = f.contentWindow === null && f.contentDocument === null;
            document.body.appendChild(f);
            const w = f.contentWindow, d = f.contentDocument;
            const div = d.createElement('div'); div.innerHTML = '<b>x</b>'; d.body.appendChild(div);
            const out = [before, w === f.contentWindow, d === w.document, w.window === w, w.parent === window, w.frameElement === f, d.defaultView === w,
              w.Array !== Array, [] instanceof w.Array, w.eval('[] instanceof Array'), w.eval('typeof document + typeof pageVar'), w.Function('return this')() === w,
              w.fetch === origFetch, Object.prototype.toString.call(w), d.documentElement.outerHTML, d.URL, w.location.href, document.querySelectorAll('b').length];
            f.remove(); out.push(f.contentWindow); document.body.appendChild(f); out.push(f.contentWindow !== w);
            document.getElementById('out').textContent = out.join(' ');
          </script>");
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        // A frame's window has its own platform functions (ADR-0070, V8);
        // QuickJS gives it the page's as they were before its scripts ran.
        let own_fetch = if same_origin_frames() { "false" } else { "true" };
        assert_eq!(
            doc.text_content(by_id(&doc, "out")),
            format!("true true true true true true true true false true objectundefined true {own_fetch} [object Window] <html><head></head><body><div><b>x</b></div></body></html> about:blank about:blank 0  true")
        );
    }

    /// Counts the layouts scripts force.
    struct CountingLayout(std::sync::Arc<std::sync::atomic::AtomicUsize>);
    struct NoBoxes;
    impl PageLayout for NoBoxes {
        fn element(&self, _: &Document, _: NodeId) -> Option<ElementBoxes> {
            Some(ElementBoxes::default())
        }
        fn element_at(&self, _: f32, _: f32) -> Option<NodeId> {
            None
        }
        fn document_size(&self) -> (f32, f32) {
            (0.0, 0.0)
        }
        fn computed_style(&self, _: &Document, _: NodeId) -> Option<Vec<(&'static str, String)>> {
            None
        }
    }
    impl LayoutProvider for CountingLayout {
        fn layout(&self, _: &Document, _: &std::collections::HashMap<NodeId, (f32, f32)>) -> Box<dyn PageLayout> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Box::new(NoBoxes)
        }
        fn viewport_scroll(&self) -> (f32, f32) {
            (0.0, 0.0)
        }
    }

    /// Reading geometry after a write lays the page out again only when
    /// the write changed the document: not when it set an attribute to the
    /// value it had or removed one that was absent (animation and polling
    /// code does that every tick), nor when it changed nodes that are not
    /// in the document.
    #[test]
    fn only_changes_to_the_document_make_its_layout_stale() {
        let layouts = |body: &str| {
            let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let opts = ScriptOptions {
                layout: Some(LayoutHandle(std::sync::Arc::new(CountingLayout(std::sync::Arc::clone(&count))))),
                ..ScriptOptions::default()
            };
            let html = format!(
                "<div id=a class=x style='left: 1px;'>t</div><script>const a = document.getElementById('a'); a.offsetWidth; {body}</script>"
            );
            let mut doc = chrominos_html::parse_with_scripting(&html, true);
            let report = run_scripts(&mut doc, None, &opts);
            assert!(report.errors.is_empty(), "{:?}", report.errors);
            count.load(std::sync::atomic::Ordering::Relaxed)
        };
        let again = "document.body.offsetWidth;";
        assert_eq!(layouts(again), 1, "nothing changed");
        assert_eq!(
            layouts(&format!(
                "for (let i = 0; i < 5; i++) {{ a.style.left = '1px'; a.className = 'x'; a.setAttribute('id', 'a'); a.removeAttribute('hidden'); {again} }}"
            )),
            1,
            "same values"
        );
        assert_eq!(
            layouts(&format!(
                "const d = document.createElement('div'); d.className = 'y'; d.innerHTML = '<b>x</b>'; d.append(document.createElement('i')); d.textContent = 'z'; d.firstChild.remove(); {again}"
            )),
            1,
            "detached nodes"
        );
        assert_eq!(layouts(&format!("a.style.left = '2px'; {again}")), 2, "a new value");
        assert_eq!(layouts(&format!("a.removeAttribute('class'); {again}")), 2, "an attribute removed");
        assert_eq!(layouts(&format!("a.textContent = 'u'; {again}")), 2, "text");
        assert_eq!(
            layouts(&format!("const d = document.createElement('div'); document.body.append(d); {again} d.remove(); {again}")),
            3,
            "inserted, then removed"
        );
        assert_eq!(layouts(&format!("const d = document.createElement('div'); d.append(a); {again}")), 2, "moved out of the document");
        // Images: only one in the document changes the layout, when it
        // arrives and when it is given up for another.
        let svg = |w: u32| format!("data:image/svg+xml,<svg xmlns=%22http://www.w3.org/2000/svg%22 width=%22{w}%22 height=%224%22/>");
        let (one, two) = (svg(4), svg(8));
        let load = |before: &str| {
            layouts(&format!(
                "const m = new Image(); {before} {again} let n = 0; m.onload = () => {{ {again} if (++n === 1) {{ m.src = '{two}'; {again} }} else document.title = 'done' + m.naturalWidth; }}; m.src = '{one}'; {again}"
            ))
        };
        assert_eq!(load(""), 1, "an image outside the document");
        assert!(load("document.body.append(m);") >= 4, "an image in the document");
    }

    /// A layout provider whose inputs change only when the test says so.
    struct SteadyLayout(std::sync::Arc<std::sync::atomic::AtomicUsize>, std::sync::Arc<std::sync::atomic::AtomicU64>);
    impl LayoutProvider for SteadyLayout {
        fn layout(&self, _: &Document, _: &std::collections::HashMap<NodeId, (f32, f32)>) -> Box<dyn PageLayout> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Box::new(NoBoxes)
        }
        fn viewport_scroll(&self) -> (f32, f32) {
            (0.0, 0.0)
        }
        fn generation(&self) -> u64 {
            self.1.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    /// A layout lasts from one task to the next while neither the
    /// document nor what the embedder lays it out with changed: a page
    /// that reads a size on every click (or timer tick) is laid out once.
    #[test]
    fn a_layout_is_kept_across_tasks_until_something_changes() {
        use std::sync::atomic::Ordering::Relaxed;
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let generation = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(7));
        let provider = SteadyLayout(std::sync::Arc::clone(&count), std::sync::Arc::clone(&generation));
        let opts = ScriptOptions { layout: Some(LayoutHandle(std::sync::Arc::new(provider))), ..ScriptOptions::default() };
        let mut doc = chrominos_html::parse_with_scripting(
            "<div id=b>read</div><div id=w>write</div><p id=p>t</p><script>
               document.getElementById('b').onclick = () => document.body.offsetWidth;
               document.getElementById('w').onclick = () => { document.getElementById('p').textContent += '!'; document.body.offsetWidth; };
               setTimeout(() => {}, 10);
             </script>",
            true,
        );
        let (report, s) = start_session(&mut doc, None, &opts);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let s = s.unwrap();
        let (b, w) = (by_id(&doc, "b"), by_id(&doc, "w"));
        let click = |doc: &mut Document, target| {
            s.dispatch(doc, UserInput::Click { target, x: 1.0, y: 1.0 });
            count.load(Relaxed)
        };
        let first = click(&mut doc, b);
        assert_eq!(click(&mut doc, b), first, "nothing changed between the tasks");
        assert_eq!(click(&mut doc, b), first);
        assert_eq!(click(&mut doc, w), first + 1, "the script changed the document");
        assert_eq!(click(&mut doc, b), first + 1, "and that layout is kept in turn");
        // The embedder changes the document (the user types, say).
        let p = by_id(&doc, "p");
        doc.append_text(p, "?");
        assert_eq!(click(&mut doc, b), first + 2);
        assert_eq!(click(&mut doc, b), first + 2);
        // The embedder's own inputs change (a resize, a scroll, an image).
        generation.fetch_add(1, Relaxed);
        assert_eq!(click(&mut doc, b), first + 3);
        assert_eq!(click(&mut doc, b), first + 3);
    }

    #[test]
    fn workers_inherit_their_owners_time_limits() {
        let html = "<p id=out>-</p><script>
            const src = 'onmessage = () => { const end = Date.now() + 2500; while (Date.now() < end); postMessage(\"done\"); };';
            const w = new Worker(URL.createObjectURL(new Blob([src])));
            w.onmessage = (e) => { document.getElementById('out').textContent = e.data; };
            w.postMessage(1);
          </script>";
        let run = |opts: &ScriptOptions| {
            let mut doc = chrominos_html::parse_with_scripting(html, true);
            let (_, s) = start_session(&mut doc, None, opts);
            let s = s.unwrap();
            let deadline = Instant::now() + Duration::from_secs(8);
            while doc.text_content(by_id(&doc, "out")) == "-" && Instant::now() < deadline {
                let o = s.poll(&mut doc);
                std::thread::sleep(o.wake_in.unwrap_or(Duration::from_millis(20)).min(Duration::from_millis(50)));
            }
            doc.text_content(by_id(&doc, "out"))
        };
        let window =
            ScriptOptions { script_budget: Duration::from_secs(30), page_budget: Duration::from_secs(120), ..ScriptOptions::default() };
        assert_eq!(run(&window), "done");
        assert_eq!(run(&ScriptOptions::default()), "-", "headless limits still stop it");
    }

    /// After load, a worker computes alongside its page: the page's tasks
    /// (and the window waiting on them) are not held up by a busy worker.
    /// Taobao's slider page hung while its worker computed.
    #[test]
    fn a_busy_worker_does_not_block_its_page() {
        let html = "<button id=b>go</button><p id=out>-</p><script>
            const src = 'onmessage = () => { const end = Date.now() + 1500; while (Date.now() < end); postMessage(\"done\"); };';
            const w = new Worker(URL.createObjectURL(new Blob([src])));
            const out = document.getElementById('out');
            w.onmessage = (e) => { out.textContent += e.data; };
            document.getElementById('b').onclick = () => { w.postMessage(1); setTimeout(() => { out.textContent += 'tick,'; }, 100); };
          </script>";
        let mut doc = chrominos_html::parse_with_scripting(html, true);
        let window =
            ScriptOptions { script_budget: Duration::from_secs(30), page_budget: Duration::from_secs(120), ..ScriptOptions::default() };
        let (_, s) = start_session(&mut doc, None, &window);
        let s = s.unwrap();
        let b = by_id(&doc, "b");
        s.dispatch(&mut doc, UserInput::Click { target: b, x: 0.0, y: 0.0 });
        // The text before any poll: on a loaded machine the timer may be
        // due by the first one.
        let (mut longest, mut seen) = (Duration::ZERO, vec![doc.text_content(by_id(&doc, "out"))]);
        let deadline = Instant::now() + Duration::from_secs(8);
        while !doc.text_content(by_id(&doc, "out")).ends_with("done") && Instant::now() < deadline {
            let t = Instant::now();
            let o = s.poll(&mut doc);
            longest = longest.max(t.elapsed());
            let text = doc.text_content(by_id(&doc, "out"));
            if seen.last() != Some(&text) {
                seen.push(text);
            }
            std::thread::sleep(o.wake_in.unwrap_or(Duration::from_millis(20)).min(Duration::from_millis(20)));
        }
        assert_eq!(seen, ["-", "-tick,", "-tick,done"], "the page's timer ran while the worker was busy");
        assert!(longest < Duration::from_millis(500), "no poll waited for the worker: {longest:?}");
    }

    #[test]
    fn stylesheet_links_fire_load_and_error() {
        let base = serve(3);
        let (doc, r) = run_at(
            "<head><link rel=stylesheet href=/json></head><body><script>             const out = (s) => document.body.append(s + ';');             document.querySelector('link').addEventListener('load', () => out('parser'));             const add = (rel, href, name) => {               const l = document.createElement('link'); l.rel = rel; l.href = href;               l.onload = () => out(name + ' load'); l.onerror = () => out(name + ' error');               document.head.appendChild(l);             };             add('stylesheet', '/echo', 'sheet'); add('stylesheet', '/missing', 'missing'); add('icon', '/x', 'icon');             window.addEventListener('load', () => out('window'));             out('sync');             </script>",
            &base,
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let out = output(&doc);
        let events: Vec<&str> = out.split(';').filter(|s| !s.is_empty()).collect();
        assert_eq!(events[0], "sync", "events are fired in later tasks: {out}");
        assert!(events.iter().position(|e| *e == "parser") < events.iter().position(|e| *e == "window"), "{out}");
        for e in ["sheet load", "missing error"] {
            assert!(events.contains(&e), "{e} in {out}");
        }
        assert!(!out.contains("icon"), "only stylesheets load: {out}");
    }

    #[test]
    fn pointer_moves_presses_and_releases_fire_ui_events_in_order() {
        // UI Events §3.4/§3.5 and Pointer Events: boundary events as the
        // hovered element changes (pointer before mouse; leave outward,
        // enter inward), moves with buttons and movement, and a drag from
        // one element to another clicking their common ancestor only.
        let mut doc = chrominos_html::parse_with_scripting(
            r#"<body><div id=p><span id=a>a</span><span id=b>b</span></div><p id=out></p><script>
              const [p, a, b, out] = ['p', 'a', 'b', 'out'].map((id) => document.getElementById(id));
              const name = (n) => (n && n.id) || (n === document.body ? 'body' : n ? n.nodeName : 'null');
              for (const t of ['pointerover', 'pointerenter', 'pointerout', 'pointerleave', 'mouseover', 'mouseenter', 'mouseout', 'mouseleave',
                'pointermove', 'mousemove', 'pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click', 'dblclick']) {
                for (const el of [p, a, b]) el.addEventListener(t, (e) => {
                  if (e.currentTarget !== e.target && !/enter|leave/.test(t)) return; // each event once, at its target
                  let s = t + '@' + name(e.currentTarget);
                  if (/over|out|enter|leave/.test(t)) s += '<' + name(e.relatedTarget);
                  if (/move/.test(t)) s += ':' + e.buttons + ',' + e.movementX;
                  if (/down|up|click/.test(t) && !/pointer/.test(t)) s += '#' + e.detail;
                  if (!e.isTrusted) s += '!untrusted';
                  out.textContent += s + ' ';
                });
              }
            </script>"#,
            true,
        );
        let (_, s) = start_session(&mut doc, None, &ScriptOptions::default());
        let s = s.unwrap();
        let (a, b) = (by_id(&doc, "a"), by_id(&doc, "b"));
        // What the listeners wrote since the last look.
        let seen = std::cell::Cell::new(0);
        let new_text = |doc: &Document| {
            let all = doc.text_content(by_id(doc, "out"));
            let fresh = all[seen.get()..].trim().to_owned();
            seen.set(all.len());
            fresh
        };
        let step = |doc: &mut Document, input: UserInput| {
            s.dispatch(doc, input);
            new_text(doc)
        };
        assert_eq!(
            step(&mut doc, UserInput::PointerMove { target: Some(a), x: 5.0, y: 5.0, buttons: 0, moved: true }),
            "pointerover@a<null pointerenter@p<null pointerenter@a<null mouseover@a<null mouseenter@p<null mouseenter@a<null pointermove@a:0,0 mousemove@a:0,0"
        );
        assert_eq!(
            step(&mut doc, UserInput::PointerMove { target: Some(b), x: 25.0, y: 5.0, buttons: 0, moved: true }),
            "pointerout@a<b pointerleave@a<b pointerover@b<a pointerenter@b<a mouseout@a<b mouseleave@a<b mouseover@b<a mouseenter@b<a pointermove@b:0,20 mousemove@b:0,20"
        );
        assert_eq!(step(&mut doc, UserInput::PointerDown { target: b, x: 25.0, y: 5.0 }), "pointerdown@b mousedown@b#1");
        // A drag back to a: moves carry the pressed button.
        assert_eq!(
            step(&mut doc, UserInput::PointerMove { target: Some(a), x: 6.0, y: 5.0, buttons: 1, moved: true }),
            "pointerout@b<a pointerleave@b<a pointerover@a<b pointerenter@a<b mouseout@b<a mouseleave@b<a mouseover@a<b mouseenter@a<b pointermove@a:1,-19 mousemove@a:1,-19"
        );
        let up = s.dispatch(&mut doc, UserInput::PointerUp { target: a, x: 6.0, y: 5.0 });
        assert!(!up.default_allowed, "pressed on b, released on a: no default action");
        assert_eq!(new_text(&doc), "pointerup@a mouseup@a#1 click@p#1", "click goes to the common ancestor");
        // Two quick clicks at one place: detail counts, then dblclick.
        s.dispatch(&mut doc, UserInput::PointerDown { target: a, x: 6.0, y: 5.0 });
        assert!(s.dispatch(&mut doc, UserInput::PointerUp { target: a, x: 6.0, y: 5.0 }).default_allowed);
        s.dispatch(&mut doc, UserInput::PointerDown { target: a, x: 6.0, y: 5.0 });
        s.dispatch(&mut doc, UserInput::PointerUp { target: a, x: 6.0, y: 5.0 });
        assert_eq!(
            new_text(&doc),
            "pointerdown@a mousedown@a#1 pointerup@a mouseup@a#1 click@a#1 pointerdown@a mousedown@a#2 pointerup@a mouseup@a#2 click@a#2 dblclick@a#2"
        );
        // Leaving the document.
        assert_eq!(
            step(&mut doc, UserInput::PointerMove { target: None, x: 0.0, y: 0.0, buttons: 0, moved: false }),
            "pointerout@a<null pointerleave@a<null pointerleave@p<null mouseout@a<null mouseleave@a<null mouseleave@p<null"
        );
    }

    #[test]
    fn binary_bodies_cross_the_network_byte_for_byte() {
        // A protobuf-style POST (reCAPTCHA's reload is one) must reach the
        // server as the same bytes; a binary answer must reach the script
        // as the same bytes. Both went through UTF-8 text and came out with
        // U+FFFD in place of the bytes that are not UTF-8.
        let base = serve(6);
        let mut doc = chrominos_html::parse_with_scripting(
            r#"<body><script>
              const out = [];
              const post = (body, type) => { const x = new XMLHttpRequest(); x.open('POST', '/hex', false); if (type) x.setRequestHeader('content-type', type); x.send(body); return x.responseText; };
              out.push(post(new Uint8Array([0, 255, 128, 65]), 'application/x-protobuffer'));
              out.push(post(new Uint8Array([9, 0xc3, 0x28, 7]).subarray(1, 3).buffer.slice(1, 3)));
              out.push(post(new Blob([new Uint8Array([0xfe, 1])], { type: 'x/y' })));
              out.push(post('é'));
              // FormData: multipart with the boundary in the content type.
              const fd = new FormData(); fd.append('k', 'v');
              const [hex, type] = post(fd).split('|');
              const b = type.split('boundary=')[1];
              const sent = hex.match(/../g).map((h) => String.fromCharCode(parseInt(h, 16))).join('');
              out.push(type.startsWith('multipart/form-data; boundary=----WebKitFormBoundary') && sent === `--${b}\r\nContent-Disposition: form-data; name="k"\r\n\r\nv\r\n--${b}--\r\n`);
              const x = new XMLHttpRequest(); x.open('GET', '/bin', false); x.responseType = 'arraybuffer'; x.send();
              out.push([...new Uint8Array(x.response)].join('.'));
              document.body.append(out.join(' '));
            </script>"#,
            true,
        );
        let r = run_scripts(&mut doc, Some(&Url::parse(&base).unwrap()), &ScriptOptions::default());
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(
            output(&doc).trim(),
            "00ff8041|application/x-protobuffer c328| fe01|x/y c3a9|text/plain;charset=UTF-8 true 239.187.191.0.255.128.65"
        );
    }

    #[test]
    fn network_waits_do_not_count_against_the_script_limit() {
        let base = serve(1);
        let opts = ScriptOptions { script_budget: Duration::from_millis(100), ..ScriptOptions::default() };
        let mut doc = chrominos_html::parse_with_scripting(
            "<body><script>             const x = new XMLHttpRequest(); x.open('GET', '/slow', false); x.send();             document.body.append(x.responseText);             </script>",
            true,
        );
        let r = run_scripts(&mut doc, Some(&Url::parse(&base).unwrap()), &opts);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(output(&doc), "late");
        assert!(r.eval_time < Duration::from_millis(300), "the 400 ms wait is not script time: {:?}", r.eval_time);
    }

    #[test]
    fn scripts_inserted_after_load_do_not_block() {
        let base = serve(1);
        let mut doc = chrominos_html::parse_with_scripting(
            "<button id=b>go</button><p id=out>-</p><script>
               document.getElementById('b').onclick = () => {
                 const s = document.createElement('script'); s.src = '/slow.js';
                 s.onload = () => { document.getElementById('out').textContent += '+'; };
                 document.head.appendChild(s);
               };
             </script>",
            true,
        );
        let (_, s) = start_session(&mut doc, Some(&Url::parse(&base).unwrap()), &ScriptOptions::default());
        let s = s.unwrap();
        let b = by_id(&doc, "b");
        let t = Instant::now();
        let o = s.dispatch(&mut doc, UserInput::Click { target: b, x: 0.0, y: 0.0 });
        assert!(t.elapsed() < Duration::from_millis(300), "the click waited for the script: {:?}", t.elapsed());
        assert_eq!(o.wake_in, Some(NET_POLL), "a script is loading");
        let deadline = Instant::now() + Duration::from_secs(5);
        while doc.text_content(by_id(&doc, "out")) == "-" && Instant::now() < deadline {
            std::thread::sleep(NET_POLL);
            let p = Instant::now();
            s.poll(&mut doc);
            assert!(p.elapsed() < Duration::from_millis(300), "a poll waited for the script");
        }
        assert_eq!(doc.text_content(by_id(&doc, "out")), "ran+", "it ran, then fired load");
    }

    #[test]
    fn document_cookie_uses_the_cookie_jar() {
        let (doc, r) = run_at(
            "<body><script>\
             document.cookie = 'jsa=1; path=/';\
             document.cookie = 'jsb=2; path=/; max-age=60';\
             document.cookie = 'jsa=3; path=/';\
             document.cookie = 'gone=x; path=/; max-age=0';\
             document.cookie = 'h=1; path=/; HttpOnly';\
             document.body.append(document.cookie);\
             </script>",
            "https://jar.test/page",
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(output(&doc), "jsa=3; jsb=2", "replaced in place, expired dropped, HttpOnly refused");
        let url = Url::parse("https://jar.test/next").unwrap();
        assert_eq!(chrominos_net::cookies::header_for(&url).as_deref(), Some("jsa=3; jsb=2"), "sent with the next request");
    }

    #[test]
    fn mutation_observers_get_records_in_a_microtask() {
        let (doc, r) = run("<body><div id=root><p id=p class=a>x</p></div><script>\
             const log = [];\
             const root = document.getElementById('root'), p = document.getElementById('p');\
             const mo = new MutationObserver((recs, obs) => {\
               log.push(obs === mo);\
               for (const m of recs) log.push(m.type + ':' + (m.target.id || m.target.nodeName) + ':' + (m.attributeName || '') + ':' + m.oldValue + ':+' + m.addedNodes.length + '-' + m.removedNodes.length);\
             });\
             mo.observe(root, { childList: true, subtree: true, attributes: true, attributeOldValue: true, characterData: true, characterDataOldValue: true, attributeFilter: ['class', 'title'] });\
             p.className = 'b';\
             p.setAttribute('data-x', '1');\
             p.firstChild.data = 'y';\
             root.appendChild(document.createElement('span'));\
             p.remove();\
             root.innerHTML = '<i></i><b></b>';\
             log.push('sync:' + log.length);\
             const other = new MutationObserver(() => log.push('never'));\
             other.observe(document.body, { attributes: true });\
             other.disconnect();\
             document.body.setAttribute('title', 't');\
             const taken = new MutationObserver(() => log.push('taken too'));\
             taken.observe(document.body, { attributes: true });\
             document.body.setAttribute('lang', 'en');\
             log.push('took:' + taken.takeRecords().length);\
             let bad = 'no error'; try { mo.observe(root, {}); } catch (e) { bad = e.name; }\
             log.push(bad);\
             setTimeout(() => { const o = document.createElement('output'); o.textContent = log.join(' '); document.body.append(o); }, 0);\
             </script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(
            output(&doc),
            "sync:0 took:1 TypeError true attributes:p:class:a:+0-0 characterData:#text::x:+0-0 childList:root::null:+1-0 childList:root::null:+0-1 childList:root::null:+2-1",
            "filtered attribute records with old values, text, insertion, removal, innerHTML; disconnect and takeRecords"
        );
    }

    #[test]
    fn crypto_random_values_and_uuids() {
        let (doc, r) = run("<body><script>\
             const a = crypto.getRandomValues(new Uint8Array(32)), b = crypto.getRandomValues(new Uint32Array(8));\
             const u = crypto.randomUUID();\
             let e1 = '', e2 = '';\
             try { crypto.getRandomValues(new Float32Array(2)); } catch (e) { e1 = e.name; }\
             try { crypto.getRandomValues(new Uint8Array(65537)); } catch (e) { e2 = e.name; }\
             document.body.append([a.some(x => x) && b.some(x => x), a.join() !== crypto.getRandomValues(new Uint8Array(32)).join(),\
               /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(u), e1, e2].join(' '));\
             </script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(output(&doc), "true true true TypeMismatchError QuotaExceededError");
    }

    /// Polls `session` until `output` is non-empty (or 10 s pass).
    fn poll_output(session: &ScriptSession, doc: &mut Document) -> String {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            session.poll(doc);
            let out = output(doc);
            if !out.is_empty() {
                return out;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        String::new()
    }

    #[test]
    fn same_origin_windows_share_built_ins_and_cross_origin_ones_throw() {
        // As Chrome answers (recorded on a local page): a blank iframe's
        // window gives working `JSON`/`String`; a cross-origin one throws
        // SecurityError for them but allows `postMessage`, `closed`,
        // `length`, `self`, `frames`, and answers `then` with undefined.
        let page = r#"<pre id=o></pre><iframe id=a></iframe><iframe id=b src="https://other.test/"></iframe><script>
          const t = (f) => { try { return String(f()); } catch (e) { return e.name; } };
          const a = document.getElementById('a').contentWindow, b = document.getElementById('b').contentWindow;
          document.getElementById('o').textContent = [t(() => a.JSON.parse('{"x":1}').x), t(() => a.String(5) + 1), t(() => a.Math.max(1, 2)),
            t(() => b.JSON), t(() => b.then), t(() => typeof b.postMessage), t(() => b.closed), t(() => b.length), t(() => b.frames === b),
            t(() => b.self === b), t(() => b.document), t(() => b.foo), t(() => { b.location = 'about:blank'; return 'set'; })].join(' | ');
          </script>"#;
        let mut doc = chrominos_html::parse_with_scripting(page, true);
        let base = Url::parse("https://example.test/").unwrap();
        let r = run_scripts(&mut doc, Some(&base), &ScriptOptions::default());
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let pre = doc.first_child(doc.body().unwrap()).unwrap();
        assert_eq!(
            doc.text_content(pre),
            "1 | 51 | 2 | SecurityError | undefined | function | false | 0 | true | true | SecurityError | SecurityError | set"
        );

        // From inside a frame: `parent` by the embedding page's origin.
        for (parent, want) in [("https://example.test", "1"), ("https://other.test", "SecurityError")] {
            let mut doc = chrominos_html::parse_with_scripting(
                r#"<pre id=o></pre><script>
                try { document.getElementById('o').textContent = parent.JSON.parse('1'); } catch (e) { document.getElementById('o').textContent = e.name; }
                </script>"#,
                true,
            );
            let opts = ScriptOptions { framed: true, parent_origin: Some(parent.into()), ..ScriptOptions::default() };
            run_scripts(&mut doc, Some(&base), &opts);
            let pre = doc.first_child(doc.body().unwrap()).unwrap();
            assert_eq!(doc.text_content(pre), want, "parent {parent}");
        }
    }

    #[test]
    fn media_events_autoplay_policy_and_link_sheets_follow_chrome() {
        // Expected output recorded from Chrome 158 (headless, no user
        // gesture): unmuted play() is refused by the autoplay policy, a
        // source fails as unsupported (loadstart, then error code 4), a
        // muted play() without a source stays pending, and a data: sheet is
        // readable on insertion with its load event in a later task.
        let mut doc = chrominos_html::parse_with_scripting(
            r#"<!doctype html><pre id=o></pre><script>
const log = [];
const out = () => { document.getElementById('o').textContent = log.join(' | '); };
const v = document.createElement('video');
for (const t of ['loadstart', 'error', 'abort', 'emptied', 'play', 'pause', 'volumechange']) v.addEventListener(t, () => { log.push('v:' + t + ':' + v.networkState + ':' + (v.error && v.error.code)); out(); });
v.src = 'missing.mp4';
v.play().then(() => { log.push('play ok'); out(); }, (e) => { log.push('play ' + e.name); out(); });
const v2 = document.createElement('video');
v2.play().then(() => {}, (e) => { log.push('v2 ' + e.name); out(); });
// Baidu-style loader: poll link.sheet.
const l = document.createElement('link');
l.rel = 'stylesheet'; l.href = 'data:text/css,b{}';
l.onload = () => { log.push('link load ' + (l.sheet !== null)); out(); };
document.head.appendChild(l);
log.push('sync sheet ' + (l.sheet !== null));
const st = document.createElement('style'); st.textContent = 'i{}'; document.head.appendChild(st);
log.push('sheets ' + document.styleSheets.length);
const m = document.createElement('video'); m.muted = true; m.src = 'missing.mp4';
m.play().then(() => { log.push('m ok'); out(); }, (e) => { log.push('m ' + e.name + ' ' + m.paused); out(); });
const m2 = document.createElement('video'); m2.muted = true;
m2.play().then(() => {}, (e) => { log.push('m2 ' + e.name); out(); });
setTimeout(() => { log.push('t ' + v.networkState + ' ' + v.paused + ' ' + (v.error && v.error.code)); out(); }, 500);
out();
</script>"#,
            true,
        );
        let base = Url::parse("https://example.test/").unwrap();
        let r = run_scripts(&mut doc, Some(&base), &ScriptOptions::default());
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let pre = doc.first_child(doc.body().unwrap()).unwrap();
        assert_eq!(
            doc.text_content(pre),
            "sync sheet true | sheets 2 | play NotAllowedError | v2 NotAllowedError | link load true | v:loadstart:2:null | v:error:3:4 | m NotSupportedError false | t 3 true 4"
        );
    }

    #[test]
    fn empty_or_invalid_script_src_fires_error_without_fetching() {
        // HTML §4.12.1.1: an empty `src` must not fetch the page itself
        // (Taobao inserted one and Chrominos ran its HTML as script).
        let mut doc = chrominos_html::parse_with_scripting(
            r#"<body><script>const log = (m) => { const p = document.createElement('p'); p.textContent = m; document.body.append(p); };</script>
            <script src="" onerror="log('empty:error')">log('empty:ran')</script>
            <script src="https://[bad" onerror="log('invalid:error')">log('invalid:ran')</script>
            <script>const s = document.createElement('script'); s.src = ''; s.onerror = () => log('inserted:error'); document.body.append(s);</script>"#,
            true,
        );
        let base = Url::parse("https://unreachable.invalid/").unwrap();
        let report = run_scripts(&mut doc, Some(&base), &ScriptOptions::default());
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(output(&doc).split_whitespace().collect::<String>(), "empty:errorinvalid:errorinserted:error");
    }

    #[test]
    fn workers_have_canvas_geometry_and_image_data_but_no_context() {
        // As in Chrome: DOMMatrix, ImageData, Path2D and createImageBitmap
        // exist in a worker; CanvasRenderingContext2D and canvas elements do not.
        let mut doc = chrominos_html::parse_with_scripting(
            r#"<body><script>
            const src = `postMessage([typeof CanvasRenderingContext2D, typeof HTMLCanvasElement,
              new DOMMatrix([2, 0, 0, 2, 1, 1]).translate(1, 1).toString(), new ImageData(2, 2).data.length,
              typeof Path2D, typeof createImageBitmap, typeof CSSStyleSheet, typeof MediaError, typeof Audio].join(' '));`;
            const w = new Worker(URL.createObjectURL(new Blob([src])));
            w.onmessage = (e) => {
              const p = document.createElement('p');
              p.textContent = e.data;
              document.body.append(p);
            };
            </script>"#,
            true,
        );
        let base = Url::parse("https://example.test/").unwrap();
        let (report, session) = start_session(&mut doc, Some(&base), &ScriptOptions::default());
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let session = session.expect("a live session");
        assert_eq!(
            poll_output(&session, &mut doc),
            "undefined undefined matrix(2, 0, 0, 2, 3, 3) 16 function function undefined undefined undefined"
        );
    }

    #[test]
    fn worker_answers_beat_load_timeouts() {
        // Virtual time must not run a page's timeout for a worker's answer
        // out before the worker (on the wall clock) could reply: the
        // answer comes first, as in Chrome. Also through a port the worker
        // handed over (reCAPTCHA's RPC channel).
        let mut doc = chrominos_html::parse_with_scripting(
            r#"<body><script>
            const src = `
              const ch = new MessageChannel();
              ch.port1.onmessage = (e) => ch.port1.postMessage('pong ' + e.data);
              postMessage('setup', [ch.port2]);`;
            const w = new Worker(URL.createObjectURL(new Blob([src])));
            const log = (t) => document.body.append(t + ';');
            const timeout = setTimeout(() => log('timeout'), 1000);
            w.onmessage = (e) => {
              const port = e.ports[0];
              port.onmessage = (r) => { clearTimeout(timeout); log(r.data); };
              port.postMessage('ping');
            };
            </script>"#,
            true,
        );
        let base = Url::parse("https://example.test/").unwrap();
        let r = run_scripts(&mut doc, Some(&base), &ScriptOptions::default());
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(doc.text_content(doc.body().unwrap()).ends_with("pong ping;"));
    }

    #[test]
    fn workers_exchange_messages_and_ports() {
        let mut doc = chrominos_html::parse_with_scripting(
            r#"<body><script>
            const src = `
              importScripts('data:text/javascript,self.imported%3D1');
              onmessage = (e) => {
                if (e.data.port) { e.data.port.postMessage({ via: 'port', name: self.name }); return; }
                postMessage({ echo: e.data, bytes: new Uint8Array([1, 2, 3]), win: typeof window, doc: typeof document,
                  scope: self instanceof WorkerGlobalScope, imported: self.imported, loc: location.protocol });
              };`;
            const w = new Worker(URL.createObjectURL(new Blob([src], { type: 'text/javascript' })), { name: 'w1' });
            const out = [];
            const ch = new MessageChannel();
            ch.port1.onmessage = (e) => {
              out.push(e.data.via + ':' + e.data.name);
              let e1 = '';
              try { new Worker('https://other.test/w.js'); } catch (err) { e1 = err.name; }
              const p = document.createElement('p');
              p.textContent = out.join(' | ') + ' | ' + e1;
              document.body.append(p);
            };
            w.onmessage = (e) => {
              const d = e.data;
              out.push([d.echo.m.get('k'), d.echo.m.size, d.bytes instanceof Uint8Array, d.bytes.join('-'), d.win, d.doc, d.scope, d.imported, d.loc].join(','));
              w.postMessage({ port: ch.port2 }, [ch.port2]);
            };
            w.postMessage({ m: new Map([['k', 'v']]) });
            </script>"#,
            true,
        );
        let base = Url::parse("https://example.test/").unwrap();
        let (report, session) = start_session(&mut doc, Some(&base), &ScriptOptions::default());
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let session = session.expect("a live session");
        assert_eq!(poll_output(&session, &mut doc), "v,1,true,1-2-3,undefined,undefined,true,1,blob: | port:w1 | SecurityError");
    }

    #[test]
    fn worker_load_failures_fire_error_and_terminate_stops_it() {
        let mut doc = chrominos_html::parse_with_scripting(
            r#"<body><script>
            const w = new Worker('http://127.0.0.1:9/missing.js');
            w.onerror = () => {
              const t = new Worker('data:text/javascript,setInterval(()=>postMessage(1),1)');
              let n = 0;
              t.onmessage = () => { n++; t.terminate(); setTimeout(() => { const p = document.createElement('p'); p.textContent = 'error, ' + n; document.body.append(p); }, 50); };
            };
            </script>"#,
            true,
        );
        let base = Url::parse("http://127.0.0.1:9/").unwrap();
        let (_, session) = start_session(&mut doc, Some(&base), &ScriptOptions::default());
        assert_eq!(poll_output(&session.unwrap(), &mut doc), "error, 1");
    }

    #[test]
    fn structured_clone_keeps_types_and_shared_references() {
        let (doc, r) = run("<body><script>\
             const shared = { n: 1 }; const buf = new Uint16Array([5, 6]);\
             const src = { a: [shared, shared], d: new Date(5), s: new Set([1]), u: undefined, nan: NaN, big: 10n, buf, re: /x/g };\
             src.self = src;\
             const c = structuredClone(src);\
             let err = ''; try { structuredClone({ f() {} }); } catch (e) { err = e.name; }\
             document.body.append([c.a[0] === c.a[1], c.a[0] !== shared, c.d.getTime(), c.s.has(1), 'u' in c && c.u === undefined,\
               Number.isNaN(c.nan), typeof c.big, c.buf instanceof Uint16Array && c.buf.join(), c.re.flags, c.self === c, err,\
               btoa('hi\\xff'), atob('aGn/') === 'hi\\xff'].join(' '));\
             </script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(output(&doc), "true true 5 true true true bigint 5,6 g true DataCloneError aGn/ true");
    }

    #[test]
    fn message_channels_deliver_between_ports() {
        let (doc, r) = run("<body><script>\
             const log = [];\
             const ch = new MessageChannel();\
             ch.port2.addEventListener('message', (e) => log.push('listener:' + e.data.n));\
             ch.port1.postMessage({ n: 1 });\
             ch.port2.onmessage = (e) => { log.push('onmessage:' + e.data.n); if (e.data.n === 1) e.target.postMessage({ n: 2 }); };\
             ch.port1.onmessage = (e) => log.push('back:' + e.data.n);\
             const relay = new MessageChannel();\
             window.addEventListener('message', (e) => { log.push('window:' + e.data + ':' + e.ports.length); e.ports[0].postMessage('via port'); });\
             relay.port1.onmessage = (e) => log.push(e.data);\
             window.postMessage('hello', '*', [relay.port2]);\
             log.push('sync:' + log.length);\
             setTimeout(() => setTimeout(() => { const o = document.createElement('output'); o.textContent = log.join(' '); document.body.append(o); }, 10), 10);\
             </script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(output(&doc), "sync:0 listener:1 onmessage:1 window:hello:1 back:2 via port");
    }

    #[test]
    fn svg_elements_keep_the_case_of_names() {
        // DOM §4.5, §4.9: names are lower-cased on HTML elements only
        // (`viewBox` set by script scales the picture; answers from Chrome).
        let (doc, r) = run("<body><div id=h></div><script>\
            const NS = 'http://www.w3.org/2000/svg';\
            const s = document.createElementNS(NS, 'svg'); s.setAttribute('viewBox', '0 0 36 36');\
            const c = document.createElementNS(NS, 'clipPath'); c.setAttribute('clipPathUnits', 'userSpaceOnUse'); s.append(c);\
            const h = document.getElementById('h'); h.setAttribute('DATA-X', '1');\
            const d = document.createElement('div'); d.innerHTML = '<svg viewBox=\"0 0 1 1\"><foreignObject><p></p></foreignObject></svg>';\
            const p = d.querySelector('p'); p.setAttribute('viewBox', 'x');\
            document.body.append([s.getAttribute('viewBox'), s.getAttribute('viewbox'), s.attributes[0].name, c.localName, c.hasAttribute('clipPathUnits'),\
              h.getAttribute('data-x'), h.attributes[1].name, d.firstChild.hasAttribute('viewBox'), p.attributes[0].name].join(' '));\
            </script>");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(output(&doc), "0 0 36 36  viewBox clipPath true 1 data-x true viewbox");
    }

    #[test]
    fn documents_without_scripts_have_no_session() {
        let mut doc = chrominos_html::parse_with_scripting("<p>static", true);
        assert!(start_session(&mut doc, None, &ScriptOptions::default()).1.is_none());
        assert_eq!(doc.text_content(doc.root()), "static");
    }

    #[test]
    fn deep_recursion_is_an_error_not_a_crash() {
        // Recursion through host calls and native `then`, on a 2 MB test
        // thread: must throw, not overflow the native stack.
        let (doc, r) = run("<body><script>\
            function f() { return Promise.resolve().then.call(Promise.resolve(), () => {}) && document.createElement('a') && f(); }\
            try { f(); } catch (e) { document.body.append(e.name); }\
            (function g() { [1].forEach(g); })();\
            </script><script>document.body.append('|after');</script>");
        assert!(r.errors.iter().any(|e| e.contains("RangeError")), "{:?}", r.errors);
        assert_eq!(output(&doc), "RangeError|after");
    }
}
