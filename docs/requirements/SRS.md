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
| FR-NET-6 | Report the final URL after HTTP redirects; reuse connections through one process-wide HTTP agent; submit forms with POST (`application/x-www-form-urlencoded`) | M | ✅ | T `redirects_update_the_history_entry`; D google.com → www.google.com, html.duckduckgo.com search |
| FR-NET-3 | Fix up omnibox input: absolute paths, `~/`, existing relative paths, bare host names → `https://` | S | ✅ | T `net::tests::fixup` |
| FR-NET-4 | Report unsupported schemes as typed errors, never panics | M | ✅ | T `net::tests::unsupported` |
| FR-NET-5 | Honour the HTTP `charset` and `<meta charset>`; decode legacy encodings | S | ⬜ | (UTF-8 only today) |
| FR-NET-9 | An in-memory HTTP cache reuses fresh GET responses (RFC 9111 §4.2: `max-age`, `Expires`, the 10% `Last-Modified` heuristic; `no-store`/`no-cache` are not reused; no revalidation yet), concurrent GETs of one URL share a single download, and preloaded responses are kept for one use | S | 🟡 | T `cache::tests` |
| FR-NET-10 | At most 6 requests to one host run at once (Chrome's per-host socket limit); queued requests start in priority order (stylesheets, then waited-for fetches, then scripts and fonts, then images); a connection that stays silent for 10 s is dropped and retried | S | ✅ | T `limiter::tests` |
| FR-NET-11 | Disk cache (the browser binary): responses HTTP lets us reuse are kept on disk until they expire, so the next window does not download them again; one file per URL, written atomically, trimmed to 512 MB oldest first; `CHROMINOS_CACHE_DIR` moves it, `CHROMINOS_CACHE=0` turns it off (tests and the comparison harness do not use it) | S | ✅ (no revalidation, `Vary` or `no-cache` reuse) | T `disk::tests::entries_round_trip_and_expire`; D Google warm load: its 1.2 MB script and doodle come from disk (`GET(disk)` in `CHROMINOS_NET_LOG`) |
| FR-NET-12 | Cookies (RFC 6265 §5): one in-memory jar per process, filled by `Set-Cookie` and `document.cookie`, sent as `Cookie` with documents, subresources and same-origin script requests (Fetch's default credentials mode); host-only and `Domain` cookies, `Path`, `Expires`/`Max-Age`, `Secure`, `HttpOnly` (hidden from script and protected from it), replacement keeping the original order; a cookie line containing a control character other than tab is ignored whole (RFC 6265bis §5.6, as Chrome), so it can never make the `Cookie` request header invalid | M | 🟡 no `SameSite`, public suffix list (a `Domain` needs two labels), persistence across runs, `credentials: 'include'`, or cookies on redirect hops inside one request | T `cookies::tests::domains_paths_and_flags`, `document_cookie_uses_the_cookie_jar`; D google.com/search: its script check sets `SG_SS`, reloads, and is accepted |
| FR-NET-13 | Navigation request headers (Fetch Metadata, Referrer Policy, UA client hints): documents are requested with `Referer` under the default `strict-origin-when-cross-origin` policy, `Sec-Fetch-Site/Mode/Dest/User` (`User` only for user navigations, `Dest: iframe` in frames), `Upgrade-Insecure-Requests`, and `Origin` on form POSTs; every request carries the low-entropy `sec-ch-ua*` hints | M | 🟡 subresources get no `Sec-Fetch-*` or `Referer`; same-site uses the last two host labels (no public suffix list); `<meta name=referrer>` and `Referrer-Policy` are ignored | T `navigations_send_referrer_and_fetch_metadata`, `referrer_policy_and_site` |
| FR-NET-8 | Idempotent requests (GET, and script `GET`/`HEAD`/`PUT`/`DELETE`/`OPTIONS`) are retried once after a transport failure, as Chrome retries a request that fails on a reused keep-alive connection; POST is never retried | M | ✅ | T `idempotent_requests_retry_after_a_dropped_connection` |
| FR-NET-7 | Send a Chrome-compatible `User-Agent` (Chrome's token plus `Chrominos/0.1`, as Chromium-based browsers do) and Chrome's `Accept` / `Accept-Language`, so servers send the same page they send Chrome | M | ✅ | D google.com serves its modern page (it serves a legacy no-JS page to unknown agents) |

### 3.2 HTML parsing (`chrominos-html`, `chrominos-dom`)

| ID | Requirement | Pri | Status | Verification |
|---|---|---|---|---|
| FR-HTML-1 | Tokenise per WHATWG §13.2.5: tags, attributes (first one wins), comments, DOCTYPE, self-closing | M | ✅ | T `html::tokenizer::tests::*` |
| FR-HTML-2 | RAWTEXT (`style`, `script`, …) and RCDATA (`title`, `textarea`) states | M | ✅ | T `raw_text_ignores_markup`, `rcdata_decodes_references` |
| FR-HTML-3 | Decode named, decimal and hex character references, including the attribute legacy rule and C1 remapping | M | ✅ | T `entities::tests::*` |
| FR-HTML-4 | Build a tree with implied `html`/`head`/`body`, routing metadata into `head` | M | ✅ | T `implies_html_head_body`, `metadata_goes_to_head` |
| FR-HTML-5 | Void elements, `p` auto-closing, implied end tags for `li`/`dd`/`dt`/`option` | M | ✅ | T `tree_builder::tests::*` |
| FR-HTML-10 | The parser's scripting flag follows whether scripts run (HTML §13.2.3.5). On (the default): `<noscript>` content is raw text and the element is hidden, so a `<noscript>` meta refresh is inert. Off (`CHROMINOS_JS=0`): its content is parsed as markup and rendered, including "in head noscript" metadata | M | ✅ | T `noscript_is_raw_text_when_scripting`, `noscript_content_is_markup`, `noscript_hidden_only_with_scripting`, `meta_refresh_is_parsed_like_chrome`; C `090-js-dom` |
| FR-HTML-6 | Detect quirks mode from a missing or legacy DOCTYPE | S | 🟡 detected, not acted upon | T `quirks_mode_without_doctype` |
| FR-HTML-7 | Adoption agency algorithm for misnested formatting elements | S | ⬜ | html5lib-tests (planned) |
| FR-HTML-8 | Table insertion modes and foster parenting | S | 🟡 implied `<tbody>` around rows directly in a `<table>` and `<tr>` around cells directly in a row group; table scope for closing cells, rows, row groups and tables; no foster parenting of misplaced content | T `tables_get_implied_row_groups_and_rows` |
| FR-HTML-9 | Foreign content (SVG, MathML) | C | ⬜ | |

### 3.3 CSS parsing (`chrominos-css`)

| ID | Requirement | Pri | Status | Verification |
|---|---|---|---|---|
| FR-CSS-1 | Tokenise per CSS Syntax 3, including escapes, functions, at-keywords and numeric types | M | ✅ | T `css::tokenizer::tests::*` |
| FR-CSS-2 | Parse style rules, drop invalid declarations, recover from invalid rules | M | ✅ | T `parses_rules_and_skips_invalid`, `invalid_values_dropped` |
| FR-CSS-3 | Selectors level 3: type, universal, class, id, attribute (all operators), 4 combinators, structural pseudo-classes with An+B, `:not()`; form states `:checked`, `:disabled`, `:enabled`, `:placeholder-shown`; `::placeholder`; pseudo-classes Chrome accepts but that match nothing in a static document (`:host`, `:hover`, `:popover-open`, …) parse, so lists like `:root, :host` still apply | M | ✅ | T `selectors::tests::*`, `form_state_pseudo_classes` |
| FR-CSS-4 | Specificity per Selectors 4 | M | ✅ | T `specificity` |
| FR-CSS-5 | Expand shorthands at parse time: margin, padding, border(-*), font, background, list-style, text-decoration | M | ✅ | T `margin_shorthand_expands`, `border_shorthand_any_order`, `font_shorthand` |
| FR-CSS-6 | Colors: 148 named, hex 3/4/6/8, `rgb[a]()`, `hsl[a]()`, `transparent`, `currentcolor` (newer colour spaces: FR-CSS-16) | M | ✅ | T `values::tests::colors`, `color_names::tests::*` |
| FR-CSS-7 | Lengths: px, em, rem, ex, ch, vw, vh, vmin, vmax, and absolute units | M | ✅ | T `values::tests::lengths` |
| FR-CSS-8 | `@media` with types and width/height ranges; `@import` | S | ✅ | T `media::tests::*`, `parser::tests::imports` |
| FR-CSS-10 | `float`, `clear`, `position`, `top`/`right`/`bottom`/`left`, `inset`, `z-index`; blockification of floated and absolutely positioned boxes | M | ✅ | T `floats_and_positioning`, `floats_and_absolute_positioning_blockify` |
| FR-CSS-9 | Math functions `calc()`, `min()`, `max()`, `clamp()` with type checking; relative units resolved at computed-value time; percentages kept linear (`px + %`) for layout; negative results clamped for non-negative properties | M | ✅ | T `calc::tests::*`, `calc_resolves_relative_units`; C google.com, baidu.com |
| FR-CSS-11 | Custom properties (`--*`) cascade and always inherit; `var()` with fallbacks in any property, including shorthands; values invalid at computed-value time behave as `unset`; reference cycles are invalid | M | ✅ | T `custom::tests::*`, `custom_properties_cascade_and_inherit`, `custom_property_cycles_are_invalid` |
| FR-CSS-12 | `@font-face` web fonts: `src` lists with `format()` hints (TrueType, OpenType, WOFF 1.0), weight ranges and style matched per CSS Fonts 4 §5.2, families scoped to the document and shadowing installed fonts; unquoted `url()` tokens | M | 🟡 | T `font_face::tests::*`, `webfont::tests::*`, `fonts::tests::*`, `tokenizer::tests::unquoted_urls`; C baidu.com icon font. WOFF2, `local()`, `unicode-range` parsing and `font-display` not yet |
| FR-CSS-13 | `@supports` conditions | C | ⬜ | (blocks are applied unconditionally) |
| FR-CSS-14 | Generated content (CSS Pseudo 4 §2.1, Generated Content 3 §1): `::before` / `::after` (and legacy `:before` / `:after`) generate boxes with `content` strings, `attr()` and quotes, inline by default, any `display`, floated or positioned; none for `content: normal/none`, `display: none` or replaced elements | M | 🟡 counters, images and the `quotes` property not rendered (counters produce no text, quotes use the outermost English pair) | T `before_and_after_generate_boxes`, `generated_content_and_clearfix`; C `036` |
| FR-CSS-15 | Cascade layers (CSS Cascade 5 §6.4): `@layer a, b.c;` statements, named, nested and anonymous `@layer` blocks; layers ordered by first declaration across all author sheets, a layer's own rules above its sub-layers, unlayered rules above every layer, the order reversed for `!important`; the `style` attribute above all layers and presentational hints below them | M | 🟡 no `layer()` in `@import`, `revert-layer` acts as `unset`; layers declared inside non-matching `@media` are not declared | T `parser::tests::layer_rules`, `cascade_layers_order_rules`; D nonresident.llc (Tailwind 4) |
| FR-CSS-16 | CSS Color 4/5: `lab()`, `lch()`, `oklab()`, `oklch()` (percentages, `none`, hue units, `/ alpha`) and `color-mix(in <space> [shorter\|longer hue]?, …)` in `srgb`, `srgb-linear`, `lab`, `lch`, `oklab`, `oklch`, `xyz(-d50/-d65)` with premultiplied interpolation and CSS Color 5 percentage normalisation | M | 🟡 out-of-gamut colours are clipped to sRGB (Chrome gamut-maps to the display, wider on P3 screens); no `color()`, `hwb()`, relative colour syntax, or `currentcolor` inside `color-mix()` | T `color_4_spaces_match_their_srgb_equivalents`, `color_mix` |
| FR-CSS-17 | Logical properties (CSS Logical 1) for horizontal-tb, ltr: `margin`/`padding`/`inset`/`border(-width/-style/-color)` with `-inline`/`-block` (one or two values) and `-inline-start`/`-end`/`-block-start`/`-end`; `inline-size`/`block-size` and their `min-`/`max-` forms, also when the value uses `var()` | M | 🟡 mapping is fixed: no `direction: rtl` or vertical `writing-mode` | T `logical_properties_map_to_physical_sides` |
| FR-CSS-18 | Table properties: `border-spacing` (one or two lengths) and `border-collapse`, both inherited; Chrome's UA rules for tables (`border-spacing: 2px`, row groups `vertical-align: middle`, rows and cells inheriting it) | M | ✅ | C `075-tables` |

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
| FR-STYLE-8 | Form-control styling: Chromium's control rules in the UA sheet, `appearance`, `resize`, `::placeholder` styles, and recording whether an author rule set a background or border (Blink's `IsControlStyled`) | M | ✅ | T `form_controls_author_styling_and_placeholder`; C `080`, `081` |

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
| FR-LAYOUT-15 | Soft wrap opportunities inside words: Blink's ASCII table between ASCII characters (after `-` and `?` only, measured in Chrome), UAX #14 elsewhere; `overflow-wrap` / `word-wrap` `break-word` and `anywhere` (which also lowers min-content) break overflowing words at character boundaries | M | ✅ | T `soft_wraps_follow_blink_for_ascii`, `overflow_wrap_breaks_long_words_like_chrome`; C `033-overflow-wrap` |
| FR-LAYOUT-5 | `white-space: pre`, `pre-wrap`, `pre-line` and `nowrap` | M | ✅ | C `014-pre` |
| FR-LAYOUT-6 | Inline-block shrink-to-fit sizing | M | ✅ | T `inline_block_shrinks_to_fit` |
| FR-LAYOUT-7 | Outside list markers: Blink symbol geometry and ordinal text | M | ✅ | T `box_tree::tests::counters`; C `013-lists` |
| FR-LAYOUT-8 | Floats and clearance: CSS 2 §9.5.1 placement rules, line boxes and new BFCs shortened beside floats, `clear`, BFC roots contain floats, floats inside inline content | M | ✅ | T `float::tests::*`, `floats_stack_wrap_and_clear`, `floats_follow_collapsed_margins_and_shorten_lines`, `bfc_roots_contain_floats`; C `030` (0.00%), `031` |
| FR-LAYOUT-9 | Positioning: relative, absolute (CSS 2 §10.3.7/§10.6.4 constraint equations, static position), fixed, sticky (against the viewport or the nearest scroll container, view rectangle deflated by the scroller's padding, margin box limited to the containing block / scrollable content) | M | ✅ (relative offsets on inline boxes not applied; percentage sticky insets treated as 0) | T `positioned::tests::*`, `absolute_and_relative_positioning`, `fixed_content_does_not_scroll`, `sticky_against_the_viewport_matches_chrome`, `sticky_in_a_scroll_container_matches_chrome` (expected values measured in Chrome); C `032` (0.00%), `061` |
| FR-LAYOUT-10 | Flexbox (CSS Flexbox 1 §9): `flex-direction` (incl. reverse), `flex-wrap` (incl. `wrap-reverse`), `flex` / `flex-grow` / `flex-shrink` / `flex-basis` with min/max freezing and automatic minimum size, `order`, `gap`, `justify-content`, `align-items` / `align-self` (incl. `baseline`), `align-content`, auto margins, `inline-flex` | M | ✅ (no `writing-mode`; abspos children use the content-box origin as static position; sizes not snapped to Blink's 1/64 px `LayoutUnit`) | T `flex_grow_shrink_and_justify`, `flex_items_shrink_to_min_content_and_stretch`, `flex_column_wrap_and_order`, `flex_items_are_blockified_and_do_not_float`, `properties::tests::*`; C `050`, `051` (0.00%), `052` |
| FR-LAYOUT-11 | Tables (CSS 2 §17): anonymous tables, rows and cells complete the structure (§17.2.1), including a lone `display: table-cell`; `<thead>` first and `<tfoot>` last; the automatic layout algorithm (§17.5.2.2): column min-/max-content widths from cells, `colspan` spread in proportion to max-content widths, shrink-to-fit or specified table width with auto margins; `border-spacing` and the separated borders model, `border-collapse: collapse` as shared borders; rows as tall as their tallest cell or specified `height`, cells aligned by `vertical-align` (`baseline`, `top`, `middle`, `bottom`), a specified table height shared among rows; captions above the table; percentage heights of inline-blocks against a definite parent height | S | 🟡 no `rowspan`, `<col>`/`<colgroup>` widths, percentage column widths, `table-layout: fixed` (laid out as `auto`), `caption-side: bottom` or `visibility: collapse`; collapsed borders exact only when cell borders are uniform, and the table's own border does not collapse with them | C `075-tables` |
| FR-LAYOUT-12 | Grid | S | ⬜ (laid out as block) | |
| FR-LAYOUT-13 | `vertical-align` (all keywords, lengths, percentages) for atomic inlines: images, inline-blocks | S | 🟡 (not yet applied to text and inline boxes, so `<sub>`/`<sup>` stay on the baseline) | T `vertical_align_of_images`; C `041` (0.00%) |
| FR-LAYOUT-14 | `<img>`: concurrent fetch, PNG/JPEG/GIF/WebP/BMP decode, natural size, `width`/`height` attributes as presentational hints, aspect-ratio transfer, CSS 2 §10.4 min/max table, inline/block/float/absolute placement, alt text for broken images | M | ✅ (first GIF frame only; no `srcset`, `object-fit`, lazy loading; broken-image icon not drawn) | T `replaced::tests::*`, `bitmap_decodes_and_draws_scaled`, `image_dimension_attributes_are_hints`, `images_have_natural_size_and_paint`, `broken_images`; C `040`, `041` (0.00%) |
| FR-LAYOUT-15 | Other replaced elements: `<svg>`, `<video>`, `<canvas>`, form controls | M | ⬜ | |
| FR-FRAME-1 | `<iframe src>` (HTML §4.8.5): a nested page of its own (document, styles, scripts, script thread), loaded in the background at its content-box size (default 300×150, `width`/`height`, `frameborder=0`), painted into the content box, receiving clicks and keys, navigating inside the frame, firing `load` at the element; `postMessage` between parent and frame with `MessageEvent` `data`/`origin`/`source` and the `targetOrigin` check; `window.parent`/`top` in a frame, `window.name` (the `<iframe name>`), sibling frames by name (`parent.frames[name]`) with messages routed through the parent; other windows' members as Chrome allows them: a same-origin window (an `<iframe>` without `src`, `about:blank`, `srcdoc` or same-origin; `parent` when the embedding page's origin matches) offers the standard built-ins (`JSON`, `String`, `Object`, typed arrays, timers, `URL`, …), and a cross-origin one throws `SecurityError` outside the allow-list (`postMessage`, `closed`, `length`, `self`, `frames`, `then` reads `undefined`) | M | 🟡 a same-origin window's built-ins are this page's own (`frame.JSON === JSON`, false in Chrome) and its `document` is not reachable; setting another window's `location` is ignored; no `srcdoc`, `about:blank` documents, sandbox, frames under scroll containers/transforms or overlapped by later parent content, nesting deeper than 3; POST in a frame loads as GET | T `iframes_paint_click_and_message`, `sibling_frames_find_each_other_by_name`, `same_origin_windows_share_built_ins_and_cross_origin_ones_throw`, `loaded_frames_and_mail_wake_the_page_as_the_shell_polls_it` (a finished frame load and mail from a worker or another frame are handled at once, not at the next timer or user input: `set_script_waker` wakes the window's event loop); D Google's reCAPTCHA checkbox renders on its "unusual traffic" page, `target_origin_is_compared_by_origin` (a `targetOrigin` is a URL compared by origin, HTML §9.4.3), `hidden_frames_still_load` (an `<iframe>` that is not rendered still loads, at its `width`/`height` attributes or 300×150, as in Chrome) |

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
| FR-PAINT-13 | Background layers (CSS Backgrounds 3 §3): `background-image` lists, `background-clip`/`-origin` per layer and in the layered `background` shorthand; `linear-gradient`, `radial-gradient` and their `repeating-` forms (CSS Images 3 §3: angles, `to` sides and "magic" corners, sizes and `at` positions, stop fix-up), painted bottom layer first into the clip box (rounded with `border-radius`); `background-color` is clipped like the bottom layer | S | 🟡 `url()` images, `conic-gradient`, `background-size`/`-position`/`-repeat` not yet (a gradient covers its origin box and its edge colours extend over the rest of the clip box) | T `background::tests::*` (css, paint); D baidu.com search box border and button |

### 3.7a Form controls (`chrominos-layout::control`, `chrominos-paint::control`)

| ID | Requirement | Pri | Status | Verification |
|---|---|---|---|---|
| FR-FORM-1 | Boxes for `<input>` (text-like types, `password`, `submit`/`reset`/`button`, `checkbox`, `radio`; `hidden` has none), `<button>`, `<textarea>` and drop-down `<select>`, with generated content: value, placeholder (styled by `::placeholder`), button label, selected option | M | ✅ (no `file`, `range`, `color`, date pickers or list-box selects: other types render as text fields) | T `form_controls_size_like_chrome`; C `080` |
| FR-FORM-2 | Chrome's intrinsic sizes: text fields `ceil(size × avg + (max − avg))` with Blink's macOS average/max character widths and its untrusted-font list; textareas `cols × avg` plus 16 px scrollbar allowance and `rows` lines; selects sized to the widest option plus 16 px arrow area; 13 px checkboxes and radios on the baseline with their border box; controls shrink to fit when block-level; text centred vertically in tall fields and buttons; scroll containers' inline-block baseline at the bottom margin edge | M | ✅ | T `form_controls_size_like_chrome` (0.05 px of Chrome); C `080`, `081` |
| FR-FORM-3 | The native look (Chrome light scheme, macOS): field frames, buttons, checkboxes with tick, radio buttons, select chevron, textarea resize grip, disabled colours; dropped for CSS painting when the author styles the background or border | M | ✅ | T `form_controls_paint_their_native_look`; C `080` (0.41%), `081` (0.75%) |
| FR-FORM-4 | Interaction without script: click to focus a text field or textarea (caret under the pointer), typing, Backspace/Delete, arrows, Home/End, `maxlength`; caret painted and the field's text scrolled to keep it visible; checkboxes toggle and radio groups are exclusive; Enter (implicit submission with the default button) or a submit button submits the form with the HTML form data set as `application/x-www-form-urlencoded` (GET into the query, POST as the body; history keeps only the URL), honouring `formaction`/`formmethod` | M | 🟡 (no selection, clipboard, IME composition, caret blink, focus ring, opening selects, multipart encoding, resubmission prompts or `reset`); with script, see FR-JS-9 | T `typing_and_submitting_a_get_form`, `checkboxes_radios_caret_and_blur`; D google.com search, html.duckduckgo.com search (POST) |
| FR-FORM-5 | Hit testing follows paint order (CSS 2 Appendix E within each parent: negative `z-index`, in-flow, floats, positioned, positive `z-index`) and skips boxes with `pointer-events: none` (CSS UI 4 §6.2, inherited; SVG values act as `auto`) or `visibility: hidden`, whose descendants can still be hit | M | 🟡 stacking contexts across parents and transforms are not considered | T `clicks_pass_through_pointer_events_none_and_respect_z_index` |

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
| FR-UI-13 | Follow `<meta http-equiv=refresh>` after its delay (HTML §4.2.5.3 parsing), replacing the current history entry; ignored once the tab has navigated elsewhere | S | ✅ | T `meta_refresh_is_parsed_like_chrome`, `meta_refresh_replaces_the_entry_unless_superseded`; D google.com search → "Turn on JavaScript" page, as Chrome with JS disabled |
| FR-UI-14 | After redirects the history entry and omnibox show the page's final URL | S | ✅ | T `redirects_update_the_history_entry` |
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

JavaScript runs in `chrominos-js` on QuickJS behind an engine-agnostic
boundary (ADR-0010).

| ID | Requirement | Pri | Status | Verification |
|---|---|---|---|---|
| FR-JS-1 | Execute a document's classic scripts (inline and external `src`) in document order before style and layout. External scripts are fetched concurrently. Module scripts are skipped and `nomodule` fallbacks run | M | 🟡 deferred semantics: all scripts run after parsing, `async` behaves like `defer` | T `scripts_mutate_the_dom_in_order`, `non_classic_scripts_are_skipped`; C `090-js-dom` 0.00% |
| FR-JS-2 | DOM binding: `getElementById`, `querySelector(All)`, `getElementsBy*`, `create*`, `appendChild`/`insertBefore`/`removeChild`/`replaceChild`, `append`/`prepend`/`before`/`after`/`remove`, attributes, `className`/`classList`, `style` (writes the `style` attribute), `dataset`, `textContent`, `innerHTML`/`outerHTML`/`insertAdjacentHTML`, `cloneNode`, `matches`/`closest`, `document.head/body/documentElement/currentScript/title/cookie/write` | M | 🟡 no namespaces, attribute nodes or live collections | T `host::tests::*`, `scripts_mutate_the_dom_in_order`, `inserted_scripts_and_inner_html`; C `090-js-dom` |
| FR-JS-3 | Events: `addEventListener` and `on<event>` handlers on nodes, document and window, bubbling (no capture phase), `DOMContentLoaded`, `load`, `readystatechange`, script `load`/`error`, `CustomEvent`; user input as trusted `UIEvent`/`MouseEvent`/`PointerEvent`/`KeyboardEvent` (with legacy `keyCode`)/`InputEvent`/`FocusEvent` (FR-JS-9); `load`/`error` on `<link rel=stylesheet>` (HTML §4.2.4.5) when script inserts one or changes its `href` (fetched no-cors through the HTTP cache, which the style pass then reads; an error status fails), and for the parser's links before the window's `load` | M | 🟡 no capture phase | T `events_and_timers_run_on_virtual_time`, `platform_objects_pages_feature_detect`, `stylesheet_links_fire_load_and_error`; D Baidu security verification page (its captcha waits for its stylesheets' `load`) |
| FR-JS-4 | Timers on virtual time: `setTimeout`/`setInterval`/`requestAnimationFrame`/`requestIdleCallback` run in due order up to 3000 virtual ms after `load` (Chrome's `--virtual-time-budget`), with HTML's nesting clamp. Promise jobs and `queueMicrotask` run after each task | M | ✅ | T `events_and_timers_run_on_virtual_time`; C `090-js-dom` |
| FR-JS-5 | Scripts can read layout (`getBoundingClientRect`, `getComputedStyle`, `offset*`) and load images (`Image` load events) | S | 🟡 image loading is done (FR-CANVAS-1); geometry reads return zeros; `getComputedStyle` reads inline style only | T `canvas_matches_chrome`; C `095-canvas` |
| FR-JS-6 | Window environment: `window`/`self`/`globalThis`, `navigator` (Chrominos UA), `location`, `document.location`, `innerWidth`/`innerHeight`, `screen`, `history` (`pushState`/`replaceState` change the document URL and `location`, `back`/`go` fire `popstate`; `location.hash` changes fire `hashchange`), `getSelection`/`createRange` (boundary points only, no geometry), text-control `selectionStart`/`setSelectionRange`, `console` to stderr (`[js]`), `performance.now` (virtual), `matchMedia` (never matches), `CSS.escape`, `structuredClone`, `document.fonts` | M | 🟡 | T `window_environment`, `platform_objects_pages_feature_detect` |
| FR-JS-7 | Script errors and runaway scripts never break the page: uncaught errors are logged and execution continues; so are promises still rejected without a handler when the microtask queue empties (HTML §8.1.7.3, Chrome's "Uncaught (in promise)"; the `unhandledrejection` event is not dispatched yet). Execution-time limits apply per script (2 s) and per page (10 s of evaluation, events and timers). Waiting for the network inside a script (a synchronous XHR, a response delivered during the load) counts against neither: it moves the running code's deadline back, plus 512 MB heap and 4 MB stack caps. Scripts run on their own thread with a 16 MB stack, so deep recursion is a `RangeError` whatever thread the caller is on. Platform APIs keep the native `Promise` and `queueMicrotask` even when a page replaces them (core-js) | M | ✅ | T `network_waits_do_not_count_against_the_script_limit`, `errors_are_contained`, `hostile_scripts_are_bounded`, `runaway_scripts_are_interrupted`, `deep_recursion_is_an_error_not_a_crash`, `microtasks_survive_a_promise_polyfill`, `promise_jobs_run`, `rejections_handled_later_in_the_checkpoint_are_not_reported` |
| FR-JS-8 | Network from script: `XMLHttpRequest` (async and sync, readyState events, `responseType` text/json/arraybuffer, timeout, abort), `fetch` with `Headers`/`Request`/`Response`, `AbortController`/`AbortSignal` (`abort`, `timeout`, `any`). Requests run in parallel on host threads; forbidden request headers are dropped; cross-origin responses without a matching `Access-Control-Allow-Origin` are network errors (Fetch §4.9, no preflight or cookies). Also `URL`/`URLSearchParams`, UTF-8 `TextEncoder`/`TextDecoder`, `DOMException`, legacy `RegExp.$1`… statics, `<a>`/`<area>` URL parts (`protocol`, `host`, `pathname`…), Web Storage (`localStorage`/`sessionStorage`, in memory per page), Navigation Timing (`performance.timing`, `navigation` entry, marks and measures), Chrome's `navigator.plugins`/`mimeTypes`/`userAgentData`, `PromiseRejectionEvent` (not yet dispatched) | M | 🟡 no preflight, Blob/FormData bodies or streaming (cookies: FR-NET-12) | T `fetch_and_xhr_over_http`, `cross_origin_without_cors_is_a_network_error`, `abort_controller_cancels_fetch_and_xhr`, `url_and_search_params`, `legacy_regexp_statics`, `web_storage_and_navigator_plugins`, `navigation_timing`, `anchor_url_parts`, `net::tests::*` |
| FR-JS-9 | A page's scripts stay live after load (`chrominos_js::ScriptSession`, its own thread; the document is lent to it for each task): clicks and editing keys reach its listeners first as trusted events (`pointerdown`, `mousedown`, focus/blur, `pointerup`, `mouseup`, `click`; `keydown`/`keypress`, then `input` after the edit, `keyup`), and `preventDefault()` cancels the default action (focusing, typing, submitting, following a link). What script asks for is carried out: `location` changes and `window.open()` navigate (single-tab; during the load, by replacing the history entry, as HTML does for a document not yet completely loaded), `form.submit()`/`requestSubmit()` submit, `el.focus()`/`blur()` move the caret, `history.pushState()` updates the address bar. After load, timers run on the wall clock and responses are delivered when they arrive (never waited for inside an input); the shell polls each page when it next has work (`Page::script_wake`). Each input gets 5 s per listener | M | 🟡 no `submit` event for user submissions, no `change`, `dblclick`, hover or wheel events; script-set values are not mirrored into the caret position | T `listeners_stay_live_for_user_input`, `script_focus_and_form_submission_reach_the_embedder`, `input_does_not_wait_for_the_network`; D baidu.com: type, Enter or 百度一下 → results (~20–50 ms per key) |
| FR-JS-10 | DOM and messaging APIs sites build on: `MutationObserver` (DOM §4.3: `childList`, `attributes` with `attributeFilter`/`attributeOldValue`, `characterData` with old values, `subtree`; records delivered in a microtask; `takeRecords`, `disconnect`) for changes made through the DOM API, and `MessageChannel`/`MessagePort` (HTML §9.5), with ports transferable to frames, the parent and workers (ADR-0011); structured clone (HTML §2.7: typed arrays, `ArrayBuffer`, `Map`/`Set`, `Date`, `RegExp`, `Blob`, errors, shared and cyclic references); `Blob`/`File`/`FileReader` and `blob:` URLs (`URL.createObjectURL`); `atob`/`btoa`; Web Crypto's `crypto.getRandomValues()` (OS random source, integer arrays, 65536-byte limit) and `crypto.randomUUID()` | M | 🟡 parser-inserted nodes and changes from `style`/`classList` reach observers only through `setAttribute` (both do); transferred `ArrayBuffer`s are copied, not detached; `fetch()` of `blob:` URLs is not supported | T `mutation_observers_get_records_in_a_microtask`, `message_channels_deliver_between_ports`, `crypto_random_values_and_uuids`, `structured_clone_keeps_types_and_shared_references`, `mail::tests::channel_mail_waits_for_an_end_in_transit`, `ports_travel_from_page_to_frame_to_worker` |
| FR-JS-11 | Dedicated workers (HTML §10.2): `new Worker(url, {name})` for same-origin, `blob:` and `data:` script URLs (cross-origin throws `SecurityError`). Each worker runs in its own script context on its own thread, with a `DedicatedWorkerGlobalScope`: `self`, `name`, `location`, `postMessage`, `onmessage`, `close()`, `importScripts()`, timers, `fetch`/XHR, `crypto`, ports, and no `window`/`document`/DOM. `worker.postMessage()`/`terminate()`/`onmessage`, and `error` when the script fails to load. A worker started by a frame belongs to that frame (ADR-0011). During a page load, virtual time waits while a worker is booting or has messages to handle (as for a request in flight, within the same 5 s cap) and the worker runs meanwhile, so a page's timeout for a worker's answer cannot expire before the worker could reply | M | 🟡 no module workers (`type: 'module'` runs as classic), nested workers untested, no `error` events for uncaught exceptions inside a worker (they are logged), no `SharedWorker`/service workers | T `workers_exchange_messages_and_ports`, `worker_load_failures_fire_error_and_terminate_stops_it`, `ports_travel_from_page_to_frame_to_worker`, `worker_answers_beat_load_timeouts` |
| FR-JS-12 | ECMA-402 `Intl` with English (CLDR `en`/`en-US`) data as Chrome ships it: `Collator`, `DateTimeFormat` (styles, components, `hourCycle`, day periods, every `timeZoneName` style, `formatRange`), `DisplayNames`, `ListFormat`, `Locale`, `NumberFormat` (decimal/percent/currency/unit, compact/scientific/engineering, all rounding modes and priorities, grouping, sign display, `formatRange`), `PluralRules`, `RelativeTimeFormat`, `Segmenter` (grapheme/word/sentence), `getCanonicalLocales`, `supportedValuesOf`; and `Number`/`BigInt.prototype.toLocaleString`, `String.prototype.localeCompare`, `Date.prototype.toLocale{,Date,Time}String` on top of them. Other locales fall back to `en-US` and `supportedLocalesOf` reports only English. Time zones come from the system tz database (ICU's legacy ids, e.g. `Asia/Calcutta`); `ScriptOptions::time_zone` overrides the default zone. Loaded on first use (ADR-0012) | M | 🟡 English only; the collator is a simplified UCA (no full DUCET); `formatRangeToParts` returns one shared part; metazone names for ~70 common zones (others use GMT offsets); zones whose rules changed recently follow the system tzdb, which may differ from Chrome's bundled one | T `intl_matches_chrome` (595 cases recorded from Chrome by `scripts/js-oracle.py intl`), `intl_loads_on_first_use_and_keeps_page_overrides` |
| FR-JS-13 | Window members (values as Chrome reports them in a tab): `isSecureContext` (https, wss, file, loopback hosts), `origin` (`"null"` for opaque and `file:` origins; `location.origin` is `"file://"` there), `crossOriginIsolated`/`originAgentCluster` false, `closed`, `opener`, `length` (child frames), `status`, the six `BarProp`s, `screenLeft`/`screenTop`, no-op `moveTo`/`moveBy`/`resizeTo`/`resizeBy`/`captureEvents`/`releaseEvents`/`stop`/`find`/`close`, `clientInformation`, `webkitURL`, `webkitRequestAnimationFrame`, `visualViewport`, `external`, `constructor` (`Window`, with `window instanceof Window`), and the remaining `on*` handler slots. `reportError()` and every exception in a listener, timer, microtask or observer callback fire a cancelable `ErrorEvent` at the global first (`window.onerror` gets `(message, source, lineno, colno, error)` and cancels by returning true); a cancelled error is not logged. `window.event` is the event being dispatched. `scheduler.postTask` (priorities, `delay`, `signal`) and `scheduler.yield()` run in Chrome's order relative to timers | M | 🟡 exceptions thrown by a script's top level still only log (they do not fire `error` events yet); `isSecureContext` ignores the embedding frames; `visualViewport` is the layout viewport (no pinch zoom) | T `scheduler_report_error_and_window_event_behave_as_in_chrome` |
| FR-CANVAS-1 | Canvas 2D (HTML §4.12.5): `<canvas>` as a replaced element sized by its `width`/`height` attributes (300×150 by default), reset when they change; `getContext('2d')` (one context per canvas; other types give `null`) with the full `CanvasRenderingContext2D` state, transforms, paths (arcs, ellipses, `arcTo`, `roundRect`), `Path2D` with SVG path data, fill rules, clipping, `isPointInPath`/`isPointInStroke`, colours serialised as Chrome does, linear/radial/conic gradients, patterns (with `setTransform`), shadows, `globalAlpha`, all 26 composite operations, line caps/joins/dashes, `fillText`/`strokeText`/`measureText` with CSS `font` shorthand, `drawImage` (images, canvases, `ImageBitmap`) with smoothing on or off, `getImageData`/`putImageData`/`ImageData`, origin-clean tainting (`SecurityError`), `toDataURL`/`toBlob` (PNG, JPEG, WebP); `DOMMatrix`/`DOMPoint` (2-D), `createImageBitmap`; in workers `ImageData`, `Path2D`, `DOMMatrix` and `createImageBitmap` only. `<img>` loads for script: `load`/`error` events, `complete`, `naturalWidth`/`naturalHeight`, `decode()`, CORS via `crossOrigin` | M | 🟡 no `filter`, `letterSpacing`/`wordSpacing` are stored but not applied, no WebGL, `OffscreenCanvas` or video frames; a percentage `font` size resolves against 10px (Chrome gives a smaller size for detached canvases); images inserted by script after load are still not painted by the engine | T `canvas_matches_chrome` (220 cases from Chrome), `workers_have_canvas_geometry_and_image_data_but_no_context`; C `095-canvas` |
| FR-CSSOM-1 | CSSOM for scripts (CSSOM §6): `link.sheet` (once the sheet has loaded; a `data:` sheet at insertion) and `style.sheet` (a new sheet object when the text changes), live `document.styleSheets`, `CSSStyleSheet` (`href`, `ownerNode`, `media`, `title`, `disabled`, `cssRules`/`rules`, `insertRule`/`deleteRule`/`addRule`/`removeRule`; `SecurityError` for another origin's rules), live `CSSRuleList`, style/media/supports/import/font-face/page/keyframes rules with `cssText`, `selectorText`, `style` (by property name too) and nested `cssRules`; element `style` objects are `CSSStyleDeclaration`s | S | 🟡 rules are listed from the source text, not the parsed cascade: `insertRule`/`deleteRule` and `disabled` do not restyle, and values are not canonicalised (Chrome serialises `#fff` as `rgb(255, 255, 255)`) | T `cssom_matches_chrome` (67 cases from Chrome), `media_events_autoplay_policy_and_link_sheets_follow_chrome` |
| FR-MEDIA-1 | `<video>`/`<audio>` for an engine without media decoding (HTML §4.8.11): `HTMLMediaElement` with its constants, attributes and reflections, `Audio`, `MediaError`, `TimeRanges`; the load algorithm runs (`loadstart`, then `error` with `MEDIA_ERR_SRC_NOT_SUPPORTED`, `networkState` as Chrome reports it); `play()` follows the autoplay policy (unmuted playback needs a user click or key press, else `NotAllowedError`), otherwise sets `paused` false and rejects with `NotSupportedError` once the source fails; `canPlayType` answers `""` | S | 🟡 no decoding or rendering of frames (posters are not painted either); `canPlayType` differs from Chrome (`"maybe"` for MP4) by design; media elements from the parser do not run the load algorithm until script touches them | T `media_matches_chrome` (53 cases from Chrome), `media_events_autoplay_policy_and_link_sheets_follow_chrome` |

## 4. Non-functional requirements

| ID | Requirement | Pri | Status | Verification |
|---|---|---|---|---|
| NFR-COMPAT-1 | Every page in `tests/pages` stays within its mismatch budget against the installed Chrome | M | ✅ 28/28 | C `chrominos-compare --check` |
| NFR-COMPAT-2 | Line-height `normal` equals Chrome's for the generic families at 9–40 px | M | ✅ | Metrics probe (TESTING.md §5) |
| NFR-PERF-1 | Render a typical article (`020-document`) from parsing through raster in under 50 ms (release build) | S | ✅ about 10 ms | D `chrominos render --timings` |
| NFR-PERF-3 | Fetch a page's stylesheets and images concurrently with each other (not one after another) | S | ✅ DuckDuckGo results ~16 s → ~10 s on a slow link, 3.6 s with warm connections | D |
| NFR-PERF-4 | A preload scanner starts fetching the parsed document's stylesheets (with their `@import`s and web fonts), scripts, images and `<link rel=preload>`s before scripts run | S | ✅ | D `CHROMINOS_NET_LOG=1` (`GET(preload)`) |
| NFR-PERF-5 | Progressive rendering: a page with scripts shows a first paint (pre-script DOM with its stylesheets, before images and web fonts) while its scripts run, then the finished page. What the user does on the preview carries over to the finished page: typed values, checkboxes and radios, the focused field and its caret, the scroll position; each control is found again by `id`, else by name, ancestry and position, and the page's scripts get `focus` and `input` events for them | S | ✅ baidu first paint ~36 s → ~6 s, google ~5 s, on a high-latency link | T `progressive_load_previews_the_pre_script_document`, `typing_into_the_preview_carries_over_to_the_finished_page`, D `chrominos render --timings` |
| NFR-PERF-6 | In the window, a page is shown and usable at its `load` event (timers then run on the wall clock in the live session, as in Chrome), not after the 3000 ms virtual-time budget `render` and the comparisons use. During the load, virtual time pauses for the network only while some request is younger than 2 s (5 s in total): telemetry and ad requests no longer hold the load, and their responses arrive while the page is shown. A pending response never blocks a task; scripts inserted after load are fetched in the background and run when they arrive; stylesheets added after load are applied without blocking | S | ✅ google.com shown and interactive 18–27 s → 13–14 s (Chrome's own `load` on this ~100 KB/s link: 7 s cold, 3–4 s warm; the rest is Google's module chain of ~1 MB) | T `scripts_inserted_after_load_do_not_block`, `styles_inserted_by_script_after_load_apply`, `network_waits_do_not_count_against_the_script_limit`; D `probe` of `Page::load_progressive` with `set_interactive_loads` |
| NFR-PERF-2 | The UI thread never blocks on the network | M | ✅ | I `app.rs` loader threads |
| NFR-SAFE-1 | No `unsafe` code in Chrominos crates | M | ✅ (the QuickJS C engine sits behind `rquickjs`, ADR-0010) | I `unsafe_code = "forbid"` workspace lint |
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

Ordered by what real sites (baidu.com, google.com) need first:

1. ~~`calc()` and custom properties~~ (FR-CSS-9, FR-CSS-11): done 2026-12-05; google.com 9.8% → 1.8%, baidu.com 5.3% → 3.5% mismatch.
2. **Web fonts: WOFF2** (FR-CSS-12): Google serves only WOFF2; needs Brotli and the `glyf`/`loca` transform. TTF/OTF/WOFF 1.0 done.
3. **CSS backgrounds: images, `srcset`, `object-fit`, SVG** (FR-LAYOUT-15). Gradients are done (FR-PAINT-13, 2026-12-05); inline SVG icons are the next visible gap on baidu.com (the search box's microphone and "+" buttons).
4. **`box-shadow`, dashed/dotted borders** (FR-PAINT-12).
5. **Grid** (FR-LAYOUT-12); the rest of **tables** (FR-LAYOUT-11: `rowspan`, column elements, fixed layout).
6. **JavaScript, milestone 2** (FR-JS-*). Milestone 1 is done (2026-12-05, ADR-0010: QuickJS via `rquickjs`). google.com and baidu.com run their scripts with these uncaught errors left, in priority order:
   1. ~~`XMLHttpRequest` / `fetch` / `AbortController` (FR-JS-8)~~ done 2026-12-05: google.com 2.26% → 0.61% (18 scripts run, the `xjs` loader completes).
   2. Layout reads (FR-JS-5): `getBoundingClientRect`, `offsetWidth`/`offsetHeight`, `getComputedStyle` from the cascade. These need style and layout on demand inside script, i.e. a re-entrant pipeline.
   3. ~~Baidu's module loader builds URLs ending in `undefined`~~ done 2026-12-05 (ESL reads `RegExp.$1`). Baidu now runs 56 scripts with no errors after `navigator.mimeTypes`, `Storage`, Navigation Timing, `<a>` URL parts and `PromiseRejectionEvent` (core-js forced its `Promise` polyfill without it). Left on baidu.com (4.6%): the chat-style search box Chrome shows is mounted elsewhere while ours stays in the hidden `virtual-form`; the footer needs percentage sticky insets (`#bottom_layer { position: sticky; top: 100% }`, FR-LAYOUT-9) and wraps to three lines instead of one.
   4. Parser-blocking scripts and `document.write` at the parser position, so `async` and `defer` are distinguished (FR-JS-1).
   5. Performance (NFR-PERF): preload scanner, HTTP cache, per-host limits and progressive first paint are done (NFR-PERF-4/5, FR-NET-9/10). What remains of a Baidu load (~35 s) is chained script waves (loaders that fetch modules that fetch modules, ~11–33 s) plus the network itself; a disk cache across runs (FR-NET-11) and window loads ending at `load` (NFR-PERF-6) are done 2026-12-06. Next: HTTP revalidation (304), HTTP/2 (one connection per origin instead of a TLS handshake per socket), and images inserted by script after load.
   6. ~~Form interaction through script events~~ done 2026-12-05 (FR-JS-9, FR-FORM-5): baidu.com's search box takes clicks and typing and Enter or 百度一下 open the results page; baidu.com 4.5% → 4.0%. Next: the placeholder suggestion Baidu writes into the box, and the `submit` event for user submissions.
   7. **Web API surface gaps** found by `scripts/api-diff.py` (2026-12-06; Chrome exposes 17 670 names in windows and workers, Chrominos 2 922). Real gaps (the name does not resolve on the live object), in order of how many sites they break:
      1. ~~`Intl` is absent~~ done 2026-12-06 (FR-JS-12, English data, 595 cases match Chrome).
      2. Web Crypto: `crypto.subtle` (`digest`, HMAC, AES-GCM, ECDSA/RSA verify), `Crypto`/`SubtleCrypto`/`CryptoKey`. (The small window globals listed with it, `isSecureContext`, `origin`, `crossOriginIsolated`, `reportError` and 30 more, are done 2026-12-06, FR-JS-13; 35 lowercase window globals remain missing, mostly device and platform APIs: `indexedDB`, `customElements`, `caches`, `speechSynthesis`, `trustedTypes`, `navigation`, file pickers.)
      3. DOM: interface objects (`NodeList`, `HTMLCollection`, `Location`, `History`, `Navigator`, `CSSStyleDeclaration`, `ShadowRoot`, 50 `HTML*Element` interfaces), `DOMParser`, `XMLSerializer`, `TreeWalker`/`NodeIterator`/`NodeFilter`, `DOMRect`, `document.importNode`/`adoptNode`/`elementFromPoint`/`getElementsByName`/`forms`/`images`/`links`/`doctype`/`implementation`, `Element.attachShadow`/`scrollIntoView`/`checkVisibility`/`tabIndex`/`offsetParent`/ARIA reflection, `Event.composedPath`/`eventPhase`.
      4. Event classes: `ProgressEvent`, `PopStateEvent`, `HashChangeEvent`, `StorageEvent`, `SubmitEvent`, `WheelEvent`, `TouchEvent`, `DragEvent`, `ClipboardEvent`, `CompositionEvent`, `TransitionEvent`, `AnimationEvent`.
      5. Observers and streams: `ResizeObserver`, `IntersectionObserver`, `PerformanceObserver`, `ReadableStream` and the rest of WHATWG Streams, `TextDecoderStream`, `CompressionStream`; `FormData`; `BroadcastChannel`; `customElements`; `indexedDB`.
      6. ~~Canvas 2D is absent~~ done 2026-12-06 (FR-CANVAS-1, ADR-0013; 220 API cases match Chrome, `095-canvas` 0.37%), with `<img>` load events for script. Baidu's security verification (a slider captcha drawn on a canvas) stopped at "Loading" without it. Also done 2026-12-06 for Baidu's results page: CSSOM (`link.sheet`, which Baidu's CSS loader polls; it timed out with "load css timeout" without it), FR-CSSOM-1, and `HTMLMediaElement` (`video.load()` was "not a function"), FR-MEDIA-1.
      7. Network and media: `WebSocket`, `EventSource`, `OffscreenCanvas`, WebGL; `navigator.permissions`/`storage`/`clipboard`/`mediaDevices`/`locks`/`serviceWorker`.
7. **HTML parser completeness** (FR-HTML-7..9), validated against html5lib-tests.
8. `vertical-align` on text, bidi, filters, blend modes, 3-D transforms (FR-PAINT-12).
