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

## Consequences
* Same-origin frames no longer run in parallel with their parent: a slow
  frame script delays the parent's, as in Chrome.
* The host's node operations take one more lookup (the node's document).
* Frame tests that assumed a same-origin frame's isolation (its own
  built-ins, `SecurityError` on reads) change to Chrome's behaviour.
* Cross-origin frames are unchanged.
* Same-origin access works on V8 only; QuickJS builds keep the old
  isolation until QuickJS is removed.
