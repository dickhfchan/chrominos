# ADR-0069: QuickJS is an optional build feature

Status: accepted (2026-12-13). Amends ADR-0010, ADR-0029 and ADR-0030.

## Context
V8 has been the engine since ADR-0030. QuickJS stayed compiled into every
build so that `CHROMINOS_JS_ENGINE=quickjs` could select it, which kept:

* a second engine to check the prelude against, so that it does not come
  to rely on V8 quirks;
* a fallback for targets where no prebuilt V8 library exists.

Every build still paid for it, though. The QuickJS C sources compile with
each clean build. `quickjs.rs` and the QuickJS-only bytecode cache
(`bytecode.rs`, ADR-0029) are about 800 lines. Default builds never run
them.

## Decision
* **A `quickjs` cargo feature, off by default.** It is declared on
  `chrominos-js` (making `rquickjs` optional), and passed through by
  `chrominos-engine` and `chrominos-shell`. Without the feature,
  `quickjs.rs`, `bytecode.rs` and the `rquickjs` dependency are left out
  of the build.
* **Turning it on:** `cargo build --features chrominos-shell/quickjs`, or
  `--features quickjs` on one of those crates. Then set
  `CHROMINOS_JS_ENGINE=quickjs` at run time, as before.
* **Without the feature:**
  * `CHROMINOS_JS_ENGINE=quickjs` gives a script error naming the missing
    feature. It does not silently fall back to V8, because a test run that
    asked for QuickJS must not pass on V8.
  * `enable_bytecode_cache` stays public but does nothing. The cache only
    ever held QuickJS bytecode.
* **The script thread's stack size** (16 MiB) moves from `quickjs.rs` to
  `lib.rs`, since both engines use it.
* **Kept rather than deleted:** the code still builds and its tests still
  pass with the feature on. Deleting it would lose the cross-check and the
  fallback for little further gain.

## Consequences
* Default builds no longer compile QuickJS. `cargo tree -p
  chrominos-shell` lists no `rquickjs`. `Cargo.lock` is unchanged, because
  optional dependencies stay locked.
* Cross-checking the prelude needs the feature:
  `CHROMINOS_JS_ENGINE=quickjs cargo test -p chrominos-js --features quickjs`
  (TESTING.md).
* NFR-PERF-18 (the bytecode cache) applies only to QuickJS builds. V8 builds
  rely on V8's own compile speed, as in ADR-0030.
