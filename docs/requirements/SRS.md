# Chrominos — Software Requirements Specification

| | |
|---|---|
| Document | SRS-CHROMINOS |
| Version | 0.1 (foundation milestone) |
| Status | Living document: update it with every change in behaviour |
| Structure | ISO/IEC/IEEE 29148:2018 (simplified) |

## 1. Introduction

### 1.1 Purpose

Chrominos is a web browser written in Rust. Its engine and UI are modelled
on Chromium (Blink, LayoutNG, Skia, Views). This document states **what**
the system must do and how each requirement is verified. *How* it does it is in
[ARCHITECTURE.md](../architecture/ARCHITECTURE.md), and the *why* behind
key choices is in the [ADRs](../adr/).

### 1.2 Scope and honesty statement

Chromium is about 35 million lines of code produced by more than 15 years of
work. Chrominos does not claim parity. Its goal is a **correct, layered
foundation whose output is continuously and automatically measured against
Chrome**, so that compatibility improves through measured increments rather
than guesswork. Every requirement below has a status, and anything not
implemented is listed in §6.

### 1.3 Definitions

| Term | Meaning |
|---|---|
| Oracle | The installed Google Chrome, used headlessly as the reference renderer |
| Mismatch % | Share of pixels whose channel difference from Chrome exceeds the tolerance (default 24/255) |
| Budget | The highest Mismatch % a test page may have and still pass (`<meta name="chrominos-max-mismatch">`) |
| UA | User agent (the browser's built-in stylesheet and defaults) |
| CSS px | Layout unit; device px = CSS px × device scale factor |

### 1.4 Stakeholders

| Stakeholder | Concern |
|---|---|
| End user | Opens pages, navigates, and reads content that looks like it does in Chrome |
| Engine developer | Needs fast, deterministic tests and a clear place for each feature |
| Reviewer / maintainer | Needs traceability from requirement to code to test, and enforced architecture |

## 2. Requirement conventions

* IDs: `FR-<AREA>-<n>` for functional and `NFR-<AREA>-<n>` for non-functional requirements. IDs are never reused.
* Priority: **M**ust / **S**hould / **C**ould (MoSCoW).
* Status: ✅ implemented and verified · 🟡 partial (limits noted) · ⬜ not started.
* Verification: **T** unit/integration test · **C** Chrome comparison page · **I** inspection · **D** demonstration.

## 3. Functional requirements

### 3.1 Networking and URLs (`chrominos-net`)

| ID | Requirement | Pri | Status | Verification |
|---|---|---|---|---|
| FR-NET-1 | Load `file:`, `data:` (base64 and percent-encoded) and `about:blank` URLs | M | ✅ | T `net::tests::file_urls`, `data_urls` |
| FR-NET-2 | Load `http:` and `https:` URLs with redirects and a timeout | M | ✅ | D `chrominos render https://example.com` |
| FR-NET-3 | Fix up omnibox input: absolute paths, `~/`, existing relative paths, bare host names → `https://` | S | ✅ | T `net::tests::fixup` |
| FR-NET-4 | Report unsupported schemes as typed errors, never panics | M | ✅ | T `net::tests::unsupported` |
| FR-NET-5 | Honour the HTTP `charset` and `<meta charset>`; decode legacy encodings | S | ⬜ | (UTF-8 only today) |

### 3.2 HTML parsing (`chrominos-html`, `chrominos-dom`)

| ID | Requirement | Pri | Status | Verification |
|---|---|---|---|---|
| FR-HTML-1 | Tokenise per WHATWG §13.2.5: tags, attributes (first one wins), comments, DOCTYPE, self-closing | M | ✅ | T `html::tokenizer::tests::*` |
| FR-HTML-2 | RAWTEXT (`style`, `script`, …) and RCDATA (`title`, `textarea`) states | M | ✅ | T `raw_text_ignores_markup`, `rcdata_decodes_references` |
| FR-HTML-3 | Decode named, decimal and hex character references, including the attribute legacy rule and C1 remapping | M | ✅ | T `entities::tests::*` |
| FR-HTML-4 | Build a tree with implied `html`/`head`/`body`, routing metadata into `head` | M | ✅ | T `implies_html_head_body`, `metadata_goes_to_head` |
| FR-HTML-5 | Void elements, `p` auto-closing, implied end tags for `li`/`dd`/`dt`/`option` | M | ✅ | T `tree_builder::tests::*` |
| FR-HTML-6 | Detect quirks mode from a missing or legacy DOCTYPE | S | 🟡 detected, not acted upon | T `quirks_mode_without_doctype` |
| FR-HTML-7 | Adoption agency algorithm for misnested formatting elements | S | ⬜ | html5lib-tests (planned) |
| FR-HTML-8 | Table insertion modes and foster parenting | S | ⬜ | |
| FR-HTML-9 | Foreign content (SVG, MathML) | C | ⬜ | |

### 3.3 CSS parsing (`chrominos-css`)

| ID | Requirement | Pri | Status | Verification |
|---|---|---|---|---|
| FR-CSS-1 | Tokenise per CSS Syntax 3, including escapes, functions, at-keywords and numeric types | M | ✅ | T `css::tokenizer::tests::*` |
| FR-CSS-2 | Parse style rules, drop invalid declarations, recover from invalid rules | M | ✅ | T `parses_rules_and_skips_invalid`, `invalid_values_dropped` |
| FR-CSS-3 | Selectors level 3: type, universal, class, id, attribute (all operators), 4 combinators, structural pseudo-classes with An+B, `:not()` | M | ✅ | T `selectors::tests::*` |
| FR-CSS-4 | Specificity per Selectors 4 | M | ✅ | T `specificity` |
| FR-CSS-5 | Expand shorthands at parse time: margin, padding, border(-*), font, background, list-style, text-decoration | M | ✅ | T `margin_shorthand_expands`, `border_shorthand_any_order`, `font_shorthand` |
| FR-CSS-6 | Colors: 148 named, hex 3/4/6/8, `rgb[a]()`, `hsl[a]()`, `transparent`, `currentcolor` | M | ✅ | T `values::tests::colors`, `color_names::tests::*` |
| FR-CSS-7 | Lengths: px, em, rem, ex, ch, vw, vh, vmin, vmax, and absolute units | M | ✅ | T `values::tests::lengths` |
| FR-CSS-8 | `@media` with types and width/height ranges; `@import` | S | ✅ | T `media::tests::*`, `parser::tests::imports` |
| FR-CSS-10 | `float`, `clear`, `position`, `top`/`right`/`bottom`/`left`, `inset`, `z-index`; blockification of floated and absolutely positioned boxes | M | ✅ | T `floats_and_positioning`, `floats_and_absolute_positioning_blockify` |
| FR-CSS-9 | `calc()`, custom properties, `@font-face`, `@supports` | S | ⬜ | |

### 3.4 Style (`chrominos-style`)

| ID | Requirement | Pri | Status | Verification |
|---|---|---|---|---|
| FR-STYLE-1 | Cascade origins and importance: UA < author < author `!important` < UA `!important`; inline style highest among author declarations | M | ✅ | T `specificity_order_and_important`, `inline_style_wins_and_inherits` |
| FR-STYLE-2 | Inheritance and the `inherit`, `initial` and `unset` keywords | M | ✅ | T `inherit_keyword_and_decorations` |
| FR-STYLE-3 | A UA stylesheet derived from Chromium's `html.css` | M | ✅ | T `ua_defaults`; C all pages |
| FR-STYLE-4 | Resolve em, rem and percentage font sizes; keyword sizes from Blink's 16 px table | M | ✅ | T `em_units_and_currentcolor` |
| FR-STYLE-5 | Blink's generic-monospace quirk: 13 px default | M | ✅ | T `monospace_quirk`; C `014-pre` |
| FR-STYLE-6 | Blink border-width snapping, and a zero width when the style is `none` | M | ✅ | T `border_style_none_zeroes_width`; C `001-boxes` |
| FR-STYLE-7 | Text-decoration propagation to descendants | M | ✅ | T `inherit_keyword_and_decorations`; C `012` |

### 3.5 Text (`chrominos-text`)

| ID | Requirement | Pri | Status | Verification |
|---|---|---|---|---|
| FR-TEXT-1 | Resolve CSS family lists and generics to system fonts the way Chrome on macOS does (Times, Helvetica, Menlo) | M | ✅ | T `selects_some_face_for_generics`; metrics probe |
| FR-TEXT-2 | Shape text with OpenType shaping (kerning, ligatures) | M | ✅ | T `shaping_produces_advances` |
| FR-TEXT-3 | Font metrics rounded like Blink's `SimpleFontData`, including the macOS ascent adjustment for classic fonts | M | ✅ | T `metrics_are_whole_pixels`; C `010`, `011`, `014` |
| FR-TEXT-4 | Per-character fallback for missing glyphs | S | 🟡 fixed fallback list | T `unknown_family_falls_back` |
| FR-TEXT-5 | Bidirectional text and complex-script itemisation | S | ⬜ | |

### 3.6 Layout (`chrominos-layout`)

| ID | Requirement | Pri | Status | Verification |
|---|---|---|---|---|
| FR-LAYOUT-1 | Box tree generation: anonymous block wrappers, `display: none` and `contents` | M | ✅ | T `display_none_and_title`; C all |
| FR-LAYOUT-2 | Block layout: width and auto-margin resolution, `box-sizing`, min/max | M | ✅ | T `auto_margins_center`; C `001` |
| FR-LAYOUT-3 | Margin collapsing: parent-child, siblings, empty boxes, BFC roots | M | ✅ | T `body_margin_collapses_with_h1`, `sibling_margins_collapse`, `strut_collapses_positive_and_negative`; C `002` (0.00%) |
| FR-LAYOUT-4 | Inline layout: whitespace processing, line breaking, `text-align`, LayoutNG half-leading | M | ✅ | T `text_wraps_into_multiple_lines`; C `010`–`012` |
| FR-LAYOUT-5 | `white-space: pre`, `pre-wrap`, `pre-line` and `nowrap` | M | ✅ | C `014-pre` |
| FR-LAYOUT-6 | Inline-block shrink-to-fit sizing | M | ✅ | T `inline_block_shrinks_to_fit` |
| FR-LAYOUT-7 | Outside list markers: Blink symbol geometry and ordinal text | M | ✅ | T `box_tree::tests::counters`; C `013-lists` |
| FR-LAYOUT-8 | Floats and clearance: CSS 2 §9.5.1 placement rules, line boxes and new BFCs shortened beside floats, `clear`, BFC roots contain floats, floats inside inline content | M | ✅ | T `float::tests::*`, `floats_stack_wrap_and_clear`, `floats_follow_collapsed_margins_and_shorten_lines`, `bfc_roots_contain_floats`; C `030` (0.00%), `031` |
| FR-LAYOUT-9 | Positioning: relative, absolute (CSS 2 §10.3.7/§10.6.4 constraint equations, static position), fixed, sticky (against the viewport or the nearest scroll container, view rectangle deflated by the scroller's padding, margin box limited to the containing block / scrollable content) | M | ✅ (relative offsets on inline boxes not applied; percentage sticky insets treated as 0) | T `positioned::tests::*`, `absolute_and_relative_positioning`, `fixed_content_does_not_scroll`, `sticky_against_the_viewport_matches_chrome`, `sticky_in_a_scroll_container_matches_chrome` (expected values measured in Chrome); C `032` (0.00%), `061` |
| FR-LAYOUT-10 | Flexbox (CSS Flexbox 1 §9): `flex-direction` (incl. reverse), `flex-wrap` (incl. `wrap-reverse`), `flex` / `flex-grow` / `flex-shrink` / `flex-basis` with min/max freezing and automatic minimum size, `order`, `gap`, `justify-content`, `align-items` / `align-self` (incl. `baseline`), `align-content`, auto margins, `inline-flex` | M | ✅ (no `writing-mode`; abspos children use the content-box origin as static position; sizes not snapped to Blink's 1/64 px `LayoutUnit`) | T `flex_grow_shrink_and_justify`, `flex_items_shrink_to_min_content_and_stretch`, `flex_column_wrap_and_order`, `flex_items_are_blockified_and_do_not_float`, `properties::tests::*`; C `050`, `051` (0.00%), `052` |
| FR-LAYOUT-11 | Tables | S | ⬜ (cells laid out as inline-block) | |
| FR-LAYOUT-12 | Grid | S | ⬜ (laid out as block) | |
| FR-LAYOUT-13 | `vertical-align` (all keywords, lengths, percentages) for atomic inlines: images, inline-blocks | S | 🟡 (not yet applied to text and inline boxes, so `<sub>`/`<sup>` stay on the baseline) | T `vertical_align_of_images`; C `041` (0.00%) |
| FR-LAYOUT-14 | `<img>`: concurrent fetch, PNG/JPEG/GIF/WebP/BMP decode, natural size, `width`/`height` attributes as presentational hints, aspect-ratio transfer, CSS 2 §10.4 min/max table, inline/block/float/absolute placement, alt text for broken images | M | ✅ (first GIF frame only; no `srcset`, `object-fit`, lazy loading; broken-image icon not drawn) | T `replaced::tests::*`, `bitmap_decodes_and_draws_scaled`, `image_dimension_attributes_are_hints`, `images_have_natural_size_and_paint`, `broken_images`; C `040`, `041` (0.00%) |
| FR-LAYOUT-15 | Other replaced elements: `<svg>`, `<video>`, `<canvas>`, form controls | M | ⬜ | |

### 3.7 Paint and raster (`chrominos-paint`, `chrominos-gfx`)

| ID | Requirement | Pri | Status | Verification |
|---|---|---|---|---|
| FR-PAINT-1 | Propagate the canvas background from root or body | M | ✅ | C `020-document` |
| FR-PAINT-2 | Paint backgrounds and borders: solid, inset, outset, groove, ridge | M | 🟡 dashed/dotted/double drawn solid | T `blink_shading`; C `001` |
| FR-PAINT-8 | `border-radius` (longhands and the `/` shorthand, elliptical and percentage radii, overlap scaling): rounded backgrounds, borders (per-side colours split towards the centre), overflow clipping to the inner border edge, images clipped to the content edge | S | 🟡 (no `box-shadow`; mixed-colour corner joins approximate Blink's) | T `rrect_radii_are_constrained_and_inset`, `rounded_clip_and_transform_layers`, `properties::tests::*`; C `070` |
| FR-PAINT-3 | Mitred border joins, as Blink's `BoxBorderPainter` draws them | M | ✅ | C `001` (0.02%) |
| FR-PAINT-4 | Glyph rasterisation with sub-pixel positioning and a Chrome-matched coverage gamma | M | ✅ | T `glyphs_render_ink`; C text pages |
| FR-PAINT-5 | Underline, overline and line-through | M | ✅ | C `012` |
| FR-PAINT-6 | Device-scale (HiDPI) rasterisation, with display lists kept in CSS px | M | ✅ | D window on Retina |
| FR-PAINT-7 | Stacking contexts and `z-index` (CSS 2 Appendix E paint phases); fixed content does not scroll | S | ✅ | T `z_index_orders_painting`; C `032` |
| FR-PAINT-9 | `overflow` / `overflow-x` / `overflow-y` (`visible`, `hidden`, `clip`, `scroll`, `auto`): padding-box clipping in every paint phase; positioned descendants clipped only by ancestors in their containing-block chain; root/`<body>` overflow propagated to the viewport; scroll containers establish a BFC and have no flex automatic minimum; wheel scrolling of scroll containers with chaining to the viewport | S | ✅ (no visible scrollbars, like Chrome's overlay scrollbars; no `border-radius` clipping; no horizontal viewport scrolling) | T `overflow_clips_and_scrolls`, `absolute_boxes_escape_clips_below_their_containing_block`, `body_overflow_propagates_to_viewport`, `fixed_items_ignore_scroll`; C `060` |
| FR-PAINT-10 | `opacity`: group compositing in an offscreen layer; opacity < 1 forms a stacking context painted with the `z-index: 0` layers | S | ✅ | T `opacity_composites_as_a_group`; C `061` (0.00%) |
| FR-PAINT-11 | 2-D `transform` (`translate*`, `scale*`, `rotate`, `skew*`, `matrix`) and `transform-origin`: stacking context, containing block for absolute and fixed descendants; translations painted as exact offsets, other transforms composited from an offscreen layer | S | ✅ (no 3-D; hit testing ignores transforms; layer composite softens rotated text slightly; content outside the canvas before transforming is lost) | T `transforms_paint_and_contain_fixed_boxes`, `rounded_clip_and_transform_layers`; C `071` |
| FR-PAINT-12 | `box-shadow`, filters, `mix-blend-mode`, dashed/dotted/double borders | S | ⬜ | |

### 3.8 Browser UI and shell (`chrominos-ui`, `chrominos-shell`)

| ID | Requirement | Pri | Status | Verification |
|---|---|---|---|---|
| FR-UI-1 | A window with a tab strip, back/forward/reload, an omnibox and a content viewport, laid out like Chrome on macOS (tabs in the title bar) | M | ✅ | T `ui::tests::*`; D `chrominos` |
| FR-UI-11 | Omnibox URL display like Chrome's: a "File" chip for local files; `https://` and `www.` elided | S | ✅ | T `url_display::tests::*` |
| FR-UI-12 | Tab search, bookmark star, profile and app menu (currently drawn only, with no action) | C | 🟡 | |
| FR-UI-2 | Navigate by typing in the omnibox and pressing Enter, or by clicking links | M | ✅ | T `link_hit_testing`; D |
| FR-UI-3 | Per-tab session history with back and forward; a new navigation truncates forward entries | M | ✅ | T `history_back_forward` |
| FR-UI-4 | Multiple tabs: open, select, close (closing the last tab quits) | M | ✅ | T `closing_tabs_keeps_valid_active_index` |
| FR-UI-5 | Load pages off the UI thread and discard results of superseded navigations | M | ✅ | T `stale_results_are_dropped` |
| FR-UI-6 | Show an error page for failed navigations | M | ✅ | T `errors_render_error_page` |
| FR-UI-7 | Scroll with the wheel, trackpad and keys (arrows, Page Up/Down, Space, Home, End) | M | ✅ | D |
| FR-UI-8 | Keyboard shortcuts: ⌘L, ⌘T, ⌘W, ⌘R, ⌘[, ⌘], ⌘Q | S | ✅ | D |
| FR-UI-9 | Headless commands: `render`, `screenshot-ui` (UI and page offscreen), `dump` | M | ✅ | D; used by the comparison scripts |
| FR-UI-10 | Text selection, find-in-page, bookmarks, downloads, settings | C | ⬜ | |

### 3.9 Comparison against Chrome (`chrominos-compare`, `scripts/`)

| ID | Requirement | Pri | Status | Verification |
|---|---|---|---|---|
| FR-CMP-1 | Render every page in `tests/pages` with both Chrome (headless) and Chrominos at the same viewport and DPR | M | ✅ | D `chrominos-compare` |
| FR-CMP-2 | Per-pixel diff with a tolerance; report mismatch % and mean absolute error | M | ✅ | T `diff::tests::*` |
| FR-CMP-3 | An HTML report with side-by-side, diff and swipe views; machine-readable `results.json` | M | ✅ | I `target/compare/index.html` |
| FR-CMP-4 | Per-page budgets; `--check` sets a failing exit code for CI | M | ✅ | D |
| FR-CMP-5 | Compare arbitrary URLs (`url`) and arbitrary PNGs (`diff`) | S | ✅ | D |
| FR-CMP-6 | Compare the browser UI: capture a real Chrome window and the Chrominos window at the same size and scale, then diff | S | ✅ 3.5% | D `scripts/compare-ui.sh`; T `ui::tests::matches_chrome_measurements` |

### 3.10 Scripting

| ID | Requirement | Pri | Status |
|---|---|---|---|
| FR-JS-1 | Execute JavaScript with a DOM binding layer | M | ⬜ (largest single gap; see ADR candidates in §6) |

## 4. Non-functional requirements

| ID | Requirement | Pri | Status | Verification |
|---|---|---|---|---|
| NFR-COMPAT-1 | Every page in `tests/pages` stays within its mismatch budget against the installed Chrome | M | ✅ 20/20 | C `chrominos-compare --check` |
| NFR-COMPAT-2 | Line-height `normal` equals Chrome's for the generic families at 9–40 px | M | ✅ | Metrics probe (TESTING.md §5) |
| NFR-PERF-1 | Render a typical article (`020-document`) from parsing through raster in under 50 ms (release build) | S | ✅ about 10 ms | D `chrominos render --timings` |
| NFR-PERF-2 | The UI thread never blocks on the network | M | ✅ | I `app.rs` loader threads |
| NFR-SAFE-1 | No `unsafe` code in Chrominos crates | M | ✅ | I `unsafe_code = "forbid"` workspace lint |
| NFR-ROBUST-1 | Malformed HTML or CSS never panics; invalid input degrades gracefully | M | 🟡 | T parser recovery tests; fuzzing planned |
| NFR-MAINT-1 | Crates depend only on lower layers | M | ✅ | T `crates_only_depend_on_lower_layers` |
| NFR-MAINT-2 | Every public item is documented | M | ✅ | I `missing_docs = "warn"` with zero warnings |
| NFR-MAINT-3 | `cargo clippy --workspace --all-targets` is clean | M | ✅ | CI |
| NFR-PORT-1 | Engine crates are platform-independent; platform specifics are isolated (`text::platform`, `shell`) | S | ✅ | I |
| NFR-SEC-1 | Comparison runs use an isolated, throwaway Chrome profile | M | ✅ | I `chrome.rs`, `compare-ui.sh` |

## 5. Traceability

Requirement → code: each requirement area maps to exactly one crate (§3
headings). The modules cite the IDs they implement in their docs (for
example `chrominos-html::tree_builder` cites FR-HTML-*).

Requirement → test: see the Verification column. Test names are given as
`module::tests::name` and can be run with `cargo test <name>`.

Change control: a PR that changes behaviour updates this table in the same
commit. Moving a status to ✅ requires a test, a comparison page, or both.

## 6. Known gaps (prioritised backlog)

1. **`box-shadow`, dashed/dotted borders** (FR-PAINT-12).
2. **CSS backgrounds with images, `srcset`, `object-fit`, SVG** (FR-LAYOUT-15).
3. **Grid** (FR-LAYOUT-12) and **tables** (FR-LAYOUT-11).
4. **JavaScript** (FR-JS-1): engine choice (Boa vs. V8 bindings vs. QuickJS) will be decided in a dedicated ADR.
5. **HTML parser completeness** (FR-HTML-7..9), validated against html5lib-tests.
6. **Tables, grid, `vertical-align` on text, bidi, `calc()`, custom properties, web fonts.**
7. Filters, blend modes, 3-D transforms (FR-PAINT-12).
