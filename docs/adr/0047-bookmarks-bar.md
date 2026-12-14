# ADR-0047: The bookmarks bar

* Status: accepted
* Date: 2026-12-12

## Context
Chrome's bookmarks bar is a 35 px strip under the toolbar. It holds:
* the apps shortcut, then a separator;
* the Bookmarks bar folder's items as buttons (a favicon or a folder
  icon, then the title);
* "All Bookmarks" at the right, after its own separator.

What does not fit goes behind a » button. Clicking a folder opens a
drop-down of what it holds. ⇧⌘B (menu › Bookmarks and lists › Show
bookmarks bar) shows the bar on every page and saves that in the
profile's `Preferences` as `bookmark_bar.show_on_all_tabs`. Even with that
setting off, the New Tab page shows the bar whenever there are bookmarks.

Chrominos treated the browser UI above the page as a constant
(`BrowserUi::top_height()`, 86 px). The page's viewport, mouse
coordinates, wheel routing, frame composition, the find bar and docked
DevTools all assumed it.

## Decision
* **The page's top is a property of the window state.**
  * `BrowserUi::top_height()` stays the tab strip plus the toolbar.
  * `BrowserUi::content_top()` adds `BAR_HEIGHT` (35) while the bar is
    shown.
  * Everything that places or addresses the page uses `content_top()`:
    `wanted_viewport`, `to_page`, `page_point`, hover, the wheel, clicks,
    `DevToolsPane::rect` and `content` (which now take `top`),
    `FindLayout::new`, `frame::Commit` (a `top` field) and
    `Retained::compose`.
  * The frame caches' key gains `top`, so showing or hiding the bar
    redraws the whole frame rather than damaging part of it.
  * `refresh` recomputes the bar before it compares the wanted viewport,
    so the page is resized, and laid out again, the moment the bar comes
    or goes. Chrome does the same.
* **The bar** (`ui/src/bookmark_bar.rs`) is laid out from Chrome's own
  window. The capture is a scratch-profile Chrome at 1000 px with the same
  `Bookmarks` file (TESTING). Measurements:
  * apps button at x 6, separator at 42 (2 × 16 px, the frame colour);
  * buttons from x 51, abutting, 28 px tall;
  * favicon at +8, label at +30 (+33 after a folder), 8 px right padding,
    labels elided at 118 px, 12 px UI font, 1 px above the middle;
  * "All Bookmarks" 6 px from the right edge, its separator 10 px before
    it;
  * the bottom separator at y 120, so the page starts at 121.

  Labels are measured with the global `FontContext`, so the layout and
  hit-testing need no font context passed in. An empty bar shows Chrome's
  hint, "For quick access, place your bookmarks here on the bookmarks
  bar."
* **Clicks.**
  * A bookmark opens in the tab, or with ⌘ in a background tab.
  * A folder, », or "All Bookmarks" opens a drop-down under its button.
    "All Bookmarks" lists Other bookmarks, then Mobile bookmarks if it is
    not empty.
  * Clicking a folder in the drop-down shows that folder's contents in
    its place.
  * Esc, a click elsewhere, or a second click on the same button closes
    it.
  * The apps shortcut does nothing, because Chrome's apps page has no
    counterpart here.
* **The setting** is read from and written to `Preferences` beside
  `Bookmarks`. The profile's other keys are kept, so a Chrome profile's
  file survives a round trip. Incognito has no file, so the setting lasts
  only for the session there.
* The elision Chrome uses also drops the spaces before the ellipsis
  ("Programming…"). `push_text` now does the same, which affects tab
  titles too.

## Consequences
* The bar matches Chrome's to 1 px in position and label size. The
  default favicon is our own filled globe: real favicons for bookmarks
  are not fetched yet.
* Not yet done:
  * hover cascades in the drop-downs (clicking replaces the list);
  * drag and drop on the bar;
  * right-click menus;
  * tooltips;
  * a ✓ beside "Show bookmarks bar" in the menu;
  * tab groups on the bar.
