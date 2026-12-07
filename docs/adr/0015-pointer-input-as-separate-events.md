# ADR-0015: Pointer input as separate move, press and release events

* Status: accepted
* Date: 2026-12-06

## Context
Chrominos reported a click as one input at the moment the button went
down: the shell called `Page::click`, and the page's scripts saw
`pointerdown`, `mousedown`, `pointerup`, `mouseup` and `click` back to back.
The pointer's movement never reached a page, nor did the time between press
and release. Pages could not see a drag, a hover or a pressed button:
Taobao's "slide to verify" bar, which lives in a frame and is dragged, was
rebuilt after every click, and anything that reacts to `mousemove` or
`mouseover` (menus, tooltips, sliders, behaviour checks) stayed inert.

UI Events §3.4–3.5 and Pointer Events define what a browser fires: boundary
events (`over`/`out` bubbling at the old and new elements, `enter`/`leave`
at each ancestor entered or left, leave outward and enter inward), pointer
events before their mouse counterparts, moves with `buttons` and
`movementX`/`movementY`, and `click` at the nearest common ancestor of the
pressed and released elements, with `detail` counting quick repeats and a
`dblclick` on the second.

## Decision
* The shell sends the page each pointer move (`Page::pointer_move`), the
  press (`pointer_down`) and the release (`pointer_up`) when they happen,
  and `pointer_leave` when the pointer leaves the page. UI chrome keeps
  acting on the press.
* The engine (`pointer.rs`) routes them: into the frame under the pointer
  (the parent document only hovers the `<iframe>` element), and, after a
  press, to the document it went down in until the release, even outside a
  frame's box, where the root element is the target (implicit capture, as
  Chrome does for a drag). A drag from one element to another runs no
  default action. `Page::click` is a press and a release at one point, so
  there is one path.
* The script layer (`UserInput::PointerMove`/`PointerDown`/`PointerUp`)
  keeps the pointer's state in `prelude.js` (hovered element, last
  position, pressed element, click count) and fires the events trusted,
  with page coordinates that include the scroll.
* The sequence is checked against Chrome by `scripts/pointer-oracle.mjs`,
  which replays the same moves through the DevTools protocol
  (`Input.dispatchMouseEvent`); the unit test's expectations are its output.

## Consequences
* Drags, hover and pressed buttons work in pages and frames; a press in a
  frame keeps the frame's events until the release.
* Each pointer move is a task on the page's script thread (and a hit test);
  moves are not coalesced to animation frames as in Chrome.
* Not covered: CSS `:hover`/`:active`, `setPointerCapture`, the secondary
  and middle buttons (`contextmenu`, `auxclick`), wheel events, touch, drag
  and drop (`dragstart`…), and `offsetX`/`offsetY` relative to the target
  (they equal `clientX`/`clientY`). Since ADR-0016 the page knows the
  viewport's scroll: `clientX`/`clientY` are relative to the viewport and
  `pageX`/`pageY` add the scroll.
