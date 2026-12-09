//! Inline formatting context: whitespace processing, line breaking, line box
//! construction and inline box fragments ([CSS 2 §9.4.2], [CSS Text 3],
//! [CSS Inline 3]).
//!
//! The pipeline is the same shape as LayoutNG's `NGInlineNode`:
//!
//! 1. **Collect** the inline-level subtree into a flat list of [`Piece`]s
//!    (words, inline box open/close markers, forced breaks, atomic inlines),
//!    applying `white-space` collapsing across element boundaries.
//! 2. **Break lines** greedily at soft-wrap opportunities, one line at a
//!    time against the *layout opportunity* left by floats at that line's
//!    position. Floats met while breaking are placed right away when they
//!    fit on the current line, otherwise below it (LayoutNG's
//!    `NGLineBreaker` behaves the same way).
//! 3. **Build line boxes**: compute each line's height and baseline from the
//!    strut and the contributions of every inline box and atomic, then
//!    position text and box fragments.
//!
//! [CSS 2 §9.4.2]: https://www.w3.org/TR/CSS2/visuren.html#inline-formatting
//! [CSS Text 3]: https://www.w3.org/TR/css-text-3/
//! [CSS Inline 3]: https://www.w3.org/TR/css-inline-3/

use crate::LayoutContext;
use crate::block::{self, AtomicLayout};
use crate::box_tree::{LayoutBox, LayoutBoxKind};
use crate::float::{ExclusionSpace, FloatSide};
use crate::fragment::{BoxFragment, BoxKind, Fragment, Rect, TextFragment};
use crate::positioned::{self, OofCandidate};
use chrominos_css::properties::TextAlign;
use chrominos_style::{ComputedStyle, OverflowWrap, VerticalAlign};
use chrominos_text::{Font, FontMetrics, ShapedRun};
use std::sync::Arc;

/// Result of laying out inline content, positioned relative to `(0, 0)` at
/// the content box's top-left corner.
pub(crate) struct InlineLayout<'b> {
    /// Line content followed by float fragments.
    pub fragments: Vec<Fragment>,
    pub height: f32,
    pub first_baseline: Option<f32>,
    pub last_baseline: Option<f32>,
    /// Absolutely positioned boxes met in the content, with static positions.
    pub oof: Vec<OofCandidate<'b>>,
    /// Whether any line box has in-flow content.
    pub has_lines: bool,
}

impl InlineLayout<'_> {
    pub fn has_content(&self) -> bool {
        self.height > 0.0 || self.has_lines
    }
}

/// Sizing information for an atomic inline.
enum Atomic<'b> {
    /// Laid out (layout mode).
    Laid(AtomicLayout<'b>),
    /// Only measured (intrinsic mode): min-content margin-box width (the
    /// max-content width is the piece width).
    Measured(f32),
}

enum PieceKind<'b> {
    Text {
        text: String,
        run: Arc<ShapedRun>,
        font: Font,
        metrics: FontMetrics,
    },
    Open(&'b LayoutBox),
    Close(&'b LayoutBox),
    ForcedBreak,
    Atomic(usize),
    /// A float (index into the builder's floats).
    Float(usize),
    /// An absolutely positioned box (zero-size placeholder for its static
    /// position).
    OutOfFlow(&'b LayoutBox),
}

/// A float met in inline content.
struct FloatItem<'b> {
    b: &'b LayoutBox,
    /// Layout mode: the laid-out float, taken when placed.
    laid: Option<AtomicLayout<'b>>,
    /// Margin-box width (layout mode) / min-content contribution (intrinsic).
    width: f32,
    /// Max-content contribution (intrinsic mode).
    max: f32,
}

struct Piece<'b> {
    kind: PieceKind<'b>,
    style: Arc<ComputedStyle>,
    /// Advance width, excluding any trailing collapsible space.
    width: f32,
    /// Width of a trailing collapsible space (hangs at line end).
    trailing: f32,
    /// Whether a soft wrap opportunity follows this piece.
    break_after: bool,
}

impl Piece<'_> {
    fn is_collapsible_space_only(&self) -> bool {
        matches!(&self.kind, PieceKind::Text { text, .. } if text.is_empty()) && self.trailing > 0.0
    }
}

/// Builds pieces from the inline-level subtree.
struct PieceBuilder<'c, 'b> {
    ctx: &'c LayoutContext<'c>,
    pieces: Vec<Piece<'b>>,
    atomics: Vec<Atomic<'b>>,
    floats: Vec<FloatItem<'b>>,
    /// Whether the last emitted content ended in a collapsible space (or is
    /// the start of the block), so following spaces collapse away.
    prev_space: bool,
    /// Available width (layout mode) or `None` (intrinsic mode).
    avail: Option<f32>,
    /// The containing block's height, when definite: atomic inlines
    /// resolve percentage heights against it.
    cb_height: Option<f32>,
}

fn is_collapsible_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C')
}

/// Inline-start (left) margin+border+padding of an inline box; percentages
/// resolve against the containing block width.
fn inline_mbp(style: &ComputedStyle, cb_width: f32, start: bool) -> f32 {
    let i = if start { 3 } else { 1 };
    style.margin[i].resolve(cb_width).unwrap_or(0.0) + style.border_width[i] + style.padding[i].resolve(cb_width)
}

impl<'c, 'b> PieceBuilder<'c, 'b> {
    fn push(&mut self, piece: Piece<'b>) {
        self.pieces.push(piece);
    }

    fn walk(&mut self, children: &'b [LayoutBox]) {
        let cbw = self.avail.unwrap_or(0.0);
        for child in children {
            match &child.kind {
                LayoutBoxKind::Text(t) => self.text(t, &child.style),
                LayoutBoxKind::LineBreak => {
                    self.push(Piece {
                        kind: PieceKind::ForcedBreak,
                        style: Arc::clone(&child.style),
                        width: 0.0,
                        trailing: 0.0,
                        break_after: true,
                    });
                    self.prev_space = true;
                }
                LayoutBoxKind::Inline => {
                    self.push(Piece {
                        kind: PieceKind::Open(child),
                        style: Arc::clone(&child.style),
                        width: inline_mbp(&child.style, cbw, true),
                        trailing: 0.0,
                        break_after: false,
                    });
                    self.walk(&child.children);
                    // A break opportunity after the last word moves past the
                    // close marker so the box's end stays on that line.
                    let moved = self.pieces.last_mut().is_some_and(|p| std::mem::replace(&mut p.break_after, false));
                    self.push(Piece {
                        kind: PieceKind::Close(child),
                        style: Arc::clone(&child.style),
                        width: inline_mbp(&child.style, cbw, false),
                        trailing: 0.0,
                        break_after: moved,
                    });
                }
                LayoutBoxKind::AtomicInline => {
                    let (atomic, width) = match self.avail {
                        Some(avail) => {
                            let a = block::layout_atomic(self.ctx, child, avail, self.cb_height);
                            let w = a.width;
                            (Atomic::Laid(a), w)
                        }
                        None => {
                            let (min, max) = block::contribution(self.ctx, child);
                            (Atomic::Measured(min), max)
                        }
                    };
                    // Soft wrap opportunities exist before and after atomics.
                    if let Some(prev) = self.pieces.last_mut()
                        && !matches!(prev.kind, PieceKind::Open(_))
                    {
                        prev.break_after = prev.style.white_space.wraps();
                    }
                    self.atomics.push(atomic);
                    self.push(Piece {
                        kind: PieceKind::Atomic(self.atomics.len() - 1),
                        style: Arc::clone(&child.style),
                        width,
                        trailing: 0.0,
                        break_after: child.style.white_space.wraps(),
                    });
                    self.prev_space = false;
                }
                // Only out-of-flow block-level boxes appear in an inline
                // context after box-tree fixup.
                LayoutBoxKind::Block if child.style.is_floating() => {
                    let item = match self.avail {
                        Some(avail) => {
                            let a = block::layout_atomic(self.ctx, child, avail, self.cb_height);
                            FloatItem { b: child, width: a.width, max: a.width, laid: Some(a) }
                        }
                        None => {
                            let (min, max) = block::contribution(self.ctx, child);
                            FloatItem { b: child, width: min, max, laid: None }
                        }
                    };
                    self.floats.push(item);
                    let kind = PieceKind::Float(self.floats.len() - 1);
                    self.push(Piece { kind, style: Arc::clone(&child.style), width: 0.0, trailing: 0.0, break_after: false });
                }
                LayoutBoxKind::Block if child.style.is_absolutely_positioned() => {
                    let kind = PieceKind::OutOfFlow(child);
                    self.push(Piece { kind, style: Arc::clone(&child.style), width: 0.0, trailing: 0.0, break_after: false });
                }
                LayoutBoxKind::Block | LayoutBoxKind::AnonymousBlock => {}
            }
        }
    }

    fn text_piece(&self, text: String, style: &Arc<ComputedStyle>, trailing_space: bool, break_after: bool) -> Piece<'b> {
        let font = self.ctx.font_for(style);
        let run = self.ctx.fonts.shape(&text, font);
        let metrics = self.ctx.fonts.metrics(font);
        let trailing = if trailing_space { self.ctx.fonts.shape(" ", font).width } else { 0.0 };
        Piece { width: run.width, kind: PieceKind::Text { text, run, font, metrics }, style: Arc::clone(style), trailing, break_after }
    }

    fn text(&mut self, text: &str, style: &Arc<ComputedStyle>) {
        let ws = style.white_space;
        if ws.preserves_spaces() {
            self.preformatted(text, style);
            return;
        }
        let wraps = ws.wraps();
        let mut word = String::new();
        let mut has_word = false;
        for c in text.chars() {
            if c == '\n' && ws.preserves_newlines() {
                // pre-line: spaces before a newline are removed.
                if has_word {
                    self.push_segments(std::mem::take(&mut word), style, false, false);
                    has_word = false;
                }
                self.push(Piece { kind: PieceKind::ForcedBreak, style: Arc::clone(style), width: 0.0, trailing: 0.0, break_after: true });
                self.prev_space = true;
            } else if is_collapsible_ws(c) {
                if !self.prev_space {
                    self.push_segments(std::mem::take(&mut word), style, true, wraps);
                    has_word = false;
                }
                self.prev_space = true;
            } else {
                word.push(c);
                has_word = true;
                self.prev_space = false;
            }
        }
        if has_word {
            self.push_segments(word, style, false, false);
        }
    }

    /// Pushes a run of non-space text, split at its soft wrap opportunities
    /// (see [`soft_wrap_opportunities`]).
    fn push_segments(&mut self, word: String, style: &Arc<ComputedStyle>, trailing_space: bool, break_after: bool) {
        if !style.white_space.wraps() || word.is_ascii() && word.bytes().all(|b| b.is_ascii_alphanumeric()) {
            self.push_word(word, style, trailing_space, break_after);
            return;
        }
        let ends = soft_wrap_opportunities(&word);
        if ends.is_empty() {
            self.push_word(word, style, trailing_space, break_after);
            return;
        }
        let mut start = 0;
        for end in ends {
            self.push_word(word[start..end].to_owned(), style, false, true);
            start = end;
        }
        self.push_word(word[start..].to_owned(), style, trailing_space, break_after);
    }

    /// Pushes a word, breaking it between characters where `overflow-wrap`
    /// allows (CSS Text 3 §5.5): in layout, a word wider than the line is
    /// cut into the longest pieces that fit a line (Blink breaks such a word
    /// only once it starts a line, so the pieces fill whole lines); for
    /// `anywhere` in intrinsic sizing, every character is a break point, so
    /// the min-content width is the widest character.
    fn push_word(&mut self, word: String, style: &Arc<ComputedStyle>, trailing_space: bool, break_after: bool) {
        let p = self.text_piece(word, style, trailing_space, break_after);
        let limit = match (style.overflow_wrap, self.avail) {
            (OverflowWrap::Normal, _) | (OverflowWrap::BreakWord, None) => None,
            (_, Some(avail)) => Some(avail.max(0.0)),
            (OverflowWrap::Anywhere, None) => Some(0.0),
        };
        let PieceKind::Text { text, run, .. } = &p.kind else { unreachable!("text_piece makes text") };
        let Some(limit) = limit.filter(|&l| p.width > l && text.chars().nth(1).is_some()) else {
            self.push(p);
            return;
        };
        // Cut at cluster boundaries: the x where each character's glyphs end.
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let end_x = |ci: usize| -> f32 {
            let end_byte = chars.get(ci + 1).map_or(text.len(), |c| c.0);
            run.glyphs.iter().find(|g| g.cluster as usize >= end_byte).map_or(run.width, |g| g.x)
        };
        let mut pieces = Vec::new();
        let (mut start_ci, mut start_x) = (0, 0.0);
        for ci in 0..chars.len() {
            let is_last = ci + 1 == chars.len();
            let next_end = if is_last { f32::INFINITY } else { end_x(ci + 1) };
            // Close the piece before the next character would overflow.
            if is_last || next_end - start_x > limit {
                let (a, b) = (chars[start_ci].0, chars.get(ci + 1).map_or(text.len(), |c| c.0));
                pieces.push(text[a..b].to_owned());
                start_ci = ci + 1;
                if !is_last {
                    start_x = end_x(ci);
                }
            }
        }
        let n = pieces.len();
        for (i, piece) in pieces.into_iter().enumerate() {
            let last = i + 1 == n;
            let p = self.text_piece(piece, style, last && trailing_space, if last { break_after } else { true });
            self.push(p);
        }
    }

    fn preformatted(&mut self, text: &str, style: &Arc<ComputedStyle>) {
        let wraps = style.white_space.wraps();
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.push(Piece { kind: PieceKind::ForcedBreak, style: Arc::clone(style), width: 0.0, trailing: 0.0, break_after: true });
            }
            let line = expand_tabs(line.trim_end_matches('\r'));
            if line.is_empty() {
                continue;
            }
            if wraps {
                // Break after each run of spaces.
                let mut chunk = String::new();
                let mut in_spaces = false;
                for c in line.chars() {
                    if c != ' ' && in_spaces {
                        let p = self.text_piece(std::mem::take(&mut chunk), style, false, true);
                        self.push(p);
                        in_spaces = false;
                    }
                    in_spaces |= c == ' ';
                    chunk.push(c);
                }
                if !chunk.is_empty() {
                    let p = self.text_piece(chunk, style, false, false);
                    self.push(p);
                }
            } else {
                let p = self.text_piece(line, style, false, false);
                self.push(p);
            }
        }
        self.prev_space = false;
    }
}

/// Byte offsets inside a run of non-space text where a line may break.
///
/// Between two ASCII characters Blink consults its own table
/// (`kAsciiLineBreakTable` in `text_break_iterator.cc`) rather than ICU;
/// measured in Chrome (`tests/pages/033-overflow-wrap.html`), letters and
/// digits break only after `-` and `?`, never after `/`, `!` or brackets.
/// Elsewhere (CJK, other scripts, mixed pairs) the Unicode line breaking
/// algorithm (UAX #14) decides.
fn soft_wrap_opportunities(word: &str) -> Vec<usize> {
    let uax: Vec<usize> = unicode_linebreak::linebreaks(word).map(|(i, _)| i).filter(|&i| i < word.len()).collect();
    let mut out = Vec::new();
    let mut chars = word.char_indices().peekable();
    while let Some((_, p)) = chars.next() {
        let Some(&(i, n)) = chars.peek() else { break };
        let allowed =
            if p.is_ascii() && n.is_ascii() { matches!(p, '-' | '?') && n.is_ascii_alphanumeric() } else { uax.binary_search(&i).is_ok() };
        if allowed {
            out.push(i);
        }
    }
    out
}

/// Expands tabs to the next multiple of 8 columns (CSS `tab-size: 8`).
fn expand_tabs(s: &str) -> String {
    if !s.contains('\t') {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut col = 0;
    for c in s.chars() {
        if c == '\t' {
            let n = 8 - col % 8;
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            out.push(c);
            col += 1;
        }
    }
    out
}

/// Above/below-baseline extents of a box with `style`, including
/// half-leading split the way LayoutNG does (`CalculateLeadingSpace`: the
/// ascent side gets `floor(leading / 2)`).
pub(crate) fn line_extents(ctx: &LayoutContext<'_>, style: &ComputedStyle, metrics: &FontMetrics) -> (f32, f32) {
    let line_height = style.used_line_height(metrics.line_spacing);
    let leading = line_height - (metrics.ascent + metrics.descent);
    let above_leading = (leading / 2.0).floor();
    let _ = ctx;
    (metrics.ascent + above_leading, metrics.descent + (leading - above_leading))
}

/// Height of an atomic inline's margin box above the parent baseline, per
/// its `vertical-align` (CSS 2 §10.8.1); `None` for `top`/`bottom`, which
/// align to the line box instead. `parent` is the block container's style
/// (Chrominos approximates the parent inline box with it).
fn atomic_ascent(ctx: &LayoutContext<'_>, a: &AtomicLayout<'_>, parent: &ComputedStyle) -> Option<f32> {
    let pm = || ctx.fonts.metrics(ctx.font_for(parent));
    let h = a.height;
    Some(match a.fragment.style.vertical_align {
        VerticalAlign::Baseline => a.baseline,
        // Blink: `kVerticalAlignMiddle` puts the box's midpoint at
        // baseline − x-height / 2 (`LayoutUnit` floor of the half).
        VerticalAlign::Middle => (h / 2.0 + pm().x_height / 2.0).floor(),
        VerticalAlign::TextTop => pm().ascent.round(),
        VerticalAlign::TextBottom => h - pm().descent.round(),
        // Blink's `BaselineShift` for sub/super: font-size / 5 + 1 and
        // font-size / 3 + 1.
        VerticalAlign::Sub => a.baseline - ((parent.font_size / 5.0).floor() + 1.0),
        VerticalAlign::Super => a.baseline + (parent.font_size / 3.0).floor() + 1.0,
        VerticalAlign::Shift(lp) => {
            let s = &a.fragment.style;
            let lh = s.used_line_height(ctx.fonts.metrics(ctx.font_for(s)).line_spacing);
            a.baseline + lp.resolve(lh)
        }
        VerticalAlign::Top | VerticalAlign::Bottom => return None,
    })
}

/// The strut: extents of an empty line in a block with `style`.
pub(crate) fn strut(ctx: &LayoutContext<'_>, style: &ComputedStyle) -> (f32, f32) {
    let metrics = ctx.fonts.metrics(ctx.font_for(style));
    line_extents(ctx, style, &metrics)
}

/// Places the floats of an inline formatting context.
struct FloatPlacer<'s, 'b> {
    items: Vec<FloatItem<'b>>,
    placed: Vec<bool>,
    space: &'s mut ExclusionSpace,
    /// Absolute position of the content box's top-left corner.
    origin: (f32, f32),
    avail: f32,
    fragments: Vec<Fragment>,
    oof: Vec<OofCandidate<'b>>,
}

impl FloatPlacer<'_, '_> {
    /// The line's start offset and width at `y` (relative to the content box).
    fn opportunity(&self, y: f32, height: f32) -> (f32, f32) {
        let (left, width) = self.space.opportunity(self.origin.0, self.avail, self.origin.1 + y, height);
        (left - self.origin.0, width)
    }

    /// Places float `i` no higher than `y` (relative).
    fn place(&mut self, i: usize, y: f32) {
        if std::mem::replace(&mut self.placed[i], true) {
            return;
        }
        let item = &mut self.items[i];
        let Some(a) = item.laid.take() else { return };
        let style = &item.b.style;
        let side = FloatSide::of(style.float).unwrap_or(FloatSide::Left);
        let top = self.origin.1 + y;
        let min_y = self.space.clearance_y(style.clear).map_or(top, |c| c.max(top));
        let r = self.space.place_float(side, a.width, a.height, self.origin.0, self.avail, min_y);
        let (dx, dy) = (r.x - self.origin.0, r.y - self.origin.1);
        let mut frag = a.fragment;
        frag.translate(dx, dy);
        self.fragments.push(Fragment::Box(frag));
        let mut more = a.oof;
        positioned::translate_all(&mut more, dx, dy);
        self.oof.extend(more);
    }
}

/// Lays out `children` (inline-level, plus floats and absolutely positioned
/// boxes) in a box of width `avail` whose content box starts at the absolute
/// position `origin`. Fragments are relative to the content box.
#[allow(clippy::too_many_lines)]
pub(crate) fn layout<'b>(
    ctx: &LayoutContext<'_>,
    children: &'b [LayoutBox],
    container: &ComputedStyle,
    avail: f32,
    cb_height: Option<f32>,
    origin: (f32, f32),
    space: &mut ExclusionSpace,
) -> InlineLayout<'b> {
    const EPSILON: f32 = 0.01;
    let mut builder =
        PieceBuilder { ctx, pieces: Vec::new(), atomics: Vec::new(), floats: Vec::new(), prev_space: true, avail: Some(avail), cb_height };
    builder.walk(children);
    let PieceBuilder { pieces, mut atomics, floats, .. } = builder;
    let placed = vec![false; floats.len()];
    let mut fp = FloatPlacer { items: floats, placed, space, origin, avail, fragments: Vec::new(), oof: Vec::new() };

    let strut_ext = strut(ctx, container);
    let line_height_estimate = strut_ext.0 + strut_ext.1;
    let mut fragments = Vec::new();
    let mut oof: Vec<OofCandidate<'b>> = Vec::new();
    let mut y = 0.0f32;
    let mut first_baseline = None;
    let mut last_baseline = None;
    let mut has_lines = false;
    // Inline boxes open at the end of the previous line.
    let mut carried: Vec<&LayoutBox> = Vec::new();
    // Floats that did not fit on the line where they appeared.
    let mut deferred: Vec<usize> = Vec::new();

    let n = pieces.len();
    let mut i = 0;
    while i < n {
        for f in std::mem::take(&mut deferred) {
            fp.place(f, y);
        }
        let (mut line_left, mut line_avail) = fp.opportunity(y, line_height_estimate);

        // --- break one line -------------------------------------------------
        let start = i;
        let mut width = 0.0f32;
        while i < n {
            if matches!(pieces[i].kind, PieceKind::ForcedBreak) {
                i += 1;
                break;
            }
            // The unbreakable chunk starting at i.
            let mut j = i;
            let mut chunk = 0.0f32;
            loop {
                if let PieceKind::Float(k) = pieces[j].kind
                    && !fp.placed[k]
                    && !deferred.contains(&k)
                {
                    let used = width + chunk;
                    if used <= 0.0 || used + fp.items[k].width <= line_avail + EPSILON {
                        fp.place(k, y);
                        (line_left, line_avail) = fp.opportunity(y, line_height_estimate);
                    } else {
                        deferred.push(k);
                    }
                }
                let leading_space = j == start && pieces[j].is_collapsible_space_only();
                if !leading_space {
                    chunk += pieces[j].width + pieces[j].trailing;
                }
                if pieces[j].break_after || j + 1 >= n || matches!(pieces[j + 1].kind, PieceKind::ForcedBreak) {
                    break;
                }
                j += 1;
            }
            let fit = chunk - pieces[j].trailing;
            if i == start || width + fit <= line_avail + EPSILON {
                width += chunk;
                i = j + 1;
            } else {
                break;
            }
        }
        let line = &pieces[start..i];

        if !line_has_content(line) {
            // Still track inline boxes opened/closed on an empty line, and
            // record static positions of out-of-flow boxes.
            for p in line {
                match p.kind {
                    PieceKind::Open(b) => carried.push(b),
                    PieceKind::Close(_) => {
                        carried.pop();
                    }
                    PieceKind::OutOfFlow(b) => {
                        let x = if b.style.positioned_from_inline { line_left } else { 0.0 };
                        oof.push(OofCandidate { b, static_pos: (x, y), parent: None });
                    }
                    _ => {}
                }
            }
            continue;
        }
        has_lines = true;
        // Skip a leading collapsible space.
        let skip = usize::from(line.first().is_some_and(Piece::is_collapsible_space_only));
        let line = &line[skip..];

        // --- vertical metrics ---------------------------------------------
        let (mut above, mut below) = strut_ext;
        let mut contribute = |a: f32, b: f32| {
            above = above.max(a);
            below = below.max(b);
        };
        for b in &carried {
            let m = ctx.fonts.metrics(ctx.font_for(&b.style));
            let (a, d) = line_extents(ctx, &b.style, &m);
            contribute(a, d);
        }
        for p in line {
            match &p.kind {
                PieceKind::Text { metrics, .. } => {
                    let (a, d) = line_extents(ctx, &p.style, metrics);
                    contribute(a, d);
                }
                PieceKind::Open(b) => {
                    let m = ctx.fonts.metrics(ctx.font_for(&b.style));
                    let (a, d) = line_extents(ctx, &b.style, &m);
                    contribute(a, d);
                }
                PieceKind::Atomic(i) => {
                    if let Atomic::Laid(a) = &atomics[*i]
                        && let Some(above) = atomic_ascent(ctx, a, container)
                    {
                        contribute(above, a.height - above);
                    }
                }
                _ => {}
            }
        }
        // `top`/`bottom`-aligned atomics: the line grows to fit them
        // (CSS 2 §10.8; LayoutNG's `NGLineHeightMetrics` for
        // `kTop`/`kBottom` aligned boxes).
        for p in line {
            if let PieceKind::Atomic(i) = &p.kind
                && let Atomic::Laid(a) = &atomics[*i]
            {
                let grow = (a.height - (above + below)).max(0.0);
                match a.fragment.style.vertical_align {
                    VerticalAlign::Top => below += grow,
                    VerticalAlign::Bottom => above += grow,
                    _ => {}
                }
            }
        }
        let line_top = y;
        let line_bottom = y + above + below;
        let baseline = y + above;
        first_baseline.get_or_insert(baseline);
        last_baseline = Some(baseline);

        // --- horizontal alignment -----------------------------------------
        let last_text = line.iter().rposition(|p| matches!(p.kind, PieceKind::Text { .. } | PieceKind::Atomic(_)));
        let width: f32 = line.iter().enumerate().map(|(i, p)| p.width + if Some(i) == last_text { 0.0 } else { p.trailing }).sum();
        let free = (line_avail - width).max(0.0);
        let mut x = line_left
            + match container.text_align {
                TextAlign::Right | TextAlign::End | TextAlign::WebkitRight => free,
                TextAlign::Center | TextAlign::WebkitCenter => free / 2.0,
                TextAlign::Left | TextAlign::Start | TextAlign::Justify | TextAlign::WebkitLeft => 0.0,
            };

        // --- place pieces ---------------------------------------------------
        let mut box_frags: Vec<(usize, BoxFragment)> = Vec::new();
        let mut text_frags: Vec<Fragment> = Vec::new();
        // (box, start x of border box, has inline-start edge)
        let mut open: Vec<(&LayoutBox, f32, bool)> = carried.iter().map(|b| (*b, x, false)).collect();
        let inline_box_rect = |b: &LayoutBox, x0: f32, x1: f32, first: bool, last: bool| {
            let m = ctx.fonts.metrics(ctx.font_for(&b.style));
            let s = &b.style;
            let top = baseline - m.ascent - s.padding[0].resolve(avail) - s.border_width[0];
            let bottom = baseline + m.descent + s.padding[2].resolve(avail) + s.border_width[2];
            BoxFragment {
                node: b.node,
                style: Arc::clone(&b.style),
                kind: BoxKind::InlineBox { first, last },
                border_box: Rect::new(x0, top, (x1 - x0).max(0.0), bottom - top),
                children: Vec::new(),
                replaced_content: None,
                control: None,
            }
        };
        // Whether text or an atomic box comes before each piece on the line.
        let seen_content: Vec<bool> = line
            .iter()
            .scan(false, |seen, p| {
                let before = *seen;
                *seen |= matches!(p.kind, PieceKind::Text { .. } | PieceKind::Atomic(_));
                Some(before)
            })
            .collect();
        for (i, p) in line.iter().enumerate() {
            match &p.kind {
                PieceKind::Text { text, run, font, metrics } => {
                    let is_last = Some(i) == last_text;
                    text_frags.push(Fragment::Text(TextFragment {
                        style: Arc::clone(&p.style),
                        font: *font,
                        metrics: *metrics,
                        origin: (x, baseline),
                        run: Arc::clone(run),
                        decoration_width: p.width + if is_last { 0.0 } else { p.trailing },
                        text: text.clone(),
                    }));
                    x += p.width + p.trailing;
                }
                PieceKind::Open(b) => {
                    let ml = b.style.margin[3].resolve(avail).unwrap_or(0.0);
                    open.push((b, x + ml, true));
                    x += p.width;
                }
                PieceKind::Close(b) => {
                    let mr = b.style.margin[1].resolve(avail).unwrap_or(0.0);
                    let x_end = x + p.width - mr;
                    if let Some((ob, x0, first)) = open.pop() {
                        debug_assert!(std::ptr::eq(ob, *b));
                        box_frags.push((open.len(), inline_box_rect(b, x0, x_end, first, true)));
                    }
                    x += p.width;
                }
                PieceKind::Atomic(idx) => {
                    if let Atomic::Laid(a) = &mut atomics[*idx] {
                        let top = match a.fragment.style.vertical_align {
                            VerticalAlign::Top => line_top,
                            VerticalAlign::Bottom => line_bottom - a.height,
                            _ => baseline - atomic_ascent(ctx, a, container).unwrap_or(a.baseline),
                        };
                        let (dx, dy) = (x, top);
                        let mut f = a.fragment.clone();
                        f.translate(dx, dy);
                        text_frags.push(Fragment::Box(f));
                        let mut more = std::mem::take(&mut a.oof);
                        positioned::translate_all(&mut more, dx, dy);
                        oof.extend(more);
                    }
                    x += p.width;
                }
                // A box that was inline continues the line; one that was
                // block-level starts at the content box's left, on a line of
                // its own after any content already on this one (Chrome).
                PieceKind::OutOfFlow(b) if b.style.positioned_from_inline => oof.push(OofCandidate { b, static_pos: (x, line_top), parent: None }),
                PieceKind::OutOfFlow(b) => {
                    let after_content = seen_content[i];
                    oof.push(OofCandidate { b, static_pos: (0.0, if after_content { line_bottom } else { line_top }), parent: None });
                }
                PieceKind::ForcedBreak | PieceKind::Float(_) => {}
            }
        }
        // Boxes still open continue on the next line.
        carried = open.iter().map(|(b, ..)| *b).collect();
        for (depth, (b, x0, first)) in open.into_iter().enumerate() {
            box_frags.push((depth, inline_box_rect(b, x0, x, first, false)));
        }
        box_frags.sort_by_key(|(depth, _)| *depth);
        fragments.extend(box_frags.into_iter().map(|(_, f)| Fragment::Box(f)));
        fragments.extend(text_frags);
        y += above + below;
    }
    for f in deferred {
        fp.place(f, y);
    }
    fragments.append(&mut fp.fragments);
    oof.append(&mut fp.oof);
    InlineLayout { fragments, height: y, first_baseline, last_baseline, oof, has_lines }
}

/// Whether a line contains anything that makes it non-empty (CSS Inline 3
/// §2.2: lines with only collapsible whitespace and empty inline boxes are
/// "phantom" and take no space).
fn line_has_content(line: &[Piece<'_>]) -> bool {
    line.iter().any(|p| match &p.kind {
        PieceKind::Text { text, .. } => !text.is_empty(),
        PieceKind::ForcedBreak | PieceKind::Atomic(_) => true,
        PieceKind::Open(_) | PieceKind::Close(_) => p.width > 0.0,
        PieceKind::Float(_) | PieceKind::OutOfFlow(_) => false,
    })
}

/// Min-content and max-content widths of inline content.
pub(crate) fn intrinsic(ctx: &LayoutContext<'_>, children: &[LayoutBox]) -> (f32, f32) {
    let mut b = PieceBuilder { ctx, pieces: Vec::new(), atomics: Vec::new(), floats: Vec::new(), prev_space: true, avail: None, cb_height: None };
    b.walk(children);
    let width_of = |p: &Piece<'_>, min: bool| -> f32 {
        match (&p.kind, min) {
            (PieceKind::Atomic(i), true) => match b.atomics[*i] {
                Atomic::Measured(mi) => mi,
                Atomic::Laid(ref a) => a.width,
            },
            _ => p.width,
        }
    };
    let (mut min, mut max) = (0.0f32, 0.0f32);
    let (mut line, mut chunk) = (0.0f32, 0.0f32);
    let mut at_line_start = true;
    for p in &b.pieces {
        if matches!(p.kind, PieceKind::ForcedBreak) {
            max = max.max(line);
            min = min.max(chunk);
            line = 0.0;
            chunk = 0.0;
            at_line_start = true;
            continue;
        }
        if let PieceKind::Float(i) = p.kind {
            // Floats sit beside the line: their max-content width adds to it.
            let f = &b.floats[i];
            min = min.max(f.width);
            line += f.max;
            max = max.max(line);
            continue;
        }
        if matches!(p.kind, PieceKind::OutOfFlow(_)) || (at_line_start && p.is_collapsible_space_only()) {
            continue;
        }
        at_line_start = false;
        max = max.max(line + p.width);
        line += p.width + p.trailing;
        chunk += width_of(p, true);
        min = min.max(chunk);
        if p.break_after {
            chunk = 0.0;
        } else {
            chunk += p.trailing;
        }
    }
    // Blink measures inline content in LayoutUnits (1/64 px), rounding
    // text widths up (`LayoutUnit::FromFloatCeil`).
    let unit = |v: f32| (v * 64.0).ceil() / 64.0;
    let min = unit(min.max(0.0));
    (min, unit(max).max(min))
}

#[cfg(test)]
mod tests {
    use super::soft_wrap_opportunities;

    // FR-LAYOUT-15: ASCII pairs follow Blink's table, measured in Chrome.
    #[test]
    fn soft_wraps_follow_blink_for_ascii() {
        let breaks = |s: &str| -> Vec<String> {
            let mut out = Vec::new();
            let mut start = 0;
            for i in soft_wrap_opportunities(s).into_iter().chain([s.len()]) {
                out.push(s[start..i].to_owned());
                start = i;
            }
            out
        };
        assert_eq!(breaks("https://www.example.com/search?q=a-b&x=1-2"), ["https://www.example.com/search?", "q=a-", "b&x=1-", "2"]);
        assert_eq!(breaks("a!b/c|d}e(f)g"), ["a!b/c|d}e(f)g"]);
        // Outside ASCII, UAX #14 applies: ideographs break between each other.
        assert_eq!(breaks("中文字"), ["中", "文", "字"]);
    }
}
