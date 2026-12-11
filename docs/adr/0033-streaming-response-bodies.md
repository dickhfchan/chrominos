# ADR-0033: Script responses stream their bodies

Status: accepted (2026-12-10).

## Context
`fetch()` and `XMLHttpRequest` handed script a response only once its
whole body had arrived: the request ran on a thread that read to the end,
and `netTake` joined it. `Response.body` was a stream made from bytes
that were all already there.

Chrome resolves `fetch()` at the response's headers (Fetch §4.6
"HTTP-network fetch" step 12) and delivers the body through
`response.body` as the network gives it; `XMLHttpRequest` enters
`LOADING` and fires `progress` while the body arrives (XHR §3.6.1).

YouTube depends on this. Its player asks for video with one long `POST`
to `googlevideo.com/videoplayback` whose answer the server sends at about
the pace the video plays, and it appends each piece to its
`SourceBuffer` as it reads it. Here the first such response (3 MB) took
26 s to complete and the player got nothing until then, so
`watch?v=jCSYuYhRNZ0` sat on its spinner: the video "never started", and
every later response stalled the same way.

## Decision
Responses to script requests are delivered in two steps, headers and then
body, as in Chrome.

* **Network** (`chrominos-net`): `transport::open` returns at the
  headers with an `Open` whose `chunk()` reads the decoded body piece by
  piece; `open_following` follows redirects to the last response's
  headers. `request_streaming` gives a `StreamingResponse` whose
  `next_chunk()` blocks the calling thread for the next piece. The
  connection slot (`limiter::Permit`) is held until the body ends or the
  response is dropped. The request log and the recording (`replay`) are
  written when the body ends. `request` is `request_streaming` read to
  the end.
* **Host** (`chrominos-js::net`): each request's thread writes what
  arrives into a shared `Flow` (headers, unread body bytes, end).
  `netReady` means the headers are here; `netHead` returns them after
  the CORS check; `netRead` takes the bytes received since the last read
  and says whether the body has ended or failed; `netDone` says the
  whole body is here; `netAbort` stops reading, which closes the
  response; `netTake` still waits for the whole response (synchronous
  XHR, stylesheets, images).
* **Script** (`prelude.js`): `fetch` resolves at the headers. If the
  body is already complete it is handed over whole, as before; otherwise
  `Response.body` is a `ReadableStream` whose `pull` takes chunks from
  `netRead`, and the body methods read that stream. Aborting the
  request's signal errors the stream with the signal's reason and stops
  the download, and so does cancelling the stream. `XMLHttpRequest` goes
  to `HEADERS_RECEIVED` at the headers, then to `LOADING` with
  `readystatechange` and `progress` (at most every 50 ms, as Chrome
  throttles them, with `loaded`, and `total` from `Content-Length` when
  the body is not content-encoded), `responseText` growing as the text
  decodes, and `DONE` at the end. `abort()` and `timeout` stop the
  download.
* **Loads that end in a screenshot**: the runner keeps waiting for the
  network while nothing new has arrived (headers, body bytes, an end)
  and a request still receiving is under 2 s old, as it did for whole
  responses, so headless results do not change.

Body bytes cross the host boundary as binary strings (one char per
byte), as whole binary bodies already did.

## Consequences
* A streamed body is usable from its first bytes: YouTube's player gets
  video while the rest of the response still arrives.
* Script that never reads a body leaves its bytes in memory until the
  page goes. Chrome instead stops reading the socket when its data pipe
  is full; there is no such backpressure here yet.
* Waiting for each piece polls every 16 ms (the existing network poll),
  so a piece reaches script up to 16 ms after it arrives.
* Tested by `response_bodies_stream_as_they_arrive`: a local server
  holds back the end of a body until the page has asked for `/release`,
  which the page does only after it has read the first part through
  `fetch`'s reader and through XHR's `LOADING` state.
