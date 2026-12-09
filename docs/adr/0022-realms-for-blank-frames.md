# ADR-0022: Realms for blank frames, and platform functions that print as native

Status: accepted (2026-12-08)

## Context
A page's scripts run in one QuickJS context on the page's script thread;
every `<iframe src>` is a page of its own with its own thread (FR-FRAME-1).
A frame's window is reached from its parent through a proxy that posts
messages.

That left a blank frame (`<iframe>` with no `src`, or `about:blank`)
without what HTML §7.3.1 gives it: a same-origin window, reachable
synchronously, with built-ins of its own. Reading `contentWindow.document`
threw `SecurityError`, `contentDocument` was null, and
`frame.contentWindow.Array === Array`. Pages rely on all three: libraries
take pristine `JSON`, `Array` or `Function.prototype.toString` from a blank
frame because the page's own may be patched, write into its document, or
test `x instanceof frame.Array`. A comparison of the Web API surface of
Chrome, Rechrom (another Rust engine on QuickJS) and Chrominos, from one
local inventory page, showed the gap; Rechrom matched Chrome here.

The same comparison showed two leaks of the implementation: nodes carried
an own `__id` property (the host's node id), and platform functions printed
the prelude's JavaScript source instead of the NativeFunction form
(ECMA-262 §20.2.3.5), so `/native code/.test(fetch)` was false: the test
libraries use to tell a built-in from a polyfill or a page's patch.

## Decision
* **A blank frame's window is the global object of a second QuickJS
  context in the page's runtime.** Contexts of one runtime share a heap, so
  the two realms pass objects freely, yet each has its own intrinsics.
  `rquickjs` cannot make a context while script runs (the runtime is
  locked), so `QuickJs` keeps four made in advance and replaces those taken
  after each evaluation (about 0.1 ms each); a script that takes more in one
  go gets, for the rest, a plain object with the page's built-ins. A page
  may have 64.
* The window gets an empty document (a detached document in the page's
  tree, as `createHTMLDocument()` makes), `parent`, `top`, `frameElement`,
  a `location` of `about:blank` whose setters set the frame's `src`, and the
  page's Web APIs as they were when the prelude ended, before any page
  script (so a page's patch of `window.fetch` is not in it). The interface
  objects and their prototypes are shared with the page.
* **Not done:** the frame's document is not rendered or laid out, a patch
  to a shared prototype (`XMLHttpRequest.prototype.open`) is visible from
  the frame, and a same-origin frame with a `src` still has no
  `contentDocument` (its page runs on another thread).
* **The node id is a private field** (`#id`) of `Node`, read through one
  function the prelude keeps to itself; nodes have no own properties.
* **`Function.prototype.toString` gives the NativeFunction form for
  platform functions**: every function reachable from the globals when the
  prelude ends (interfaces, their prototypes' methods and accessors,
  statics, objects such as `navigator`), and the canvas interfaces when
  they are installed. Functions pages define, including their patches over
  platform methods, print their own source. Each blank frame's realm gets
  the same.

## Consequences
* Page start costs about 0.5 ms more (four spare contexts) plus the walk
  that records platform functions.
* Functions the prelude creates later (per-object closures) still print
  their source; none is an interface member.
* Oracle cases in `tests/platform` (recorded from Chrome) cover the frame
  window, the native form, own properties of nodes and the prototype
  chains; `a_blank_frame_has_a_window_of_its_own` covers the frame without
  Chrome.
