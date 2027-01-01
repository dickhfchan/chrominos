# ADR-0055: WebAssembly

* Status: accepted
* Date: 2026-12-12

## Context
Pages run WebAssembly through the `WebAssembly` namespace (WebAssembly JS
API, WebAssembly Web API):
* `validate`, `Module`, `Instance`, `Memory`, `Table`, `Global`, `Tag`,
  `Exception` and the error classes;
* `compile` and `instantiate`, which return promises;
* `compileStreaming` and `instantiateStreaming`, which read a `Response`.

Chrome's is V8's. Since ADR-0030, scripts run on V8 by default, and V8
ships the namespace. So the synchronous half already worked, with
Chrome's messages, and no runtime crate is needed. Two parts did not
work:
* **The promise API never settled.** V8 compiles on its background
  threads, then finishes the job with a task posted to the isolate's
  foreground runner. Nothing ran those tasks, so `await
  WebAssembly.instantiate(bytes)` waited forever. This V8 no longer has
  the `--no-wasm-async-compilation` flag.
* **The streaming functions were missing.** V8 installs them only for an
  embedder that registers a streaming callback, which hands V8 a
  `Response`'s bytes. Here `Response` lives in the prelude.

The QuickJS backend (`CHROMINOS_JS_ENGINE=quickjs`) has no WebAssembly.

## Decision
* **Foreground tasks.** `v8.rs` keeps the platform in a `OnceLock`.
  `run_jobs`, the microtask checkpoint, first runs the foreground tasks
  V8 has posted (`Platform::pump_message_loop`, at most 64).
* **`compile` and `instantiate`** are defined in the prelude over the
  synchronous `Module` and `Instance`:
  * The promise settles at the next microtask checkpoint, after the
    calling script, as in Chrome.
  * Error messages are V8's with the function renamed, e.g.
    `WebAssembly.Module()` becomes `WebAssembly.compile()`, which gives
    Chrome's text.
* **`compileStreaming` and `instantiateStreaming`** take a `Response` or
  a promise of one and check it as Chrome does:
  * the `Content-Type` must be exactly `application/wasm` (Chrome
    rejects parameters);
  * the status must be ok;
  * the body must be unread.

  They then compile the `arrayBuffer()`. Their messages are Chrome's
  ("Failed to execute 'compile' on 'WebAssembly': …").
* **A `Module` in a message** (`postMessage` to a worker, a port or
  another window) is shared: the message carries a number, and the
  receiver takes V8's compiled module for it, on its own thread. At most
  64 wait; the oldest goes when its receiver never came. Storing a module
  in IndexedDB throws `DataCloneError`, as in Chrome.
* The prelude's functions print as native code, as every platform
  function does (FR-JS-14), and their `length`s are Chrome's (1).

## Consequences
* Compilation runs on the page's thread. A very large module blocks
  the page while it compiles, where Chrome compiles in the background
  and streams. Compiling everything up front still gives tiered-up code
  later, because V8's tier-up tasks run through the same pump.
* WebAssembly in workers is V8's too, through the same prelude.
* Not supported: WebAssembly under QuickJS, and the CSP
  `wasm-unsafe-eval` check (Chrominos enforces no CSP).
* A WebAssembly runtime crate was approved, but none was added because
  V8 already covers the default engine. If the QuickJS fallback ever
  needs WebAssembly, the interpreter `wasmi` is the candidate. It would
  sit behind the same prelude surface, as host operations from
  `quickjs.rs`.

## Verification
`crates/chrominos-js/tests/wasm.rs` holds 41 cases recorded from Chrome
159 by `scripts/js-oracle.py wasm`, and Chrominos matches all 41:
* the namespace's members, `length`s and descriptors;
* synchronous and promise compilation;
* imports, link errors and traps;
* settling order;
* every streaming error;
* Memory, Table and Global.
