# ADR-0017: Grid layout as a separate track-sizing pass over block-laid items

* Status: accepted
* Date: 2026-12-06

## Context
`display: grid` was laid out as a block (SRS FR-LAYOUT-12), which stacks
every grid item vertically. Pages lay their main structure out with grid.
Google's results page, for example, puts its results column at
`grid-column: 2/-2` of a 14-to-22-track template such as
`minmax(84px,1fr) repeat(13,36px) … minmax(0,1fr)`, so results render at
the wrong width and position.

CSS Grid Layout 1 is large: placement (§8), the track sizing algorithm
(§11, with intrinsic sizes contributed by items that span several tracks),
alignment (§10), named lines and areas, `subgrid` (Grid 2) and masonry
(Grid 3). We need the parts pages use, built so the rest can be added
later without restructuring.

The layout crate already lays out flex items as independent formatting
contexts by calling `layout_block` at a given size (`flex.rs`). Its
intrinsic widths come from `block::content_sizes`/`contribution`.

## Decision
We will add `chrominos-layout/src/grid.rs`, a sibling of `flex.rs` called
from the same place in `layout_block` with the same input and output
shape. It follows CSS Grid 1 and Blink's `GridLayoutAlgorithm` in five steps:

1. **Explicit grid.** The computed `grid-template-columns`/`rows` are
   track lists with `repeat(<n>, …)` expanded in the cascade. Each track
   is `minmax(min, max)`, where a breadth is a length-percentage, `fr`,
   `auto`, `min-content`, `max-content` or `fit-content()`.
   `repeat(auto-fill | auto-fit, …)` is kept as a repeat and expanded at
   layout, when the container's size is known.
2. **Placement (§8.5).** Items with two definite lines are placed first.
   Negative lines count from the end of the explicit grid. Items locked to
   a row follow, then the rest, in `order`-modified document order, with
   the sparse or dense cursor of `grid-auto-flow`. Placement can create
   implicit tracks, sized by `grid-auto-rows`/`columns`, including before
   line 1 for negative lines past the start.
3. **Columns, then rows (§11.3–11.8).** Each axis runs the track sizing
   algorithm:
   * Initialise base sizes and growth limits.
   * Resolve intrinsic sizes: single-span items first, then items spanning
     more tracks in increasing span, distributing over the intrinsic tracks
     they cross.
   * Maximise tracks into free space.
   * Expand `fr` tracks: find the size of one `fr`, against definite free
     space or the items' max-content contributions.
   * Stretch `auto` tracks.

   Column contributions are the items' min-/max-content widths from
   `block::contribution`. Row contributions come from laying each item out
   at the width of the columns it spans, so a row is as tall as its items
   at their final widths.
4. **Alignment (§10).** `justify-content`/`align-content` distribute
   leftover space between tracks. Each item is laid out in its grid area
   with `justify-self`/`align-self`, falling back to
   `justify-items`/`align-items`. `normal` stretches non-replaced items
   whose size is `auto`. Auto margins absorb free space.
5. **Absolute children** whose containing block is the grid use its
   padding box, as they do today. Their grid-area containing block
   (§9.1) is not implemented.

Line names and `grid-template-areas` are computed as written. An item's
named lines (`grid-area: main`, `grid-column: a / b 2`) resolve at
placement, against its container's template, since only the container
knows them. A name the template doesn't define is placed as `auto`, which
the spec handles differently (it refers to implicit lines). Grid items' baselines,
`subgrid` and masonry are left out.

The containers' own intrinsic widths, needed for floats, inline-grid and
grid items inside flex, are the sum of the column tracks' base sizes after
sizing them with min-content and max-content free space (§12.1).

## Consequences
* Grid layout is a self-contained module of about 1,000 lines. It is
  tested against Chrome with comparison pages and the `geometry` suite,
  which reads each item's `getBoundingClientRect`.
* Row sizing lays out each item twice: once at its spanned width to
  measure, once at its final size. That costs about as much as flex's
  stretch pass, and a cache can be added if profiles show it matters.
* Spanning items distribute their contribution evenly over the intrinsic
  tracks they cross, without the spec's per-phase ordering of minimums
  before maximums. Single-track items, the common case, follow the spec
  exactly.
* Implementing `subgrid` later means passing the parent's tracks into a
  child grid's sizing, which this structure allows.
