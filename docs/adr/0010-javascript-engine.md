# ADR-0010: QuickJS (via rquickjs) behind an engine-agnostic host boundary

* Status: accepted; the default engine is V8 since [ADR-0030](0030-v8-engine.md), QuickJS selectable
* Date: 2026-12-05

## Context
Real sites need JavaScript to render as Chrome does. Baidu builds its
search box and injects its CSS-module styles from script. Baidu's `<head>`
also carries `<noscript><meta http-equiv=refresh>` that redirects engines
without JavaScript to a legacy page. Google's homepage loads ~1 MB of
script. Backlog item FR-JS-1 asked for an engine choice recorded in an ADR.

Our crates are `unsafe_code = "forbid"`. Third-party crates (tiny-skia,
rustybuzz) may use `unsafe` internally. Candidates, measured or checked on
macOS (Apple silicon), Rust 1.88:

| | Boa (`boa_engine` 0.22) | QuickJS (`rquickjs` 0.15) | V8 (`v8` 158) |
|---|---|---|---|
| Implementation | pure Rust | C (bundled, built by `cc`) wrapped in a safe Rust API | C++; prebuilt static library downloaded at build time |
| Build | slow (large crate graph), no C toolchain | ~60 s first build; needs a C compiler (Xcode CLT, present for Chrome-oracle work anyway) | ~100 MB+ download per target, GN/ninja to build from source |
| Binary size | +5–8 MB | **+~1 MB** (release `chrominos` 8.8 MB) | +30–40 MB |
| Conformance | ~90% test262, gaps in newer built-ins | ES2023+, near-complete test262 | complete; it *is* Chrome's engine |
| Speed on site bundles | tree-walking/bytecode interpreter, roughly 10–50× slower than QuickJS on large bundles | fast interpreter; parses MB-sized bundles in tens of ms | JIT; fastest |
| Runaway scripts | iteration/recursion limits only (no wall clock) | interrupt handler, polled by the interpreter: a wall-clock deadline (spiked: `for(;;){}` stops at the deadline) | `TerminateExecution` from a watchdog thread |
| Our boundary | safe, but deriving `Trace` emits `unsafe impl` into our crate (forbidden) unless we avoid GC-managed host data | safe closures (`Function::new`), no `unsafe` in our code (spiked under `forbid`) | safe API, but scopes and handles make bindings verbose |

## Decision
We use **QuickJS through `rquickjs`** for milestone 1, and keep the engine
replaceable:

* A new crate `chrominos-js` (layer 2: depends on dom, css, net, html, style) owns script execution. Everything engine-specific sits in `quickjs.rs` behind the `ScriptEngine` trait (`install_host`, `eval`, `run_jobs`), so all `unsafe` stays inside `rquickjs`.
* The DOM is **not** bound class by class. The engine exposes one native function, `__host(op, ...args)`, which exchanges plain `HostValue`s (numbers, strings, arrays) and passes nodes as arena indices. The DOM classes, events and timers are written in JavaScript on top of it (`prelude.js`). A V8 backend then needs only value conversion, one function, `eval` and the microtask queue; the bindings move unchanged. This mirrors how Blink keeps `core/dom` independent of `bindings/core/v8`.
* Every `eval` runs under a wall-clock deadline (per script 2 s; per page 10 s of execution time, excluding network waits), with memory (512 MB) and native stack (4 MB) caps. Script errors are caught, logged with a `[js]` prefix and never abort the page.
* Timers run on **virtual time** up to 3000 ms after `load`, matching the `--virtual-time-budget=3000` the Chrome oracle uses (ADR-0005), so screenshots of both engines capture the same script state.
* The HTML parser's scripting flag follows whether JavaScript runs (`CHROMINOS_JS=0` disables both), so `<noscript>` is raw text when scripts run (HTML §13.2.5.1), and the UA sheet hides it.

## Consequences
* Real sites run their scripts with fast startup and a small binary. The safe-Rust rule holds for our code.
* A C toolchain is now a build requirement (documented in the README). The build stays fully offline and reproducible from crates.io sources.
* Each host op crosses the boundary once per call. Wrapper objects are cached per node, so `===` identity holds. Bulk DOM work is slower than native bindings, which is acceptable until profiling says otherwise.
* Milestone-1 semantics are simplified (SRS §6): classic scripts run after parsing in document order (deferred, not parser-blocking), `async` behaves like `defer`, module scripts are skipped and `nomodule` fallbacks run, and scripts see no layout (`getBoundingClientRect` returns zeros, `getComputedStyle` reads inline style only; geometry and computed style since [ADR-0016](0016-layout-for-scripts.md)).
* Moving to V8 later means writing `v8.rs` implementing `ScriptEngine`. The trigger is when site bundles hit the page budget or conformance gaps in QuickJS.

## Amendment (2026-12-05): live script context after load
User input must reach page listeners (SRS FR-JS-9): Baidu's search box is a
script component with no `<form>`. The context therefore outlives the load:

* `start_session` runs the scripts on a dedicated thread (16 MB stack) and
  keeps the QuickJS context there as a `ScriptSession`. Its state is
  `!Send` (`Rc` host closure), so it never leaves that thread; the `Page`
  holds only a channel to it, which keeps `Page: Send` for the shell's
  loader threads. Dropping the session ends the thread.
* The document stays owned by the `Page`. For each task (an input or a
  poll) it is *lent*: moved to the script thread (`mem::take`, O(1)) and
  moved back with an `InputOutcome` (default allowed, navigation, focus,
  DOM changed, new URL, next wake-up). One owner at any time, no locks.
  The embedder's own edits (typing) are made between tasks, then
  announced with an `input` event.
* Timers stay on virtual time during the load (matching the oracle's
  `--virtual-time-budget`), then follow the wall clock. Network responses
  are waited for during the load but only *delivered when they have
  arrived* afterwards, so an input never blocks on the network (keystrokes
  on baidu.com went from 0.9–2.8 s to ~35 ms). The shell's event loop
  polls each page at `Page::script_wake()`, as a browser's event loop
  would run the next task.
* Per-listener limits rise from 2 s to 5 s for input tasks: the user is
  waiting for that one task.
* Time a host call spends blocked on the network (`netTake`) moves the
  running code's deadline back (`ScriptEngine::deadline_cell`) and is
  excluded from the page budget: the limits bound computation, and a
  slow server must not abort a handler mid-way (Baidu's captcha did not
  mount when its config request took over 2 s).
* The window (not `render` or the comparisons) ends the load at the
  `load` event (`set_interactive_loads`): the page is shown and used
  while timers, responses and late module scripts run in the live
  session. Load-time responses are polled like live ones; virtual time
  pauses only for requests younger than 2 s, so telemetry never holds a
  load. After load, inserted scripts are fetched on their own threads
  and run on a later poll, and a stylesheet's `load` marks the document
  changed so the page restyles (from a memo, never blocking).

