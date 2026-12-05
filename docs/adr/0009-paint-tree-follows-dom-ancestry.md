# ADR-0009: Out-of-flow fragments attach to their DOM parent; sticky offsets resolve at raster time

* Status: accepted
* Date: 2026-12-05

## Context
Layout places an absolutely positioned box relative to its containing block,
the nearest positioned ancestor. Painting has to respect DOM ancestry:
`opacity` groups, stacking contexts and clips of its DOM ancestors apply to
it. A box with `position: absolute` inside a non-positioned
`<div style="opacity:.5">` is half transparent in Chrome. When fragments of
out-of-flow boxes were attached to the containing block's fragment, the box
escaped the group (comparison page `061`, 0.75% mismatch).

A viewport-relative `position: sticky` box moves with the page scroll
offset. That offset is applied when the display list is drawn, not when it
is built.

## Decision
* `OofCandidate` records its innermost block-box ancestor (`parent`) while bubbling up. When the containing block has laid it out, the fragment is attached under that ancestor's fragment (`positioned::attach`), so the fragment tree follows DOM ancestry, like Blink's paint-layer tree. Geometry is absolute, so the attachment point does not affect positions. Clip rules that depend on the containing block are applied in paint (`collect_layers`).
* Sticky boxes are laid out at their static position. Paint emits either a fixed `PushOffset`, computed from the nearest scroll container's offset, or a `PushSticky(StickyConstraint)` that `Canvas::draw_scrolled` resolves for the current page scroll. Scrolling the page therefore never rebuilds the display list.

## Consequences
* \+ `061-opacity-sticky` matches Chrome at 0.00%; viewport and scroller sticky positions match values measured in Chrome.
* − Code that walks fragments for scroll extent or hit testing must remember that an absolutely positioned child of a non-positioned clipping box is not clipped by it (handled in `scrollable_extent`; scroll-container ranges and hit testing still approximate it).
* − Sticky inside a scroll container inside a scrolled stacking context nests correctly only for one level of scroll containers between the box and its stacking context root.
