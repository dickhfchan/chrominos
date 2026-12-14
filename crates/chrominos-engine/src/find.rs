//! Find in page (Chrome's `TextFinder`, ADR-0045): matches of a query in
//! the text as laid out, case-insensitively; every match is marked yellow
//! and the active one orange, painted under the text; the active one is
//! scrolled into view.

use crate::{Page, PageAction};
use chrominos_gfx::{Color, RectF};
use chrominos_layout::{BoxFragment, BoxKind, Fragment, TextFragment};
use chrominos_paint::TextMarks;

/// Chrome's text-match marker colours: every match, the active one.
const MATCH: Color = Color::rgba(0xff, 0xff, 0x00, 0xff);
const ACTIVE: Color = Color::rgba(0xff, 0x96, 0x32, 0xff);

/// Where a search stands: the active match (from 1; 0 with none) and how
/// many there are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindResult {
    /// The active match, counting from 1; 0 when there are none.
    pub active: usize,
    /// How many matches there are.
    pub total: usize,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct FindState {
    query: String,
    /// The active match, from 0.
    active: usize,
    pub result: FindResult,
}

/// One match: the text fragments it covers, each with the part (start
/// and end x, relative to the fragment's origin) it covers.
struct Match<'a> {
    parts: Vec<(&'a TextFragment, f32, f32)>,
}

impl Match<'_> {
    /// The match's box in document coordinates.
    fn rect(&self) -> RectF {
        let mut r: Option<RectF> = None;
        for (t, x0, x1) in &self.parts {
            let p = RectF::new(t.origin.0 + x0, t.origin.1 - t.metrics.ascent, x1 - x0, t.metrics.ascent + t.metrics.descent);
            r = Some(match r {
                None => p,
                Some(q) => {
                    let (l, tp) = (q.x.min(p.x), q.y.min(p.y));
                    RectF::new(l, tp, (q.x + q.w).max(p.x + p.w) - l, (q.y + q.h).max(p.y + p.h) - tp)
                }
            });
        }
        r.unwrap_or(RectF::new(0.0, 0.0, 0.0, 0.0))
    }
}

/// A character of the page's text as find and selection see it: folded
/// for matching, as written, and where it came from (`None` for a
/// separator added between pieces).
pub(crate) struct Ch<'a> {
    pub folded: char,
    /// The character; for separators `' '` (a gap on a line), `'\n'` (a
    /// block's edge), [`PARA`] (the extra line after a paragraph) or
    /// [`OBJECT`] (a form control or image).
    pub ch: char,
    pub from: Option<(&'a TextFragment, usize)>,
    /// Inside a form control (its value: not part of a page selection's
    /// text, as in Chrome).
    pub in_control: bool,
}

/// The extra line break after a `<p>` in selected text (Blink's
/// `ShouldEmitExtraNewlineForNode`).
pub(crate) const PARA: char = '\u{2029}';
/// A form control or replaced element in the text.
pub(crate) const OBJECT: char = '\u{fffc}';

/// Folds a character for case-insensitive matching (whitespace to a
/// space).
fn fold(c: char) -> char {
    if c.is_whitespace() || c == '\u{a0}' {
        return ' ';
    }
    c.to_lowercase().next().unwrap_or(c)
}

/// The page's visible text in layout order. Layout keeps words as
/// fragments without the spaces between them: a gap before a fragment on
/// the same line, or a later line of the same block (a wrap), is a space;
/// a block boundary is a line break, which a query does not match across,
/// as in Chrome.
pub(crate) fn flatten<'a>(root: &'a BoxFragment, doc: &chrominos_dom::Document) -> Vec<Ch<'a>> {
    /// The previous fragment's baseline and end x.
    type Last = Option<(f32, f32)>;
    fn sep<'a>(c: char) -> Ch<'a> {
        Ch { folded: if c == ' ' { ' ' } else { '\n' }, ch: c, from: None, in_control: false }
    }
    fn walk<'a>(b: &'a BoxFragment, doc: &chrominos_dom::Document, out: &mut Vec<Ch<'a>>, last_baseline: &mut Last, in_control: bool) {
        let block = !matches!(b.kind, BoxKind::InlineBox { .. });
        let object = !in_control && (b.control.is_some() || b.replaced_content.is_some());
        let in_control = in_control || b.control.is_some();
        if block {
            out.push(sep('\n'));
            *last_baseline = None;
        }
        if object {
            out.push(Ch { folded: OBJECT, ch: OBJECT, from: None, in_control: false });
        }
        for c in &b.children {
            match c {
                Fragment::Text(t) => {
                    if t.style.visibility != chrominos_css::properties::Visibility::Visible {
                        continue;
                    }
                    if let Some((y, end)) = *last_baseline
                        && ((y - t.origin.1).abs() > 0.5 || t.origin.0 > end + 0.5)
                        && out.last().is_some_and(|c| c.folded != ' ' && c.folded != '\n')
                        && !t.text.starts_with(char::is_whitespace)
                    {
                        out.push(Ch { in_control, ..sep(' ') });
                    }
                    *last_baseline = Some((t.origin.1, t.origin.0 + t.run.width));
                    out.extend(t.text.chars().enumerate().map(|(i, c)| Ch { folded: fold(c), ch: c, from: Some((t, i)), in_control }));
                }
                Fragment::Box(cb) => walk(cb, doc, out, last_baseline, in_control),
                Fragment::Marker(_) => {}
            }
        }
        if block {
            out.push(sep('\n'));
            let para = b.node.is_some_and(|n| doc.node(n).as_element().is_some_and(|e| e.local_name == "p")) && b.border_box.height > 0.0;
            if para && !in_control {
                out.push(sep(PARA));
            }
            *last_baseline = None;
        }
    }
    let mut out = Vec::new();
    walk(root, doc, &mut out, &mut None, false);
    out
}

/// x of character boundary `i` of `t`, relative to its origin: where the
/// glyphs of the characters from `i` on begin.
pub(crate) fn char_x(t: &TextFragment, i: usize) -> f32 {
    let byte = t.text.char_indices().nth(i).map_or(t.text.len(), |(b, _)| b);
    t.run.glyphs.iter().find(|g| g.cluster as usize >= byte).map_or(t.run.width, |g| g.x)
}

/// The query as matched: folded, runs of spaces as one, trimmed.
fn fold_query(q: &str) -> Vec<char> {
    let mut out: Vec<char> = Vec::new();
    for c in q.trim().chars().map(fold) {
        if c == ' ' && out.last() == Some(&' ') {
            continue;
        }
        out.push(c);
    }
    out
}

/// Every match of `query` in the text under `root`, in layout order.
fn matches<'a>(root: &'a BoxFragment, doc: &chrominos_dom::Document, query: &str) -> Vec<Match<'a>> {
    let q = fold_query(query);
    if q.is_empty() {
        return Vec::new();
    }
    let text = flatten(root, doc);
    let mut out = Vec::new();
    let mut i = 0;
    while i + q.len() <= text.len() {
        if text[i..i + q.len()].iter().zip(&q).all(|(c, q)| c.folded == *q) {
            let mut parts: Vec<(&TextFragment, usize, usize)> = Vec::new();
            for c in &text[i..i + q.len()] {
                let Some((t, ci)) = c.from else { continue };
                match parts.last_mut() {
                    Some((pt, _, end)) if std::ptr::eq(*pt, t) && *end == ci => *end = ci + 1,
                    _ => parts.push((t, ci, ci + 1)),
                }
            }
            let mut parts: Vec<(&TextFragment, f32, f32)> = parts.into_iter().map(|(t, a, b)| (t, char_x(t, a), char_x(t, b))).collect();
            // The space between two words on one line is part of the
            // match: the first word's mark runs to the second.
            for k in 1..parts.len() {
                let (next, nx0) = (parts[k].0, parts[k].1);
                let prev = &mut parts[k - 1];
                if (prev.0.origin.1 - next.origin.1).abs() < 0.5 {
                    let gap_end = next.origin.0 + nx0 - prev.0.origin.0;
                    if gap_end > prev.2 {
                        prev.2 = gap_end;
                    }
                }
            }
            out.push(Match { parts });
            i += q.len();
        } else {
            i += 1;
        }
    }
    out
}

impl Page {
    /// Finds `query` in the page (⌘F): `step` 0 starts or refreshes the
    /// search (from the first match at or below the top of the viewport,
    /// as Chrome starts from what is shown), 1 goes to the next match, -1
    /// to the previous, wrapping. The active match is scrolled into view.
    pub fn find(&mut self, query: &str, step: i32) -> PageAction {
        let Some(root) = self.layout.root.as_ref() else { return PageAction::Ignored };
        let found = matches(root, &self.document, query);
        let total = found.len();
        let same = self.find.as_ref().is_some_and(|f| f.query == query);
        let top = self.viewport_scroll.1;
        let active = if total == 0 {
            0
        } else if same && step != 0 {
            let cur = self.find.as_ref().map_or(0, |f| f.active.min(total - 1));
            #[allow(clippy::cast_possible_wrap, clippy::cast_sign_loss)]
            let next = (cur as i64 + i64::from(step)).rem_euclid(total as i64) as usize;
            next
        } else if same {
            self.find.as_ref().map_or(0, |f| f.active.min(total - 1))
        } else {
            found.iter().position(|m| m.rect().y + m.rect().h > top).unwrap_or(0)
        };
        if let Some(m) = found.get(active) {
            let r = m.rect();
            #[allow(clippy::cast_precision_loss)]
            let vh = self.viewport.height as f32;
            if r.y < top || r.y + r.h > top + vh {
                // Centred, as Chrome scrolls a match into view.
                self.scroll_request = Some((r.y + r.h / 2.0 - vh / 2.0).max(0.0));
            }
        }
        let result = FindResult { active: if total == 0 { 0 } else { active + 1 }, total };
        self.find = Some(FindState { query: query.to_owned(), active, result });
        self.repaint();
        PageAction::Repaint
    }

    /// Ends find in page: the marks go.
    pub fn stop_finding(&mut self) -> PageAction {
        if self.find.take().is_none() {
            return PageAction::Ignored;
        }
        self.repaint();
        PageAction::Repaint
    }

    /// Where find in page stands, while it is open.
    #[must_use]
    pub fn find_result(&self) -> Option<FindResult> {
        self.find.as_ref().map(|f| f.result)
    }

    /// The marks to paint for the open search, against the layout now
    /// (the count follows the page as it changes).
    pub(crate) fn find_marks(&mut self) -> TextMarks {
        let mut marks = TextMarks::default();
        let Some(state) = self.find.as_mut() else { return marks };
        let Some(root) = self.layout.root.as_ref() else { return marks };
        let found = matches(root, &self.document, &state.query);
        let total = found.len();
        state.active = state.active.min(total.saturating_sub(1));
        state.result = FindResult { active: if total == 0 { 0 } else { state.active + 1 }, total };
        for (i, m) in found.iter().enumerate() {
            let color = if i == state.active { ACTIVE } else { MATCH };
            for (t, x0, x1) in &m.parts {
                marks.entry(TextMarks::key(&t.run, t.origin)).or_default().push((*x0, *x1, color));
            }
        }
        marks
    }
}

#[cfg(test)]
mod tests {
    use crate::{Page, Viewport};
    use url::Url;

    fn page(html: &str) -> Page {
        Page::from_html(html, Some(Url::parse("https://find.test/").unwrap()), Viewport::new(600, 200))
    }

    /// Case-insensitive; across inline elements and line wraps, not across
    /// blocks; Next and Previous wrap around.
    #[test]
    fn finds_as_chrome_finds() {
        let mut p = page("<!doctype html><body style='font:16px sans-serif;width:120px'><p>Fox and <b>fo</b>x.</p><p>FOX</p><p>the end</p><p>of it</p></body>");
        p.find("fox", 0);
        assert_eq!(p.find_result().map(|r| (r.active, r.total)), Some((1, 3)));
        p.find("fox", 1);
        assert_eq!(p.find_result().unwrap().active, 2);
        p.find("fox", 1);
        p.find("fox", 1);
        assert_eq!(p.find_result().unwrap().active, 1, "wraps to the first");
        p.find("fox", -1);
        assert_eq!(p.find_result().unwrap().active, 3, "and back to the last");
        p.find("end of", 0);
        assert_eq!(p.find_result().unwrap().total, 0, "not across paragraphs");
        p.find("  THE   end ", 0);
        assert_eq!(p.find_result().unwrap().total, 1);
        p.find("zebra", 0);
        assert_eq!(p.find_result().map(|r| (r.active, r.total)), Some((0, 0)));
        p.stop_finding();
        assert_eq!(p.find_result(), None);
    }

    /// The marks are painted under the text: a yellow and an orange
    /// rectangle before the glyphs.
    #[test]
    fn matches_are_marked_under_the_text() {
        use chrominos_gfx::DisplayItem;
        let mut p = page("<!doctype html><p style='font:16px sans-serif'>ab ab</p>");
        p.find("ab", 0);
        let list = p.shared_display_list();
        let fills: Vec<_> = list.items.iter().filter_map(|i| match i {
            DisplayItem::FillRect { color, .. } if *color == super::MATCH || *color == super::ACTIVE => Some(*color),
            _ => None,
        }).collect();
        assert_eq!(fills, [super::ACTIVE, super::MATCH]);
        let first_glyphs = list.items.iter().position(|i| matches!(i, DisplayItem::Glyphs { .. })).unwrap();
        let first_mark = list.items.iter().position(|i| matches!(i, DisplayItem::FillRect { color, .. } if *color == super::ACTIVE)).unwrap();
        assert!(first_mark < first_glyphs);
    }

    /// A match below the viewport is scrolled to the middle of it.
    #[test]
    fn the_active_match_is_scrolled_into_view() {
        let mut p = page("<!doctype html><body style='margin:0;font:16px sans-serif'><div style='height:1000px'></div><p>needle</p>");
        p.find("needle", 0);
        let y = p.take_scroll_request().expect("scrolled");
        assert!((y - (1000.0 + 8.0 - 100.0)).abs() < 20.0, "{y}");
    }
}
