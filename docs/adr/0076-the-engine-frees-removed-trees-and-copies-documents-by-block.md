# ADR-0076: The engine frees removed trees, and copies documents by block

Status: accepted (2026-12-21).

## Context
ADR-0075 lets V8 collect the wrappers of removed trees, but the engine's
own `Document` kept every node it ever made: an arena that only grows,
holding each removed node's text and attributes, and the canvases and
decoded images of removed elements. The page also copies the whole
document for every script task (it shows the copy while the task has the
document, NFR-PERF-17). The copy shared nodes, but still cost one count
per node: 11 ms for a million-node arena, paid for every task, and
growing as long as the page ran. Long YouTube sessions got slower the
longer they ran.

## Decision
* **The arena is stored in blocks of 256 nodes**, each shared between
  the document's copies until one of them writes to a node in it. A copy
  costs a count per block; a task copies only the blocks it wrote to. A
  million-node copy takes 16 µs.
* **A removed tree script cannot reach is released.** The prelude calls
  `releaseTree(root)` when a group's weak reference is found dead in its
  sweep (ADR-0075), and at once when script replaces content none of
  whose nodes it ever reached (`innerHTML`, `textContent`). The document
  drops the nodes' canvases, decoded images and other per-node state and
  empties their data; the script host drops its computed styles, scroll
  offsets and canvas surfaces for them. Node ids stay allocated: they are
  indexes that side tables and the engine's copies rely on.
* **A tree the engine still uses is kept**, though script reaches none of
  it: the running script (`document.currentScript`), scripts waiting to
  run, elements the parser still inserts into, and media elements with a
  player.

## Consequences
* A long-running page's task cost no longer grows with its arena, and
  removed content's text, attributes, pixels and images are freed.
* The ids themselves (a few dozen bytes each) are not reused; reusing
  them would need every side table and copy to drop them first.
* Anything new on the Rust side that refers to nodes script cannot reach
  must be added to `Host::holds_tree`.

## Verification
`copying_a_large_document_is_cheap` (chrominos-dom),
`removed_trees_are_released` and `trees_the_engine_still_uses_are_kept`
(chrominos-js), `wrapper_lifetime_matches_chrome` (ADR-0075).
