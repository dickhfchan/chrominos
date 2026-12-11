# ADR-0030: V8 as the JavaScript engine

Status: accepted (2026-12-09). Carries out the move ADR-0010 foresaw.

## Context
ADR-0010 chose QuickJS behind the `ScriptEngine` boundary and named the
trigger for V8: site bundles hitting the page's script budget. YouTube
does: replaying its home page, scripts ran into the 10 s budget, and
sampling the window showed the script thread interpreting JavaScript for
most of a 4 s load. The work on layout, style and the bytecode cache
(ADR-0026, 0027, 0029) left the interpreter as what remained.

Measured on this machine (Apple silicon), the same script in both engines:

| | QuickJS | V8 |
|---|---|---|
| objects | 700 ms | 17 ms |
| classes | 946 ms | 11 ms |
| closures and calls | 230 ms | 13 ms |
| strings | 180 ms | 86 ms |
| Map and arrays | 250 ms | 186 ms |
| RegExp and JSON | 485 ms | 110 ms |
| total | 2791 ms | 424 ms |

## Decision
`chrominos-js/src/v8.rs` implements `ScriptEngine` on the `v8` crate
(rusty_v8 158: V8 as a prebuilt static library), and is the default.
`CHROMINOS_JS_ENGINE=quickjs` selects QuickJS, which stays until V8 has
proved itself in use; the prelude and host are the same for both.

* **Boundary.** As ADR-0010 planned: `__host(op, ...args)` with plain
  values, `eval`, the microtask checkpoint. Microtasks run only in
  `run_jobs` (`MicrotasksPolicy::Explicit`).
* **Deadline.** V8 cannot be polled as QuickJS's interpreter is. A
  watchdog thread per engine terminates execution once the deadline
  passes; it stands down during host calls, whose network waits do not
  count (FR-JS-7), and a host call after the deadline terminates at once.
  A terminated run reports the same `interrupted` error.
* **Realms.** `__newRealm()` makes a `Context` with the page's security
  token (up to 64 a page), in place of QuickJS's spare contexts.
* **Unhandled rejections** come from V8's promise reject callback and are
  reported after the checkpoint, as before.
* **`document.all`.** V8 has [[IsHTMLDDA]] as *undetectable* objects made
  from a template so marked, and requires them callable. The crate does
  not wrap `ObjectTemplate::MarkAsUndetectable`; `__newHTMLDDA(prototype,
  call)` calls the C++ method by its Itanium-ABI symbol and returns an
  undetectable object whose prototype is the prelude's proxy.

`v8.rs` has two `unsafe` blocks, audited exceptions to
`unsafe_code = "deny"`: the scope of the promise reject callback (the
crate's `callback_scope!` is unsafe by design) and the call above. They
replace ADR-0020's when QuickJS goes.

## Consequences
* Measured in the window on YouTube's home page: "page ready" after
  0.86 s (2.8–4 s on QuickJS). The test suite (365) and the comparison
  pages (51) pass on both engines; the components test matches Chrome on
  both, `document.all` included.
* The release binary grows from about 17 MB to 77 MB. The first build
  downloads the prebuilt library (about 100 MB) and takes some minutes
  longer; the build is no longer possible offline from crates.io alone.
* Memory: V8's heap is not capped at 512 MB as QuickJS's was (running out
  of a capped V8 heap aborts the process). The window used 1–1.8 GB on
  YouTube against about 0.4 GB. To do: a near-heap-limit handler.
* The bytecode cache (ADR-0029) serves QuickJS only. To do: V8's code
  cache, which the same files could hold.
* The symbol call for `document.all` ties that feature to the Itanium C++
  ABI (macOS, Linux); it fails at link time, not at run time, elsewhere.
* `OwnedIsolate`s on one thread must be dropped in reverse order of
  creation (the crate asserts it); each script session has its own
  thread, and engines made on one thread are nested.

## Alternatives considered
* **Tuning QuickJS further**: the bytecode cache removed parsing; the
  table above is what remains.
* **JavaScriptCore** (system framework on macOS, JIT only for entitled
  processes) and **SpiderMonkey** (`mozjs`, built from source): neither
  is Chrome's engine, and "the same as Chrome" is the goal.
