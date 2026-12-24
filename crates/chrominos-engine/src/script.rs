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
    /// In a frame whose parent runs scripts (V8, ADR-0070): the parent's
    /// origin. A document of that origin does not run its scripts here:
    /// they run in a realm of the parent's runtime once the parent holds
    /// the document.
    pub(crate) static JOIN_PARENT: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// On a frame's loader thread: how deeply the frame is nested (the
    /// page loading knows it is a frame before its own frames start).
    pub(crate) static FRAME_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The sandboxing flags of the document being loaded.
    pub(crate) static SANDBOX: std::cell::Cell<chrominos_js::Sandbox> = const { std::cell::Cell::new(chrominos_js::Sandbox {
        no_scripts: false,
        opaque_origin: false,
        no_forms: false,
        no_popups: false,
        no_top_navigation: false,
        top_navigation_by_user: false,
    }) };
    /// Loading an `about:srcdoc` document.
    pub(crate) static SRCDOC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Loading a document into a window script or a link opened
    /// (`chrominos_js::popup`): its id.
    pub(crate) static POPUP: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    /// The `Referer` the document being loaded was requested with
    /// (`document.referrer`).
    pub(crate) static DOC_REFERRER: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Whether the document at `url`, loading on this thread, leaves its
/// scripts to its parent's runtime (see [`JOIN_PARENT`]).
pub(crate) fn joins_parent(url: Option<&Url>) -> bool {
    let Some(url) = url.filter(|u| matches!(u.scheme(), "http" | "https")) else { return false };
    chrominos_js::same_origin_frames() && JOIN_PARENT.with(|p| p.borrow().as_deref() == Some(url.origin().ascii_serialization().as_str()))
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

/// Whether the page loading on this thread is shown and usable before its
/// `load` (NFR-PERF-27): a tab's page, not a frame's, in the window.
/// `CHROMINOS_EARLY=0` turns it off, to compare.
pub(crate) fn hands_over_early() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let off = *OFF.get_or_init(|| std::env::var_os("CHROMINOS_EARLY").is_some_and(|v| v == "0"));
    !off && interactive_loads() && FRAME_DEPTH.with(std::cell::Cell::get) == 0
}

/// Runs `doc`'s scripts, printing console output and uncaught errors to
/// stderr (prefixed `[js]`). The returned session keeps the page's script
/// context alive for user input (SRS FR-JS-9).
/// Script time limits in the window, where a person waits on a real page.
/// Chrome stops no script; QuickJS runs page code several times slower
/// than V8, so security scripts that take a second in Chrome can pass the
/// load-time 2 s limit (Taobao's login identity check was cut off, and
/// with it the login). These limits still end a script that never stops.
pub(crate) const WINDOW_SCRIPT_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
pub(crate) const WINDOW_PAGE_BUDGET: std::time::Duration = std::time::Duration::from_secs(120);

/// A worker's limits in the window: it runs beside the page and holds
/// nothing up, and a security computation that takes a second in V8 can
/// take a minute here (Taobao's slider).
pub(crate) const WINDOW_WORKER_BUDGETS: (std::time::Duration, std::time::Duration) =
    (std::time::Duration::from_secs(600), std::time::Duration::from_secs(3600));

/// A window limit, unless `var` gives one in seconds
/// (`CHROMINOS_SCRIPT_LIMIT`, `CHROMINOS_PAGE_SCRIPT_LIMIT`): for telling
/// a slow script from one that never ends.
fn window_limit(var: &str, default: std::time::Duration) -> std::time::Duration {
    std::env::var(var).ok().and_then(|v| v.trim().parse::<u64>().ok()).map_or(default, std::time::Duration::from_secs)
}

/// `source` is the document's HTML: with it the document is parsed again
/// as its scripts run, so `document.write` lands where the parser is.
pub fn run(doc: &mut Document, source: Option<&str>, base: Option<&Url>, viewport: Viewport, layout: chrominos_js::LayoutHandle, media: chrominos_media::Media, progress: Option<chrominos_js::Progress>) -> Ran {
    let interactive = INTERACTIVE.load(std::sync::atomic::Ordering::Relaxed);
    let defaults = chrominos_js::ScriptOptions::default();
    let opts = chrominos_js::ScriptOptions {
        script_budget: if interactive { window_limit("CHROMINOS_SCRIPT_LIMIT", WINDOW_SCRIPT_BUDGET) } else { defaults.script_budget },
        page_budget: if interactive { window_limit("CHROMINOS_PAGE_SCRIPT_LIMIT", WINDOW_PAGE_BUDGET) } else { defaults.page_budget },
        virtual_time_ms: if interactive { 0.0 } else { chrominos_js::ScriptOptions::default().virtual_time_ms },
        viewport: (f64::from(viewport.width), f64::from(viewport.height)),
        echo_console: std::env::var("CHROMINOS_JS_LOG").map_or(true, |v| v != "0"),
        framed: FRAMED.with(|f| f.borrow().is_some()),
        window_name: FRAMED.with(|f| f.borrow().clone()).unwrap_or_default(),
        popup: POPUP.with(std::cell::Cell::get),
        referrer: DOC_REFERRER.with(|r| r.borrow().clone()),
        parent_origin: FRAME_PARENT.with(|f| f.borrow().clone()),
        sandbox: SANDBOX.with(std::cell::Cell::get),
        document_url: SRCDOC.with(std::cell::Cell::get).then(|| "about:srcdoc".to_owned()),
        layout: Some(layout),
        media: Some(media),
        progress,
        source: source.map(std::sync::Arc::from),
        // The tab's page loads its frames after the session has run: its
        // `load` waits for them. (A frame's page still fires its own at
        // once; its parent's `load` waits for that.)
        early: hands_over_early(),
        frames_delay_load: FRAME_DEPTH.with(std::cell::Cell::get) == 0,
        worker_budgets: interactive.then_some(WINDOW_WORKER_BUDGETS),
        ..chrominos_js::ScriptOptions::default()
    };
    let (report, session) = chrominos_js::start_session(doc, base, &opts);
    if opts.echo_console {
        eprintln!("[js] {}", report.summary());
    }
    Ran {
        session,
        navigation: report.navigation,
        messages: report.messages,
        scrolls: report.scrolls,
        popups: report.popups,
        names: report.names,
        load_deferred: report.load_deferred,
        early: report.early,
    }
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
    /// Windows script opened, navigated or closed during the load.
    pub popups: Vec<chrominos_js::popup::PopupRequest>,
    /// The window's `load` waits for the page's frames.
    pub load_deferred: bool,
    /// The page is in use before its `load` (NFR-PERF-27).
    pub early: bool,
    /// `window.name` set by script during the load.
    pub names: Vec<(Option<chrominos_dom::NodeId>, String)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A script task longer than the load-time 2 s limit runs to the end
    /// under the window's limits (Taobao's login identity check needs it).
    #[test]
    fn window_limits_let_slow_scripts_finish() {
        let html = "<body><script>const end = Date.now() + 2500; let n = 0; while (Date.now() < end) n++; document.body.textContent = 'done';</script>";
        let run = |opts: &chrominos_js::ScriptOptions| {
            let mut doc = chrominos_html::parse_with_scripting(html, true);
            let report = chrominos_js::run_scripts(&mut doc, None, opts);
            (doc.text_content(doc.body().unwrap()), report.errors)
        };
        let window = chrominos_js::ScriptOptions {
            script_budget: WINDOW_SCRIPT_BUDGET,
            page_budget: WINDOW_PAGE_BUDGET,
            ..chrominos_js::ScriptOptions::default()
        };
        assert_eq!(run(&window), ("done".to_owned(), Vec::<String>::new()));
        let (text, errors) = run(&chrominos_js::ScriptOptions::default());
        assert_ne!(text, "done");
        assert!(errors.iter().any(|e| e.contains("interrupted")), "{errors:?}");
    }
}
