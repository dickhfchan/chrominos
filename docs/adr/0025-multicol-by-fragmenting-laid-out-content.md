# ADR-0025: Multi-column layout by cutting laid-out content

Status: accepted (2026-12-09)

## Context
`columns`, `column-count` and `column-width` were parsed but did nothing
beyond making a formatting context: the content stayed in one wide column.
Wikipedia's reference lists, news sites' link lists and many footers are
multi-column, and without columns they are several times as tall as in
Chrome, so everything after them is somewhere else.

Blink lays out multi-column content with block fragmentation built into
every layout algorithm: each one can stop at a given block offset, return a
break token, and resume from it in the next column
(`ColumnLayoutAlgorithm`, `BlockBreakToken`). Chrominos's layout
algorithms produce one fragment per box, with absolute positions, and have
no notion of resuming.

## Decision
A multi-column container lays its content out once, as one column of the
used column width, with the ordinary algorithms. The resulting fragments
are then cut into columns (`layout/src/columns.rs`):

* `break_at` decides where a column that starts at a given offset ends. It
  looks only at what straddles the column's end: a box that cannot be
  broken moves whole to the next column (or overflows, if it starts the
  column); in a box with lines the break goes between two lines, leaving at
  least two on each side; margins next to a break are dropped.
* `split` divides the fragment tree at that offset. A box that is cut
  becomes two fragments with the same node; each loses its border on the
  cut side, and the first reaches to the column's end, as in Blink.
* Each column's fragments are translated to the column's place.

Balancing follows Blink: start from the content height divided by the
column count (at least the tallest unbreakable piece), and while that needs
more columns than there are, grow by the least space shortage any column
reported. Only `break_at` is repeated; nothing is laid out again.

Lines are found from the fragments: the inline pieces of a box whose
vertical extents overlap are one line.

## Consequences
* Every layout algorithm is untouched, and multi-column works at once for
  whatever they can lay out.
* A box is cut only where its fragment can be cut: a table between its
  rows, a flex or grid container between its items' rows (their gaps are
  dropped at a break like margins). Blink can also break inside a flex
  item or a table cell; here those move whole.
* What depends on the column during layout is wrong after a break: a
  float beside which later lines were shortened may now be in another
  column, and an absolutely positioned box keeps the static position of
  the uncut flow.
* `column-span: all` is done for children of the container: the fragments
  before and after a spanner are cut into columns separately, and the
  spanner is laid out again at the container's width in between. A
  spanner deeper in the tree would need its ancestors cut around it.
* Forced breaks (`break-before`, `break-after`) are found in the
  fragments like any other break point; the margin after one is kept by
  starting the next column that much earlier. Balancing starts from
  Blink's initial guess (content runs between forced breaks share the
  columns), because Blink never shrinks from it.
* Nested fragmentation is not done: an inner multi-column container is
  cut as a block.
* One box now can have two fragments with the same node. Code that looks a
  node's fragment up takes the first; `getClientRects` should return both.

## Alternatives considered
* **Break tokens in every algorithm, as Blink.** Right, and the only way to
  break inside tables and flex containers, but it changes every layout
  algorithm and every fragment consumer. Not justified by the pages that
  need it today.
* **Lay each column out separately** with the content that remains.
  Needs the same "resume from here" that break tokens give.
* **Columns in paint only** (slice the tall column's picture). Lines would
  be cut through the middle, and geometry seen by scripts and hit-testing
  would be the uncut flow's.
