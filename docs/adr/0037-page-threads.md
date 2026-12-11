# ADR-0037: Each tab's page on a thread of its own

* Status: accepted
* Date: 2026-12-11

## Context
The window's event loop (macOS delivers window events on the main thread)
owned every tab's `Page`. Scripts already ran on a thread of their own
(ADR-0010), but the page's style, layout and paint after a script task,
input or a resize ran on the main thread, as did polling the pages for
due timers, responses and video frames. A slow layout therefore held up
the wheel, keys and window frames, even after GPU frames moved to a
compositor thread (ADR-0036, stage 3).

Chrome runs each page in a renderer whose main thread does script, style,
layout and paint; the browser process routes input to it and draws what it
commits. The renderer's compositor scrolls without its main thread outside
"non-fast scrollable regions", the areas where an element (or a wheel
listener) might take the scroll.

## Decision
A loaded page moves to a thread of its own (`renderer::PageHost`, shell):

* The page thread runs the page's scripts when they are due (it sleeps
  until `Page::script_wake`, and the engine's script waker wakes it when
  mail arrives), and the input and commands the browser sends it as jobs,
  in order. When the wait runs out it polls without asking again: a busy
  video player's wake is always a frame from now, so a page with no
  scripts of its own never came due, and its autoplaying video stood
  still in the window.
* After each, it publishes a `PageView`: the display list (shared `Arc`)
  and an `EmbedSnapshot`, the frames its videos show, title, URL, document
  height, icon and refresh, and `Page::scroll_regions`. It tells the
  browser what changed as `PageEvent`s: `Action` (a repaint, or a
  navigation), `ScrollViewport` (input the page did not take),
  `ScrollTo` (a fragment, `scrollTo`), `Cursor` and `VideoFrames`.
* The browser draws only from the views (CPU frames, and the GPU
  compositor's commits). It reads them for the tab strip, history and
  scroll limits.
* A wheel turn outside the scroll regions scrolls the viewport at once
  (with GPU frames, on the compositor thread, ADR-0036). Inside them it
  goes to the page thread, which scrolls the element or, when none can
  move, posts `ScrollViewport` (Chrome's scroll chaining). Regions inside
  a transform or a sticky box are everywhere, because such content may be
  drawn anywhere.
* Keys go to the page thread, in order with the clicks before them, which
  may have focused a field. A focused field takes them; otherwise the
  scrolling keys come back as `ScrollViewport`, as Chrome's renderer
  returns unhandled keys to the browser.
* What needs an answer at once and is rare waits for the page
  (`PageHost::call`): a fragment navigation, saving the page, and taking a
  preview back to carry its user state into the next.
* Events from a host that is no longer the active tab's page are dropped,
  except `ScrollTo`, which applies to its own tab.

## Consequences
* + Input, scrolling and frames no longer wait for a page's layout or
  paint; a busy page delays only its own next frame.
* + The headless commands and tests drive `Page` directly as before; the
  shell's tests drive the browser through hosts.
* − Keyboard scrolling waits for the page thread (as in Chrome, where a
  key handler may cancel it).
* − A wheel inside a scroll region waits for the page thread.
* − The view is published whole after every job (a few `Arc` clones and a
  walk of the fragment tree for scroll regions).
* − Not done: tabs in separate processes, and wheel or touch listeners as
  scroll regions (the engine does not dispatch `wheel` to scripts yet).
