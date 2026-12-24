//! The mouse wheel (UI Events §5.2) and scrolls script asks of the
//! viewport (CSSOM View §12). A wheel turn fires a cancelable `wheel` at
//! the element under the pointer; unless it is canceled, the innermost
//! scroll container there that can move scrolls, else the viewport, and
//! `scroll` follows at the next rendering update. The viewport is the
//! embedder's: the page moves its own offset at once (what scripts and
//! screenshots see) and asks the embedder to follow
//! ([`Page::take_scroll_request`]).

use crate::{Page, PageAction, hit_test};
use chrominos_js::UserInput;

impl Page {
    /// Whether the scripts have yet to see where the viewport is: it
    /// scrolled while their task ran (the task was handed the offset
    /// before), so the next one runs now, for its `scroll` event.
    pub(crate) fn viewport_unseen(&self) -> bool {
        use chrominos_js::LayoutProvider;
        self.script_layout.as_ref().is_some_and(|s| s.viewport_scroll() != self.viewport_scroll)
    }

    /// Scrolls the viewport to document position `(x, y)`, within the
    /// document (`window.scrollTo()`, the root element's `scrollTop`).
    /// The embedder scrolls vertically only: `x` stays 0. Returns whether
    /// it moved.
    pub fn scroll_viewport_to(&mut self, x: f32, y: f32) -> bool {
        let _ = x;
        #[allow(clippy::cast_precision_loss)]
        let vh = self.viewport.height as f32;
        let to = y.clamp(0.0, (self.layout.document_height - vh).max(0.0));
        if (self.viewport_scroll.0, self.viewport_scroll.1) == (0.0, to) {
            return false;
        }
        crate::frames::trace(|| format!("script scrolls the viewport {:.0} -> {to:.0}", self.viewport_scroll.1));
        self.set_viewport_scroll_inner(0.0, to);
        self.scroll_request = Some(to);
        self.repaint();
        true
    }

    /// A wheel turn at document position `(x, y)` by `(dx, dy)` CSS px,
    /// with DevTools' `modifiers` (Alt 1, Ctrl 2, Meta 4, Shift 8): the
    /// `wheel` event, then (uncanceled) the scroll, chained outwards to the
    /// viewport as Chrome chains it. The viewport scrolls only where the
    /// user may scroll it (not `overflow: hidden`).
    pub fn wheel(&mut self, x: f32, y: f32, dx: f32, dy: f32, modifiers: u8) -> PageAction {
        self.settle_scripts();
        // Over a frame: `wheel` goes to the element under the pointer in
        // the frame's document, in its window (a held frame's in this
        // page's runtime, ADR-0070; another's in its own), then the frame
        // scrolls, chaining out to this document at the end of its range
        // ([`Page::scroll_at`]).
        if let Some((node, fx, fy)) = self.frame_at(x, y) {
            let mut action = PageAction::Ignored;
            let held = self.held_target(node, fx, fy);
            let r = if let Some((t, cx, cy)) = held {
                Some(self.script_input(UserInput::Wheel { target: t, x: cx, y: cy, dx, dy, modifiers }))
            } else {
                self.frame_page(node).and_then(|page| {
                    let t = page.script.is_some().then(|| page.layout.root.as_ref().and_then(|r| hit_test(r, fx, fy, page.viewport_scroll, &page.scroll_offsets))).flatten()?;
                    Some(page.script_input(UserInput::Wheel { target: t, x: fx, y: fy, dx, dy, modifiers }))
                })
            };
            let sent = r.is_some();
            if let Some(r) = r {
                action = r.action.unwrap_or(if r.changed { PageAction::Repaint } else { PageAction::Ignored });
                if !r.allowed {
                    return action;
                }
            }
            let sy = self.viewport_scroll.1;
            let scrolled = self.scroll_at(x, y, dx, dy) || (self.viewport_scrolls() && self.scroll_viewport_to(0.0, sy + dy));
            if sent {
                let done = if held.is_some() {
                    self.script_input(UserInput::WheelDone)
                } else if let Some(page) = self.frame_page(node) {
                    page.script_input(UserInput::WheelDone)
                } else {
                    return action;
                };
                if let Some(a) = done.action {
                    return a;
                }
            }
            return if scrolled { crate::pointer::merge(action, PageAction::Repaint) } else { action };
        }
        let target = self.layout.root.as_ref().and_then(|r| hit_test(r, x, y, self.viewport_scroll, &self.scroll_offsets)).or_else(|| self.document.document_element());
        let mut action = PageAction::Ignored;
        if let (Some(target), true) = (target, self.script.is_some()) {
            let r = self.script_input(UserInput::Wheel { target, x, y, dx, dy, modifiers });
            action = r.action.unwrap_or(if r.changed { PageAction::Repaint } else { PageAction::Ignored });
            if !r.allowed {
                return action;
            }
        }
        let sy = self.viewport_scroll.1;
        let scrolled = self.scroll_at(x, y, dx, dy) || (self.viewport_scrolls() && self.scroll_viewport_to(0.0, sy + dy));
        if self.script.is_some()
            && let Some(a) = self.script_input(UserInput::WheelDone).action
        {
            return a;
        }
        if scrolled { crate::pointer::merge(action, PageAction::Repaint) } else { action }
    }
}
