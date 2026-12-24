# ADR-0070: Same-origin frames share their parent's script thread

* Status: accepted
* Date: 2026-12-13

## Context
Every `<iframe src>` is a `Page` of its own, with its own document,
styles, layout, display list, script runtime (V8 by default, QuickJS
with the `quickjs` feature; ADR-0069) and script thread
(FR-FRAME-1). The parent reaches the frame's window through a proxy that
posts messages (ADR-0011). Across origins that is what HTML requires. For a
same-origin frame it is not: HTML §7.2 lets a document reach a same-origin
window synchronously, its `document`, its `location` and the globals its
scripts set, and Chrome serves that by running same-origin frames on one
event loop.

Blank frames (no `src`, or `about:blank`) already get a realm in the
parent's runtime (ADR-0022), but their document is never laid out or
painted, and a same-origin frame with a `src` has no `contentDocument`.
ADR-0011 deferred "same-origin frames share one runtime, with a context
each … until a site needs it".

Facebook's login needs it now. After the password, Facebook shows a
reCAPTCHA in a frame loaded from its own origin
(`/common/referer_frame.php`, an empty page), so that the captcha's site
sees facebook.com as the referrer. Its `ControlledReferer` module waits for
the frame's `load`, reads `frame.contentWindow.location.pathname`, then
writes the captcha into the frame with
`frame.contentWindow.document.body.innerHTML = …`. In Chrominos the
pathname read throws (the proxy treats the window as cross-origin), the
module returns, and the two-step verification page stays blank but for the
Meta logo. Any page that builds content inside a same-origin frame (rich
text editors, payment and sign-in widgets, ad slots, print frames) hits the
same gap.

## Decision
We will let same-origin frames share their parent's script session:

* **A frame whose document is same-origin with its parent's joins the
  parent's script session.** Its document stays its own: the frame is
  still a `Page` with its own styles, layout, display list and scrolling,
  painted into the `<iframe>`'s content box as now, so none of that code
  changes. What it gives up is its own runtime and thread: its scripts run
  in a context of its own in the parent's runtime (a realm, as ADR-0022
  makes for blank frames: `__newRealm` in both engines), on the parent's
  script thread.
* **A script task lends every document of the session, not one.** Today a
  task takes the page's `Document` by value and gives it back
  (`ScriptSession::poll`). A shared session's task takes the parent's
  document and each joined frame's, keyed by frame, and returns them all;
  each `Page` then restyles and lays out what changed, as it does now.
* **Nodes know their document.** The host holds a set of documents; a
  node's handle in script carries the document it belongs to beside its
  node id (the prelude's private `#id`), and every host operation resolves
  its document from the node it is given. Each realm's `document`,
  `window`, `location`, timers and event targets are its frame's.
* **Which frames join** is decided when the frame's response arrives, from
  the origin of its final URL (after redirects): the same origin as the
  parent's document joins; anything else gets a thread and runtime of its
  own, as now. A frame that navigates across that line moves: its realm is
  dropped and a session of its own is started (and the reverse). Nested
  same-origin frames join the top-most session of their origin chain.
* **Blank frames move to the same path**, so their documents are laid out
  and painted too (closing ADR-0022's "not rendered").
* **V8 only.** Frames join a shared session only when the page runs on
  V8, the default engine. Under QuickJS (the `quickjs` feature with
  `CHROMINOS_JS_ENGINE=quickjs`) every `src` frame keeps its own thread as
  before, and `quickjs.rs` is not changed: QuickJS is expected to be
  removed (ADR-0069 keeps it only as a cross-check and fallback), so it
  gets no new features. The host and prelude changes are shared by both
  engines but leave a session with one document exactly as it is now, so
  QuickJS sessions behave as before.
* **The proxy remains for cross-origin windows**, with its allow-list and
  `postMessage`. For a joined frame, `contentWindow`, `contentDocument`,
  `parent`, `top`, `frames[i]` and `window.opener` are the real objects.

## Phases
1. Host and prelude (shared code, one-document behaviour unchanged) and
   the V8 binding: a session that holds several documents; node handles
   with a document; realms bound to a document (the blank frame's detached
   document becomes a document of its own). Oracle cases from Chrome for
   reading and writing a same-origin frame's DOM, `location` and globals.
2. Engine: frames decide at load whether to join; tasks lend all joined
   documents; each frame `Page` restyles, lays out and paints after a task
   that changed its document; `load` fires on the `<iframe>` element after
   the joined frame's own `load`.
3. Navigation across origins in a frame (move between shared and own
   session); blank frames painted.
4. Facebook's two-step verification page, replayed offline from a
   recording, shows the captcha frame (which is cross-origin, so it keeps
   its own thread).

## Implementation notes
**Step 1 (2026-12-13): frames without scripts of their own.** Before the
shared session, a narrower step covers the frames that have no script
to run (Facebook's `referer_frame.php` among them). Such a frame
needs no realm of its own, only a document the parent's scripts can
reach. So:

* When a frame finishes loading and it is same-origin with a top-level
  page (`http`/`https`), runs no scripts, and the engine is V8, its
  document is copied into the parent's tree as an inert document node
  (`Document::frame_documents`, keyed by `<iframe>`). This happens before
  the `<iframe>`'s `load` event fires.
* The prelude's `contentWindow`/`contentDocument` give that document
  (host op `frameDoc`), in a window built as for a blank frame
  (ADR-0022), with the frame's URL as its `location`.
* After each script task that changed the parent's document, a held
  document that changed is copied back into the frame's own `Page`,
  which restyles and repaints it.
* A form submitted in a held document navigates that frame, with its
  action resolved against the frame's URL.
* A blank `<iframe>` inserted into a document with a browsing context
  fires `load` before the insertion returns (HTML "iframe post-connection
  steps"), as Chrome does.
* A navigation inside a frame no longer reloads its `src` at the
  parent's next DOM change.

Node handles do not need a document here: the held document is part of
the parent's tree, so its nodes are the parent's own. The session that
lends several documents, and realms with their own scripts (phases 1–3
as planned above), remain to be built for same-origin frames that run
scripts. Checked against Chrome in
`crates/chrominos-engine/tests/frames.rs`. On Facebook's two-step page,
replayed offline, the referer frame's document is held, Facebook writes
its form into it, and the frame navigates to the captcha URL as in
Chrome. The recording has no captcha response, so phase 4's check of
the captcha appearing still needs the live site.

**Step 2 (2026-12-14): real windows, and frames with scripts.** Step 1
gave a held document a stand-in window: an object of a fresh realm
whose `navigator`, interfaces (`HTMLElement`, `Node`, `Event`…),
`document`, `location` and timers were the parent's, with a
`Window.prototype` of the parent's. Scripts that inspect a frame's
window could tell it from Chrome's (`cw.navigator === navigator`,
`cw.HTMLElement === HTMLElement`, the frame's `innerWidth` being the
top window's, no `indexedDB`, `document.write` doing nothing, `closed`
staying false after removal). Step 2 replaces it with the real thing,
V8 only:

* **A same-origin frame's window is a realm booted with the prelude.**
  `__bootRealm(global, key, info)` (v8.rs) installs the natives in a
  realm `__newRealm` made, its `__host` bound to realm `key`, and runs
  the Intl stub and the prelude there. The window so has its own
  `document`, `location`, `history`, `navigator`, `screen`, timers,
  event handlers, `indexedDB` and storage objects (the same origin's
  data), and its own copy of every interface, as in Chrome. A blank
  frame's realm gets a new blank document (`about:blank`, the creator's
  origin and base URL); a held document's realm is bound to it.
  Realms are made when script first reaches the window
  (`contentWindow`, `contentDocument`, `frames[i]`), about 5–10 ms each.
* **The host swaps in the calling realm's state.** Each `__host` call
  carries its realm; when it changes, `Host::enter_realm` swaps the
  fields a window has of its own (URL, base, parser, current script,
  import map, name, …) and `docRoot`, `documentElement`, `body`,
  `getElementById`, named access and `document.open/write/close` work
  on that realm's document. The frame's `innerWidth`/`innerHeight` are
  its `<iframe>`'s content box. A frame realm's `location` navigates its
  frame (`Navigation::Frame`). Node handles need no document: frame
  documents are in the parent's arena.
* **The realms share a world.** One wrapper per node, made by the realm
  whose document the node is in (`realmOf`), so a frame's elements are
  instances of the frame's interfaces; node ids, events' state and the
  platform functions' native names are readable from every realm, so
  DOM calls, `dispatchEvent`, `Function.prototype.toString` and
  `structuredClone` work across realms. The page's realm runs the
  frames' timers on its clock, each with its realm entered, so
  `postMessage` gives the sender's window as `source`.
* **Frames with scripts join.** A frame loading for a top-level page
  that runs scripts, whose final URL is that page's origin, does not
  run its scripts on its own thread (`JOIN_PARENT`); the page holds its
  document as in step 1, and before the `<iframe>`'s `load` its realm
  runs the scripts in document order (deferred, then async ones after),
  `DOMContentLoaded` and its own `load`. Clicks in a held frame reach
  its listeners in the page's runtime.
* **A frame's document has style and layout of its own.** Geometry
  and style reads on a node of a frame realm's document
  (`getComputedStyle`, `getBoundingClientRect`, `offset*`/`client*`/
  `scroll*`, `elementFromPoint`, the document's size) lay out a copy of
  that document with its own sheets at its `<iframe>`'s content box
  (`LayoutProvider::layout_frame`, read through `MappedLayout` with the
  original nodes' ids), kept until script changes something; `matchMedia`
  and `innerWidth`/`innerHeight` use the same box, so resizing the
  `<iframe>` is seen at once.
* **What a page reads of the frame's document is Chrome's:** its
  `referrer` (the parent's URL under the `<iframe>`'s referrer policy),
  `hasFocus()` (only when its `<iframe>` is the focused element),
  `location.ancestorOrigins`, its navigation entry's `name`, the parent's
  `resource` entry for the frame (`initiatorType` `iframe`),
  `fullscreenEnabled`, `featurePolicy` and `timeline`.
* **Operations act on their receiver.** Each realm's platform
  functions close over that realm's state, but Web IDL operations act on
  `this`: libraries take pristine copies from a blank frame
  (`frame.contentWindow.History.prototype.pushState`, `setTimeout`,
  `Document.prototype.createElement`) and call them on the page's own
  objects, often after removing the frame. The window's timer, fetch,
  style and scrolling functions and every `History.prototype` and
  `Document.prototype` member check their receiver and, when it is
  another live realm's window, history or document, run that realm's
  own. Without it YouTube's watch page got `SecurityError` from
  `pushState` with its own URLs (the frame's `about:blank` check ran).
* **Removal closes the window**: `closed` becomes true, its timers stop,
  `contentWindow` is null and a frame put back gets a new window.
* QuickJS keeps the step-1 stand-in for blank frames and isolates every
  `src` frame, as before.

Checked against Chrome in `crates/chrominos-engine/tests/frames.rs`
(`probe.html`: 114 facts about blank, script-less, scripted, nested and
removed frames, messages and objects across realms; the expected lines
are Chrome 159's, recorded over the DevTools protocol by
`chrominos-devtools/tests/chrome_frames.rs`).

Also checked: `docprobe.html` (119 facts a parent reads of a held
frame's document and window, Chrome's in `docprobe.chrome.txt`).

Also checked: navigation by target (FR-FRAME-4; `nav.html`,
`navtop.html`, `navparent.html` and the requests their server saw,
Chrome's in `<probe>.chrome.txt` and `<probe>.requests.txt`). A
navigation names its navigable: the host's `navigate` op carries the
target and the entry realm, and a form's target is the engine's to
compute from its document (held or the page's). The engine looks for a
name in the page's frame tree (the frames' own pages included); a
frame's page that does not find it, or is asked for `_parent`/`_top`,
hands the navigation to its parent (`up_targets`), which looks in its
own tree. A load into a held frame drops the held document; the
response is held again, with a new realm, and the `<iframe>`'s `load`
fires. A frame's page knows its depth while it loads, so a frame's own
frames are never left to a parent runtime that will not hold them.

Frames inside held frames (`probe.html`'s `nested` lines, `nav.html`'s
`deep*` and `nestedKeep` cases): a same-origin frame's page whose
document the page holds loads its own frames with their scripts left to
the page's runtime too, and reports them up (`held_events`): the page
holds their documents under the `<iframe>`s of the held copy, which it
finds through the frame pages' node maps (`HeldMap`, made when a copy is
made, so a frame page's frames are renumbered when its document is
redrawn, and `<iframe>`s script added load). Their `load` fires in the
window of the frame they are in, after their own frames', and a frame's
`load` waits for its frames', as Chrome's does.

Scripts as the parser reaches them (`parse.html`): a frame document
with scripts is held empty with its source; when it arrives
(`FrameReady`), its realm parses it into the held document with the
incremental parser of ADR-0067 rooted at the held document node,
running each script as it is reached (`document.write` goes into that
parse, so written scripts run), `defer` and module scripts after
parsing and `async` ones then; module scripts run in the realm through
`__realmModule`, with a module map per realm. The frame page's copy is
matched to the parsed document by aligning the two parses.

Input in held frames (`type.html`, `clicknest.html`): a click is
hit-tested down through the frame pages to the innermost held document
(each frame page's point offset by its viewport scroll) and sent to the
page's runtime at that element, with the frame's viewport point; the
runtime hands input at a node of a frame's document to that frame's
realm (`ownerRealm`), so the events, `ptr` state and focus are its. A
key in a held frame (`KeyAt`) goes to the focused field of the
innermost focused held frame: `keydown`/`keypress` there, the edit made
by the frame's page (its caret, selection and `maxlength`) and copied
to the held field, `input`, `keyup`; Enter in a one-line field fires
`change` (if edited) and submits through the scripts. A value the
`input` listener wrote is put back into the frame's page with the caret
at its end even when the held copy looks unchanged, and a redraw of the
frame's copy keeps the field's focus and caret. Focus moves between
windows through a `focus` map in the shared world: the window that had
the focus loses its focused element (`blur`, `focusout`) and gets
`blur`, windows in between lose theirs silently, each ancestor's
focused element becomes the `<iframe>` on the way down, and the new
window gets `focus`, in Chrome's order.

Scrolling (`scroll.html`): a frame page's viewport scroll is how it is
drawn in its `<iframe>` (`Painter`/`EmbedSnapshot` carry it) and how
points in it are mapped. The wheel over a frame scrolls what it can in
the frame, then its viewport, then chains out; frames that can scroll
are scroll regions, so the shell asks. The runtime keeps each held
frame's viewport scroll by `<iframe>` (`scrollY`, the frame layout's
client rects and `elementFromPoint` use it): `scrollTo`/`scroll`/
`scrollBy` (through the root element, as the page's own viewport is
scrolled, FR-JS-5) and `documentElement.scrollTop` in a frame's window scroll it
clamped to the document and report it with the element scrolls (keyed
by the `<iframe>`), and one `scroll` fires at the document at the next
step; the page's scroll of a held frame (the wheel) reaches the runtime
as `FrameScroll` and fires `scroll` at the next task's scroll steps.
`Page::wheel` over a frame sends `wheel` to the element under the
pointer in the frame's document (the page's runtime for a held frame,
routed to the frame's realm; the frame page's runtime otherwise); when
no listener on its path is non-passive the event waits until the scroll
is done (`WheelDone`), as Chrome scrolls before such an event arrives.

Names and new windows (`popup.html`): `window.name` is an accessor;
setting it reports the name (`setWindowName`): a realm's goes to the page
by `<iframe>` (`held_names`), a frame page's own to its parent, which
tells its runtime (`FrameName`), so targets in Rust and in script
(`frameName`, `window[name]`) use the navigable's name rather than the
`<iframe name>`. A target no navigable has, and `_blank`, open a new
top-level window: `chrominos_js::popup` keeps a process-wide registry
of such windows (name, opener context, the context showing it now), the
page returns `PopupRequest`s for its embedder to open, navigate or close
tabs, and the opener's proxy (`remoteWindow('popup', id)`) and the
popup's `opener` (`remoteWindow('opener', id)`) post messages as mail to
the other side's context. A popup is never a realm of its opener's
runtime, even same-origin (a gap: Chrome scripts it synchronously).

A cross-origin frame's messages posted while it loaded are routed after
its `<iframe>`'s `load` (`pmorder.html`): a frame on its own thread
hands its load over whole, and in Chrome the frame's posted-message task
reaches the parent after a quick frame's load. A frame on its own
thread answers `document.referrer` with the `Referer` its request was
sent with (the probe's frame finds its parent's origin there).

The conformance sweep (`realms.html` with `realms-battery.js`,
`lifecycle.html`, `storage.html`, `events.html`; Chrome's lines in
`<probe>.chrome.txt`, re-checked live by `chrome_frames.rs`; the lines
where Chrominos still differs in `<probe>.gaps.txt`, which the tests
hold to: a gap that closes must leave the file). Probe lines are
`key=value` and are compared by key, so a section that comes out short
does not shift the rest. What it changed:

* WindowProxy identity (HTML §7.2.3): a frame's next document gets a
  realm made on the old realm's global proxy (`__newRealm(reuse)`:
  `ContextOptions::global_object` after `Context::detach_global`, the
  security token kept), so `contentWindow`, `frames[i]` and references
  script kept stay the same object across reloads and navigations. A
  frame loading a same-origin `src` shows its initial `about:blank`
  window until the response arrives (`docKey` `initial`), not the
  cross-context proxy; the first document of that origin keeps that
  Window's expandos and listeners (§7.4.6 "initialize the document
  object"); frames that turn out to be on their own thread are marked
  and get the proxy.
* The tab's page fires its window's `load` once its frames have loaded
  (`ScriptOptions::frames_delay_load`, `ScriptReport::load_deferred`,
  `UserInput::WindowLoad`, `Page::window_load_pending`); a frame's page
  still fires its own at once, its parent's `load` waiting for it.
* Unloading: a removed or navigated frame's document gets `pagehide`
  (not persisted) and `visibilitychange` to hidden, a navigation
  `beforeunload` first, and the old document's `defaultView` and the
  removed window's `frameElement` are null. A frame navigated after its
  load to another URL adds an entry to the joint session history
  (`history.length` of every window).
* `document.open` in a frame realm builds the held document with a
  script-created parser rooted there, so written scripts run in the
  frame's realm as the parser reaches them; `close()` ends with
  `DOMContentLoaded`, `load` and the `<iframe>`'s `load`; the document
  takes the opener's URL (§8.4.1 step 12).
* Storage (§12.2): `localStorage`/`sessionStorage` are one map per
  origin in the world, with `storage` events at the other same-origin
  windows (only on an actual change); `BroadcastChannel` (§9.5) among
  the windows of the runtime; `docOrigin()` (an about: document's is its
  creator's) for `window.origin`, `document.domain`, IndexedDB, blob URLs
  and messages, while `location.origin` of an about: URL is `"null"`.
* Events and errors: platform events are trusted (`firePlatformEvent`,
  `trustedMessageEvent`); unhandled rejections are dispatched as a
  cancelable `unhandledrejection` task in the promise's realm (the V8
  host calls the realm's `__rejection`); an error thrown by a callback is
  reported to the callback's realm (matched by `Function.prototype`);
  MutationObserver records go through one store in the world and are
  made in the observer's realm; `UIEvent` `view` must be a window; an
  inline script of a frame's document is compiled at its line and
  column in the source (`scriptPosition`), as its errors and stacks say.
* Shapes (Web IDL §3.7): the window's attributes are accessors
  (`[LegacyUnforgeable]` ones not configurable, `[Replaceable]` ones
  replaced by assignment), interface objects are not enumerable,
  prototype members are, accessors are named `get x`, constants are
  read-only, operations' lengths are Web IDL's; window has no own
  `Symbol.toStringTag` or `addEventListener` under V8; listener lists
  live in a `WeakMap` (no `__l` on targets); `domError` makes
  `DOMException`s with their legacy codes; `createElement` checks the
  name; the frame's viewport is 0×0 when its `<iframe>` has no box, and
  IntersectionObserver's implicit root is clipped by the ancestors'
  viewports; a navigable without `src` is found by name for targets.

**What remains:** the copy laid out for a frame has
no image sizes but those script decoded; a frame's parser does not wait for the network (its
external scripts are fetched when reached, one at a time); a form or
`location` change in a blank frame's window navigates the tab or
nothing; blank frames are not painted (phase 3); a frame that navigates
across origins is not moved between sessions (phase 3).

### The sweep's gaps closed
* **`srcdoc` and `javascript:` frames** are documents of the page: a
  `srcdoc` document (`about:srcdoc`) takes its parent's origin and base
  URL; a `javascript:` URL runs in the frame's window, and a string it
  gives becomes the frame's document.
* **Errors**: an uncaught error's line and column are the `throw`'s, and
  the prelude's frames are cut from `stack`.
* **Incumbent window**: `postMessage`'s `source` is the window whose code
  called it, not the realm last entered.
* **The window is a native class** (V8): its global is made from a
  `FunctionTemplate` named `Window` with an immutable prototype and an
  interceptor for child frames, so `0`, `1`... are own, read-only
  properties. At the end of the prelude the own properties are put in
  Chrome's order (a recorded list). Canvas, WebGL and WebGPU interfaces
  stay lazy, as lazy data properties.
* **Hooks are hidden**: the functions the embedder calls (`__name`) are
  in an object kept on the Rust side; `eval_hook` compiles its call with
  that object as a context extension. Internal fields are
  `Symbol.for('chrominos...')` symbols, which the realms share.
* **Receivers**: a getter or method called on what is not its interface's
  object throws `Illegal invocation`, over realms too; a cross-origin
  window gives only the properties of HTML §7.2.1.3 and refuses the rest
  with Chrome's `SecurityError`s.
* **User activation** (HTML §6.4): a press or a key (not Escape)
  activates every same-origin window of the page for 5 s; opening a
  window uses it up. The engine keeps its own time of the last use, and a
  navigation started within it is the user's: `Sec-Fetch-User: ?1`, else
  the header is absent.
* `resolution` and `-webkit-device-pixel-ratio` media features.

* **`<iframe sandbox>`** (HTML §7.1.5, `sandbox.html`): a document's
  flags are its `<iframe>`'s when it is loaded, added to its parent
  document's, and stay with it when the attribute changes. Without
  `allow-scripts` nothing runs in it, whoever inserts it. Without
  `allow-same-origin` its origin is opaque: it gets a thread of its own
  and the cross-origin proxy both ways, has no storage or cookies, and
  its requests come from `null`. Without `allow-forms`, `allow-popups` or
  `allow-top-navigation` those do nothing, or throw as Chrome's do.
  Left: the CSP `sandbox` directive, `allow-modals`, `allow-downloads`,
  and the `SameSite=None` cookies Chrome would send with an opaque
  document's credentialed requests (`SameSite` is not kept).
* A worker made by a same-origin frame's window gets its messages there,
  and what a frame on its own thread posts right before it navigates
  still arrives.

**Left:** `navigation` and `styleMedia` are missing from the window's
keys; strict-mode stores on `window[0]` do not throw (rusty_v8 reports
sloppy mode to interceptors always); `Window.prototype`,
`EventTarget.prototype` and `location` can have their prototype set; one
stack line differs for a callback run by `Array.prototype.forEach`.
Interfaces and members still missing are listed by specification in the
SRS (§6, item 6.7.9).

## Consequences
* Same-origin frames no longer run in parallel with their parent: a slow
  frame script delays the parent's, as in Chrome.
* The host's node operations take one more lookup (the node's document).
* Frame tests that assumed a same-origin frame's isolation (its own
  built-ins, `SecurityError` on reads) change to Chrome's behaviour.
* Cross-origin frames are unchanged.
* Same-origin access works on V8 only; QuickJS builds keep the old
  isolation until QuickJS is removed.
* Each same-origin frame window costs a prelude boot (about 17 ms on the
  2026-12-16 measure, 15 ms before the sweep's gaps were closed) when
  script first reaches it; a page may hold 64 live realms, after which a
  blank frame gets the step-1 stand-in.
