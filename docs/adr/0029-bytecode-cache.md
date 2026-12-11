# ADR-0029: A disk cache of compiled scripts

Status: accepted (2026-12-09)

## Context
QuickJS compiles a script to bytecode before running it. Sampling the
window loading YouTube's home page, compilation (parsing, scope and label
resolution) was about 1.5 s of the script thread's 6.2 s: the page's
scripts are several megabytes and the same files on every visit. Chrome
keeps V8's code cache on disk for the same reason.

QuickJS can serialise a compiled script (`JS_WriteObject`) and read it
back (`JS_ReadObject`). rquickjs wraps these for modules only, and reading
is `unsafe` there too: QuickJS does not verify bytecode, so reading bytes
that are not bytecode it wrote is undefined behaviour.

## Decision
`chrominos-js/src/bytecode.rs` runs a classic script through a cache when
it is external (its name is an `http(s)` URL) and at least 16 KiB:

* The file is named by SHA-256 of the engine build (QuickJS's version,
  the crate's version, architecture, pointer width), the script's URL
  (bytecode holds it for stack traces) and its source. A changed script,
  URL or engine is another file.
* A file is `CHRQBC01`, the bytecode and the bytecode's SHA-256. One that
  is cut short or damaged is not read. If QuickJS refuses what was read,
  the file is deleted and the script compiled.
* A miss compiles with `JS_EVAL_FLAG_COMPILE_ONLY`, serialises, writes the
  file on another thread (to a temporary name, then renamed) and runs the
  compiled function, which is what `JS_Eval` does without the flag.
* The directory is `bytecode/` in the HTTP cache's directory
  (`CHROMINOS_CACHE_DIR`; `CHROMINOS_CACHE=0` turns both off). The window
  and the headless commands enable it; the library does not unless asked
  (`enable_bytecode_cache`). At start a cache over 512 MiB is pruned to
  384 MiB, oldest files first.

The module is an audited exception to `unsafe_code = "deny"`, like
those of ADR-0020, ADR-0021 and ADR-0028. Each `unsafe`
block states why it is sound.

Inline scripts are not cached: they are mostly small or unique per load
(a page's data), and would fill the cache with files never read again.

## Consequences
* Measured replaying YouTube's home page: evaluating its scripts 2.3 s
  with an empty cache, 0.9–1.2 s with a full one; 11 files, 43 MB.
* **Trust.** The bytecode read is trusted. The checksum catches damage,
  not forgery: whoever can write the user's cache directory can make the
  browser run bytecode of their choosing, and malformed bytecode can
  corrupt memory. The same holds for Chrome's code cache; that party can
  already replace the user's cookies and cached scripts.
* A panic in a host function called from a cached script surfaces as the
  script's exception rather than resuming on the Rust side (rquickjs's
  check for it is private); host functions do not panic by design.
* Source text is kept in the bytecode, so `Function.prototype.toString`
  and stack traces are unchanged (tested).

## Alternatives considered
* **Caching in memory only**: helps a reload, not the next launch.
* **Keying by URL and HTTP validators**: cheaper than hashing megabytes,
  but a wrong hit runs the wrong program; hashing 8 MB takes ~20 ms.
* **Lazy compilation of functions**: what V8 does first; a change to
  QuickJS itself.
