//! Text selection (FR-UI-28, ADR-0050): the page's selection, made by
//! dragging, a double click (a word), a triple click (a paragraph) or
//! ⌘A, highlighted under the text in the system's selection colour, and
//! its text as Chrome copies it (`Selection.toString()`); and the
//! selection in a focused text field.
//!
//! A page selection is a range of the page's text as laid out
//! ([`crate::find::flatten`]): positions are indices into it, so it
//! survives a relayout that leaves the text as it was.

use crate::find::{Ch, OBJECT, PARA, char_x, flatten};
use crate::{Page, PageAction};
use chrominos_gfx::Color;
use chrominos_layout::TextFragment;
use chrominos_paint::TextMarks;

/// macOS's selected-text background (`NSColor.selectedTextBackgroundColor`
/// with the default blue accent), which Chrome on the Mac paints.
pub(crate) const HIGHLIGHT: Color = Color::rgba(0xb3, 0xd7, 0xff, 0xff);

/// The page's selection: from `anchor` (where it began) to `focus` (where
/// it ends now), positions in the page's text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Selection {
    pub anchor: usize,
    pub focus: usize,
}

impl Selection {
    fn range(self) -> (usize, usize) {
        (self.anchor.min(self.focus), self.anchor.max(self.focus))
    }
}

/// The position in `text` nearest document point `(x, y)`: on the line
/// under (or nearest to) `y`, at the character boundary nearest `x`.
fn position_at(text: &[Ch<'_>], x: f32, y: f32) -> Option<usize> {
    fragment_position_at(text, x, y).map(|(_, start, i)| start + i)
}

/// The caret position nearest document point `(x, y)` in the text inside
/// `within` (anywhere when `None`), as Chrome's hit testing for
/// `caretRangeFromPoint` and a click in editable content places it: a
/// text node and an offset in UTF-16 code units.
pub(crate) fn caret_at_point(
    root: &chrominos_layout::BoxFragment,
    doc: &chrominos_dom::Document,
    x: f32,
    y: f32,
    within: Option<chrominos_dom::NodeId>,
) -> Option<(chrominos_dom::NodeId, usize)> {
    let inside = |n: chrominos_dom::NodeId| {
        let Some(w) = within else { return true };
        let mut at = Some(n);
        while let Some(a) = at {
            if a == w {
                return true;
            }
            at = doc.node(a).parent();
        }
        false
    };
    let text: Vec<Ch<'_>> = flatten(root, doc)
        .into_iter()
        .filter(|c| c.from.is_some_and(|(t, _)| t.source.is_some_and(|(n, _)| inside(n))))
        .collect();
    let (t, _, i) = fragment_position_at(&text, x, y)?;
    let (node, start) = t.source?;
    let chrominos_dom::NodeData::Text(data) = &doc.node(node).data else { return None };
    let chars = start + i;
    Some((node, data.chars().take(chars).map(char::len_utf16).sum()))
}


/// How far from where layout put them the boxes around `node` are drawn
/// (those of the nearest element at or above it that has a box), and
/// whether they are in a `position: fixed` subtree, whose shift is then
/// from the viewport's origin: the scroll offsets of the scroll
/// containers around them and the sticky boxes they are in, as element
/// boxes are placed for script and painting. `view` is the viewport in
/// document coordinates.
pub(crate) fn drawn_shift(
    root: &chrominos_layout::BoxFragment,
    doc: &chrominos_dom::Document,
    node: chrominos_dom::NodeId,
    view: chrominos_gfx::RectF,
    offsets: &std::collections::HashMap<chrominos_dom::NodeId, (f32, f32)>,
) -> ((f32, f32), bool) {
    use chrominos_layout::{BoxFragment, Fragment};
    use chrominos_style::Position;
    // Ancestors, nearest first.
    let mut above = Vec::new();
    let mut at = Some(node);
    while let Some(a) = at {
        above.push(a);
        at = doc.node(a).parent();
    }
    struct Walk<'a> {
        above: &'a [chrominos_dom::NodeId],
        offsets: &'a std::collections::HashMap<chrominos_dom::NodeId, (f32, f32)>,
        best: Option<(usize, (f32, f32), bool)>,
    }
    fn walk<'f>(w: &mut Walk<'_>, f: &'f BoxFragment, shift: (f32, f32), fixed: bool, view: chrominos_gfx::RectF, scroller: Option<(&'f BoxFragment, (f32, f32))>) {
        let (shift, fixed, scroller) = if f.style.position == Position::Fixed { ((0.0, 0.0), true, None) } else { (shift, fixed, scroller) };
        if let Some(n) = f.node
            && let Some(rank) = w.above.iter().position(|&a| a == n)
            && w.best.is_none_or(|b| rank < b.0)
        {
            w.best = Some((rank, shift, fixed));
            if rank == 0 {
                return;
            }
        }
        let own = f.node.and_then(|n| w.offsets.get(&n)).copied().unwrap_or((0.0, 0.0));
        let inner = if f.style.clips_overflow() { (shift.0 - own.0, shift.1 - own.1) } else { shift };
        let scroller = if f.style.is_scroll_container() { Some((f, own)) } else { scroller };
        for c in &f.children {
            if let Fragment::Box(b) = c {
                let at = if b.style.position == Position::Sticky {
                    let (dx, dy) = chrominos_paint::sticky_offset(b, f, scroller, view);
                    (inner.0 + dx, inner.1 + dy)
                } else {
                    inner
                };
                walk(w, b, at, fixed, view, scroller);
            }
        }
    }
    let mut w = Walk { above: &above, offsets, best: None };
    walk(&mut w, root, (0.0, 0.0), false, view, None);
    w.best.map_or(((0.0, 0.0), false), |(_, s, f)| (s, f))
}

/// Where a caret at `offset` in `node` is drawn, as Chrome draws it in
/// editable content: `(x, top, bottom, colour)` in document coordinates.
/// In a text node `offset` counts UTF-16 code units; in an element it is
/// a child index, and the caret goes beside the text next to it or, in an
/// element with no text there (an empty paragraph's `<br>`), at the start
/// of the element's content box.
pub(crate) fn caret_rect(
    root: &chrominos_layout::BoxFragment,
    doc: &chrominos_dom::Document,
    node: chrominos_dom::NodeId,
    offset: usize,
) -> Option<(f32, f32, f32, Color)> {
    use chrominos_dom::NodeData;
    let colour = |s: &chrominos_style::ComputedStyle| Color { r: s.color.r, g: s.color.g, b: s.color.b, a: s.color.a };
    match &doc.node(node).data {
        NodeData::Text(data) => {
            // UTF-16 offset to characters.
            let mut units = 0;
            let chars = data.chars().take_while(|c| {
                let before = units;
                units += c.len_utf16();
                before < offset
            });
            let c = chars.count();
            let text = flatten(root, doc);
            let mut best: Option<(&TextFragment, usize)> = None;
            for ch in &text {
                let Some((t, 0)) = ch.from else { continue };
                let Some((n, s)) = t.source else { continue };
                if n != node || s > c {
                    continue;
                }
                let len = t.text.chars().count();
                best = Some((t, s));
                if c < s + len {
                    break;
                }
            }
            let (t, s) = best?;
            let i = (c - s).min(t.text.chars().count());
            let x = t.origin.0 + char_x(t, i);
            Some((x, t.origin.1 - t.metrics.ascent, t.origin.1 + t.metrics.descent, colour(&t.style)))
        }
        NodeData::Element(_) => {
            let kids: Vec<_> = doc.children(node).collect();
            if offset > 0
                && let Some(&k) = kids.get(offset - 1)
                && let NodeData::Text(t) = &doc.node(k).data
                && let Some(r) = caret_rect(root, doc, k, t.encode_utf16().count())
            {
                return Some(r);
            }
            if let Some(&k) = kids.get(offset)
                && matches!(doc.node(k).data, NodeData::Text(_))
                && let Some(r) = caret_rect(root, doc, k, 0)
            {
                return Some(r);
            }
            let b = crate::find_fragment(root, node)?;
            let s = &b.style;
            let w = b.border_box.width;
            let x = b.border_box.x + s.border_width[3] + s.padding[3].resolve(w);
            let top = b.border_box.y + s.border_width[0] + s.padding[0].resolve(w);
            let h = match s.line_height {
                chrominos_style::LineHeight::Px(v) => v,
                chrominos_style::LineHeight::Number(k) => k * s.font_size,
                chrominos_style::LineHeight::Normal => s.font_size * 1.2,
            };
            // The caret is as tall as the font's ascent and descent, in the
            // middle of the line.
            let glyph = s.font_size * 1.15;
            let top = top + ((h - glyph) / 2.0).max(0.0);
            Some((x, top, top + glyph.min(h.max(glyph)), colour(s)))
        }
        _ => None,
    }
}

/// [`position_at`]'s fragment, where it starts in `text`, and the
/// character boundary in it.
fn fragment_position_at<'a>(text: &[Ch<'a>], x: f32, y: f32) -> Option<(&'a TextFragment, usize, usize)> {
    // Each fragment, where it starts in `text`.
    let mut frags: Vec<(&TextFragment, usize)> = Vec::new();
    for (i, c) in text.iter().enumerate() {
        if let Some((t, 0)) = c.from
            && !c.in_control
        {
            frags.push((t, i));
        }
    }
    let span = |t: &TextFragment| (t.origin.1 - t.metrics.ascent, t.origin.1 + t.metrics.descent);
    let dist = |t: &TextFragment| {
        let (top, bottom) = span(t);
        if y < top {
            top - y
        } else if y > bottom {
            y - bottom
        } else {
            0.0
        }
    };
    let nearest = frags.iter().map(|(t, _)| dist(t)).reduce(f32::min)?;
    // The line: fragments as near as the nearest, sharing its baseline.
    let (line_t, _) = *frags.iter().find(|(t, _)| dist(t) <= nearest + 0.01)?;
    let baseline = line_t.origin.1;
    let line: Vec<&(&TextFragment, usize)> = frags.iter().filter(|(t, _)| (t.origin.1 - baseline).abs() < 0.5 && dist(t) <= nearest + 0.01).collect();
    let (t, start) = **line.iter().min_by(|a, b| {
        let d = |t: &TextFragment| {
            let (l, r) = (t.origin.0, t.origin.0 + t.run.width);
            if x < l { l - x } else if x > r { x - r } else { 0.0 }
        };
        d(a.0).total_cmp(&d(b.0))
    })?;
    let n = t.text.chars().count();
    let rel = x - t.origin.0;
    let i = (0..=n).min_by(|a, b| (char_x(t, *a) - rel).abs().total_cmp(&(char_x(t, *b) - rel).abs())).unwrap_or(0);
    Some((t, start, i))
}

/// Is `c` part of a word (double-click selects a run of these)?
/// Where DOM boundary point `(node, offset)` falls in the flattened
/// `text` (an index between its characters): in a text node `offset`
/// counts UTF-16 units; in an element it is a child index, and the point
/// is before the first rendered text from that child on, or after the
/// last before it.
fn flat_index(text: &[Ch<'_>], doc: &chrominos_dom::Document, node: chrominos_dom::NodeId, offset: usize) -> Option<usize> {
    use chrominos_dom::NodeData;
    let of = |c: &Ch<'_>| c.from.and_then(|(t, i)| t.source.map(|(n, s)| (n, s + i)));
    match &doc.node(node).data {
        NodeData::Text(data) => {
            let mut units = 0;
            let chars = data
                .chars()
                .take_while(|c| {
                    let before = units;
                    units += c.len_utf16();
                    before < offset
                })
                .count();
            let mut last = None;
            for (k, c) in text.iter().enumerate() {
                if let Some((n, i)) = of(c)
                    && n == node
                {
                    if i >= chars {
                        return Some(k);
                    }
                    last = Some(k + 1);
                }
            }
            last.or_else(|| {
                // Not rendered (collapsed away): where the next text is.
                let parent = doc.node(node).parent()?;
                let i = doc.children(parent).position(|c| c == node)?;
                flat_index(text, doc, parent, i + 1)
            })
        }
        NodeData::Element(_) => {
            let kids: Vec<_> = doc.children(node).collect();
            let texts = |n: chrominos_dom::NodeId| std::iter::once(n).chain(doc.descendants(n)).filter(|&t| matches!(doc.node(t).data, NodeData::Text(_))).collect::<Vec<_>>();
            let first = |t: chrominos_dom::NodeId| text.iter().position(|c| of(c).is_some_and(|(n, _)| n == t));
            let after = |t: chrominos_dom::NodeId| text.iter().rposition(|c| of(c).is_some_and(|(n, _)| n == t)).map(|k| k + 1);
            if let Some(k) = kids[offset.min(kids.len())..].iter().flat_map(|&c| texts(c)).find_map(first) {
                return Some(k);
            }
            if let Some(k) = kids[..offset.min(kids.len())].iter().rev().flat_map(|&c| texts(c).into_iter().rev()).find_map(after) {
                return Some(k);
            }
            // Nothing rendered in it: where the text after it starts.
            let parent = doc.node(node).parent()?;
            let i = doc.children(parent).position(|c| c == node)?;
            flat_index(text, doc, parent, i + 1)
        }
        _ => None,
    }
}

fn wordy(c: &Ch<'_>) -> bool {
    c.from.is_some() && (c.ch.is_alphanumeric() || c.ch == '_' || c.ch == '\'')
}

/// The text of `text[lo..hi]` as Chrome's `Selection.toString()` gives
/// it: a line break at block edges (once, and only after something), an
/// extra one after a paragraph, form controls' values left out but their
/// lines kept.
fn text_of(text: &[Ch<'_>], lo: usize, hi: usize) -> String {
    let mut out = String::new();
    let mut line_has_content = false;
    for c in &text[lo.min(text.len())..hi.min(text.len())] {
        match c.ch {
            _ if c.in_control => {}
            '\n' if c.from.is_none() => {
                if line_has_content {
                    out.push('\n');
                    line_has_content = false;
                }
            }
            PARA => {
                if !out.is_empty() && !out.ends_with("\n\n") {
                    out.push('\n');
                }
            }
            OBJECT => line_has_content = true,
            ch => {
                out.push(if ch == '\u{a0}' { ' ' } else { ch });
                line_has_content = true;
            }
        }
    }
    out.trim_matches('\n').to_owned()
}

impl Page {
    /// Sets how many clicks the next press makes (the system's
    /// double-click time decides): 2 selects a word, 3 a paragraph.
    pub fn set_click_count(&mut self, clicks: u8) {
        self.click_count = clicks.max(1);
    }

    /// A press at `(x, y)` that may start a selection (not in a form
    /// control or a link: those take the press, as in Chrome).
    pub(crate) fn selection_press(&mut self, x: f32, y: f32, target: Option<chrominos_dom::NodeId>) -> bool {
        let had = self.selection.is_some_and(|s| s.anchor != s.focus);
        self.selecting = false;
        let editable = target.is_some_and(|t| self.is_text_control_node(t));
        let link = self.link_at(x, y).is_some();
        if editable || (link && self.click_count < 2) {
            self.selection = None;
            return had;
        }
        let Some(root) = self.layout.root.as_ref() else { return false };
        let text = flatten(root, &self.document);
        let Some(at) = position_at(&text, x, y) else {
            self.selection = None;
            return had;
        };
        let sel = match self.click_count {
            1 => Selection { anchor: at, focus: at },
            2 => {
                let mut lo = at;
                while lo > 0 && wordy(&text[lo - 1]) {
                    lo -= 1;
                }
                let mut hi = at;
                while hi < text.len() && wordy(&text[hi]) {
                    hi += 1;
                }
                Selection { anchor: lo, focus: hi }
            }
            _ => {
                let edge = |c: &Ch<'_>| c.from.is_none() && matches!(c.ch, '\n' | PARA);
                let mut lo = at.min(text.len());
                while lo > 0 && !edge(&text[lo - 1]) {
                    lo -= 1;
                }
                let mut hi = at.min(text.len());
                while hi < text.len() && !edge(&text[hi]) {
                    hi += 1;
                }
                Selection { anchor: lo, focus: hi }
            }
        };
        self.selection = Some(sel);
        self.selecting = self.click_count == 1;
        true
    }

    /// The pointer moved to `(x, y)` during a press that started a
    /// selection: it ends there now.
    pub(crate) fn selection_drag(&mut self, x: f32, y: f32) -> bool {
        if !self.selecting {
            return false;
        }
        let Some(root) = self.layout.root.as_ref() else { return false };
        let text = flatten(root, &self.document);
        let Some(at) = position_at(&text, x, y) else { return false };
        match &mut self.selection {
            Some(s) if s.focus != at => {
                s.focus = at;
                true
            }
            _ => false,
        }
    }

    /// The press is over: dragging no longer selects.
    pub(crate) fn selection_release(&mut self) {
        self.selecting = false;
    }

    /// ⌘A: everything in the focused text field, else the whole page.
    pub fn select_all(&mut self) -> PageAction {
        self.settle_scripts();
        if let Some(f) = self.focus {
            let len = self.control_value(f.node).chars().count();
            self.field_anchor = Some((f.node, 0));
            self.focus = Some(crate::forms::Focus { node: f.node, caret: len });
            self.repaint();
            return PageAction::Repaint;
        }
        let Some(root) = self.layout.root.as_ref() else { return PageAction::Ignored };
        let n = flatten(root, &self.document).len();
        self.selection = Some(Selection { anchor: 0, focus: n });
        self.repaint();
        PageAction::Repaint
    }

    /// The selected text: the focused field's selection, else the page's;
    /// `None` when nothing is selected (Copy then copies nothing, as in
    /// Chrome).
    #[must_use]
    pub fn selected_text(&self) -> Option<String> {
        if let Some((lo, hi)) = self.field_selection() {
            let node = self.focus?.node;
            let text: String = self.control_value(node).chars().skip(lo).take(hi - lo).collect();
            // A password field's value is not copied.
            let password = self.document.node(node).as_element().is_some_and(|e| e.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("password")));
            return (!password && !text.is_empty()).then_some(text);
        }
        let root = self.layout.root.as_ref()?;
        let flat = flatten(root, &self.document);
        let (lo, hi) = self.editor_range(&flat).or_else(|| self.selection.map(Selection::range))?;
        if lo == hi {
            return None;
        }
        let text = text_of(&flat, lo, hi);
        (!text.is_empty()).then_some(text)
    }

    /// The selection in the focused editable content, if it is not
    /// collapsed, in the flattened text.
    fn editor_range(&self, text: &[Ch<'_>]) -> Option<(usize, usize)> {
        let i = self.document.interaction;
        let ((fnode, foff), (anode, aoff)) = (i.caret?, i.caret_anchor?);
        let (a, b) = (flat_index(text, &self.document, anode, aoff)?, flat_index(text, &self.document, fnode, foff)?);
        Some((a.min(b), a.max(b)))
    }

    /// Clears the page's selection (a new search, a click elsewhere).
    pub fn clear_selection(&mut self) -> PageAction {
        if self.selection.take().is_some_and(|s| s.anchor != s.focus) {
            self.repaint();
            return PageAction::Repaint;
        }
        PageAction::Ignored
    }

    /// The focused field's selection, as value indices, if it has one.
    pub(crate) fn field_selection(&self) -> Option<(usize, usize)> {
        let f = self.focus?;
        let (node, anchor) = self.field_anchor?;
        (node == f.node && anchor != f.caret).then(|| (anchor.min(f.caret), anchor.max(f.caret)))
    }

    /// The selection's marks, painted under the text.
    pub(crate) fn selection_marks(&self, marks: &mut TextMarks) {
        if self.document.interaction.caret_anchor.is_none() && self.selection.is_none_or(|s| s.anchor == s.focus) {
            return;
        }
        let Some(root) = self.layout.root.as_ref() else { return };
        let text = flatten(root, &self.document);
        let Some((lo, hi)) = self.editor_range(&text).or_else(|| self.selection.map(Selection::range)).filter(|(lo, hi)| lo < hi) else { return };
        // Each fragment's selected characters, in order.
        let mut parts: Vec<(&TextFragment, usize, usize)> = Vec::new();
        for c in &text[lo.min(text.len())..hi.min(text.len())] {
            let Some((t, i)) = c.from else { continue };
            if c.in_control {
                continue;
            }
            match parts.last_mut() {
                Some((pt, _, end)) if std::ptr::eq(*pt, t) && *end == i => *end = i + 1,
                _ => parts.push((t, i, i + 1)),
            }
        }
        let mut spans: Vec<(&TextFragment, f32, f32)> = parts.into_iter().map(|(t, a, b)| (t, char_x(t, a), char_x(t, b))).collect();
        // The space between two selected words on a line is selected too.
        for k in 1..spans.len() {
            let (next, nx0) = (spans[k].0, spans[k].1);
            let prev = &mut spans[k - 1];
            if (prev.0.origin.1 - next.origin.1).abs() < 0.5 {
                let gap_end = next.origin.0 + nx0 - prev.0.origin.0;
                if gap_end > prev.2 {
                    prev.2 = gap_end;
                }
            }
        }
        for (t, x0, x1) in spans {
            marks.entry(TextMarks::key(&t.run, t.origin)).or_default().push((x0, x1, HIGHLIGHT));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Page, Viewport};
    use url::Url;

    fn page(html: &str) -> Page {
        Page::from_html(html, Some(Url::parse("https://select.test/").unwrap()), Viewport::new(800, 600))
    }

    /// ⌘A's text is Chrome's `Selection.toString()` for the same page
    /// (measured in Chrome: blocks a line apart, paragraphs two, a field's
    /// value left out but its line kept).
    #[test]
    fn select_all_copies_chromes_text() {
        let mut p = page(
            "<!DOCTYPE html><body style=\"margin:20px;font:16px sans-serif\"><h1>Title here</h1><p>First <b>bold</b> para\n with   spaces.</p>\
             <ul><li>one</li><li>two</li></ul><p>Last para.</p><input value=\"field\"><div>div text</div></body>",
        );
        p.select_all();
        assert_eq!(p.selected_text().as_deref(), Some("Title here\nFirst bold para with spaces.\n\none\ntwo\nLast para.\n\n\ndiv text"));
    }

    /// A drag selects from the press to the pointer, in either direction;
    /// the selection is marked under the text in the selection colour.
    #[test]
    fn dragging_selects_and_marks() {
        let mut p = page("<!DOCTYPE html><body style='margin:0;font:20px/30px monospace'><p style='margin:0'>hello brave world</p>");
        let w = 12.0; // a monospace advance at 20px, near enough
        p.pointer_down(1.0, 15.0);
        p.pointer_move(w * 11.0 + 1.0, 15.0, 1);
        p.pointer_up(w * 11.0 + 1.0, 15.0);
        let t = p.selected_text().unwrap();
        assert!(t.starts_with("hello brave") && t.len() <= 12, "{t:?}");
        assert!(p.display_list().items.iter().any(|i| matches!(i, chrominos_gfx::DisplayItem::FillRect { color, .. } if *color == super::HIGHLIGHT)));
        // A click (no drag) clears it.
        p.pointer_down(5.0, 15.0);
        p.pointer_up(5.0, 15.0);
        assert_eq!(p.selected_text(), None);
    }

    /// In editable content with the focus, ⌘A selects the editor's
    /// content, which is highlighted (no caret) and copied; Cut fires
    /// `cut` and removes it as `deleteByCut`; ⌘B is the page's key.
    #[test]
    fn an_editors_selection_is_highlighted_copied_and_cut() {
        use chrominos_gfx::DisplayItem;
        let mut p = page(
            "<!DOCTYPE html><body style='margin:0;font:20px/30px monospace'><p>before</p><div id=e contenteditable><p>one</p><p>two</p></div>\
             <script>const log = []; e.focus();\
             for (const t of ['keydown', 'cut', 'beforeinput', 'input']) e.addEventListener(t, (ev) => { log.push(t + (ev.key ? ':' + ev.key + ':' + ev.code + ':' + ev.metaKey : '') + (ev.inputType ? ':' + ev.inputType : '')); document.title = log.join(',') + '|' + e.innerHTML; });</script>",
        );
        let carets = |p: &mut Page| p.display_list().items.iter().filter(|i| matches!(i, DisplayItem::FillRect { rect, .. } if rect.w == 1.0)).count();
        let highlighted = |p: &mut Page| p.display_list().items.iter().any(|i| matches!(i, DisplayItem::FillRect { color, .. } if *color == super::HIGHLIGHT));
        assert!(p.in_editor(), "the editor has the focus");
        assert_eq!(carets(&mut p), 1, "a caret");
        assert_eq!(p.selected_text(), None);
        let cmd = |p: &mut Page, k: &str| {
            p.set_key_modifiers(false, false, false, true);
            p.edit(crate::EditKey::Key(k.to_owned()));
            p.set_key_modifiers(false, false, false, false);
        };
        cmd(&mut p, "a");
        let t = p.selected_text().unwrap_or_default();
        assert!(t.starts_with("one") && t.ends_with("two") && !t.contains("before"), "the editor's text alone: {t:?}");
        assert!(highlighted(&mut p), "highlighted");
        assert_eq!(carets(&mut p), 0, "no caret while there is a selection");
        cmd(&mut p, "b");
        assert!(p.title().starts_with("keydown:a:KeyA:true,keydown:b:KeyB:true|<p>one</p><p>two</p>"), "{}", p.title());
        p.cut();
        let title = p.title();
        assert!(title.contains(",cut,beforeinput:deleteByCut,input:deleteByCut|"), "{title}");
        assert!(!title.contains("one") && !title.contains("two"), "{title}");
        assert_eq!(p.selected_text(), None, "nothing left selected");
        assert!(!highlighted(&mut p));
    }

    /// A double click selects the word; a triple click the paragraph.
    #[test]
    fn double_and_triple_clicks() {
        let mut p = page("<!DOCTYPE html><body style='margin:0;font:20px/30px monospace'><p style='margin:0'>hello brave world</p><p>next</p>");
        p.set_click_count(2);
        p.pointer_down(12.0 * 8.0, 15.0);
        p.pointer_up(12.0 * 8.0, 15.0);
        assert_eq!(p.selected_text().as_deref(), Some("brave"));
        p.set_click_count(3);
        p.pointer_down(12.0 * 8.0, 15.0);
        p.pointer_up(12.0 * 8.0, 15.0);
        assert_eq!(p.selected_text().as_deref(), Some("hello brave world"));
    }

    /// In a focused field ⌘A selects its value; typing replaces the
    /// selection; Shift-arrows extend it.
    #[test]
    fn fields_select_and_replace() {
        use crate::EditKey;
        let mut p = page("<!DOCTYPE html><body style='margin:0'><input id=f value='hello world'>");
        p.click(20.0, 10.0);
        p.select_all();
        assert_eq!(p.selected_text().as_deref(), Some("hello world"));
        // The highlight is under the field's text.
        let items = &p.display_list().items;
        let mark = items.iter().position(|i| matches!(i, chrominos_gfx::DisplayItem::FillRect { color, .. } if *color == super::HIGHLIGHT)).expect("highlighted");
        let last_glyphs = items.iter().rposition(|i| matches!(i, chrominos_gfx::DisplayItem::Glyphs { .. })).unwrap();
        assert!(mark < last_glyphs, "under the text");
        p.edit(EditKey::Text("bye".into()));
        assert_eq!(p.control_value(p.focused_control().unwrap()), "bye");
        assert_eq!(p.selected_text(), None);
        p.edit(EditKey::End);
        p.edit_extending(EditKey::Left);
        p.edit_extending(EditKey::Left);
        assert_eq!(p.selected_text().as_deref(), Some("ye"));
        p.edit(EditKey::Backspace);
        assert_eq!(p.control_value(p.focused_control().unwrap()), "b");
    }
}
