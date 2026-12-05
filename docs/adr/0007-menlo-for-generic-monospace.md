# ADR-0007: Map generic `monospace` to Menlo on macOS

* Status: accepted
* Date: 2026-12-04

## Context
Chrome's preference default for the fixed font on macOS has historically
been "Courier". The metrics probe (TESTING.md §5) showed that current Chrome
gives generic `monospace` a 16 px line height of 19 px, matching Menlo's
metrics, not Courier's.

## Decision
`chrominos-text::platform` maps generic `monospace` to **Menlo** on macOS.
Explicit `font-family: Courier` still resolves to Courier.

## Consequences
* \+ All 12 metric probes (4 families × 3 sizes) match Chrome exactly; `014-pre` mismatch dropped from 1.21% to 0.96%.
* − If Chrome changes the default again, the probe will catch it. This ADR then gets superseded.
