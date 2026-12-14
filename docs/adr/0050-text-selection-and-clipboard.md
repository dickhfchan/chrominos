# ADR-0050: Text selection, Cut, Copy and Paste

* Status: accepted
* Date: 2026-12-12

## Context
In Chrome you select a page's text by dragging over it. A double click
selects a word, a triple click a paragraph, ⌘A everything. The
selection is painted under the text in the system's selection colour
(#b3d7ff with the Mac's default accent). ⌘C copies it and ⋮ › Find and
edit › Cut / Copy / Paste do the same. A text field has its own
selection: Shift-arrows extend it, typing replaces it, Cut deletes it.

Chrominos had none of this:
* only the address bar had a (select-all) selection;
* ⌘V pasted into a focused field;
* the menu's Cut / Copy / Paste were greyed out.

## Decision
* **Page selection.** It is a range of the page's text as laid out,
  read with find in page's flattening (`find::flatten`, ADR-0045). That
  flattening now also gives:
  * each character as written;
  * separators for block edges, the extra line after a `<p>`, and form
    controls and replaced elements;
  * whether a character is inside a form control.

  Positions are indices into that text. `selection.rs`:
  * A press that is not in a text field (or on a link, unless it is a
    double click) starts a selection at the nearest character boundary
    on the nearest line.
  * A drag with the button down moves its end.
  * A click without a drag clears it.
  * Click counts come from the shell (`Page::set_click_count`; within
    0.5 s and 4 px is the next click). 2 selects the word, 3 the
    paragraph (up to block edges).
  * ⌘A selects everything.
* **Highlight.** Selected characters are painted as text marks under
  the glyphs (`TextMarks`, as find's), in #b3d7ff. The space between two
  selected words on a line is filled in. Marks are snapped to whole
  pixels so neighbouring words' marks meet.
* **Copied text** is Chrome's `Selection.toString()`, measured on the
  same page:
  * one line break at a block edge, only after content on the line;
  * an extra one after a paragraph;
  * form controls' values left out, but their lines still count;
  * no leading or trailing line breaks;
  * no-break spaces copied as spaces.
* **Field selection.** `Page.field_anchor` is an anchor in the focused
  field's value:
  * set by ⌘A and by `Page::edit_extending` (Shift with arrows, Home,
    End);
  * typing, Backspace and Delete replace or delete the selected range;
  * a plain arrow collapses it to the range's edge;
  * painted under the field's text without a caret, as Chrome does.

  A password field's selection is never copied.
* **Shell.** ⌘C / ⌘X / ⌘V / ⌘A and the menu's Cut / Copy / Paste act on
  the address bar or the find bar when focused, else on the page. The
  page answers through its thread (`PageHandle::call`). Cut deletes only
  in a field. Nothing selected copies nothing.
* **DevTools.** `Input.dispatchMouseEvent` (pressed, moved, released,
  with `clickCount`) drives selection as Chrome's automation does.

## Consequences
* Selection is by laid-out text, so it does not survive a relayout that
  changes the text. A DOM `Range` is future work.
* Not yet done:
  * `window.getSelection()` / `selectionchange` for scripts;
  * Shift-click to extend;
  * dragging out of the window to auto-scroll;
  * selection inside iframes;
  * mouse selection inside fields (drag, double click);
  * rich (HTML) clipboard data;
  * `copy` / `cut` / `paste` events;
  * the inactive-window selection colour (#dcdcdc).
* Hidden (`visibility`) text is not selectable, as in Chrome.
