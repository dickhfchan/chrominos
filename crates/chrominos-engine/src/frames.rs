//! Nested browsing contexts for `<iframe>` (HTML §4.8.5, SRS FR-FRAME-1):
//! each frame is a [`Page`] of its own — its own document, styles,
//! scripts and script thread — loaded in the background once the parent
//! has laid the `<iframe>` out, and sized to the frame's content box.
//!
//! * **Painting**: the frame's page is drawn into the content box,
//!   clipped to it, after the parent's own content (frames are not yet
//!   ordered among overlapping parent content, scrolled with scroll
//!   containers or transformed).
//! * **Input**: a click inside a frame goes to the frame's page, which
//!   then has the keyboard focus until a click lands elsewhere; keys go to
//!   the focused frame's page.
//! * **Event loop**: [`Page::poll_scripts`] polls the frames too, and
//!   [`Page::script_wake`] includes their wake-ups.
//! * **Navigation** inside a frame (a link, a form, `location`) loads the
//!   new URL into the frame, not the tab.
//! * **Messaging**: `postMessage` between the page and its frames, see
//!   [`Page::route_messages`].

use crate::{Page, PageAction, Viewport, find_fragment, paint_layer, resolve};
use chrominos_dom::NodeId;
use chrominos_gfx::RectF;
use chrominos_net::Url;
use std::collections::HashMap;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How often a frame still loading is checked on.
const LOAD_POLL: Duration = Duration::from_millis(50);
/// Frames nested deeper than this are not loaded.
const MAX_DEPTH: usize = 3;

/// One `<iframe>`'s browsing context.
pub(crate) struct Frame {
    /// The URL loaded (or being loaded).
    url: Url,
    /// The `src` the frame was loaded for; `None` when a navigation (a
    /// form targeting the frame by name) loaded an `<iframe>` without one.
    src: Option<Url>,
    pub(crate) state: FrameState,
    /// The frame's slot among the page's frames (1 to 511; 0: none
    /// free), which tags its document's node ids while the page's
    /// scripts have it lent (ADR-0080).
    slot: u32,
    /// The frame's document is lent to the page's scripts (the frame
    /// keeps a copy to show, or none): its own scripts wait.
    lent: bool,
}

/// The most frames a page lends documents of at once.
const MAX_SLOT: u32 = 511;

pub(crate) enum FrameState {
    Loading(JoinHandle<Option<Page>>),
    Ready(Box<Page>),
    Failed,
}

impl Page {
    /// Starts loading frames for the document's connected `<iframe src>`
    /// elements that have a box, and drops frames whose element is gone
    /// or whose `src` changed. Called after each layout.
    /// Debugging aid: with `CHROMINOS_FRAME_DUMP` set, a page that embeds
    /// frames writes its DOM to `<dir>/frame-parent.txt` after each script
    /// change, so what it builds after a click in a frame can be inspected.
    pub(crate) fn dump_if_framing(&self) {
        if self.frames.is_empty() {
            return;
        }
        let Some(dir) = std::env::var_os("CHROMINOS_FRAME_DUMP") else { return };
        let path = std::path::Path::new(&dir).join("frame-parent.txt");
        let _ = std::fs::write(&path, format!("{}\n{}", self.frame_summary(), self.document.debug_tree(self.document.root())));
    }

    pub(crate) fn sync_frames(&mut self) {
        if self.frame_depth >= MAX_DEPTH {
            return;
        }
        let root = self.layout.root.as_ref();
        let doc = &self.document;
        // Every connected `<iframe>`: its loadable `src`, if any, and size.
        let mut wanted: HashMap<NodeId, (Option<Url>, Viewport)> = HashMap::new();
        for n in doc.descendants(doc.root()) {
            let Some(el) = doc.node(n).as_element().filter(|e| e.local_name == "iframe") else { continue };
            let url = match el.attr("src").map(str::trim).filter(|s| !s.is_empty()) {
                None => {
                    if !self.frames.contains_key(&n) {
                        trace(|| format!("iframe name={:?} has no src: not loaded", el.attr("name").unwrap_or("")));
                    }
                    None
                }
                Some(src) => {
                    let url = resolve(crate::doc_base(&self.document, self.url.as_ref()).as_ref(), src)
                        .filter(|u| matches!(u.scheme(), "http" | "https" | "data" | "file"));
                    if url.is_none() && !self.frames.contains_key(&n) {
                        trace(|| format!("iframe src {:?} not loadable", src.chars().take(120).collect::<String>()));
                    }
                    url
                }
            };
            // An `<iframe>` that is not rendered (`display: none`, or in a
            // hidden subtree) still loads, as in Chrome: at its `width` and
            // `height` attributes, else 300×150.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let size = match root.and_then(|r| find_fragment(r, n)).and_then(|f| f.replaced_content) {
                Some(content) => Viewport::new(content.width.round().max(1.0) as u32, content.height.round().max(1.0) as u32),
                None => {
                    let dim = |a: &str, d: u32| {
                        el.attr(a)
                            .and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok())
                            .map_or(d, |v| v.round().max(1.0) as u32)
                    };
                    Viewport::new(dim("width", 300), dim("height", 150))
                }
            };
            wanted.insert(n, (url, size));
        }
        // A frame stays while its `<iframe>` is connected and its `src` is
        // the one it was loaded for (navigations inside it keep it).
        self.frames.retain(|n, f| wanted.get(n).is_some_and(|(u, _)| *u == f.src));
        for (n, (url, size)) in wanted {
            match self.frames.get_mut(&n) {
                Some(Frame { state: FrameState::Ready(page), .. }) if page.viewport() != size => page.set_viewport(size),
                Some(_) => {}
                None => {
                    let Some(url) = url else { continue };
                    trace(|| format!("loading frame {}", url.as_str().chars().take(160).collect::<String>()));
                    let depth = self.frame_depth + 1;
                    let nav = frame_nav(self.url.as_ref(), true);
                    let name = self.frame_name(n);
                    let parent = self.url.clone();
                    let slot = self.free_slot();
                    let state = FrameState::Loading(spawn_load(url.clone(), None, size, depth, nav, name, parent));
                    self.frames.insert(n, Frame { url: url.clone(), src: Some(url), state, slot, lent: false });
                }
            }
        }
    }

    /// Loads `url` into the frame of `<iframe>` `node`, POSTing `body`
    /// when given. `from_parent`: this page started it (a form targeting
    /// the frame), so the request comes from this page's document (its
    /// `Origin`, `Referer`, `Sec-Fetch-Site`); otherwise the frame's own
    /// document navigated.
    pub(crate) fn navigate_frame(&mut self, node: NodeId, url: Url, body: Option<String>, from_parent: bool) {
        let (size, framed) = match self.frames.get(&node).map(|f| &f.state) {
            Some(FrameState::Ready(p)) => (p.viewport(), p.url().cloned()),
            _ => (Viewport::new(300, 150), None),
        };
        let initiator = if from_parent { self.url.clone() } else { framed };
        let depth = self.frame_depth + 1;
        let nav = frame_nav(initiator.as_ref(), from_parent);
        let name = self.frame_name(node);
        let parent = self.url.clone();
        let slot = self.frames.get(&node).map_or_else(|| self.free_slot(), |f| f.slot);
        let src = self.frames.get(&node).and_then(|f| f.src.clone());
        trace(|| format!("loading frame {} ({})", url.as_str().chars().take(160).collect::<String>(), if body.is_some() { "POST" } else { "GET" }));
        let state = FrameState::Loading(spawn_load(url.clone(), body, size, depth, nav, name, parent));
        self.frames.insert(node, Frame { url, src, state, slot, lent: false });
    }

    /// The lowest slot no frame of the page has (0 when all are taken).
    fn free_slot(&self) -> u32 {
        (1..=MAX_SLOT).find(|s| !self.frames.values().any(|f| f.slot == *s)).unwrap_or(0)
    }

    /// Lends the documents of the page's loaded same-origin frames to its
    /// scripts for the next task (HTML §7.2.3.1: a same-origin window's
    /// document is the scripts' to read and change; ADR-0080). With
    /// `keep_copy` (a task that runs while the page goes on) each frame
    /// keeps a copy to paint meanwhile. The frames' own scripts wait until
    /// [`Page::take_back_frames`].
    pub(crate) fn lend_frames(&mut self, keep_copy: bool) {
        let Some(session) = self.script.as_ref() else { return };
        let Some(mine) = self.url.as_ref().map(Url::origin).filter(|o| o.is_tuple()) else { return };
        let mut docs = Vec::new();
        for (&node, frame) in &mut self.frames {
            if frame.slot == 0 || frame.lent {
                continue;
            }
            let FrameState::Ready(page) = &mut frame.state else { continue };
            if page.url().map(Url::origin) != Some(mine.clone()) {
                continue;
            }
            // Sandboxed without `allow-same-origin`, its origin is opaque
            // (HTML §7.1.1).
            let sandbox = self.document.node(node).as_element().and_then(|el| el.attr("sandbox"));
            if sandbox.is_some_and(|s| !s.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case("allow-same-origin"))) {
                continue;
            }
            page.settle_scripts();
            let document = if keep_copy {
                let copy = page.document.clone();
                std::mem::replace(&mut page.document, copy)
            } else {
                std::mem::take(&mut page.document)
            };
            frame.lent = true;
            let url = page.url().cloned();
            docs.push(chrominos_js::LentDocument { frame: node, slot: frame.slot, document, url, changed: false, navigation: None });
        }
        if let Err(back) = session.lend(docs) {
            self.take_back_frames(back);
        }
    }

    /// Takes back the frame documents a script task had (see
    /// [`Page::lend_frames`]): a frame the scripts changed is rendered
    /// again, and a navigation they started in one (submitting one of its
    /// forms, setting its `location`) loads in the frame. Returns whether
    /// a frame changed.
    pub(crate) fn take_back_frames(&mut self, docs: Vec<chrominos_js::LentDocument>) -> bool {
        let mut changed = false;
        let mut navigations = Vec::new();
        for l in docs {
            let Some(frame) = self.frames.get_mut(&l.frame) else { continue };
            frame.lent = false;
            let FrameState::Ready(page) = &mut frame.state else { continue };
            page.document = l.document;
            if l.changed {
                page.refresh_stylesheets();
                page.update_rendering();
                page.sync_frames();
                changed = true;
            }
            if let Some(nav) = l.navigation {
                navigations.push((l.frame, nav));
            }
        }
        // A task that ended without giving them back (its thread died):
        // the frames go on with what they have.
        for f in self.frames.values_mut() {
            f.lent = false;
        }
        for (node, nav) in navigations {
            let action = match nav {
                chrominos_js::Navigation::Url(u) => Some(PageAction::Navigate(u)),
                chrominos_js::Navigation::SubmitForm(form, submitter) => match &mut self.frames.get_mut(&node).map(|f| &mut f.state) {
                    Some(FrameState::Ready(page)) => page.submit(form, submitter),
                    _ => None,
                },
                _ => None,
            };
            if let Some(action) = action {
                self.frame_action(node, action);
                changed = true;
            }
        }
        changed
    }

    /// Advances the frames' loads and event loops. Returns whether
    /// anything visible changed.
    pub(crate) fn poll_frames(&mut self) -> bool {
        let now = Instant::now();
        let mut changed = false;
        let mut navigations = Vec::new();
        let mut loaded = Vec::new();
        let mut leaving = Vec::new();
        for (&node, frame) in &mut self.frames {
            if let FrameState::Loading(h) = &frame.state
                && h.is_finished()
            {
                let FrameState::Loading(h) = std::mem::replace(&mut frame.state, FrameState::Failed) else { unreachable!() };
                if let Ok(Some(page)) = h.join() {
                    if let Some((delay, next)) = page.meta_refresh()
                        && delay < 1.0
                    {
                        navigations.push((node, next));
                    }
                    trace(|| {
                        format!("frame ready: {} (scripts live: {})", page.url().map_or("?", Url::as_str), page.script_wake().is_some())
                    });
                    frame.state = FrameState::Ready(Box::new(page));
                }
                loaded.push(node);
                changed = true;
            }
            if let FrameState::Ready(page) = &mut frame.state
                && !frame.lent
                && page.script_wake().is_some_and(|t| t <= now)
            {
                match page.poll_scripts() {
                    PageAction::Repaint => changed = true,
                    PageAction::Navigate(u) => navigations.push((node, u)),
                    a @ (PageAction::Leave { .. } | PageAction::OpenTab(_)) => leaving.push((node, a)),
                    // A frame's `print()` prints the frame in Chrome; not here.
                    PageAction::Post { .. } | PageAction::Download { .. } | PageAction::Print | PageAction::Ignored => {}
                }
            }
        }
        // Messages the frames posted while loading were queued before
        // their load completed, so they arrive before the `load` events.
        if self.route_messages() {
            changed = true;
        }
        for node in loaded {
            let _ = self.script_input(chrominos_js::UserInput::FrameLoaded { target: node });
        }
        for (node, url) in navigations {
            self.navigate_frame(node, url, None, false);
            changed = true;
        }
        // A frame's navigation for this page or the tab, or a new tab:
        // handed to the embedder like this page's own.
        for (node, action) in leaving {
            let action = self.frame_action(node, action);
            if !matches!(action, PageAction::Repaint | PageAction::Ignored) {
                self.deferred_action = Some(action);
            }
            changed = true;
        }
        if self.route_messages() {
            changed = true;
        }
        // An early page's `load`, once its images are here.
        if self.window_load_pending && self.late.as_ref().is_none_or(crate::late::Late::settled) {
            self.window_load_pending = false;
            trace(|| format!("load phase: pictures in, load may fire: {}", self.url().map_or("?", |u| u.path())));
            if self.script.is_some()
                && let Some(action) = self.script_input(chrominos_js::UserInput::WindowLoad).action
            {
                self.deferred_action = Some(action);
            }
            changed = true;
        }
        changed
    }

    /// The earliest time a frame needs polling.
    pub(crate) fn frames_wake(&self) -> Option<Instant> {
        let waiting = (self.window_load_pending || self.late.is_some()).then(|| Instant::now() + LOAD_POLL);
        self.frames
            .values()
            .filter_map(|f| match &f.state {
                // A finished load is due already (callers compare with an
                // `Instant` taken before asking); one in progress is
                // checked again in LOAD_POLL.
                FrameState::Loading(h) if h.is_finished() => Some(Instant::now().checked_sub(LOAD_POLL).unwrap_or_else(Instant::now)),
                FrameState::Loading(_) => Some(Instant::now() + LOAD_POLL),
                FrameState::Ready(p) => p.script_wake(),
                FrameState::Failed => None,
            })
            .chain(waiting)
            .min()
    }

    /// The content box of `<iframe>` `node`, in document coordinates.
    pub(crate) fn frame_rect(&self, node: NodeId) -> Option<RectF> {
        let r = find_fragment(self.layout.root.as_ref()?, node)?.replaced_content?;
        Some(RectF::new(r.x, r.y, r.width, r.height))
    }

    /// The loaded frame that is the hit-test target at document point
    /// `(x, y)`, with the point in the frame's coordinates. The page's own
    /// hit test decides, so a frame that is `visibility: hidden`, has
    /// `pointer-events: none` or lies under another box does not take the
    /// pointer (reCAPTCHA keeps its challenge frame hidden over the page
    /// until it has a challenge to show).
    pub(crate) fn frame_at(&self, x: f32, y: f32) -> Option<(NodeId, f32, f32)> {
        let n = super::hit_test(self.layout.root.as_ref()?, x, y, self.viewport_scroll, self.view_size(), &self.scroll_offsets)?;
        if !matches!(self.frames.get(&n)?.state, FrameState::Ready(_)) {
            return None;
        }
        let r = self.frame_rect(n)?;
        (x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h).then_some((n, x - r.x, y - r.y))
    }

    pub(crate) fn frame_page(&mut self, node: NodeId) -> Option<&mut Page> {
        // A task under way may have the frame's document (ADR-0080).
        if self.frames.get(&node).is_some_and(|f| f.lent) {
            self.settle_scripts();
        }
        match &mut self.frames.get_mut(&node)?.state {
            FrameState::Ready(p) => Some(p),
            _ => None,
        }
    }

    /// `CHROMINOS_FRAME_DUMP=<dir>`: the clicked frame's live DOM, for
    /// reproducing its rendering offline (debugging aid).
    pub(crate) fn dump_clicked_frame(&mut self, node: NodeId) {
        let Some(dir) = std::env::var_os("CHROMINOS_FRAME_DUMP") else { return };
        let summary = self.frame_summary();
        let parent_tree = self.document.debug_tree(self.document.root());
        let Some(page) = self.frame_page(node) else { return };
        let path = std::path::Path::new(&dir).join(format!("frame-{}.txt", node.index()));
        let _ = std::fs::write(&path, page.document().debug_tree(page.document().root()));
        trace(|| format!("dumped frame DOM to {}", path.display()));
        let _ = std::fs::write(std::path::Path::new(&dir).join("frame-parent.txt"), format!("{summary}\n{parent_tree}"));
    }

    /// Sends a key to the focused frame, if any.
    pub(crate) fn edit_frame(&mut self, key: crate::EditKey) -> Option<PageAction> {
        let node = self.focused_frame?;
        let action = self.frame_page(node)?.edit(key);
        Some(self.frame_action(node, action))
    }

    /// What the parent does with a frame's action: navigations stay in
    /// the frame.
    pub(crate) fn frame_action(&mut self, node: NodeId, action: PageAction) -> PageAction {
        self.load_in_frame(node, action, false)
    }

    /// Loads a navigation `action` into frame `node`. `from_parent`: the
    /// action is this page's (a form targeting the frame), not the
    /// frame's own.
    pub(crate) fn load_in_frame(&mut self, node: NodeId, action: PageAction, from_parent: bool) -> PageAction {
        match action {
            PageAction::Navigate(u) => {
                self.navigate_frame(node, u, None, from_parent);
                PageAction::Repaint
            }
            PageAction::Post { url, body } => {
                self.navigate_frame(node, url, Some(body), from_parent);
                PageAction::Repaint
            }
            // The frame's `_top` is the tab's: up until the top page.
            PageAction::Leave { action, top: true } if self.frame_depth > 0 => PageAction::Leave { action, top: true },
            // `_parent`, or `_top` reaching the top page: this page's own.
            PageAction::Leave { action, .. } => *action,
            other => other,
        }
    }

    /// Whether the focused frame has a focused text control.
    pub(crate) fn frame_has_text_focus(&self) -> bool {
        self.focused_frame.and_then(|n| self.frames.get(&n)).is_some_and(|f| match &f.state {
            FrameState::Ready(p) => p.focused_control().is_some(),
            _ => false,
        })
    }

    /// Whether document point `(x, y)` is over a text control in a frame.
    pub(crate) fn frame_text_control_at(&self, x: f32, y: f32) -> Option<bool> {
        let (node, fx, fy) = self.frame_at(x, y)?;
        match &self.frames.get(&node)?.state {
            FrameState::Ready(p) => Some(p.is_text_control_at(fx, fy)),
            _ => None,
        }
    }

    /// The page's frames in paint order, bottom first: the order the page
    /// paints their boxes in (CSS 2 Appendix E within each parent, as the
    /// hit test orders them), so a frame stacked above another (reCAPTCHA's
    /// challenge, `z-index: 2000000000`, over its checkbox) is painted over
    /// it.
    fn frames_in_paint_order(&self) -> Vec<NodeId> {
        fn walk(f: &chrominos_layout::BoxFragment, frames: &HashMap<NodeId, Frame>, out: &mut Vec<NodeId>) {
            if let Some(n) = f.node.filter(|n| frames.contains_key(n)) {
                out.push(n);
            }
            let mut children: Vec<&chrominos_layout::BoxFragment> = f
                .children
                .iter()
                .filter_map(|c| match c {
                    chrominos_layout::Fragment::Box(b) => Some(b),
                    _ => None,
                })
                .collect();
            children.sort_by_key(|b| paint_layer(b)); // stable: tree order within a layer
            for b in children {
                walk(b, frames, out);
            }
        }
        let mut out = Vec::new();
        if let Some(root) = &self.layout.root {
            walk(root, &self.frames, &mut out);
        }
        out.dedup();
        out
    }

    /// For the messaging trace: the element hit at `(x, y)` and every frame
    /// in paint order with its box and visibility.
    pub(crate) fn trace_press(&self, x: f32, y: f32) {
        trace(|| {
            let describe = |n: NodeId| {
                let el = self.document.node(n).as_element();
                let tag = el.map_or("?", |e| e.local_name.as_str());
                let id = el.and_then(|e| e.attr("id")).map(|i| format!("#{i}")).unwrap_or_default();
                format!("<{tag}{id}> node {}", n.index())
            };
            let hit = self
                .layout
                .root
                .as_ref()
                .and_then(|r| super::hit_test(r, x, y, self.viewport_scroll, self.view_size(), &self.scroll_offsets))
                .map_or_else(|| "nothing".to_owned(), describe);
            let frames: Vec<String> = self
                .frames_in_paint_order()
                .into_iter()
                .map(|n| {
                    let f = self.layout.root.as_ref().and_then(|r| find_fragment(r, n));
                    let vis = f.is_some_and(|f| f.style.visibility == chrominos_css::properties::Visibility::Visible);
                    let url = match &self.frames[&n].state {
                        FrameState::Ready(p) => p.url().map_or("?".to_owned(), |u| u.path().to_owned()),
                        _ => "(loading)".to_owned(),
                    };
                    let r =
                        self.frame_rect(n).map_or_else(|| "no box".to_owned(), |r| format!("{:.0},{:.0} {:.0}x{:.0}", r.x, r.y, r.w, r.h));
                    format!("{} {url} at {r}{}", describe(n), if vis { "" } else { " hidden" })
                })
                .collect();
            format!("press at ({x:.0}, {y:.0}) hits {hit}; frames bottom to top: {}", frames.join(" | "))
        });
    }

    /// Delivers `postMessage` calls between this page and its frames
    /// (HTML §9.4.3): messages the page's scripts posted to a frame's
    /// window, and messages each frame posted to its parent. Returns
    /// whether any was delivered.
    pub(crate) fn route_messages(&mut self) -> bool {
        let mut any = false;
        // Parent → frames. Messages to this page's own parent stay in the
        // outbox for the parent to collect.
        let (to_frames, to_parent): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.outbox).into_iter().partition(|m| matches!(m, chrominos_js::OutMessage::ToFrame { .. }));
        self.outbox = to_parent;
        for m in to_frames {
            let chrominos_js::OutMessage::ToFrame { frame, data, target_origin } = m else { continue };
            let origin = self.origin();
            match self.frame_page(frame) {
                Some(page) if origin_allows(&target_origin, page.url()) => {
                    page.receive_message(&data, &origin, chrominos_js::MessageSource::Parent);
                    any = true;
                }
                Some(page) => trace(|| {
                    format!(
                        "message to frame {} dropped: target origin {target_origin} does not match",
                        page.url().map_or("?", Url::as_str)
                    )
                }),
                None => trace(|| format!("message to frame node {} dropped: its document is not loaded: {}", frame.index(), short(&data))),
            }
        }
        // Frames → parent, and frame → sibling frame (`parent.frames[name]`).
        let nodes: Vec<NodeId> = self.frames.keys().copied().collect();
        for node in nodes {
            let Some(page) = self.frame_page(node) else { continue };
            let sender = page.origin();
            // What the frame posted to its own frames is for it to route.
            let (own, msgs): (Vec<_>, Vec<_>) =
                std::mem::take(&mut page.outbox).into_iter().partition(|m| matches!(m, chrominos_js::OutMessage::ToFrame { .. }));
            page.outbox = own;
            for m in msgs {
                match m {
                    chrominos_js::OutMessage::ToParent { data, target_origin } if origin_allows(&target_origin, self.url.as_ref()) => {
                        self.receive_message(&data, &sender, chrominos_js::MessageSource::Frame(node));
                        any = true;
                    }
                    chrominos_js::OutMessage::ToSibling { name, data, target_origin } => {
                        let from = self.frame_name(node);
                        let to = self.frames.keys().copied().find(|&n| self.frame_name(n) == name);
                        match to.and_then(|to| self.frame_page(to)) {
                            Some(page) if origin_allows(&target_origin, page.url()) => {
                                page.receive_message(&data, &sender, chrominos_js::MessageSource::Sibling(from));
                                any = true;
                            }
                            Some(_) => trace(|| {
                                format!(
                                    "message from frame {from:?} to frame {name:?} dropped: target origin {target_origin} does not match"
                                )
                            }),
                            None if to.is_some() => trace(|| {
                                format!(
                                    "message from frame {from:?} to frame {name:?} dropped: its document is not loaded: {}",
                                    short(&data)
                                )
                            }),
                            None => {
                                trace(|| format!("message from frame {from:?} to frame {name:?} dropped: no such frame: {}", short(&data)))
                            }
                        }
                    }
                    chrominos_js::OutMessage::ToParent { target_origin, data } => {
                        trace(|| format!("message to parent dropped: target origin {target_origin} does not match: {}", short(&data)));
                    }
                    chrominos_js::OutMessage::ToFrame { .. } => {}
                }
            }
        }
        any
    }

    /// The `name` attribute of `<iframe>` `node` (its window's name).
    fn frame_name(&self, node: NodeId) -> String {
        self.document.node(node).as_element().and_then(|e| e.attr("name")).unwrap_or_default().to_owned()
    }

    /// Fires `message` at this page's window.
    fn receive_message(&mut self, data: &str, origin: &str, source: chrominos_js::MessageSource) {
        trace(|| format!("{origin} -> {} ({source:?}): {data}", self.url.as_ref().map_or("?", Url::as_str)));
        let _ = self.script_input(chrominos_js::UserInput::Message { data: data.to_owned(), origin: origin.to_owned(), source });
    }

    /// One line per frame — URL and state (loading, ready, failed) — for
    /// debugging tools.
    #[must_use]
    pub fn frame_summary(&self) -> String {
        self.frames
            .values()
            .map(|f| {
                let state = match &f.state {
                    FrameState::Loading(_) => "loading".to_owned(),
                    FrameState::Ready(p) => format!("ready ({} frames inside: {})", p.frames.len(), p.frame_summary()),
                    FrameState::Failed => "failed".to_owned(),
                };
                format!("[{} {state}]", f.url.as_str().chars().take(80).collect::<String>())
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// This page's origin, serialised.
    pub(crate) fn origin(&self) -> String {
        self.url.as_ref().map_or_else(|| "null".to_owned(), |u| u.origin().ascii_serialization())
    }
}

/// `postMessage`'s `targetOrigin` check: `*`, or the receiver's origin.
/// HTML §9.4.3 `postMessage` steps: `targetOrigin` is `*`, or a URL whose
/// origin must be the receiver's (`https://a.test/path` matches any page
/// on `https://a.test`).
pub(crate) fn origin_allows(target: &str, receiver: Option<&Url>) -> bool {
    let ok = target == "*"
        || match (Url::parse(target), receiver) {
            (Ok(t), Some(r)) => t.origin() == r.origin() && t.origin().is_tuple(),
            _ => false,
        };
    trace(|| format!("{} message for {} (targetOrigin {target})", if ok { "deliver" } else { "DROP" }, receiver.map_or("?", Url::as_str)));
    ok
}

/// `CHROMINOS_MSG_LOG=1`: logs cross-window messages (debugging aid).
/// The start of a message's data, for traces.
fn short(data: &str) -> String {
    data.chars().take(120).collect()
}

pub(crate) fn trace(line: impl FnOnce() -> String) {
    if std::env::var_os("CHROMINOS_MSG_LOG").is_some_and(|v| v != "0") {
        eprintln!("[msg {}] {}", chrominos_js::clock(), line().chars().take(300).collect::<String>());
    }
}

/// The navigation context of a frame load from the document at
/// `initiator`: the parent's `src` (not a user action), or a navigation
/// inside the frame.
fn frame_nav(initiator: Option<&Url>, scripted: bool) -> crate::NavigationContext {
    crate::NavigationContext { initiator: initiator.cloned(), scripted, frame: true }
}

/// `parent` is the embedding page's URL: its origin decides which of the
/// parent's members the frame's scripts may reach.
fn spawn_load(
    url: Url,
    body: Option<String>,
    size: Viewport,
    depth: usize,
    nav: crate::NavigationContext,
    name: String,
    parent: Option<Url>,
) -> JoinHandle<Option<Page>> {
    std::thread::Builder::new()
        .name("frame-load".into())
        .spawn(move || {
            crate::script::FRAMED.with(|f| *f.borrow_mut() = Some(name));
            crate::script::FRAME_PARENT.with(|f| *f.borrow_mut() = parent.map(|u| u.origin().ascii_serialization()));
            let mut page = Page::load_navigation(&url, body.as_deref(), &nav, size, |_| {}).ok()?;
            page.frame_depth = depth;
            page.sync_frames();
            Some(page)
        })
        .expect("spawn frame loader")
}
