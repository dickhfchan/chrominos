# ADR-0011: A process-wide mail registry for messages between script contexts

* Status: accepted
* Date: 2026-12-06

## Context
Each script context runs on a thread of its own: a page's `ScriptSession`, a
frame's (a nested `Page`), and now a dedicated worker's (FR-JS-11). Until
now, every cross-context message was a window `postMessage`. Script
returned it in `InputOutcome::messages`, and the embedding `Page` routed it
to a frame, a sibling or the parent (FR-FRAME-1).

Three new kinds of message do not fit that routing:

* **Worker ↔ owner.** A worker can belong to a frame (reCAPTCHA's checkbox
  frame starts one). Routing through the engine would mean every `Page`
  tracks every context's workers.
* **Transferred `MessagePort`s.** Once one end of a channel is sent in a
  message, the two ends live in different contexts. The page, the frame
  and the worker can each hold one, and an end can move on again. reCAPTCHA
  sends a port from its checkbox frame to the page, and from its worker to
  the frame. No single `Page` sees both ends.
* **Mail that arrives before the receiver exists.** A message can be
  posted to a worker whose script is still loading, or to a port end still
  in transit.

## Decision
`chrominos-js` keeps one process-wide registry (`mail.rs`, behind a
`Mutex`):

* **Contexts.** Each script context gets an id and a mailbox. A session's
  id lives as long as its `ScriptSession`. A worker's id is allocated by
  its owner before the worker starts, so mail posted early waits for it.
* **Senders** drop `Mail` (from owner, from worker, worker error, port
  message) into the receiver's mailbox. They never call into the receiver.
* **Receivers** take their mail at the start of each task, in the runner's
  `deliver_mail`, and dispatch it as events.
  `ScriptSession::has_mail` tells the embedder a task is due, and
  `Page::script_wake` asks it.
* **A transferred port** becomes one end of a registry channel. The end's
  owner is `None` while it travels inside a message, and mail for it
  queues on the channel until the receiving context adopts it. Moving an
  end on again releases and re-adopts it, so any number of hops works
  without any `Page` knowing the route.
* **Workers** are owned by the runner of the context that created them
  (`Host::workers`). The runner gives them a turn when they are due, and
  folds their wake time into its own `wake_in`. The engine never sees a
  worker.

Window `postMessage` keeps its existing engine routing: it needs the frame
tree (targetOrigin checks, `event.source`, names). Its JSON now carries the
transferred ports' registry ends, so ports cross frames too.

Messages are JSON produced by a structured serialisation in the prelude
(`ser`/`deser`). The serialisation keeps typed arrays, `ArrayBuffer`,
`Map`/`Set`, `Date`, `RegExp`, `Blob`, errors, `undefined`/`NaN`/`BigInt`,
and shared and cyclic references. `structuredClone()` uses the same pair
without the JSON step.

## Consequences
* Delivery is asynchronous and in order per sender, as HTML requires.
  Latency is one embedder poll: a session with mail wakes "now".
* A worker's turn runs inside its owner's task, which blocks the owner
  meanwhile. Chrome runs workers truly in parallel. Pages cannot tell the
  difference except by timing.
* `ArrayBuffer` transfer copies the buffer and does not detach it. Neither
  is observable to correct code.
* Shared workers, service workers and `BroadcastChannel` can reuse the
  registry later: they are contexts and mailboxes with different
  addressing.

## Reaching another window's members (2026-12-06)
Each frame keeps its own runtime, so a window can hold no reference into
another one. The proxy a page gets for another window (`contentWindow`,
`parent`, `parent.frames[name]`) therefore answers member reads itself:
across origins it throws `SecurityError` outside the cross-origin
allow-list, as Chrome does; for a same-origin window it returns the page's
own standard built-ins. Pages take `JSON`, `String` and the like from a
blank iframe to get unpatched copies (Google's "unusual traffic" page reads
`contentWindow.JSON` and failed with "cannot read property 'parse' of
undefined" before this), and the page's own built-ins serve that purpose,
although their identity differs from Chrome's (`frame.JSON === JSON`).
A frame learns its parent's origin from the engine
(`ScriptOptions::parent_origin`).

Real same-origin access (another window's `document`, its globals as set by
its scripts) would need same-origin frames to share one runtime, with a
context each; that is a larger change, left until a site needs it.

## Workers and virtual time

A page load runs timers on virtual time, but workers run on the wall clock.
Left alone, a page's timeout for a worker's answer (reCAPTCHA's RPCs, 15 s)
would expire, fast-forwarded, before the worker could reply, and the page
would give up on its worker. So, during a load, a worker that is booting or
has messages to handle holds virtual time like a request in flight (the same
`LOAD_NETWORK_WAIT` cap applies). The owner pumps its workers while it waits,
and delivers any message that arrives before it lets time move on.
