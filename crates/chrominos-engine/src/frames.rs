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
pub(crate) const MAX_DEPTH: usize = 3;

/// One `<iframe>`'s browsing context.
pub(crate) struct Frame {
    /// The URL of the `<iframe>`'s `src` the frame was loaded for (a
    /// navigation inside the frame keeps it: only a new `src` reloads).
    url: Url,
    /// The `<iframe srcdoc>` the frame was loaded for: it wins over `src`
    /// (HTML §4.8.5 "process the iframe attributes"), and a change loads
    /// it again.
    srcdoc: Option<String>,
    pub(crate) state: FrameState,
    /// For a frame whose document the page's scripts hold (ADR-0070): the
    /// held document as the frame last drew it, to tell when it changed.
    shown: Option<String>,
    /// And how the frame's page and the held document match.
    held: Option<HeldMap>,
}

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
        let mut wanted: HashMap<NodeId, (Url, Option<String>, Viewport)> = HashMap::new();
        let base = crate::doc_base(&self.document, self.url.as_ref());
        for n in doc.descendants(doc.root()) {
            let Some(el) = doc.node(n).as_element().filter(|e| e.local_name == "iframe") else { continue };
            // `srcdoc` wins over `src`: an `about:srcdoc` document with the
            // parent's origin and base URL (HTML §4.8.5, §7.4.2.3).
            let srcdoc = el.attr("srcdoc").map(str::to_owned);
            let (url, srcdoc) = match srcdoc {
                Some(html) => match base.clone() {
                    Some(b) => (b, Some(html)),
                    None => continue,
                },
                None => {
                    let Some(src) = el.attr("src").map(str::trim).filter(|s| !s.is_empty()) else {
                        trace(|| format!("iframe name={:?} has no src: not loaded", el.attr("name").unwrap_or("")));
                        continue;
                    };
                    let Some(url) = resolve(base.as_ref(), src).filter(|u| matches!(u.scheme(), "http" | "https" | "data" | "file")) else {
                        trace(|| format!("iframe src {:?} not loadable", src.chars().take(120).collect::<String>()));
                        continue;
                    };
                    (url, None)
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
            wanted.insert(n, (url, srcdoc, size));
        }
        self.frames.retain(|n, f| wanted.get(n).is_some_and(|(u, d, _)| *u == f.url && *d == f.srcdoc));
        for (n, (url, srcdoc, size)) in wanted {
            match self.frames.get_mut(&n) {
                Some(Frame { state: FrameState::Ready(page), .. }) if page.viewport() != size => page.set_viewport(size),
                Some(_) => {}
                None => {
                    trace(|| format!("loading frame {}", url.as_str().chars().take(160).collect::<String>()));
                    let depth = self.frame_depth + 1;
                    let nav = frame_nav(self.url.as_ref(), !self.user_active());
                    let name = self.frame_name(n);
                    let parent = self.url.clone();
                    let sandbox = self.frame_sandbox(n);
                    let join = self.runs_frame_scripts() && !sandbox.opaque_origin;
                    self.frames.insert(
                        n,
                        Frame {
                            url: url.clone(),
                            srcdoc: srcdoc.clone(),
                            state: FrameState::Loading(spawn_load(url, None, srcdoc, size, depth, nav, name, parent, join, sandbox)),
                            shown: None,
                            held: None,
                        },
                    );
                }
            }
        }
    }

    /// Loads `url` into the frame of `<iframe>` `node` (navigation inside
    /// the frame, from the frame's own document).
    pub(crate) fn navigate_frame(&mut self, node: NodeId, url: Url) {
        let initiator = match self.frames.get(&node).map(|f| &f.state) {
            Some(FrameState::Ready(p)) => p.url().cloned(),
            _ => None,
        };
        self.navigate_frame_load(node, Load { url, body: None, initiator });
    }

    /// Loads `load` into the frame of `<iframe>` `node`: its response
    /// replaces the frame's document (for a held frame, its held copy and
    /// realm too, and the `<iframe>`'s `load` fires when it is in).
    pub(crate) fn navigate_frame_load(&mut self, node: NodeId, load: Load) {
        trace(|| format!("frame navigates to {}", load.url.as_str().chars().take(160).collect::<String>()));
        // An `<iframe>` in a held frame document: the frame's page loads it
        // (and this page holds the response when it is in).
        if !self.frames.contains_key(&node)
            && let Some(owner) = self.held_frame_of(node)
        {
            self.settle_scripts();
            self.document.frame_documents.remove(&node);
            if let Some(Frame { state: FrameState::Ready(page), held: Some(held), .. }) = entry_mut(&mut self.frames, &self.document, owner)
                && let Some(&n) = held.to_page.get(&node)
            {
                page.navigate_frame_load(n, load);
            }
            return;
        }
        // What the document posted before it navigated still arrives.
        if matches!(self.frames.get(&node).map(|f| &f.state), Some(FrameState::Ready(p)) if !p.outbox.is_empty()) {
            self.route_messages();
        }
        let size = match self.frames.get(&node).map(|f| &f.state) {
            Some(FrameState::Ready(p)) => p.viewport(),
            _ => Viewport::new(300, 150),
        };
        let depth = self.frame_depth + 1;
        // The user's doing if they used the frame, or a page of its origin
        // that holds it (activation is shared within the origin).
        let within = self.url.as_ref().map(Url::origin) == load.initiator.as_ref().map(Url::origin) && self.user_active();
        let active = within || matches!(self.frames.get(&node).map(|f| &f.state), Some(FrameState::Ready(p)) if p.user_active());
        let nav = frame_nav(load.initiator.as_ref(), !active);
        let name = self.frame_name(node);
        let parent = self.url.clone();
        let sandbox = self.frame_sandbox(node);
        let join = self.runs_frame_scripts() && !sandbox.opaque_origin;
        let (src, srcdoc) = self.frames.get(&node).map_or_else(|| (load.url.clone(), None), |f| (f.url.clone(), f.srcdoc.clone()));
        if self.document.frame_documents.contains_key(&node) {
            // The document the scripts held goes with the navigation.
            self.settle_scripts();
            self.document.frame_documents.remove(&node);
        }
        self.frames.insert(
            node,
            Frame {
                url: src,
                srcdoc,
                state: FrameState::Loading(spawn_load(load.url, load.body, None, size, depth, nav, name, parent, join, sandbox)),
                shown: None,
                held: None,
            },
        );
    }

    /// Advances the frames' loads and event loops. Returns whether
    /// anything visible changed.
    pub(crate) fn poll_frames(&mut self) -> bool {
        let now = Instant::now();
        let mut changed = false;
        let mut navigations: Vec<(NodeId, Load)> = Vec::new();
        let mut ups: Vec<(NodeId, String, Load)> = Vec::new();
        let mut loaded = Vec::new();
        let mut nested = Vec::new();
        let mut popups = Vec::new();
        let mut renamed = Vec::new();
        for (&node, frame) in &mut self.frames {
            if let FrameState::Loading(h) = &frame.state
                && h.is_finished()
            {
                let FrameState::Loading(h) = std::mem::replace(&mut frame.state, FrameState::Failed) else { unreachable!() };
                if let Ok(Some(page)) = h.join() {
                    if let Some((delay, next)) = page.meta_refresh()
                        && delay < 1.0
                    {
                        navigations.push((node, Load { url: next, body: None, initiator: page.url().cloned() }));
                    }
                    trace(|| {
                        format!("frame ready: {} (scripts live: {})", page.url().map_or("?", Url::as_str), page.script_wake().is_some())
                    });
                    frame.state = FrameState::Ready(Box::new(page));
                } else {
                    trace(|| format!("frame failed to load: {}", frame.url.as_str().chars().take(160).collect::<String>()));
                }
                loaded.push(node);
                changed = true;
            }
            if let FrameState::Ready(page) = &mut frame.state
                && page.script_wake().is_some_and(|t| t <= now)
            {
                let initiator = page.url().cloned();
                match page.poll_scripts() {
                    PageAction::Repaint => changed = true,
                    PageAction::Navigate(url) => navigations.push((node, Load { url, body: None, initiator })),
                    PageAction::Post { url, body } => navigations.push((node, Load { url, body: Some(body), initiator })),
                    // A frame's `print()` prints the frame in Chrome; not here.
                    PageAction::Download { .. } | PageAction::Print | PageAction::Ignored => {}
                }
            }
            if let FrameState::Ready(page) = &mut frame.state {
                ups.extend(page.up_targets.drain(..).map(|(t, l)| (node, t, l)));
                if !page.held_events.is_empty() {
                    nested.push(node);
                }
                // Windows a frame opened are the tab's to show.
                popups.append(&mut page.popup_requests);
                if !page.window_name_reported {
                    page.window_name_reported = true;
                    renamed.push((node, page.window_name.clone().unwrap_or_default()));
                }
            }
        }
        self.popup_requests.append(&mut popups);
        // A frame named its window: its navigable's name, for this page's
        // scripts too (before the frame's messages, which may count on it).
        for (node, name) in renamed {
            if self.script.is_some() {
                let _ = self.script_input(chrominos_js::UserInput::FrameName { frame: node, name });
            }
        }
        // Messages a frame posted while it loaded come after its `load`
        // event, as in Chrome: a frame on its own thread hands its load
        // over whole, and Chrome's posted-message task, queued by the
        // frame's task, reaches this window after a quick frame's load
        // (`pmorder.html`). They are routed below, after the `load`s.
        for node in loaded {
            // Before the `load` event, so its listeners reach the document:
            // here, or in the runtime that holds this page's document.
            if self.held_by_ancestor {
                self.held_events.push((false, vec![node]));
            } else {
                self.adopt_frame(node);
            }
            self.load_waiting.push(node);
        }
        // Frames' frames: held, their `load` fired, before their parents'.
        for node in nested {
            self.take_held_events(node);
        }
        // A frame's `load` comes once its own frames have loaded.
        let waiting = std::mem::take(&mut self.load_waiting);
        for node in waiting {
            let settled = match self.frames.get(&node).map(|f| &f.state) {
                Some(FrameState::Ready(p)) => p.frames_settled(),
                Some(FrameState::Loading(_)) => {
                    continue; // navigated meanwhile: its new load decides
                }
                Some(FrameState::Failed) | None => true,
            };
            if !settled {
                self.load_waiting.push(node);
                continue;
            }
            if self.held_by_ancestor {
                self.held_events.push((true, vec![node]));
            } else if let Some(action) = self.script_input(chrominos_js::UserInput::FrameLoaded { target: node }).action {
                // What the `load` listeners asked for (a navigation of the
                // page, say) is the next poll's.
                self.defer_action(action);
            }
            changed = true;
        }
        for (node, load) in navigations {
            self.navigate_frame_load(node, load);
            changed = true;
        }
        for (node, target, load) in ups {
            if let Some(action) = self.navigate_for_frame(node, &target, load) {
                self.defer_action(action);
            }
            changed = true;
        }
        if self.route_messages() {
            changed = true;
        }
        // The window's `load`, once every frame has loaded and fired its
        // own (HTML §4.8.5: a frame's document delays its parent's load).
        if self.window_load_pending && self.children_settled() && self.late.as_ref().is_none_or(crate::late::Late::settled) {
            self.window_load_pending = false;
            if self.script.is_some()
                && let Some(action) = self.script_input(chrominos_js::UserInput::WindowLoad).action
            {
                self.defer_action(action);
            }
            changed = true;
        }
        changed
    }

    /// The earliest time a frame needs polling.
    pub(crate) fn frames_wake(&self) -> Option<Instant> {
        let waiting = (!self.load_waiting.is_empty() || self.window_load_pending || self.late.is_some()).then(|| Instant::now() + LOAD_POLL);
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
        let n = super::hit_test(self.layout.root.as_ref()?, x, y, self.viewport_scroll, &self.scroll_offsets)?;
        let FrameState::Ready(page) = &self.frames.get(&n)?.state else { return None };
        let (sx, sy) = page.viewport_scroll;
        let r = self.frame_rect(n)?;
        (x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h).then_some((n, x - r.x + sx, y - r.y + sy))
    }

    /// The viewport scroll of frame `node`'s document.
    pub(crate) fn frame_scroll(&self, node: NodeId) -> (f32, f32) {
        match self.frames.get(&node).map(|f| &f.state) {
            Some(FrameState::Ready(p)) => p.viewport_scroll,
            _ => (0.0, 0.0),
        }
    }

    /// Tells this page's scripts where the user scrolled the viewports of
    /// the frames whose documents they hold (ADR-0070), at any depth.
    pub(crate) fn sync_frame_scrolls(&mut self) {
        if self.script.is_none() {
            return;
        }
        let mut held: Vec<NodeId> = self.document.frame_documents.keys().copied().collect();
        held.sort_unstable_by_key(|n| n.index());
        for node in held {
            let Some(now) = held_page(self, node).map(|p| p.viewport_scroll) else { continue };
            if self.held_scrolls.get(&node).copied().unwrap_or((0.0, 0.0)) != now {
                self.held_scrolls.insert(node, now);
                let _ = self.script_input(chrominos_js::UserInput::FrameScroll { frame: node, x: now.0, y: now.1 });
            }
        }
    }

    /// A held frame's scripts scrolled its viewport to `(x, y)`: its page
    /// shows it. `false` if `node` is not a held frame.
    pub(crate) fn scroll_held_frame(&mut self, node: NodeId, x: f32, y: f32) -> bool {
        if !self.document.frame_documents.contains_key(&node) {
            return false;
        }
        self.held_scrolls.insert(node, (x, y));
        if let Some(page) = held_page(self, node) {
            page.set_viewport_scroll(x, y);
            page.repaint();
        }
        self.repaint();
        true
    }

    pub(crate) fn frame_page(&mut self, node: NodeId) -> Option<&mut Page> {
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
        if let Some(action) = self.edit_held_frame(node, &key) {
            return Some(action);
        }
        let action = self.frame_page(node)?.edit(key);
        Some(self.frame_action(node, action))
    }

    /// A key for the focused field of a frame whose document this page's
    /// scripts hold (ADR-0070): `keydown` and `keyup` at the held field in
    /// the frame's window, the edit made by the frame's page (its caret
    /// and selection) and copied to the held field, then `input` there;
    /// Enter in a one-line field submits its form through the scripts.
    /// `None` when the frame is not held or has no focused field.
    fn edit_held_frame(&mut self, frame: NodeId, key: &crate::EditKey) -> Option<PageAction> {
        if self.script.is_none() || !self.document.frame_documents.contains_key(&frame) {
            return None;
        }
        // Down through focused frames whose documents are held too.
        let outer = frame;
        let mut frame = frame;
        for _ in 0..MAX_DEPTH {
            let Some(inner) = held_page(self, frame)?.focused_frame else { break };
            match self.held_node(frame, inner) {
                Some(held) if self.document.frame_documents.contains_key(&held) => frame = held,
                _ => break,
            }
        }
        let page_field = held_page(self, frame)?.focus?.node;
        let field = self.held_node(frame, page_field)?;
        let dom_key = crate::forms::dom_key(key);
        let r = self.script_input(chrominos_js::UserInput::KeyAt { target: field, key: dom_key.clone(), down: true });
        if let Some(action) = r.action {
            return Some(action);
        }
        let mut action = PageAction::Repaint;
        if r.allowed {
            let textarea = self.document.node(field).as_element().is_some_and(|e| e.local_name == "textarea");
            if matches!(key, crate::EditKey::Enter) && !textarea {
                // Implicit submission (HTML §4.10.21.2), as the frame's
                // window sees it: `change` for an edited value first (as
                // Chrome does), then `submit`.
                if self.held_dirty.take() == Some(field)
                    && let Some(a) = self.script_input(chrominos_js::UserInput::Change { target: field }).action
                {
                    return Some(a);
                }
                if let Some(a) = self.submit_held_field(field)
                    && !matches!(a, PageAction::Repaint | PageAction::Ignored)
                {
                    return Some(a);
                }
            } else {
                let page = held_page(self, frame)?;
                let before = page.control_value(page_field);
                let a = page.edit(key.clone());
                let after = page.control_value(page_field);
                // An edit asks for a repaint at most.
                action = if frame == outer { self.frame_action(frame, a) } else { repaint_or(a) };
                if after != before {
                    self.set_control_value(field, &after);
                    self.held_dirty = Some(field);
                    let (data, input_type) = crate::forms::input_kind(key.clone());
                    if let Some(a) = self.script_input(chrominos_js::UserInput::Input { target: field, data, input_type }).action {
                        return Some(a);
                    }
                    // A value the frame's `input` listener set (which may
                    // be the one the held copy had before the edit, so the
                    // copy looks unchanged): the frame shows it, the caret
                    // at its end.
                    let now = self.control_value(field);
                    if now != after
                        && let Some(page) = held_page(self, frame)
                    {
                        page.set_control_value(page_field, &now);
                        page.focus = Some(crate::forms::Focus { node: page_field, caret: now.chars().count() });
                        page.update_rendering();
                    }
                }
            }
        }
        if let Some(a) = self.script_input(chrominos_js::UserInput::KeyAt { target: field, key: dom_key, down: false }).action {
            return Some(a);
        }
        self.sync_held_frames();
        Some(action)
    }

    /// What the parent does with a frame's action: navigations stay in
    /// the frame.
    pub(crate) fn frame_action(&mut self, node: NodeId, action: PageAction) -> PageAction {
        let initiator = self.frame_page(node).and_then(|p| p.url().cloned());
        let mut action = match action {
            PageAction::Navigate(url) => {
                self.navigate_frame_load(node, Load { url, body: None, initiator });
                PageAction::Repaint
            }
            PageAction::Post { url, body } => {
                self.navigate_frame_load(node, Load { url, body: Some(body), initiator });
                PageAction::Repaint
            }
            other => other,
        };
        // Navigations the frame asked this page to perform.
        let ups = self.frame_page(node).map(|p| std::mem::take(&mut p.up_targets)).unwrap_or_default();
        for (target, load) in ups {
            if let Some(a) = self.navigate_for_frame(node, &target, load) {
                action = a;
            } else if matches!(action, PageAction::Ignored) {
                action = PageAction::Repaint;
            }
        }
        action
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
                .and_then(|r| super::hit_test(r, x, y, self.viewport_scroll, &self.scroll_offsets))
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
                Some(page) if origin_allows(&target_origin, page.origin_url()) => {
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
            let msgs = std::mem::take(&mut page.outbox);
            for m in msgs {
                match m {
                    chrominos_js::OutMessage::ToParent { data, target_origin } if origin_allows(&target_origin, self.origin_url()) => {
                        self.receive_message(&data, &sender, chrominos_js::MessageSource::Frame(node));
                        any = true;
                    }
                    chrominos_js::OutMessage::ToSibling { name, data, target_origin } => {
                        let from = self.frame_name(node);
                        let to = self.frames.keys().copied().find(|&n| self.frame_name(n) == name);
                        match to.and_then(|to| self.frame_page(to)) {
                            Some(page) if origin_allows(&target_origin, page.origin_url()) => {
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
    /// The name of frame `node`'s navigable: what its window's script
    /// named it, else its `<iframe name>` (HTML §7.3.1.7).
    fn frame_name(&self, node: NodeId) -> String {
        if let Some(n) = self.held_names.get(&node) {
            return n.clone();
        }
        if let Some(FrameState::Ready(p)) = self.frames.get(&node).map(|f| &f.state)
            && let Some(n) = &p.window_name
        {
            return n.clone();
        }
        self.document.node(node).as_element().and_then(|e| e.attr("name")).unwrap_or_default().to_owned()
    }

    /// Fires `message` at this page's window.
    fn receive_message(&mut self, data: &str, origin: &str, source: chrominos_js::MessageSource) {
        trace(|| format!("{origin} -> {} ({source:?}): {data}", self.url.as_ref().map_or("?", Url::as_str)));
        let _ = self.script_input(chrominos_js::UserInput::Message { data: data.to_owned(), origin: origin.to_owned(), source });
    }

    /// The value and caret of the text field the user is typing in, as
    /// the page shows it, through focused frames (for input methods and
    /// tests).
    #[must_use]
    pub fn focused_field(&self) -> Option<(String, usize)> {
        if let Some(node) = self.focused_frame {
            return match &self.frames.get(&node)?.state {
                FrameState::Ready(p) => p.focused_field(),
                _ => None,
            };
        }
        let f = self.focus?;
        Some((self.control_value(f.node), f.caret))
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
        self.origin_url().map_or_else(|| "null".to_owned(), |u| u.origin().ascii_serialization())
    }

    /// The URL whose origin is this page's; `None` when its sandbox makes
    /// that opaque.
    fn origin_url(&self) -> Option<&Url> {
        self.url.as_ref().filter(|_| !self.sandbox.opaque_origin)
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

/// Same-origin frames whose documents the page's scripts reach (ADR-0070,
/// FR-FRAME-2). The frame's document is copied into the page's tree as an
/// inert document when it loads ([`chrominos_dom::Document::frame_documents`]);
/// script reads and changes it there, and the frame's own page is drawn
/// from a fresh copy after each change. Phase 1: frames without scripts of
/// their own, with V8 (QuickJS keeps every frame isolated).
impl Page {
    /// The sandboxing flags a document loaded into `<iframe>` `node` of
    /// this page gets: the element's, and this document's own.
    fn frame_sandbox(&self, node: NodeId) -> chrominos_js::Sandbox {
        chrominos_js::Sandbox::parse(self.document.node(node).as_element().and_then(|e| e.attr("sandbox"))).within(self.sandbox)
    }

    /// The sandboxing flags of this page's own document (`from` `None`),
    /// or of the held document of `<iframe>` `from`.
    pub(crate) fn sandbox_from(&mut self, from: Option<NodeId>) -> chrominos_js::Sandbox {
        let Some(node) = from else { return self.sandbox };
        match entry_mut(&mut self.frames, &self.document, node) {
            Some(Frame { state: FrameState::Ready(p), .. }) => p.sandbox,
            _ => self.frame_sandbox(node),
        }
    }

    /// Whether this page's runtime runs the scripts of its same-origin
    /// frames (ADR-0070): a top-level page of `http`/`https` with scripts
    /// of its own, on V8; or a same-origin frame's page whose document
    /// that runtime holds (its frames' scripts run there too).
    fn runs_frame_scripts(&self) -> bool {
        chrominos_js::same_origin_frames()
            && (self.held_by_ancestor
                || self.frame_depth == 0
                    && self.script.is_some()
                    && self.url.as_ref().is_some_and(|u| matches!(u.scheme(), "http" | "https")))
    }

    /// Whether the document of a frame's page at `url`, loaded in one of
    /// this page's frames (or a frame nested in a held one), without
    /// scripts of its own (`scriptless`), is to be held in this page's tree.
    fn holds_document_at(&self, url: Option<&Url>, scriptless: bool) -> bool {
        chrominos_js::same_origin_frames()
            && scriptless
            && self.frame_depth == 0
            && match (self.url.as_ref(), url) {
                (Some(a), Some(b)) => matches!(a.scheme(), "http" | "https") && a.origin() == b.origin(),
                _ => false,
            }
    }

    /// Whether `node` is an `<iframe>` with a frame: one of this page's,
    /// or one in a frame document the page holds.
    pub(crate) fn has_frame(&mut self, node: NodeId) -> bool {
        self.frames.contains_key(&node) || entry_mut(&mut self.frames, &self.document, node).is_some()
    }

    /// Copies the document of `<iframe>` `node`'s frame, just loaded, into
    /// the page's tree if the page's scripts may reach it. `node` is one
    /// of the page's `<iframe>`s or one in a held frame document.
    fn adopt_frame(&mut self, node: NodeId) {
        let (url, scriptless) = match entry_mut(&mut self.frames, &self.document, node) {
            // Its sandbox gives it an origin of its own.
            Some(Frame { state: FrameState::Ready(page), .. }) if page.sandbox.opaque_origin => return,
            Some(Frame { state: FrameState::Ready(page), .. }) => (page.url().cloned(), page.script.is_none()),
            _ => return,
        };
        if !self.holds_document_at(url.as_ref(), scriptless) {
            return;
        }
        // The page's document must be here, not lent to a script task.
        self.settle_scripts();
        let Some(Frame { state: FrameState::Ready(page), shown, held, .. }) = entry_mut(&mut self.frames, &self.document, node) else { return };
        let src = &page.document;
        let root = self.document.create_element(chrominos_dom::INERT_DOCUMENT, Vec::new());
        // A document with scripts is parsed again by the realm that runs
        // them, from its source, so they see it as the parser reaches them.
        let source = page.source_for_parent.clone().filter(|_| page.scripts_for_parent);
        if source.is_none() {
            for c in src.children(src.root()).collect::<Vec<_>>() {
                let n = self.document.import_node(src, c);
                self.document.append_child(root, n);
            }
            *held = Some(HeldMap::pair(src, src.root(), &self.document, root));
        } else {
            *held = None;
        }
        let url = if page.about_srcdoc { "about:srcdoc".to_owned() } else { page.url().map(ToString::to_string).unwrap_or_default() };
        trace(|| format!("frame document held by the page: {url}"));
        *shown = Some(chrominos_js::outer_html(&self.document, root));
        let scripts = page.scripts_for_parent;
        self.document.frame_documents.insert(node, chrominos_dom::FrameDocument { root, url, scripts, source });
        // Its scripts run now, as the frame's realm parses it (its `load`
        // waits for the frame's own frames).
        if scripts && let Some(action) = self.script_input(chrominos_js::UserInput::FrameReady { target: node }).action {
            self.defer_action(action);
        }
    }

    /// After the page's scripts changed its document: draws again each
    /// frame whose held document changed (outer frames first: their
    /// frames' nodes are renumbered with them). Returns whether any did.
    pub(crate) fn sync_held_frames(&mut self) -> bool {
        if self.document.frame_documents.is_empty() {
            return false;
        }
        let mut changed = false;
        let mut held: Vec<(usize, NodeId, NodeId)> = self
            .document
            .frame_documents
            .iter()
            .map(|(&n, f)| (held_depth(&self.document, n), n, f.root))
            .collect();
        held.sort_by_key(|&(d, n, _)| (d, n.index()));
        for (_, node, root) in held {
            let Some(Frame { state: FrameState::Ready(page), shown, held, .. }) = entry_mut(&mut self.frames, &self.document, node) else {
                self.document.frame_documents.remove(&node);
                continue;
            };
            let mut now = chrominos_js::outer_html(&self.document, root);
            now.push_str(&sheets_key(&self.document, root));
            if shown.as_ref() == Some(&now) {
                continue;
            }
            let mut doc = chrominos_dom::Document::new();
            doc.quirks_mode = page.document.quirks_mode;
            let top = doc.root();
            for c in self.document.children(root).collect::<Vec<_>>() {
                let n = doc.import_node(&self.document, c);
                doc.append_child(top, n);
            }
            carry_sheets(&self.document, root, &mut doc);
            let next = HeldMap::pair(&doc, doc.root(), &self.document, root);
            // How the page's document matches the held one: as copied last
            // time, or (the realm parsed the held one from the source) as
            // the two parses of one source line up.
            let before = held.take().unwrap_or_else(|| HeldMap::align(&page.document, page.document.root(), &self.document, root));
            let focus = page.focus.map(|f| (f, page.control_value(f.node)));
            let focus = focus.and_then(|(f, value)| before.to_held.get(&f.node).and_then(|h| next.to_page.get(h)).map(|&n| (n, f.caret, value)));
            page.replace_document(doc);
            // The field the user is typing in keeps its focus and caret; a
            // value a script set puts the caret at its end (HTML §4.10.5.4).
            if let Some((n, caret, value)) = focus {
                let now = page.control_value(n);
                let caret = if now == value { caret } else { now.chars().count() };
                page.focus = Some(crate::forms::Focus { node: n, caret });
                page.document.interaction.focus = Some(n);
                page.repaint();
            }
            // The frame's own frames keep their pages under the new nodes.
            page.renumber_frames(|old| before.to_held.get(&old).and_then(|h| next.to_page.get(h)).copied());
            *held = Some(next);
            // `<iframe>`s script added to the frame's document load.
            page.sync_frames();
            *shown = Some(now);
            changed = true;
        }
        changed
    }

    /// Gives this page's frames the node ids `map` gives their `<iframe>`s
    /// (its document was replaced by a copy); frames whose `<iframe>` has
    /// none are dropped.
    fn renumber_frames(&mut self, map: impl Fn(NodeId) -> Option<NodeId>) {
        let frames = std::mem::take(&mut self.frames);
        self.frames = frames.into_iter().filter_map(|(n, f)| map(n).map(|m| (m, f))).collect();
        self.load_waiting = self.load_waiting.iter().filter_map(|&n| map(n)).collect();
        self.focused_frame = self.focused_frame.and_then(&map);
        self.hovered_frame = self.hovered_frame.and_then(&map);
    }

    /// The node of `<iframe>` `frame`'s held document that is `node` of
    /// the frame's own page (the page is drawn from a copy of the held
    /// document).
    pub(crate) fn held_node(&mut self, frame: NodeId, node: NodeId) -> Option<NodeId> {
        entry_mut(&mut self.frames, &self.document, frame)?.held.as_ref()?.to_held.get(&node).copied()
    }

    /// The `<iframe>` whose held document `node` is in, if any.
    pub(crate) fn held_frame_of(&self, node: NodeId) -> Option<NodeId> {
        held_owner(&self.document, node)
    }

    /// What happened to frames inside frame `child`'s page that this
    /// page's runtime holds (see [`Page::held_events`]): handed further up
    /// by a page whose document is held itself, else done here (the
    /// frame's document held, its `load` fired).
    fn take_held_events(&mut self, child: NodeId) {
        let events = match self.frames.get_mut(&child) {
            Some(Frame { state: FrameState::Ready(p), .. }) => std::mem::take(&mut p.held_events),
            _ => return,
        };
        for (loaded, path) in events {
            let mut full = vec![child];
            full.extend(path);
            if self.held_by_ancestor {
                self.held_events.push((loaded, full));
                continue;
            }
            // The path's nodes are the pages' own: each maps to the held
            // copy of the document it is in.
            let mut node = full[0];
            let mut found = true;
            for &n in &full[1..] {
                match self.held_node(node, n) {
                    Some(h) => node = h,
                    None => {
                        found = false;
                        break;
                    }
                }
            }
            if !found {
                continue;
            }
            if loaded {
                if let Some(action) = self.script_input(chrominos_js::UserInput::FrameLoaded { target: node }).action {
                    self.defer_action(action);
                }
            } else {
                self.adopt_frame(node);
            }
        }
    }

    /// Whether this page and its frames have all loaded, their `load`
    /// events fired.
    fn frames_settled(&self) -> bool {
        !self.window_load_pending && self.late.is_none() && self.children_settled()
    }

    /// Whether this page's frames have all loaded, their `load` events
    /// fired (this page's own `load` aside).
    fn children_settled(&self) -> bool {
        self.load_waiting.is_empty()
            && self.frames.values().all(|f| match &f.state {
                FrameState::Loading(_) => false,
                FrameState::Ready(p) => p.frames_settled(),
                FrameState::Failed => true,
            })
    }
}

/// The frame of `<iframe>` `node`: one of `frames`, or one in a frame
/// document `doc` holds, found through the pages of the frames it is in.
fn entry_mut<'a>(frames: &'a mut HashMap<NodeId, Frame>, doc: &chrominos_dom::Document, node: NodeId) -> Option<&'a mut Frame> {
    if frames.contains_key(&node) {
        return frames.get_mut(&node);
    }
    // The `<iframe>`s whose held documents `node` is in, innermost first.
    let mut chain = vec![node];
    let mut at = node;
    while !frames.contains_key(&at) {
        at = held_owner(doc, at)?;
        chain.push(at);
    }
    let mut entry = frames.get_mut(&chain.pop()?)?;
    while let Some(inner) = chain.pop() {
        let page_node = *entry.held.as_ref()?.to_page.get(&inner)?;
        let FrameState::Ready(page) = &mut entry.state else { return None };
        entry = page.frames.get_mut(&page_node)?;
    }
    Some(entry)
}

/// A frame page's answer to an edit, as its parent takes it.
fn repaint_or(a: PageAction) -> PageAction {
    match a {
        PageAction::Ignored => PageAction::Ignored,
        _ => PageAction::Repaint,
    }
}

/// The page of the frame of `<iframe>` `node` (see [`entry_mut`]), if it
/// has loaded.
pub(crate) fn held_page(page: &mut Page, node: NodeId) -> Option<&mut Page> {
    match &mut entry_mut(&mut page.frames, &page.document, node)?.state {
        FrameState::Ready(p) => Some(p),
        _ => None,
    }
}

/// The `<iframe>` whose held document in `doc` holds `node`.
fn held_owner(doc: &chrominos_dom::Document, node: NodeId) -> Option<NodeId> {
    if doc.frame_documents.is_empty() {
        return None;
    }
    let mut top = node;
    while let Some(p) = doc.node(top).parent() {
        top = p;
    }
    doc.frame_documents.iter().find(|(_, f)| f.root == top).map(|(&n, _)| n)
}

/// How many held documents `<iframe>` `node` is inside.
fn held_depth(doc: &chrominos_dom::Document, node: NodeId) -> usize {
    let mut depth = 0;
    let mut at = node;
    while let Some(o) = held_owner(doc, at) {
        depth += 1;
        at = o;
        if depth > MAX_DEPTH {
            break;
        }
    }
    depth
}

/// A held frame document and the frame page's copy of it, node for node.
pub(crate) struct HeldMap {
    to_held: HashMap<NodeId, NodeId>,
    to_page: HashMap<NodeId, NodeId>,
}

impl HeldMap {
    /// Pairs two trees that may differ (a document as parsed without its
    /// scripts, and as its scripts left it): children in order, each with
    /// the next one of the same kind and name.
    fn align(page: &chrominos_dom::Document, page_root: NodeId, held: &chrominos_dom::Document, held_root: NodeId) -> Self {
        let mut map = Self { to_held: HashMap::new(), to_page: HashMap::new() };
        let kind = |d: &chrominos_dom::Document, n: NodeId| match d.node(n).as_element() {
            Some(e) => e.local_name.clone(),
            None if d.node(n).as_text().is_some() => "#text".to_owned(),
            None => "#other".to_owned(),
        };
        let mut stack = vec![(page_root, held_root)];
        while let Some((p, h)) = stack.pop() {
            map.to_held.insert(p, h);
            map.to_page.insert(h, p);
            let pk: Vec<NodeId> = page.children(p).collect();
            let mut at = 0;
            for hc in held.children(h) {
                let k = kind(held, hc);
                if let Some(i) = pk[at..].iter().position(|&pc| kind(page, pc) == k) {
                    stack.push((pk[at + i], hc));
                    at += i + 1;
                }
            }
        }
        map
    }

    /// Pairs the tree at `page_root` of `page` with the same tree at
    /// `held_root` of `held`.
    fn pair(page: &chrominos_dom::Document, page_root: NodeId, held: &chrominos_dom::Document, held_root: NodeId) -> Self {
        let mut map = Self { to_held: HashMap::new(), to_page: HashMap::new() };
        let mut stack = vec![(page_root, held_root)];
        while let Some((p, h)) = stack.pop() {
            map.to_held.insert(p, h);
            map.to_page.insert(h, p);
            let (pk, hk): (Vec<NodeId>, Vec<NodeId>) = (page.children(p).collect(), held.children(h).collect());
            if pk.len() == hk.len() {
                stack.extend(pk.into_iter().zip(hk));
            }
        }
        map
    }
}

/// The sheets script gave the held frame document at `root` (see
/// [`carry_sheets`]), as text: a change to them redraws the frame.
fn sheets_key(doc: &chrominos_dom::Document, root: NodeId) -> String {
    let mut key = doc.adopted_sheets.get(&root).map(|t| t.join("\n")).unwrap_or_default();
    if !doc.sheet_overrides.is_empty() {
        for n in doc.descendants(root) {
            if let Some(t) = doc.sheet_overrides.get(&n) {
                key.push_str(t);
            }
        }
    }
    key
}

/// Gives `copy`, a copy of the held frame document at `root` of `doc`,
/// the sheets script gave that document: rules changed through the CSSOM
/// and adopted sheets. The trees match node for node.
fn carry_sheets(doc: &chrominos_dom::Document, root: NodeId, copy: &mut chrominos_dom::Document) {
    if let Some(t) = doc.adopted_sheets.get(&root) {
        copy.adopted_sheets.insert(copy.root(), t.clone());
    }
    if doc.sheet_overrides.is_empty() {
        return;
    }
    let mut stack = vec![(root, copy.root())];
    while let Some((o, c)) = stack.pop() {
        if let Some(t) = doc.sheet_overrides.get(&o) {
            copy.sheet_overrides.insert(c, t.clone());
        }
        let (ok, ck): (Vec<NodeId>, Vec<NodeId>) = (doc.children(o).collect(), copy.children(c).collect());
        if ok.len() == ck.len() {
            stack.extend(ok.into_iter().zip(ck));
        }
    }
}

/// The navigation context of a frame load from the document at
/// `initiator`: the parent's `src` (not a user action), or a navigation
/// inside the frame.
fn frame_nav(initiator: Option<&Url>, scripted: bool) -> crate::NavigationContext {
    crate::NavigationContext { initiator: initiator.cloned(), scripted, frame: true }
}

/// `parent` is the embedding page's URL: its origin decides which of the
/// parent's members the frame's scripts may reach. `body`: a form's POST.
#[allow(clippy::too_many_arguments)]
fn spawn_load(
    url: Url,
    body: Option<String>,
    srcdoc: Option<String>,
    size: Viewport,
    depth: usize,
    nav: crate::NavigationContext,
    name: String,
    parent: Option<Url>,
    join: bool,
    sandbox: chrominos_js::Sandbox,
) -> JoinHandle<Option<Page>> {
    std::thread::Builder::new()
        .name("frame-load".into())
        .spawn(chrominos_net::observe::carry(move || {
            crate::script::FRAMED.with(|f| *f.borrow_mut() = Some(name));
            crate::script::FRAME_PARENT.with(|f| *f.borrow_mut() = parent.as_ref().map(|u| u.origin().ascii_serialization()));
            crate::script::JOIN_PARENT.with(|f| *f.borrow_mut() = join.then(|| parent.as_ref().map(|u| u.origin().ascii_serialization())).flatten());
            crate::script::FRAME_DEPTH.with(|d| d.set(depth));
            crate::script::SANDBOX.with(|s| s.set(sandbox));
            crate::script::SRCDOC.with(|s| s.set(srcdoc.is_some()));
            let mut page = match srcdoc {
                // An `about:srcdoc` document: its parent's base URL (`url`)
                // and origin, and its parent's URL as its referrer.
                Some(html) => {
                    let before = crate::script::DOC_REFERRER.with(|r| r.replace(parent.as_ref().map(ToString::to_string)));
                    let mut page = Page::from_html(&html, Some(url), size);
                    crate::script::DOC_REFERRER.with(|r| *r.borrow_mut() = before);
                    page.about_srcdoc = true;
                    page
                }
                None => Page::load_navigation(&url, body.as_deref(), &nav, size, |_| {}).ok()?,
            };
            page.frame_depth = depth;
            page.sync_frames();
            Some(page)
        }))
        .expect("spawn frame loader")
}

/// A document load for a navigable: the request, and the URL of the
/// document that asked for it (`Referer`, `Origin`, `Sec-Fetch-Site`).
#[derive(Clone, Debug)]
pub(crate) struct Load {
    pub(crate) url: Url,
    /// A form's `application/x-www-form-urlencoded` POST body.
    pub(crate) body: Option<String>,
    pub(crate) initiator: Option<Url>,
}

impl Load {
    fn into_action(self) -> PageAction {
        match self.body {
            Some(body) => PageAction::Post { url: self.url, body },
            None => PageAction::Navigate(self.url),
        }
    }
}

/// Whether `target` names the document's own navigable: empty or `_self`
/// (keywords are ASCII case-insensitive, HTML §7.3.1.7).
pub(crate) fn is_self(target: &str) -> bool {
    target.is_empty() || target.eq_ignore_ascii_case("_self")
}

/// Navigation of a navigable chosen by name or keyword (HTML §7.3.1.7,
/// "the rules for choosing a navigable"): a link's or form's `target`,
/// `<base target>`, `window.open(url, name)`. A page looks in its own
/// frame tree first, then asks its parent, which looks in its own.
impl Page {
    /// Navigates the navigable `target` names, chosen from the document of
    /// `from` (the `<iframe>` whose held document it is; `None`: this
    /// page's own document). Returns this page's own navigation, for its
    /// embedder; frames' navigations are started here.
    pub(crate) fn navigate_target(&mut self, from: Option<NodeId>, target: &str, load: Load) -> Option<PageAction> {
        if !is_self(target) && !self.sandbox_lets_navigate(from, target) {
            trace(|| format!("navigation of {target:?} blocked by the frame's sandbox"));
            return None;
        }
        if is_self(target) {
            return match from {
                Some(frame) => {
                    self.navigate_frame_load(frame, load);
                    None
                }
                None => self.navigate_self(load),
            };
        }
        if target.eq_ignore_ascii_case("_parent") {
            return match from {
                // A frame in a held frame document: that frame is its parent.
                Some(frame) => match self.held_frame_of(frame) {
                    Some(parent) => {
                        self.navigate_frame_load(parent, load);
                        None
                    }
                    None => self.navigate_self(load),
                },
                None => self.navigate_up("_parent", load),
            };
        }
        if target.eq_ignore_ascii_case("_top") {
            return self.navigate_up("_top", load);
        }
        if target.eq_ignore_ascii_case("_blank") {
            // A new top-level traversable: this browser has one per tab,
            // and pages do not open tabs yet; the tab navigates.
            return self.navigate_up("_blank", load);
        }
        // A name: the document's own navigable, its descendants, then the
        // ancestors' trees.
        if let Some(frame) = from
            && self.frame_name(frame) == target
        {
            self.navigate_frame_load(frame, load);
            return None;
        }
        let mut load = Some(load);
        self.navigate_named(target, &mut load);
        load.and_then(|load| self.navigate_up(target, load))
    }

    /// Whether the sandbox of the document of `from` lets it navigate
    /// `target`, which is not its own navigable (HTML §7.4.2.1 "allowed by
    /// sandboxing to navigate"): its frames always, the tab with
    /// `allow-top-navigation`, a new window with `allow-popups`, no other.
    fn sandbox_lets_navigate(&mut self, from: Option<NodeId>, target: &str) -> bool {
        let s = self.sandbox_from(from);
        if s == chrominos_js::Sandbox::default() {
            return true;
        }
        let depth = self.frame_depth + from.map_or(0, |f| held_depth(&self.document, f));
        let up = target.eq_ignore_ascii_case("_parent");
        if target.eq_ignore_ascii_case("_top") || (up && depth <= 1) {
            return s.allows_top_navigation(self.user_active());
        }
        if up {
            return false;
        }
        if target.eq_ignore_ascii_case("_blank") {
            return !s.no_popups;
        }
        from.is_none() && self.has_frame_named(target) || !s.no_popups
    }

    /// Whether a frame in this page's tree has the name.
    fn has_frame_named(&mut self, name: &str) -> bool {
        let nodes: Vec<NodeId> = self.frames.keys().copied().collect();
        nodes.into_iter().any(|n| self.frame_name(n) == name || self.frame_page(n).is_some_and(|p| p.has_frame_named(name)))
    }

    /// This page's own document navigates. The tab's page returns the
    /// navigation for its embedder; a frame's returns it too when the
    /// frame's own document asked, else asks its parent to load it, so
    /// the request carries the document that asked.
    fn navigate_self(&mut self, load: Load) -> Option<PageAction> {
        if self.frame_depth == 0 || load.initiator.as_ref() == self.url.as_ref() {
            self.navigation_initiator = load.initiator.clone().filter(|u| Some(u) != self.url.as_ref());
            return Some(load.into_action());
        }
        self.up_targets.push(("_self".to_owned(), load));
        None
    }

    /// `target` (`_parent`, `_top`, `_blank` or a name not found here) is
    /// chosen from this page's parent; the tab's page has none, and
    /// navigates itself (no new windows yet).
    fn navigate_up(&mut self, target: &str, load: Load) -> Option<PageAction> {
        // No navigable has the name, or it is `_blank`: a new window (a
        // tab), or the window opened before with that name. A link or a
        // form gives it no opener (`_blank` implies `noopener`, HTML
        // §7.3.1.7). A POST is still this tab's (not yet a new window's).
        if self.frame_depth == 0 && !matches!(target.to_ascii_lowercase().as_str(), "_top" | "_parent" | "_self" | "") && load.body.is_none() {
            let blank = target.eq_ignore_ascii_case("_blank");
            let referrer = load.initiator.clone().or_else(|| self.url.clone());
            let activated = self.user_active();
            match (!blank).then(|| chrominos_js::popup::find_named(target)).flatten() {
                Some(id) => self.popup_requests.push(chrominos_js::popup::PopupRequest::Navigate { id, url: load.url, referrer, activated }),
                None => {
                    let id = chrominos_js::popup::open(if blank { "" } else { target }, None, false);
                    self.popup_requests.push(chrominos_js::popup::PopupRequest::Open { id, url: load.url, referrer, activated });
                    self.activated_at = None;
                    self.script_input(chrominos_js::UserInput::WindowOpened);
                }
            }
            return None;
        }
        if self.frame_depth == 0 {
            return self.navigate_self(load);
        }
        self.up_targets.push((target.to_owned(), load));
        None
    }

    /// Navigates the first frame named `name` in this page's frame tree,
    /// in tree order (Chrome's frame-tree traversal), taking `load`; leaves
    /// it when there is none.
    fn navigate_named(&mut self, name: &str, load: &mut Option<Load>) {
        let doc = &self.document;
        // Every frame is a navigable, one without a `src` (its initial
        // about:blank document) too (HTML §7.3.1).
        let all: Vec<NodeId> = doc
            .descendants(doc.root())
            .filter(|&n| doc.node(n).as_element().is_some_and(|e| matches!(e.local_name.as_str(), "iframe" | "frame")))
            .collect();
        if let Some(&n) = all.iter().find(|&&n| self.frame_name(n) == name)
            && let Some(l) = load.take()
        {
            self.navigate_frame_load(n, l);
            return;
        }
        let iframes: Vec<NodeId> = all.into_iter().filter(|n| self.frames.contains_key(n)).collect();
        for n in iframes {
            if load.is_none() {
                return;
            }
            if let Some(page) = self.frame_page(n) {
                page.navigate_named(name, load);
            }
        }
    }

    /// A navigation frame `child`'s page asked this page for (see
    /// [`Page::navigate_up`]): `_self` is the child itself, `_parent` this
    /// page, others are chosen from here.
    pub(crate) fn navigate_for_frame(&mut self, child: NodeId, target: &str, load: Load) -> Option<PageAction> {
        if is_self(target) {
            self.navigate_frame_load(child, load);
            return None;
        }
        if target.eq_ignore_ascii_case("_parent") {
            return self.navigate_self(load);
        }
        self.navigate_target(None, target, load)
    }

    /// Keeps `action` for the next [`Page::poll_scripts`]; a navigation
    /// already waiting there stays.
    pub(crate) fn defer_action(&mut self, action: PageAction) {
        if matches!(action, PageAction::Ignored | PageAction::Repaint) {
            return;
        }
        if !matches!(self.deferred_action, Some(PageAction::Navigate(_) | PageAction::Post { .. })) {
            self.deferred_action = Some(action);
        }
    }

    /// Navigations of targets asked for during the load (once the frames
    /// exist), performed now.
    pub(crate) fn take_pending_targets(&mut self) {
        for (from, target, load) in std::mem::take(&mut self.pending_targets) {
            if let Some(action) = self.navigate_target(from, &target, load) {
                self.defer_action(action);
            }
        }
    }

    /// Whether this page has navigations for its parent or its own load.
    pub(crate) fn has_pending_targets(&self) -> bool {
        !self.pending_targets.is_empty() || !self.up_targets.is_empty()
    }

    /// The URL of the document of `from` (see [`Page::navigate_target`]):
    /// a held frame document's, else this page's (an `about:blank` frame's
    /// document inherits its creator's).
    pub(crate) fn document_url_of(&self, from: Option<NodeId>) -> Option<Url> {
        from.and_then(|f| self.document.frame_documents.get(&f))
            .and_then(|d| Url::parse(&d.url).ok())
            .filter(|u| matches!(u.scheme(), "http" | "https" | "file"))
            .or_else(|| self.url.clone())
    }

    /// The `target` of the first `<base>` with one in the document of
    /// `from` (HTML §4.2.3, "the document's target"), else empty.
    pub(crate) fn base_target(&self, from: Option<NodeId>) -> String {
        let doc = &self.document;
        let root = from.and_then(|f| doc.frame_documents.get(&f)).map_or_else(|| doc.root(), |d| d.root);
        doc.descendants(root)
            .find_map(|n| doc.node(n).as_element().filter(|e| e.local_name == "base").and_then(|e| e.attr("target")))
            .unwrap_or_default()
            .to_owned()
    }
}
