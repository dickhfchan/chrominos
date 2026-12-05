# ADR-0002: rustybuzz for shaping, tiny-skia for rasterisation

* Status: accepted
* Date: 2026-12-04

## Context
Chrome shapes with HarfBuzz and rasterises with Skia. Pixel comparison with
Chrome rewards using the same algorithms. Linking the C/C++ originals adds a
C++ toolchain and `unsafe` FFI, which conflicts with the `forbid(unsafe_code)`
policy and with building in seconds.

## Decision
We will use **rustybuzz** (a line-by-line Rust port of HarfBuzz), **ttf-parser**
for font tables, **fontdb** for system font discovery and **tiny-skia** (a Rust
port of a Skia subset) for paths, fills and strokes. Glyph rasterisation goes
through tiny-skia paths built from ttf-parser outlines, with our own coverage
cache and gamma (ADR-0006).

## Consequences
* \+ Shaping output (advances, kerning, ligatures) matches HarfBuzz.
* \+ Pure Rust and fast to build; no FFI.
* − No hinting, LCD subpixel AA or colour fonts. On macOS Chrome uses CoreText rasterisation, so glyph edges differ slightly. The per-page budgets absorb this (about 1–2% of ink pixels).
* − tiny-skia lacks GPU acceleration. That is fine at the current scale; GPU rasterisation would be a separate `gfx` backend behind the same `DisplayList`.
