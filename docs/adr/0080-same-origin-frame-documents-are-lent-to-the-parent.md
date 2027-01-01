# ADR-0080: A same-origin frame's document is lent to its parent's scripts

Status: accepted (2026-12-29)

## Context
Every `<iframe src>` is a page of its own, with its own document and
script thread (FR-FRAME-1, ADR-0022). Its parent reached its window
through a proxy that posts messages, so a frame of the parent's own
origin looked like one of another origin: `contentDocument` was `null`,
and `contentWindow.document` and `contentWindow.location` threw
`SecurityError`. In Chrome a same-origin window's document is the
parent's to read and change synchronously (HTML §7.2.3.1).

Facebook's two-step verification page depends on it. Its
`ControlledReferer` loads `/common/referer_frame.php` into a frame, reads
`contentWindow.location.pathname` when it loads, then writes a form into
the frame's document and adds a blank `<iframe>` there whose `load`
handler submits the form, so that the content loads in the frame with
Facebook's page as its referrer. In Chrominos the `location` read threw,
the code gave up, and the frame stayed empty. A blank `<iframe>` also
never got `load` when script inserted it; Chrome fires it during the
insertion.

## Decision
* **The engine lends a loaded frame's document to its parent's scripts
  for each task** when the frame's page has the parent's origin
  (`Page::lend_frames`). The document travels to the parent's script
  thread with the task (`ScriptSession::lend`, `LentDocument`) and comes
  back in its outcome, with whether the scripts changed it and any
  navigation they started in it. The frame's own scripts wait while it is
  lent: the frame is not polled, and input to it first waits for the
  parent's task. A task that runs while the page goes on (the window's
  background tasks) leaves the frame a copy to paint.
* **The scripts see a lent document's nodes under tagged ids**:
  `slot × 2⁴⁴ + index`. Each frame of a page has a slot from 1 to 511,
  kept while it navigates. 2⁴⁴ is above every node index, and above
  every millisecond time a page passes to the host until the year 2500.
  A host call naming a tagged node runs in that document. The document,
  and what the call may read or change besides it (layout, caches by
  node, scripts waiting to run, the parser, navigation, focus, messages),
  are swapped in for the call (`Host::call_foreign`, `ForeignState`). The
  ids the call returns get the tag.
* `Document` members that name no node (`body`, `head`,
  `documentElement`, `getElementById`, `createElement` and the other
  factories, `URL`) run inside a document scope (`docScope`) when called
  on a lent document. `defaultView` is the frame's window, and `location`
  of a same-origin frame's window is read from its URL. Setting it
  navigates the frame.
* `form.submit()` of a form in a lent document navigates the frame. The
  frame's page submits it, from the frame's URL.
* An `<iframe>` that loads no URL (no `src`, or `about:blank`) gets a new
  window and `load` each time it is connected, before the insertion
  returns (HTML §4.8.5), as Chrome does. A detached one does not.
* A frame that has not loaded yet has no document to lend. Its parent
  sees the initial `about:blank` one (HTML §7.3.2.1), made in the page's
  own realm, whatever the frame's `src`; only a sandboxed frame without
  `allow-same-origin` shows none. What a page writes into it is not shown.
* A same-origin frame's window is an event target for its parent: the
  listeners hear what the parent dispatches there, not the frame's own
  events.
* A frame sandboxed without `allow-same-origin` has an opaque origin: its
  document is not lent.
* A window whose document the page cannot read has a `null` prototype
  (HTML §7.2.3.1). That includes a frame's same-origin parent, whose
  document is not lent down, so a page that asks first leaves it alone.

## Not done
* A frame cannot read its same-origin parent's document; Chrome lets it.
* A node cannot move between a lent document and the parent's
  (`adoptNode`, or appending one to the other). Neither the result nor
  the error matches Chrome.
* Scripts the parent inserts into a frame do not run. Mutation observers
  and listeners of the frame's own scripts do not see the parent's
  changes as they happen, and layout reads (`getBoundingClientRect`) on a
  lent document's nodes return nothing.
* A frame's window other than `document` and `location` is still the
  proxy's: its globals are the page's built-ins (ADR-0022).
* A frame taken out and put back by one task keeps its page; Chrome loads
  it again.
* `document.referrer` is `''` everywhere (the `Referer` header is sent).

## Consequences
* A task costs a move of each same-origin frame's document, or a copy for
  background tasks. Pages with no such frame pay nothing.
* `tests/same_origin_frames.rs` replays Facebook's pattern on a local
  server against Chrome's answers. It also checks that a cross-origin
  frame still throws. A `platform` oracle case covers `load` on
  insertion.
