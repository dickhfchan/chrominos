# ADR-0026: Reusing computed styles by fingerprint

Status: accepted (2026-12-09)

## Context
Every style pass matched every element against the stylesheets and computed
its style, whatever had changed. A page's scripts ask for layout constantly
(a geometry read after any change to the document styles and lays it out
again), and the window restyles after every script task. Measured on a
signed-in YouTube watch page: 359 script layouts in one load, 27 s in
total, about 70% of it in the cascade. On the saved Wikipedia article one
style pass takes 37 ms; an animation that moves one element pays that on
every frame.

Blink restyles only what changed: a DOM mutation looks up *invalidation
sets* built from the selectors ("an element gaining class `open` may change
descendants with class `menu`") and marks those elements dirty
(`StyleEngine`, `RuleFeatureSet`, `StyleInvalidator`). That needs the
document to report every mutation to the style engine. Chrominos's document
is a plain arena that scripts, the parser and the engine edit directly, and
it is copied between the window and the script thread (NFR-PERF-12): there
is no one place that sees every change, and two copies have no shared
history.

## Decision
A style pass may be given a `StyleCache` (`chrominos_style::
compute_styles_cached`). It keeps, for each element, the style the last
pass gave it with fingerprints (64-bit hashes) of everything that style was
computed from. The next pass walks the whole tree as before, but for each
element first checks the fingerprints; if they all hold, it takes the kept
style and matches no selector.

An element's style is reused when all of these are as in the last pass:

* **its own attributes** and whether it is `:empty` (`own_print`);
* **its parent's style**, as the same allocation: a recomputed style that
  equals the old one keeps the old `Arc`, so an ancestor that was looked at
  again but did not change does not disturb its subtree;
* **its place**: its parent, whether it is the first or last element child
  and, if any selector has a sibling combinator or counts siblings, the
  elements before it (and after it, for `:nth-last-child()` and
  `:last-of-type`);
* **what its ancestors and earlier siblings show to other elements'
  selectors**: for each, the hash of the classes, ids and attributes that
  some selector tests on a compound *other than its subject*
  (`chrominos_css::ContextFeatures`, collected from the rules once per
  stylesheet set). A class used only as `.active { … }` is not part of it,
  so toggling it restyles one element; a class used as `.open .menu`
  is, and toggling it restyles the subtree.
* **which `:has()`s hold** for it, of those its id, classes, attributes or
  type can be tested by: their answers depend on its descendants and later
  siblings, which no print of the element covers, so each pass tests them
  again. Those on a selector's subject count in the element's own print,
  the others in what it shows. A Bloom filter of the names below each
  element, made at most once a pass, answers most of them without a walk;
* **the `visibility` a running animation gives it**
  (`StyleContext::animated_visibility`).

The whole cache is dropped when what every style depends on changes: the
stylesheets (by identity), the viewport, quirks mode, the defined custom
elements or the open popovers. A change of the root's font size makes
every element stale (`rem`). Documents with shadow trees are styled in
full, as before: slots are not fingerprinted.

With `@container` rules an entry also holds a print of the element's query
container ancestors and their sizes, and its own size if it is a container:
an element is stale when a container above it changed size or stopped
being one (YouTube's pages are full of container rules, and styling them
in full made every script layout cost about 70 ms).

The cache also keeps the index of the document's rules (`RuleIndex`) for
as long as its key holds, and `CustomProperties` compares by identity
first: an element that declares no custom property shares its parent's
map, so the comparison that decides whether a recomputed style is the old
one (`share`) no longer walks hundreds of inherited values per element.

The page and the script thread's layout each keep a cache
(`Page::style_cache`, `script_layout::Inputs::style_cache`).

Separately, a layout made for a script is kept from one task to the next
while the document's version (`Document::version`, counted by its mutating
methods) and the provider's generation (viewport, scroll offsets, image
sizes, fonts) are what they were when the task ended. Before, every task
began by dropping it, so a timer that reads one size laid the page out on
every tick.

## Consequences
* On a saved YouTube watch page with its comments (12,000 to 17,000
  elements, 2013 Mac Pro), a comment added and a size read took 960 ms on
  average and grew with every comment (1.5 s for the eighth); it takes
  250 ms and hardly grows. An inline style changed and a size read went
  from 146 ms to 86 ms: that remainder is the walk over the whole
  document, here and in layout.
* An unchanged Wikipedia article restyles in 1.6 ms instead of 37 ms; a
  script that changes one element's inline style and reads a size (the
  layout-thrash benchmark) spends 1.5 ms per read on a 1,000-element page.
  What remains is layout, which is still done in full.
* The check is on the *result's inputs*, not on a list of mutations: it
  does not matter who changed the document or which copy of it this is. The
  cost is that every pass still visits every element and hashes its
  attributes (about 1 ms for 4,000 elements).
* It is conservative where Blink is precise: a change to a context feature
  restyles the whole subtree, not only the elements whose selectors name
  that feature.
* Two refinements (2026-12-10, NFR-PERF-21), after a playing YouTube watch
  page restyled its whole document on every mouse press and every node
  appended to `<body>`:
  * *States by key.* `:hover`, `:active` and `:focus-within` are set on
    every ancestor of the element concerned, the root included. A state
    read in a context compound is recorded with one thing the compound
    also requires (its id, else a class, else its type; `state_ids`,
    `state_classes`, `state_types`, or `state_any` when it has none), and
    an element's state enters `print_for_others` only under the bits read
    on elements like it. `.menu:hover .item` no longer makes `<html>`'s
    hover a context feature.
  * *Place by key.* An element whose place among its siblings changed is
    restyled itself, but its subtree stays clean unless a selector reads
    the place of a non-subject element like it (`place_ids`, …,
    `place_any`): a structural pseudo-class in a context compound, or a
    sibling combinator whose right-hand side is not the subject. The
    parent's identity is checked separately (`CacheEntry::under`): a
    moved element has other ancestors.
* Three more (2027-01-01), after YouTube's comments kept a core busy for
  as long as they arrived, each one restyling all those before it:
  * *Place by answer.* A rule that reads the place of an ancestor
    (`.item:not(:last-child) b`, `.a + .b c`) reaches past that ancestor
    only as the selector from its compound leftward holds or not.
    `PlaceFeatures` files those selectors by their compound's key, and an
    entry keeps which of them held (`place_answers`): an element whose
    place changed keeps its subtree while they answer the same. An
    appended item restyles itself and the item that was last, not every
    item. This replaces `place_ids`, …, `place_any`, which are only asked
    (`PlaceFeatures::read_on`) in the pass where the rules changed.
  * *`:has()` by what it reads.* The fingerprint under which an element's
    `:has()` answers are kept covers only the names, attribute tests and
    states that selectors with a `:has()` mention (`HasReads`), not every
    attribute: an inline `style` changing anywhere made each `:has()` be
    tested again on all its ancestors and their siblings. The kept answers
    are dropped when the rules change, as they lack the new rules'.
  * The tables looked up for each element hash with `FastHasher`.
* Anything new that a style can depend on must be added to a fingerprint or
  to the cache key, or the cache will serve stale styles. Two guards:
  `cached_passes_give_the_styles_of_full_passes` applies 1,600 random
  changes and compares every pass with a full one, and
  `CHROMINOS_STYLE_CHECK=1` does the same on real pages, logging any
  element that differs.
* Dynamic pseudo-classes (`:hover`, `:focus`) can now be added without a
  full restyle per pointer move: the state becomes part of the element's
  fingerprints.

## Alternatives considered
* **Invalidation sets as in Blink**: precise, and no walk over unchanged
  subtrees, but every mutation path (script host, parser, engine, forms)
  would have to report to the style engine, and the copies of the document
  would have to carry dirty bits consistently. Deferred: the fingerprint
  check removes most of the cost with none of that coupling.
* **Dirty bits on nodes set by the document's mutating methods**: cheap,
  but unsound across the document copies the window makes while a script
  task runs, and public fields (`open_popovers`, adopted sheets) bypass
  the methods.
* **Sharing styles between similar elements** (Blink's
  `MatchedPropertiesCache`): saves computing, not matching, and matching is
  where the time goes.
