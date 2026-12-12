# Chrominos

A Chromium-compatible web browser written in Rust. The engine reproduces
Blink's algorithms (LayoutNG block and inline layout, Blink font metrics,
`BoxBorderPainter`, list markers…), and its output is **continuously measured
against the installed Google Chrome**. Both the page viewport and the browser
UI are compared side by side.

> **Status: foundation milestone.** Static HTML and CSS documents with block and
> inline layout, text, borders, lists, floats, positioning (relative, absolute,
> fixed, sticky, `z-index`), images (PNG/JPEG/GIF/WebP/BMP), flexbox, `overflow`
> clipping and scroll containers, `opacity`, 2-D `transform`, `border-radius`
> and form controls (drawn, not yet interactive) render within about 0–2.3%
> pixel mismatch of Chrome. `calc()`/`min()`/`max()`/`clamp()`,
> CSS custom properties and `@font-face` web fonts (TTF/OTF/WOFF) are supported.
> JavaScript runs on QuickJS ([ADR-0010](docs/adr/0010-javascript-engine.md)): classic scripts, a DOM binding,
> events and virtual-time timers. There is no `fetch`/XHR and no layout reads yet. `CHROMINOS_JS=0` disables scripts and
> `CHROMINOS_JS_LOG=0` silences the `[js]` console log on stderr. Building needs a C compiler (Xcode command-line tools).
> Grid, tables, CSS background images and WOFF2 are not implemented yet; see the
> [backlog](docs/requirements/SRS.md#6-known-gaps-prioritised-backlog).

## Quick start

```sh
cargo run --release -p chrominos-shell -- tests/pages/020-document.html   # open a window
cargo run --release -p chrominos-shell -- https://example.com
cargo run --release -p chrominos-shell -- https://example.com https://www.baidu.com   # one tab per URL
```

| Shortcut | Action |
|---|---|
| ⌘L | Focus the address bar (type a URL or path, then Enter) |
| ⌘T / ⌘W | New tab / close tab |
| ⌘[ / ⌘] / ⌘R | Back / forward / reload |
| Wheel, arrows, Space, Page Up/Down, Home/End | Scroll |

Headless use:

```sh
chrominos render page.html -o page.png --width 800 --height 600 [--full-page] [--timings]
chrominos screenshot-ui page.html -o window.png --width 1200 --height 860 --scale 2
chrominos dump page.html          # DOM tree and fragment tree with geometry
```

## Comparing with Chrome

```sh
cargo run --release -p chrominos-compare -- pages --check    # content: every page in tests/pages
open target/compare/index.html                         # side-by-side / diff / swipe report
scripts/compare-ui.sh tests/pages/020-document.html    # UI: real Chrome window vs Chrominos window
```

See [docs/testing/TESTING.md](docs/testing/TESTING.md) for the method, budgets and
debugging workflow.

## Repository map

```
crates/
  chrominos-dom       arena DOM                       chrominos-gfx      display list, rasteriser (tiny-skia)
  chrominos-html      WHATWG tokenizer + tree builder chrominos-layout   box tree, block/inline layout, fragments
  chrominos-css       CSS syntax, selectors, values   chrominos-paint    fragments → display list
  chrominos-style     cascade, computed style, UA css chrominos-engine   Page: the pipeline facade
  chrominos-text      fonts, metrics, shaping         chrominos-ui       tab strip, toolbar, omnibox
  chrominos-net       URL fix-up, file/data/http      chrominos-shell    `chrominos` binary (winit)
                                                      chrominos-compare  Chrome oracle harness
docs/
  requirements/SRS.md         requirements with IDs, status and verification (traceability)
  architecture/ARCHITECTURE.md  structure, layering rules, runtime views, risks
  adr/                         architecture decision records
  testing/TESTING.md           test strategy, comparison harness, probes
tests/pages/                   Chrome comparison pages, each with a mismatch budget
scripts/compare-ui.sh          browser UI comparison
scripts/compare-rects.sh       element geometry: Chrome vs Chrominos, box by box
scripts/make-test-images.py    regenerates tests/pages/assets (stdlib + macOS sips)
```

## Engineering practices

* **Requirements first.** Every behaviour has an ID in the [SRS](docs/requirements/SRS.md) and a test or comparison page that verifies it.
* **Enforced architecture.** Crates are layered, and a test (`crates/chrominos-engine/tests/layering.rs`) fails on any upward dependency.
* **Decisions recorded.** Non-obvious choices are documented as [ADRs](docs/adr/), with the evidence behind them.
* **Quality gates.** `unsafe_code = "forbid"`, `missing_docs`, Clippy with `-D warnings`, rustfmt, unit, integration and comparison tests in [CI](.github/workflows/ci.yml).

```sh
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

## License

BSD-3-Clause.
