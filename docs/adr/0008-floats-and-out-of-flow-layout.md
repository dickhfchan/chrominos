# ADR-0008: Exclusion spaces for floats, bubbling candidates for absolute positioning

* Status: accepted
* Date: 2026-12-04

## Context
Floats and absolutely positioned boxes are laid out outside normal flow,
but both depend on information that normal flow only produces later:

* A float's vertical position depends on how adjoining margins collapse,
  which can depend on content *after* the float
  (`<body><div style=float:left></div><p>` puts the float at the `p`'s
  collapsed margin, 16 px, not at body's 8 px).
* An absolutely positioned box's containing block is the nearest
  positioned ancestor, whose size is known only after its whole subtree is
  laid out. Its *static position* is known only during flow layout.

## Decision
We follow LayoutNG's structure:

* **Floats:** each block formatting context owns an `ExclusionSpace`
  (margin boxes of placed floats). Block-level floats are kept *pending*
  until the next in-flow block's hypothetical border-box top is known, then
  placed there. Floats inside inline content are placed while lines are
  broken: immediately if they fit on the current line, otherwise below it.
  Each line is broken against the layout opportunity beside the floats at
  that line's position.
* **Absolute/fixed:** flow layout emits `OofCandidate { box, static_pos }`.
  Candidates travel up the layout recursion through `BlockOutput` /
  `InlineLayout` / `AtomicLayout`, translated whenever their surrounding
  content moves. The first positioned ancestor lays out `absolute` ones
  against its padding box; `fixed` ones (and any left over) are laid out
  against the initial containing block.

## Evidence
`tests/pages/030-floats-blocks.html` and `032-positioning.html` match
Chrome 158 at 0.00% pixel mismatch. `031-floats-text.html` has identical
line breaks and ink boxes; its remaining 2.27% is glyph anti-aliasing
(ADR-0002).

## Consequences
* \+ No re-layout passes are needed for common cases, and layout stays a single recursive pass over immutable inputs.
* − Pending floats are placed at the next block's *own* hypothetical top. Margins collapsing through deeper descendants are not considered, an approximation of LayoutNG's full BFC-offset resolution.
* − A float met in an unbreakable chunk that then moves to the next line may be placed against the earlier line.
* − `position: sticky` is treated as static until scroll containers exist.
