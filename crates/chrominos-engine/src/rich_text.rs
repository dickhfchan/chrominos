//! Rich-text editing (HTML §6.8.1 `contenteditable`): where the characters
//! of the document are on the page, the caret and selection of a focused
//! editing host, and the keys it gets.
//!
//! The editing itself is the scripts' side's (`chrominos-js`'s prelude:
//! `beforeinput`, the change to the DOM, `input`), where the selection is;
//! the document carries it here in [`chrominos_dom::Interaction`].

use crate::forms::{EditKey, dom_key};
use crate::{Page, PageAction, find_fragment};
use chrominos_dom::{Document, NodeId};
use chrominos_gfx::{Color, RectF};
use chrominos_js::UserInput;
use chrominos_layout::{BoxFragment, BoxKind, Fragment, TextFragment};
use chrominos_paint::TextMarks;
use chrominos_style::{ComputedStyle, LineHeight};

/// A text fragment of a DOM text node, and where its characters are in it.
pub(crate) struct Piece<'a> {
    pub frag: &'a TextFragment,
    /// The UTF-16 offset in the node of each character boundary.
    pub at: Vec<usize>,
}

impl Piece<'_> {
    fn end(&self) -> usize {
        self.at.last().copied().unwrap_or(0)
    }

    /// x of UTF-16 offset `off` relative to the fragment: past its last
    /// character is after the space that follows it.
    pub fn x(&self, off: usize) -> f32 {
        if off > self.end() {
            return self.frag.decoration_width.max(self.frag.run.width);
        }
        let i = self.at.iter().rposition(|&a| a <= off).unwrap_or(0);
        crate::find::char_x(self.frag, i)
    }

    /// The offset of the character boundary nearest `x`.
    fn nearest(&self, x: f32) -> usize {
        let d = |i: usize| (crate::find::char_x(self.frag, i) - x).abs();
        (0..self.at.len()).min_by(|&a, &b| d(a).total_cmp(&d(b))).map_or(0, |i| self.at[i])
    }

    pub fn top(&self) -> f32 {
        self.frag.origin.1 - self.frag.metrics.ascent
    }

    pub fn height(&self) -> f32 {
        self.frag.metrics.ascent + self.frag.metrics.descent
    }
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C')
}

/// Finds the characters of fragments' text in their node's `text`, in
/// order: layout drops collapsed spaces and may change a letter's case.
fn align<'a>(frags: Vec<&'a TextFragment>, text: &str) -> Vec<Piece<'a>> {
    let mut src: Vec<(usize, char)> = Vec::new();
    let mut end = 0;
    for c in text.chars() {
        src.push((end, c));
        end += c.len_utf16();
    }
    let offset = |i: usize| src.get(i).map_or(end, |s| s.0);
    let mut i = 0;
    frags
        .into_iter()
        .map(|frag| {
            let mut at = Vec::new();
            for c in frag.text.chars() {
                if !is_space(c) {
                    while src.get(i).is_some_and(|s| is_space(s.1)) {
                        i += 1;
                    }
                } else if !src.get(i).is_some_and(|s| is_space(s.1)) {
                    // A tab is laid out as several spaces.
                    at.push(offset(i));
                    continue;
                } else {
                    // Line breaks are between fragments, not in them.
                    while src.get(i).is_some_and(|s| matches!(s.1, '\n' | '\r')) {
                        i += 1;
                    }
                }
                at.push(offset(i));
                i = (i + 1).min(src.len());
            }
            at.push(offset(i));
            Piece { frag, at }
        })
        .collect()
}

fn collect<'a>(f: &'a BoxFragment, want: &dyn Fn(NodeId) -> bool, out: &mut Vec<(NodeId, Vec<&'a TextFragment>)>) {
    for c in &f.children {
        match c {
            Fragment::Text(t) => {
                if let Some(n) = t.node.filter(|&n| want(n)) {
                    match out.iter_mut().rev().find(|(m, _)| *m == n) {
                        Some((_, v)) => v.push(t),
                        None => out.push((n, vec![t])),
                    }
                }
            }
            Fragment::Box(b) => collect(b, want, out),
            Fragment::Marker(_) => {}
        }
    }
}

/// The fragments of text node `node`, in text order.
pub(crate) fn pieces<'a>(root: &'a BoxFragment, doc: &Document, node: NodeId) -> Vec<Piece<'a>> {
    let mut out = Vec::new();
    collect(root, &|n| n == node, &mut out);
    out.pop().map_or_else(Vec::new, |(_, v)| align(v, &doc.text_content(node)))
}

/// The smallest box that holds everything in `scope`: its own block box,
/// or the whole page.
fn scope_box(root: &BoxFragment, scope: NodeId) -> &BoxFragment {
    find_fragment(root, scope).unwrap_or(root)
}

fn is_text(doc: &Document, n: NodeId) -> bool {
    doc.node(n).as_text().is_some()
}

fn is_br(doc: &Document, n: NodeId) -> bool {
    doc.node(n).as_element().is_some_and(|e| e.local_name == "br")
}

/// Where a caret goes: on text, `x` from the fragment's origin, or on a
/// block (an empty paragraph), a rectangle from its border box's corner.
pub(crate) enum Caret<'a> {
    Text(&'a TextFragment, f32),
    Block(&'a BoxFragment, RectF),
}

impl Caret<'_> {
    /// The caret in layout coordinates, without a width.
    pub fn rect(&self) -> RectF {
        match self {
            Caret::Text(t, x) => RectF::new(t.origin.0 + x, t.origin.1 - t.metrics.ascent, 0.0, t.metrics.ascent + t.metrics.descent),
            Caret::Block(b, r) => RectF::new(b.border_box.x + r.x, b.border_box.y + r.y, 0.0, r.h),
        }
    }

    fn style(&self) -> &ComputedStyle {
        match self {
            Caret::Text(t, _) => &t.style,
            Caret::Block(b, _) => &b.style,
        }
    }
}

/// The caret at boundary point `(node, off)`, if it is rendered.
pub(crate) fn caret<'a>(root: &'a BoxFragment, doc: &Document, node: NodeId, off: usize) -> Option<Caret<'a>> {
    if is_text(doc, node) {
        let ps = pieces(root, doc, node);
        if let Some(p) = ps.iter().rfind(|p| p.at[0] <= off).or(ps.first()) {
            // Past a line break kept in the text: a line of its own.
            if off > p.end() && p.frag.style.white_space.preserves_newlines() {
                let after: Vec<u16> = doc.text_content(node).encode_utf16().skip(p.end()).take(off - p.end()).collect();
                let lines = after.iter().filter(|&&u| u == u16::from(b'\n')).count();
                if lines > 0 {
                    return block_line(root, doc, node, Some(p.top()), lines);
                }
            }
            return Some(Caret::Text(p.frag, p.x(off)));
        }
        let parent = doc.node(node).parent()?;
        let i = doc.children(parent).position(|c| c == node)?;
        return caret(root, doc, parent, i);
    }
    let kids: Vec<NodeId> = doc.children(node).collect();
    let mut breaks = 0;
    let mut i = off.min(kids.len());
    while i > 0 && (is_br(doc, kids[i - 1]) || (is_text(doc, kids[i - 1]) && pieces(root, doc, kids[i - 1]).is_empty())) {
        breaks += usize::from(is_br(doc, kids[i - 1]));
        i -= 1;
    }
    let text_in = |n: NodeId, last: bool| {
        let mut texts = std::iter::once(n).chain(doc.descendants(n)).filter(|&t| is_text(doc, t) && !pieces(root, doc, t).is_empty());
        if last { texts.last() } else { texts.next() }
    };
    let next = kids.get(off).and_then(|&n| text_in(n, false));
    let before = i.checked_sub(1).and_then(|i| text_in(kids[i], true));
    if (breaks > 0 || before.is_none())
        && let Some(t) = next
    {
        return caret(root, doc, t, 0);
    }
    match before {
        Some(t) => {
            let c = caret(root, doc, t, doc.text_content(t).encode_utf16().count())?;
            if breaks == 0 { Some(c) } else { block_line(root, doc, node, Some(c.rect().y), breaks) }
        }
        None => block_line(root, doc, node, None, breaks),
    }
}

/// The caret on a line without text: `lines` lines below the text whose
/// top is `from`, or below the start of the block around `node`.
fn block_line<'a>(root: &'a BoxFragment, doc: &Document, node: NodeId, from: Option<f32>, lines: usize) -> Option<Caret<'a>> {
    let mut n = Some(node);
    let b = loop {
        let m = n?;
        if let Some(b) = find_fragment(root, m).filter(|b| matches!(b.kind, BoxKind::Block | BoxKind::Atomic)) {
            break b;
        }
        n = doc.node(m).parent();
    };
    let s = &b.style;
    let height = s.font_size * 1.17;
    let line = match s.line_height {
        LineHeight::Normal => height,
        LineHeight::Number(k) => k * s.font_size,
        LineHeight::Px(p) => p,
    };
    let w = b.border_box.width;
    let x = s.border_width[3] + s.padding[3].resolve(w);
    let first = s.border_width[0] + s.padding[0].resolve(w) + (line - height) / 2.0;
    #[allow(clippy::cast_precision_loss)]
    let y = from.map_or(first, |t| t - b.border_box.y) + line * lines as f32;
    Some(Caret::Block(b, RectF::new(x, y, 1.0, height)))
}

/// The boundary point in `scope` nearest to `(x, y)`: on the nearest line,
/// at the nearest character. `shown` moves an element's layout
/// coordinates to where `(x, y)` is measured.
pub(crate) fn nearest(
    root: &BoxFragment,
    doc: &Document,
    scope: NodeId,
    (x, y): (f32, f32),
    shown: &dyn Fn(NodeId) -> (f32, f32),
) -> Option<(NodeId, usize)> {
    let gap = |v: f32, lo: f32, hi: f32| if v < lo { lo - v } else { (v - hi).max(0.0) };
    let inside: std::collections::HashSet<NodeId> = std::iter::once(scope).chain(doc.descendants(scope)).collect();
    let area = scope_box(root, scope);
    let mut texts = Vec::new();
    collect(area, &|n| inside.contains(&n), &mut texts);
    let mut best: Option<((f32, f32), (NodeId, usize))> = None;
    let mut offer = |d: (f32, f32), at: (NodeId, usize)| {
        if best.is_none_or(|(b, _)| d.0 < b.0 - 0.01 || (d.0 <= b.0 + 0.01 && d.1 < b.1)) {
            best = Some((d, at));
        }
    };
    let mut full = std::collections::HashSet::new();
    for (n, frags) in texts {
        let (dx, dy) = doc.node(n).parent().map_or((0.0, 0.0), shown);
        for p in align(frags, &doc.text_content(n)) {
            let (left, top) = (p.frag.origin.0 + dx, p.top() + dy);
            offer((gap(y, top, top + p.height()), gap(x, left, left + p.frag.run.width)), (n, p.nearest(x - left)));
        }
        let mut a = Some(n);
        while let Some(m) = a.filter(|&m| full.insert(m)) {
            a = doc.node(m).parent();
        }
    }
    // Lines without text: empty blocks.
    let mut empty = |f: &BoxFragment| {
        if let Some(n) = f.node
            && f.kind == BoxKind::Block
            && f.border_box.height > 0.0
            && inside.contains(&n)
            && !full.contains(&n)
            && !doc.children(n).any(|c| doc.node(c).as_element().is_some_and(|e| e.local_name != "br"))
        {
            let (dx, dy) = shown(n);
            // A box's own scrolling moves what is in it: not the box.
            let b = f.border_box;
            offer((gap(y, b.y + dy, b.bottom() + dy), gap(x, b.x + dx, b.right() + dx)), (n, 0));
        }
    };
    fn boxes(f: &BoxFragment, each: &mut dyn FnMut(&BoxFragment)) {
        each(f);
        for c in &f.children {
            if let Fragment::Box(b) = c {
                boxes(b, each);
            }
        }
    }
    boxes(area, &mut empty);
    best.map(|(_, at)| at)
}

impl Page {
    /// The focused `contenteditable` element, if any. Editing is the
    /// scripts' side's: a page without scripts has none.
    pub(crate) fn editing_host(&self) -> Option<NodeId> {
        self.script.as_ref()?;
        self.document.interaction.focus.filter(|&n| self.is_editing_host(n))
    }

    /// The focused editor and its selection: what is drawn of it.
    pub(crate) fn rich_selection(&self) -> Option<(NodeId, chrominos_dom::DomSelection)> {
        self.editing_host().zip(self.document.interaction.selection)
    }

    fn is_editing_host(&self, n: NodeId) -> bool {
        let value = self.document.node(n).as_element().and_then(|e| e.attr("contenteditable"));
        value.is_some_and(|v| v.is_empty() || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("plaintext-only"))
    }

    /// Whether `node` can be edited: the nearest `contenteditable` around
    /// it says so.
    pub(crate) fn is_editable_node(&self, node: NodeId) -> bool {
        let mut n = Some(node).filter(|_| self.script.is_some());
        while let Some(m) = n {
            if self.document.node(m).as_element().is_some_and(|e| e.attr("contenteditable").is_some()) {
                return self.is_editing_host(m);
            }
            n = self.document.node(m).parent();
        }
        false
    }

    /// Whether keys go to a rich-text editor (here or in the focused frame).
    #[must_use]
    pub fn in_rich_text(&self) -> bool {
        self.frame_in_rich_text().unwrap_or_else(|| self.focus.is_none() && self.editing_host().is_some())
    }

    /// A key for the focused editor: `keydown`, the edit (unless it was
    /// cancelled) and `keyup`.
    pub(crate) fn edit_rich(&mut self, key: EditKey, shift: bool) -> PageAction {
        if let EditKey::Paste(text) = key {
            return self.script_input(UserInput::Paste(text)).action.unwrap_or(PageAction::Repaint);
        }
        let mut k = dom_key(&key);
        k.shift |= shift;
        if let EditKey::Text(t) = &key {
            k.text = Some(t.clone());
        }
        let action = self.script_input(UserInput::KeyDown(k.clone())).action;
        if let Some(PageAction::Navigate(_) | PageAction::Post { .. }) = action {
            return action.unwrap_or(PageAction::Repaint);
        }
        let up = self.script_input(UserInput::KeyUp(k)).action;
        action.or(up).unwrap_or(PageAction::Repaint)
    }

    /// The editor's selection in document order, as positions of its nodes
    /// (`order`): a node, and an offset in it if it is text.
    fn rich_range(&self, order: &[NodeId]) -> Option<[(usize, usize); 2]> {
        let doc = &self.document;
        let s = doc.interaction.selection?;
        let place = |(n, off): (NodeId, usize)| {
            let i = order.iter().position(|&m| m == n)?;
            if is_text(doc, n) {
                return Some((i, off));
            }
            Some(match doc.children(n).nth(off) {
                Some(c) => (order.iter().position(|&m| m == c)?, 0),
                None => (i + 1 + doc.descendants(n).count(), 0),
            })
        };
        let (a, b) = (place(s.anchor)?, place(s.focus)?);
        Some(if a <= b { [a, b] } else { [b, a] })
    }

    /// The selected text of the focused editor.
    pub(crate) fn rich_selected_text(&self) -> Option<String> {
        let host = self.editing_host()?;
        let doc = &self.document;
        let order: Vec<NodeId> = std::iter::once(host).chain(doc.descendants(host)).collect();
        let [lo, hi] = self.rich_range(&order)?;
        let mut out = String::new();
        for (i, &n) in order.iter().enumerate().take(hi.0 + 1).skip(lo.0) {
            if let Some(e) = doc.node(n).as_element() {
                let gap = match e.local_name.as_str() {
                    "p" => 2,
                    "div" | "li" | "ul" | "ol" | "pre" | "blockquote" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => 1,
                    _ => 0,
                };
                if e.local_name == "br" && (i, 0) < hi {
                    out.push('\n');
                } else if gap > 0 && !out.is_empty() {
                    let have = out.chars().rev().take_while(|&c| c == '\n').count();
                    out.extend(std::iter::repeat_n('\n', gap - have.min(gap)));
                }
            } else if is_text(doc, n) {
                let units: Vec<u16> = doc.text_content(n).encode_utf16().collect();
                let a = if i == lo.0 { lo.1.min(units.len()) } else { 0 };
                let b = if i == hi.0 { hi.1.min(units.len()) } else { units.len() };
                out.push_str(&String::from_utf16_lossy(&units[a..b.max(a)]).replace('\u{a0}', " "));
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// The focused editor's caret, or its selected text's highlight.
    pub(crate) fn rich_marks(&self, marks: &mut TextMarks) {
        let Some(host) = self.editing_host().filter(|_| self.focus.is_none()) else { return };
        let (Some(root), Some(s)) = (self.layout.root.as_ref(), self.document.interaction.selection) else { return };
        let doc = &self.document;
        let mut around = Some(s.focus.0);
        while around.is_some_and(|n| n != host) {
            around = around.and_then(|n| doc.node(n).parent());
        }
        if around.is_none() {
            return;
        }
        if s.anchor == s.focus {
            let Some(c) = caret(root, doc, s.focus.0, s.focus.1) else { return };
            let k = c.style().color;
            let color = Color { r: k.r, g: k.g, b: k.b, a: k.a };
            match c {
                Caret::Text(t, x) => {
                    // A whole pixel, however the text is placed.
                    let x = (t.origin.0 + x).floor() - t.origin.0;
                    marks.entry(TextMarks::key(&t.run, t.origin)).or_default().push((x, x + 1.0, color));
                }
                Caret::Block(b, r) => {
                    if let Some(n) = b.node {
                        marks.set_box((n, r, color));
                    }
                }
            }
            return;
        }
        let order: Vec<NodeId> = std::iter::once(host).chain(doc.descendants(host)).collect();
        let Some([lo, hi]) = self.rich_range(&order) else { return };
        for (i, &n) in order.iter().enumerate().take(hi.0 + 1).skip(lo.0) {
            if !is_text(doc, n) {
                continue;
            }
            let from = if i == lo.0 { lo.1 } else { 0 };
            let to = if i == hi.0 { hi.1 } else { usize::MAX };
            for p in pieces(root, doc, n) {
                if from <= p.end() && to > p.at[0] {
                    let span = (p.x(from.max(p.at[0])), p.x(to), crate::selection::HIGHLIGHT);
                    if span.1 > span.0 {
                        marks.entry(TextMarks::key(&p.frag.run, p.frag.origin)).or_default().push(span);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{EditKey, Page, Viewport};
    use chrominos_gfx::DisplayItem;
    use url::Url;

    /// A page with an editor `#e`, and what its title says: the editor's
    /// HTML, `|` at the caret (or `[` and `]` around the selection).
    fn page(style: &str, html: &str) -> Page {
        let html = format!(
            "<!DOCTYPE html><body style='margin:0;font:20px/30px monospace'><style>p{{margin:0}}</style>\
             <div id=e contenteditable style='outline:0;{style}'>{html}</div><script>\
             const e = document.getElementById('e'), log = [];\
             for (const t of ['keydown', 'keypress', 'beforeinput', 'input', 'keyup', 'paste'])\
               e.addEventListener(t, (v) => log.push(t + (v.inputType ? ':' + v.inputType + ':' + v.data : v.key ? ':' + v.key : '')));\
             </script>"
        );
        Page::from_html(&html, Some(Url::parse("https://edit.test/").unwrap()), Viewport::new(800, 600))
    }

    fn eval(p: &mut Page, js: &str) -> String {
        // A listener on the page answers through an attribute.
        let _ = p.script_input(chrominos_js::UserInput::DevTools(
            serde_json::json!({"id": 1, "method": "Runtime.evaluate", "params": {"expression": format!("document.body.setAttribute('data-r', {js})")}}).to_string(),
        ));
        let body = p.document().body().unwrap();
        p.document().node(body).as_element().unwrap().attr("data-r").unwrap_or_default().to_owned()
    }

    fn shown(p: &mut Page) -> String {
        eval(
            p,
            "(() => { const s = getSelection(), put = (n, o, m) => { if (n.nodeType === 3) return [n, o, m]; const c = n.childNodes[o]; return [n, o, m]; };\
             const c = e.cloneNode(true); const path = (n) => { const r = []; for (; n !== e; n = n.parentNode) r.unshift([...n.parentNode.childNodes].indexOf(n)); return r; };\
             const at = (n) => path(n).reduce((m, i) => m.childNodes[i], c);\
             const pts = s.isCollapsed ? [[at(s.focusNode), s.focusOffset, '|']] : [[at(s.anchorNode), s.anchorOffset, '['], [at(s.focusNode), s.focusOffset, ']']];\
             pts.sort((a, b) => (a[0] === b[0] ? b[1] - a[1] : a[0].compareDocumentPosition(b[0]) & 4 ? 1 : -1));\
             for (const [n, o, m] of pts) if (n.nodeType === 3) n.data = n.data.slice(0, o) + m + n.data.slice(o); else n.insertBefore(document.createTextNode(m), n.childNodes[o] || null);\
             return c.innerHTML; })()",
        )
    }

    fn keys(p: &mut Page, keys: &[EditKey]) {
        for k in keys {
            p.edit(k.clone());
        }
    }

    fn text(s: &str) -> Vec<EditKey> {
        s.chars().map(|c| EditKey::Text(c.to_string())).collect()
    }

    #[test]
    fn typing_goes_into_an_editor() {
        let mut p = page("", "<p><br></p>");
        assert_eq!(p.focused_control(), None);
        p.click(5.0, 10.0);
        assert!(p.focused_control().is_some() && p.in_rich_text());
        assert_eq!(shown(&mut p), "<p>|<br></p>");
        keys(&mut p, &text("hi"));
        assert_eq!(shown(&mut p), "<p>hi|</p>");
        assert_eq!(
            eval(&mut p, "log.slice(0, 5).join(' ')"),
            "keydown:h keypress:h beforeinput:insertText:h input:insertText:h keyup:h"
        );
        keys(&mut p, &text(" you"));
        assert_eq!(shown(&mut p), "<p>hi you|</p>", "a space between words is an ordinary one");
        keys(&mut p, &[EditKey::Backspace, EditKey::Left, EditKey::Text("!".into())]);
        assert_eq!(shown(&mut p), "<p>hi y!|o</p>");
        keys(&mut p, &[EditKey::Home, EditKey::Delete, EditKey::End, EditKey::Enter]);
        assert_eq!(shown(&mut p), "<p>i y!o</p><p>|<br></p>");
        keys(&mut p, &text("ab"));
        keys(&mut p, &[EditKey::Up, EditKey::Text("^".into()), EditKey::Down, EditKey::Home, EditKey::Backspace]);
        assert_eq!(shown(&mut p), "<p>i ^y!o|ab</p>");
        keys(&mut p, &vec![EditKey::Backspace; 6]);
        assert_eq!(shown(&mut p), "<p>|ab</p>");
        p.edit_extending(EditKey::Right);
        assert_eq!(shown(&mut p), "<p>[a]b</p>");
        assert_eq!(p.selected_text().as_deref(), Some("a"));
        p.edit_extending(EditKey::Enter);
        assert_eq!(shown(&mut p), "<p><br>|b</p>");
    }

    #[test]
    fn a_cancelled_key_or_edit_changes_nothing() {
        let mut p = page("", "<p>x</p>");
        p.click(5.0, 10.0);
        eval(&mut p, "(e.addEventListener('keydown', (v) => v.key === 'a' && v.preventDefault()), e.addEventListener('beforeinput', (v) => v.data === 'b' && v.preventDefault()), 1)");
        keys(&mut p, &text("abc"));
        assert!(eval(&mut p, "e.textContent").replace('c', "") == "x");
        assert_eq!(eval(&mut p, "e.textContent.length + ''"), "2");
    }

    /// An editor that makes each edit itself: it cancels `beforeinput` and
    /// changes what `getTargetRanges()` says, through setters of its own
    /// that call the built-in ones (as claude.ai's does).
    #[test]
    fn an_editor_may_make_the_edits_itself() {
        let mut p = page("", "<p>ab</p>");
        p.click(300.0, 10.0);
        eval(
            &mut p,
            "(() => { const own = { get() { return this.data; }, set(v) { this.replaceData(0, this.length, v); } };\
             e.addEventListener('beforeinput', (v) => { v.preventDefault(); const [r] = v.getTargetRanges(), t = r.startContainer;\
             log.push(r.startOffset + '-' + r.endOffset); for (const k of ['nodeValue', 'textContent']) Object.defineProperty(t, k, own);\
             const at = r.startOffset + (v.data || '').length; t.nodeValue = t.data.slice(0, r.startOffset) + (v.data || '') + t.data.slice(r.endOffset);\
             getSelection().collapse(t, at); }); log.length = 0; return 1; })()",
        );
        keys(&mut p, &text("cd"));
        keys(&mut p, &[EditKey::Left, EditKey::Backspace, EditKey::Delete]);
        p.edit_extending(EditKey::Home);
        keys(&mut p, &text("x"));
        assert_eq!(shown(&mut p), "<p>x|</p>");
        assert_eq!(eval(&mut p, "log.filter((l) => /^\\d+-/.test(l)).join(' ')"), "2-2 3-3 2-3 2-3 0-2");
    }

    /// The codes old pages and editors read, as Chrome gives them.
    #[test]
    fn keys_have_chromes_codes() {
        let mut p = page("", "<p>x</p>");
        p.click(5.0, 10.0);
        eval(&mut p, "(log.length = 0, ['keydown', 'keypress'].forEach((t) => e.addEventListener(t, (v) => log.push(v.keyCode + '/' + v.charCode))), 1)");
        keys(&mut p, &text("a.'("));
        assert_eq!(eval(&mut p, "log.filter((l) => /\\/\\d/.test(l) && !/key/.test(l)).join(' ')"), "65/0 97/97 190/0 46/46 222/0 39/39 57/0 40/40");
        assert!(eval(&mut p, "e.textContent").contains("a.'("));
    }

    #[test]
    fn pasting_selecting_and_cutting() {
        let mut p = page("", "<p>one two</p>");
        p.set_click_count(2);
        p.click(12.0 * 5.5, 10.0);
        p.edit(EditKey::End);
        p.edit(EditKey::Paste(" a\nb".into()));
        assert_eq!(shown(&mut p), "<p>one two a</p><p>b|</p>");
        p.select_all();
        assert_eq!(p.selected_text().as_deref(), Some("one two a\n\nb"));
        p.edit(EditKey::Delete);
        assert_eq!(shown(&mut p), "<p>|<br></p>");
        // A drag selects.
        keys(&mut p, &text("hello"));
        p.pointer_down(1.0, 10.0);
        p.pointer_move(12.0 * 3.0 + 1.0, 10.0, 1);
        p.pointer_up(12.0 * 3.0 + 1.0, 10.0);
        assert_eq!(p.selected_text().as_deref(), Some("hel"));
        assert!(p.display_list().items.iter().any(|i| matches!(i, DisplayItem::FillRect { color, .. } if *color == crate::selection::HIGHLIGHT)));
    }

    /// The caret is drawn where the next letter goes, in an empty
    /// paragraph too, and only while the editor has the focus.
    #[test]
    fn the_caret_is_drawn() {
        let caret = |p: &Page| {
            p.display_list().items.iter().find_map(|i| match i {
                DisplayItem::FillRect { rect, .. } if (rect.w - 1.0).abs() < 0.01 => Some((rect.x, rect.y)),
                _ => None,
            })
        };
        let mut p = page("padding:10px", "<p><br></p>");
        assert_eq!(caret(&p), None);
        p.click(50.0, 25.0);
        let (x, y) = caret(&p).expect("in the empty paragraph");
        assert!((x - 10.0).abs() < 0.01 && y > 10.0 && y < 25.0, "{x} {y}");
        keys(&mut p, &text("abc"));
        let (x, _) = caret(&p).expect("after the text");
        assert!(x > 40.0 && x < 50.0, "{x}");
        p.click(400.0, 500.0);
        assert_eq!(caret(&p), None);
    }

    #[test]
    fn ranges_have_rectangles() {
        let mut p = page("width:140px", "<p>aaaa bbbb cccc</p>");
        let rects = eval(
            &mut p,
            "(() => { const t = e.firstChild.firstChild, r = document.createRange(); r.setStart(t, 1); r.setEnd(t, 12);\
             return [...r.getClientRects()].map((b) => [b.x, b.width].map(Math.round) + '@' + Math.floor(b.y / 30)).join(' ') + ' ' + r.toString(); })()",
        );
        assert!(rects.starts_with("12,") && rects.contains("@1") && rects.ends_with("aaa bbbb cc"), "{rects}");
    }
}
