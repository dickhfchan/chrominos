# ADR-0067: Incremental parsing and `document.write`

* Status: accepted
* Date: 2026-12-13

## Context
**How loads worked.** The engine parsed a page whole, then ran its
scripts. A `ParserView` detached the nodes after each parser-blocking
script and put them back before the next one, so each script saw the
document "parsed so far".

**What that could not do:**
* **`document.write`.** It parsed its text as a separate fragment and put
  it after the running script. An unclosed `<div>` could not wrap the
  rest of the page. A written `<script src>` did not run before the rest
  of the page, which is how ad and analytics tags chain. Writes from
  `async` scripts, and after load, did the wrong thing.
* **`async` scripts.** They ran with `defer` ones, in document order,
  before DOMContentLoaded.

## Decision
* **`chrominos_html::IncrementalParser`.** The parser keeps the input as
  one string and runs the tree builder token by token.
  * It stops after each `</script>` (`Pause::Script`).
  * The tokenizer is rebuilt over the string from a saved
    `TokenizerState`.
  * The document is swapped in and out of the tree builder, so script
    owns it between steps.
* **Insertion points.** They are a stack of offsets, one per running
  parser-blocking script, each just after that script's end tag.
  * `write` splices text in at the innermost one and shifts the others.
  * The parser then runs to the insertion point. A token cut off there
    waits for more input (a tag without `>`, a raw-text element without
    its end tag, a lone `<`, a cut-short reference). Text may stop
    anywhere.
* **Running the load (`Runner::parse_document`).** When
  `ScriptOptions::source` is given (the engine passes the page's HTML),
  the document is parsed again from it.
  * **Parser-blocking scripts** run when the parser stops at them, with an
    insertion point.
  * **External scripts that a `write` added** become the pending
    parsing-blocking script. The parser waits, and the load runs it once
    the writing script is done, then goes on with the rest of the written
    text.
  * **`defer` scripts** run after parsing, with `readyState`
    `interactive`, before DOMContentLoaded.
  * **`async` scripts** run when the parser next waits for an external
    script, else after DOMContentLoaded and before `load`. Chrome 159
    orders them this way on every run.
* **Preloading.** The engine's first full parse stays. It drives preload
  scanning and the first preview, and its external scripts are fetched
  concurrently up front, keyed by URL. Only scripts that `write` adds are
  fetched when they are reached.
* **The `document.write` call itself** (host ops `docWrite` and
  `docWriteResume`). Inline scripts the written text contains are handed
  back to the prelude, which runs each one before `write` returns, with
  its own insertion point. HTML's ignore-destructive-writes counter makes
  writes from external scripts with no insertion point (`async` and
  `defer`) do nothing.
* **Writes with no parser.** Any other write with no parser opens the
  document: its children go, and a script-created parser takes input until
  `document.close`. In that parser, external scripts are fetched and run
  by the prelude. `document.open` does nothing while the load's parser is
  running.
* **Fallbacks.** Loads with `document_start` content scripts keep the
  `ParserView`: those scripts must run before `<html>` has content. So do
  documents given without source. There, `write` keeps the old behaviour.
* **Serialisation.** It now escapes `<` and `>` in attribute values, as
  Chrome 159 does.

## Consequences
* **Tests.**
  * 20 pages recorded from Chrome 159 (`tests/docwrite`,
    `scripts/page-oracle.py`) end with Chrome's document. They cover:
    written markup and partial tags, synchronous and blocking written
    scripts, ad chains, ignored writes, writes into tables and `<head>`,
    open/write/close after load, and the order of blocking, async and
    defer scripts.
  * They pass under V8 and QuickJS. All 52 comparison pages stay within
    budget.
* **Cost.** Pages with scripts are parsed twice. Parsing is a small part
  of a load next to fetching and running scripts.
* **Not done:**
  * `document.open` does not remove event listeners or reset the window.
  * A write from an `async` script that runs during parsing is ignored, as
    in Chrome; Chrome would sometimes abort the parser with `open`, which
    is not modelled.
