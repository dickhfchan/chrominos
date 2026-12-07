# ADR-0016: Layout for scripts through an embedder-supplied provider

* Status: accepted
* Date: 2026-12-06

## Context
Scripts read layout synchronously: `getBoundingClientRect()`,
`offsetWidth`, `clientHeight`, `scrollTop`, `elementFromPoint()` (CSSOM
View §5–7). Chrominos returned zeros for the first and `undefined` for
the rest, so `el.offsetWidth + 10` was `NaN`. Pages that place pop-ups next
to an element, check visibility by size, or lazy-load on scroll broke.
Google's reCAPTCHA release `DqDoLJqJ…` (2026-12-06) stopped showing its
image challenge in Chrominos right where it places the challenge beside the
checkbox; the release before tolerated the zeros.

Two facts shape the design:

* While a script task runs, the document is **on the script thread**
  (ADR-0010's amendment: it is lent for the task and moved back). The
  engine cannot lay it out for the script without a lock or a round trip
  in the middle of a task.
* `chrominos-js` and `chrominos-layout` are both layer 2 (ARCHITECTURE §3):
  the script crate may not depend on layout.

## Decision
* `chrominos-js` defines the boundary (`layout.rs`): a `LayoutProvider`
  trait (`layout(doc, scrolls) -> Box<dyn PageLayout>`, `viewport_scroll()`)
  and `PageLayout` (`element(doc, node) -> ElementBoxes`, `element_at`,
  `document_size`). The embedder passes one in `ScriptOptions::layout`
  (dependency inversion, ARCHITECTURE rule 5).
* The engine implements it (`script_layout.rs`) over **shared inputs**
  behind an `Arc<Mutex>`: viewport and its scroll position, scroll
  containers' offsets, the image sizes it loaded and its web fonts. The page
  refreshes them before every script task (`share_layout_inputs`), so the
  lock is never contended: the engine thread waits for the task anyway.
* The provider runs **style and layout on the script thread**, on the
  document the script holds, so it sees what the script just changed. It
  gathers stylesheets from that document (shared code with the engine's
  restyle: `gather_stylesheets`); during the load it first fetches the
  parser's linked sheets, as Chrome runs no script before them, while a
  sheet a script inserted applies once it has arrived.
* The host lays out **on the first geometry read** and keeps the result
  until a host operation changes the document (or an image's size), script
  scrolls, or the task ends.
* The values follow CSSOM View: client rectangles are border boxes relative
  to the viewport (fixed boxes do not move with it); `offset*` come from
  where layout put the box, unaffected by scrolling, relative to the offset
  parent's padding edge (zero for `<body>`); `client*` is the padding box
  (a table's border box, as in Chrome; the root's is the viewport);
  `scroll*` the scrollable overflow. Script may scroll containers
  (`scrollTop = …`, `scrollTo`, `scrollBy`): later reads in the task see
  the offset, clamped, and the engine applies it after the task.
* The shell tells the page its viewport scroll (`Page::set_viewport_scroll`);
  pointer events now carry client coordinates and `pageX`/`pageY` add the
  scroll back.
* `getComputedStyle` (CSSOM §9) reads the same layout: the provider styles
  the document (asking the cascade to style `display: none` subtrees too,
  in a side table layout never reads: `StyleMap::computed`) and
  `computed_style.rs` serialises resolved values as Chrome does — used
  values from the box for `width`, `height`, margins, padding, insets and
  `line-height`, computed values otherwise (`rgb()`/`rgba()`, six
  significant digits, `matrix()` for transforms, `min-*: auto` as `0px`
  outside flex and grid items). The script layer's declaration is live
  (each read asks again; the layout stays cached until a change) and
  read-only (`NoModificationAllowedError`).
* The values are checked against Chrome by two suites in the engine crate
  (`tests/geometry` and `tests/computed`, recorded by `scripts/js-oracle.py`
  in an 800×600 viewport).

## Consequences
* Geometry reads match Chrome on their suite (74 cases: boxes, offset
  parents, tables, fixed and percentage-positioned boxes, scroll clamping,
  hit testing, reads after DOM and stylesheet changes).
* A geometry read after a change costs a full style and layout of the
  document on the script thread (no incremental layout). Reads between
  changes are free. Layout code now runs on two threads (engine and
  script); its inputs are immutable or cloned, so no new locking.
* `getComputedStyle` matches Chrome on its suite (45 cases). It lists
  about 70 longhands plus `overflow`; others read as the inline value or
  `""`, so its `length` is smaller than Chrome's (about 360).
* Not covered: computed shorthands (`margin`, `border`, `font`),
  pseudo-element arguments, scrolling the viewport by script (`window.scrollTo`,
  `documentElement.scrollTop = …`), `scroll` events, transforms in client
  rectangles, `Range` rectangles, `offsetX`/`offsetY` relative to the
  target, and scrollbars (none are laid out, as with macOS overlay
  scrollbars).
