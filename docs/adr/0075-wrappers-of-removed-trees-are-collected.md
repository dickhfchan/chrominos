# ADR-0075: Wrappers of removed trees are collected together

Status: accepted (2026-12-21).

## Context
The prelude made one wrapper per node and kept it in `cache`, a `Map`
from node id to wrapper that was never emptied. A node script had once
reached kept its wrapper, and everything script stored on it, for the
life of the page. Pages that rebuild their content keep allocating: on
YouTube, moving between videos replaces large parts of the page, and
Polymer stores its data, listeners and bound closures on the elements.
The V8 heap of the user's sessions grew until V8 stopped the process at
its ~1.4 GB limit ("Ineffective mark-compacts near heap limit"), after
about 12 minutes once the stylesheet copies were fixed. A local page that
adds and removes 2,000 elements 200 times held all of them (118,000 in a
300 MB heap snapshot) in `cache`.

Chrome frees a wrapper when its node is unreachable: Blink traces from
live wrappers through the DOM (parent, children, shadow roots, template
contents) and keeps the wrappers of every node in a reachable tree, so
what script stored on a node is never lost while script can still reach
it in any way.

## Decision
* **The document's tree keeps its wrappers.** A node whose top
  (`Document::owner_root`: tree root, then shadow host, then the
  `<template>` of a content fragment, up to the document or a detached
  node) is the document keeps its wrapper in `cache`, as before.
* **Any other tree's wrappers are a group.** Each such tree (a removed
  subtree, a fragment, a node never inserted, a created document) has a
  group, a `Set` of its wrappers; every member holds the group (through a
  `WeakMap`) and the group holds every member. Script reaching any
  member keeps them all; when none is reachable the group and its
  members are collected together. `loose` maps the ids to `WeakRef`s, so
  `wrap(id)` finds a live wrapper. The two maps drop their dead entries
  when they have doubled since the last sweep (and a MutationObserver its
  collected nodes likewise): V8 runs `FinalizationRegistry` callbacks only
  when idle, and in a YouTube session 69,000 dead entries had piled up.
* **Script mutations move wrappers between groups.** After an insertion
  (when the top changed), `removeChild`, and the replacement of children
  by `textContent`/`innerHTML`, every wrapped node of the moved subtree
  (`Document::owned_nodes`: descendants, shadow trees, template contents)
  is placed for its new top. Two host operations serve this, `ownerRoot`
  and `ownedNodes`.
* **What the prelude keeps for script does not hold nodes**, as Chrome's
  structures do not: a live collection (`childNodes`,
  `getElementsByTagName`…) drops its members at the end of the task that
  computed them (it recomputes them when next read, as before), so a
  collection a page keeps does not keep the nodes since removed from it;
  IntersectionObserver and ResizeObserver hold their targets through
  `WeakRef`s, and a collected target is no longer observed;
  MutationObserver registrations live on the observed node (a `WeakMap`),
  and the observer keeps only `WeakRef`s to its nodes for `disconnect`.
  A change so looks only at its node's and its ancestors' registrations,
  not at every registration of the page. In a YouTube session's 300 MB
  heap, 16,297 wrappers of removed trees were alive; 6,580 of them only
  through the collections and observers; the rest through the page's own
  objects (Polymer's template data and handlers), as in Chrome.
* **Pending work holds its node, as before:** an image or stylesheet
  load, a timer or a listener closes over the element it is for.
* QuickJS builds without `WeakRef` keep every wrapper, as before.

## Consequences
* Removed content is collected: the churn page stays under 300 MB of V8
  heap, where it passed 900 MB.
* A node removed by the engine (the parser, `document.open`) and not by
  script keeps its wrapper in `cache`, as before (a leak, not a loss).
* An engine-side change that connects a node script had detached (none
  is known) would leave its wrapper collectable while connected.
* Every new wrapper asks for its node's top, and moves between trees walk
  the moved subtree, as Chrome's insertion and removal steps do.
* The engine's own DOM still keeps removed nodes (their memory is
  outside the V8 heap): freeing them when their group is collected is
  left for later.

Checked against Chrome in `crates/chrominos-js/tests/gc.rs` (19 cases
with V8's `--expose-gc`; Chrome's answers recorded by
`scripts/js-oracle.py gc` with the suite's `flags.txt`).
