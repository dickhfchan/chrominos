# ADR-0077: Engine caches are bounded by what the page still has

Status: accepted (2026-12-22).

## Context
With script memory under control (ADR-0075, ADR-0076), the process still
used far more than its scripts: about 3 GB in a YouTube session, 1.2 GB
on a page that adds and removes 2,000 elements 200 times, and 11.7 GB
(most of it swapped out) on one that replaces a 4.4 MB stylesheet 150
times. The allocator's own accounting (`heap`, `vmmap`) showed where:

* the style cache had a slot per node the document ever made, about
  290 bytes each (234 MB), and the slots of removed elements were never
  emptied, so they kept those elements' computed styles;
* the style system's per-thread memo of parsed sheets kept up to 512
  texts, of any size, with their parsed rules: every version of a sheet
  a page rewrote (9.2 GB);
* the engine's memo of parsed `<style>` texts was never emptied;
* each released node (ADR-0076) still had its own 112-byte record.

## Decision
* **Style cache slots are boxed** (a pointer per node), and every 16
  passes the entries of elements the pass did not reach are dropped.
* **The parsed-sheet memo has two generations of up to 16 MB of text
  each, per thread.** Every style pass asks it for each sheet in use
  (document-level adopted and injected sheets, shadow trees' `<style>`
  and adopted sheets), so it must never drop those: a text asked for
  goes into the current generation; when that is full it becomes the old
  one and the previous old one is dropped. Sheets still in use move back
  on their next request and are not parsed again; versions a page has
  replaced are gone after two turns. A first version, which kept 4 MB
  and emptied itself when full, made YouTube lag: with more than 4 MB of
  sheets in use it emptied on every pass and every sheet was parsed
  again (on a local page with 4.9 MB of adopted sheets, 100 frames took
  34 s against 2.6 s; with two generations, 2.2 s).
* **The engine's `<style>` memo keeps only texts still in the
  document**; linked sheets stay, by URL.
* **Released nodes share one empty placeholder record.**

Two other changes were measured and not made:

* **A different allocator (mimalloc).** macOS keeps freed large blocks
  cached, counted in the footprint (637 MB on the add-and-remove page).
  mimalloc returned those, but held 11.8 GB on the stylesheet page,
  against 11.7 GB for the system's; with the memos bounded, the
  system's allocator is kept.
* **Mapping font files instead of reading them** (about 175 MB, the
  large fallback fonts). fontdb offers it only as an `unsafe` call, as a
  font file changed on disk would change the mapped data; NFR-SAFE-1
  forbids `unsafe` in Chrominos crates. Later allowed: ADR-0078.

## Consequences
* Footprints: the stylesheet page 11.7 GB → 523 MB, the add-and-remove
  page 1.2 GB → 531 MB, a page rewriting a large `<style>` 1.0 GB →
  549 MB.
* A component's `<style>` repeated across shadow trees is still parsed
  once, and sheets in use are not parsed again while they total less
  than about 8 MB per thread. Up to 32 MB of text, parsed, can be kept
  per thread (the stylesheet page peaked at 1.9 GB, against 12.5 GB).
* A `<style>` text removed and added back is parsed again.

## Verification
`removed_elements_leave_the_style_cache`, `the_sheet_memo_is_bounded`,
`sheets_in_use_are_not_parsed_again` (chrominos-style), `rewritten_style_texts_leave_the_sheet_memo`
(chrominos-engine); `vmmap -summary` and `heap -s` on the local pages.
