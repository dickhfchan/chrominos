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
    /// An external script `document.write` added, which blocks the
    /// parser until the load runs it (HTML's "pending parsing-blocking
    /// script").
    pub(crate) parser_pending: Option<NodeId>,
    /// `defer` and `async` external scripts the parser has reached.
    pub(crate) parser_deferred: Vec<NodeId>,
    pub(crate) parser_async: Vec<NodeId>,
    /// Scripts script made with `async = false` (no longer "force async").
    pub(crate) ordered_scripts: std::collections::HashSet<NodeId>,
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
    pub(crate) net: crate::net::Requests,
    sockets: crate::websocket::Sockets,
    /// The latest navigation script asked for (performed by the embedder).
    pub navigation: Option<crate::Navigation>,
    /// Every navigation of the current task, in order.
    pub navigations: Vec<crate::Navigation>,
    /// Windows script opened, navigated or closed (`window.open`), for
    /// the embedder.
    pub popups: Vec<crate::popup::PopupRequest>,
    /// The window this document is in, when script or a link opened it.
    pub popup: Option<u64>,
    /// Its opener's script context, if it has one (`window.opener`).
    pub opener: Option<u64>,
    /// `document.referrer` of a top-level document.
    pub referrer: String,
    /// `window.name` changes of frames' windows (ADR-0070 realms, by
    /// `<iframe>`; `None` for this document's own window).
    pub names: Vec<(Option<NodeId>, String)>,
    /// The names frames on other threads gave their windows, by `<iframe>`.
    pub frame_names: std::collections::HashMap<NodeId, String>,
    /// Focus moved by script (`el.focus()`, `el.blur()` gives `Some(None)`).
    pub focus_request: Option<Option<NodeId>>,
    /// Whether script changed the document since this was last cleared.
    pub dirty: bool,
    /// The document's new URL after `history.pushState()` & co.
    pub url_change: Option<Url>,
    /// A navigation to a fragment happened: the embedder scrolls to it.
    pub fragment_scroll: bool,
    /// The wall clock the page is on, once it is: an instant, and the
    /// page's time (`performance.now()`) at it.
    pub clock: Option<(std::time::Instant, f64)>,
    /// After load: responses are delivered when they arrive, not waited for.
    pub live: bool,
    /// Whether the document is in an `<iframe>`.
    pub framed: bool,
    pub parent_origin: Option<String>,
    /// The current realm's document's sandboxing flags.
    pub sandbox: crate::Sandbox,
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
    /// The document's video players (FR-MEDIA-2), shared with the engine.
    pub media: Option<chrominos_media::Media>,
    /// The last layout, until the document changes or the task ends.
    laid_out: Option<Box<dyn crate::PageLayout>>,
    /// The computed styles scripts read from the current layout, by
    /// element: a script reads one property at a time, and resolving and
    /// handing over all of them for each read made `getComputedStyle` in
    /// a loop the whole cost of YouTube's watch page (NFR-PERF-20).
    computed: HashMap<NodeId, HashMap<&'static str, String>>,
    /// The last layout of a same-origin frame's document (ADR-0070): its
    /// realm, the layout, and the computed styles read from it.
    frame_laid: Option<(usize, Box<dyn crate::PageLayout>, ComputedStyles)>,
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
    /// The viewport scroll of each same-origin frame's document whose
    /// window is a realm here, by `<iframe>` (ADR-0070).
    frame_scrolls: std::collections::HashMap<NodeId, (f32, f32)>,
    /// Frames whose viewport script scrolled this task, for the embedder.
    pub(crate) frame_scrolled: Vec<NodeId>,
    /// Frames whose viewport scrolled since the last scroll steps: their
    /// documents get `scroll`.
    frame_scroll_events: Vec<NodeId>,
    /// The realms of this session (ADR-0070): index 0 is the page's own;
    /// the others are same-origin frames' windows, each bound to its
    /// frame's document, which is held in this tree.
    pub(crate) realms: Vec<RealmDoc>,
    /// The realm whose script made the current call (into `realms`).
    pub(crate) realm: usize,
    /// For a frame realm whose document is `about:blank`: its URL (the
    /// creator's base URL and origin stay in `base`).
    pub(crate) doc_url: Option<String>,
    /// What a frame realm's `document.write` parser builds, before it is
    /// copied into the frame's document.
    realm_scratch: Option<Document>,
    /// Where inline scripts the parser of a frame realm stopped at are in
    /// their document's source (see `scriptPosition`).
    pub(crate) script_positions: std::collections::HashMap<NodeId, (u32, u32)>,
}

/// Computed styles read from a layout, by element and property.
type ComputedStyles = HashMap<NodeId, HashMap<&'static str, String>>;

/// A realm's document in a [`Host`] (ADR-0070).
pub(crate) struct RealmDoc {
    /// The `<iframe>` whose window the realm is (none for the page's own).
    pub frame: Option<NodeId>,
    /// The document node: the page's root, or an inert document.
    pub root: NodeId,
    /// The realm's own state while another realm is current.
    stash: Option<RealmFields>,
    /// The frame was removed: its window is closed.
    pub closed: bool,
    /// External scripts inserted into the realm's document, for its
    /// prelude to fetch and run.
    pending: Vec<NodeId>,
}

/// What each realm has of its own in the host's fields: swapped in when
/// a call comes from that realm ([`Host::enter_realm`]).
#[derive(Default)]
struct RealmFields {
    base: Option<Url>,
    doc_url: Option<String>,
    base_cache: Option<Option<Url>>,
    framed: bool,
    parent_origin: Option<String>,
    sandbox: crate::Sandbox,
    window_name: String,
    parser: Option<chrominos_html::IncrementalParser>,
    parser_driven: bool,
    parser_pending: Option<NodeId>,
    parser_deferred: Vec<NodeId>,
    parser_async: Vec<NodeId>,
    current_script: Option<NodeId>,
    ignore_destructive_writes: u32,
    url_change: Option<Url>,
    import_map: crate::modules::ImportMap,
    realm_scratch: Option<Document>,
}

impl Host {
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
        Self {
            doc,
            base,
            viewport,
            started: HashSet::new(),
            pending: Vec::new(),
            current_script: None,
            parser: None,
            parser_driven: false,
            mo_watch: false,
            parser_pending: None,
            parser_deferred: Vec::new(),
            parser_async: Vec::new(),
            ordered_scripts: std::collections::HashSet::new(),
            import_map: crate::modules::ImportMap::default(),
            ignore_destructive_writes: 0,
            console: Vec::new(),
            echo,
            limits: (crate::ScriptOptions::default().script_budget, crate::ScriptOptions::default().page_budget),
            net: crate::net::Requests::default(),
            sockets: crate::websocket::Sockets::default(),
            navigation: None,
            navigations: Vec::new(),
            popups: Vec::new(),
            popup: None,
            opener: None,
            referrer: String::new(),
            names: Vec::new(),
            frame_names: std::collections::HashMap::new(),
            focus_request: None,
            dirty: false,
            url_change: None,
            fragment_scroll: false,
            clock: None,
            live: false,
            framed: false,
            parent_origin: None,
            sandbox: crate::Sandbox::default(),
            window_name: String::new(),
            outbox: Vec::new(),
            ctx: 0,
            worker: None,
            workers: Vec::new(),
            time_zone: None,
            canvas: crate::canvas::Canvases::default(),
            layout: None,
            media: None,
            laid_out: None,
            computed: HashMap::new(),
            frame_laid: None,
            img_changed: HashMap::new(),
            svg_made: HashSet::new(),
            seen: None,
            scrolls: std::collections::HashMap::new(),
            frame_scrolls: std::collections::HashMap::new(),
            frame_scrolled: Vec::new(),
            frame_scroll_events: Vec::new(),
            realms: Vec::new(),
            realm: 0,
            doc_url: None,
            realm_scratch: None,
            script_positions: std::collections::HashMap::new(),
            invalidated_by: None,
            inline_ready: Vec::new(),
            inline_run: 0,
            transition_starts: Vec::new(),
            wants_transitions: true,
            style_stale: false,
            next_style_check: std::time::Instant::now(),
            style_checked_at: f64::NEG_INFINITY,
            free_style_checks: 64,
            base_cache: None,
            seen_view: None,
            devtools_out: Vec::new(),
            devtools_log: std::collections::VecDeque::new(),
            devtools_log_on: false,
            webui,
            ext_queue: std::collections::VecDeque::new(),
        }
    }

    /// At the start of a task: drops the cached layout unless nothing it
    /// depends on changed since [`Host::end_task`] (the embedder may have
    /// changed the document, the viewport or a scroll position).
    pub(crate) fn begin_task(&mut self) {
        let now = self.layout.as_ref().map(|p| (self.doc.version(), p.0.generation()));
        if now.is_none() || now != self.seen {
            self.laid_out = None;
            self.frame_laid = None;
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
        let (before, now) = (before?, self.seen_view.as_ref()?);
        let mut elements: Vec<NodeId> =
            now.elements.iter().filter(|(n, o)| before.elements.get(n).map_or(**o != (0.0, 0.0), |b| b != *o)).map(|(n, _)| *n).collect();
        // Scrolled back to the start: the offset is dropped.
        elements.extend(before.elements.iter().filter(|(n, o)| !now.elements.contains_key(n) && **o != (0.0, 0.0)).map(|(n, _)| *n));
        elements.sort_unstable_by_key(|n| n.index());
        let (resized, scrolled) = (before.size != now.size, before.scroll != now.scroll);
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
        !self.transition_starts.is_empty()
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
        if let Some(&s) = self.doc.document_element().and_then(|r| self.scrolls.get(&r)) {
            return s;
        }
        self.layout.as_ref().map_or((0.0, 0.0), |l| l.0.viewport_scroll())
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

    /// Lays the document out on first use after a change (images script
    /// decoded since are published first, so they size their boxes).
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

    /// Records a navigation script asked for: the latest is the task's,
    /// and each is kept for those aimed at frames.
    fn request_navigation(&mut self, nav: crate::Navigation) {
        self.navigations.push(nav.clone());
        self.navigation = Some(nav);
    }

    /// The realm whose document's layout gives `n`'s geometry: 0 for the
    /// page's, a frame realm's for a node in its document (ADR-0070).
    fn layout_realm(&self, n: NodeId) -> Option<usize> {
        if !self.is_element(n) {
            return None;
        }
        if self.doc.is_connected(n) {
            return Some(0);
        }
        if self.realms.is_empty() {
            return None;
        }
        self.realm_of(n).filter(|&k| k > 0)
    }

    /// The layout of realm `k`'s document: the page's, or a frame's, laid
    /// out on first use after a change.
    fn layout_of(&mut self, k: usize) -> Option<&dyn crate::PageLayout> {
        self.ensure_layout(k);
        self.layout_ref(k)
    }

    /// Realm `k`'s layout as last laid out.
    fn layout_ref(&self, k: usize) -> Option<&dyn crate::PageLayout> {
        if k == 0 { self.laid_out.as_deref() } else { self.frame_laid.as_ref().filter(|f| f.0 == k).map(|f| &*f.1) }
    }

    /// Lays out realm `k`'s document if it is not laid out.
    fn ensure_layout(&mut self, k: usize) {
        if k == 0 {
            self.lay_out();
            return;
        }
        if self.frame_laid.as_ref().is_none_or(|f| f.0 != k) {
            self.frame_laid = None;
            let Some(provider) = self.layout.clone() else { return };
            let Some(root) = self.realms.get(k).map(|r| r.root) else { return };
            let base = if k == self.realm { self.base.clone() } else { self.realms[k].stash.as_ref().and_then(|f| f.base.clone()) };
            #[allow(clippy::cast_possible_truncation)]
            let (w, h) = {
                let (w, h) = self.frame_viewport_of(k);
                (w as f32, h as f32)
            };
            self.canvas.flush(&mut self.doc);
            let (doc, to_copy, from_copy) = crate::layout::MappedLayout::copy(&self.doc, root);
            let scroll = self.realm_scroll(k);
            let Some(inner) = provider.0.layout_frame(&doc, base.as_ref(), (w, h), scroll) else { return };
            let mapped = crate::layout::MappedLayout { doc, to_copy, from_copy, inner };
            self.frame_laid = Some((k, Box::new(mapped), HashMap::new()));
        }
    }

    /// The viewport scroll of realm `k`'s document.
    fn realm_scroll(&self, k: usize) -> (f32, f32) {
        if k == 0 {
            return self.viewport_scroll();
        }
        self.realms.get(k).and_then(|r| r.frame).and_then(|f| self.frame_scrolls.get(&f).copied()).unwrap_or((0.0, 0.0))
    }

    /// Scrolls realm `k`'s viewport (a frame's, `k > 0`) to `(x, y)`
    /// (either left as it is when `None`), clamped to its document (CSSOM
    /// View §7.1 "scroll the viewport"); the document gets `scroll` at
    /// the next scroll steps when it moved.
    fn scroll_realm_viewport(&mut self, k: usize, x: Option<f64>, y: Option<f64>) -> bool {
        let Some(frame) = self.realms.get(k).and_then(|r| r.frame) else { return false };
        let cur = self.realm_scroll(k);
        let (vw, vh) = self.frame_viewport_of(k);
        let Some((dw, dh)) = self.layout_of(k).map(crate::PageLayout::document_size) else { return false };
        #[allow(clippy::cast_possible_truncation)]
        let clamp = |v: Option<f64>, cur: f32, max: f64| v.filter(|v| v.is_finite()).map_or(cur, |v| v.clamp(0.0, max.max(0.0)) as f32);
        let to = (clamp(x, cur.0, f64::from(dw) - vw), clamp(y, cur.1, f64::from(dh) - vh));
        if to == cur {
            return false;
        }
        self.frame_scrolls.insert(frame, to);
        if !self.frame_scrolled.contains(&frame) {
            self.frame_scrolled.push(frame);
        }
        self.frame_laid = None;
        true
    }

    /// The embedder scrolled the viewport of the frame of `<iframe>`
    /// `frame` (the user's wheel): its document gets `scroll`.
    pub(crate) fn frame_scrolled_by_user(&mut self, frame: NodeId, x: f32, y: f32) {
        if self.frame_scrolls.get(&frame).copied().unwrap_or((0.0, 0.0)) == (x, y) {
            return;
        }
        self.frame_scrolls.insert(frame, (x, y));
        if !self.frame_scroll_events.contains(&frame) {
            self.frame_scroll_events.push(frame);
        }
        self.frame_laid = None;
    }

    /// The scroll offsets script set this task: on scroll containers, and
    /// on frames' viewports (by `<iframe>`), for the embedder to apply.
    pub(crate) fn take_scrolls(&mut self) -> Vec<(NodeId, f32, f32)> {
        let mut out: Vec<(NodeId, f32, f32)> = std::mem::take(&mut self.scrolls).into_iter().map(|(n, (x, y))| (n, x, y)).collect();
        for f in std::mem::take(&mut self.frame_scrolled) {
            let (x, y) = self.frame_scrolls.get(&f).copied().unwrap_or((0.0, 0.0));
            out.push((f, x, y));
        }
        out
    }

    /// The frames whose documents get `scroll` now.
    pub(crate) fn take_frame_scroll_events(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.frame_scroll_events)
    }

    /// The `geom` op: an element's boxes as `[clientRects (x, y, w, h,
    /// …), offsetParent, offset[4], client[4], scroll[4]]`, null when it
    /// has none, undefined without a layout provider.
    fn geometry(&mut self, node: Option<NodeId>) -> HostValue {
        let Some((n, k)) = node.and_then(|n| Some((n, self.layout_realm(n)?))) else { return HostValue::Null };
        let has = self.layout.is_some();
        self.ensure_layout(k);
        let Some(layout) = self.layout_ref(k) else { return if has && k > 0 { HostValue::Null } else { HostValue::Undefined } };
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
            // An image loaded for an element outside the document shows
            // nowhere yet, and giving up one that never arrived (every new
            // `src` does) changes nothing.
            "imgDrop" if !node(0).is_some_and(|n| self.canvas.has_image(n.index())) => Reach::Nothing,
            "setTextContent" | "setInnerHTML" | "remove" | "sheetOverride" | "imgTake" | "imgBytes" | "imgDrop" => placed(node(0)),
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

    /// The current realm's document node.
    fn root(&self) -> NodeId {
        match self.realm {
            0 => self.doc.root(),
            k => self.realms[k].root,
        }
    }

    /// The top of `n`'s tree: a document node when `n` is in one.
    fn top_of(&self, mut n: NodeId) -> NodeId {
        while let Some(p) = self.doc.node(n).parent() {
            n = p;
        }
        n
    }

    /// The realm whose document `n` is in, if it is in a live one.
    fn realm_of(&self, n: NodeId) -> Option<usize> {
        let top = self.top_of(n);
        if top == self.doc.root() {
            return Some(0);
        }
        self.realms.iter().position(|r| r.root == top && !r.closed && r.frame.is_some())
    }

    /// The `<html>` element of the current realm's document.
    fn document_element(&self) -> Option<NodeId> {
        match self.realm {
            0 => self.doc.document_element(),
            _ => self.doc.children(self.root()).find(|&c| self.doc.node(c).as_element().is_some()),
        }
    }

    /// The current realm's `<body>` (or frameset) and `<head>`.
    fn html_child(&self, name: &str) -> Option<NodeId> {
        match (self.realm, name) {
            (0, "body") => self.doc.body(),
            (0, _) => self.doc.find_element(name),
            _ => {
                let html = self.document_element()?;
                self.doc.children(html).find(|&c| {
                    self.doc.node(c).as_element().is_some_and(|e| e.local_name == name || (name == "body" && e.local_name == "frameset"))
                })
            }
        }
    }

    /// The current document's origin, serialised: `null` when its sandbox
    /// makes it opaque.
    pub(crate) fn own_origin(&self) -> String {
        match &self.base {
            Some(b) if !self.sandbox.opaque_origin => b.origin().ascii_serialization(),
            _ => "null".to_owned(),
        }
    }

    /// The sandboxing flags of the document `n` is in.
    fn sandbox_of(&self, n: NodeId) -> crate::Sandbox {
        match self.realm_of(n) {
            Some(k) if k != self.realm => self.realms.get(k).and_then(|r| r.stash.as_ref()).map_or(self.sandbox, |f| f.sandbox),
            _ => self.sandbox,
        }
    }

    /// Makes realm `k` current: the fields each realm has of its own are
    /// swapped for its (ADR-0070). Realm 0 is the page's.
    pub(crate) fn enter_realm(&mut self, k: usize) {
        if k == self.realm || (k != 0 && k >= self.realms.len()) {
            return;
        }
        let mine = RealmFields {
            base: self.base.take(),
            doc_url: self.doc_url.take(),
            base_cache: self.base_cache.take(),
            framed: self.framed,
            parent_origin: self.parent_origin.take(),
            sandbox: self.sandbox,
            window_name: std::mem::take(&mut self.window_name),
            parser: self.parser.take(),
            parser_driven: self.parser_driven,
            parser_pending: self.parser_pending.take(),
            parser_deferred: std::mem::take(&mut self.parser_deferred),
            parser_async: std::mem::take(&mut self.parser_async),
            current_script: self.current_script.take(),
            ignore_destructive_writes: self.ignore_destructive_writes,
            url_change: self.url_change.take(),
            import_map: std::mem::take(&mut self.import_map),
            realm_scratch: self.realm_scratch.take(),
        };
        if self.realms.is_empty() {
            let root = self.doc.root();
            self.realms.push(RealmDoc { frame: None, root, stash: None, closed: false, pending: Vec::new() });
        }
        let cur = self.realm;
        self.realms[cur].stash = Some(mine);
        let next = self.realms[k].stash.take().unwrap_or_default();
        self.base = next.base;
        self.doc_url = next.doc_url;
        self.base_cache = next.base_cache;
        self.framed = next.framed;
        self.parent_origin = next.parent_origin;
        self.sandbox = next.sandbox;
        self.window_name = next.window_name;
        self.parser = next.parser;
        self.parser_driven = next.parser_driven;
        self.parser_pending = next.parser_pending;
        self.parser_deferred = next.parser_deferred;
        self.parser_async = next.parser_async;
        self.current_script = next.current_script;
        self.ignore_destructive_writes = next.ignore_destructive_writes;
        self.url_change = next.url_change;
        self.import_map = next.import_map;
        self.realm_scratch = next.realm_scratch;
        self.realm = k;
    }

    /// `realmNew(iframe, document|null, url)`: a realm for the window of
    /// `<iframe>` `frame` (in the current realm's document), bound to
    /// `document` (a held frame document), or to a new blank document
    /// whose URL is `about:blank` and whose origin and base are the
    /// creator's. Returns `[key, document]`.
    fn new_realm(&mut self, frame: NodeId, doc: Option<NodeId>, url: &str) -> HostValue {
        if self.realms.is_empty() {
            let root = self.doc.root();
            self.realms.push(RealmDoc { frame: None, root, stash: None, closed: false, pending: Vec::new() });
        }
        let blank = doc.is_none();
        // An `about:srcdoc` document inherits its creator's base URL and
        // origin, as `about:blank` does (HTML §2.4.3, §7.4.6).
        let inherits = blank || url == "about:srcdoc";
        let root = doc.unwrap_or_else(|| {
            let d = self.doc.create_element(chrominos_dom::INERT_DOCUMENT, Vec::new());
            let html = self.doc.create_element("html", Vec::new());
            self.doc.append_child(d, html);
            let head = self.doc.create_element("head", Vec::new());
            self.doc.append_child(html, head);
            let body = self.doc.create_element("body", Vec::new());
            self.doc.append_child(html, body);
            d
        });
        let name = self.doc.node(frame).as_element().and_then(|e| e.attr("name")).unwrap_or_default().to_owned();
        let parent_origin = self.base.as_ref().map(|_| self.own_origin());
        let sandbox = crate::Sandbox::parse(self.doc.node(frame).as_element().and_then(|e| e.attr("sandbox"))).within(self.sandbox);
        let fields = RealmFields {
            // (A srcdoc document's fallback base URL is its parent's
            // document base URL, `<base href>` included.)
            base: if blank { self.base.clone() } else if inherits { self.doc_base().or_else(|| self.base.clone()) } else { Url::parse(url).ok() },
            doc_url: inherits.then(|| if blank { "about:blank".to_owned() } else { url.to_owned() }),
            framed: true,
            parent_origin,
            sandbox,
            window_name: name,
            ..RealmFields::default()
        };
        self.realms.push(RealmDoc { frame: Some(frame), root, stash: Some(fields), closed: false, pending: Vec::new() });
        #[allow(clippy::cast_precision_loss)]
        HostValue::Array(vec![HostValue::Number((self.realms.len() - 1) as f64), HostValue::Number(root.index() as f64)])
    }

    /// The size of a frame realm's viewport: its `<iframe>`'s content box
    /// in the page's layout, else its `width` and `height` attributes or
    /// 300×150 (HTML §4.8.5).
    fn frame_viewport(&mut self) -> (f64, f64) {
        self.frame_viewport_of(self.realm)
    }

    /// Realm `k`'s viewport: its `<iframe>`'s content box.
    fn frame_viewport_of(&mut self, k: usize) -> (f64, f64) {
        let Some(frame) = self.realms.get(k).and_then(|r| r.frame) else { return self.viewport };
        if self.doc.is_connected(frame) {
            match self.geometry(Some(frame)) {
                HostValue::Array(g) => {
                    if let Some(HostValue::Array(client)) = g.get(3)
                        && let (Some(w), Some(h)) = (client.get(2).and_then(HostValue::as_number), client.get(3).and_then(HostValue::as_number))
                    {
                        return (w, h);
                    }
                }
                // Laid out, without a box (`display: none`): a frame
                // without a viewport is 0×0 (CSSOM View §4).
                HostValue::Null if self.layout.is_some() => return (0.0, 0.0),
                _ => {}
            }
        }
        let el = self.doc.node(frame).as_element();
        let dim = |a: &str, d: f64| el.and_then(|e| e.attr(a)).and_then(|v| v.trim().trim_end_matches("px").parse::<f64>().ok()).unwrap_or(d);
        (dim("width", 300.0), dim("height", 150.0))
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

    pub(crate) fn call(&mut self, op: &str, args: &[HostValue]) -> HostValue {
        let arg = |i: usize| args.get(i);
        let s = |i: usize| args.get(i).map(|v| v.as_str().into_owned()).unwrap_or_default();
        let id = |n: NodeId| HostValue::Number(n.index() as f64);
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
                | "sheetOverride"
                | "popover"
        ) {
            // A `<style>` whose text changes gets a new sheet: the rules
            // script gave the old one go.
            if !self.doc.sheet_overrides.is_empty() && matches!(op, "insert" | "remove" | "setTextContent" | "setInnerHTML") {
                for n in [self.node(arg(0)), self.node(arg(0)).and_then(|n| self.doc.node(n).parent())].into_iter().flatten() {
                    self.doc.sheet_overrides.remove(&n);
                }
            }
            // A change that changes nothing (an attribute set to the value
            // it has: animation and polling code does it every tick) costs
            // no layout, and one outside the document leaves the layout
            // as it is: a page is restyled whole, which a script reading
            // geometry after each such write would make it do every time.
            // Any change may add, move or change a `<base>`.
            self.base_cache = None;
            match self.mutation_reach(op, args) {
                Reach::Nothing => {}
                Reach::Detached => {
                    self.dirty |= !op.starts_with("img");
                    // Perhaps in a same-origin frame's document (ADR-0070).
                    self.frame_laid = None;
                }
                Reach::Document => {
                    self.dirty |= !op.starts_with("img");
                    if self.laid_out.is_some() && layout_log() {
                        self.invalidated_by = Some(self.describe_mutation(op, args));
                    }
                    self.laid_out = None;
                    self.frame_laid = None;
                    self.style_stale = true;
                }
            }
        }
        match op {
            "documentElement" => opt(self.document_element()),
            "head" => opt(self.html_child("head")),
            "body" => opt(self.html_child("body")),
            "byId" => {
                let want = s(0);
                opt(self.doc.descendants(self.root()).find(|&n| self.doc.node(n).as_element().and_then(|e| e.id()) == Some(&want)))
            }
            // ---- realms of same-origin frames (ADR-0070) ----
            // realmEnter(key): the calls that follow come from realm `key`
            // (the engine binding sends it when the caller's realm changes).
            "realmEnter" => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let k = arg(0).and_then(HostValue::as_number).map_or(0, |v| v.max(0.0) as usize);
                self.enter_realm(k);
                HostValue::Undefined
            }
            "realmNew" => match self.node(arg(0)) {
                Some(frame) => {
                    let doc = self.node(arg(1)).filter(|&d| self.doc.node(d).parent().is_none());
                    self.new_realm(frame, doc, &s(2))
                }
                None => HostValue::Null,
            },
            // The current realm's document node.
            "docRoot" => id(self.root()),
            // realmOf(node): the key of the live realm whose document the
            // node is in, or null (detached, or a closed frame's).
            #[allow(clippy::cast_precision_loss)]
            "realmOf" => self.node(arg(0)).and_then(|n| self.realm_of(n)).map_or(HostValue::Null, |k| HostValue::Number(k as f64)),
            // realmClose(key): the frame's window is closed (its frame was
            // removed); its document is no longer a live one.
            "realmClose" => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                if let Some(r) = arg(0).and_then(HostValue::as_number).and_then(|k| self.realms.get_mut(k.max(0.0) as usize)) {
                    r.closed = true;
                }
                HostValue::Undefined
            }
            // An about:blank frame's base URL: its creator's.
            "fallbackBase" => self.base.as_ref().map_or(HostValue::Null, |b| HostValue::String(b.to_string())),
            // An about:blank frame's origin is its creator's.
            "inheritedOrigin" => match (&self.doc_url, &self.base) {
                (Some(_), Some(_)) => HostValue::String(self.own_origin()),
                _ => HostValue::Null,
            },
            // External scripts inserted into the current frame realm's
            // document, as [id, url], for its prelude to run.
            "takeRealmPending" => {
                let pending = self.realms.get_mut(self.realm).map(|r| std::mem::take(&mut r.pending)).unwrap_or_default();
                let base = self.doc_base();
                HostValue::Array(
                    pending
                        .into_iter()
                        .filter_map(|n| {
                            let src = self.doc.node(n).as_element()?.attr("src")?.trim().to_owned();
                            let u = base.as_ref().map_or_else(|| Url::parse(&src), |b| b.join(&src)).ok();
                            Some(HostValue::Array(vec![id(n), u.map_or(HostValue::Null, |u| HostValue::String(u.to_string()))]))
                        })
                        .collect(),
                )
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
                for n in self.doc.descendants(self.root()) {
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
                Some(NodeData::Doctype { name, .. }) => HostValue::String(name.clone()),
                _ => HostValue::Null,
            },
            // doctypeIds(node): a doctype's public and system identifiers.
            "doctypeIds" => match self.node(arg(0)).map(|n| &self.doc.node(n).data) {
                Some(NodeData::Doctype { public_id, system_id, .. }) => {
                    HostValue::Array(vec![HostValue::String(public_id.clone()), HostValue::String(system_id.clone())])
                }
                _ => HostValue::Null,
            },
            // createDoctype(name, publicId, systemId): a detached doctype.
            "createDoctype" => {
                let dt = self.doc.create_doctype(&s(0), &s(1), &s(2));
                HostValue::Number(f64::from(dt.index() as u32))
            }
            // isSvg(node): whether an element is SVG's.
            "isSvg" => HostValue::Bool(self.node(arg(0)).is_some_and(|n| self.is_svg(n))),
            // domVersion(): a number that changes with the tree.
            "domVersion" => HostValue::Number(self.doc.version() as f64),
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
                let root = self.root();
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
            // sheetOverride(style, css|null): the rules of a `<style>`'s
            // sheet after script changed them through the CSSOM.
            "sheetOverride" => {
                if let Some(n) = self.node(arg(0)) {
                    match arg(1) {
                        Some(HostValue::String(t)) => {
                            self.doc.sheet_overrides.insert(n, t.clone());
                        }
                        _ => {
                            self.doc.sheet_overrides.remove(&n);
                        }
                    }
                    self.dirty = true;
                }
                HostValue::Undefined
            }
            "adoptSheets" => {
                let scope = self.node(arg(0)).unwrap_or_else(|| self.root());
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
                let dt = self.doc.create_doctype("html", "", "");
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
            "selectedOptions" => self
                .node(arg(0))
                .map_or(HostValue::Array(Vec::new()), |s| HostValue::Array(self.doc.selected_options(s).into_iter().map(id).collect())),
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
                    None if !self.live && self.realm == 0 => "legacy",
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
                let root = self.root();
                let kids: Vec<NodeId> = self.doc.children(root).collect();
                for k in kids {
                    self.doc.detach(k);
                }
                // A frame realm's document (ADR-0070) is parsed where it
                // is held, and its scripts run as the parser reaches them.
                self.parser = Some(if self.realm > 0 {
                    chrominos_html::IncrementalParser::open_with_root(true, root)
                } else {
                    chrominos_html::IncrementalParser::open(true)
                });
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
            // A frame realm parsing its document's source (ADR-0070): the
            // parser builds the held document, stopping at each script.
            "realmParse" => {
                let root = self.root();
                let source = self.doc.frame_documents.values().find(|f| f.root == root).and_then(|f| f.source.clone());
                match source.filter(|_| self.realm > 0 && self.parser.is_none()) {
                    Some(src) => {
                        self.parser = Some(chrominos_html::IncrementalParser::with_root(&src, true, root));
                        self.parser_driven = true;
                        self.parser_pending = None;
                        HostValue::Bool(true)
                    }
                    None => HostValue::Bool(false),
                }
            }
            // realmPump(): parses on to the next script (its id, marked
            // started) or the end (null).
            "realmPump" => {
                let Some(p) = self.parser.as_mut() else { return HostValue::Null };
                let pause = p.pump(&mut self.doc, false);
                self.dirty = true;
                match pause {
                    chrominos_html::Pause::Script(n) => {
                        self.started.insert(n);
                        let text = self.doc.text_content(n);
                        if let Some(at) = self.parser.as_ref().and_then(|p| p.script_position(&text)) {
                            self.script_positions.insert(n, at);
                        }
                        id(n)
                    }
                    _ => {
                        self.parser_driven = false;
                        HostValue::Null
                    }
                }
            }
            "parserPushIP" => {
                if let Some(p) = self.parser.as_mut() {
                    p.push_insertion_point();
                }
                HostValue::Undefined
            }
            "parserPopIP" => {
                if let Some(p) = self.parser.as_mut() {
                    p.pop_insertion_point();
                }
                HostValue::Undefined
            }
            // An external script `document.write` added, which blocks the
            // parser: the realm runs it next.
            // scriptPosition(script): [line, column] (0-based) of an inline
            // script's text in its document's source, if the parser saw it.
            "scriptPosition" => match self.node(arg(0)).and_then(|n| self.script_positions.get(&n)) {
                Some(&(l, c)) => HostValue::Array(vec![HostValue::Number(f64::from(l)), HostValue::Number(f64::from(c))]),
                None => HostValue::Null,
            },
            "takeParserPending" => self.parser_pending.take().map_or(HostValue::Null, id),
            "parserFinished" => HostValue::Bool(self.parser.as_ref().is_none_or(chrominos_html::IncrementalParser::is_finished)),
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
                    self.frame_laid = None;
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
                    self.request_navigation(crate::Navigation::Print);
                }
                HostValue::Undefined
            }
            "navigate" => {
                if let Ok(u) = Url::parse(&s(0)) {
                    // A frame realm's navigation is its frame's.
                    let frame = self.realms.get(self.realm).and_then(|r| r.frame).filter(|_| self.realm > 0);
                    // navigate(url, target): another navigable, chosen by name.
                    let target = s(1);
                    // The realm whose script asked (the entry realm), when
                    // another window's: its document is the referrer.
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let by = match args.get(2) {
                        Some(HostValue::Number(k)) if *k >= 0.0 && (*k as usize) != self.realm => {
                            Some(self.realms.get(*k as usize).and_then(|r| r.frame).filter(|_| *k > 0.0))
                        }
                        _ => None,
                    };
                    let nav = if !target.is_empty() && !target.eq_ignore_ascii_case("_self") || by.is_some() {
                        let target = if target.is_empty() { "_self".to_owned() } else { target };
                        crate::Navigation::Targeted { from: frame, target, url: u, by: by.unwrap_or(frame) }
                    } else if let Some(frame) = frame {
                        crate::Navigation::Frame(frame, u)
                    } else {
                        crate::Navigation::Url(u)
                    };
                    self.request_navigation(nav);
                }
                HostValue::Undefined
            }
            "download" => {
                let from = self.base.clone();
                if let Ok(u) = Url::parse(&s(0)) {
                    // Chrome honours `download` only for the document's
                    // origin, `data:` and `blob:` (else it navigates).
                    let same = matches!(u.scheme(), "data" | "blob")
                        || from.as_ref().is_some_and(|f| f.origin() == u.origin() || (f.scheme() == "file" && u.scheme() == "file"));
                    let name = Some(s(1).trim().to_owned()).filter(|n| !n.is_empty());
                    self.request_navigation(if same { crate::Navigation::Download(u, name) } else { crate::Navigation::Url(u) });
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
                    self.base_cache = None;
                    self.doc_url = None;
                    self.url_change = Some(u);
                }
                HostValue::Undefined
            }
            "submitForm" => {
                if let Some(n) = self.node(arg(0)) {
                    self.request_navigation(crate::Navigation::SubmitForm(n, self.node(arg(1))));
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
                    self.frame_laid = None;
                    self.style_stale = true;
                }
                HostValue::Undefined
            }
            // frameDoc(iframe): a same-origin frame's document held in this
            // tree (ADR-0070), as [document, URL, scripts not run yet], or null.
            // heldOwner(node): the `<iframe>` whose held document `node`
            // is in (ADR-0070), else null.
            "heldOwner" => {
                let Some(mut top) = self.node(arg(0)) else { return HostValue::Null };
                while let Some(p) = self.doc.node(top).parent() {
                    top = p;
                }
                self.doc.frame_documents.iter().find(|(_, f)| f.root == top).map_or(HostValue::Null, |(&n, _)| id(n))
            }
            "frameDoc" => match self.node(arg(0)).and_then(|n| self.doc.frame_documents.get(&n)) {
                Some(f) => HostValue::Array(vec![id(f.root), HostValue::String(f.url.clone()), HostValue::Bool(f.scripts)]),
                None => HostValue::Null,
            },
            // wrapperStates(ids, sets…): for the prelude's wrapper sweep, a
            // bit mask per node: 1 if connected (a shadow tree through its
            // host), and bit k+1 if a proper ancestor is in `sets[k]`.
            "wrapperStates" => {
                let list = |v: Option<&HostValue>| match v {
                    Some(HostValue::Array(a)) => a.iter().map(|v| self.node(Some(v))).collect::<Vec<_>>(),
                    _ => Vec::new(),
                };
                let sets: Vec<std::collections::HashSet<NodeId>> =
                    (1..args.len().min(9)).map(|k| list(args.get(k)).into_iter().flatten().collect()).collect();
                let root = self.doc.root();
                let live: Vec<NodeId> = self.realms.iter().skip(1).filter(|r| !r.closed).map(|r| r.root).collect();
                let states = list(arg(0))
                    .into_iter()
                    .map(|n| {
                        let Some(mut n) = n else { return HostValue::Number(0.0) };
                        let mut mask = 0u32;
                        while let Some(p) = self.doc.node(n).parent().or_else(|| self.doc.shadow_host(n)) {
                            for (k, set) in sets.iter().enumerate() {
                                if set.contains(&p) {
                                    mask |= 2 << k;
                                }
                            }
                            n = p;
                        }
                        if n == root || live.contains(&n) {
                            mask |= 1;
                        }
                        HostValue::Number(f64::from(mask))
                    })
                    .collect();
                HostValue::Array(states)
            }
            // Whether same-origin frames are reachable (V8 only, ADR-0070).
            "frameAccess" => HostValue::Bool(crate::same_origin_frames()),
            "url" => HostValue::String(match &self.doc_url {
                Some(u) => u.clone(),
                None => self.base.as_ref().map_or_else(|| "about:blank".to_owned(), ToString::to_string),
            }),
            "ua" => HostValue::String(chrominos_net::USER_AGENT.to_owned()),
            "viewport" => {
                let (w, h) = if self.realm == 0 { self.viewport } else { self.frame_viewport() };
                HostValue::Array(vec![HostValue::Number(w), HostValue::Number(h)])
            }
            "devicePixelRatio" => HostValue::Number(crate::device_scale()),
            "highMediaEngagement" => HostValue::Bool(self.base.as_ref().and_then(Url::host_str).is_some_and(high_media_engagement)),
            // `matchMedia(q).matches`: the query against the viewport, as
            // the style system evaluates `@media`.
            "mediaMatches" => {
                let tokens = chrominos_css::tokenizer::tokenize(&s(0));
                #[allow(clippy::cast_possible_truncation)]
                let (w, h) = if self.realm == 0 { self.viewport } else { self.frame_viewport() };
                #[allow(clippy::cast_possible_truncation)]
                let env = chrominos_css::MediaEnvironment { width: w as f32, height: h as f32, print: false };
                HostValue::Bool(chrominos_css::MediaQueryList::parse(&tokens).matches(&env))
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
            // The document is sandboxed without `allow-same-origin`.
            "opaqueOrigin" => HostValue::Bool(self.sandbox.opaque_origin),
            // navigationBlocked(realm|null, activated): whether the sandbox of
            // the realm whose script asks (null: this one) keeps it from
            // navigating this realm's window (null: the tab) (HTML
            // §7.4.2.1 "allowed by sandboxing to navigate").
            "navigationBlocked" => {
                let activated = arg(1).is_some_and(HostValue::truthy);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let by = arg(0).and_then(HostValue::as_number).map(|k| k.max(0.0) as usize);
                let Some(by) = by.filter(|&k| k != self.realm) else {
                    return HostValue::Bool(by.is_none() && !self.sandbox.allows_top_navigation(activated));
                };
                let Some(s) = self.realms.get(by).and_then(|r| r.stash.as_ref()).map(|f| f.sandbox) else { return HostValue::Bool(false) };
                // Its frames' windows are its to navigate.
                let mut up = Some(self.realm);
                while let Some(k) = up {
                    if k == by {
                        return HostValue::Bool(false);
                    }
                    up = self.realms.get(k).and_then(|r| r.frame).and_then(|f| self.realm_of(f));
                }
                HostValue::Bool(s != crate::Sandbox::default() && (self.realm != 0 || !s.allows_top_navigation(activated)))
            }
            // Whether the sandbox of the document the node is in keeps
            // its scripts from running.
            "scriptsBlocked" => HostValue::Bool(self.node(arg(0)).is_some_and(|n| self.sandbox_of(n).no_scripts)),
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
                let ok = arg(0)
                    .and_then(|v| Url::parse(&v.as_str()).ok())
                    .filter(|u| matches!(u.scheme(), "http" | "https" | "file" | "data"))
                    .and_then(|u| chrominos_net::fetch(&u).ok())
                    .filter(|r| (200..300).contains(&r.status))
                    .and_then(|r| chrominos_text::FontContext::global().load_web_font(&r.body));
                HostValue::Bool(ok.is_some())
            }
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
            // msePrepare(el, buffer, size) → whether the buffer has room
            // for `size` more bytes after evicting frames (MSE §3.5.13).
            "msePrepare" => {
                let (Some(m), Some(n)) = (&self.media, self.node(arg(0))) else { return HostValue::Bool(true) };
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let (buffer, size) = (arg(1).and_then(HostValue::as_number).unwrap_or(0.0) as usize, arg(2).and_then(HostValue::as_number).unwrap_or(0.0) as usize);
                HostValue::Bool(m.source_prepare_append(n.index(), buffer, size))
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
            // Script set `window.name`: it names the navigable for targets
            // (HTML §7.3.1.7), a window it is in, or the realm's frame.
            "setWindowName" => {
                let name = s(0);
                let frame = self.realms.get(self.realm).and_then(|r| r.frame).filter(|_| self.realm > 0);
                if frame.is_none() {
                    self.window_name.clone_from(&name);
                    if let Some(id) = self.popup {
                        crate::popup::rename(id, &name);
                    }
                }
                self.names.push((frame, name));
                HostValue::Undefined
            }
            // The name a frame on another thread gave its window, if it did.
            "frameName" => self.node(arg(0)).and_then(|n| self.frame_names.get(&n)).map_or(HostValue::Null, |n| HostValue::String(n.clone())),
            "framesRenamed" => HostValue::Bool(!self.frame_names.is_empty()),
            "docReferrer" => HostValue::String(self.referrer.clone()),
            // `window.open` of a new window (`_blank`, or a name no
            // navigable has): url (resolved, or empty), name, noopener,
            // noreferrer. Returns the window's id, null for `noopener`.
            "openPopup" => {
                if self.sandbox.no_popups {
                    return HostValue::Null;
                }
                let (url, name) = (s(0), s(1));
                let flag = |i: usize| matches!(args.get(i), Some(HostValue::Bool(true)));
                let noreferrer = flag(3);
                let noopener = flag(2) || noreferrer;
                let named = !name.is_empty() && !name.eq_ignore_ascii_case("_blank");
                let referrer = if noreferrer { None } else { self.base.clone() };
                let url = Url::parse(&url).ok();
                if named
                    && let Some(id) = crate::popup::find(&name)
                {
                    if let Some(url) = url {
                        self.popups.push(crate::popup::PopupRequest::Navigate { id, url, referrer, activated: false });
                    }
                    return if noopener { HostValue::Null } else { HostValue::Number(id as f64) };
                }
                let id = crate::popup::open(if named { &name } else { "" }, (!noopener).then_some(self.ctx), !noopener);
                let url = url.unwrap_or_else(|| Url::parse("about:blank").expect("about:blank"));
                self.popups.push(crate::popup::PopupRequest::Open { id, url, referrer, activated: false });
                if noopener { HostValue::Null } else { HostValue::Number(id as f64) }
            }
            "popupBound" => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let id = arg(0).and_then(HostValue::as_number).unwrap_or(0.0) as u64;
                HostValue::Bool(crate::popup::context(id).is_some())
            }
            "popupClosed" => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let id = arg(0).and_then(HostValue::as_number).unwrap_or(0.0) as u64;
                HostValue::Bool(crate::popup::is_closed(id))
            }
            "popupClose" => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let id = arg(0).and_then(HostValue::as_number).unwrap_or(0.0) as u64;
                if !crate::popup::is_closed(id) {
                    crate::popup::close(id);
                    self.popups.push(crate::popup::PopupRequest::Close { id });
                }
                HostValue::Undefined
            }
            "popupNavigate" => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let id = arg(0).and_then(HostValue::as_number).unwrap_or(0.0) as u64;
                if let Ok(url) = Url::parse(&s(1))
                    && !crate::popup::is_closed(id)
                {
                    self.popups.push(crate::popup::PopupRequest::Navigate { id, url, referrer: self.base.clone(), activated: false });
                }
                HostValue::Undefined
            }
            // This window's opener: its id (the popup's), or null.
            "opener" => match (self.popup, self.opener) {
                (Some(id), Some(_)) => HostValue::Number(id as f64),
                _ => HostValue::Null,
            },
            "openerClosed" => HostValue::Bool(!self.opener.is_some_and(crate::mail::is_live)),
            // `window.close()`: a window script opened closes (HTML §7.2.2.2).
            "selfClose" => {
                match self.popup.filter(|&id| !crate::popup::is_closed(id)) {
                    Some(id) => {
                        crate::popup::close(id);
                        self.popups.push(crate::popup::PopupRequest::Close { id });
                    }
                    None => self.log("warn: Scripts may close only the windows that were opened by them.".to_owned()),
                }
                HostValue::Undefined
            }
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
                self.workers.push(crate::worker::WorkerHandle::spawn(
                    self.ctx,
                    ctx,
                    url,
                    source,
                    s(2),
                    arg(3).is_some_and(HostValue::truthy),
                    self.doc_url.as_deref().and_then(|u| Url::parse(u).ok()).or_else(|| self.base.clone()),
                    self.echo,
                    self.limits,
                ));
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
            // Chrome sends it as a no-cors `script` request with cookies.
            "importScript" => match Url::parse(&s(0)).ok().map(|u| crate::fetch_script_as(&u, "script", "no-cors", self.base.as_ref())) {
                Some(Ok((_, text))) => HostValue::String(text),
                _ => HostValue::Null,
            },
            // A line for the `CHROMINOS_MSG_LOG` trace from the prelude.
            "msgTrace" => {
                crate::mail::trace(|| format!("ctx {} {}", self.ctx, s(0)));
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
            // xpathSource(): xpath.js, which the prelude loads on first use.
            "xpathSource" => HostValue::String(crate::XPATH.to_owned()),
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
                let own = self.own_origin();
                if target_origin == "/" {
                    target_origin.clone_from(&own);
                }
                let (data, kind) = (s(2), s(0));
                // To a window this one opened, or to its opener: mail to the
                // script context showing that window's document, checked
                // against its origin there (HTML §9.4.3).
                if kind == "popup" || kind == "opener" {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let id = args.get(1).and_then(HostValue::as_number).unwrap_or(0.0) as u64;
                    let to = if kind == "popup" {
                        crate::popup::context(id)
                    } else {
                        crate::popup::opener(id).filter(|&c| crate::mail::is_live(c)).map(|c| (c, None))
                    };
                    if let Some((ctx, origin)) = to {
                        let from = if kind == "popup" { "opener" } else { "popup" };
                        crate::mail::send(ctx, crate::mail::Mail::Window { data, origin: own, target_origin, origin_there: origin, kind: from.to_owned(), id });
                    }
                    return HostValue::Undefined;
                }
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
            "cookieGet" => HostValue::String(self.base.as_ref().filter(|_| !self.sandbox.opaque_origin).map(chrominos_net::cookies::script_cookies).unwrap_or_default()),
            "cookieSet" => {
                if let (Some(b), Some(v), false) = (&self.base, args.first(), self.sandbox.opaque_origin) {
                    chrominos_net::cookies::set_from_script(b, &v.as_str());
                }
                HostValue::Undefined
            }
            // Geometry (FR-JS-5, CSSOM View): coordinates relative to the
            // viewport, as scripts see them.
            "geom" => self.geometry(self.node(arg(0))),
            // svgBBox(el) → [x, y, width, height] in the element's user
            // space, null when it shows nothing.
            "svgBBox" => {
                let Some((n, k)) = self.node(arg(0)).and_then(|n| Some((n, self.layout_realm(n)?))) else { return HostValue::Null };
                self.ensure_layout(k);
                match self.layout_ref(k).and_then(|l| l.svg_bounding_box(&self.doc, n)) {
                    Some(b) => HostValue::Array(b.iter().map(|&v| HostValue::Number(f64::from(v))).collect()),
                    None => HostValue::Null,
                }
            }
            // `getComputedStyle`: [name, value, name, value, …]; null without
            // a computed style, undefined without a layout provider.
            "computedStyle" => {
                let Some((n, k)) = self.node(arg(0)).and_then(|n| Some((n, self.layout_realm(n)?))) else { return HostValue::Null };
                self.ensure_layout(k);
                let Some(layout) = self.layout_ref(k) else { return if k > 0 { HostValue::Null } else { HostValue::Undefined } };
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
                let Some((n, k)) = self.node(arg(0)).and_then(|n| Some((n, self.layout_realm(n)?))) else { return HostValue::Null };
                if k > 0 {
                    let name = arg(1).map(HostValue::as_str).unwrap_or_default().into_owned();
                    if self.layout_of(k).is_none() {
                        return HostValue::Null;
                    }
                    let Some((_, layout, computed)) = self.frame_laid.as_mut() else { return HostValue::Null };
                    if let std::collections::hash_map::Entry::Vacant(e) = computed.entry(n) {
                        let Some(props) = layout.computed_style(&self.doc, n) else { return HostValue::Null };
                        e.insert(props.into_iter().collect());
                    }
                    return computed.get(&n).and_then(|m| m.get(name.as_str())).map_or(HostValue::Null, |v| HostValue::String(v.clone()));
                }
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
                let k = self.realm;
                let (sx, sy) = self.realm_scroll(k);
                #[allow(clippy::cast_possible_truncation)]
                let (x, y) = (
                    arg(0).and_then(HostValue::as_number).unwrap_or(f64::NAN) as f32,
                    arg(1).and_then(HostValue::as_number).unwrap_or(f64::NAN) as f32,
                );
                let Some(layout) = self.layout_of(k) else { return HostValue::Null };
                opt(layout.element_at(x + sx, y + sy))
            }
            // `scrollTop`/`scrollLeft` set, or `scrollTo()` on an element:
            // either axis may be left as it is (null).
            "scrollSet" => {
                // A frame's root element scrolls its viewport (CSSOM View
                // §7: `scrollingElement` in no-quirks mode); its body
                // does not.
                if let Some(n) = self.node(arg(0))
                    && let Some(k) = self.layout_realm(n).filter(|&k| k > 0)
                {
                    let root = self.realms[k].root;
                    let html = self.doc.children(root).find(|&c| self.is_element(c));
                    if html == Some(n) {
                        let v = |i: usize| arg(i).and_then(HostValue::as_number);
                        return HostValue::Bool(self.scroll_realm_viewport(k, v(1), v(2)));
                    }
                    if html.is_some_and(|h| self.doc.children(h).any(|c| c == n && self.doc.node(c).as_element().is_some_and(|e| e.local_name == "body"))) {
                        return HostValue::Undefined;
                    }
                }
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
                    let Some((w, h)) = self.layout_of(0).map(crate::PageLayout::document_size) else { return HostValue::Undefined };
                    let (mx, my) = (f64::from((w - vw).max(0.0)), f64::from((h - vh).max(0.0)));
                    #[allow(clippy::cast_possible_truncation)]
                    let to = (num(arg(1), f64::from(vx)).clamp(0.0, mx) as f32, num(arg(2), f64::from(vy)).clamp(0.0, my) as f32);
                    if to != (vx, vy) {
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
                self.frame_laid = None;
                HostValue::Undefined
            }
            "geomDoc" => {
                let k = self.realm;
                let Some(layout) = self.layout_of(k) else { return HostValue::Null };
                let (w, h) = layout.document_size();
                HostValue::Array(vec![HostValue::Number(f64::from(w)), HostValue::Number(f64::from(h))])
            }
            "viewportScroll" => {
                let (x, y) = self.realm_scroll(self.realm);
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
                let page = self.base.as_ref().map(|_| self.own_origin());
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
                    Some(u) => {
                        let load = self.layout.as_ref().and_then(|l| l.0.parser_sheet(&u));
                        self.net.start_sheet(u, load)
                    }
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
        // A realm parsing its frame's source writes into that parse.
        if self.realm > 0 && !self.parser.as_ref().is_some_and(chrominos_html::IncrementalParser::has_root) {
            return self.pump_written_in_realm();
        }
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

    /// [`Self::pump_written`] for a frame realm's document (ADR-0070):
    /// the parser builds a document of its own, which then replaces the
    /// frame document's children. Scripts written there do not run.
    fn pump_written_in_realm(&mut self) -> HostValue {
        let root = self.root();
        let mut scratch = self.realm_scratch.take().unwrap_or_default();
        if let Some(p) = self.parser.as_mut() {
            loop {
                let bounded = p.insertion_point().is_some();
                match p.pump(&mut scratch, bounded) {
                    chrominos_html::Pause::Script(_) => {}
                    _ => break,
                }
            }
        }
        for k in self.doc.children(root).collect::<Vec<_>>() {
            self.doc.detach(k);
        }
        for c in scratch.children(scratch.root()).collect::<Vec<_>>() {
            let n = self.doc.import_node(&scratch, c);
            self.mark_scripts_started(n);
            self.doc.append_child(root, n);
        }
        self.realm_scratch = Some(scratch);
        HostValue::Null
    }

    /// Queues connected, not-yet-started scripts in `n`'s subtree (HTML
    /// "prepare the script element" on insertion).
    fn queue_scripts(&mut self, n: NodeId) {
        // In a frame realm's document (ADR-0070), external scripts are
        // left for that realm's prelude to run.
        let realm = if self.is_connected(n) {
            0
        } else {
            match self.realm_of(n) {
                Some(k) if k > 0 && self.realms.len() > 1 => k,
                _ => return,
            }
        };
        if self.sandbox_of(n).no_scripts {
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
                } else if realm > 0 {
                    if crate::is_classic_script(&self.doc, sc) {
                        self.realms[realm].pending.push(sc);
                    }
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
    dst.import_node(src, node)
}

fn clone_node(doc: &mut Document, node: NodeId, deep: bool) -> NodeId {
    let copy = match doc.node(node).data.clone() {
        NodeData::Element(e) => doc.create_foreign_element(&e.local_name, e.attributes),
        NodeData::Text(t) => doc.create_text(&t),
        NodeData::Comment(t) => doc.create_comment(&t),
        NodeData::Doctype { name, public_id, system_id } => doc.create_doctype(&name, &public_id, &system_id),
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
                let _ = write!(
                    out,
                    " {}=\"{}\"",
                    a.name,
                    a.value
                        .replace('&', "&amp;")
                        .replace('"', "&quot;")
                        .replace('\u{a0}', "&nbsp;")
                        .replace('<', "&lt;")
                        .replace('>', "&gt;")
                );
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
        NodeData::Doctype { name, .. } => {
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
