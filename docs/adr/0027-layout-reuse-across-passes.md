# ADR-0027: Reusing laid-out subtrees across passes

Status: accepted (2026-12-09)

## Context
With styles reused ([ADR-0026](0026-style-reuse-by-fingerprint.md)), a
restyle of an unchanged page costs 1.6 ms and the layout after it 13 ms
(saved Wikipedia article): every pass built the box tree and laid all of it
out, most of the time in line breaking and text shaping. A script that
moves one element and reads a size, or a pointer crossing an element with a
`:hover` rule, paid for the whole page.

Blink keeps the last `LayoutResult` on each `LayoutBox` and returns it when
the box is not marked for layout and is asked for with the same constraint
space (`LayoutBox::CachedLayoutResult`). Chrominos builds a new box tree in
every pass, has no dirty bits ([ADR-0026](0026-style-reuse-by-fingerprint.md),
"Alternatives"), and its fragments are owned trees with absolute positions.

## Decision
A layout pass may be given a `LayoutCache` (`LayoutContext::cache`,
`layout/src/reuse.rs`). It keeps the fragments block layout returned for
some boxes, with what they were made from; `layout_block` returns a kept
fragment, moved, instead of laying the box out when all of these hold:

* **The subtree is unchanged.** At the start of the pass each DOM node gets
  a *print*: a hash of its own inputs to box construction (its style, by
  allocation, which the style cache keeps stable for an unchanged element;
  its attributes; its text; its image size; its generated content) and of
  its children's prints. The box must also be the same box (`Shape`: the
  style allocation, kind, number of children, list marker, replaced size).
* **The constraints are the same** (`given`): containing block width and
  height, the margins collapsing into it, forced sizes, alignment. The
  position is not part of them: a box laid out the same way somewhere else
  is the same fragments, translated.
* **It is self-contained**: it is a formatting context root, or it starts
  below every float of its formatting context and adds none; no clearance
  applies; and no absolutely positioned descendant has its containing
  block further out (those candidates point into the pass's box tree).

Which boxes are kept: an element's box whose DOM subtree has at most 48
nodes, or that is a container of lines of at most 600 nodes, and that is
not inside a kept box. A box that could not be kept (not self-contained)
is remembered with its print and not tried again, so its parts are kept
instead. The cache stays in use through the pass's positioned (out-of-flow)
phase, where pages built of positioned layers lay out most of their
content.
So each fragment is copied into the cache once (not once per ancestor), a
change lays out again one small subtree and the chain of containers above
it, and everything else is a copy and a translation.

Min- and max-content sizes (`content_sizes`), which depend on the box
alone, are kept the same way for every element's box, so tables and flex
containers above the kept boxes do not measure their unchanged content
again.

The cache is dropped when the viewport or the fonts change. Entries a pass
did not use are dropped at its end; the styles of the pass are held so
that no other style can take the address of one a print names. Documents
with shadow trees are laid out in full (prints follow the DOM tree, boxes
the flat tree).

## Consequences
* Layout of the unchanged Wikipedia article: 13 ms → 7 ms; with the style
  cache a whole update is 62 ms → 11 ms. What is left is building the box
  tree, the prints, copying fragments, and the boxes that are not kept
  (next to floats, or with positioned descendants that escape them).
* Pages whose blocks sit beside floats for their whole length gain little.
* A reused layout can differ from a fresh one by float rounding of the
  translation (far below a pixel); the first layout of a page, which is
  what the Chrome comparison measures, uses nothing kept and is unchanged.
* As with styles, anything new that layout reads must be in the print or
  the constraints. Guards: `layouts_with_reuse_match_layouts_from_nothing`
  (260 random changes to a page with floats, positioned boxes, tables,
  flex, grid, columns and lists, each compared with a layout from nothing)
  and `CHROMINOS_LAYOUT_CHECK=1`, which does the comparison on real pages.

## Alternatives considered
* **Sharing fragments (`Arc`) instead of copying them**: would remove the
  copies and allow keeping every level, but fragments are positioned
  absolutely and mutated after layout (translation by parents, attaching
  positioned boxes, cutting into columns). It needs fragments relative to
  their parent first: a larger change, worth doing once paint also reuses
  subtrees.
* **Reusing the previous pass's final fragment tree in place**: no copies,
  but later steps change a box's subtree after its layout returned (cell
  alignment, column breaks, attached positioned boxes), so the final tree
  is not what `layout_block` would return.
* **Caching inline layout only** (the measured hot spot): simpler keys, but
  block containers of blocks would still be walked and every table and
  flex container measured again.
