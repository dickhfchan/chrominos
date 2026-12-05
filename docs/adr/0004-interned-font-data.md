# ADR-0004: Font data interned for the process lifetime

* Status: accepted
* Date: 2026-12-04

## Context
`rustybuzz::Face<'a>` and `ttf_parser::Face<'a>` borrow font bytes.
Re-parsing a face for every shaping call is expensive. Storing parsed faces
next to their owning buffers needs self-referential structs (or `unsafe`).

## Decision
When a font file is first used, `FontContext` loads it once and leaks the
bytes (`Box::leak`) to get `&'static [u8]`. Parsed faces are cached as
`'static` values. The set of faces a process uses is bounded by the installed
system fonts.

## Consequences
* \+ Zero-copy, `'static` faces; no `unsafe`; `FontContext` is `Sync` and shared process-wide.
* − Memory for used fonts is never returned. It is bounded (each face loads once), and browsers keep fonts resident anyway.
* − Web fonts (`@font-face`) would grow this set without bound. They will need an owned-face cache with eviction (a future ADR).
