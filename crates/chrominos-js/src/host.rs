//! The host side of `__host(op, ...args)`: DOM operations on the
//! [`Document`] (nodes are passed as arena indices), console output and
//! bookkeeping for dynamically inserted scripts.
//!
//! Each op validates its arguments and returns `null`/`undefined` on bad
//! input instead of panicking: script input is untrusted.

use crate::engine::HostValue;
use chrominos_css::selectors::{Selector, parse_selector_list};
use chrominos_css::tokenizer::tokenize;
use chrominos_dom::{Attribute, Document, NodeData, NodeId};
use chrominos_style::DomElement;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use url::Url;

/// How far a change to the DOM reaches.
enum Reach {
    /// It changes nothing.
    Nothing,
    /// Nodes outside the document only.
    Detached,
    /// The document: its layout is stale.
    Document,
}

/// `CHROMINOS_LAYOUT_LOG=1`: report each layout script forces and the
/// change that made it necessary (for finding what makes a site slow).
fn layout_log() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CHROMINOS_LAYOUT_LOG").is_some_and(|v| v != "0"))
}

/// Layouts scripts caused (a read after a change) and their time, since
/// the last page's scripts started: for the `[js]` summary (diagnostics
/// only; frames' scripts add to the same counters).
pub(crate) static SCRIPT_LAYOUTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub(crate) static SCRIPT_LAYOUT_MICROS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Local name of the element that stands in for a `DocumentFragment`.
pub(crate) use chrominos_dom::FRAGMENT;

/// The viewport as the scripts last had events for it.
struct SeenView {
    size: Option<(f32, f32)>,
    scroll: (f32, f32),
    elements: HashMap<NodeId, (f32, f32)>,
}

/// State shared by the host function and the script runner.
pub(crate) struct Host {
    pub doc: Document,
    pub base: Option<Url>,
    pub viewport: (f64, f64),
    /// Script elements that have started (HTML's "already started" flag).
    pub started: HashSet<NodeId>,
    /// Connected scripts inserted by script, waiting to run.
    pub pending: Vec<NodeId>,
    /// The script being run (`document.currentScript`).
    pub current_script: Option<NodeId>,
    /// The document's parser while it parses incrementally (ADR-0067):
    /// the load's own, or a script-created one after `document.open`.
    pub(crate) parser: Option<chrominos_html::IncrementalParser>,
    /// Whether the load drives `parser` (it runs the external scripts the
    /// parser stops at); otherwise `document.write` runs them itself.
    pub(crate) parser_driven: bool,
    /// A MutationObserver has observed something: the parser's insertions
    /// are then reported as `childList` records (`__parserAdded`).
    pub(crate) mo_watch: bool,
    /// The wall clock the page is on, once it is: an instant, and the
    /// page's time (`performance.now()`) at it.
    pub(crate) clock: Option<(std::time::Instant, f64)>,
    /// An external script `document.write` added, which blocks the
    /// parser until the load runs it (HTML's "pending parsing-blocking
    /// script").
    pub(crate) parser_pending: Option<NodeId>,
    /// `defer` and `async` external scripts the parser has reached.
    pub(crate) parser_deferred: Vec<NodeId>,
    pub(crate) parser_async: Vec<NodeId>,
    /// Scripts script made with `async = false` (no longer "force async"):
    /// they run in the order they were inserted.
    pub(crate) ordered_scripts: HashSet<NodeId>,
    /// The document's import map (ADR-0068).
    pub(crate) import_map: crate::modules::ImportMap,
    /// HTML's ignore-destructive-writes counter: while an external script
    /// runs, `document.write` without an insertion point does nothing.
    pub(crate) ignore_destructive_writes: u32,
    /// Console messages and uncaught errors, in order.
    pub console: Vec<String>,
    /// DevTools protocol messages (replies and events) for the embedder
    /// (ADR-0041), handed over with each task's outcome.
    pub(crate) devtools_out: Vec<String>,
    /// Log entries (Log.entryAdded) kept until DevTools enables the Log
    /// domain, as Chrome keeps them (the last 1000).
    devtools_log: std::collections::VecDeque<String>,
    /// Whether DevTools has the Log domain enabled.
    devtools_log_on: bool,
    /// The document is one of the browser's own pages (loaded from a
    /// `chrominos:` URL): it gets `chrominos.send` (ADR-0042).
    webui: bool,
    /// Extension mail and content scripts waiting for the prelude to take
    /// them (`__extMail()`, `__extInject()` take no arguments, so a page
    /// calling them cannot pass its own).
    pub(crate) ext_queue: std::collections::VecDeque<String>,
    /// Print console output to stderr as it happens.
    pub echo: bool,
    /// The script and page time limits of this context, which the workers
    /// it starts inherit (a worker in the window must not get the 2 s / 10 s
    /// headless limits: Taobao's slider computes in a worker).
    pub(crate) limits: (std::time::Duration, std::time::Duration),
    /// With `CHROMINOS_LAYOUT_LOG`: the change that made the last layout
    /// stale, reported when script asks for the next one.
    invalidated_by: Option<String>,
    /// `<img>` elements whose decoded image script changed since the last
    /// layout, with the natural size that layout used (`None`: none). The
    /// layout is stale only if one in the document now has another size
    /// (see `lay_out`): an image that loads at the size its box already
    /// had, or one outside the document, costs no layout.
    img_changed: HashMap<NodeId, Option<(f32, f32)>>,
    /// Inline scripts inserted by script and not run yet (the prelude
    /// runs them at once; see `queue_scripts`).
    pub(crate) inline_ready: Vec<NodeId>,
    /// Transitions started by a style pass whose events are not sent yet.
    transition_starts: Vec<crate::TransitionStart>,
    /// CSS animations started or taken away by the restyles since the
    /// prelude last took them.
    animation_changes: Vec<crate::AnimationChange>,
    /// Whether the last style pass found the document may transition
    /// something (true before the first one).
    wants_transitions: bool,
    /// A script changed the document since the last style pass.
    style_stale: bool,
    /// When the next unasked style pass may run.
    next_style_check: std::time::Instant,
    /// The document base URL, until the document next changes.
    base_cache: Option<Option<Url>>,
    /// The virtual time of the last unasked style pass during the load,
    /// and how many more are spaced by virtual time alone.
    style_checked_at: f64,
    free_style_checks: u32,
    /// How many of them the prelude has run since the count was taken.
    pub(crate) inline_run: usize,
    /// In-flight `fetch()` / `XMLHttpRequest` requests.
    net: crate::net::Requests,
    sockets: crate::websocket::Sockets,
    /// The latest navigation script asked for (performed by the embedder).
    pub navigation: Option<crate::Navigation>,
    /// Focus moved by script (`el.focus()`, `el.blur()` gives `Some(None)`).
    pub focus_request: Option<Option<NodeId>>,
    /// Whether script changed the document since this was last cleared.
    pub dirty: bool,
    /// The document's new URL after `history.pushState()` & co.
    pub url_change: Option<Url>,
    /// A navigation to a fragment happened: the embedder scrolls to it.
    pub fragment_scroll: bool,
    /// After load: responses are delivered when they arrive, not waited for.
    pub live: bool,
    /// Whether the document is in an `<iframe>`.
    pub framed: bool,
    pub parent_origin: Option<String>,
    /// The initial `window.name`.
    pub window_name: String,
    /// `postMessage` calls to other windows, not yet handed over.
    pub outbox: Vec<crate::OutMessage>,
    /// This context's id in [`crate::mail`]'s registry.
    pub ctx: u64,
    /// Set in a dedicated worker's context.
    pub worker: Option<crate::WorkerInit>,
    /// The workers this context started (`new Worker()`).
    pub workers: Vec<crate::worker::WorkerHandle>,
    /// The default time zone, overriding the system's ([`crate::ScriptOptions::time_zone`]).
    pub time_zone: Option<String>,
    /// Canvas bitmaps and decoded `<img>` images (FR-CANVAS-1).
    pub canvas: crate::canvas::Canvases,
    /// Lays the document out for geometry reads (FR-JS-5).
    pub layout: Option<crate::LayoutHandle>,
    /// The viewport size, viewport scroll and element scroll positions
    /// the scripts last had events for ([`Host::viewport_changes`]).
    seen_view: Option<SeenView>,
    /// Script moved the viewport since the last scroll steps.
    view_scrolled: bool,
    /// The document's video players (FR-MEDIA-2), shared with the engine.
    pub media: Option<chrominos_media::Media>,
    /// The last layout, until the document changes or the task ends.
    laid_out: Option<Box<dyn crate::PageLayout>>,
    /// The computed styles scripts read from the current layout, by
    /// element: a script reads one property at a time, and resolving and
    /// handing over all of them for each read made `getComputedStyle` in
    /// a loop the whole cost of YouTube's watch page (NFR-PERF-20).
    computed: HashMap<NodeId, HashMap<&'static str, String>>,
    /// Elements made with `createElementNS` in the SVG namespace: their
    /// attribute names keep their case wherever they are ([`Self::attr_name`]).
    svg_made: HashSet<NodeId>,
    /// The document's version and the layout provider's generation when
    /// the last task ended: a layout kept from it is still good if the
    /// next task starts with the same.
    seen: Option<(u64, u64)>,
    /// Scroll offsets script set on scroll containers this task
    /// (`scrollTop = …`), for the embedder to apply.
    pub scrolls: std::collections::HashMap<NodeId, (f32, f32)>,
    /// Same-origin frames' documents lent for this task (ADR-0080).
    pub(crate) lent: Vec<crate::LentDocument>,
    /// The lent document whose `Document` methods are running
    /// (`docScope`): ops that name no node work in it. 0: none.
    doc_scope: u32,
    /// While an op works in a lent document: its slot × [`crate::FRAME_TAG`],
    /// added to the node ids it returns.
    foreign_base: f64,
}

/// What a host op on this document's nodes may read or change besides
/// the document itself, set aside while an op works in a lent frame
/// document (ADR-0080): its layout, caches by node, scripts waiting to
/// run, the parser, the navigation and focus it asks for. Swapped in and
/// out with [`Host::swap_foreign`]; what a frame's op leaves here is
/// dropped (a script the parent inserts into a frame does not run).
#[derive(Default)]
struct ForeignState {
    base: Option<Url>,
    base_cache: Option<Option<Url>>,
    layout: Option<crate::LayoutHandle>,
    laid_out: Option<Box<dyn crate::PageLayout>>,
    computed: HashMap<NodeId, HashMap<&'static str, String>>,
    svg_made: HashSet<NodeId>,
    started: HashSet<NodeId>,
    pending: Vec<NodeId>,
    inline_ready: Vec<NodeId>,
    current_script: Option<NodeId>,
    parser: Option<chrominos_html::IncrementalParser>,
    parser_pending: Option<NodeId>,
    parser_deferred: Vec<NodeId>,
    parser_async: Vec<NodeId>,
    ordered_scripts: HashSet<NodeId>,
    img_changed: HashMap<NodeId, Option<(f32, f32)>>,
    media: Option<chrominos_media::Media>,
    canvas: crate::canvas::Canvases,
    navigation: Option<crate::Navigation>,
    focus_request: Option<Option<NodeId>>,
    scrolls: std::collections::HashMap<NodeId, (f32, f32)>,
    outbox: Vec<crate::OutMessage>,
    dirty: bool,
    style_stale: bool,
    seen: Option<(u64, u64)>,
    invalidated_by: Option<String>,
}

/// The ops that name no node and work in the document they are asked of
/// (`document.body`, `createElement`…): in a lent one inside `docScope`.
const SCOPED_OPS: &[&str] = &["documentElement", "head", "body", "byId", "create", "text", "comment", "fragment", "docUrl"];

/// The slot a tagged node id belongs to (see [`crate::FRAME_TAG`]).
fn tag_slot(v: &HostValue) -> Option<u32> {
    match v {
        HostValue::Number(n) if *n >= crate::FRAME_TAG && n.fract() == 0.0 && *n < 9_007_199_254_740_992.0 => {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            Some((n / crate::FRAME_TAG).floor() as u32)
        }
        HostValue::Array(a) => a.iter().find_map(tag_slot),
        _ => None,
    }
}

/// `v` with the ids tagged `base` made the lent document's own.
fn untag(v: &HostValue, base: f64) -> HostValue {
    match v {
        HostValue::Number(n) if *n >= base && *n < base + crate::FRAME_TAG && n.fract() == 0.0 => HostValue::Number(n - base),
        HostValue::Array(a) => HostValue::Array(a.iter().map(|v| untag(v, base)).collect()),
        v => v.clone(),
    }
}

impl Host {
    /// Swaps what [`ForeignState`] holds with this host's own.
    fn swap_foreign(&mut self, f: &mut ForeignState) {
        use std::mem::swap;
        swap(&mut self.base, &mut f.base);
        swap(&mut self.base_cache, &mut f.base_cache);
        swap(&mut self.layout, &mut f.layout);
        swap(&mut self.laid_out, &mut f.laid_out);
        swap(&mut self.computed, &mut f.computed);
        swap(&mut self.svg_made, &mut f.svg_made);
        swap(&mut self.started, &mut f.started);
        swap(&mut self.pending, &mut f.pending);
        swap(&mut self.inline_ready, &mut f.inline_ready);
        swap(&mut self.current_script, &mut f.current_script);
        swap(&mut self.parser, &mut f.parser);
        swap(&mut self.parser_pending, &mut f.parser_pending);
        swap(&mut self.parser_deferred, &mut f.parser_deferred);
        swap(&mut self.parser_async, &mut f.parser_async);
        swap(&mut self.ordered_scripts, &mut f.ordered_scripts);
        swap(&mut self.img_changed, &mut f.img_changed);
        swap(&mut self.media, &mut f.media);
        swap(&mut self.canvas, &mut f.canvas);
        swap(&mut self.navigation, &mut f.navigation);
        swap(&mut self.focus_request, &mut f.focus_request);
        swap(&mut self.scrolls, &mut f.scrolls);
        swap(&mut self.outbox, &mut f.outbox);
        swap(&mut self.dirty, &mut f.dirty);
        swap(&mut self.style_stale, &mut f.style_stale);
        swap(&mut self.seen, &mut f.seen);
        swap(&mut self.invalidated_by, &mut f.invalidated_by);
    }

    /// Runs one op: in a lent frame document when it names one of its
    /// nodes (or runs in its `docScope`), else in this one.
    pub(crate) fn call(&mut self, op: &str, args: &[HostValue]) -> HostValue {
        if self.lent.is_empty() || self.foreign_base != 0.0 {
            return self.call_own(op, args);
        }
        if op == "docScope" {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let slot = args.first().and_then(HostValue::as_number).unwrap_or(0.0).max(0.0) as u32;
            self.doc_scope = slot;
            return HostValue::Undefined;
        }
        // The `<iframe>` (in this document) whose lent document `arg 0` is.
        if op == "docFrame" {
            let slot = args.first().and_then(tag_slot);
            #[allow(clippy::cast_precision_loss)]
            return self.lent.iter().find(|l| Some(l.slot) == slot).map_or(HostValue::Null, |l| HostValue::Number(l.frame.index() as f64));
        }
        let slot = args.iter().find_map(tag_slot).or_else(|| (self.doc_scope != 0 && SCOPED_OPS.contains(&op)).then_some(self.doc_scope));
        match slot.and_then(|slot| self.lent.iter().position(|l| l.slot == slot)) {
            Some(i) => self.call_foreign(i, op, args),
            None => self.call_own(op, args),
        }
    }

    /// Runs `op` in lent document `i`: the document and what its ops
    /// touch are swapped in for the op (ADR-0080).
    fn call_foreign(&mut self, i: usize, op: &str, args: &[HostValue]) -> HostValue {
        let base = f64::from(self.lent[i].slot) * crate::FRAME_TAG;
        let args: Vec<HostValue> = args.iter().map(|a| untag(a, base)).collect();
        let mut own = ForeignState { base: self.lent[i].url.clone(), ..ForeignState::default() };
        std::mem::swap(&mut self.doc, &mut self.lent[i].document);
        self.swap_foreign(&mut own);
        self.foreign_base = base;
        let version = self.doc.version();
        let r = self.call_own(op, &args);
        let changed = self.doc.version() != version;
        let navigation = self.navigation.take();
        self.foreign_base = 0.0;
        self.swap_foreign(&mut own);
        std::mem::swap(&mut self.doc, &mut self.lent[i].document);
        let lent = &mut self.lent[i];
        lent.changed |= changed;
        if navigation.is_some() {
            lent.navigation = navigation;
        }
        r
    }

    /// The lent document of the `<iframe>` named by `v`, if any.
    fn lent_for(&mut self, v: Option<&HostValue>) -> Option<&mut crate::LentDocument> {
        if self.foreign_base != 0.0 {
            return None;
        }
        let frame = self.node(v)?;
        self.lent.iter_mut().find(|l| l.frame == frame)
    }

    /// Whether the engine still refers to a node of the detached tree at
    /// `root` though script cannot reach it: the running or a waiting
    /// script, a node the parser inserts into, or a media element with a
    /// player. Such a tree is not released (`releaseTree`).
    fn holds_tree(&self, root: NodeId) -> bool {
        let scripts: Vec<NodeId> = self
            .current_script
            .iter()
            .chain(&self.pending)
            .chain(&self.parser_pending)
            .chain(&self.parser_deferred)
            .chain(&self.parser_async)
            .chain(&self.inline_ready)
            .copied()
            .collect();
        let players = self.media.as_ref();
        self.doc.owned_nodes(root).into_iter().any(|n| {
            scripts.contains(&n)
                || self.parser.as_ref().is_some_and(|p| p.holds(n))
                || players.is_some_and(|m| m.has(n.index()))
        })
    }

    /// The attribute name a script's `name` means on `node`: lower case on
    /// an HTML element, as written on an SVG one (DOM §4.9 "set an
    /// attribute value": `viewBox` is not `viewbox`). The document keeps no
    /// namespaces: an element is SVG's if a script made it so or it is in
    /// an `<svg>`, outside any `<foreignObject>`.
    fn attr_name(&self, node: NodeId, name: &str) -> String {
        if !name.bytes().any(|b| b.is_ascii_uppercase()) {
            return name.to_owned();
        }
        if self.is_svg(node) { name.to_owned() } else { name.to_ascii_lowercase() }
    }

    /// Whether `node` is an SVG element (see [`Self::attr_name`]).
    fn is_svg(&self, node: NodeId) -> bool {
        if self.svg_made.contains(&node) {
            return true;
        }
        let mut at = Some(node);
        while let Some(n) = at {
            match self.doc.node(n).as_element().map(|e| e.local_name.as_str()) {
                Some("svg") => return true,
                Some("foreignObject") if n != node => return false,
                _ => {}
            }
            at = self.doc.node(n).parent();
        }
        false
    }

    pub(crate) fn new(doc: Document, base: Option<Url>, viewport: (f64, f64), echo: bool) -> Self {
        let webui = base.as_ref().is_some_and(|u| u.scheme() == "chrominos");
        Self { doc, base, viewport, started: HashSet::new(), pending: Vec::new(), current_script: None, parser: None, parser_driven: false, mo_watch: false, view_scrolled: false, clock: None, parser_pending: None, parser_deferred: Vec::new(), parser_async: Vec::new(), ordered_scripts: HashSet::new(), import_map: crate::modules::ImportMap::default(), ignore_destructive_writes: 0, console: Vec::new(), echo, limits: (crate::ScriptOptions::default().script_budget, crate::ScriptOptions::default().page_budget), net: crate::net::Requests::default(), sockets: crate::websocket::Sockets::default(), navigation: None, focus_request: None, dirty: false, url_change: None, fragment_scroll: false, live: false, framed: false, parent_origin: None, window_name: String::new(), outbox: Vec::new(), ctx: 0, worker: None, workers: Vec::new(), time_zone: None, canvas: crate::canvas::Canvases::default(), layout: None, media: None, laid_out: None, computed: HashMap::new(), svg_made: HashSet::new(), seen: None, scrolls: std::collections::HashMap::new(), invalidated_by: None, img_changed: HashMap::new(), inline_ready: Vec::new(), inline_run: 0, transition_starts: Vec::new(), animation_changes: Vec::new(), wants_transitions: true, style_stale: false, next_style_check: std::time::Instant::now(), style_checked_at: f64::NEG_INFINITY, free_style_checks: 64, base_cache: None, seen_view: None, devtools_out: Vec::new(), devtools_log: std::collections::VecDeque::new(), devtools_log_on: false, webui, ext_queue: std::collections::VecDeque::new(), lent: Vec::new(), doc_scope: 0, foreign_base: 0.0 }
    }

    /// At the start of a task: drops the cached layout unless nothing it
    /// depends on changed since [`Host::end_task`] (the embedder may have
    /// changed the document, the viewport or a scroll position).
    pub(crate) fn begin_task(&mut self) {
        let now = self.layout.as_ref().map(|p| (self.doc.version(), p.0.generation()));
        if now.is_none() || now != self.seen {
            self.laid_out = None;
        }
        self.base_cache = None;
    }

    /// What changed in the viewport since the last call, for the resize
    /// and scroll steps: whether its size changed, whether it scrolled,
    /// and the elements the embedder scrolled. The first call only
    /// records (the page starts at that size and position). The size
    /// becomes `innerWidth`/`innerHeight` and what `@media` queries see.
    pub(crate) fn viewport_changes(&mut self) -> Option<(bool, bool, Vec<NodeId>)> {
        let layout = self.layout.as_ref()?;
        let size = layout.0.viewport_size();
        let now = SeenView { size, scroll: layout.0.viewport_scroll(), elements: layout.0.scroll_positions().into_iter().collect() };
        if let Some((w, h)) = size {
            self.viewport = (f64::from(w), f64::from(h));
        }
        let before = self.seen_view.replace(now);
        let moved = std::mem::take(&mut self.view_scrolled);
        let (before, now) = (before?, self.seen_view.as_ref()?);
        let mut elements: Vec<NodeId> =
            now.elements.iter().filter(|(n, o)| before.elements.get(n).map_or(**o != (0.0, 0.0), |b| b != *o)).map(|(n, _)| *n).collect();
        // Scrolled back to the start: the offset is dropped.
        elements.extend(before.elements.iter().filter(|(n, o)| !now.elements.contains_key(n) && **o != (0.0, 0.0)).map(|(n, _)| *n));
        elements.sort_unstable_by_key(|n| n.index());
        let (resized, scrolled) = (before.size != now.size, before.scroll != now.scroll || moved);
        (resized || scrolled || !elements.is_empty()).then_some((resized, scrolled, elements))
    }

    /// At the end of a task, before the document goes back.
    pub(crate) fn end_task(&mut self) {
        self.seen = self.laid_out.as_ref().and(self.layout.as_ref()).map(|p| (self.doc.version(), p.0.generation()));
    }

    /// Restyles the document if a script changed it and it may transition
    /// something, and says whether transitions wait for their events.
    ///
    /// Such a restyle stands for a frame: at most one per 16 ms. After the
    /// load that is real time, and restyling takes at most a quarter of
    /// the thread. During it timers run on virtual time, `due` being the
    /// next one's: the first restyles are spaced by it alone, so what a
    /// page sees does not depend on the machine, and later ones by both.
    pub(crate) fn check_transitions(&mut self, due: Option<f64>) -> bool {
        // Nothing lays the document out: nothing to keep up to date.
        self.style_stale &= self.layout.is_some();
        if self.style_stale && self.wants_transitions && self.laid_out.is_none() {
            let rested = std::time::Instant::now() >= self.next_style_check;
            let run = match due {
                None => rested,
                Some(due) if due >= self.style_checked_at + 16.0 => {
                    let free = self.free_style_checks > 0;
                    self.free_style_checks = self.free_style_checks.saturating_sub(1);
                    free || rested
                }
                Some(_) => false,
            };
            if run {
                if let Some(due) = due {
                    self.style_checked_at = due;
                }
                self.lay_out();
            }
        }
        !self.transition_starts.is_empty() || !self.animation_changes.is_empty()
    }

    /// How long until a restyle that was put off may run, if one waits.
    pub(crate) fn style_check_wake(&self) -> Option<std::time::Duration> {
        (self.style_stale && self.wants_transitions && self.laid_out.is_none() && self.layout.is_some())
            .then(|| self.next_style_check.saturating_duration_since(std::time::Instant::now()))
    }

    /// The document base URL (HTML §2.4.3): the first `<base href>`,
    /// resolved against the document's URL, or that URL.
    pub(crate) fn doc_base(&mut self) -> Option<Url> {
        if self.base_cache.is_none() {
            let href = self.doc.base_href().map(|h| h.trim().to_owned());
            let from_base = href.and_then(|h| match &self.base {
                Some(b) => b.join(&h).ok(),
                None => Url::parse(&h).ok(),
            });
            self.base_cache = Some(from_base.filter(|u| !matches!(u.scheme(), "data" | "javascript")).or_else(|| self.base.clone()));
        }
        self.base_cache.clone().flatten()
    }

    /// The viewport's scroll position, `(0, 0)` without a layout provider.
    /// Where script scrolled it this task, if it did.
    pub(crate) fn viewport_scroll(&self) -> (f32, f32) {
        if let Some(&(x, y)) = self.doc.document_element().and_then(|r| self.scrolls.get(&r)) {
            // Within the document as it is laid out now.
            #[allow(clippy::cast_possible_truncation)]
            let max = self.laid_out.as_ref().map_or(f32::MAX, |l| (l.document_size().1 - self.viewport.1 as f32).max(0.0));
            return (x, y.min(max));
        }
        self.layout.as_ref().map_or((0.0, 0.0), |l| l.0.viewport_scroll())
    }

    /// The document's current layout, laid out on first use after a
    /// change (images script decoded since are published first, so they
    /// size their boxes).
    fn laid_out(&mut self) -> Option<&dyn crate::PageLayout> {
        self.lay_out();
        self.laid_out.as_deref()
    }

    /// Before `<img>` `v`'s decoded image changes: keeps the size the
    /// current layout used for it (see `img_changed`).
    fn note_image_change(&mut self, v: Option<&HostValue>) {
        if let Some(n) = self.node(v) {
            let used = self.canvas.natural(n.index());
            self.img_changed.entry(n).or_insert(used);
        }
    }

    /// Whether an `<img>` in the document has a decoded image of another
    /// size than the current layout used, and a box that size changes.
    fn images_resized(&mut self) -> bool {
        let changed = std::mem::take(&mut self.img_changed);
        let Some(layout) = self.laid_out.as_deref() else { return true };
        changed.into_iter().any(|(n, used)| {
            self.doc.is_connected(n) && self.canvas.natural(n.index()) != used && layout.sized_by_image(&self.doc, n)
        })
    }

    fn lay_out(&mut self) {
        if self.laid_out.is_some() && !self.img_changed.is_empty() && self.images_resized() {
            if layout_log() {
                self.invalidated_by = Some("an image's new size".into());
            }
            self.laid_out = None;
            self.style_stale = true;
        }
        if self.laid_out.is_none()
            && let Some(provider) = self.layout.clone()
        {
            self.canvas.flush(&mut self.doc);
            let t = std::time::Instant::now();
            let laid = provider.0.layout(&self.doc, &self.scrolls);
            self.transition_starts.extend(laid.transition_starts());
            self.animation_changes.extend(laid.animation_changes());
            self.wants_transitions = laid.wants_transitions();
            self.laid_out = Some(laid);
            // It used the images as they are now.
            self.img_changed.clear();
            self.computed.clear();
            self.style_stale = false;
            // Unasked restyles take at most a quarter of the thread.
            self.next_style_check = std::time::Instant::now() + (t.elapsed() * 3).max(std::time::Duration::from_millis(16));
            if let Some(why) = self.invalidated_by.take() {
                eprintln!("[layout] (ctx {}) {} ms, after {why}", self.ctx, t.elapsed().as_millis());
            }
            SCRIPT_LAYOUTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            #[allow(clippy::cast_possible_truncation)]
            SCRIPT_LAYOUT_MICROS.fetch_add(t.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// The `geom` op: an element's boxes as `[clientRects (x, y, w, h,
    /// …), offsetParent, offset[4], client[4], scroll[4]]`, null when it
    /// has none, undefined without a layout provider.
    fn geometry(&mut self, node: Option<NodeId>) -> HostValue {
        let Some(n) = node.filter(|&n| self.is_element(n) && self.is_connected(n)) else { return HostValue::Null };
        self.lay_out();
        let Some(layout) = self.laid_out.as_deref() else { return HostValue::Undefined };
        let Some(b) = layout.element(&self.doc, n) else { return HostValue::Null };
        let nums = |v: &[f32]| HostValue::Array(v.iter().map(|&x| HostValue::Number(f64::from(x))).collect());
        let rects: Vec<f32> = b.client_rects.iter().flatten().copied().collect();
        HostValue::Array(vec![
            nums(&rects),
            b.offset_parent.map_or(HostValue::Null, |p| HostValue::Number(p.index() as f64)),
            nums(&b.offset),
            nums(&b.client),
            nums(&b.scroll),
        ])
    }

    /// The id of a worker this context started, from script.
    fn owned_worker(&self, v: Option<&HostValue>) -> Option<u64> {
        let id = num_id(v)?;
        self.workers.iter().any(|w| w.ctx == id).then_some(id)
    }

    /// Whether a `fetch()` or `XMLHttpRequest` is still in flight.
    pub(crate) fn net_busy(&self) -> bool {
        self.net.busy()
    }

    /// See [`crate::net::Requests::worth_waiting`].
    pub(crate) fn net_worth_waiting(&self, hold: std::time::Duration) -> bool {
        self.net.busy() && self.net.worth_waiting(hold)
    }

    /// A Log.entryAdded for DevTools: sent if the Log domain is on, else
    /// kept for when it is.
    pub(crate) fn log_entry(&mut self, level: &str, text: &str) {
        let level = match level {
            "warn" => "warning",
            "error" => "error",
            "debug" => "verbose",
            _ => "info",
        };
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0);
        let m = serde_json::json!({"method": "Log.entryAdded", "params": {"entry": {"source": "javascript", "level": level, "text": text, "timestamp": ms}}}).to_string();
        if self.devtools_log_on {
            self.devtools_out.push(m);
        } else {
            if self.devtools_log.len() >= 1000 {
                self.devtools_log.pop_front();
            }
            self.devtools_log.push_back(m);
        }
    }

    pub(crate) fn log(&mut self, line: String) {
        if self.echo {
            // With the messaging trace on, say which context logged it.
            if crate::mail::tracing() {
                if crate::mail::tracing() {
                    eprintln!("[js {}] (ctx {}) {line}", crate::mail::clock(), self.ctx);
                } else {
                    eprintln!("[js] (ctx {}) {line}", self.ctx);
                }
            } else {
                eprintln!("[js] {line}");
            }
        }
        self.console.push(line);
    }

    /// How far a mutating op's effect goes, asked before it runs.
    fn mutation_reach(&self, op: &str, args: &[HostValue]) -> Reach {
        let node = |i: usize| self.node(args.get(i));
        let text = |i: usize| args.get(i).map(|v| v.as_str().into_owned()).unwrap_or_default();
        let placed = |n: Option<NodeId>| if n.is_some_and(|n| self.doc.is_connected(n)) { Reach::Document } else { Reach::Detached };
        match op {
            "setAttr" | "removeAttr" => {
                let Some(n) = node(0) else { return Reach::Nothing };
                let Some(e) = self.doc.node(n).as_element() else { return Reach::Nothing };
                let now = e.attr(&self.attr_name(n, &text(1)));
                let same = if op == "setAttr" { now == Some(text(2).as_str()) } else { now.is_none() };
                if same { Reach::Nothing } else { placed(Some(n)) }
            }
            "setTextContent" | "setInnerHTML" | "remove" => placed(node(0)),
            // Moving a node out of the document changes it too.
            "insert" => match (placed(node(0)), placed(node(1))) {
                (Reach::Detached, Reach::Detached) => Reach::Detached,
                _ => Reach::Document,
            },
            _ => Reach::Document,
        }
    }

    /// For `CHROMINOS_LAYOUT_LOG`: the op and the element it changed.
    fn describe_mutation(&self, op: &str, args: &[HostValue]) -> String {
        let el = self.node(args.first()).and_then(|n| self.doc.node(n).as_element()).map_or_else(String::new, |e| {
            let id = e.id().map(|i| format!("#{i}")).unwrap_or_default();
            let class = e.attr("class").map(|c| format!(".{}", c.split_whitespace().next().unwrap_or_default())).unwrap_or_default();
            format!(" <{}{id}{class}>", e.local_name)
        });
        let name = if op.ends_with("Attr") { args.get(1).map(|v| format!(" {}", v.as_str())).unwrap_or_default() } else { String::new() };
        format!("{op}{name}{el}")
    }

    fn node(&self, v: Option<&HostValue>) -> Option<NodeId> {
        let n = v?.as_number()?;
        if n < 0.0 || n.fract() != 0.0 {
            return None;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        self.doc.node_id(n as usize)
    }

    fn is_element(&self, n: NodeId) -> bool {
        self.doc.node(n).as_element().is_some()
    }

    fn is_connected(&self, n: NodeId) -> bool {
        self.doc.is_connected(n)
    }

    /// Runs one op.
    #[allow(clippy::too_many_lines)]
    /// IndexedDB's store operations (crate::idb): `args` are the origin,
    /// the database, then the op's own. Ranges are four arguments: lower,
    /// upper (`null` for unbounded), lowerOpen, upperOpen.
    fn idb_op(&self, op: &str, args: &[HostValue]) -> HostValue {
        let s = |i: usize| args.get(i).map(|v| v.as_str().into_owned()).unwrap_or_default();
        let opt = |i: usize| args.get(i).filter(|v| !matches!(v, HostValue::Null | HostValue::Undefined)).map(|v| v.as_str().into_owned());
        let flag = |i: usize| args.get(i).is_some_and(HostValue::truthy);
        let page = self.worker.as_ref().map_or(self.ctx, |w| w.owner);
        let ns = crate::idb::namespace(&s(0), page);
        let (db, t) = (s(1), s(2));
        let flat = |rows: Vec<(String, String)>| HostValue::Array(rows.into_iter().flat_map(|(k, v)| [HostValue::String(k), HostValue::String(v)]).collect());
        let (lo, hi) = (opt(3), opt(4));
        let range = crate::idb::Range { lower: lo.as_deref(), upper: hi.as_deref(), lower_open: flag(5), upper_open: flag(6) };
        match op {
            "idbDatabases" => flat(crate::idb::databases(&ns)),
            "idbMeta" => crate::idb::meta(&ns, &db).map_or(HostValue::Null, HostValue::String),
            "idbSetMeta" => {
                crate::idb::set_meta(&ns, &db, &s(2));
                HostValue::Undefined
            }
            "idbDeleteDatabase" => {
                crate::idb::delete_database(&ns, &db);
                HostValue::Undefined
            }
            "idbDropTable" => {
                crate::idb::drop_table(&ns, &db, &t);
                HostValue::Undefined
            }
            "idbRenameTable" => {
                crate::idb::rename_table(&ns, &db, &t, &s(3));
                HostValue::Undefined
            }
            "idbPut" => {
                crate::idb::put(&ns, &db, &t, &s(3), &s(4));
                HostValue::Undefined
            }
            "idbGet" => crate::idb::get(&ns, &db, &t, &s(3)).map_or(HostValue::Null, HostValue::String),
            "idbDelete" => flat(crate::idb::delete(&ns, &db, &t, &range)),
            "idbScan" => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let limit = args.get(8).and_then(HostValue::as_number).unwrap_or(0.0).max(0.0) as usize;
                flat(crate::idb::scan(&ns, &db, &t, &range, flag(7), limit))
            }
            #[allow(clippy::cast_precision_loss)]
            "idbCount" => HostValue::Number(crate::idb::count(&ns, &db, &t, &range) as f64),
            _ => HostValue::Undefined,
        }
    }

    fn call_own(&mut self, op: &str, args: &[HostValue]) -> HostValue {
        let arg = |i: usize| args.get(i);
        let s = |i: usize| args.get(i).map(|v| v.as_str().into_owned()).unwrap_or_default();
        let tag = self.foreign_base;
        let id = move |n: NodeId| HostValue::Number(n.index() as f64 + tag);
        let opt = |n: Option<NodeId>| n.map_or(HostValue::Null, id);
        let ids = |v: Vec<NodeId>| HostValue::Array(v.into_iter().map(id).collect());
        if matches!(
            op,
            "insert"
                | "remove"
                | "setAttr"
                | "removeAttr"
                | "setTextContent"
                | "setInnerHTML"
                | "touch"
                | "attachShadow"
                | "ceDefined"
                | "adoptSheets"
                | "popover"
        ) {
            // A change that changes nothing (an attribute set to the value
            // it has: animation and polling code does it every tick) costs
            // no layout, and one outside the document leaves the layout
            // as it is: a page is restyled whole, which a script reading
            // geometry after each such write would make it do every time.
            // Any change may add, move or change a `<base>`.
            self.base_cache = None;
            match self.mutation_reach(op, args) {
                Reach::Nothing => {}
                Reach::Detached => self.dirty |= !op.starts_with("img"),
                Reach::Document => {
                    self.dirty |= !op.starts_with("img");
                    if self.laid_out.is_some() && layout_log() {
                        self.invalidated_by = Some(self.describe_mutation(op, args));
                    }
                    self.laid_out = None;
                    self.style_stale = true;
                }
            }
        }
        match op {
            // A same-origin frame's document and URL, when lent
            // (`contentDocument`, `contentWindow.location`).
            "frameDoc" => {
                let Some(l) = self.lent_for(arg(0)) else { return HostValue::Null };
                HostValue::Number(f64::from(l.slot) * crate::FRAME_TAG + l.document.root().index() as f64)
            }
            "frameUrl" => self.lent_for(arg(0)).and_then(|l| l.url.as_ref().map(|u| HostValue::String(u.to_string()))).unwrap_or(HostValue::Null),
            // Setting a same-origin frame's `location`: the frame goes there.
            "frameNavigate" => {
                let href = s(1);
                let Some(l) = self.lent_for(arg(0)) else { return HostValue::Bool(false) };
                match l.url.as_ref().map_or_else(|| Url::parse(&href), |b| b.join(&href)) {
                    Ok(u) => {
                        l.navigation = Some(crate::Navigation::Url(u));
                        HostValue::Bool(true)
                    }
                    Err(_) => HostValue::Bool(false),
                }
            }
            // A lent document's URL (in its scope `base` is its URL).
            "docUrl" => self.base.as_ref().map_or(HostValue::Null, |u| HostValue::String(u.to_string())),
            // The `<iframe>`s at or under `arg 0` that load no URL (HTML
            // §4.8.5: they get `load` when connected).
            "blankFramesIn" => {
                let Some(n) = self.node(arg(0)) else { return HostValue::Null };
                ids(self
                    .doc
                    .descendants(n)
                    .filter(|&m| {
                        self.doc.node(m).as_element().is_some_and(|e| {
                            e.local_name == "iframe"
                                && e.attr("srcdoc").is_none()
                                && e.attr("src").map(str::trim).is_none_or(|v| v.is_empty() || v.eq_ignore_ascii_case("about:blank"))
                        })
                    })
                    .collect())
            }
            "documentElement" => opt(self.doc.document_element()),
            "head" => opt(self.doc.find_element("head")),
            "body" => opt(self.doc.body()),
            "byId" => {
                let want = s(0);
                opt(self.doc.descendants(self.doc.root()).find(|&n| self.doc.node(n).as_element().and_then(|e| e.id()) == Some(&want)))
            }
            // Window's named properties (HTML §7.2.2.3): the document's
            // elements with this id, and embed, form, img and object
            // elements with this name, in tree order; then the iframes
            // whose name it is (their windows win). One walk, as a lookup
            // that misses runs for every global name not found elsewhere.
            "named" => {
                let want = s(0);
                if want.is_empty() {
                    return HostValue::Null;
                }
                let (mut found, mut frames) = (Vec::new(), Vec::new());
                for n in self.doc.descendants(self.doc.root()) {
                    let Some(e) = self.doc.node(n).as_element() else { continue };
                    let name = e.attr("name") == Some(want.as_str());
                    if name && e.local_name == "iframe" {
                        frames.push(n);
                    }
                    if e.id() == Some(want.as_str()) || (name && matches!(e.local_name.as_str(), "embed" | "form" | "img" | "object")) {
                        found.push(n);
                    }
                }
                if found.is_empty() && frames.is_empty() {
                    return HostValue::Null;
                }
                HostValue::Array(vec![ids(found), ids(frames)])
            }
            "qsa" => {
                let (Some(scope), Some(sels)) = (self.node(arg(0)), parse_selectors(&s(1))) else { return HostValue::Null };
                let indices = chrominos_style::SiblingIndices::default();
                ids(self
                    .doc
                    .descendants(scope)
                    .filter(|&n| {
                        n != scope
                            && self.is_element(n)
                            && sels.iter().any(|sel| sel.matches(DomElement::new(&self.doc, n).scoped(Some(scope)).indexed(&indices)))
                    })
                    .collect())
            }
            "matches" => {
                let (Some(n), Some(sels)) = (self.node(arg(0)), parse_selectors(&s(1))) else { return HostValue::Null };
                HostValue::Bool(self.is_element(n) && sels.iter().any(|sel| sel.matches(DomElement::new(&self.doc, n).scoped(Some(n)))))
            }
            "type" => match self.node(arg(0)).map(|n| &self.doc.node(n).data) {
                Some(NodeData::Element(e)) if e.local_name == FRAGMENT || e.local_name == chrominos_dom::SHADOW_ROOT => {
                    HostValue::Number(11.0)
                }
                Some(NodeData::Element(e)) if e.local_name == chrominos_dom::INERT_DOCUMENT => HostValue::Number(9.0),
                Some(NodeData::Element(_)) => HostValue::Number(1.0),
                Some(NodeData::Text(_)) => HostValue::Number(3.0),
                Some(NodeData::Comment(_)) => HostValue::Number(8.0),
                Some(NodeData::Document) => HostValue::Number(9.0),
                Some(NodeData::Doctype { .. }) => HostValue::Number(10.0),
                None => HostValue::Null,
            },
            "name" => match self.node(arg(0)).map(|n| &self.doc.node(n).data) {
                Some(NodeData::Element(e)) => HostValue::String(e.local_name.clone()),
                Some(NodeData::Doctype { name }) => HostValue::String(name.clone()),
                _ => HostValue::Null,
            },
            "parent" => opt(self.node(arg(0)).and_then(|n| self.doc.node(n).parent())),
            "children" => self.node(arg(0)).map_or(HostValue::Null, |n| ids(self.doc.children(n).collect())),
            // One step in the tree, without the child list: `firstChild`,
            // `lastChild`, `nextSibling`, `previousSibling`, and with a
            // true second argument their element-only forms.
            "firstChild" | "lastChild" | "nextSibling" | "prevSibling" => {
                let elements = matches!(arg(1), Some(HostValue::Bool(true)));
                let doc = &self.doc;
                let forward = matches!(op, "firstChild" | "nextSibling");
                let step = |n: NodeId| if forward { doc.next_sibling(n) } else { doc.prev_sibling(n) };
                let mut at = self.node(arg(0)).and_then(|n| match op {
                    "firstChild" => doc.first_child(n),
                    "lastChild" => doc.last_child(n),
                    _ => step(n),
                });
                while let Some(n) = at {
                    let is_element = matches!(&doc.node(n).data, NodeData::Element(e) if e.local_name != FRAGMENT && e.local_name != chrominos_dom::SHADOW_ROOT && e.local_name != chrominos_dom::INERT_DOCUMENT);
                    if !elements || is_element {
                        break;
                    }
                    at = step(n);
                }
                opt(at)
            }
            "create" => {
                // create(name, svg): an SVG element's name keeps its case
                // (`clipPath`), an HTML element's is lower case (DOM §4.5).
                let svg = matches!(arg(1), Some(HostValue::Bool(true)));
                let name = if svg { s(0) } else { s(0).to_ascii_lowercase() };
                if name.is_empty() || name.contains(|c: char| c.is_ascii_whitespace() || c == '<' || c == '>') {
                    return HostValue::Null;
                }
                let made =
                    if svg { self.doc.create_foreign_element(&name, Vec::new()) } else { self.doc.create_element(&name, Vec::new()) };
                if svg {
                    self.svg_made.insert(made);
                }
                id(made)
            }
            "fragment" => id(self.doc.create_element(FRAGMENT, Vec::new())),
            // ---- shadow trees, slots, templates, custom elements ----
            "attachShadow" => self.node(arg(0)).map_or(HostValue::Null, |n| {
                let mode = if s(1) == "closed" { "closed" } else { "open" };
                id(self.doc.attach_shadow(n, mode))
            }),
            "hasShadows" => HostValue::Bool(self.doc.has_shadow_trees()),
            // clock() → the page's time now in ms, or null on virtual time.
            "clock" => self.clock.map_or(HostValue::Null, |(at, v)| HostValue::Number(v + at.elapsed().as_secs_f64() * 1000.0)),
            // scriptOrdered(script, ordered): `script.async` was set.
            "scriptOrdered" => {
                if let Some(n) = self.node(arg(0)) {
                    if matches!(arg(1), Some(HostValue::Bool(true))) {
                        self.ordered_scripts.insert(n);
                    } else {
                        self.ordered_scripts.remove(&n);
                    }
                }
                HostValue::Undefined
            }
            "moWatch" => {
                self.mo_watch = true;
                HostValue::Undefined
            }
            "shadowRoot" => opt(self.node(arg(0)).and_then(|n| self.doc.shadow_root(n))),
            // releaseTree(root): a detached tree whose wrappers are all
            // collected, or that never had any (ADR-0076).
            "releaseTree" => {
                if let Some(n) = self.node(arg(0))
                    && !self.holds_tree(n)
                {
                    let gone = self.doc.release_tree(n);
                    let ix: Vec<usize> = gone.iter().map(|n| n.index()).collect();
                    self.canvas.release(&ix);
                    for g in &gone {
                        self.computed.remove(g);
                        self.svg_made.remove(g);
                        self.scrolls.remove(g);
                    }
                    return HostValue::Number(gone.len() as f64);
                }
                HostValue::Null
            }
            // ownerRoot(node) and ownedNodes(node): the wrappers' tree
            // groups (ADR-0075).
            "ownerRoot" => self.node(arg(0)).map_or(HostValue::Null, |n| id(self.doc.owner_root(n))),
            "ownedNodes" => self.node(arg(0)).map_or(HostValue::Null, |n| ids(self.doc.owned_nodes(n))),
            "shadowHost" => opt(self.node(arg(0)).and_then(|n| self.doc.shadow_host(n))),
            "templateContent" => self.node(arg(0)).map_or(HostValue::Null, |n| id(self.doc.template_content(n))),
            "assignedNodes" => self.node(arg(0)).map_or(HostValue::Null, |n| ids(self.doc.assigned_nodes(n))),
            "assignedSlot" => opt(self.node(arg(0)).and_then(|n| self.doc.assigned_slot(n))),
            // ceWalk(node): elements in node's shadow-including inclusive
            // subtree that could be custom (a `-` in the name, or `is`).
            "ceWalk" => self.node(arg(0)).map_or(HostValue::Null, |n| {
                ids(self
                    .doc
                    .shadow_including_descendants(n)
                    .into_iter()
                    .filter(|&d| {
                        self.doc
                            .node(d)
                            .as_element()
                            .is_some_and(|e| (e.local_name.contains('-') && !e.local_name.starts_with('#')) || e.attr("is").is_some())
                    })
                    .collect())
            }),
            // ceCandidates(localName, is|null): the document's elements a new
            // definition upgrades, in shadow-including tree order.
            "ceCandidates" => {
                let (ln, is) = (
                    s(0),
                    match arg(1) {
                        Some(HostValue::String(v)) => Some(v.clone()),
                        _ => None,
                    },
                );
                let root = self.doc.root();
                ids(self
                    .doc
                    .shadow_including_descendants(root)
                    .into_iter()
                    .filter(|&d| {
                        self.doc
                            .node(d)
                            .as_element()
                            .is_some_and(|e| e.local_name == ln && is.as_deref().is_none_or(|i| e.attr("is") == Some(i)))
                    })
                    .collect())
            }
            // popover(el, open): records whether `el`'s popover shows.
            "popover" => {
                if let Some(n) = self.node(arg(0)) {
                    if matches!(arg(1), Some(HostValue::Bool(true))) {
                        self.doc.open_popovers.insert(n);
                    } else {
                        self.doc.open_popovers.remove(&n);
                    }
                }
                HostValue::Undefined
            }
            "ceDefined" => {
                self.doc.defined_custom_elements.insert(s(0));
                HostValue::Undefined
            }
            // adoptSheets(scope|null, [cssText…]): a shadow root's or (null)
            // the document's adopted constructed stylesheets.
            "adoptSheets" => {
                let scope = self.node(arg(0)).unwrap_or_else(|| self.doc.root());
                let texts = match arg(1) {
                    Some(HostValue::Array(a)) => a.iter().map(|v| v.as_str().into_owned()).collect(),
                    _ => Vec::new(),
                };
                self.doc.adopted_sheets.insert(scope, texts);
                HostValue::Undefined
            }
            // createDocument(title|null): an inert HTML document of its own,
            // `<html><head><title>…</title></head><body></body></html>`.
            "createDocument" => {
                let d = self.doc.create_element(chrominos_dom::INERT_DOCUMENT, Vec::new());
                let dt = self.doc.create_doctype("html");
                self.doc.append_child(d, dt);
                let html = self.doc.create_element("html", Vec::new());
                self.doc.append_child(d, html);
                let head = self.doc.create_element("head", Vec::new());
                self.doc.append_child(html, head);
                if let Some(HostValue::String(t)) = arg(0) {
                    let title = self.doc.create_element("title", Vec::new());
                    self.doc.append_child(head, title);
                    self.doc.append_text(title, t);
                }
                let body = self.doc.create_element("body", Vec::new());
                self.doc.append_child(html, body);
                id(d)
            }
            // `DOMParser.parseFromString(…, 'text/html')`: a whole document,
            // parsed with scripting disabled, whose scripts never run.
            "parseDocument" => {
                let src = chrominos_html::parse(&s(0));
                let d = self.doc.create_element(chrominos_dom::INERT_DOCUMENT, Vec::new());
                for c in src.children(src.root()).collect::<Vec<_>>() {
                    let n = import(&src, c, &mut self.doc);
                    self.mark_scripts_started(n);
                    self.doc.append_child(d, n);
                }
                id(d)
            }
            "text" => id(self.doc.create_text(&s(0))),
            "comment" => id(self.doc.create_comment(&s(0))),
            "insert" => {
                // insert(parent, child, reference|null) — appends when the
                // reference is null.
                let (Some(p), Some(c)) = (self.node(arg(0)), self.node(arg(1))) else { return HostValue::Bool(false) };
                let reference = self.node(arg(2));
                if self.doc.is_inclusive_ancestor(c, p) || matches!(self.doc.node(c).data, NodeData::Document) {
                    return HostValue::Bool(false); // HierarchyRequestError
                }
                let moved: Vec<NodeId> = if self.doc.node(c).as_element().is_some_and(|e| e.local_name == FRAGMENT) {
                    self.doc.children(c).collect()
                } else {
                    vec![c]
                };
                for n in &moved {
                    self.doc.insert_before(p, *n, reference);
                }
                for n in moved {
                    self.queue_scripts(n);
                }
                // Text put into an empty script that is in the document.
                if is_script(&self.doc, p) {
                    self.queue_scripts(p);
                }
                HostValue::Bool(true)
            }
            "remove" => {
                if let Some(n) = self.node(arg(0)) {
                    self.doc.detach(n);
                }
                HostValue::Undefined
            }
            "getAttr" => match self.node(arg(0)).and_then(|n| self.doc.node(n).as_element()) {
                Some(e) => {
                    let name = self.node(arg(0)).map_or_else(|| s(1), |n| self.attr_name(n, &s(1)));
                    e.attr(&name).map_or(HostValue::Null, |v| HostValue::String(v.to_owned()))
                }
                None => HostValue::Null,
            },
            "setAttr" => {
                if let Some(n) = self.node(arg(0)) {
                    let name = self.attr_name(n, &s(1));
                    if let NodeData::Element(e) = self.doc.data_mut(n) {
                        e.set_attr(&name, &s(2));
                    }
                    self.selected_attr_changed(n, &name);
                }
                HostValue::Undefined
            }
            "removeAttr" => {
                if let Some(n) = self.node(arg(0)) {
                    let name = self.attr_name(n, &s(1));
                    if let NodeData::Element(e) = self.doc.data_mut(n) {
                        e.remove_attr(&name);
                    }
                    self.selected_attr_changed(n, &name);
                }
                HostValue::Undefined
            }
            "attrs" => match self.node(arg(0)).and_then(|n| self.doc.node(n).as_element()) {
                Some(e) => HostValue::Array(
                    e.attributes.iter().flat_map(|a| [HostValue::String(a.name.clone()), HostValue::String(a.value.clone())]).collect(),
                ),
                None => HostValue::Null,
            },
            "textContent" => match self.node(arg(0)) {
                Some(n) => match &self.doc.node(n).data {
                    NodeData::Text(t) | NodeData::Comment(t) => HostValue::String(t.clone()),
                    NodeData::Element(_) => HostValue::String(self.doc.text_content(n)),
                    _ => HostValue::Null,
                },
                None => HostValue::Null,
            },
            "setTextContent" => {
                if let Some(n) = self.node(arg(0)) {
                    let text = s(1);
                    match self.doc.data_mut(n) {
                        NodeData::Text(t) | NodeData::Comment(t) => *t = text,
                        NodeData::Element(_) => {
                            self.remove_children(n);
                            if !text.is_empty() {
                                let t = self.doc.create_text(&text);
                                self.doc.append_child(n, t);
                            }
                        }
                        _ => {}
                    }
                }
                HostValue::Undefined
            }
            "innerHTML" => self.node(arg(0)).map_or(HostValue::Null, |n| {
                let mut out = String::new();
                let n = self.doc.template_content_of(n).unwrap_or(n);
                for c in self.doc.children(n).collect::<Vec<_>>() {
                    serialize(&self.doc, c, &mut out);
                }
                HostValue::String(out)
            }),
            "outerHTML" => self.node(arg(0)).map_or(HostValue::Null, |n| {
                let mut out = String::new();
                serialize(&self.doc, n, &mut out);
                HostValue::String(out)
            }),
            "setInnerHTML" => {
                if let Some(n) = self.node(arg(0))
                    && self.is_element(n)
                {
                    let is_template = self.doc.node(n).as_element().is_some_and(|e| e.local_name == "template");
                    let n = if is_template { self.doc.template_content(n) } else { n };
                    self.remove_children(n);
                    for c in self.parse_fragment(&s(1)) {
                        self.doc.append_child(n, c);
                    }
                }
                HostValue::Undefined
            }
            "parseFragment" => {
                // A fragment holding the parsed nodes (insertAdjacentHTML,
                // outerHTML setter, document.write).
                let f = self.doc.create_element(FRAGMENT, Vec::new());
                for c in self.parse_fragment(&s(0)) {
                    self.doc.append_child(f, c);
                }
                id(f)
            }
            "clone" => self.node(arg(0)).map_or(HostValue::Null, |n| {
                let deep = arg(1).is_some_and(HostValue::truthy);
                id(clone_node(&mut self.doc, n, deep))
            }),
            "currentScript" => opt(self.current_script),
            // Option selectedness (HTML §4.10.10, kept on the document so
            // layout, `:checked` and form submission read it too).
            "selectedOptions" => self.node(arg(0)).map_or(HostValue::Array(Vec::new()), |s| HostValue::Array(self.doc.selected_options(s).into_iter().map(id).collect())),
            "optionSelected" => HostValue::Bool(self.node(arg(0)).is_some_and(|o| self.doc.option_selected(o))),
            "setOptionSelected" => {
                if let Some(o) = self.node(arg(0)) {
                    self.doc.set_option_selected(o, arg(1).is_some_and(HostValue::truthy));
                    self.dirty = true;
                }
                HostValue::Undefined
            }
            "selectOnly" => {
                if let Some(s) = self.node(arg(0)) {
                    let o = self.node(arg(1));
                    self.doc.select_only(s, o);
                    self.dirty = true;
                }
                HostValue::Undefined
            }
            "resetSelect" => {
                if let Some(s) = self.node(arg(0)) {
                    self.doc.reset_select(s);
                    self.dirty = true;
                }
                HostValue::Undefined
            }
            // document.write and friends (HTML §8.4, ADR-0067).
            "parserState" => HostValue::String(
                match &self.parser {
                    Some(p) if p.has_insertion_point() => "insert",
                    _ if self.ignore_destructive_writes > 0 => "ignore",
                    Some(p) if !p.is_finished() => "ignore",
                    None if !self.live => "legacy",
                    _ => "open",
                }
                .to_owned(),
            ),
            "docWrite" => {
                let Some(p) = self.parser.as_mut() else { return HostValue::Null };
                if !p.write(&s(0)) || self.parser_pending.is_some() {
                    return HostValue::Null;
                }
                self.pump_written()
            }
            "docWriteResume" => {
                let Some(p) = self.parser.as_mut() else { return HostValue::Null };
                p.pop_insertion_point();
                if self.parser_pending.is_some() {
                    return HostValue::Null;
                }
                self.pump_written()
            }
            "docOpen" => {
                if self.parser.as_ref().is_some_and(|p| !p.is_finished()) {
                    return HostValue::Bool(false);
                }
                // HTML §8.4.1 "document open steps": the document's
                // children go, and a script-created parser takes input.
                let root = self.doc.root();
                let kids: Vec<NodeId> = self.doc.children(root).collect();
                for k in kids {
                    self.doc.detach(k);
                }
                self.parser = Some(chrominos_html::IncrementalParser::open(true));
                self.parser_driven = false;
                self.parser_pending = None;
                HostValue::Bool(true)
            }
            "docClose" => {
                let Some(p) = self.parser.as_mut() else { return HostValue::Null };
                if p.is_finished() || self.parser_driven {
                    return HostValue::Null;
                }
                p.close();
                self.pump_written()
            }
            "parserFinished" => HostValue::Bool(self.parser.as_ref().is_none_or(chrominos_html::IncrementalParser::is_finished)),
            // Inline scripts an insertion made ready, for the prelude to
            // run before the inserting call returns.
            "inlineReady" => HostValue::Bool(!self.inline_ready.is_empty()),
            "takeInline" => HostValue::Array({
                self.inline_run += self.inline_ready.len();
                std::mem::take(&mut self.inline_ready)
                    .into_iter()
                    .map(|n| HostValue::Array(vec![id(n), HostValue::String(self.doc.text_content(n))]))
                    .collect()
            }),
            "takeTransitions" => HostValue::Array(
                std::mem::take(&mut self.transition_starts)
                    .into_iter()
                    .map(|t| {
                        HostValue::Array(vec![
                            id(t.node),
                            HostValue::String(t.property.to_owned()),
                            HostValue::Number(f64::from(t.duration)),
                            HostValue::Number(f64::from(t.delay)),
                            HostValue::String(t.easing),
                            HostValue::String(t.from),
                            HostValue::String(t.to),
                        ])
                    })
                    .collect(),
            ),
            "takeAnimations" => HostValue::Array(
                std::mem::take(&mut self.animation_changes)
                    .into_iter()
                    .map(|a| {
                        let mut v = vec![id(a.node), HostValue::String(a.name)];
                        if let Some(t) = a.start {
                            v.extend([f64::from(t.duration), f64::from(t.delay), f64::from(t.iterations)].map(HostValue::Number));
                        }
                        HostValue::Array(v)
                    })
                    .collect(),
            ),
            "setCurrentScript" => {
                let previous = self.current_script;
                self.current_script = self.node(arg(0));
                opt(previous)
            }
            "log" => {
                let level = s(0);
                let msg = s(1);
                // Messages that are not the page's console calls (those
                // reach DevTools with their values) are Log entries.
                if !matches!(args.get(2), Some(HostValue::Bool(true))) {
                    self.log_entry(&level, &msg);
                }
                self.log(format!("console.{level}: {msg}"));
                HostValue::Undefined
            }
            // `chrominos.send` for the browser's own pages, top-level only.
            "webui" => {
                let allowed = self.webui && !self.framed;
                if args.is_empty() {
                    return HostValue::Bool(allowed);
                }
                if !allowed {
                    return HostValue::Undefined;
                }
                let input = serde_json::from_str(&s(1)).unwrap_or_default();
                HostValue::String(crate::webui::call(&s(0), &input).to_string())
            }
            // `chrome.*` for extensions (ADR-0060): the API's script, an
            // injected stylesheet, or a call answered in `extension_api`.
            "ext" => match s(0).as_str() {
                "api" => HostValue::String(crate::extension_api::SOURCE.to_owned()),
                "take" => self.ext_queue.pop_front().map_or(HostValue::Null, HostValue::String),
                "sheet" => {
                    let css = s(1);
                    if matches!(arg(2), Some(HostValue::Bool(true))) {
                        if let Some(i) = self.doc.injected_sheets.iter().position(|t| *t == css) {
                            self.doc.injected_sheets.remove(i);
                        }
                    } else {
                        self.doc.injected_sheets.push(css);
                    }
                    self.dirty = true;
                    self.laid_out = None;
                    self.style_stale = true;
                    HostValue::Undefined
                }
                "world" => {
                    crate::extension_api::add_world(self.ctx, &s(1));
                    HostValue::Undefined
                }
                name => {
                    let input = serde_json::from_str(&s(1)).unwrap_or_default();
                    match crate::extension_api::call(self.ctx, name, &input) {
                        serde_json::Value::Null => HostValue::Null,
                        v => HostValue::String(v.to_string()),
                    }
                }
            },
            "devtools" => {
                self.devtools_out.push(s(0));
                HostValue::Undefined
            }
            "devtoolsLog" => {
                self.devtools_log_on = matches!(args.first(), Some(HostValue::Bool(true)));
                if self.devtools_log_on {
                    self.devtools_out.extend(self.devtools_log.drain(..));
                } else if matches!(args.first(), Some(HostValue::String(c)) if c == "clear") {
                    self.devtools_log.clear();
                }
                HostValue::Undefined
            }
            "print" => {
                // Chrome opens print preview after the task; a later
                // navigation in the same task wins.
                if self.navigation.is_none() {
                    self.navigation = Some(crate::Navigation::Print);
                }
                HostValue::Undefined
            }
            "navigate" => {
                if let Ok(u) = Url::parse(&s(0)) {
                    self.navigation = Some(crate::Navigation::Url(u));
                }
                HostValue::Undefined
            }
            "download" => {
                let from = self.base.clone();
                if let Ok(u) = Url::parse(&s(0)) {
                    // Chrome honours `download` only for the document's
                    // origin, `data:` and `blob:` (else it navigates).
                    let same = matches!(u.scheme(), "data" | "blob") || from.as_ref().is_some_and(|f| f.origin() == u.origin() || (f.scheme() == "file" && u.scheme() == "file"));
                    let name = Some(s(1).trim().to_owned()).filter(|n| !n.is_empty());
                    self.navigation = Some(if same { crate::Navigation::Download(u, name) } else { crate::Navigation::Url(u) });
                }
                HostValue::Undefined
            }
            "scrollToFragment" => {
                self.fragment_scroll = true;
                HostValue::Undefined
            }
            "setUrl" => {
                if let Ok(u) = Url::parse(&s(0)) {
                    self.base = Some(u.clone());
                    self.url_change = Some(u);
                }
                HostValue::Undefined
            }
            "submitForm" => {
                if let Some(n) = self.node(arg(0)) {
                    self.navigation = Some(crate::Navigation::SubmitForm(n, self.node(arg(1))));
                }
                HostValue::Undefined
            }
            "focus" => {
                self.focus_request = Some(self.node(arg(0)));
                HostValue::Undefined
            }
            // The focus moved (`:focus`, `:focus-within`): a restyle.
            "focusState" => {
                let to = self.node(arg(0));
                if self.doc.interaction.focus != to {
                    self.doc.interaction.focus = to;
                    self.laid_out = None;
                    self.style_stale = true;
                }
                HostValue::Undefined
            }
            "url" => HostValue::String(self.base.as_ref().map_or_else(|| "about:blank".to_owned(), ToString::to_string)),
            "ua" => HostValue::String(chrominos_net::USER_AGENT.to_owned()),
            "viewport" => HostValue::Array(vec![HostValue::Number(self.viewport.0), HostValue::Number(self.viewport.1)]),
            "devicePixelRatio" => HostValue::Number(crate::device_scale()),
            "highMediaEngagement" => HostValue::Bool(self.base.as_ref().and_then(Url::host_str).is_some_and(high_media_engagement)),
            // `matchMedia(q).matches`: the query against the viewport, as
            // the style system evaluates `@media`.
            "mediaMatches" => {
                let tokens = chrominos_css::tokenizer::tokenize(&s(0));
                #[allow(clippy::cast_possible_truncation)]
                let env = chrominos_css::MediaEnvironment { width: self.viewport.0 as f32, height: self.viewport.1 as f32, print: false };
                HostValue::Bool(chrominos_css::MediaQueryList::parse(&tokens).matches(&env))
            }
            // `CSS.supports()` (CSS Conditional 3 §8.1): the same answer
            // an `@supports` rule gets.
            "cssSupportsDecl" => HostValue::Bool(chrominos_css::supports::declaration_supported(&s(0), &s(1))),
            "cssSupportsText" => HostValue::Bool(chrominos_css::supports::text_holds(&s(0))),
            // Inline style declarations (CSSOM §6.6, chrominos_css::cssom):
            // a declaration's longhands, serialized, or null when invalid.
            "cssExpand" => {
                let name = s(0);
                let name = if name.starts_with("--") { name } else { chrominos_css::cssom::unalias(&name.to_ascii_lowercase()).to_owned() };
                match chrominos_css::cssom::expand(&name, &s(1)) {
                    Some(v) => HostValue::Array(v.into_iter().flat_map(|(n, v)| [HostValue::String(n), HostValue::String(v)]).collect()),
                    None => HostValue::Null,
                }
            }
            // The longhands a name stands for (itself for a longhand).
            "cssNames" => {
                let name = s(0);
                let name = if name.starts_with("--") { name } else { chrominos_css::cssom::unalias(&name.to_ascii_lowercase()).to_owned() };
                let names = chrominos_css::cssom::longhands(&name).unwrap_or_else(|| vec![name]);
                HostValue::Array(names.into_iter().map(HostValue::String).collect())
            }
            // [name, value, important, …] → cssText, or one property's value
            // or priority (a shorthand's from its longhands).
            "cssBlockText" | "cssGet" | "cssPriority" => {
                let flat = match args.get(usize::from(op != "cssBlockText")) {
                    Some(HostValue::Array(a)) => a.clone(),
                    _ => Vec::new(),
                };
                let decls: Vec<chrominos_css::cssom::Decl> = flat
                    .chunks(3)
                    .map(|c| chrominos_css::cssom::Decl {
                        name: c[0].as_str().into_owned(),
                        value: c.get(1).map(|v| v.as_str().into_owned()).unwrap_or_default(),
                        important: matches!(c.get(2), Some(HostValue::Bool(true))),
                    })
                    .collect();
                if op == "cssBlockText" {
                    HostValue::String(chrominos_css::cssom::serialize_block(&decls))
                } else {
                    let prop = s(0);
                    let prop = if prop.starts_with("--") { prop } else { chrominos_css::cssom::unalias(&prop.to_ascii_lowercase()).to_owned() };
                    if let Some(d) = decls.iter().find(|d| d.name == prop) {
                        if op == "cssGet" { HostValue::String(d.value.clone()) } else { HostValue::Bool(d.important) }
                    } else if op == "cssGet" {
                        HostValue::String(chrominos_css::cssom::shorthand_value(&prop, &decls))
                    } else {
                        let lh = chrominos_css::cssom::longhands(&prop).unwrap_or_default();
                        HostValue::Bool(!lh.is_empty() && lh.iter().all(|l| decls.iter().any(|d| &d.name == l && d.important)))
                    }
                }
            }
            "resolve" => {
                let href = s(0);
                let base = self.doc_base();
                match base.as_ref().map_or_else(|| Url::parse(&href), |b| b.join(&href)) {
                    Ok(u) => HostValue::String(u.to_string()),
                    Err(_) => HostValue::Null,
                }
            }
            "netStart" => self.net.start(self.base.as_ref(), args),
            "netTake" => self.net.take(self.base.as_ref(), args),
            "netReady" => self.net.ready(args),
            "netDone" => self.net.done(args),
            "netHead" => self.net.head(self.base.as_ref(), args),
            "netRead" => self.net.read(args),
            "netAbort" => self.net.abort(args),
            "wsOpen" => self.sockets.open(self.base.as_ref(), args),
            "wsSend" => self.sockets.send(args),
            "wsClose" => self.sockets.close(args),
            "wsPoll" => self.sockets.poll(args),
            "framed" => HostValue::Bool(self.framed),
            op if op.starts_with("crypto") => crate::crypto::call(op, args),
            "compress" | "decompress" => crate::compression::call(op, args),
            // Video players (FR-MEDIA-2). Without a player set (a worker,
            // or an embedder without media), every source fails.
            "mediaSupported" => HostValue::Bool(self.media.is_some()),
            "av1Supported" => HostValue::Bool(self.media.is_some() && chrominos_media::av1_supported()),
            "mediaOpen" => {
                let (Some(m), Some(n)) = (&self.media, self.node(arg(0))) else { return HostValue::Bool(false) };
                let Ok(url) = Url::parse(&s(1)) else { return HostValue::Bool(false) };
                let flag = |i: usize| matches!(arg(i), Some(HostValue::Bool(true)));
                m.open(n.index(), &url, flag(2), flag(3));
                // Script's players outlive their element's place in the
                // document (`new Audio(url).play()`).
                m.pin(n.index());
                HostValue::Bool(true)
            }
            // Loads a web font for `FontFace.load()` (CSS Font Loading §2.2):
            // true when the file arrives and is a font the text stack reads
            // (`@font-face` fonts in the page's sheets are usually cached
            // already: the engine loads them before scripts run).
            "fontLoad" => {
                if chrominos_text::webfont::source_state(&s(0)) == Some(true) {
                    return HostValue::Bool(true);
                }
                let ok = arg(0)
                    .and_then(|v| Url::parse(&v.as_str()).ok())
                    .filter(|u| matches!(u.scheme(), "http" | "https" | "file" | "data"))
                    .and_then(|u| chrominos_net::fetch(&u).ok())
                    .filter(|r| (200..300).contains(&r.status))
                    .and_then(|r| chrominos_text::FontContext::global().load_web_font(&r.body));
                HostValue::Bool(ok.is_some())
            }
            // What the engine's fetch of font `url` for rendering gave:
            // true (loaded), false (failed) or null (not fetched).
            "fontSourceState" => chrominos_text::webfont::source_state(&s(0)).map_or(HostValue::Null, HostValue::Bool),
            // The families the document's text asked for, one
            // `family\tweight\titalic` line each (lower-cased).
            "fontRequests" => HostValue::String(
                chrominos_text::webfont::requests().into_iter().map(|(f, w, i)| format!("{f}\t{w}\t{}", u8::from(i))).collect::<Vec<_>>().join("\n"),
            ),
            // ---- Media Source Extensions (FR-MEDIA-4) ----
            "mediaClose" => {
                if let (Some(m), Some(n)) = (&self.media, self.node(arg(0))) {
                    m.close(n.index());
                }
                HostValue::Undefined
            }
            "mseOpen" => {
                let (Some(m), Some(n)) = (&self.media, self.node(arg(0))) else { return HostValue::Bool(false) };
                m.open_source(n.index(), matches!(arg(1), Some(HostValue::Bool(true))));
                m.pin(n.index());
                HostValue::Bool(m.has(n.index()))
            }
            "mseAddBuffer" => {
                let (Some(m), Some(n)) = (&self.media, self.node(arg(0))) else { return HostValue::Null };
                #[allow(clippy::cast_precision_loss)]
                m.source_add_buffer(n.index(), matches!(arg(1), Some(HostValue::Bool(true))))
                    .map_or(HostValue::Null, |i| HostValue::Number(i as f64))
            }
            // mseAppend(el, buffer, bytes, timestampOffset) → null, or why
            // the bytes could not be taken.
            "mseAppend" => {
                let (Some(m), Some(n)) = (&self.media, self.node(arg(0))) else { return HostValue::String("no media source".into()) };
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let buffer = arg(1).and_then(HostValue::as_number).unwrap_or(0.0) as usize;
                let bytes: Vec<u8> = s(2).chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(0)).collect();
                match m.source_append(n.index(), buffer, &bytes, arg(3).and_then(HostValue::as_number).unwrap_or(0.0)) {
                    Ok(()) => HostValue::Null,
                    Err(e) => HostValue::String(e),
                }
            }
            "mseRemove" => {
                if let (Some(m), Some(n)) = (&self.media, self.node(arg(0))) {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let buffer = arg(1).and_then(HostValue::as_number).unwrap_or(0.0) as usize;
                    let t = |i: usize| arg(i).and_then(HostValue::as_number).unwrap_or(0.0);
                    m.source_remove(n.index(), buffer, t(2), if t(3) >= 1e17 { f64::INFINITY } else { t(3) });
                }
                HostValue::Undefined
            }
            // mseRanges(el, buffer|null) → [start, end, …] in seconds.
            "mseRanges" => {
                let (Some(m), Some(n)) = (&self.media, self.node(arg(0))) else { return HostValue::Array(Vec::new()) };
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let buffer = arg(1).and_then(HostValue::as_number).map(|b| b as usize);
                HostValue::Array(
                    m.source_ranges(n.index(), buffer)
                        .into_iter()
                        .flat_map(|(a, b)| [HostValue::Number(a), HostValue::Number(b)])
                        .collect(),
                )
            }
            // mseState(el, duration|null, ended).
            "mseState" => {
                if let (Some(m), Some(n)) = (&self.media, self.node(arg(0))) {
                    let d = arg(1).and_then(HostValue::as_number).map(|d| if d >= 1e17 { f64::INFINITY } else { d });
                    m.source_state(n.index(), d, matches!(arg(2), Some(HostValue::Bool(true))));
                }
                HostValue::Undefined
            }
            "mediaVolume" => {
                if let (Some(m), Some(n)) = (&self.media, self.node(arg(0))) {
                    m.set_volume(
                        n.index(),
                        arg(1).and_then(HostValue::as_number).unwrap_or(1.0),
                        matches!(arg(2), Some(HostValue::Bool(true))),
                    );
                }
                HostValue::Undefined
            }
            "mediaPlay" | "mediaPause" | "mediaSeek" | "mediaLoop" => {
                if let (Some(m), Some(n)) = (&self.media, self.node(arg(0))) {
                    let k = n.index();
                    match op {
                        "mediaPlay" => m.play(k),
                        "mediaPause" => m.pause(k),
                        "mediaSeek" => m.seek(k, arg(1).and_then(HostValue::as_number).unwrap_or(0.0)),
                        _ => m.set_loop(k, matches!(arg(1), Some(HostValue::Bool(true)))),
                    }
                }
                HostValue::Undefined
            }
            "mediaStatus" => {
                let Some(st) = self.media.as_ref().zip(self.node(arg(0))).and_then(|(m, n)| m.status(n.index())) else {
                    return HostValue::Null;
                };
                HostValue::Array(vec![
                    HostValue::Number(f64::from(st.ready_state)),
                    HostValue::Number(st.time),
                    HostValue::Number(st.duration),
                    HostValue::Number(f64::from(st.width)),
                    HostValue::Number(f64::from(st.height)),
                    HostValue::Bool(st.paused),
                    HostValue::Bool(st.ended),
                    HostValue::Bool(st.seeking),
                    st.error.map_or(HostValue::Null, HostValue::String),
                    #[allow(clippy::cast_precision_loss)]
                    HostValue::Number(st.frames as f64),
                ])
            }
            "parentOrigin" => self.parent_origin.clone().map_or(HostValue::Null, HostValue::String),
            // ---- IndexedDB's backing store (see crate::idb) ----
            // Each op's first two arguments: the origin and the database.
            op if op.starts_with("idb") => self.idb_op(op, args),
            // ---- localStorage kept between runs (see crate::storage) ----
            "storageLoad" => crate::storage::load(&s(0)).map_or(HostValue::Null, HostValue::String),
            "storageSet" => {
                crate::storage::set(&s(0), &s(1), &s(2));
                HostValue::Undefined
            }
            "storageRemove" => {
                crate::storage::remove(&s(0), Some(&s(1)));
                HostValue::Undefined
            }
            "storageClear" => {
                crate::storage::remove(&s(0), None);
                HostValue::Undefined
            }
            "windowName" => HostValue::String(self.window_name.clone()),
            // ---- workers and transferred ports (see crate::mail) ----
            "isWorker" => HostValue::Bool(self.worker.is_some()),
            "workerName" => HostValue::String(self.worker.as_ref().map(|w| w.name.clone()).unwrap_or_default()),
            "workerModule" => HostValue::Bool(self.worker.as_ref().is_some_and(|w| w.module)),
            // workerStart(url, source|null, name, module): the new worker's id.
            "workerStart" => {
                crate::mail::trace(|| {
                    format!(
                        "ctx {} {op} {:?}",
                        self.ctx,
                        args.iter().map(|a| a.as_str().chars().take(160).collect::<String>()).collect::<Vec<_>>()
                    )
                });
                let Ok(url) = Url::parse(&s(0)) else { return HostValue::Null };
                let source = arg(1).filter(|v| !matches!(v, HostValue::Null | HostValue::Undefined)).map(|v| v.as_str().into_owned());
                let ctx = crate::mail::new_context();
                self.workers.push(crate::worker::WorkerHandle::spawn(self.ctx, ctx, url, source, s(2), arg(3).is_some_and(HostValue::truthy), self.base.clone(), self.echo, self.limits));
                HostValue::Number(ctx as f64)
            }
            "workerPost" => {
                crate::mail::trace(|| {
                    format!(
                        "ctx {} {op} {:?}",
                        self.ctx,
                        args.iter().map(|a| a.as_str().chars().take(160).collect::<String>()).collect::<Vec<_>>()
                    )
                });
                if let Some(ctx) = self.owned_worker(arg(0)) {
                    crate::mail::send(ctx, crate::mail::Mail::FromOwner(s(1)));
                }
                HostValue::Undefined
            }
            "workerTerminate" => {
                crate::mail::trace(|| format!("ctx {} terminates worker {:?}", self.ctx, num_id(arg(0))));
                if let Some(ctx) = self.owned_worker(arg(0)) {
                    self.workers.retain(|w| w.ctx != ctx); // dropping the handle ends the worker
                }
                HostValue::Undefined
            }
            // In a worker: `postMessage()` to the owner, `close()`.
            "ownerPost" => {
                crate::mail::trace(|| {
                    format!(
                        "ctx {} {op} {:?}",
                        self.ctx,
                        args.iter().map(|a| a.as_str().chars().take(160).collect::<String>()).collect::<Vec<_>>()
                    )
                });
                if let Some(w) = &self.worker {
                    crate::mail::send(w.owner, crate::mail::Mail::FromWorker(self.ctx, s(0)));
                }
                HostValue::Undefined
            }
            "workerClose" => {
                if self.worker.is_some() {
                    crate::mail::end_context(self.ctx);
                }
                HostValue::Undefined
            }
            // importScripts(): the script's text, fetched synchronously.
            "importScript" => match Url::parse(&s(0)).ok().map(|u| crate::fetch_script_as(&u, "script", "no-cors", self.base.as_ref()).map(|(_, t)| t)) {
                Some(Ok(text)) => HostValue::String(text),
                _ => HostValue::Null,
            },
            // A line for the `CHROMINOS_MSG_LOG` trace from the prelude.
            "msgTrace" => {
                crate::mail::trace(|| format!("ctx {} {}", self.ctx, s(0)));
                HostValue::Undefined
            }
            // BroadcastChannel (HTML §9.6): its messages go through the
            // process-wide registry, to this context as well as others.
            #[allow(clippy::cast_precision_loss)]
            "bcOpen" => HostValue::Number(crate::mail::broadcast_open(self.ctx, &s(0), &s(1)) as f64),
            "bcPost" => {
                if let Some(id) = num_id(arg(0)) {
                    crate::mail::broadcast_post(id, &s(1));
                }
                HostValue::Undefined
            }
            "bcClose" => {
                if let Some(id) = num_id(arg(0)) {
                    crate::mail::broadcast_close(id);
                }
                HostValue::Undefined
            }
            "portChannel" => HostValue::Number(crate::mail::new_channel(self.ctx) as f64),
            "portRelease" | "portAdopt" | "portPost" | "portClose" => {
                crate::mail::trace(|| {
                    format!(
                        "ctx {} {op} {:?}",
                        self.ctx,
                        args.iter().map(|a| a.as_str().chars().take(160).collect::<String>()).collect::<Vec<_>>()
                    )
                });
                let (Some(channel), Some(end)) = (num_id(arg(0)), num_id(arg(1)).or(Some(0))) else { return HostValue::Undefined };
                let end = u8::from(end == 1);
                match op {
                    "portRelease" => crate::mail::release(channel, end),
                    "portAdopt" => crate::mail::adopt(channel, end, self.ctx),
                    "portPost" => crate::mail::post(channel, end, s(2)),
                    _ => crate::mail::close(channel),
                }
                HostValue::Undefined
            }
            // Time zones for `Intl.DateTimeFormat` (from the system's tz
            // database, through jiff).
            "tzDefault" => HostValue::String(match &self.time_zone {
                Some(tz) => tz.clone(),
                None => jiff::tz::TimeZone::system().iana_name().unwrap_or("UTC").to_owned(),
            }),
            // tzCanon(name): the zone's IANA name as the database spells
            // it (case-insensitive lookup), or null.
            "tzCanon" => match jiff::tz::TimeZone::get(&s(0)) {
                Ok(tz) => tz.iana_name().map_or(HostValue::Null, |n| HostValue::String(n.to_owned())),
                Err(_) => HostValue::Null,
            },
            // tzInfo(name, epochMs): [offset seconds, is DST, abbreviation].
            "tzInfo" => {
                let tz = jiff::tz::TimeZone::get(&s(0)).unwrap_or(jiff::tz::TimeZone::UTC);
                let ms = arg(1).and_then(HostValue::as_number).unwrap_or(0.0);
                #[allow(clippy::cast_possible_truncation)]
                let ts = jiff::Timestamp::from_millisecond(ms.clamp(-8.64e15, 8.64e15) as i64).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
                let info = tz.to_offset_info(ts);
                // Ireland keeps "negative DST" in the tz database (winter is
                // its daylight time); ICU, and so Chrome, use the rearguard
                // form, where summer is. Flip it when the daylight half of
                // the year has the lower offset.
                let other = tz.to_offset_info(ts.checked_add(jiff::SignedDuration::from_hours(24 * 182)).unwrap_or(ts));
                let dst = info.dst().is_dst();
                let negative =
                    dst != other.dst().is_dst() && if dst { info.offset() < other.offset() } else { other.offset() < info.offset() };
                HostValue::Array(vec![
                    HostValue::Number(f64::from(info.offset().seconds())),
                    HostValue::Bool(dst != negative),
                    HostValue::String(info.abbreviation().to_owned()),
                ])
            }
            // canvasSource(): canvas.js, which the prelude loads on first use.
            "canvasSource" => HostValue::String(crate::CANVAS.to_owned()),
            // intlSource(): intl.js, which intl-stub.js loads on first use.
            "intlSource" => HostValue::String(crate::INTL.to_owned()),
            "tzList" => HostValue::Array(jiff::tz::db().available().map(|n| HostValue::String(n.as_str().to_owned())).collect()),
            // randomBytes(n): n bytes from the OS's secure random source
            // (`crypto.getRandomValues`), as a Latin-1 string.
            "randomBytes" => {
                let n = args.first().and_then(HostValue::as_number).map_or(0, |v| v.clamp(0.0, 65_536.0) as usize);
                let mut buf = vec![0u8; n];
                if getrandom::getrandom(&mut buf).is_err() {
                    return HostValue::Null;
                }
                HostValue::String(buf.iter().map(|&b| char::from(b)).collect())
            }
            // postMessage(kind 'parent'|'frame', iframe id, json, targetOrigin)
            "postMessage" => {
                let s = |i: usize| args.get(i).map(|v| v.as_str().into_owned()).unwrap_or_default();
                let mut target_origin = s(3);
                if target_origin == "/" {
                    target_origin = self.base.as_ref().map_or_else(|| "null".to_owned(), |b| b.origin().ascii_serialization());
                }
                let (data, kind) = (s(2), s(0));
                let msg = if kind == "parent" {
                    self.framed.then_some(crate::OutMessage::ToParent { data, target_origin })
                } else if kind == "sibling" {
                    self.framed.then(|| crate::OutMessage::ToSibling { name: s(1), data, target_origin })
                } else {
                    self.node(args.get(1)).map(|frame| crate::OutMessage::ToFrame { frame, data, target_origin })
                };
                self.outbox.extend(msg);
                HostValue::Undefined
            }
            // document.cookie (FR-NET-12): the process cookie jar, for the
            // document's URL; HttpOnly cookies stay hidden.
            "cookieGet" => HostValue::String(self.base.as_ref().map(chrominos_net::cookies::script_cookies).unwrap_or_default()),
            "cookieSet" => {
                if let (Some(b), Some(v)) = (&self.base, args.first()) {
                    chrominos_net::cookies::set_from_script(b, &v.as_str());
                }
                HostValue::Undefined
            }
            // Geometry (FR-JS-5, CSSOM View): coordinates relative to the
            // viewport, as scripts see them.
            "geom" => self.geometry(self.node(arg(0))),
            "isSvg" => HostValue::Bool(self.node(arg(0)).is_some_and(|n| self.is_svg(n))),
            // svgBBox(el) → [x, y, width, height] in the element's user
            // space, null when it shows nothing.
            "svgBBox" => {
                let Some(n) = self.node(arg(0)) else { return HostValue::Null };
                self.lay_out();
                match self.laid_out.as_deref().and_then(|l| l.svg_bounding_box(&self.doc, n)) {
                    Some(b) => HostValue::Array(b.iter().map(|&v| HostValue::Number(f64::from(v))).collect()),
                    None => HostValue::Null,
                }
            }
            // `getComputedStyle`: [name, value, name, value, …]; null without
            // a computed style, undefined without a layout provider.
            "computedStyle" => {
                let Some(n) = self.node(arg(0)).filter(|&n| self.is_element(n) && self.is_connected(n)) else { return HostValue::Null };
                self.lay_out();
                let Some(layout) = self.laid_out.as_deref() else { return HostValue::Undefined };
                match layout.computed_style(&self.doc, n) {
                    Some(props) => HostValue::Array(
                        props.into_iter().flat_map(|(k, v)| [HostValue::String(k.to_owned()), HostValue::String(v)]).collect(),
                    ),
                    None => HostValue::Null,
                }
            }
            // computedValue(el, property) → the resolved value, null for
            // a property the engine does not compute (or no box to ask),
            // undefined without a layout provider.
            "computedValue" => {
                let Some(n) = self.node(arg(0)).filter(|&n| self.is_element(n) && self.is_connected(n)) else { return HostValue::Null };
                self.lay_out();
                let Some(layout) = self.laid_out.as_deref() else { return HostValue::Undefined };
                if !self.computed.contains_key(&n) {
                    let Some(props) = layout.computed_style(&self.doc, n) else { return HostValue::Null };
                    self.computed.insert(n, props.into_iter().collect());
                }
                let name = arg(1).map(HostValue::as_str).unwrap_or_default();
                self.computed.get(&n).and_then(|m| m.get(&*name)).map_or(HostValue::Null, |v| HostValue::String(v.clone()))
            }
            "geomAt" => {
                let (sx, sy) = self.viewport_scroll();
                #[allow(clippy::cast_possible_truncation)]
                let (x, y) = (
                    arg(0).and_then(HostValue::as_number).unwrap_or(f64::NAN) as f32,
                    arg(1).and_then(HostValue::as_number).unwrap_or(f64::NAN) as f32,
                );
                let Some(layout) = self.laid_out() else { return HostValue::Null };
                opt(layout.element_at(x + sx, y + sy))
            }
            // The caret in editable content moved (or went: null), and the
            // other end of its selection (null when collapsed).
            "editCaret" => {
                let point = |n: usize, o: usize| {
                    self.node(arg(n)).map(|node| {
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        let off = arg(o).and_then(HostValue::as_number).unwrap_or(0.0).max(0.0) as usize;
                        (node, off)
                    })
                };
                let (at, from) = (point(0, 1), point(2, 3));
                self.doc.interaction.caret = at;
                self.doc.interaction.caret_anchor = from.filter(|_| at.is_some());
                HostValue::Undefined
            }
            // Where a caret at (node, offset) is drawn: [x, top, height]
            // in viewport coordinates, or null.
            "caretRect" => {
                let Some(n) = self.node(arg(0)) else { return HostValue::Null };
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let o = arg(1).and_then(HostValue::as_number).unwrap_or(0.0).max(0.0) as usize;
                let (sx, sy) = self.viewport_scroll();
                self.lay_out();
                let Some(layout) = self.laid_out.as_deref() else { return HostValue::Null };
                match layout.caret_rect(&self.doc, n, o) {
                    Some((x, top, h)) => HostValue::Array(vec![HostValue::Number(f64::from(x - sx)), HostValue::Number(f64::from(top - sy)), HostValue::Number(f64::from(h))]),
                    None => HostValue::Null,
                }
            }
            // The caret position under viewport point (x, y), in the text
            // inside element `within` (or anywhere): [text node, offset].
            "caretAt" => {
                let (sx, sy) = self.viewport_scroll();
                #[allow(clippy::cast_possible_truncation)]
                let (x, y) = (
                    arg(0).and_then(HostValue::as_number).unwrap_or(f64::NAN) as f32,
                    arg(1).and_then(HostValue::as_number).unwrap_or(f64::NAN) as f32,
                );
                let within = self.node(arg(2));
                self.lay_out();
                let Some(layout) = self.laid_out.as_deref() else { return HostValue::Null };
                match layout.caret_at(&self.doc, x + sx, y + sy, within) {
                    #[allow(clippy::cast_precision_loss)]
                    Some((n, o)) => HostValue::Array(vec![opt(Some(n)), HostValue::Number(o as f64)]),
                    None => HostValue::Null,
                }
            }
            // `scrollTop`/`scrollLeft` set, or `scrollTo()` on an element:
            // either axis may be left as it is (null).
            "scrollSet" => {
                let Some(n) = self.node(arg(0)).filter(|&n| self.is_element(n) && self.is_connected(n)) else {
                    return HostValue::Undefined;
                };
                let num = |v: Option<&HostValue>, cur: f64| v.and_then(HostValue::as_number).filter(|x| x.is_finite()).unwrap_or(cur);
                if self.doc.document_element() == Some(n) {
                    // The scrolling element's are the viewport's (CSSOM
                    // View §6.6), within the document; the embedder is
                    // asked to scroll at the end of the task.
                    let (vx, vy) = self.viewport_scroll();
                    let Some((vw, vh)) = self.layout.as_ref().and_then(|l| l.0.viewport_size()) else { return HostValue::Undefined };
                    let Some((w, h)) = self.laid_out().map(crate::PageLayout::document_size) else { return HostValue::Undefined };
                    let (mx, my) = (f64::from((w - vw).max(0.0)), f64::from((h - vh).max(0.0)));
                    // Chrome keeps the position on whole device pixels.
                    let scale = crate::device_scale();
                    let snap = |v: f64| (v * scale + 0.5).floor() / scale;
                    #[allow(clippy::cast_possible_truncation)]
                    let to = (snap(num(arg(1), f64::from(vx)).clamp(0.0, mx)) as f32, snap(num(arg(2), f64::from(vy)).clamp(0.0, my)) as f32);
                    if to != (vx, vy) {
                        // `scroll` follows a task that moved the view, even
                        // there and back.
                        self.view_scrolled = true;
                        // Before the first rendering update (in the load),
                        // where it was is the view the next one compares
                        // with, so `scroll` fires then, as in Chrome.
                        if self.seen_view.is_none()
                            && let Some(l) = self.layout.as_ref()
                        {
                            self.seen_view =
                                Some(SeenView { size: Some((vw, vh)), scroll: (vx, vy), elements: l.0.scroll_positions().into_iter().collect() });
                        }
                        self.scrolls.insert(n, to);
                        self.laid_out = None;
                    }
                    return HostValue::Undefined;
                }
                if self.doc.body() == Some(n) {
                    return HostValue::Undefined; // not the scrolling element (no quirks mode)
                }
                let cur = match self.geometry(Some(n)) {
                    HostValue::Array(g) => match g.get(4) {
                        Some(HostValue::Array(s)) => (s[0].as_number().unwrap_or(0.0), s[1].as_number().unwrap_or(0.0)),
                        _ => return HostValue::Undefined,
                    },
                    _ => return HostValue::Undefined,
                };
                #[allow(clippy::cast_possible_truncation)]
                let to = (num(arg(1), cur.0).max(0.0) as f32, num(arg(2), cur.1).max(0.0) as f32);
                self.scrolls.insert(n, to);
                self.laid_out = None;
                HostValue::Undefined
            }
            "geomDoc" => {
                let Some(layout) = self.laid_out() else { return HostValue::Null };
                let (w, h) = layout.document_size();
                HostValue::Array(vec![HostValue::Number(f64::from(w)), HostValue::Number(f64::from(h))])
            }
            "viewportScroll" => {
                // Up to date with the document (CSSOM View §4: `scrollY`
                // updates layout): a page that got shorter moves the view.
                self.lay_out();
                let (x, y) = self.viewport_scroll();
                HostValue::Array(vec![HostValue::Number(f64::from(x)), HostValue::Number(f64::from(y))])
            }
            "touch" => {
                self.dirty = true;
                HostValue::Undefined
            }
            // WebGL (FR-WEBGL-1): gl(canvas, op, ...args) on the canvas's context.
            "gl" => {
                let r = match self.node(args.first()).map(NodeId::index) {
                    Some(node) => self.canvas.gl(node, args.get(1..).unwrap_or(&[])),
                    None => HostValue::Null,
                };
                self.dirty |= self.canvas.has_changes();
                r
            }
            "webglSource" => HostValue::String(crate::WEBGL.to_owned()),
            "gpu" => {
                // args: op, then its arguments; the canvas operations name a
                // canvas node first, copyExternal its source's second.
                let op = args.first().map(|v| v.as_str().into_owned()).unwrap_or_default();
                let node = match op.as_str() {
                    "configure" | "unconfigure" | "currentTexture" | "present" => self.node(args.get(1)).map(NodeId::index),
                    _ => None,
                };
                let mut a = args.to_vec();
                if op == "copyExternal"
                    && let Some(n) = self.node(args.get(2)).map(NodeId::index)
                {
                    a[2] = HostValue::Number(n as f64);
                }
                let r = self.canvas.gpu(node, &a);
                self.dirty |= self.canvas.has_changes();
                r
            }
            "webgpuSource" => HostValue::String(crate::WEBGPU.to_owned()),
            // Canvas 2D (canvas.rs). Most operations take the canvas element
            // first; a few need no canvas.
            "cvColor" | "cvFont" | "cvFontParts" | "cvInPath" | "cvInStroke" | "cvMeasure" => self.canvas.call(op, None, args),
            op if op.starts_with("cv") || op == "imgSize" || op == "imgDrop" => {
                if op == "imgDrop" {
                    self.note_image_change(arg(0));
                }
                let node = self.node(args.first()).map(NodeId::index);
                let r = self.canvas.call(op, node, args.get(1..).unwrap_or(&[]));
                // A drawn canvas must be repainted.
                self.dirty |= self.canvas.has_changes();
                r
            }
            // imgStart(url, cors) → request id: an `<img>`'s image, a no-cors
            // subresource unless `crossorigin` asks for a CORS request.
            "imgStart" => {
                let href = s(0);
                let url = match &self.doc_base() {
                    Some(b) => b.join(&href).ok(),
                    None => Url::parse(&href).ok(),
                };
                match url {
                    Some(u) if matches!(arg(1), Some(HostValue::Bool(true))) => self.net.start(
                        self.base.as_ref(),
                        &[HostValue::String("GET".into()), HostValue::String(u.to_string()), HostValue::Array(Vec::new()), HostValue::Null],
                    ),
                    Some(u) => self.net.start_subresource(&[HostValue::String(u.to_string())]),
                    None => HostValue::Null,
                }
            }
            // imgTake(img, id) → [width, height] once decoded, or null (a
            // network error, error status or undecodable image).
            "imgTake" => {
                let (Some(node), Some(id)) = (self.node(arg(0)), arg(1).and_then(HostValue::as_number)) else { return HostValue::Null };
                self.note_image_change(arg(0));
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let Ok((resp, no_cors)) = self.net.take_raw(self.base.as_ref(), id as u32) else { return HostValue::Null };
                if !(200..300).contains(&resp.status) {
                    return HostValue::Null;
                }
                // A cross-origin image fetched without CORS taints a canvas
                // it is drawn on (HTML §4.12.5.4); data: URLs do not.
                let page = self.base.as_ref().map(|b| b.origin().ascii_serialization());
                let tainted = no_cors && resp.url.scheme() != "data" && Some(resp.url.origin().ascii_serialization()) != page;
                let r = self.canvas.decode_image(node.index(), &resp.body, tainted);
                // The engine paints the image (FR-JS-15): lay out again.
                self.dirty |= self.canvas.has_changes();
                r
            }
            // imgBytes(img, bytes) → [width, height] or null: an image from a
            // blob: URL, whose bytes the prelude holds.
            "imgBytes" => {
                let Some(node) = self.node(arg(0)) else { return HostValue::Null };
                self.note_image_change(arg(0));
                let bytes: Vec<u8> = s(1).chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(0)).collect();
                let r = self.canvas.decode_image(node.index(), &bytes, false);
                self.dirty |= self.canvas.has_changes();
                r
            }
            "subresourceStart" => {
                let href = args.first().map(|v| v.as_str().into_owned()).unwrap_or_default();
                let url = match &self.doc_base() {
                    Some(b) => b.join(&href).ok(),
                    None => Url::parse(&href).ok(),
                };
                match url {
                    Some(u) => self.net.start_subresource(&[HostValue::String(u.to_string())]),
                    None => HostValue::Null,
                }
            }
            "live" => HostValue::Bool(self.live),
            "urlParts" => crate::net::url_parts(args),
            "apiLog" => HostValue::Bool(std::env::var_os("CHROMINOS_API_LOG").is_some_and(|v| v != "0")),
            "fullStacks" => HostValue::Bool(std::env::var_os("CHROMINOS_JS_STACK").is_some_and(|v| v != "0")),
            _ => HostValue::Undefined,
        }
    }

    fn remove_children(&mut self, n: NodeId) {
        let kids: Vec<NodeId> = self.doc.children(n).collect();
        for k in kids {
            self.doc.detach(k);
        }
    }

    /// Parses `html` as body content and imports the nodes (detached) into
    /// the document. Scripts parsed this way never run (HTML §8.4).
    fn parse_fragment(&mut self, html: &str) -> Vec<NodeId> {
        let src = chrominos_html::parse_fragment_document(html);
        let Some(body) = src.body() else { return Vec::new() };
        let roots: Vec<NodeId> = src.children(body).collect();
        roots
            .into_iter()
            .map(|r| {
                let n = import(&src, r, &mut self.doc);
                self.mark_scripts_started(n);
                n
            })
            .collect()
    }

    fn mark_scripts_started(&mut self, n: NodeId) {
        let scripts: Vec<NodeId> = self.doc.descendants(n).filter(|&d| is_script(&self.doc, d)).collect();
        self.started.extend(scripts);
    }

    /// An option's `selected` attribute moves its selectedness unless
    /// script has made it dirty.
    fn selected_attr_changed(&mut self, n: NodeId, name: &str) {
        if name == "selected" && self.doc.node(n).as_element().is_some_and(|e| e.local_name == "option") {
            self.doc.option_attribute_changed(n);
        }
    }

    /// Parses what `document.write` inserted, up to the insertion point
    /// (to the end, once a script-created parser is closed). Stops at an
    /// inline script, returning `[id, text]` for the prelude to run before
    /// `write` returns (with the insertion point after it, until
    /// `docWriteResume`); at an external one, which blocks the parser until
    /// the load runs it, or runs now (fetched) in a script-created parser.
    fn pump_written(&mut self) -> HostValue {
        loop {
            let Some(p) = self.parser.as_mut() else { return HostValue::Null };
            let bounded = p.insertion_point().is_some();
            let chrominos_html::Pause::Script(n) = p.pump(&mut self.doc, bounded) else { return HostValue::Null };
            self.started.insert(n);
            if !crate::is_classic_script(&self.doc, n) {
                // A written module script runs after parsing, as a parsed
                // one does (ADR-0068).
                if self.parser_driven && crate::script_kind(&self.doc, n) == crate::ScriptKind::Module {
                    let async_ = self.doc.node(n).as_element().is_some_and(|e| e.attr("async").is_some());
                    if async_ { self.parser_async.push(n) } else { self.parser_deferred.push(n) }
                }
                continue;
            }
            let src = crate::script_source(&self.doc, n, self.base.as_ref());
            let text = match src {
                None => self.doc.text_content(n),
                Some(Err(())) => continue,
                Some(Ok(url)) => {
                    if self.parser_driven {
                        if crate::is_deferred(&self.doc, n) {
                            let async_ = self.doc.node(n).as_element().is_some_and(|e| e.attr("async").is_some());
                            if async_ { self.parser_async.push(n) } else { self.parser_deferred.push(n) }
                        } else {
                            self.parser_pending = Some(n);
                            return HostValue::Null;
                        }
                        continue;
                    }
                    match crate::fetch(&url) {
                        Ok(t) => t,
                        Err(_) => continue,
                    }
                }
            };
            if let Some(p) = self.parser.as_mut() {
                p.push_insertion_point();
            }
            #[allow(clippy::cast_precision_loss)]
            return HostValue::Array(vec![HostValue::Number(n.index() as f64), HostValue::String(text)]);
        }
    }

    /// Queues connected, not-yet-started scripts in `n`'s subtree (HTML
    /// "prepare the script element" on insertion).
    fn queue_scripts(&mut self, n: NodeId) {
        if !self.is_connected(n) {
            return;
        }
        let scripts: Vec<NodeId> = self.doc.descendants(n).filter(|&d| is_script(&self.doc, d)).collect();
        for sc in scripts {
            let el = self.doc.node(sc).as_element();
            let has_source = el.is_some_and(|e| e.attr("src").is_some()) || !self.doc.text_content(sc).is_empty();
            if has_source && !self.started.contains(&sc) {
                self.started.insert(sc);
                // An inline classic script runs at once, inside the call
                // that inserted it (HTML §4.12.1.1 "prepare the script
                // element": nothing to fetch, so it is executed
                // immediately): the prelude takes it right after the
                // insertion. One with a `src` waits for its fetch.
                if el.is_some_and(|e| e.attr("src").is_none()) && crate::is_classic_script(&self.doc, sc) {
                    self.inline_ready.push(sc);
                } else {
                    self.pending.push(sc);
                }
            }
        }
    }
}

pub(crate) fn is_script(doc: &Document, n: NodeId) -> bool {
    doc.node(n).as_element().is_some_and(|e| e.local_name == "script")
}

fn parse_selectors(src: &str) -> Option<Vec<Selector>> {
    let tokens = tokenize(src.trim());
    let sels = parse_selector_list(&tokens)?;
    // Pseudo-elements never match an element.
    Some(sels.into_iter().filter(|s| s.pseudo_element.is_none()).collect())
}

/// Copies `node` (and its subtree) from `src` into `dst`, detached.
fn import(src: &Document, node: NodeId, dst: &mut Document) -> NodeId {
    let copy = match &src.node(node).data {
        NodeData::Element(e) => dst.create_foreign_element(&e.local_name, e.attributes.clone()),
        NodeData::Text(t) => dst.create_text(t),
        NodeData::Comment(t) => dst.create_comment(t),
        NodeData::Doctype { name } => dst.create_doctype(name),
        NodeData::Document => dst.create_element(FRAGMENT, Vec::new()),
    };
    for c in src.children(node).collect::<Vec<_>>() {
        let cc = import(src, c, dst);
        dst.append_child(copy, cc);
    }
    if let Some(content) = src.template_content_of(node) {
        let into = dst.template_content(copy);
        for c in src.children(content).collect::<Vec<_>>() {
            let cc = import(src, c, dst);
            dst.append_child(into, cc);
        }
    }
    copy
}

fn clone_node(doc: &mut Document, node: NodeId, deep: bool) -> NodeId {
    let copy = match doc.node(node).data.clone() {
        NodeData::Element(e) => doc.create_foreign_element(&e.local_name, e.attributes),
        NodeData::Text(t) => doc.create_text(&t),
        NodeData::Comment(t) => doc.create_comment(&t),
        NodeData::Doctype { name } => doc.create_doctype(&name),
        NodeData::Document => doc.create_element(FRAGMENT, Vec::<Attribute>::new()),
    };
    if deep {
        for c in doc.children(node).collect::<Vec<_>>() {
            let cc = clone_node(doc, c, true);
            doc.append_child(copy, cc);
        }
    }
    // A deep clone of a template copies its contents (HTML §4.12.3
    // cloning steps).
    if let Some(content) = doc.template_content_of(node).filter(|_| deep) {
        let into = doc.template_content(copy);
        for c in doc.children(content).collect::<Vec<_>>() {
            let cc = clone_node(doc, c, true);
            doc.append_child(into, cc);
        }
    }
    copy
}

/// HTML fragment serialization (HTML §13.3), simplified: no namespaces.
pub(crate) fn serialize(doc: &Document, n: NodeId, out: &mut String) {
    match &doc.node(n).data {
        NodeData::Element(e) if e.local_name == FRAGMENT => {
            for c in doc.children(n).collect::<Vec<_>>() {
                serialize(doc, c, out);
            }
        }
        NodeData::Element(e) => {
            let _ = write!(out, "<{}", e.local_name);
            for a in &e.attributes {
                let _ = write!(out, " {}=\"{}\"", a.name, a.value.replace('&', "&amp;").replace('"', "&quot;").replace('\u{a0}', "&nbsp;").replace('<', "&lt;").replace('>', "&gt;"));
            }
            out.push('>');
            if chrominos_html::VOID_ELEMENTS.contains(&e.local_name.as_str()) {
                return;
            }
            let raw = matches!(e.local_name.as_str(), "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript");
            // A template serializes its contents (HTML §13.3).
            let from = doc.template_content_of(n).unwrap_or(n);
            for c in doc.children(from).collect::<Vec<_>>() {
                match &doc.node(c).data {
                    NodeData::Text(t) if raw => out.push_str(t),
                    _ => serialize(doc, c, out),
                }
            }
            let _ = write!(out, "</{}>", e.local_name);
        }
        NodeData::Text(t) => out.push_str(&t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\u{a0}', "&nbsp;")),
        NodeData::Comment(t) => {
            let _ = write!(out, "<!--{t}-->");
        }
        NodeData::Doctype { name } => {
            let _ = write!(out, "<!DOCTYPE {name}>");
        }
        NodeData::Document => {}
    }
}

/// A registry id (context, channel, port end) passed from script.
fn num_id(v: Option<&HostValue>) -> Option<u64> {
    let n = v?.as_number()?;
    (n.is_finite() && n >= 0.0 && n.fract() == 0.0 && n < 9.0e15).then_some(n as u64)
}

/// Sites Chrome lets play media with sound without a user gesture on a new
/// profile: its Media Engagement preload list (a component Chrome
/// downloads; sites where people usually play media) seeds the engagement
/// score that a fresh profile has not built up yet. Only the entries pages
/// here need are listed; a site matches with its subdomains.
const MEDIA_ENGAGEMENT_PRELOAD: &[&str] = &["youtube.com", "youtube-nocookie.com"];

fn high_media_engagement(host: &str) -> bool {
    MEDIA_ENGAGEMENT_PRELOAD.iter().any(|site| host == *site || host.strip_suffix(site).is_some_and(|rest| rest.ends_with('.')))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(html: &str) -> Host {
        Host::new(chrominos_html::parse_with_scripting(html, true), None, (800.0, 600.0), false)
    }

    fn num(v: &HostValue) -> HostValue {
        v.clone()
    }

    #[test]
    fn query_and_mutate() {
        let mut h = host("<!doctype html><body><div id=a class='x y'><p>1</p><p class=y>2</p></div>");
        let a = h.call("byId", &[HostValue::String("a".into())]);
        let HostValue::Array(found) = h.call("qsa", &[HostValue::Number(0.0), HostValue::String("#a > .y".into())]) else { panic!() };
        assert_eq!(found.len(), 1);
        assert_eq!(h.call("qsa", &[HostValue::Number(0.0), HostValue::String("p:::".into())]), HostValue::Null, "syntax error");
        let p = h.call("create", &[HostValue::String("SPAN".into())]);
        assert_eq!(h.call("name", &[num(&p)]), HostValue::String("span".into()));
        assert_eq!(h.call("insert", &[num(&a), num(&p), HostValue::Null]), HostValue::Bool(true));
        assert_eq!(h.call("insert", &[num(&p), num(&a), HostValue::Null]), HostValue::Bool(false), "cycle");
        h.call("setTextContent", &[num(&p), HostValue::String("<b>".into())]);
        assert_eq!(h.call("innerHTML", &[num(&a)]), HostValue::String("<p>1</p><p class=\"y\">2</p><span>&lt;b&gt;</span>".into()));
        h.call("setInnerHTML", &[num(&a), HostValue::String("<i>x</i><script>bad()</script>".into())]);
        assert_eq!(h.call("textContent", &[num(&a)]), HostValue::String("xbad()".into()));
        assert!(h.pending.is_empty(), "innerHTML scripts never run");
    }

    #[test]
    fn inserted_scripts_are_queued_once() {
        let mut h = host("<!doctype html><body>");
        let body = h.call("body", &[]);
        let s = h.call("create", &[HostValue::String("script".into())]);
        h.call("setAttr", &[num(&s), HostValue::String("src".into()), HostValue::String("a.js".into())]);
        let f = h.call("fragment", &[]);
        h.call("insert", &[num(&f), num(&s), HostValue::Null]);
        assert!(h.pending.is_empty(), "not connected");
        h.call("insert", &[num(&body), num(&f), HostValue::Null]);
        assert_eq!(h.pending.len(), 1, "fragment children are moved and the script queued");
        h.call("insert", &[num(&body), num(&s), HostValue::Null]);
        assert_eq!(h.pending.len(), 1, "already started");
    }

    #[test]
    fn bad_handles_are_harmless() {
        let mut h = host("<p>");
        assert_eq!(h.call("parent", &[HostValue::Number(1e9)]), HostValue::Null);
        assert_eq!(h.call("children", &[HostValue::Number(-1.0)]), HostValue::Null);
        assert_eq!(h.call("getAttr", &[HostValue::String("x".into())]), HostValue::Null);
        assert_eq!(h.call("nonsense", &[]), HostValue::Undefined);
    }
}
