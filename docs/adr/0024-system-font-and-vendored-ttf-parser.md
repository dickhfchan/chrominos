# ADR-0024: The macOS system font, and a vendored ttf-parser

Status: accepted (2026-12-09)

## Context
Many sites ask for `system-ui`, `-apple-system` or `BlinkMacSystemFont`
(Wikipedia, GitHub, Google's sign-in pages). Chrome gets the system font
(SF) for these from Core Text. Chrominos used Helvetica Neue, the closest
face that can be found by name: every line of such a page was a little
wider or narrower than Chrome's, so lines broke in other places and
everything below moved.

SF is one variable font file. Core Text does two things with it that a
plain load does not: the optical-size axis follows the font size, and so
does the tracking (the `trak` table). Its kerning is in GPOS pair
adjustments whose values vary with the axes, through device (variation)
tables.

`ttf-parser` 0.25.1, which `rustybuzz` shapes with, resolves the device
offsets of the value records of PairPosFormat1 (`PairSet`) from the wrong
table: the offsets count from the PairPos subtable, it counts from the
pair set. The variation deltas are lost and SF's pairs keep their default
kerning at every size. 96 pairs measured against Chrome at several sizes
showed it; with the offsets resolved from the subtable none of the 96 is
more than 0.02 px off.

## Decision
* **The system font is loaded as itself.** `FontContext::system_face`
  gives the instance of the SF file for a weight and italic; a face is
  then taken "as it is at a size": the optical size and the tracking of
  that px size, cached by size. Glyph outlines are cached by size too,
  since they change with the optical size. Where the file is missing (and
  on other platforms) Helvetica Neue stands in as before.
* `ttf-parser` gets the `gvar-alloc` feature: SF's glyphs have more
  variation tuples than fit the crate's fixed stack buffer, and without
  the feature such glyphs come out unvaried.
* **`ttf-parser` 0.25.1 is vendored in `vendor/ttf-parser`** with the one
  fix (`PairSet` carries the subtable's data and `ValueRecord::parse`
  reads devices from it), applied by `[patch.crates-io]`. The copy is
  upstream's code otherwise: it is excluded from the workspace, so the
  workspace lints do not apply to it, and its own warnings are silenced
  rather than fixed, to keep the difference from upstream to those lines.

## Consequences
* Text in the system font has Chrome's advances at every size; pages set
  in it break lines where Chrome does.
* A patched dependency has to be carried: on a `ttf-parser` release with
  the fix, delete `vendor/ttf-parser` and the patch entry. An upgrade of
  `rustybuzz` that moves to another `ttf-parser` version makes the patch
  not apply (cargo warns that it is unused): port the fix or drop it then.
* The system font's file path and axes are Apple's and may change with a
  macOS release; the fallback keeps pages readable if they do.

## Alternatives considered
* **Shaping the system font with Core Text.** Exact by construction, but
  it puts a second shaper beside rustybuzz, behind `unsafe` FFI, for one
  font. Rejected while the font can be read like any other.
* **Keeping Helvetica Neue.** Rejected: the widths differ on every line.
* **Forking `ttf-parser` on GitHub and depending on the fork.** The same
  patch with a network dependency added; a vendored copy builds offline
  and shows the change in review.
* **Working around the bug after shaping** (re-reading the deltas and
  adjusting advances). More code than the fix, and wrong for any other
  font that uses the same tables.
