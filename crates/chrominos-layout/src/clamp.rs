//! `-webkit-line-clamp` (CSS Overflow 4 §5.2, the legacy form Chrome
//! implements; FR-CSS-31).
//!
//! A clamping box (`display: -webkit-box; -webkit-box-orient: vertical;
//! -webkit-line-clamp: N`, computed to `flow-root` or `inline-block`) is a
//! block container that counts the line boxes of its block formatting
//! context, through nested in-flow blocks but not into boxes that are
//! formatting contexts of their own. After the Nth line:
//!
//! * the block holding that line, and every block around it up to the
//!   clamping box, ends there: their automatic heights stop at the line's
//!   bottom, and what follows is placed after the shortened boxes;
//! * the content after it is still laid out, painted and hit-tested, as
//!   overflow (Chrome draws it unless the box clips, as YouTube's titles
//!   do with `overflow: hidden`);
//! * if any line follows, an ellipsis ("…", in the font of the block the
//!   line belongs to) ends the Nth line, the line's content truncated to
//!   make room — whether or not `text-overflow` asks for one.
//!
//! The count is kept on a per-thread stack while the clamping box is laid
//! out: each block layout pushes a scope (a new count for a clamping box,
//! a barrier for an independent formatting context), and the inline
//! layout reports each line it places. Layouts kept from an earlier pass
//! (`crate::reuse`) are not used inside a clamping box, as they would not
//! report their lines.

use crate::LayoutContext;
use crate::fragment::{BoxKind, Fragment, TextFragment};
use chrominos_style::ComputedStyle;
use std::cell::RefCell;
use std::sync::Arc;

/// The Nth line, in the clamping box's layout coordinates.
#[derive(Clone)]
pub(crate) struct ClampLine {
    top: f32,
    bottom: f32,
    baseline: f32,
    /// The line box's end edge.
    right: f32,
    /// The block container the line belongs to (the ellipsis's style).
    style: Arc<ComputedStyle>,
}

struct Count {
    remaining: u32,
    line: Option<ClampLine>,
    more_after: bool,
}

thread_local! {
    /// `Some` for a clamping box's count, `None` for a barrier.
    static STACK: RefCell<Vec<Option<Count>>> = const { RefCell::new(Vec::new()) };
}

/// What a block layout does to the count.
pub(crate) enum Mode {
    /// A clamping box: a new count of this many lines.
    Root(u32),
    /// A formatting context of its own: its lines do not count.
    Barrier,
    /// A block in its parent's formatting context.
    Inherit,
}

/// A block layout's scope on the stack, popped when dropped.
pub(crate) struct Scope {
    pushed: bool,
}

impl Drop for Scope {
    fn drop(&mut self) {
        if self.pushed {
            STACK.with(|s| s.borrow_mut().pop());
        }
    }
}

/// Starts a block layout's scope. Nothing is pushed outside clamping boxes
/// (the common case), so barriers cost nothing there.
pub(crate) fn enter(mode: Mode) -> Scope {
    match mode {
        Mode::Root(n) => {
            STACK.with(|s| s.borrow_mut().push(Some(Count { remaining: n.max(1), line: None, more_after: false })));
            Scope { pushed: true }
        }
        Mode::Barrier if counting() => {
            STACK.with(|s| s.borrow_mut().push(None));
            Scope { pushed: true }
        }
        _ => Scope { pushed: false },
    }
}

/// Whether lines laid out now count towards a clamp (layouts are then not
/// taken from the cache).
pub(crate) fn counting() -> bool {
    STACK.with(|s| s.borrow().last().is_some_and(Option::is_some))
}

/// Whether the clamp point has been passed in the current count.
pub(crate) fn reached() -> bool {
    STACK.with(|s| s.borrow().last().and_then(Option::as_ref).is_some_and(|c| c.line.is_some()))
}

/// Reports a line box (`top`/`bottom`/`baseline`/`right` in the clamping
/// box's coordinates). `true` if it is the Nth line: the block holding it
/// ends at its bottom.
pub(crate) fn line(top: f32, bottom: f32, baseline: f32, right: f32, container: &ComputedStyle) -> bool {
    STACK.with(|s| {
        let mut s = s.borrow_mut();
        let Some(Some(c)) = s.last_mut() else { return false };
        if c.line.is_some() {
            c.more_after = true;
            return false;
        }
        c.remaining -= 1;
        if c.remaining > 0 {
            return false;
        }
        c.line = Some(ClampLine { top, bottom, baseline, right, style: Arc::new(container.clone()) });
        true
    })
}

/// The clamping box's Nth line, if lines follow it (an ellipsis is due).
/// Call before the root's scope is dropped.
pub(crate) fn ellipsis_line() -> Option<ClampLine> {
    STACK.with(|s| match s.borrow().last() {
        Some(Some(c)) if c.more_after => c.line.clone(),
        _ => None,
    })
}

/// The end of a text fragment's content on its line (its last trailing
/// space excluded).
fn text_end(t: &TextFragment) -> f32 {
    t.origin.0 + t.decoration_width
}

fn on_line(y: f32, line: &ClampLine) -> bool {
    y >= line.top - 0.01 && y <= line.bottom + 0.01
}

/// The right edge of the content of `line` among `frags`.
fn content_end(frags: &[Fragment], line: &ClampLine) -> Option<f32> {
    let mut end: Option<f32> = None;
    let mut grow = |v: f32| end = Some(end.map_or(v, |e| e.max(v)));
    for f in frags {
        match f {
            Fragment::Text(t) if on_line(t.origin.1, line) => grow(text_end(t)),
            Fragment::Box(b) if b.kind == BoxKind::Atomic && on_line(b.border_box.y, line) => grow(b.border_box.right()),
            Fragment::Box(b) if matches!(b.kind, BoxKind::Block | BoxKind::Anonymous) => {
                if let Some(e) = content_end(&b.children, line) {
                    grow(e);
                }
            }
            _ => {}
        }
    }
    end
}

/// Cuts the content of `line` at `cut`: text glyphs that end after it and
/// atomic boxes that reach past it are dropped, inline boxes end there.
fn truncate(frags: &mut Vec<Fragment>, line: &ClampLine, cut: f32) {
    frags.retain_mut(|f| match f {
        Fragment::Text(t) if on_line(t.origin.1, line) => {
            if text_end(t) <= cut {
                return true;
            }
            let room = cut - t.origin.0;
            let keep = t.run.glyphs.iter().take_while(|g| g.x + g.advance <= room + 0.01).count();
            if keep == 0 {
                return false;
            }
            let mut run = (*t.run).clone();
            run.glyphs.truncate(keep);
            run.width = run.glyphs.last().map_or(0.0, |g| g.x + g.advance);
            t.decoration_width = run.width;
            t.run = Arc::new(run);
            true
        }
        Fragment::Box(b) if b.kind == BoxKind::Atomic && on_line(b.border_box.y, line) => b.border_box.right() <= cut + 0.01,
        Fragment::Box(b)
            if matches!(b.kind, BoxKind::InlineBox { .. }) && b.border_box.y < line.bottom && b.border_box.bottom() > line.top =>
        {
            if b.border_box.x >= cut {
                return false;
            }
            b.border_box.width = b.border_box.width.min(cut - b.border_box.x);
            true
        }
        Fragment::Box(b) if matches!(b.kind, BoxKind::Block | BoxKind::Anonymous) => {
            truncate(&mut b.children, line, cut);
            true
        }
        _ => true,
    });
}

/// Ends `line` with an ellipsis among the clamping box's `children`.
pub(crate) fn place_ellipsis(ctx: &LayoutContext<'_>, children: &mut Vec<Fragment>, line: &ClampLine) {
    let style = &line.style;
    let font = ctx.font_for(style);
    let metrics = ctx.fonts.metrics(font);
    let run = ctx.fonts.shape("\u{2026}", font);
    let width = run.width;
    let mut end = content_end(children, line).unwrap_or(line.right);
    if end + width > line.right + 0.01 {
        truncate(children, line, line.right - width);
        end = content_end(children, line).unwrap_or(line.right - width);
    }
    children.push(Fragment::Text(TextFragment {
        style: Arc::clone(style),
        font,
        metrics,
        origin: (end, line.baseline),
        run,
        decoration_width: width,
        text: "\u{2026}".to_owned(),
        source: None,
    }));
}
