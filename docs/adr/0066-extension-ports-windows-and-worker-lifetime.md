# ADR-0066: Extension ports, windows and the service worker's lifetime

* Status: accepted
* Date: 2026-12-13

## Context
ADR-0060 gave extensions one-off messages (`runtime.sendMessage`,
`tabs.sendMessage`) but no long-lived connections. `runtime.connect`
threw. Extensions that keep a channel open between a content script, the
popup and the background worker could not run. There was no
`chrome.windows` either, though tabs already carried a `windowId`. And
the background worker, once started, ran until the extension was turned
off, where Chrome stops an idle one.

Chrome's behaviour was recorded with test extensions in a scratch headless
Chrome (TESTING › Extensions against Chrome). The extensions and Chrome's
answers are kept in `crates/chrominos-js/tests/extensions/`.

## Decision

### Ports
* **Opening.** `runtime.connect([extensionId], [connectInfo])` offers a
  port to every other context of the extension: its worker and its pages,
  as `sendMessage` does. `tabs.connect(tabId, [connectInfo])` offers it to
  the extension's content scripts in that tab. `frameId` picks one frame
  and `documentId` one document.
* **Who receives.** Each context answers whether it had an `onConnect`
  listener. A context without one drops out. When no one is left, the
  opener's `onDisconnect` fires with `lastError` "Could not establish
  connection. Receiving end does not exist." The same happens at once when
  there is no context at all: no worker, a tab with no content script, an
  unknown tab or frame, or another extension's id (`onConnectExternal` is
  not offered).
* **The browser side.** `extension_api` keeps a channel per port: the
  opener's end and the receivers' ends. An end is a context, plus the
  extension's world there for a content script. The channel id is
  returned to the opener at once.
* **Messages.** A message from the opener reaches every receiver. A
  receiver's message reaches the opener only. The ordering holds because
  each context's mail is a FIFO.
* **The `Port` object.** It has Chrome's own properties, in Chrome's
  order: `sender`, `onMessage`, `onDisconnect`, `name`, `disconnect`,
  `postMessage`. The prototype has nothing but `constructor`.
  * The opener's `sender` is `undefined`.
  * A receiver's `sender` is `sendMessage`'s sender: `id`, `url`,
    `origin`, plus `tab`, `frameId`, `documentId` and
    `documentLifecycle` from a content script.
* **What `postMessage` sends.** Messages travel as JSON, as Chrome's do:
  * `undefined` and `NaN` arrive as `null`, a `Date` as its string, a
    `Map` or `RegExp` as `{}`, and `toJSON` is used.
  * A function, a symbol or a cyclic value throws "Could not serialize
    message."
  * No argument throws a `TypeError`, "Insufficient number of
    arguments."
  * Posting on a closed port throws "Attempting to use a disconnected
    port object".
* **Disconnecting.**
  * `disconnect()` at any end closes the channel for everyone. The other
    ends' `onDisconnect` fires without an error; the caller's own never
    does. A second `disconnect()` does nothing.
  * With two receivers (a worker and an extension page, say), the first
    to disconnect closes the opener's port. Chrome does the same.
  * A listener that throws does not disconnect.
* **When a context ends.**
  * A document navigated away, a closed tab or a stopped worker is
    dropped from its channels.
  * An opener that goes away closes its channels.
  * A channel whose receivers have all gone disconnects its opener
    without an error. Chrome does the same for a closed or navigated tab.
  * A tab's removal (`update_tabs`) drops its documents' ends at once,
    without waiting for the page thread to end.
* **Argument checks.** The checks and their wording are Chrome's, as
  `TypeError`s:
  * `Error in invocation of runtime.connect(optional string extensionId,
    optional object connectInfo): No matching signature.`
  * `… Error at parameter 'connectInfo': Error at property 'name':
    Invalid type: expected string, found integer.`
  * `… Unexpected property: 'x'.`
  * `… Invalid extension id: 'x'`

### Windows
* **One window.** Chrominos has a single browser window. `chrome.windows`
  describes it as Chrome describes a window:
  * `id` 1, `type` `normal`, `state`, `focused`;
  * `left`, `top`, `width` and `height`: its outer frame in CSS pixels;
  * `incognito` and `alwaysOnTop` false;
  * `tabs` only when `populate` is asked for.
* **Reporting.** The shell reports the window to
  `extension_api::update_window` on every refresh, on focus changes, and
  on moves and resizes. Its tabs carry the same id as `windowId`.
  `WINDOW_ID_CURRENT` (-2) names it wherever a window id is taken,
  including `tabs.query`; `WINDOW_ID_NONE` is -1.
* **Reading.** `get`, `getCurrent`, `getLastFocused` and `getAll`
  (`populate`, `windowTypes`) answer at once. An unknown id gives "No
  window with id: N." through `lastError` or a rejection.
* **`update`.** It runs on the main thread: `focused` raises the window,
  `state` minimises, maximises or makes it full screen, the bounds move
  and size it, and `drawAttention` asks the dock for attention. It answers
  with the window as it now is.
* **`create`.** It opens its tabs in the one window, through the same
  request `tabs.create` makes, one tab per URL in order (relative URLs are
  the extension's). With `tabId`, that tab is selected. It answers with
  the window and the new tabs, which carry Chrome's `pendingUrl`.
* **`remove`.** It closes the window, as closing it by hand does: the
  browser quits.
* **Events.** `onFocusChanged` fires with the window's id when it gains
  the focus and with `WINDOW_ID_NONE` when the browser loses it.
  `onBoundsChanged` fires with the window when it moves or is resized.
* **Argument checks.** These are Chrome's. For example, `windows.get('x')`
  gives "Error in invocation of windows.get(integer windowId, optional
  windows.QueryOptions queryOptions, optional function callback): No
  matching signature.", and an unknown property in `createData` gives
  "Unexpected property: 'urll'."
* **Not as Chrome.** With one window:
  * `create` gives no second window, no `onCreated`, and no focus change;
  * `remove` of that window quits;
  * `onCreated` and `onRemoved` never fire.

  `windows_as_in_chrome` names these lines and holds Chrominos to its own
  answers there.

### The service worker's lifetime
Recorded in Chrome (`tests/extensions/lifetime`, with Chrome's 30 s):
* An idle worker stops after 30 s and is started again by the next event
  it listens to. Its globals start afresh.
* A port held open without messages does not keep it running. When it
  stops, the port's other end hears `onDisconnect`, without an error.
* A message it has not yet answered (its listener returned `true`) keeps
  it running.
* Messages on a port, in either direction, keep it running.

Chrominos does the same:
* **What counts as activity.** Each worker has a last-active time. Any
  mail to it (an event, a message, a port message, a reply) and any
  `chrome.*` call it makes sets that time to now.
* **Stopping.** The worker's thread stops it once all of these hold:
  * the idle time has passed (`set_worker_idle_timeout`, 30 s);
  * no mail is waiting;
  * it holds no unanswered message less than five minutes old (Chrome's
    limit for one event). A message stops counting when it is answered
    or when its sender goes away.
* **When it stops.** Its context ends (its ports disconnect) and the
  extension's card shows "service worker (Inactive)".
* **Starting again.** The worker reports each event it adds a listener
  to: Chrome's lazily registered listeners. A stopped worker is started
  again before an event, message (`runtime.onMessage`) or connection
  (`runtime.onConnect`) it listens to is sent. The new worker's context
  is known before its script runs, so what is sent to it waits in its
  mailbox and is delivered after its top-level script has added its
  listeners.
* **Turned off.** An extension turned off or removed
  (`stop_background`) is not started again by events.
* **Differs from Chrome.** This differs from the request that started
  this work, which said an open port would keep the worker alive.
  Chrome's own behaviour, recorded above, is what Chrominos follows.

### The clock after load
Recording the ports cases showed a fault in the engine's timers. After load,
the prelude's clock (`vnow`, which `performance.now()` also reads) moved
forward only when a timer ran. A timer set by a message, input or mail
handler therefore counted from the last timer's time, not from now. After a
quiet second, `setTimeout(f, 1000)` fired at once.

Each live task now starts by moving the clock to the wall clock's time,
using a `__setNow(t)` hook (it never moves the clock back).

## Consequences
* Extensions that hold a port open now work, and their errors read as
  Chrome's:
  * a content script talking to the worker;
  * a popup talking to its worker;
  * the worker talking to a tab's content script.
* **Ports are unordered across contexts.** A message posted on one port is
  not ordered against a message on another, as in Chrome.
* **Timers after load count from the moment they are set.** This affects
  every page, not only extensions.
* Extensions that read or focus the window (`windows.getCurrent`,
  `getLastFocused`, `update({focused: true})`) get Chrome's answers.
* A worker no longer runs for ever. Extensions that rely on globals
  surviving more than 30 s of quiet break in Chrominos as they do in
  Chrome.
* **Not done:** `runtime.onConnectExternal`, `connectNative` and
  structured-clone messaging, which Chrome has only behind a flag.
