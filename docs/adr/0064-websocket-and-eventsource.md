# ADR-0064: WebSocket and EventSource

* Status: accepted
* Date: 2026-12-13

## Context
`WebSocket` and `EventSource` were the main network interfaces still
missing (SRS §6, API gaps). Chat, live updates, dashboards and many web
apps need them.

There was no WebSocket client. `reqwest` 0.12 has none, and the DevTools
server's `ws.rs` handles only the server side and plain TCP.
`EventSource` needs no new transport: since ADR-0033, `fetch()` bodies
stream as they arrive.

## Decision
* **`chrominos_net::websocket`: a blocking client, one thread per
  connection.**
  * **Opening handshake.** Sent as Chrome sends it:
    * the same headers, in the same order;
    * `permessage-deflate; client_max_window_bits` offered;
    * the page's origin;
    * cookies for the matching `http(s)` URL, with `Set-Cookie` from the
      response stored.
  * **Response checks.** Status 101, `Upgrade`, `Connection`, the accept
    key, the subprotocol, and the extensions. Each failure "fails the
    connection".
  * **`wss`.** rustls with the `ring` provider and webpki-roots. These are
    already in the build through reqwest, so nothing new is downloaded.
    ALPN is `http/1.1`.
  * **I/O.** Short read timeouts let one thread both read and write.
  * **Frames.** Masked client frames; fragmentation; ping answered with
    pong; UTF-8 checked, failing with 1007.
  * **Compression.** Compressed server messages are inflated with
    miniz_oxide (raw DEFLATE plus `00 00 ff ff`, window kept unless
    `server_no_context_takeover`). Client messages are sent uncompressed,
    which RFC 7692 allows.
  * **Closing**, as Chrome's `WebSocketChannel` does:
    * the server's close code is echoed;
    * after our close, the client waits up to 60 s for the server's close
      frame;
    * once both close frames are through, it waits 2 s for TCP to close;
    * `wasClean` is whether the server's close frame came.
* **Script side (`chrominos-js/src/websocket.rs` and the prelude).**
  * `wsOpen` starts the connection thread. Its events queue up, and
    `wsPoll` collects them every 16 ms, as `netRead` does for a streamed
    body.
  * Sockets are not counted as network work, so a page with an open
    socket still finishes loading.
  * Dropping the document's host ends each socket with 1001.
* **The `WebSocket` interface.** In the prelude, matching Chrome:
  * the constructor's checks and messages: scheme, fragment, and
    subprotocol tokens and duplicates;
  * mixed content blocked from HTTPS pages, except to localhost;
  * `bufferedAmount` counting queued bytes, including sends after
    `close()`;
  * `close()` code and reason checks;
  * `close()` while connecting fails the socket at once, firing `error`
    then `close` 1006.
  * `CloseEvent` is added.
* **`EventSource`.** In the prelude, over `fetch()`:
  * HTML §9.2's parser runs over the decoded stream: BOM, CR/LF/CRLF
    split across reads, comments, and the `event`, `data`, `id` and
    `retry` fields;
  * when the stream ends, it reconnects after `retry` with
    `Last-Event-ID`;
  * a response that is not 200 or not `text/event-stream` fails it.

## Consequences
* 65 cases recorded from Chrome 159 match (`tests/websocket`). The
  connections run against `tests/common/ws_server.rs`. The same server is
  the `ws-test-server` example, which Chrome is recorded against in real
  time by `scripts/gpu-oracle.mjs`.
* `wss` was checked by hand once against a public echo server: handshake,
  echo and a clean close.
* **Not done:**
  * compressing what the client sends;
  * HTTP proxies for WebSockets;
  * WebSockets over HTTP/2 (RFC 8441);
  * Chrome's limit of one connecting socket per host (connections here
    start at once);
  * `EventSource`'s CORS failure mode for cross-origin streams without
    `Access-Control-Allow-Origin`. That follows `fetch()`'s simplified
    check (FR-JS-7).
* Each socket polls every 16 ms while open, like a streamed fetch body.
