# ADR-0023: HTTP/2, with reqwest in place of ureq

Status: accepted (2026-12-08)

## Context
`chrominos-net` sent every request with `ureq`: a small blocking client
that speaks HTTP/1.1 only. Chrome speaks HTTP/2 to nearly every large site
(and HTTP/3 to some). Over HTTP/1.1 a page's requests to one host queue on
six connections, each of which needs its own TLS handshake (about a second
on a slow link); over HTTP/2 they share one connection. A comparison with
Rechrom (another Rust engine), which uses `hyper` with HTTP/2, showed the
difference; servers can also see which protocol a client speaks.

The crate is blocking by design: each load runs on its own thread, and the
limiter, the caches, cookies and record/replay sit around one function
that sends a request and returns a response.

## Decision
* **`reqwest` (on `hyper` and `h2`, TLS by rustls with the bundled web
  roots) replaces `ureq`.** It negotiates HTTP/2 by ALPN and falls back to
  HTTP/1.1, and decodes `gzip`, `br`, `zstd` and `deflate` bodies (the
  encodings Chrome accepts; `ureq` took `gzip` only).
* The client is asynchronous. It lives in one module, `transport`, on a
  two-thread tokio runtime of its own; `transport::send` blocks the calling
  thread until the whole response has arrived. Nothing else in the
  workspace is asynchronous or sees tokio.
* Redirects, cookies, caching, the per-host limiter, retries and
  record/replay are unchanged: `transport` does one request and nothing
  else. Timeouts: 10 s to connect; a response may send nothing for 45 s and take
  300 s in all. On HTTP/2 a response can wait a long time behind the
  others on its connection (the first limits, 10 s and 60 s, failed
  YouTube's 8 MB script behind its stylesheet on a slow link), so a dead
  connection is found by pinging it every 10 s instead, and the flow
  control window adapts to the link. The idle pool is as before (per-host
  limit, two minutes).
* **Not done:** the per-host limit of six still applies to HTTP/2 hosts,
  where Chrome allows 100 streams on the one connection (NFR-PERF-10 is
  written for HTTP/1.1); HTTP/3; and the TLS handshake is rustls's own, not
  a copy of Chrome's.

## Consequences
* More dependencies (tokio, hyper, h2 and the decoders): the release binary
  grows, and the first request starts a runtime.
* `CHROMINOS_NET_LOG=1` also prints the protocol of each response.
* Measured on public pages after the change: taobao.com 84 of 86 responses
  over HTTP/2, liliputing.com 53 of 53, no transport errors.
