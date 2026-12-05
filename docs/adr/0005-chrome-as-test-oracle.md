# ADR-0005: Use the installed Chrome as the test oracle

* Status: accepted
* Date: 2026-12-04

## Context
"Behaves like Chromium" has to be measurable. Hand-written expected images
or layout dumps go stale and encode the author's assumptions. Chromium's own
web tests rely on Blink's internal dumps, which we cannot produce.

## Decision
`chrominos-compare` renders each test page with headless Chrome
(`--headless=new --force-device-scale-factor=1 --hide-scrollbars`, an
isolated profile) and with Chrominos at the same viewport. It then diffs the
pixels with a per-channel tolerance (24/255). Each page declares a mismatch
budget in a `<meta>` tag; `--check` turns that into a CI gate. The browser UI
is compared the same way from window captures (`scripts/compare-ui.sh`).

## Consequences
* \+ Ground truth is always current Chrome; a regression or improvement shows up as a number.
* \+ Diff images and the swipe view in the report point straight at the defect.
* − Results depend on the Chrome version and the OS fonts. The report records the Chrome version, and budgets leave room for rasteriser differences (ADR-0002).
* − Pixel diffs do not explain *why* pages differ. `chrominos dump` and the scratch probes (TESTING.md §5) fill that gap.
