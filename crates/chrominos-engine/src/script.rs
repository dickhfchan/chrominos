//! JavaScript in the page pipeline (SRS FR-JS-1, ADR-0010): parse with the
//! scripting flag on, run the document's scripts, then style and layout
//! the resulting DOM.

use crate::Viewport;
use chrominos_dom::Document;
use url::Url;

/// Whether pages run JavaScript. On by default; `CHROMINOS_JS=0` turns it
/// off (the parser's scripting flag follows, so `<noscript>` renders).
#[must_use]
pub fn enabled() -> bool {
    std::env::var("CHROMINOS_JS").map_or(true, |v| v != "0")
}

thread_local! {
    /// Set on a frame's loader thread: the document being loaded is in an
    /// `<iframe>` ([`crate::frames`]), so its `window.parent` is the
    /// embedding page.
    /// The frame's name (`<iframe name>`) when loading a framed document.
    pub(crate) static FRAMED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// In a frame: the embedding page's origin, serialised.
    pub(crate) static FRAME_PARENT: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

static INTERACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Makes page loads end at the document's `load` event, as a browser
/// window shows a page: timers, responses and scripts inserted afterwards
/// run in the live session while the page is shown and usable (Google's
/// module loader keeps fetching for seconds after `load`). Without it —
/// the default, for `render` and the Chrome comparisons — timers run to
/// 3000 virtual ms during the load, as under Chrome's
/// `--virtual-time-budget`, so both screenshots show the same state.
pub fn set_interactive_loads(on: bool) {
    INTERACTIVE.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether pages are shown in a window, where loads must not block.
pub(crate) fn interactive_loads() -> bool {
    INTERACTIVE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Runs `doc`'s scripts, printing console output and uncaught errors to
/// stderr (prefixed `[js]`). The returned session keeps the page's script
/// context alive for user input (SRS FR-JS-9).
pub fn run(doc: &mut Document, base: Option<&Url>, viewport: Viewport, layout: chrominos_js::LayoutHandle) -> Ran {
    let interactive = INTERACTIVE.load(std::sync::atomic::Ordering::Relaxed);
    let opts = chrominos_js::ScriptOptions {
        virtual_time_ms: if interactive { 0.0 } else { chrominos_js::ScriptOptions::default().virtual_time_ms },
        viewport: (f64::from(viewport.width), f64::from(viewport.height)),
        echo_console: std::env::var("CHROMINOS_JS_LOG").map_or(true, |v| v != "0"),
        framed: FRAMED.with(|f| f.borrow().is_some()),
        window_name: FRAMED.with(|f| f.borrow().clone()).unwrap_or_default(),
        parent_origin: FRAME_PARENT.with(|f| f.borrow().clone()),
        layout: Some(layout),
        ..chrominos_js::ScriptOptions::default()
    };
    let (report, session) = chrominos_js::start_session(doc, base, &opts);
    if opts.echo_console {
        eprintln!("[js] {}", report.summary());
    }
    Ran { session, navigation: report.navigation, messages: report.messages, scrolls: report.scrolls }
}

/// What running a document's scripts left for the page.
#[derive(Default)]
pub struct Ran {
    /// The live script context, if the document has scripts.
    pub session: Option<chrominos_js::ScriptSession>,
    /// A navigation asked for during the load.
    pub navigation: Option<chrominos_js::Navigation>,
    /// Messages posted to other windows during the load.
    pub messages: Vec<chrominos_js::OutMessage>,
    /// Scroll offsets script set on scroll containers during the load.
    pub scrolls: Vec<(chrominos_dom::NodeId, f32, f32)>,
}
