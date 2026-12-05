# ADR-0006: Text coverage gamma of 1.3 on macOS

* Status: accepted
* Date: 2026-12-04

## Context
Chrome on macOS renders text with CoreText, which darkens anti-aliased
edges. Linear coverage from tiny-skia made our text visibly lighter, and
increased mismatch on every text page.

## Decision
We will map glyph coverage through `c' = c^(1/γ)`, with γ = 1.3 on macOS
(`DEFAULT_TEXT_GAMMA_MAC`) and 1.0 elsewhere. The environment variable
`CHROMINOS_TEXT_GAMMA` overrides it for experiments.

## Evidence
A sweep over γ ∈ {1.0, 1.3, 1.6, 2.0} measured mismatch on
`010-text-basic` and `011-text-sans`. γ = 1.3 minimised mismatch on both;
1.6 and higher over-darkened thin stems.

## Consequences
* \+ Text weight matches Chrome closely.
* − This is an empirical constant tied to the platform. Re-run the sweep (TESTING.md §5) when changing the rasteriser or the reference OS.
