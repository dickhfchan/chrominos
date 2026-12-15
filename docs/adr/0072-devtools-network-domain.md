# ADR-0072: DevTools' Network panel: network observers per tab context

* Status: accepted
* Date: 2026-12-13

## Context
Chrome's DevTools front-end, docked beside a Chrominos tab (ADR-0041),
showed an empty Network panel: the server answered `Network.enable` with
`{}`, as it answers every switch, and never sent a Network event. The
panel needs what Chrome's `InspectorNetworkAgent` sends: each request as
it starts and after each redirect, the headers each hop really sent and
received, the response, its body bytes and its end or failure, and the
bodies themselves on request (`Network.getResponseBody`).

Requests are made all over Chrominos: the navigation (`fetch_document`),
the preload scanner (background threads), stylesheets, images, fonts and
posters on scoped threads during the load, scripts' `fetch()` and
`XMLHttpRequest` on a thread per request, workers, frames, and the page's
own thread after the load. All of them go through `chrominos-net`, but that
crate is global: nothing in a request says which tab made it.

## Decision
* **Observers in `chrominos-net` (`observe`).** The network crate reports
  requests as protocol-neutral events (`WillBeSent`, `SentHeaders`,
  `ReceivedHeaders`, `Response`, `Data`, `Finished`, `Failed`) to observers
  registered for a *context*. A context is a number the embedder gives the
  threads that load for a tab: the browser uses the tab id, set where it
  already marks a loader thread as the tab's
  (`extension_api::set_thread_tab`). A thread a loader starts takes the
  context with it (`observe::carry` around the closure: the script thread,
  script requests, worker and frame loaders, the load's scoped threads,
  `preload_then`); a page's own thread takes the page's context when a
  DevTools client attaches (`Page::set_devtools`). Requests on threads
  without a context (the favicon, extension background pages) are not
  reported, as Chrome's page target does not list browser requests.
* **Hooks.** The fetch entry points (`fetch_inner`, `preload_wait`,
  `request_streaming`) start a tracker when the thread's context is
  observed; `open_following` reports each hop's headers (so redirects
  become `requestWillBeSent` with `redirectResponse`, as Chrome sends them)
  through a thread-local "request being sent". Buffered loads report
  response, body and end together when they complete; script requests
  report the response at its headers and the body as it streams, and a
  request dropped before its end (an abort) fails as `net::ERR_ABORTED`.
* **Off and free by default.** Without an observer, every hook is one
  atomic load; nothing is copied or kept. With one, a body is copied once
  per observed request.
* **Kinds.** Navigations are `Document`; script requests say `Fetch` or
  `XHR` (the prelude passes `'xhr'` to `netStart`); the preload scanner
  says what the element asked for (`observe::with_kind`); otherwise the
  URL's extension and then the response's MIME type decide.
* **Listed once.** A response that a preload already listed for the
  context since its last document is not listed again when the engine
  uses it, and a GET that joined a load in flight is never listed (the
  load in flight is): Chrome lists a preloaded resource once. That
  holds only if the page's own uses really find the preload, whatever
  the threads' timing: a preload claims its URL in the HTTP cache before
  its thread starts (`cache::claim`), so a request made after waits for
  it; and a load fetches each linked stylesheet once for all its passes
  (previews, scripts' layout, the finished page, and the parser's
  `<link>`s' `load` events and `sheet`, `SheetMemo` in the engine), as
  Blink loads a resource once per document until its `load` event, even
  one HTTP does not let it reuse (`no-store`).
* **The protocol in `chrominos-devtools` (`network.rs`).** `Network.enable`
  observes the target's context (`Backend::network_context`; by default the
  target id read as the hex tab id). Events are written as Chrome writes
  them: the document's request id is its loader id and later requests
  carry it; `documentURL`, `initiator` (`other` for the navigation,
  `parser` for subresources, `script` for `fetch`/XHR), `timestamp` on a
  monotonic clock anchored at the wall clock (Page events use it too, so
  the panel's DOMContentLoaded and load lines fall in place) and
  `wallTime`; `timing` with `requestTime` and the time to the headers;
  `encodedDataLength` from `content-length` and the head; protocol
  (`h2`/`http/1.1` from the transport), remote address and port, security
  state (loopback and HTTPS are secure), IP address space. Bodies are
  kept per session within Chrome's limits (100 MB in all, 10 MB each, or
  `maxTotalBufferSize`/`maxResourceBufferSize`), oldest dropped first;
  text types come back as text in their charset, others as base64.
  `getRequestPostData`, `clearBrowserCache`, `clearBrowserCookies` and
  `canClear…` are served.
* **Navigation order.** Chrome commits a navigation when the document's
  response arrives, before its subresources load, and the panel keeps the
  requests whose loader the new frame names. With Page events on, the
  Network domain sends `Page.frameNavigated` at the document's response;
  the session's own frameNavigated at the page swap is then left out (sent
  late, the front-end listed a request twice).

## Consequences
* The Network panel lists a page's requests with method, status, type,
  initiator, size, time, waterfall, headers (request headers as sent,
  cookies included, in the ExtraInfo events), preview and response.
  Checked by `tests/network.rs` (a local server's page with a stylesheet,
  a script, an image and a `fetch()`: sequence, fields, bodies, another
  tab's request not reported) and against a headless Chrome on the same
  page: every field Chrome's `requestWillBeSent`, `responseReceived` and
  `loadingFinished` carry (and `request`, `response`, `timing`) is present,
  each resource has Chrome's type, steps and initiator type. The real
  front-end was also driven against the server (screenshots of the list,
  Headers, Response and an image Preview).
* Differences from Chrome: DNS/connect/TLS/send timings are `-1`/0 (the
  transport does not expose them); `connectionId` is 0 and
  `connectionReused` false; one frame id (`main`) for frames' requests;
  `parser` initiators have no line or column, `script` ones no stack;
  `renderBlockingBehavior` is `Blocking` for every stylesheet and script;
  priorities are Chrome's usual ones per type, not computed;
  `dataReceived` comes once for a buffered load (Chrome sends chunks);
  memory-cache hits are not told apart from preload uses across contexts;
  no WebSocket or EventSource frames, `Network.getCookies`,
  `setCacheDisabled` (accepted, not honoured), request interception or
  throttling. Requests started before `Network.enable` are not listed, as
  in Chrome.
* What the panel shows is what Chrominos sends: subresource requests carry
  the document's `Accept` and no `Referer`/`Sec-Fetch-*`, and a no-store
  stylesheet the engine uses a fourth time is fetched again; both now
  show up in the panel and are the network crate's to fix.
