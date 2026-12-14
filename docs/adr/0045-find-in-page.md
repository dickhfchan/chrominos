# ADR-0045: Find in page

* Status: accepted
* Date: 2026-12-12

## Context
⌘F (menu: Find and edit › Find…) opens Chrome's find bar: a panel over
the top right of the page with the query, "2/7", previous and next, and
close; every match is marked yellow and the active one orange, under the
text, and the active one is scrolled into view. Chrominos had none.

## Decision
* **Search in the engine** (`chrominos-engine/src/find.rs`,
  `Page::find(query, step)`), over the text as laid out, so only what is
  rendered matches (not `display: none`, not `visibility: hidden`):
  * The fragment tree is read in order. Layout keeps words as fragments
    without the spaces between them, so a gap before a fragment on the
    same line, or a later line of the same block (a wrap), reads as a
    space; a block boundary reads as a line break, which a query does not
    match across (Chrome's `FindBuffer` searches block by block).
  * Case-insensitive (lower-casing each character); whitespace in the
    query is trimmed and runs of it match one space; NBSP is a space.
  * `step` 0 starts or updates the search from the first match at or
    below the top of the viewport; 1 and -1 go to the next and previous,
    wrapping.
  * A match outside the viewport is scrolled to its middle, as Chrome
    scrolls (through the page's scroll request, as fragment navigations
    do).
* **Marks painted under the text**: `chrominos-paint` takes `TextMarks`
  (start and end x per text fragment, keyed by its shaped run and origin,
  since cached runs are shared) and draws them from the ascent to the
  descent before the glyphs: Chrome's text-match colours, `#ffff00` and
  `#ff9632` for the active one. Between two words on one line the mark
  covers the space. The marks are recomputed on every repaint, so the
  count follows the page as it changes.
* **The find bar** (`chrominos-ui/src/find.rs`): a 372×48 panel 16 px
  from the page's right edge (DevTools' divider when docked) and 6 px
  below the toolbar, painted over the page with the menu's panel; the
  field, the count ("0/0" when nothing matches), a separator, up and down
  chevrons (greyed with no matches) and ×. ⌘F opens it with the last
  query selected (Chrome's find pasteboard) and searches; typing searches
  as you type; Enter / ⇧Enter and ⌘G / ⇧⌘G go to the next or previous
  match; Esc closes it (from the page too) and clears the marks. A click
  on the page leaves it open, unfocused. It belongs to its tab: switching
  tabs closes it; a new page in the tab is searched again.
* `screenshot-ui --find QUERY [--find-next N]` renders the window with the
  bar open, for checking without driving the window.

## Consequences
* Chrome's own find bar could not be captured as an oracle: it is browser
  UI (headless Chrome has none), and ⌘F sent over CDP does not reach the
  browser's shortcuts. Its size and placement are from Chrome's
  `FindBarView` as remembered and wait for a side-by-side check.
* Gaps: no accent folding (Chrome matches "e" to "é"); no search inside
  frames or form fields' values; matches inside scrolled elements are
  marked but not scrolled to; right-to-left text is measured as
  left-to-right; the bar has no caret movement or selection beyond select
  all; no match ticks on the scrollbar.
