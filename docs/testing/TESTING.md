# Chrominos — Test Strategy and Guide

## 1. Test levels

| Level | Where | What it proves | Run |
|---|---|---|---|
| Unit | `#[cfg(test)]` in each crate | Algorithms in isolation: tokenizers, cascade order, margin struts, history, hit-testing | `cargo test --workspace` |
| Integration | `crates/chrominos-engine/src/lib.rs` tests | The whole pipeline from HTML to geometry and pixels (for example the h1 margin collapses to y = 21.44) | `cargo test -p chrominos-engine` |
| Architecture fitness | `crates/chrominos-engine/tests/layering.rs` | Crate layering rules (ARCHITECTURE §3) | `cargo test --test layering` |
| Doc tests | crate-level examples | Public API examples compile and run | `cargo test --doc` |
| **Chrome comparison (content)** | `tests/pages/*.html` + `chrominos-compare` | Rendered viewport ≈ Chrome's, within a per-page budget | `cargo run --release -p chrominos-compare -- pages --check` |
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

`CHROMINOS_GPU=1` rasterises Chrominos's side on the GPU (`chrominos-gpu`,
ADR-0036) instead of the CPU, so both rasterisers are held to the same
budgets. Pages that can be (`chrominos_gpu::can_tile`) are drawn as the
window draws them, scrolling content in tiles with fixed content over it.
It prints the adapter, and for each page drawn as one list or with CPU
patches how (`[gpu] page: tiled | not tileable; … fallback {…}`).

For each page the harness:

1. Runs Chrome with `--headless=new --disable-gpu --hide-scrollbars --force-device-scale-factor=1 --default-background-color=ffffffff --virtual-time-budget=3000 --window-size=W,H --screenshot` and a throwaway `--user-data-dir`.
2. Renders the same file with `chrominos_engine::Page` at W×H.
3. Diffs the two images: **mismatch %** (pixels beyond the tolerance) and **MAE** (mean absolute channel error).
4. Writes `<page>.chrome.png`, `<page>.chrominos.png`, `<page>.diff.png`, `index.html` (side-by-side, diff and swipe views) and `results.json`.

### Planned: the top 10 sites, pixel for pixel (FR-CMP-7)
Synthetic pages are not the end goal. The roadmap (SRS §6, item 0) is
zero changed pixels against Chrome on the home pages of the world's 10
most visited sites. Both browsers will replay one recording of each page
(FR-NET-14) with the same viewport, DPR, fonts and virtual time. Pages
are compared at the top and at fixed scroll offsets, counting every RGBA
channel: a diff of RGBA images by alpha or bounding box alone hides RGB
changes in opaque screenshots. Until replay works in Chrome too, the live
`chrominos-compare url` runs are indicative only.

### Media test assets

`tests/pages/assets` holds the media clips the media tests play. Most were made
here; `bear-av1.mp4` (fragmented AV1, 24 KB) is Chromium's
`media/test/data/bear-av1.mp4` (BSD-licensed test data), since macOS has no AV1
encoder.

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
| 033-overflow-wrap | 1.48% (text anti-aliasing) | 2% |
| 035-css-variables-calc | 0.00% | 0.1% |
| 036-generated-content | 1.39% (text anti-aliasing; geometry exact) | 2% |
| 040-images | 1.02% (text anti-aliasing only) | 2% |
| 041-images-scaled | 0.00% | 0.1% |
| 050-flex-row | 0.00% | 0.1% |
| 051-flex-wrap-column | 0.00% | 0.1% |
| 052-flex-content | 0.69% (text anti-aliasing; geometry within 0.02 px) | 2% |
| 060-overflow | 0.19% (text anti-aliasing only) | 0.5% |
| 061-opacity-sticky | 0.00% | 0.1% |
| 070-border-radius | 0.13% (curve anti-aliasing) | 0.4% |
| 071-transforms | 0.21% (rotated-edge anti-aliasing) | 0.4% |
| 075-tables | 0.66% (cell text anti-aliasing) | 1% |
| 080-form-controls | 0.41% (control text anti-aliasing) | 1% |
| 081-form-controls-styled | 0.75% (text anti-aliasing) | 1% |
| 090-js-dom | 0.00% (DOM built and mutated by script, events, virtual-time timers, hidden `<noscript>`) | 0.02% |
| 095-canvas | 0.37% (Canvas 2D: text and curve anti-aliasing; fills, gradients, patterns, composites, images and pixels match) | 0.6% |
| 104-shadow-dom | 0.32% (declarative shadow roots, scoped styles, slots, custom elements; text anti-aliasing) | 0.4% |
| 105-css-images | 0.30% (`url()` backgrounds sized, positioned and tiled; image, gradient and tiled masks; scaled SVGs are resampled, Chrome redraws them) | 0.4% |
| 106-video | 0.14% (first frames of an H.264 High-profile clip with B-frames at natural size, a set width and letterboxed in a fixed box; a poster; an empty 300×150 box; a frame shown after a script seek from `loadedmetadata`; decoded colours within 1 level of Chrome's; the frame videos use `preload="auto"` because headless Chrome paints a `preload="metadata"` video's first frame only when decoding beats the screenshot) | 1.0% |
| 107-abspos-static-in-line | 0.00% | 0.1% |
| 108-webkit-center-blocks | 0.00% | 0.1% |
| 109-legacy-attributes | 0.00% (table, cell, `<hr>`, `<center>`, `<br clear>` hints; no text) | 0.1% |
| 110-intrinsic-widths-and-aspect-ratio | 0.00% | 0.1% |
| 111-table-captions-and-column-widths | 0.00% | 0.1% |
| 112-multicol-root-clip-path-br-clear | 0.00% | 0.1% |
| 113-3d-border-shading | 0.15% (mitre anti-aliasing) | 0.3% |
| 114-dashed-dotted-double-borders | 0.11% (dash-end anti-aliasing) | 0.3% |
| 115-abspos-static-position-in-flex-and-grid | 0.00% | 0.1% |
| 116-broken-images-and-alt-text | 0.51% (text) | 1% |
| 117-collapsed-table-borders | 0.01% | 0.1% |
| 118-multi-column-layout | 3.20% (text; every box where Chrome has it) | 4.5% |
| 119-small-caps-spacing-content-visibility | 0.68% (text) | 1.2% |
| 120-table-rowspan | 0.21% (text) | 0.5% |
| 121-column-span-and-forced-breaks | 0.06% | 0.2% |
| 122-tables-and-flex-in-columns | 0.25% (text) | 0.6% |
| 123-css-animations | 0.01% (paused at a negative delay, so both screenshots show the same moment) | 0.1% |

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

The app menu (ADR-0040) is not drawn by headless Chrome, so it is checked
against a capture of Chrome's open menu instead:
`chrominos screenshot-ui page.html --menu --scale 2` (add `--submenu
more-tools`, `find-and-edit`, `cast-save-share` or `help` for a submenu).
Its sizes and colours were measured on Chrome's macOS menu: 322 DIP wide,
32 DIP rows, 42 DIP section headers, 55 DIP tiles; the layout is pinned by
`menu_opens_under_its_button_and_hit_tests`.

`chrominos screenshot-ui` uses the same `frame::compose` as the live window,
so the capture is exactly what users see. Calibrate the UI by changing
`crates/chrominos-ui/src/metrics.rs` and `theme.rs`, not the painting code.

## 4. Debugging a mismatch

1. Open the report and use the swipe view to find the first differing feature.
2. `chrominos dump page.html` prints the DOM and the fragment tree with absolute geometry. Compare it with Chrome DevTools' box model.
3. If the cause is vertical, check line heights and margins. If it is horizontal, check font selection (`cargo run -p chrominos-text --example fontinfo`) and shaping widths.
4. Fix the stage that is wrong, add a unit test reproducing Blink's arithmetic, then tighten the page budget.

### A saved copy of a real page

A live site changes between two loads, and some refuse headless Chrome,
so a real page is compared from a saved copy:

1. `chrominos render URL --save DIR` writes the page and what it loaded
   to `DIR` (public pages only; never a signed-in page).
2. `chrominos-compare --out OUT --width W --height H url file://DIR/page.html`
   gives the pixel difference.
3. For *where* the layouts part, run the same script in both browsers
   after `load`: it prints each element's tag, class and
   `getBoundingClientRect()`; the first lines that differ by more than a
   pixel name the element to look at. `getComputedStyle` of that element
   in both then says whether style or layout is at fault.
4. Reduce the difference to a few elements, fix it, and keep the reduced
   case as a `tests/pages` page with a tight budget (no text where the
   point is geometry).

Colours are compared by reading pixels from the two screenshots, never by
eye: Chrome's 3-D border shades (FR-PAINT-2) were found this way.

### JavaScript

Page scripts run before style (ADR-0010), and timers run to the same
3000 ms virtual-time budget the harness gives Chrome. The two screenshots
therefore capture the same script state. Script output and errors go to
stderr as `[js] …`, ending with a timing summary
(`N scripts, … fetch X ms, eval Y ms …; slowest: …`). To see which web APIs a
site needs next, run `chrominos-compare url <site> 2>&1 | grep '\[js\] Uncaught'`.
To see a site the way a no-JS engine does, run with `CHROMINOS_JS=0`. Chrome's
equivalent is `--blink-settings=scriptEnabled=false`.

Two switches help locate a site's script problems:

* `CHROMINOS_JS_STACK=1` logs the whole stack of each uncaught error, not
  only the innermost frame. Use it for loops interrupted by the time limit,
  where the innermost frame is just wherever the deadline hit. A script
  that fails to parse also shows the line the `SyntaxError` points at, which
  tells which script it was (an HTML page fetched as a script, say).
* `CHROMINOS_NET_LOG=1` logs every request as `[net] start+duration method
  size url`, with times in ms from the first request. The method is tagged
  `GET(preload)` (preload scanner), `GET(shared)` (joined a download already
  in flight), `GET(cache)` (served from the HTTP cache) or `GET(disk)` /
  `GET(preload,disk)` (from the disk cache, which only the `chrominos`
  binary enables; `CHROMINOS_CACHE=0` measures a cold load, and
  `CHROMINOS_CACHE_DIR` points it at a scratch directory; the bytecode
  cache of ADR-0029 lives in its `bytecode/` and follows both switches). Sort the lines by
  start time to see a load's waterfall.
* `chrominos render --timings` reports `first paint` (when the progressive
  preview was ready) and `loaded` in seconds, then per-stage times.
* `CHROMINOS_JS_PROBE='<expression>'` evaluates JavaScript after the page
  settles and logs its value as `[js] probe: …`, like a DevTools console.
  For example, wrap `document.documentElement.outerHTML` in
  `JSON.stringify(…)` to capture the post-script DOM, then re-render it with
  `CHROMINOS_JS=0` to bisect a CSS problem without the network.

* ⌘S in the shell saves the page as it is now (after its scripts) to
  `<host>-<time>/page.html`, logging `[shell] saved page to …`. Scripts,
  `<noscript>` and frames are left out, linked stylesheets are inlined
  and images and `url(…)` resources are copied from the HTTP cache (or
  dropped): nothing is fetched to save it or to render it. Use it for a
  layout bug on a page that needs a login or a challenge: render the file
  with `chrominos-compare pages --dir <dir>` (Chrome renders the same file)
  and bisect its CSS offline.

* `CHROMINOS_API_LOG=1` logs each member a page looks up that Chrominos
  does not have, once per script context, as `[js] console.info: missing
  API window.X` (globals), `dom.X` (any element, the document or another
  event target), `navigator.X` or `screen.X`. Run it with the other logs to
  see which web APIs a failing site reached for just before it failed.
  Feature detection makes some lines expected (another browser's
  globals, say); handler names (`on…`) are left out.

* `CHROMINOS_JS_STACK=1` also logs where each script navigation comes
  from (`[js] console.info: navigate to … from …`): useful when a click
  or key on a live site navigates somewhere unexpected.

Script interaction (FR-JS-9) is tested in `chrominos-js` against a local
HTTP server (`input_does_not_wait_for_the_network` uses a deliberately slow
endpoint); on live sites, drive a `Page` with `click`, `edit` and
`poll_scripts` the way the shell's page threads do (`renderer.rs`), timing
each call. The page thread itself is tested in `chrominos-shell`
(`scripts_run_and_publish_on_the_page_thread`,
`input_reaches_the_page_and_its_actions_the_browser`).

Live sites vary between requests (Google serves different experiments, and
CDNs drop connections), so judge a site change on several runs, never on one
or two.

### Web API surface: `scripts/api-diff.py`

`scripts/api-inventory.html` lists every global, interface prototype member,
static member and singleton member (`navigator`, `document`, …) a browser
exposes, in a window and in a dedicated worker, by name only. `scripts/api-diff.py`
loads it from disk in headless Chrome and in Chrominos (no network) and writes
`missing.txt` and `extra.txt`, with a summary by interface. Members Chrome puts
on a prototype and Chrominos on each instance are reported as missing; check a
candidate on a live object (`'x' in obj`) before treating it as a gap. The
current gaps are in SRS §6, item 6.7.

### JavaScript oracles: `scripts/js-oracle.py SUITE`

A suite is a directory `crates/chrominos-js/tests/SUITE/` (or, when it
needs layout, `crates/chrominos-engine/tests/SUITE/`) with `cases.js`
(a `CASES` array of expressions, plus helpers) and `expected.json`, Chrome's
answers. `scripts/js-oracle.py SUITE` evaluates every case in headless
Chrome and rewrites `expected.json`; `tests/SUITE.rs` runs the same cases in
Chrominos through `tests/common/mod.rs` and lists each difference
(`JS_ORACLE_REPORT=<file>` also writes them to a file; the engine's suites, which share one test binary, add `.SUITE` to its name). A case that throws
records `"throws <ErrorName>"`. A case may return a promise: the oracle records
its settled value (a rejection as `"rejects <ErrorName>"`), and the Rust side
runs such a suite in a live session with `common::check_async`, so cases can
use Web Crypto or ask a worker (`inWorker(src)` in `platform/cases.js`).
Suites: `intl`, `canvas`, `cssom` (FR-CSSOM-1), `media` (FR-MEDIA-1), `traversal`
(FR-JS-16: node constants, `compareDocumentPosition`, `TreeWalker`,
`NodeIterator`, `importNode`/`adoptNode`, observer interfaces; 33 cases),
`components` (FR-JS-17: custom elements and reactions, shadow roots, slots,
event retargeting, templates, constructed stylesheets, `createHTMLDocument`,
which members a plain element has, popovers, `document.all`, `sandbox`/`relList` token lists, constraint validation; 53 cases; how shadow trees are styled is in the engine's `computed` suite) and
`platform` (FR-JS-14: event and worker-global layout, handler attributes,
Web Crypto, `DOMRect`, document collections, interface tags, body bytes,
`TextDecoder`, `FormData`, and the members `CHROMINOS_API_LOG` showed Google's
pages looking for: `window.chrome`, `Navigator`, permissions, battery,
storage, `PerformanceObserver`, Trusted Types, `getElementsByName`,
`tabIndex`, `Screen`, WHATWG Streams, Compression Streams, `DOMStringMap`; 285 cases) and
`wasm` (FR-WASM-1, ADR-0055: the namespace, synchronous and promise
compilation, imports, link errors and traps, settling order, every
`compileStreaming` error, Memory/Table/Global; 41 cases, skipped under
QuickJS, which has no WebAssembly) and
`docwrite` (FR-JS-1, FR-JS-28, ADR-0067: whole pages rather than
expressions — `tests/docwrite/pages/*.html` with their `_*.js` scripts,
loaded from file:// with their source; the document each ends with is
compared with Chrome's, recorded by `scripts/page-oracle.py docwrite`:
written markup, synchronous and blocking written scripts, ad chains,
ignored writes, open/close, and the order of blocking, async and defer
scripts around DOMContentLoaded; 20 pages), `modules` (FR-JS-29,
ADR-0068: like `docwrite`, but served over HTTP by a std TCP server in the
test, since Chrome loads no module script from file://; the oracle serves a
suite over HTTP when it has a `serve-http` file. Module graphs and their
order, `import.meta`, dynamic import, import maps with scopes, errors and
fetch failures, `async` modules, cycles, top-level await, strictness,
inserted and written modules, JSON modules, `supports()` and module
workers; 14 pages, under V8 and QuickJS. Chains whose order in Chrome is a
network race log to attributes of their own), `formtables` (FR-JS-27, ADR-0065: select.options and the select and
option members, add/remove/length and indexed setters with Chrome's
errors, tables' sections, rows and cells and their insert/delete members,
fieldset.elements, datalist.options, map.areas, and option selectedness
apart from the `selected` attribute; 69 cases), `collections` (FR-JS-26, ADR-0065: NodeList, HTMLCollection,
HTMLFormControlsCollection and RadioNodeList: the interfaces, which members
return which, indexed and named properties with their descriptors and
strict-mode rejections, liveness through adds, removes, id/class/name
changes, identity, iteration, form owners, labels, radio groups; 78 cases)
and `named` (FR-JS-25, ADR-0063: named access on the Window object: ids and
embed/form/img/object names as globals, below window's own members and its
prototypes', repeated names as live HTMLCollections, named iframes as their
windows, the named properties object's traps, child windows by index,
`Location`, strict and sloppy stores to undeclared names; 71 cases,
skipped under QuickJS) and
`webgl` (FR-WEBGL-1, ADR-0056: contexts and attributes, the interfaces'
shape and key order, parameters, extensions, errors, shaders and programs,
drawing, blending, depth, stencil, culling, textures from arrays, images and
canvases, framebuffers, readPixels, WebGL 2's uniform blocks, MRT, instancing
and integer textures; 74 cases recorded with `js-oracle.py webgl --gpu`, i.e.
Chrome with its GPU; pixel cases use flat colours and nearest filtering so
any GPU agrees; skipped without a GPU) and
`webgpu` (FR-WEBGPU-1, ADR-0057: the interfaces' shape and key order,
adapters, devices, limits and features, buffers and mapping, error scopes,
compilation info, compute, rendering, bundles, copies, queries, external
images, the canvas context and device loss; 58 cases recorded with
`node scripts/gpu-oracle.mjs webgpu`, which drives Chrome with its GPU over
the DevTools protocol and waits in real time for GPU promises, which
`--dump-dom` doesn't; skipped without a GPU) and
`websocket` (FR-NET-16, FR-NET-17, ADR-0064: `WebSocket`'s and
`EventSource`'s shape, constructor checks and messages, `CloseEvent`, and
real connections to `tests/common/ws_server.rs` on 127.0.0.1:47123: echo of
text, `Blob`, `ArrayBuffer` and views, `bufferedAmount`, closes from either
side, dropped and rejected handshakes, a wrong accept key, subprotocols,
`permessage-deflate`, ping, the handshake's headers; event streams with
fields split across reads, reconnection with `Last-Event-ID`, failures; 65
cases. Recorded in real time, as connections need it: run
`cargo run --release -p chrominos-js --example ws-test-server` and then
`node scripts/gpu-oracle.mjs websocket`; the connection cases run one at a
time, as Chrome allows one connecting socket per host). `chrominos-webgpu`'s own tests
(`tests/session.rs`) drive `Session::call` as `webgpu.js` does. `chrominos-webgl`'s own tests
(`tests/render.rs`) draw through `Context::call` on the GPU and check pixels,
errors and parameters; its translator has unit tests that validate the WGSL
with naga. Event order across tasks is checked by unit tests whose expected
strings were recorded by running the same page in headless Chrome, e.g.
`media_events_autoplay_policy_and_link_sheets_follow_chrome`.

`canvas` (FR-CANVAS-1, 220 cases) covers what pixels alone cannot: style and
font serialisation, invalid values being ignored, exceptions, transforms,
`ImageData`, hit testing, and single-pixel reads after fills, composites,
clips, gradients, patterns, `drawImage` and `putImageData` (premultiplication
rounding included). Rendering as a whole is compared by `tests/pages/095-canvas.html`.

Video (FR-MEDIA-2, ADR-0021) uses `tests/pages/assets/frames-320x240-high.mp4`,
made by macOS's encoder with `scripts/make-test-clip.swift` (H.264 High profile,
B-frames, an edit list; frame n shows n in binary along its top band, so a
wrong order or position shows as a wrong number). Besides `106-video`,
`chrominos-media`'s tests check decoding order and seeking frame by frame,
and the engine's `videos_play_their_frames_and_fire_media_events` plays a
muted autoplay video to its end: the frames advance, the media events
follow Chrome's order (recorded from headless Chrome with
`--autoplay-policy=no-user-gesture-required`: loadstart, durationchange,
resize, loadedmetadata, progress, suspend, loadeddata, canplay, play,
playing, canplaythrough), and the last frame shows at `ended`.

Media Source Extensions (FR-MEDIA-4, ADR-0031) use the same clip cut into
an initialization segment and half-second media segments, video and sound
apart: `tests/pages/assets/frames-320x240-high.{video,audio}.frag.mp4`,
written by `cargo test -p chrominos-media write_fragmented -- --ignored`.
`appended_segments_become_frames_and_ranges` checks the parser and the
buffered ranges, `plays_appended_segments` that playback stalls where the
data ends and goes on when more is appended, and the engine's
`media_sources_play_appended_segments` drives it all from script
(`MediaSource`, two `SourceBuffer`s, `endOfStream`) to the last frame.

Sound (FR-MEDIA-3) uses `tests/pages/assets/tone-aac.m4a` and
`frames-320x240-high-aac.mp4` (the same generator with an audio length: AAC-LC,
44.1 kHz stereo, a sine at 440 Hz for the first second and 880 Hz after, 0.5
on the left and 0.25 on the right, so pitch says which media time is heard and
level says which channel). Sound cannot be screenshotted, so the oracle is
macOS's own AAC decoder: `matches_the_platform_decoder` runs `afconvert` and
compares sample by sample (same length and alignment after trimming the
priming; measured 133 dB signal to noise). `sound_follows_the_clock_through_seeks_and_pauses`
runs the real decoding thread against an output without a device and plays the
device's part itself: the pitch heard follows seeks forward and back, pauses and
mutes are silent, and volume scales the level. Durations and `canPlayType`
answers were recorded from Chrome (`audio_elements_load_play_and_follow_the_autoplay_policy`).
Sound tests never open the output device: page loads for screenshots and tests
use blocking players, which are silent.

`document.fonts` (FR-JS-19) is checked against Chrome the same way: a page
with `@font-face` rules (one loadable font, one missing, one under
`@media print`) was loaded in headless Chrome and its 20 result lines are the
expected output of `document_fonts_find_and_load_font_faces`. The font it
loads, `tests/pages/assets/fonts/csstest-weights-400.ttf`, is a CSSTest font
from web-platform-tests under the SIL Open Font License
(`OFL-csstest.txt` beside it).

Request metadata and credentials (FR-NET-12, FR-NET-13) are checked against
Chrome with local servers: the same page and paths were loaded in headless
Chrome (a page origin and an API origin on two ports of 127.0.0.1: same site,
other origin) and its results recorded as the expected lines of
`credentials_include_sends_cookies_across_origins` and
`script_requests_carry_origin_referer_and_fetch_metadata`. With the two
origins on different sites (localhost and 127.0.0.1), Chrome sends no cookie
even with `credentials: 'include'`: its SameSite=Lax default, which Chrominos
does not implement yet.

Inline SVG is compared by `tests/pages/103-inline-svg.html` (Google-style
`currentColor` icons, CSS and attribute fills, `viewBox` scaling and
`preserveAspectRatio`, strokes, gradients, transforms, opacity, `<use>` of
a hidden sprite); its one text line is transparent, since text
rasterisation differs slightly from Chrome's on its own.

`geometry` (FR-JS-5, ADR-0016, 74 cases) needs layout, so it lives in
`crates/chrominos-engine/tests/geometry/`: `tests/geometry.rs` loads the
cases into a `Page` with an 800×600 viewport, and the oracle runs Chrome
with the same viewport (`--window-size=800,687`: headless Chrome's window
size counts 87 px of browser frame; `--hide-scrollbars`). The fixture is
inserted by `cases.js` itself. It covers client rectangles, offset parents
and offsets (tables, positioned, fixed and percentage-positioned boxes),
client and scroll sizes, scrolling by script (clamping, client boxes moving,
offsets not), `elementFromPoint`, and reads after DOM, class and stylesheet
changes. The viewport's scroll, which only the shell sets, is tested by
`scripts_measure_against_the_scrolled_viewport`.

`computed` (FR-JS-5, 45 cases) sits beside it (`tests/computed/`, the same
runner in `tests/geometry.rs`): `getComputedStyle` keywords, colours,
inheritance, used box values, insets of relative, absolute and fixed boxes,
flex values, transforms, liveness, read-only errors, and elements under
`display: none` or not in the document. Keep fixture heights explicit
where a percentage resolves against them: a height that comes from text
depends on font metrics, which the suite does not test.

`grid` (FR-LAYOUT-12, 50 cases, `tests/grid/`, same runner) builds one grid
per case and reports each item's border box relative to the grid's content
box to 0.1 px: track sizing (fixed, `fr`, `minmax`, intrinsic,
`fit-content`, spanning items, `auto-fill`/`auto-fit`), placement (lines,
negative lines, spans, names, areas, column and dense flow), item and
content alignment, and the `grid` shorthand. Items have explicit sizes
except where the case is about text. The comparison page `102-grid` checks
the same features by pixels; its text is transparent, so text rendering
over colour (a separate difference) doesn't mask layout errors.

#### `intl`

`crates/chrominos-js/tests/intl/cases.js` holds JavaScript expressions
(hand-written cases plus tables generated over units, currencies, zones,
styles). `scripts/js-oracle.py intl` evaluates them in headless Chrome
(`--lang=en-US`, `TZ=UTC`, a local page) and writes Chrome's answers and
version to `tests/intl/expected.json`; the test `intl_matches_chrome`
evaluates the same expressions in Chrominos (default zone UTC through
`ScriptOptions::time_zone`) and lists every case that differs. Re-record after
a Chrome upgrade and review the diff: CLDR and tzdata change between releases.
Avoid zones whose rules or names changed recently (Istanbul, Vancouver):
Chrome's bundled tzdb and the system's disagree.

### Input oracle: `scripts/pointer-oracle.mjs`

Event order for real mouse input cannot be recorded by evaluating
expressions. `node scripts/pointer-oracle.mjs` (Node 22+, for its built-in
WebSocket) starts headless Chrome, loads a page with the listeners and boxes
of the test `pointer_moves_presses_and_releases_fire_ui_events_in_order`,
replays its moves, presses and releases through the DevTools protocol
(`Input.dispatchMouseEvent`) and prints the events each step fired. The
test's expected strings are that output (FR-INPUT-1); rerun it when changing
the pointer sequence or after a Chrome upgrade. Leaving the document cannot
be replayed this way and is checked against the specification only.

### Extensions against Chrome (ADR-0060)

Branded Chrome ignores `--load-extension`. A scratch Chrome loads an unpacked extension over the DevTools pipe instead:
1. Start Chrome with `--remote-debugging-pipe --enable-unsafe-extension-debugging --headless=new --user-data-dir=$(mktemp -d)`.
2. Send `Extensions.loadUnpacked {path}` on the pipe: messages are JSON separated by NUL bytes, written to fd 3 and read from fd 4.
3. The reply is the id, or Chrome's manifest error as the error message.
4. Open a page with `Target.createTarget`, and read what the extension did from the page (`Runtime.evaluate` on an attached session).
5. A graceful `Browser.close` writes the profile's `Secure Preferences` (`extensions.settings.<id>`).

The unit tests `manifest_errors_are_chromes`, `content_scripts_run_as_in_chrome` and `messages_and_storage_as_in_chrome` hold Chrome's answers from such runs. Each replays the same extension and page in Chrominos.

Later comparisons (ADR-0066) keep the extension and Chrome's answers side by side in `crates/chrominos-js/tests/extensions/<name>/`: the extension's files, and `expected*.txt`, Chrome's output one case per line. The unit test installs the same files and compares line for line, so a difference names its case.
* `ports`: the content script runs its cases once the page is idle and writes them into `#out`; it asks the worker (`go-bg`) to run the `tabs.connect` cases against its tab. For `expected-multi.txt`, open `chrome-extension://<id>/ep.html` in a second tab first, then load the page with `#multi`. For `expected-close.txt`, load it with `#close`, wait for `#stage` to read `armed`, close the tab (`Target.closeTarget`), and read the worker's `closeLog`. `ports_as_in_chrome` and `port_into_closed_tab_as_in_chrome` replay them; the second removes the tab through `update_tabs`.
* `windows`: the worker's `runCases()`, evaluated in Chrome's worker (attach to its target and `Runtime.evaluate`; await it by polling a global, as a hanging case would otherwise block the pipe). Window ids are shown by what they equal. `windows_as_in_chrome` asks for it from an extension page, with a stand-in browser that answers `tabs`/`windows` requests as the shell does; the lines where one window answers differently from Chrome's new window are listed in the test.
* `lifetime`: `page.html#30000` runs the cases in Chrome (about three minutes). Do not attach DevTools to the worker meanwhile: an attached worker is never stopped. `worker_stops_when_idle_as_in_chrome` runs the same `page.js` with the idle time set to 400 ms (`set_worker_idle_timeout`), so the waits scale with it.
* Timings in Chrome vary from run to run (the worker may be slow to start). Run a comparison twice and keep cases whose answers do not depend on timing, or give their waits a second of slack.

The browser's side (ADR-0062) is compared by eye and by pixel against a headed scratch Chrome:
1. Start Chrome as above but without `--headless`, at `--window-size=1000,700`. Load the extension over the pipe.
2. Capture Chrome's window with `screencapture -l <window id>`. Capture the extensions page the same way at 1200 × 800 (`chrome://extensions`, with Developer mode turned on through `developerPrivate` or by hand in the scratch window).
3. Run Chrominos with a scratch profile and the same folder: `CHROMINOS_PROFILE_DIR=$(mktemp -d) chrominos --load-extension=<folder> <page>`. Capture its window the same way.
4. Compare positions: toolbar buttons, badge, separator, the popup's place and size.

Chrome's own UI cannot be clicked from outside, so its popup and puzzle menu are opened by the extension (`chrome.action.openPopup()` from the worker) or not at all. `buttons_and_popup_sit_where_chromes_do` and `popups_take_their_contents_size` hold the measured numbers.

### Debugging live sites: environment switches

All are off by default and write to stderr (or files) only:

| Variable | Effect |
|---|---|
| `CHROMINOS_JS_LOG=0` | silences the `[js]` console log (on by default in the shell) |
| `CHROMINOS_JS_STACK=1` | full stacks in script errors |
| `CHROMINOS_LAYOUT_LOG=1` | logs each layout a script forced (`[layout] … ms, after <cause>`) and, for those of 50 ms or more, where the time went (`[layout-parts]`: stylesheets, style with elements reused/computed, layout with boxes reused, the rest); in the window also frames that took 12 ms or more (`[paint] N ms, of which M ms to draw and C ms to copy; WxH px`: the display list drawn into the retained canvas, then copied to the screen's surface) |
| `CHROMINOS_VIDEO_LOG=1` | logs each video frame shown through a layer of its own (`[video]`: size, time and place; on Wayland also frames skipped because the compositor held every buffer, and `gpu` for those shown from GPU memory) |
| `CHROMINOS_VIDEO_LAYERS=0` | Linux: presents with softbuffer, videos drawn into the page (ADR-0081) |
| `CHROMINOS_HWVIDEO=0` | Linux: decodes video on the CPU where the GPU would (ADR-0082) |
| `LAZY=1 ABANDON=1 THREADS=4 cargo test --release -p chrominos-media decoders_pausing -- --ignored --nocapture` | Linux: stresses the GPU's decoder (`/dev/dri/renderD128`) and prints wrong pictures; then look for `ring uvd` in `journalctl -k` (ADR-0082) |
| `CHROMINOS_GPU=1` | macOS window: draws frames with the GPU (`chrominos-gpu`, ADR-0036) straight into the window's IOSurfaces, and prints the adapter; with `CHROMINOS_LAYOUT_LOG=1`, frames are drawn on the compositor thread, and slow ones log `[paint] N ms on the compositor thread; WxH px; whole | K rects; Stats {…}` (what was drawn natively and as CPU patches). In `chrominos-compare`, rasterises Chrominos's side on the GPU |
| `CHROMINOS_JS_ENGINE=quickjs` | runs scripts on QuickJS instead of V8 (ADR-0030) in a build with the `quickjs` feature (ADR-0069; without it, scripts fail with an error naming the feature): `CHROMINOS_JS_ENGINE=quickjs cargo test -p chrominos-js --features quickjs`, and `chrominos-compare pages --check` built with `--features chrominos-shell/quickjs` |
| `CHROMINOS_LAYOUT_CHECK=1` | checks every layout that could reuse kept subtrees against a layout from nothing (ADR-0027) and logs `[layout-check] ok: N boxes reused, …` or `MISMATCH: …` with the first differing box |
| `CHROMINOS_STYLE_CHECK=1` | checks every cached style pass against a full one (ADR-0026) and logs `[style-check] ok: N reused, M computed` or `MISMATCH at node …`; a mismatch is a bug in the cache's fingerprints |
| `CHROMINOS_SAVE_DIR=<dir>` | where ⌘S (Save page) writes; default `~/Downloads/chrominos/` |
| `CHROMINOS_SAVE_ON_LOAD=1` | saves every page the active tab finishes loading, as ⌘S does |
| `CHROMINOS_API_LOG=1` | `[js]` lines naming each member a page looks up that Chrominos lacks (window, DOM objects, `navigator`, `screen`), once per context; also `[media]` lines for each `isTypeSupported`, `canPlayType` and `decodingInfo` question and the answer given (put them to Chrome to compare, as ADR-0039 did) |
| `CHROMINOS_DEVTOOLS_LOG=1` | `[devtools] →` and `←` lines for each DevTools Protocol message received and sent (first 300 characters): which methods the front-end calls and which ones Chrominos answers `'X' wasn't found` (ADR-0041) |
| `CHROMINOS_NET_LOG=1` | one `[net]` line per request: start time, duration, source (cache, disk, preload), size |
| `CHROMINOS_MSG_LOG=1` | `[msg]` lines for cross-context messaging: workers, `MessagePort`s, `postMessage` between frames (delivered or dropped and why), frames loading or skipped, each press in a page with frames (the element hit and every frame's box and visibility, bottom to top), each page load's phases (`load phase: scripts done / subresources done / page ready after N ms`) and `tab N finished loading`; `[msg]` and `[js]` lines carry a wall-clock `ss.mmm` stamp and `[js]` lines name their script context (`ctx N`), so delays between contexts can be measured |
| `CHROMINOS_FRAME_DUMP=<dir>` | a click in a frame writes the frame's DOM to `<dir>/frame-<node>.txt`; a page with frames rewrites its own DOM to `<dir>/frame-parent.txt` after each script change |
| `CHROMINOS_RECORD=1` | writes every HTTP response the browser receives to the record directory, whatever its caching headers say (SRS FR-NET-14) |
| `CHROMINOS_OFFLINE=1` | sends nothing: requests are answered from the record directory, else from the disk cache even if expired, else fail as network errors. Use it to replay a session recorded in the window (for sites that must not be fetched by script, such as Google's) as often as needed |
| `CHROMINOS_RECORD_DIR=<dir>` | the record directory; default `record/` in the disk cache directory |

## 5. Probes (calibration methods)

**The browser's own pages against Chrome.** A `chrominos://` page
(ADR-0042) is compared with Chrome's `chrome://` page by screenshot:
Chrome headless with a scratch profile at 2× (`--force-device-scale-factor=2`,
`Page.captureScreenshot`), Chrominos with `chrominos render
chrominos://settings/clearBrowserData --width 1200 --height 800`; edges
and colours are read off both images along a column and a row (the dialog
at y 90, chips at 147–176, rows 52 px apart, backdrop #666 over white).
What the page does is checked end to end over the DevTools Protocol in a
window with a scratch profile (`CHROMINOS_PROFILE_DIR`,
`CHROMINOS_CACHE_DIR`, `--remote-debugging-port`): a local page sets a
cookie and `localStorage`, `Page.navigate` opens the dialog,
`Runtime.evaluate` reads the counters and clicks Delete, and the cookie
and `Local Storage.json` files are read back empty.

**Downloads against Chrome** (ADR-0043). A small local server
(Python's `http.server`, scratch) serves a 1 MB zip as an attachment
(quickly, and slowly in 20 parts half a second apart), an
`application/octet-stream` file and a page linking to them, one link with
`download=saved.html`. Chrome headless with a scratch profile downloads
them (`Browser.setDownloadBehavior` into a scratch folder) and
`chrome://downloads` is screenshot at 2×, finished and mid-download.
Chrominos runs in a window with a scratch profile and
`CHROMINOS_DOWNLOAD_DIR`; over CDP, `Page.navigate` to the attachment and
the binary file, and `Runtime.evaluate` clicks the `download` links (the
page needs a script for an execution context). Checked: the tab's URL
does not change; the folder holds `report 2026.zip`, `report 2026
(1).zip`, `blob.bin`, `saved.html` as Chrome names them, and a
`.crdownload` while the slow one runs; `chrominos://downloads` lists them
newest first with Chrome's status line, and the window screenshot
(`screencapture -l`) matches Chrome's page within 2 px; after a restart
the list is read back from `Downloads.json`, and deleting download history
(All time) empties it and leaves the files.

**Settings against Chrome** (ADR-0048).

*Layout.* In a scratch headless Chrome (`mktemp -d` profile,
1200×800), capture `chrome://settings/appearance`, `/search`,
`/onStartup`, `/downloads`, `/reset` and `/help`, and dump each text
node's box through shadow roots. Read the select options from the
`SELECT` elements in the shadow trees. Open the search engine dialog by
clicking its Change button. Compare Chrominos's window captures of the
same routes against these: the nav at x 64 with 40 px items, headings
at x 337, cards 680 px wide from x 337, rows starting at x 357, radio
rows 48 px apart, and the drop-down border #c4c7c5.

*Behaviour.* Run a scratch profile with a `Preferences` that holds an
unrelated key, and drive `chrominos.send('settings.*')` over
`--remote-debugging-port`. Expect:
* Page zoom 125% makes `innerWidth` and `innerHeight` (window − 121) ÷
  1.25, with the bar on all pages.
* The file holds Chrome's keys, and the unrelated key is still there.
* After a restart, set startup pages open as the window's tabs.
* With `restore_on_startup` 1, the last session's tabs open, read from
  `Session.json`.
* Reset restores the defaults.

The folder chooser and the save panel are the system's and are tried by
hand.

**Name window** (ADR-0051). `chrominos screenshot-ui URL --name-window
NAME` renders the prompt. In the window, OK sets the title to "NAME -
Chrominos"; OK with a blank field brings the tab's title back.

**QR codes** (ADR-0054). macOS's CoreImage QR detector is the oracle
(`CIDetector` of type `CIDetectorTypeQRCode`, in a small Swift script in
the scratchpad). `chrominos screenshot-ui URL --qr -o out.png` renders the
bubble, and the detector must read back the URL. With
`CHROMINOS_QR_SWEEP=<dir>` the same run also writes the Download image
for texts of 1 to 2,000 characters (`<len>.png` beside `<len>.txt`). Every
one must decode to its text.

**Help pages** (ADR-0053). Render `chrominos://help`,
`chrominos://whats-new` and `chrominos://feedback?url=…` with
`screenshot-ui`. `feedback_send_opens_a_prefilled_issue` checks the issue
link Send opens. In the window, ⌥⇧I on a web page fills in its URL.

**Task manager** (ADR-0052). `chrominos screenshot-ui URL
--task-manager` writes the table sampled from that process. Compare its
Browser row with Activity Monitor's Memory column for the same pid; both
are `phys_footprint`. In the window, End process on a tab shows "Aw,
Snap!" with `RESULT_CODE_KILLED`, and Reload brings the page back.

**Selection against Chrome** (ADR-0050). Open the same page in a
scratch Chrome and run `getSelection().selectAllChildren(document.body);
getSelection().toString()` over DevTools. The string is the expectation
in `select_all_copies_chromes_text`. In Chrominos, drive drags and double
clicks with `Input.dispatchMouseEvent` (scratch profile) and capture the
window with `screencapture -l`: the highlight is #b3d7ff under the text,
the spaces between selected words filled.

**Print against Chrome** (ADR-0049).

*PDFs.* Print the same page with `Page.printToPDF` in a scratch headless
Chrome and in Chrominos (scratch profile, `--remote-debugging-port`).
Use the same parameters, e.g. A4 with `displayHeaderFooter`. Render both
PDFs at 96 and 192 dpi (PDFKit) and compare:
* `tests/pages/020-document.html`: the header (date at x 32, title
  around the middle + 60, first baseline 30 px down) and the footer (URL
  and "1/1", 23 px up) within 1 px. "Chrominos Weekly" (white on dark)
  prints #ababab-ish on white, as in Chrome.
* An 80-paragraph page (`line-height: 1.5`, `@media print` and
  `@media screen` rules): the same page count (5), and each page's
  first and last line at the same height within 1 px. One page breaks a
  paragraph two-and-one (orphans win), and one moves a two-line
  paragraph to the next page. `pageRanges: "2-3"` gives 2 pages.
* Chrome's print viewport, read with a ladder of `@media print and
  (min-width: …)` rules: 720 px for A4 with 0.4 in margins; 712 px for
  8 in paper with 0.3 in margins.

*Dialog.* Call `print()` from a page with a script, then capture the
window (`screencapture -l`) and compare it with Chrome's `chrome://print`
at 1200×713:
* the "Print" title centred at y 36; Destination, Pages and Layout
  rows at 91, 195 and 249; More settings at 322;
* Cancel and Save 42 px from the bottom.

Over DevTools, in the preview page, check that:
* Landscape and More settings work;
* a Custom range past the last page shows the error and disables Save;
* Cancel returns the same document, its script state kept;
* navigating while the preview shows loads the new page, laid out for
  the screen.

The save panel is left to a person to try.
**Bookmarks bar against Chrome** (ADR-0047).
1. Seed a scratch Chrome profile with a `Default/Bookmarks` file and a
   `Default/Preferences` containing `{"bookmark_bar":
   {"show_on_all_tabs": true}}`.
2. Open it in a headed Chrome, in a 1000×700 window, as
   `scripts/compare-ui.sh` does, and capture the window with
   `screencapture -l`.
3. Render Chrominos with `chrominos screenshot-ui PAGE --width 1000
   --height 700 --scale 2 --bookmarks <that file>`.
4. In both, measure the runs of ink along the bar (columns with
   non-white pixels at y 86–118) and the separator row.

They agree to 1 px: apps 13–27, separator 42–44, the first favicon
59–73, the labels' starts and widths, the elided "Rust Programming…",
"All Bookmarks" at 905–985, and the bottom separator at 120 with the page
at 121. `--bar-menu N|overflow|all` renders a drop-down.

End to end, run a scratch profile with that `Preferences` and read
`innerHeight` over `--remote-debugging-port`. Expect the window height
minus 121, and minus 86 again once the setting is off and the tab has
left the New Tab page, which shows the bar while there are bookmarks.

**Bookmarks against Chrome** (ADR-0046). The manager was compared with
a scratch headless Chrome (`--user-data-dir` from `mktemp -d`). Both read
the same `Default/Bookmarks` file, written in Chrome's format. In each,
`chrome://bookmarks` and `chrominos://bookmarks` show the same tree
(collapsed, "Bookmarks Bar" selected, "Other Bookmarks"), the same items
in the same order, the same header and search pill, and rows 40 px
apart. To test the store end to end, run Chrominos with
`CHROMINOS_PROFILE_DIR` on that file and drive `chrominos.send
('bookmarks.*')` through `--remote-debugging-port`: add, add a folder,
edit, move, remove and search. Then check that the file on disk keeps
Chrome's shape. The star is filled on a bookmarked URL and empty after a
redirect to a different URL. `chrominos screenshot-ui URL --bookmark`
renders the "Bookmark added" bubble, and `--menu --submenu bookmarks`
renders the submenu. Chrome's bubble can't be captured headless because
the star is browser UI, so its geometry follows Chrome's views
(320 px wide, under the star).
`--bookmark-all` renders the "Bookmark all tabs" dialog. After Save
in the window, the `Bookmarks` file has the new folder holding every
tab, in order; open that file in a scratch Chrome profile to check it
shows there too.

**Find in page** (ADR-0045). `chrominos screenshot-ui URL --find QUERY
--find-next N --scale 2` renders the window with the find bar open after
N presses of Enter, scrolled as the window would be; on a local page of
40 paragraphs with "fox", "Foxes" and "FOX" in each it reports 160
matches and marks the 11th orange, and a match far down is centred.
Chrome's find bar itself is browser UI and cannot be captured headless;
compare it by eye in a visible scratch Chrome.

**History against Chrome** (ADR-0044). Local pages (`http.server` on a
scratch folder: three titled pages and one whose script sets its title
after 300 ms) are visited in Chrome headless with a scratch profile,
alpha twice; `chrome://history` is screenshot at 2× and its rows' boxes
read from its shadow DOM (Chrome lists alpha once, at its latest visit).
Chrominos visits the same pages over CDP in a window with a scratch
profile; checked: the history page lists the same rows in the same order
with the script's title, its window screenshot lines up with Chrome's
within 1 px; `chrominos.send` answers the Delete browsing data counter,
search and removal, and `History.json` holds the visits; a second window
on a copy of the profile shows them after a restart, and deleting
browsing history (All time) from the dialog empties the page and the
file.

**DevTools against Chrome.** The DevTools Protocol (ADR-0041) is checked
by running one sequence of calls against Chrominos and against headless
Chrome on the same page and diffing what comes back: console messages and
their RemoteObjects and previews, `Runtime.evaluate` of a set of
expressions (numbers, `-0`, `NaN`, bigint, arrays, nodes, functions, maps,
regexps, symbols, `let` across inputs), `DOM.getDocument`, `DOM.getBoxModel`,
`CSS.getComputedStyleForNode` and `DOM.getOuterHTML`. Start Chrominos with
`--remote-debugging-port 9333` and Chrome with `--remote-debugging-port`,
then run the probe (a ~60-line Python CDP client) on both WebSocket URLs.
On `dt.html` (a heading, a box with margin, border and padding, logging
script) everything matched except the box quads (Chrome snaps layout to
1/64 px) and inline scripts' line numbers. The front-end itself was checked
by loading `devtools://devtools/bundled/devtools_app.html?ws=…` in headless
Chrome against Chrominos and screenshotting the Elements and Console panels;
`CHROMINOS_DEVTOOLS_LOG=1` prints every message both ways and shows the
methods Chrominos does not have yet.

**Scripted probes.** Before scripts could read layout (SRS FR-JS-5, now
covered by the `geometry` oracle suite), states reached by script (scroll
positions) were measured in headless Chrome with a probe page
that scrolls, reads `getBoundingClientRect()`, and prints the numbers via
`--dump-dom`. The numbers became the expected values of unit tests that put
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

**Kerning probe.** A page of one `<span>` per letter pair (`AV`, `To`,
`r.`, …) at several font sizes in one family; read each span's width with
`getBoundingClientRect()` in both browsers and list the pairs that differ
by more than 0.02 px. In the system font the kerning changes with the
size, so the sizes matter: this is what showed the lost device tables in
`ttf-parser` (ADR-0024), and it is the check to repeat after upgrading
`rustybuzz` or `ttf-parser` (96 pairs, none off, with the fix).

**Colour probe.** Convert both screenshots to BMP (`sips -s format bmp`)
and print the pixels at the same points. Rules that no specification
gives, such as the shades of inset and groove borders by colour, are read
off a page of swatches this way (`113-3d-border-shading`).

**Dash patterns.** Where a dashed or dotted side starts and how long its
dashes and gaps are was read from Chrome's screenshot of boxes of many
lengths: the runs of border colour along the middle of each side, as lists
of lengths. Blink's formulas (`StyledStrokeData`) gave all of them except
1px and 2px dotted sides, whose start depends on the length modulo the
period; those come from the measured table in `paint/src/border.rs`.

**Column breaks.** For multi-column pages the geometry oracle is not
enough: a paragraph cut by a column break reports one tall rectangle. Wrap
every word in a `<span id>`, and count the distinct line tops per column in
Chrome and in Chrominos; the first column whose count differs is where a
break rule is wrong (orphans and widows, a dropped margin, the balancing
height).

**Gamma sweep.** Run the text pages with `CHROMINOS_TEXT_GAMMA=1.0|1.3|1.6|2.0
chrominos-compare --filter text` and pick the minimum mismatch (ADR-0006).

## 6. CI

`.github/workflows/ci.yml` runs:

* **check** (Linux): fmt, clippy (`-D warnings`), tests.
* **compare** (macOS, with Chrome installed): the content comparison with `--check`. The report is uploaded as an artifact.

### Tests on a loaded machine

`cargo test --workspace` runs every test binary at once, alongside the GPU
suites, so the tests must not depend on the machine being idle. Tests whose
work happens in real time (video and audio playback, workers, timers)
allow for it:

* The engine's media tests (`videos_play_…`, `media_sources_play_…`,
  `av1_media_sources_play`, `play_before_a_media_source_opens_…`) poll for
  up to 60 s (`poll_until_for`). An idle machine needs about 3 s. With two
  busy threads per core, playback completes in about 15 s, more than the
  10 s other tests allow.
* Tests that compare a sequence of states record the first state before
  polling, since by the first poll a timer may already be due
  (`a_busy_worker_does_not_block_its_page`).

To check a change against load, run tests under two busy loops per core,
stopped afterwards, e.g. with a script that starts
`(while :; do :; done) &` 2×`hw.ncpu` times, `trap`s their kill on exit and
runs `cargo test …`. On 2026-12-13, `chrominos-js` (twice), `chrominos-engine`,
`chrominos-shell`, `-devtools`, `-ui`, `-net` and `-media` passed that way.

`videos_play_their_frames_and_fire_media_events` takes its "before" frame
from a paused seek to 0, not from the first look after load: on a loaded
machine the 2 s clip could already be at its last frame by then. Playing
again at half speed, it checks only that the frames advance.
