//! The mouse pointer (FR-INPUT-1): moves, presses and releases reach the
//! page's scripts as they happen, as UI Events (§3.4 mouse events, §3.5
//! click) and Pointer Events, and are routed into frames. A press keeps
//! the pointer's events in the document it went down in until the release
//! (implicit capture), so a drag that leaves a frame still reaches it.

use crate::frames::trace;
use crate::{Page, PageAction, hit_test};
use chrominos_dom::NodeId;
use chrominos_js::UserInput;

/// Where the primary button went down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pressed {
    /// In the document of this `<iframe>`.
    Frame(NodeId),
    /// In this document, over this element (if any).
    Doc(Option<NodeId>),
}

impl Page {
    /// The pointer moved to document position `(x, y)` with `buttons`
    /// pressed (`MouseEvent.buttons`: 1 the primary).
    pub fn pointer_move(&mut self, x: f32, y: f32, buttons: u16) -> PageAction {
        if self.devtools_inspect {
            let n = self.devtools_node_at(x, y);
            return self.devtools_highlight(n);
        }
        // Moves are not waited for: the last one during a script task is
        // delivered when the task is over.
        if self.script_task.is_some() {
            self.deferred_move = Some((x, y, buttons));
            return PageAction::Ignored;
        }
        if let Some(Pressed::Frame(node)) = self.pressed {
            let Some((fx, fy)) = self.frame_point(node, x, y) else { return PageAction::Ignored };
            let action = self.frame_page(node).map_or(PageAction::Ignored, |p| p.pointer_move(fx, fy, buttons));
            return self.frame_action(node, action);
        }
        if let Some((node, fx, fy)) = self.frame_at(x, y) {
            let left = if self.hovered_frame == Some(node) { PageAction::Ignored } else { self.leave_hovered_frame() };
            self.hovered_frame = Some(node);
            let left = merge(left, self.hover(Some(node)));
            // This document hovers the <iframe>; its own document gets the moves.
            let here = self.pointer_script(UserInput::PointerMove { target: Some(node), x, y, buttons, moved: false });
            let inner = self.frame_page(node).map_or(PageAction::Ignored, |p| p.pointer_move(fx, fy, buttons));
            let inner = self.frame_action(node, inner);
            return merge(merge(left, here), inner);
        }
        let left = self.leave_hovered_frame();
        let target = self.hit_during_press(x, y);
        let left = merge(left, self.hover(target));
        let action = merge(left, self.pointer_move_script(UserInput::PointerMove { target, x, y, buttons, moved: true }));
        // Dragging extends the selection the press began (FR-UI-28).
        if buttons & 1 == 1 && self.selection_drag(x, y) {
            self.repaint();
            return merge(action, PageAction::Repaint);
        }
        action
    }

    /// The pointer left the page (into the browser's own UI, or out of the
    /// window): `mouseout`/`mouseleave` and their pointer events.
    pub fn pointer_leave(&mut self) -> PageAction {
        self.settle_scripts();
        let left = self.leave_hovered_frame();
        let left = merge(left, self.hover(None));
        merge(left, self.pointer_script(UserInput::PointerMove { target: None, x: 0.0, y: 0.0, buttons: 0, moved: false }))
    }

    /// The primary button went down at document position `(x, y)`:
    /// `pointerdown`/`mousedown`, and the keyboard focus moves (to a frame
    /// pressed in).
    pub fn pointer_down(&mut self, x: f32, y: f32) -> PageAction {
        if self.devtools_inspect {
            return self.devtools_pick(x, y);
        }
        self.settle_scripts();
        self.activated_at = Some(std::time::Instant::now());
        if !self.frames.is_empty() {
            self.trace_press(x, y);
        }
        if let Some((node, fx, fy)) = self.frame_at(x, y) {
            self.focused_frame = Some(node);
            self.focus = None;
            self.pressed = Some(Pressed::Frame(node));
            // A frame whose document this page's scripts hold (ADR-0070):
            // its listeners are in this page's runtime.
            let held = self
                .held_target(node, fx, fy)
                .map_or(PageAction::Ignored, |(t, x, y)| self.pointer_script(UserInput::PointerDown { target: t, x, y }));
            let Some(page) = self.frame_page(node) else { return merge(held, PageAction::Repaint) };
            let action = merge(held, page.pointer_down(fx, fy));
            trace(|| format!("press at ({fx:.0}, {fy:.0}) in frame {}", page.url().map_or("?", url::Url::as_str)));
            return repaint_if_ignored(self.frame_action(node, action));
        }
        self.focused_frame = None;
        let target = self.hit(x, y);
        self.pressed = Some(Pressed::Doc(target));
        let mut styled = if self.interact(|i| i.active = target) { PageAction::Repaint } else { PageAction::Ignored };
        // A press starts a selection, or clears the one there was.
        self.field_anchor = None;
        if self.selection_press(x, y, target) {
            self.repaint();
            styled = PageAction::Repaint;
        }
        self.click_count = 1;
        match target {
            Some(t) => merge(styled, self.pointer_script(UserInput::PointerDown { target: t, x, y })),
            None => styled,
        }
    }

    /// The primary button came up at document position `(x, y)`:
    /// `pointerup`/`mouseup`, `click`, and the click's default action
    /// ([`Page::click`]) unless the scripts canceled it or the press began
    /// over another element. Ignored without a press in this page.
    pub fn pointer_up(&mut self, x: f32, y: f32) -> PageAction {
        self.settle_scripts();
        match self.pressed.take() {
            None => PageAction::Ignored,
            Some(Pressed::Frame(node)) => {
                let Some((fx, fy)) = self.frame_point(node, x, y) else { return PageAction::Repaint };
                if let Some((t, x, y)) = self.held_target(node, fx, fy) {
                    let r = self.script_input(UserInput::PointerUp { target: t, x, y });
                    if let Some(action) = r.action {
                        return action;
                    }
                    if !r.allowed {
                        return PageAction::Repaint; // the scripts canceled the click
                    }
                }
                let Some(page) = self.frame_page(node) else { return PageAction::Repaint };
                let action = page.pointer_up(fx, fy);
                trace(|| format!("click at ({fx:.0}, {fy:.0}) in frame {}: {action:?}", page.url().map_or("?", url::Url::as_str)));
                self.dump_clicked_frame(node);
                repaint_if_ignored(self.frame_action(node, action))
            }
            Some(Pressed::Doc(down)) => {
                self.selection_release();
                self.pressed = Some(Pressed::Doc(down)); // for hit_during_press
                let target = self.hit_during_press(x, y);
                self.pressed = None;
                let mut changed = self.interact(|i| i.active = None);
                if let Some(t) = target {
                    let r = self.script_input(UserInput::PointerUp { target: t, x, y });
                    trace(|| {
                        format!(
                            "release at ({x:.0}, {y:.0}): pressed {:?}, released on {:?}; scripts: action {}, allowed {}",
                            down.map(NodeId::index),
                            t.index(),
                            r.action.is_some(),
                            r.allowed
                        )
                    });
                    if let Some(action) = r.action {
                        return action;
                    }
                    if !r.allowed {
                        return PageAction::Repaint;
                    }
                    changed = r.changed;
                }
                if target != down {
                    // A drag from one element to another: no default action.
                    return if changed { PageAction::Repaint } else { PageAction::Ignored };
                }
                self.click_default(target, x, y)
            }
        }
    }

    /// For a frame whose document this page's scripts hold (ADR-0070): the
    /// element of the held document at frame point `(fx, fy)`.
    /// Through frames inside the held document whose documents are held
    /// too: the element of the innermost one.
    /// With it, the point in that frame's viewport, offset by this page's
    /// scroll as the scripts take points (so that `clientX`/`clientY` are
    /// the frame's).
    pub(crate) fn held_target(&mut self, frame: NodeId, fx: f32, fy: f32) -> Option<(NodeId, f32, f32)> {
        if self.script.is_none() || !self.document.frame_documents.contains_key(&frame) {
            return None;
        }
        let (mut frame, mut fx, mut fy) = (frame, fx, fy);
        for _ in 0..crate::frames::MAX_DEPTH {
            let page = crate::frames::held_page(self, frame)?;
            let hit = page.hit(fx, fy)?;
            let scroll = page.viewport_scroll;
            let inner = page.frame_at(fx, fy);
            if let Some((child, cx, cy)) = inner
                && let Some(held) = self.held_node(frame, child)
                && self.document.frame_documents.contains_key(&held)
            {
                (frame, fx, fy) = (held, cx, cy);
                continue;
            }
            // In the frame's viewport, then as the scripts take points.
            let (sx, sy) = self.viewport_scroll;
            return self.held_node(frame, hit).map(|t| (t, fx - scroll.0 + sx, fy - scroll.1 + sy));
        }
        None
    }

    /// The pointer is over `target` now (`:hover`).
    fn hover(&mut self, target: Option<NodeId>) -> PageAction {
        if self.interact(|i| i.hover = target) { PageAction::Repaint } else { PageAction::Ignored }
    }

    /// The element hit at document position `(x, y)`.
    fn hit(&self, x: f32, y: f32) -> Option<NodeId> {
        self.layout.root.as_ref().and_then(|r| hit_test(r, x, y, self.viewport_scroll, &self.scroll_offsets))
    }

    /// The element hit at `(x, y)`; while the button is down after a
    /// press in this document, the document element when nothing is there
    /// (the pointer left the frame's box): the document keeps the drag.
    fn hit_during_press(&self, x: f32, y: f32) -> Option<NodeId> {
        self.hit(x, y).or_else(|| matches!(self.pressed, Some(Pressed::Doc(_))).then(|| self.document.document_element()).flatten())
    }

    /// Document point `(x, y)` in the coordinates of frame `node` (outside
    /// its box during a drag).
    fn frame_point(&self, node: NodeId, x: f32, y: f32) -> Option<(f32, f32)> {
        let r = self.frame_rect(node)?;
        let (sx, sy) = self.frame_scroll(node);
        Some((x - r.x + sx, y - r.y + sy))
    }

    /// Tells the frame the pointer was over, if any, that it left.
    fn leave_hovered_frame(&mut self) -> PageAction {
        let Some(node) = self.hovered_frame.take() else { return PageAction::Ignored };
        let action = self.frame_page(node).map_or(PageAction::Ignored, Page::pointer_leave);
        self.frame_action(node, action)
    }

    /// Sends a pointer input to this page's scripts: what to do after it
    /// (a repaint if they changed the document).
    /// Delivers a pointer move to the page's scripts without waiting for
    /// them in the window (NFR-PERF-12): a site's move handlers measure
    /// and restyle, and the pointer must not stall the window while they
    /// do. The page shows its copy of the document meanwhile, as during
    /// a timer task; what the handlers changed arrives with
    /// [`Page::poll_scripts`]. Headless, the move is waited for.
    fn pointer_move_script(&mut self, input: UserInput) -> PageAction {
        if self.script.is_none() {
            return PageAction::Ignored;
        }
        if !crate::script::interactive_loads() || self.script_task.is_some() {
            return self.pointer_script(input);
        }
        self.share_layout_inputs();
        let Some(session) = self.script.as_ref() else { return PageAction::Ignored };
        let copy = self.document.clone();
        self.script_task = session.dispatch_start(&mut self.document, input);
        if self.script_task.is_some() {
            self.document = copy;
            self.script_wake = None; // the task's outcome says when next
            self.task_check = std::time::Instant::now() + crate::forms::TASK_CHECK;
        }
        PageAction::Ignored
    }

    fn pointer_script(&mut self, input: UserInput) -> PageAction {
        if self.script.is_none() {
            return PageAction::Ignored;
        }
        let r = self.script_input(input);
        r.action.unwrap_or(if r.changed { PageAction::Repaint } else { PageAction::Ignored })
    }
}

/// The more significant of two actions: a navigation or submission over a
/// repaint over nothing.
pub(crate) fn merge(a: PageAction, b: PageAction) -> PageAction {
    match (&a, &b) {
        (PageAction::Navigate(_) | PageAction::Post { .. } | PageAction::Download { .. }, _) => a,
        (_, PageAction::Navigate(_) | PageAction::Post { .. } | PageAction::Download { .. }) | (PageAction::Ignored, _) => b,
        _ => a,
    }
}

/// A press or release in a frame changes the focus: repaint.
fn repaint_if_ignored(action: PageAction) -> PageAction {
    if matches!(action, PageAction::Ignored) { PageAction::Repaint } else { action }
}
