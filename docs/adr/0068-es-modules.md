# ADR-0068: Module scripts, import maps and dynamic import

Status: accepted (2026-12-13).

## Context
Until now `<script type=module>` was skipped and `nomodule` fallbacks ran
(FR-JS-1). Sites built with Vite, modern Next.js and similar ship
modules, and for many of them the `nomodule` fallback is either missing
or a reduced build. Chrome also runs module workers
(`new Worker(url, { type: 'module' })`) and extension service workers with
`"background": { "type": "module" }`.

Both engines can compile and link modules. V8 has
`script_compiler::compile_module`, `Module::instantiate_module` with a
resolve callback, and host callbacks for `import()` and `import.meta`.
QuickJS works through rquickjs's `Resolver` and `Loader`, behind the crate's
`loader` feature. That feature's one dependency, `relative-path`, was
already in the lockfile, so nothing was downloaded. What they need from the
page is the same either way: resolving specifiers against an import map, and
fetching with Chrome's checks.

## Decision
- **One page side, two engine sides.** The trait `engine::ModuleHost`
  covers what the page provides: `resolve(referrer, specifier)` and
  `fetch(url, json)`. `modules.rs` implements it as `PageModules`:
  - the document's `ImportMap`, which follows HTML §8.1.5.3–4: imports,
    scopes, trailing-slash prefixes, URL-like keys and `null` blocks.
    Several maps merge, and a key keeps its first address, as in Chrome;
  - the document base URL;
  - `fetch_module`, which requires an ok status and a JavaScript MIME type
    (a JSON one for `with { type: 'json' }`);
  - fetch time stays out of the script's budget, as `netTake`'s does.
- **The engine owns the module map.**
  - `ScriptEngine::eval_module` fetches and links a graph, starts
    evaluating it, and leaves the evaluation promise in a global slot.
  - The prelude hook `__moduleRan` attaches `reportError` to that promise.
    Parse, resolution and link errors, and what the module throws, all
    reach `window.onerror` as "Uncaught …" before the element's `load`,
    in Chrome's order.
  - A fetch failure anywhere in the graph is `ModuleFailure::Fetch`: the
    element gets `error`, with no exception, as in Chrome.
  - Modules are keyed by URL (`json:` before it for JSON modules), so a
    module runs once however often it is imported. Inline module scripts
    are never in the map.
  - JSON modules are compiled as `export default JSON.parse("…")` after a
    `serde_json` check.
- **V8.**
  - The resolve callback, the `import.meta` callback (`url` and
    `resolve`) and the `import()` callback reach `Shared` through the
    isolate slot.
  - `import()` resolves its specifier at once: a failure rejects at once,
    as Chrome's does. Otherwise it is queued, and `run_imports` (a new
    trait method, with an empty default) fetches, links and evaluates the
    queued imports as the network tasks they are in Chrome.
  - The Runner calls `run_imports` after the `async` scripts, before
    `load`, on every timer step and on every live task.
  - A graph already evaluated gives its namespace without waiting.
- **QuickJS.**
  - QuickJS keeps the module map, by module name.
  - An external module script enters it through a one-line module,
    `import "URL"`, whose name is marked as an entry. Inline modules get
    unique names mapped back to the document URL.
  - The resolver throws Chrome's `TypeError`s itself; rquickjs would
    throw `ReferenceError`s.
  - QuickJS runs `import()` as a job in its own queue, so its dynamic
    imports settle in the microtask checkpoint after the script.
- **Timing (HTML §4.12.1.1).** A parsed module script is deferred unless
  `async`. It joins `parser_deferred` with the `defer` classic scripts, in
  document order, or `parser_async`. That holds for the incremental
  parser and for scripts that `document.write` adds.
  - Inserted module scripts run after the inserting script. Inline ones
    run before the external ones inserted with them, since they have
    nothing to fetch.
  - Script-created script elements have the force-async flag, so
    `script.async` is true until it is set.
  - Module scripts run with `currentScript` null and in strict mode, with
    `this` undefined at the top level. Top-level `await` does not hold up
    the next script.
- **Classification.** `script_kind`: Classic, Module, ImportMap or Data.
  - A classic script with `nomodule` is a data block, as in any browser
    that runs modules.
  - The `language` attribute counts when there is no `type`
    (`language=vbscript` does not run).
  - `<script type=importmap>` registers when the parser reaches it. An
    external one gets `error`; invalid JSON is reported as Chrome reports
    it.
  - `HTMLScriptElement.supports()` gives Chrome's answers.
- **Module workers.**
  - `WorkerOptions.type` is validated with Chrome's message.
    `WorkerInit::module` runs the worker's script through
    `run_module_at`, with no element.
  - `importScripts` throws Chrome's `TypeError` in module workers.
  - Extension service workers with `background.type: "module"` start
    the same way.

## Testing
`tests/modules.rs` serves `tests/modules/pages` over HTTP from a small std
TCP server (Chrome loads no module script from file://). It compares each
page's final document with Chrome's, recorded by
`scripts/page-oracle.py modules`, which now serves a suite over HTTP when
the suite has a `serve-http` file. The 14 pages cover:
- graph order and evaluation once; `import.meta`; dynamic import;
- import maps with scopes; error reporting; `async` modules; cycles;
  top-level await; strictness;
- inserted modules; JSON modules; `supports()`; written modules; module
  workers.

All 14 match under V8 and under QuickJS.

Where Chrome's own order is a network race, for example between two
independent `import()` fetches, the page logs each chain to its own
attribute. It does the same where only the engine's wording differs
(SyntaxError messages).

## Consequences
- **Not done:**
  - `modulepreload` links;
  - CSS modules (`with { type: 'css' }`);
  - shared workers;
  - `import.meta.resolve` across realms;
  - prefetching module graphs with the preload scanner (an external
    module script's graph is fetched when it runs, one module at a time);
  - Chrome's `integrity` and `crossorigin` checks on modules.
- **Two gaps found on the way, both older:**
  - The tree builder drops whitespace text in `<head>`.
  - The window's named-properties proxy keeps V8 from throwing a
    `ReferenceError` for an assignment to an undeclared name in strict
    code (classic scripts included). A proxy cannot tell that store from
    `window.x = …`; fixing it needs a V8 named-property interceptor.
