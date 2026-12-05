# Chrominos — Test Strategy and Guide

## 1. Test levels

| Level | Where | What it proves | Run |
|---|---|---|---|
| Unit | `#[cfg(test)]` in each crate | Algorithms in isolation: tokenizers, cascade order, margin struts, history, hit-testing | `cargo test --workspace` |
| Integration | `crates/chrominos-engine/src/lib.rs` tests | The whole pipeline from HTML to geometry and pixels (for example the h1 margin collapses to y = 21.44) | `cargo test -p chrominos-engine` |
| Architecture fitness | `crates/chrominos-engine/tests/layering.rs` | Crate layering rules (ARCHITECTURE §3) | `cargo test --test layering` |
| Doc tests | crate-level examples | Public API examples compile and run | `cargo test --doc` |
| **Chrome comparison (content)** | `tests/pages/*.html` + `chrominos-compare` | Rendered viewport ≈ Chrome's, within a per-page budget | `cargo run --release -p chrominos-compare -- --check` |
| **Chrome comparison (UI)** | `scripts/compare-ui.sh` | Browser chrome and viewport ≈ a real Chrome window | `scripts/compare-ui.sh [page]` |
| Static checks | CI | Formatting, Clippy with no warnings, docs on every public item | `cargo fmt --check && cargo clippy --workspace --all-targets` |

The SRS (§3) links every requirement to the tests that verify it.

## 2. Content comparison: `chrominos-compare`

```sh
cargo build --release -p chrominos-compare
./target/release/chrominos-compare                       # all pages in tests/pages
./target/release/chrominos-compare pages --filter text   # a subset
./target/release/chrominos-compare pages --check         # non-zero exit if a budget fails (CI)
./target/release/chrominos-compare url https://example.com
./target/release/chrominos-compare diff a.png b.png      # any two PNGs
open target/compare/index.html
```

Global options: `--width 800 --height 600` (viewport), `--tolerance 24`
(per-channel difference treated as equal), `--chrome PATH` (or `CHROME_PATH`),
`--out target/compare`.

For each page the harness:

1. Runs Chrome with `--headless=new --disable-gpu --hide-scrollbars --force-device-scale-factor=1 --default-background-color=ffffffff --virtual-time-budget=3000 --window-size=W,H --screenshot` and a throwaway `--user-data-dir`.
2. Renders the same file with `chrominos_engine::Page` at W×H.
3. Diffs the two images: **mismatch %** (pixels beyond the tolerance) and **MAE** (mean absolute channel error).
4. Writes `<page>.chrome.png`, `<page>.chrominos.png`, `<page>.diff.png`, `index.html` (side-by-side, diff and swipe views) and `results.json`.

### Writing a test page

* One feature per page, numbered by area: `00x` boxes, `01x` text, `02x` documents, and so on.
* Declare a budget: `<meta name="chrominos-max-mismatch" content="1.5">`. The default is the `--budget` flag (5%).
* Budgets should be **tight**: set one just above the current result. A budget then fails on regressions while staying stable against rasteriser noise. Pure geometry pages (no text) should use about 0–0.1%.
* Add the page's ID to the SRS verification column of the requirement it covers.

### Current results (Chrome 158, macOS, 800×600)

| Page | Mismatch | Budget |
|---|---|---|
| 001-boxes | 0.02% | 0.1% |
| 002-margin-collapsing | 0.00% | 0.0% |
| 010-text-basic | 2.30% | 3% |
| 011-text-sans | 0.96% | 3% |
| 012-inline-formatting | 1.38% | 3% |
| 013-lists | 0.56% | 3% |
| 014-pre | 0.96% | 3% |
| 020-document | 1.01% | 5% |
| 030-floats-blocks | 0.00% | 0.1% |
| 031-floats-text | 2.27% | 3% |
| 032-positioning | 0.00% | 0.1% |
| 040-images | 1.02% (text anti-aliasing only) | 2% |
| 041-images-scaled | 0.00% | 0.1% |
| 050-flex-row | 0.00% | 0.1% |
| 051-flex-wrap-column | 0.00% | 0.1% |
| 052-flex-content | 0.69% (text anti-aliasing; geometry within 0.02 px) | 2% |
| 060-overflow | 0.19% (text anti-aliasing only) | 0.5% |
| 061-opacity-sticky | 0.00% | 0.1% |
| 070-border-radius | 0.15% (curve anti-aliasing) | 0.4% |
| 071-transforms | 0.21% (rotated-edge anti-aliasing) | 0.4% |

The remaining text mismatch is glyph-edge anti-aliasing: CoreText versus
tiny-skia (ADR-0002). Line positions, line breaks and ink bounding boxes match
Chrome exactly on all text pages.

## 3. UI comparison: `scripts/compare-ui.sh`

```sh
scripts/compare-ui.sh tests/pages/020-document.html 1000 700
open target/compare/ui/index.html
```

The script launches Chrome with a fresh, isolated profile at the given window
size and captures that window with `screencapture -l <window id>`. It then
renders the same window offscreen with `chrominos screenshot-ui … --scale
<backing scale>` and diffs the two captures. It needs Screen Recording
permission for the terminal.

Current result (Chrome 158, 1000×700 window at 2×): **3.5% mismatch** for the
whole window. Expected, irreducible differences are the OS-drawn traffic
lights and window corners, which are not part of Chrominos' frame, and
Chrome's profile "sign in" pill, which is Chrome-branded UI that Chrominos
replaces with a plain avatar button. The tab strip, toolbar buttons, omnibox
chip and URL positions are pinned by the `matches_chrome_measurements` unit
test in `chrominos-ui`.

Window capture fails while the screen is locked; the script reports this.

`chrominos screenshot-ui` uses the same `frame::compose` as the live window,
so the capture is exactly what users see. Calibrate the UI by changing
`crates/chrominos-ui/src/metrics.rs` and `theme.rs`, not the painting code.

## 4. Debugging a mismatch

1. Open the report and use the swipe view to find the first differing feature.
2. `chrominos dump page.html` prints the DOM and the fragment tree with absolute geometry. Compare it with Chrome DevTools' box model.
3. If the cause is vertical, check line heights and margins. If it is horizontal, check font selection (`cargo run -p chrominos-text --example fontinfo`) and shaping widths.
4. Fix the stage that is wrong, add a unit test reproducing Blink's arithmetic, then tighten the page budget.

## 5. Probes (calibration methods)

**Scripted probes.** Chrominos has no JavaScript, so states reached by
script (scroll positions) are measured in headless Chrome with a probe page
that scrolls, reads `getBoundingClientRect()`, and prints the numbers via
`--dump-dom`. The numbers become the expected values of unit tests that put
Chrominos in the same state (`sticky_*_matches_chrome`). This found two
rules the spec text does not make obvious: the sticky limit applies to the
*margin* box, and a scroller's padding deflates the sticky view rectangle.

**Geometry probe.** `scripts/compare-rects.sh <page> [width]` prints every
element's box from Chrome (`getBoundingClientRect`, headless `--dump-dom`)
next to Chrominos' fragment geometry and flags differences above 0.02 px.
It locates layout bugs faster than diff images: a pixel diff shows that
something moved, this shows which box and by how much (it found the
dropped `row-gap` during flexbox work).

**Font metrics probe.** Build a page with one coloured `<div>` per
(family, size) containing a single line of text, and render it in both
browsers. The height of each block is the used `line-height: normal`. Sample
every block's height at a fixed x and compare. This method established Blink's
separate ascent/descent/line-gap rounding, the macOS 15% ascent hack, and that
generic monospace maps to Menlo (ADR-0007). Raw font tables can be checked
with `cargo run -p chrominos-text --example rawmetrics -- <family>`.

**Gamma sweep.** Run the text pages with `CHROMINOS_TEXT_GAMMA=1.0|1.3|1.6|2.0
chrominos-compare --filter text` and pick the minimum mismatch (ADR-0006).

## 6. CI

`.github/workflows/ci.yml` runs:

* **check** (Linux): fmt, clippy (`-D warnings`), tests.
* **compare** (macOS, with Chrome installed): the content comparison with `--check`. The report is uploaded as an artifact.
