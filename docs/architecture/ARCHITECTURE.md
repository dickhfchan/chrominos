# Chrominos — Architecture

This document describes the system's structure in the
[arc42](https://arc42.org) style (sections condensed). Requirements are
in [SRS.md](../requirements/SRS.md) and decisions in [`docs/adr/`](../adr/).

## 1. Goals and constraints

| Quality goal | Means |
|---|---|
| **Measurable Chrome compatibility** | Chrome is the test oracle ([ADR-0005](../adr/0005-chrome-as-test-oracle.md)). Each stage reproduces Blink's algorithms, *including their integer rounding* |
| **Changeability** | Strict crate layering enforced by a test; one crate per pipeline stage; immutable stage outputs |
| **Safety** | `unsafe_code = "deny"` across the workspace, with six audited exceptions: `mark_html_dda`, which gives `document.all` its [[IsHTMLDDA]] slot (ADR-0020), and `chrominos-media`'s `videotoolbox` module, the platform H.264 and AV1 decoder (ADR-0021, ADR-0039), and `chrominos-gfx`'s `imageio` module, the platform AVIF/HEIC decoder (ADR-0028), and `chrominos-js`'s `bytecode` module, the cache of compiled scripts (ADR-0029), and its `v8` module's two calls the V8 crate has no safe wrapper for (ADR-0030), and `chrominos-shell`'s `present` module, which shows frames through IOSurface on macOS (ADR-0032); pure-Rust dependencies for text and raster |
| **Testability** | Every stage is a pure function of its inputs; the UI is a windowing-free model |

Constraints: Rust 2024 edition, stable toolchain ≥ 1.88; the reference platform is macOS
with Google Chrome installed. The engine crates also build on Linux and Windows.

## 2. Context

```
            ┌──────────── user ────────────┐
            │ keyboard / mouse / trackpad  │
            ▼                              │ pixels
     ┌─────────────┐  file/data/http(s)  ┌─┴──────────┐
     │  chrominos  │ ──────────────────▶ │  network,  │
     │   (shell)   │ ◀────────────────── │ filesystem │
     └─────┬───────┘                     └────────────┘
           │ system fonts (CoreText/fontconfig dirs via fontdb)
           ▼
     ┌─────────────┐   headless --screenshot   ┌──────────────┐
     │  chrominos- │ ────────────────────────▶ │ Google Chrome│ (oracle)
     │   compare   │ ◀──────────────────────── │              │
     └─────────────┘           PNG             └──────────────┘
```

## 3. Building blocks and layering rules

```
layer 6   chrominos-shell ─────────────┐        chrominos-compare
              │ (winit, softbuffer)    │              │
layer 5       │                 chrominos-devtools    │
              │                        │              │
layer 4       └──────────▶ chrominos-engine ◀─────────┘
                               │  Page: load → parse → style → layout → paint → raster
layer 3                    chrominos-paint                    chrominos-js (v8, tiny-skia, ring, aes)
                       ┌───────┴──────────────┐                 (dom, html, css, style, net, text, media, webgl)
layer 2           chrominos-layout       chrominos-ui     chrominos-media (mp4, symphonia, cpal; VideoToolbox on macOS), chrominos-webgl (wgpu), chrominos-webgpu (wgpu)
                ┌──────┴─────┐                │                 (gfx, net)
layer 1   chrominos-style  chrominos-html  chrominos-gfx (tiny-skia)
            │       │          │                │
layer 0   chrominos-css  chrominos-dom   chrominos-text (fontdb, rustybuzz)   chrominos-net (reqwest, url)
```

**Rules** (enforced by `crates/chrominos-engine/tests/layering.rs`):

1. A crate depends only on crates in a **strictly lower** layer. Dev-dependencies are exempt.
2. Only `chrominos-shell` may depend on a windowing toolkit.
3. Only `chrominos-net` performs I/O for page loading; only `chrominos-text::platform` contains OS-specific font policy, and only `chrominos-media::videotoolbox` calls a platform decoder ([ADR-0021](../adr/0021-video-decoding-with-videotoolbox.md)).
4. A stage's output type is immutable once produced (`Document` after parsing, `StyleMap`, `LayoutResult`, `DisplayList`). Re-running a stage rebuilds its output rather than mutating it ([ADR-0003](../adr/0003-typed-values-and-immutable-stage-outputs.md)).
5. Cross-crate abstractions follow dependency inversion: for example `chrominos-css` defines the `selectors::Element` trait, and `chrominos-style` implements it over the DOM, so the CSS crate never depends on the DOM.

| Crate | Responsibility | Blink/Chromium counterpart |
|---|---|---|
| `chrominos-dom` | Arena DOM tree, traversal, `debug_tree` ([ADR-0001](../adr/0001-arena-dom.md)); shadow roots, template contents, slot assignment and the flat tree ([ADR-0019](../adr/0019-custom-elements-and-shadow-dom.md)) | `core/dom` (`TreeScope`, `SlotAssignment`, `FlatTreeTraversal`) |
| `chrominos-html` | WHATWG tokenizer, entities, tree builder (with SVG foreign content, template contents and declarative shadow roots) | `core/html/parser`; an incremental parser that stops after each `</script>` and takes `document.write` input at its insertion point ([ADR-0067](../adr/0067-incremental-parsing-and-document-write.md)) |
| `chrominos-css` | CSS Syntax 3 tokenizer, rules, selectors, typed property values, media queries | `core/css/parser`, `core/css/properties` |
| `chrominos-style` | Cascade (rules indexed by id/class/type, as Blink's `RuleSet`; one rule scope per shadow tree with `:host` and `::slotted()` rules, over the flat tree), inheritance, computed values, UA sheet, `@container` conditions against the container sizes the engine passes in | `core/css/resolver` (`ScopedStyleResolver`), `html.css` |
| `chrominos-text` | Font database, family resolution, metrics, shaping, glyph outlines; web fonts (WOFF 1.0 here, WOFF 2.0 through the pure-Rust `wuff` crate), variable fonts instanced by weight | `platform/fonts` (+ HarfBuzz) |
| `chrominos-gfx` | Display list, rasteriser (effect layers bounded to what they draw and pooled; clip masks cached and built over the clip only), glyph cache, PNG I/O, image decoding (`Bitmap`, via the `image` crate) ([ADR-0002](../adr/0002-rustybuzz-and-tiny-skia.md)), SVG documents to bitmaps (`Bitmap::from_svg`, via `resvg`, [ADR-0018](../adr/0018-inline-svg-with-resvg.md)) | Skia + `cc/paint`, `platform/image-decoders` |
| `chrominos-gpu` | GPU rasterisation of display lists with wgpu ([ADR-0036](../adr/0036-gpu-rasterisation.md)): a walker that follows the list as the CPU canvas does (offsets, fixed and sticky content, clips, groups) and records device-space commands; a shape pipeline (analytic coverage of rectangles, rounded rectangles and rings), a path pipeline (edges in a storage buffer, 4×4 samples a pixel) and a textured-quad pipeline (glyph atlas from `chrominos_gfx::glyph_cache`, images, CPU patches, layers; destination-in for masks); groups rendered into pooled offscreen textures sized to what they draw; CPU patches kept across frames; a kept frame drawn again where damaged, read back or copied into a window's IOSurface wrapped as a Metal texture; page tiles (512 px, page coordinates) kept across frames with fixed and sticky content drawn over them (stage 2) | Skia's GPU backend (Ganesh) |
| `chrominos-layout` | Box tree, block formatting context, inline formatting context, flex and table layout (`table.rs`), fragments, hit testing; per-pass caches of flex item layouts and min-/max-content sizes, keyed by box address and cleared at each pass's start and end (NFR-PERF-9) | `core/layout` (LayoutNG) |
| `chrominos-paint` | Fragments → display list in CSS 2 Appendix E order (stacking contexts, `z-index`, float and inline phases); background layers (gradients, tiled `url()` images) and mask layers (`PushMask`/`PopMask`, composited by gfx through the mask's alpha); find-in-page marks under text (`TextMarks`, [ADR-0045](../adr/0045-find-in-page.md)); print economy painting (white backgrounds, darkened light text, [ADR-0049](../adr/0049-print.md)) | `core/paint` (`PaintLayerPainter`, `BoxPainter`) |
| `chrominos-net` | URL fix-up and resource loading: HTTP cache in memory with in-flight sharing (`cache`) and on disk across runs (`disk`), cookie jar (`cookies`), character encodings of fetched text (`encoding`), request scheduling with delayable images (`limiter`), recording and offline replay for debugging (`replay`), redirects followed one request at a time so each one's cookies are kept (`open_following`; `transport` sends one request over HTTP/2 or HTTP/1.1 and is the only asynchronous code, ADR-0023), script requests whose bodies are read as they arrive (`request_streaming`, ADR-0033), navigations that are downloads handed over at their headers and Chrome's file naming (`download`, ADR-0043), per-host priority limits (`limiter`), `preload`; a WebSocket client (`websocket`: Chrome's handshake, framing, `wss` over rustls, inflating `permessage-deflate`, Chrome's close timeouts; one blocking thread per connection, [ADR-0064](../adr/0064-websocket-and-eventsource.md)) | `//net` (`HttpCache`, socket pools), `components/url_formatter` |
| `chrominos-media` | Video and sound playback ([ADR-0021](../adr/0021-video-decoding-with-videotoolbox.md)): files, and streams appended by script (`mse`: Media Source Extensions, [ADR-0031](../adr/0031-media-source-extensions.md), with its own fragmented-MP4 parser and track buffers feeding the same decode and sound threads); `Media`, one document's players keyed by `<video>`/`<audio>` node (script's players pinned while the document lives), shared by the engine (opens players for the video elements it finds, paints their current frames at a `DisplayItem::Embed`) and the script host (state, play, pause, seek); each player fetches its MP4, demuxes the first H.264 track (`demux`, via the `mp4` crate, edit lists applied) and decodes on its own thread a few frames ahead of the playback clock (`videotoolbox`: the platform decoder, the crate's only `unsafe`; frames stay in its IOSurface-backed buffers, `Frame`, shown by the window as layers and made RGBA only for software drawing, [ADR-0034](../adr/0034-video-layers.md)); frames are shown only once every earlier-presented frame is decoded (B-frames arrive out of order), and the clock waits while decoding is behind; sound (`audio`: the AAC track via `mp4`, decoded by symphonia, resampled; `output`: the default device through cpal) is decoded on a second thread into a queue stamped with media time, which the device callback plays at the clock's time, resyncing past 30 ms of drift; the paint shown while a page's scripts still run gets an inert set (no decoders), and in loads that end in a screenshot `mediaOpen`/`mediaSeek` wait for the frame, time the script deadline leaves out as it does network waits | `media/` (`WebMediaPlayerImpl`, `VideoFrameCompositor`), VideoToolbox through `VTVideoDecodeAccelerator` |
| `chrominos-webgl` | WebGL 1 and 2 on wgpu ([ADR-0056](../adr/0056-webgl.md)): the GL state machine behind `Context::call` (`context`), draws, pipelines and clears (`draw`), textures, framebuffers, renderbuffers, samplers and readback (`tex`), format tables and pixel conversion (`formats`), a GLSL ES 1.00/3.00 to WGSL translator checked by naga (`glsl`), the process's device and GPU setup time (`gpu`) | `gpu/command_buffer`, ANGLE, `modules/webgl` |
| `chrominos-webgpu` | WebGPU on wgpu ([ADR-0057](../adr/0057-webgpu.md)): a page's adapters, devices and objects by id behind `Session::call`, descriptors as JSON; error scopes and uncaptured errors routed per WebGPU §22; passes and render bundles replayed from recorded commands; buffer mapping; canvas frames presented as premultiplied RGBA; WebGPU names for formats, features and limits, with adapter limits capped at Chrome's tier (`names`) | `third_party/dawn`, `modules/webgpu` |
| `chrominos-js` | Script execution: classic scripts and module scripts (the module map in each engine, linked through `ModuleHost`, which `modules.rs` implements with the document's import map, the base URL and fetches with Chrome's status and MIME checks; `import()` settled by `run_imports` as network tasks; module workers, [ADR-0068](../adr/0068-es-modules.md)), DOM bindings (one `__host` function plus `prelude.js`), events, virtual-time timers, behind the `ScriptEngine` trait (plus `__markHTMLDDA`, once, for `document.all`: [ADR-0020](../adr/0020-document-all-and-one-unsafe-call.md)); WHATWG Streams in the prelude, with `compression.rs` (gzip/zlib/raw deflate for Compression Streams); after load a live `ScriptSession` on its own thread receives user input and is polled for timers and responses ([ADR-0010](../adr/0010-javascript-engine.md)); dedicated workers (`worker.rs`, one session each, owned by the creating context) and a process-wide mail registry for worker messages and transferred `MessagePort`s (`mail.rs`, [ADR-0011](../adr/0011-cross-context-messaging.md)), which wakes the embedder's event loop when mail arrives (`set_mail_waker`, re-exported by the engine as `set_script_waker`); `Intl` in `intl.js`, loaded on first use by `intl-stub.js`, with time zones from `jiff` ([ADR-0012](../adr/0012-intl-in-javascript.md)); Canvas 2D: state and paths in `canvas.js` (loaded on first use), one host operation per draw into tiny-skia pixmaps in `canvas.rs`, handed to the engine as `Document.canvases` ([ADR-0013](../adr/0013-canvas-2d.md)), and the `<img>` images scripts load, decoded once and handed over as `Document.images` (FR-JS-15); CSSOM (sheets and rule lists read from source text) and media elements in `prelude.js` (with the embedder's `chrominos_media::Media` players, `mediaOpen`/`mediaStatus`/`mediaPlay`/`mediaPause`/`mediaSeek` host operations and a watcher that turns player state into media events; without, every source fails); geometry reads (CSSOM View) and `getComputedStyle` through a `LayoutProvider` the embedder supplies (`layout.rs`, [ADR-0016](../adr/0016-layout-for-scripts.md)); interfaces laid out as Web IDL places them and Web Crypto's byte operations in `crypto.rs` with `ring` and `aes` ([ADR-0014](../adr/0014-web-idl-layout-and-web-crypto.md)); `localStorage` per `http(s)` origin, shared in the process and kept in the window's profile (`storage.rs`, FR-JS-24); `chrominos.send` for the browser's own pages (`webui`, ADR-0042); `WebSocket` (a `chrominos_net::websocket` thread per socket, `websocket.rs`, its events polled as a streamed body is) and `EventSource` (a streamed `fetch()` parsed in the prelude) ([ADR-0064](../adr/0064-websocket-and-eventsource.md)); DOM collections (`NodeList`, `HTMLCollection` and the form ones: proxies over a member list recomputed only after a DOM change or a task boundary, one object per node and key; selects are proxies indexed like their options, and tables, fieldsets, datalists and maps hand out the same live collections, [ADR-0065](../adr/0065-dom-collections.md)); named access on the Window object, a V8 interceptor object (`__newNamedProperties` in `v8.rs`) in the `WindowProperties` slot of the global's prototype chain over one `named` host walk (V8 only, [ADR-0063](../adr/0063-named-access-on-window.md)); WebAssembly is V8's, with `compile`/`instantiate` and the streaming functions in the prelude and V8's foreground tasks pumped at each microtask checkpoint ([ADR-0055](../adr/0055-webassembly.md)); WebGL: the interfaces in `webgl.js` (loaded on first use), one `gl` host operation per call into a `chrominos_webgl::Context` per canvas (`canvas.rs`), presented into the canvas's pixmap at the end of each task, so pages, `drawImage` and `toDataURL` see it as a 2D canvas's ([ADR-0056](../adr/0056-webgl.md)); WebGPU: the interfaces in `webgpu.js` (loaded on first use by `navigator.gpu`, a `'webgpu'` context or a `GPU*` global), one `gpu` host operation per call into the page's `chrominos_webgpu::Session` (`canvas.rs`), frames presented into the canvas's pixmap after the task that drew them ([ADR-0057](../adr/0057-webgpu.md)); extensions (Manifest V3, unpacked): manifests, ids and match patterns read as Chrome reads them and the process-wide list of installed extensions (`extensions.rs`), and their run time in `extension_api.rs` with the script side in `extension.js` (contexts, messages, storage, background service workers on `WorkerHandle`, tabs as the embedder reports them, the action's badge, `scripting`; [ADR-0060](../adr/0060-extensions.md)); ports (`runtime.connect`, `tabs.connect`): a channel per port in `extension_api`, from the opener's end (a context, and the world there for a content script) to the receivers that took it, carried as `Mail::Extension` ([ADR-0066](../adr/0066-extension-ports-windows-and-worker-lifetime.md)); `chrome.windows` over the one window the embedder reports (`update_window`), its `create`/`update`/`remove` as `BrowserRequest`s like `chrome.tabs`'s; content scripts in isolated worlds, one realm per extension per document run through V8's `__realmRun`, with their sheets in `Document.injected_sheets` ([ADR-0061](../adr/0061-content-scripts.md)) | `bindings/core/v8`, `core/script`, V8; `extensions/` |
| `chrominos-engine` | `Page` facade that orchestrates the pipeline, stylesheet loading, viewport, links; `<iframe>` browsing contexts (`frames`: each a nested `Page` loaded on its own thread, painted into the frame's content box at a `DisplayItem::Embed` the painter leaves where the `<iframe>` paints (`Canvas::draw_scrolled_with` calls back there, under the clips and layers in effect), with input, navigation and `postMessage` routed by the parent); the mouse pointer (`pointer`: moves, presses and releases as they happen, routed into frames, a press keeping its document until the release; [ADR-0015](../adr/0015-pointer-input-as-separate-events.md)); layout for the page's scripts (`script_layout`: the `LayoutProvider` over inputs shared before each task; `computed_style`: resolved values serialised for `getComputedStyle`; [ADR-0016](../adr/0016-layout-for-scripts.md)); "Save page" (`save`: the post-script DOM with its stylesheets and cached resources, for offline debugging); preload scanner (`preload`); progressive loading (`Page::load_progressive` hands a pre-script preview to the shell); CSS `url()` images (`background-image`, `mask-image`) fetched when a laid-out box uses them, off the UI thread in the window, decoded (SVG rasterized above its intrinsic size) and handed to paint by URL; CSS animations (`animations`: `@keyframes` started and stopped after each style pass, keyframe values computed with `chrominos_style::keyframe_style`, `transform` and `opacity` interpolated each frame into the layout's fragments before repainting; [ADR-0038](../adr/0038-css-animations.md)); find in page over the laid-out text (`find`, ADR-0045); text selection over the same text, and a field's selection (`selection`, [ADR-0050](../adr/0050-text-selection-and-clipboard.md)) | `content/renderer`, `LocalFrameView`, `blink/core/animation` |
| `chrominos-ui` | Browser chrome model, layout and hit testing (`lib`), painting (`paint`), the app menu with its submenus and greyed-out commands (`menu`, [ADR-0040](../adr/0040-app-menu.md)), vector icons (`icons`), tab icons (page favicons, fetched by the shell), URL display (`url_display`), calibrated `metrics` and `theme`; the find bar (`find`, ADR-0045) the bookmark bubble (`bookmark`, [ADR-0046](../adr/0046-bookmarks.md)) and the bookmarks bar (`bookmark_bar`, [ADR-0047](../adr/0047-bookmarks-bar.md)); window-modal dialogs: "Bookmark all tabs" (`bookmark_all`, ADR-0046) and one-field prompts such as "Name this window" (`prompt`, [ADR-0051](../adr/0051-name-window.md)); the Task manager's table (`task_manager`, ADR-0052); QR codes (`qr`: an ISO/IEC 18004 encoder and Chrome's dot drawing) and the "Scan QR code" bubble (`qr_bubble`, [ADR-0054](../adr/0054-qr-code.md)); the page starts at `BrowserUi::content_top()`, below the bar while it is shown | `chrome/browser/ui/views`, `components/url_formatter` |
| `chrominos-devtools` | The Chrome DevTools Protocol server ([ADR-0041](../adr/0041-devtools-over-cdp.md)): Chrome's HTTP endpoints and WebSocket sessions (`ws`, `lib`), one session per client and tab that routes each domain to where it is served and follows navigations (`session`), the DOM domain's view of a document (`dom`), and a minimal client for the headless Chrome that runs the docked front-end (`client`; the shell's `dock` streams it into the pane and sends input back). Runtime and the console are served by an agent in the page's script context (`chrominos-js` prelude); DOM, CSS, Overlay and Page here, on the page's thread, through the browser's `Backend` | `content/browser/devtools`, `third_party/blink/renderer/core/inspector` |
| `chrominos-shell` | `chrominos` binary: window, input, threads (a page thread per tab, `renderer.rs`, [ADR-0037](../adr/0037-page-threads.md); with `CHROMINOS_GPU=1`, a compositor thread that draws and presents on the GPU), headless commands; the browser's own pages (`webui/`, `chrominos://settings`, `chrominos://help`, `chrominos://whats-new` and `chrominos://feedback` ([ADR-0053](../adr/0053-help-pages.md)), `chrominos://downloads`, `chrominos://history`, `chrominos://bookmarks` and the sections of `chrominos://settings`, [ADR-0042](../adr/0042-webui-pages.md)), served by `browser::internal_page`; the download manager (`downloads.rs`, [ADR-0043](../adr/0043-downloads.md)) browsing history (`history.rs`, [ADR-0044](../adr/0044-history.md)) bookmarks in Chrome's file format (`bookmarks.rs`, [ADR-0046](../adr/0046-bookmarks.md)), settings in Chrome's `Preferences` (`prefs.rs`) and the system's file dialogs (`dialogs.rs`, [ADR-0048](../adr/0048-settings.md)), printing (`print.rs`: print preview at `chrominos://print`, pagination, headers and footers, PDF; [ADR-0049](../adr/0049-print.md)), the Task manager window (`task_manager.rs`: per-process and per-page-thread sampling, End process; [ADR-0052](../adr/0052-task-manager.md); extensions in the window (`extensions.rs`, [ADR-0062](../adr/0062-extensions-in-the-browser.md)): the profile's installed extensions (Chrome's `Secure Preferences` entries), `chrominos://extensions`, the toolbar's buttons and puzzle menu (drawn by `chrominos-ui`), the action popup on a page thread of its own drawn into a bubble, and `chrome.tabs` and `chrome.windows` requests run on the main thread (the window's bounds, focus and state reported to `extension_api::update_window`) | `chrome/browser`, `BrowserView` |
| `chrominos-compare` | Chrome oracle harness and report | (Chromium's web tests / `run_web_tests.py`, pixel mode) |

## 4. Runtime view: the rendering pipeline

```
bytes ─net─▶ String ─html::parse_with_scripting─▶ Document ─js::run_scripts─▶ Document
   ─style::compute_styles─▶ StyleMap
   ─layout::build_box_tree─▶ LayoutBox tree ─layout_document─▶ LayoutResult (fragments)
   ─paint::paint_document─▶ DisplayList ─gfx::Canvas::draw_display_list─▶ pixels
```

In the window each tab's page lives on a page thread of its own
([ADR-0037](../adr/0037-page-threads.md), `renderer.rs`): it runs scripts
when due and the input the browser sends it, and publishes a `PageView`
(display list, embed snapshot, title, scroll regions) the browser draws
and reads from. Within that thread a script task does not hold the page
(SRS NFR-PERF-12):
`Page::poll_scripts` sends the document to the script thread and keeps a
copy, which is painted, scrolled and hit-tested until the task's document
and outcome come back; inputs that scripts see wait for the task under way
(`Page::settle_scripts`). Parsed stylesheets are `Arc`s shared by the page,
the script thread's layout provider and every restyle. Selector matching
skips selectors that name an ancestor tag, id or class the element's
ancestors do not have (`AncestorFilter`, NFR-PERF-11).

`Page::update_rendering` re-runs style → layout → paint after a viewport
change; parsing, loading and scripts happen once. Scripts run to completion
(including `load` and 3000 virtual ms of timers) before the first style
pass, the state Chrome's headless screenshot captures. Scripts read layout
through a provider the engine supplies (`script_layout`, SRS FR-JS-5,
[ADR-0016](../adr/0016-layout-for-scripts.md)): on the first geometry or computed-style read
after a change, the document the script thread holds is styled and laid
out there, with the viewport, scroll offsets, image sizes and web fonts the
page shares before each task. At the start of a task the host compares the
viewport size, its scroll and the scroll containers' positions with those
the page last saw and fires `resize` and `scroll` (SRS FR-JS-21); a change
makes a task due at once. With `@container` rules (SRS FR-CSS-19) style
depends on layout: `style_and_layout` restyles with the query containers'
content-box sizes from the previous layout and lays out again until the
sizes settle (at most three passes), starting from the sizes the last
render ended with, so an unchanged page takes one pass. Per-stage timings are in
`Page::timings()` (`chrominos render --timings`).

Style passes are incremental ([ADR-0026](../adr/0026-style-reuse-by-fingerprint.md), SRS
NFR-PERF-13): the page and the script thread's layout each keep a
`StyleCache`, and an element whose attributes, parent style, place among
its siblings and ancestors' selector-visible features are unchanged keeps
its style without matching. A layout made for a script outlives its task
until the document's version or the shared inputs' generation changes
(NFR-PERF-14). Layout reuses too ([ADR-0027](../adr/0027-layout-reuse-across-passes.md),
NFR-PERF-16): a `LayoutCache` beside each style cache keeps the fragments
of small, self-contained subtrees, and `layout_block` returns them moved
when the subtree's print and the constraints are the same. A document's
nodes are shared with its copies until changed (the window keeps a copy
to show while a script task has the document), and a script's lookups of
boxes go through a `FragmentIndex` per layout (NFR-PERF-17).

Images decode in `chrominos-gfx` (`Bitmap::decode`): the `image` crate,
and on macOS ImageIO for AVIF and HEIC
([ADR-0028](../adr/0028-avif-decoding-with-imageio.md)), for the page's
images and the ones scripts load alike.

With QuickJS, large external scripts run from a disk cache of their bytecode
([ADR-0029](../adr/0029-bytecode-cache.md), NFR-PERF-18), in `bytecode/`
beside the HTTP cache.

The engine behind `ScriptEngine` is V8 (`v8.rs`,
[ADR-0030](../adr/0030-v8-engine.md)); QuickJS (`quickjs.rs`) remains
selectable with `CHROMINOS_JS_ENGINE=quickjs` in builds with the
`quickjs` cargo feature, off by default
([ADR-0069](../adr/0069-quickjs-as-a-build-feature.md)). Both run the same
prelude. Window's named properties object is a V8 interceptor made in
`v8.rs` (ADR-0063).

What the user is doing lives in the document (`Interaction`: hover,
active, focus, target; SRS FR-CSS-26). `Page::interact` sets it from
pointer moves, presses and fragment navigation and restyles when a
stylesheet tests the state that changed; the script host sets the focus
when it moves.

### 4.1 Layout model

* **Box tree:** each element gets a box by its `display` value. Inline-level runs inside a block container that also has block children are wrapped in anonymous blocks. Block-in-inline is promoted (an approximation of Blink's continuation-free LayoutNG handling).
* **Block layout:** `layout_block` takes a containing block, the current cursor and an incoming `MarginStrut` (the positive and negative maxima of adjoining margins, as in LayoutNG's `NGMarginStrut`). BFC roots resolve the strut and stop collapsing through.
* **Inline layout:** text is collapsed per `white-space`, shaped per inline style run, and broken greedily at break opportunities. Line boxes use LayoutNG's half-leading split: the ascent side gets `floor(leading / 2)`. Inline boxes produce one fragment per line they span (`BoxKind::InlineBox{first,last}` controls which side gets borders and padding).
* **Floats** ([ADR-0008](../adr/0008-floats-and-out-of-flow-layout.md)): each BFC owns an `ExclusionSpace` (≈ `NGExclusionSpace`) shared by all blocks in it. Block-level floats wait until the next in-flow content fixes the collapsed-margin position (LayoutNG's "unpositioned floats"); floats inside inline content are placed while lines are broken, and each line is broken against the layout opportunity beside the floats at its position. BFC roots get their own space, are narrowed to fit beside floats, and grow to contain their floats.
* **Overflow and scrolling**: paint wraps the contents of every clipping box in `PushClip` (its padding box) and, for scroll containers, `PushOffset` (minus its scroll offset); layers painted from a stacking context's list carry the clip chain recorded while collecting them, filtered by containing-block rules. Scroll offsets live on the `Page` (≈ `PaintLayerScrollableArea`); scrolling only rebuilds the display list, not layout. Hit testing (`chrominos-engine`) walks stacking contexts as paint does, collecting each context's layers with the same clip chain and the same `chrominos_paint::is_layer` split, and testing them in reverse paint order; `scroll_at` walks the fragment tree with the same offsets.
* **Flexbox** (`flex.rs`, ≈ `FlexLayoutAlgorithm`): the box tree makes every in-flow child of a flex container an item (text runs become anonymous blocks; the cascade blockifies items). Items are laid out as independent formatting contexts through `layout_block` with width/height overrides: once to measure, then at their flexed and possibly stretched size. Reverse directions and `wrap-reverse` mirror the forward geometry.
* **Inline SVG** ([ADR-0018](../adr/0018-inline-svg-with-resvg.md)): an outer `<svg>` is a replaced box; after layout the engine (`svg.rs`) writes its subtree out as a standalone SVG document (content-box viewport, the cascade's `fill`/`stroke`/`stroke-width`/`color` in each element's `style`, referenced sprites copied into `<defs>`) and renders it with `Bitmap::from_svg` into the bitmap paint draws like an image; unchanged documents keep their bitmap.
* **Grid** (`grid.rs`, ≈ `GridLayoutAlgorithm`, [ADR-0017](../adr/0017-grid-layout.md)): items are gathered as for flex. The explicit grid expands `repeat()` (auto repetitions against the container's size) and adds the lines `grid-template-areas` implies; placement resolves lines and names against the container's template, then auto-places with a sparse or dense cursor, adding implicit tracks on either side. Columns are sized from the items' min/max-content contributions, rows from laying each item out at its column area's width; both run CSS Grid §11 (intrinsic contributions by span, maximise, `fr`, stretch `auto`). Items are then laid out at their final size in their areas and aligned. A grid container's intrinsic width is its columns sized under min- and max-content constraints.
* **Images**: the engine fetches every `<img src>` concurrently (scoped threads, one decode per distinct URL) before style. Layout sees only natural sizes (`ImageSizes`, so `chrominos-layout` does not depend on `chrominos-gfx`); paint maps the element to its decoded `Bitmap` and emits `DisplayItem::Image` into the fragment's `replaced_content` rect. Unscaled images are drawn with nearest sampling and scaled ones bilinearly.
* **Form controls**: `layout::control` turns `<input>`, `<button>`, `<select>` and `<textarea>` into ordinary boxes with generated content (an anonymous inner-editor block holding the value, placeholder or label, or a line break when empty, as in Blink) and Chrome's intrinsic sizes; checkboxes and radios are 13 px replaced boxes. The `FormControl` record travels on the box and its fragment to `paint::control`, which draws the native look unless the author styled the background or border (recorded by the cascade), in which case the CSS background and borders paint and only the select arrow or resize grip is added.
* **Form interaction**: `engine::forms` keeps the focused control and caret on the `Page` and stores edits in the DOM (`value`/`checked` attributes, textarea text), so every edit re-runs style, layout and paint and selectors such as `:checked` stay right. `Page::click` and `Page::edit` return a `PageAction` (repaint, or navigate to a submitted GET form's URL); the shell routes clicks and, while a field has focus, keys to them.
* **Rounded corners and transforms**: gfx's `RRect` (radii constrained per CSS Backgrounds §5.5) backs `FillRRect`, `FillRing` (borders) and `PushClipRRect`; the clip stack keeps a running rectangle plus shapes, intersected into one mask. A translation-only `transform` is a `PushOffset`; any other transform draws its stacking context into an offscreen layer that `PopTransform` composites through the device-space matrix, outside the clips that were active before the layer.
* **Sticky and opacity** ([ADR-0009](../adr/0009-paint-tree-follows-dom-ancestry.md)): sticky offsets are computed in paint for scroll containers and in the rasteriser (`PushSticky`) for the viewport; `opacity` < 1 paints its stacking context into an offscreen layer (`PushOpacity`) composited by gfx.
* **Positioning**: absolutely positioned boxes become `OofCandidate`s carrying their static position and bubble up the layout recursion to the nearest positioned ancestor (`fixed`: to the viewport), which lays them out against its padding box (≈ `NGOutOfFlowLayoutPart`). Relative offsets are applied to a placed fragment without affecting flow.
* **Sizing keywords and ratios**: `block::keyword_width` answers `min-content` / `max-content` / `fit-content` for block-level, atomic and absolutely positioned boxes from the same intrinsic sizes shrink-to-fit uses; `aspect-ratio` supplies the missing dimension wherever a size would be `auto` (and the natural ratio of replaced boxes).
* **Counters and quotes** are resolved in style, not layout: after the cascade one walk in document order (`cascade::resolve_counters`) carries the counter scopes and the quote depth, and fills in the text of `::before` / `::after`, so layout sees plain generated text.
* **Tables**: captions are laid out in the table's wrapper, outside its border and height; column widths are shared out as Blink's `TableLayoutAlgorithmAuto` does (percentages, then specified widths, then the rest).
* **Table grid**: `table::place` assigns each row's cells their slots, skipping the columns a cell from a row above still covers (`rowspan`); table layout and the collapsed-border pass both use it. Row heights are sized from single-row cells first; a spanning cell then shares what its rows lack among them.
* **Fragment navigation**: a navigation to the current document with a fragment never leaves the page: the scripts' realm changes the URL and history and queues `hashchange` (`fragmentNavigate` in the prelude), the engine finds the target and leaves a scroll request (`Page::scroll_to_fragment`, `take_scroll_request`), and the shell, which owns the viewport's scroll position, applies it (`Browser::apply_scroll_request`).
* **Collapsed table borders** (`collapse.rs`, ≈ `NGTableBorders`): a pass at the end of box-tree construction resolves every edge of a `border-collapse: collapse` table and writes the result into the styles of the cells (half of each edge) and the table (half of its widest outer edge, no padding, no spacing). Table layout then needs no special case; paint draws a cell's edges at full width, centred on the cell's sides.
* **Multi-column** (`columns.rs`, [ADR-0025](../adr/0025-multicol-by-fragmenting-laid-out-content.md)): a multi-column container lays its content out once, one column wide, and then cuts the fragments into columns: `break_at` finds where a column can end (between lines, between blocks, honouring unbreakable boxes and two-line orphans and widows), `split` divides the fragment tree there, and each piece is translated into its column. Balancing repeats `break_at` only; nothing is laid out twice, except a `column-span: all` child, which block layout lays out again at the container's width between the rows of columns (`columns::row`) before and after it.
* **Broken images**: the box tree turns an `<img>` that has alt text and no bitmap into an inline box with a floated icon and the text (Blink's fallback content); the engine gives every other bitmap-less image the shared broken-image icon, which paint recognises by pointer and draws unscaled inside a frame.
* **Small capitals, word and letter spacing**: small capitals are made in the box tree (a text node becomes runs, the lowercase ones uppercased in a style with the smaller font); spacing is added to the shaped run's glyph positions when a word is measured, so line breaking, painting and hit-testing all see it.
* **Fragments** carry absolute positions after layout and are the only input to paint and hit testing. Hit-testing maps the point through the inverse of each transformed box it enters.

### 4.2 Text and raster fidelity

Pixel parity with Chrome comes down to a few exact rules, each with a
test or a comparison page that guards it:

* Font metrics rounding like `SimpleFontData` (ascent, descent and line gap each rounded), plus the macOS 15% ascent adjustment for Times, Helvetica and Courier.
* Generic family mapping as Chrome on macOS does it (Times / Helvetica / Menlo; [ADR-0007](../adr/0007-menlo-for-generic-monospace.md)).
* Glyph positioning at 1/4-pixel horizontal phase, with baselines snapped to whole pixels.
* Coverage gamma 1.3 for text on macOS ([ADR-0006](../adr/0006-text-coverage-gamma.md)).
* Pixel-snapped boxes and mitred border joins; 3-D border styles in Chrome's shades (FR-PAINT-2).
* The macOS system font as Core Text gives it to Chrome: optical size and tracking by font size, and its size-dependent kerning, which needs a fix carried in a vendored `ttf-parser` ([ADR-0024](../adr/0024-system-font-and-vendored-ttf-parser.md)).
* Kerning across spaces and across empty inline box edges; a line's trailing space kept out of its inline boxes.

## 5. Runtime view: the browser shell

```
 UI thread (winit event loop)                   loader threads (one per navigation)
 ───────────────────────────                     ──────────────────────────────────
 input ─▶ BrowserUi::hit_test ─▶ UiAction
       ─▶ Browser (tabs, history) ─▶ LoadRequest{tab_id, nav_id, url, viewport} ──▶ execute():
                                                                                    net + full pipeline
 UserEvent::Loaded ◀──────────────────────────────────────────────────────────── EventLoopProxy
       ─▶ Browser::complete (drops stale nav_id; the page moves to its     page thread (one per tab, ADR-0037)
          own thread) ─▶ request_redraw                                   ────────────────────────────────
 input ─▶ PageHost::send(job) ──────────────────────────────────────────▶ pointer, keys, edits, scroll_at;
                                                                           scripts when due; then publishes
 UserEvent::Page{Action, ScrollViewport, ScrollTo, Cursor, VideoFrames} ◀─ a PageView (list, embeds, regions)
 wheel outside PageView::scroll_regions ─▶ scroll the viewport at once
 RedrawRequested ─▶ frame::Retained::compose(page @ scroll, UI; a scroll moves the drawn pixels, ADR-0035; large repaints rasterised in bands on the performance cores through Page::painter) ─▶ present (macOS: damaged rectangles into an IOSurface, ADR-0032, videos as layers behind holes in it, ADR-0034; else softbuffer)
                    (the last frame is kept; only where the display lists
                     draw differently is repainted, NFR-PERF-20)

 with CHROMINOS_GPU=1 (macOS, ADR-0036):
 RedrawRequested ─▶ frame::Commit (shared page list, EmbedSnapshot,     compositor thread
                    UI list, size, scroll, video frames) ──────────▶ frame::draw_gpu: page tiles + overlay
 wheel/keys scrolling the viewport ─▶ Compositor::scroll(offset) ───▶ last commit drawn at the offset
                                                                       on the GPU ─▶ present_gpu (IOSurface,
 UserEvent::VideoLayers ◀── ids of videos shown through layers ──────  video layers)
       ─▶ Page::set_video_layers
```

* `Browser` (≈ `NavigationController`) and `BrowserUi` (≈ `BrowserView`) contain no windowing types, so tab, history and hit-testing behaviour is unit-tested.
* With `CHROMINOS_GPU=1` the compositor thread (`compositor.rs`) owns the GPU rasteriser, its tiles and the presenter; the main thread hands it each frame as a `frame::Commit` and goes back to input, layout and paint. Only the newest waiting commit is drawn. Embedded content is painted there from an `EmbedSnapshot` (videos' frames and posters, frames' display lists), taken on the main thread.
* `frame::compose` is shared by the window and `chrominos screenshot-ui`. The offscreen UI screenshot is therefore exactly what the window shows.
* HiDPI: display lists stay in CSS px; `Canvas::set_scale` applies the device scale at raster time, so text is rasterised at device resolution.

## 6. Cross-cutting concepts

* **Errors:** typed error enums per crate (`NetError`, `EngineError`, `GfxError`). Parsers never fail: they recover per their specs. The shell turns load errors into an error page.
* **Extensions** ([ADR-0060](../adr/0060-extensions.md)): `chrome-extension://` URLs are served by `chrominos-net` through a resolver `chrominos-js` installs (net is below js). Each script context that may call `chrome.*` is known to `extension_api` by its mail id; replies, messages and events reach it as `Mail::Extension`, taken by the prelude's argument-less `__extMail()` hook so a page cannot forge them. A background worker runs on a thread of its own that sleeps until mail or a timer is due; it stops after 30 s idle (no mail to it, no call from it, no unanswered message) and is started again by the next event its listeners were registered for, its new context registered before it boots so mail waits for it ([ADR-0066](../adr/0066-extension-ports-windows-and-worker-lifetime.md)). The shell reports its tabs to `extension_api::update_tabs` on every refresh and names the tab of each loader thread (`set_thread_tab`), so a page's contexts know their tab; the popup's page has none, as in Chrome ([ADR-0062](../adr/0062-extensions-in-the-browser.md)). A port's ends are dropped when their context ends (`mail::end_context` calls `extension_api::forget`) or their tab leaves `update_tabs`; a channel left without receivers disconnects its opener ([ADR-0066](../adr/0066-extension-ports-windows-and-worker-lifetime.md)).
* **Global state:** a single process-wide `FontContext::global()` with interned font data ([ADR-0004](../adr/0004-interned-font-data.md)) and a glyph-mask cache. Both are `Sync`.
* **Units:** layout runs in `f32` CSS px. Rounding follows the Blink step being reproduced and is documented at each site.
* **Documentation:** each crate begins with a module doc giving its responsibilities, its Blink counterpart and its known gaps (`missing_docs` is enabled).

## 7. Quality assurance

See [TESTING.md](../testing/TESTING.md). In summary: unit tests per crate,
pipeline integration tests in `chrominos-engine`, an architecture fitness
test, and the Chrome comparison suite with per-page budgets run with
`--check` in CI.

## 8. Risks and technical debt

| Item | Impact | Mitigation |
|---|---|---|
| No grid, tables, background `url()` images or inline SVG; scripts lack layout reads | Many real sites render incorrectly | SRS §6 backlog order |
| Chained script loads (loaders fetching modules) dominate total load time (baidu.com: ~11–33 s) | The finished page arrives late, though a pre-script first paint shows in ~6 s (NFR-PERF-5) | Repaint after each script wave; HTTP revalidation and a disk cache across runs |
| QuickJS (optional, `quickjs` feature) is an interpreter written in C | Slower than V8 on large bundles; a C toolchain is needed to build it | V8 is the default engine (ADR-0030, ADR-0069) |
| QuickJS has no `Intl` | Pages formatting numbers, dates and lists | `Intl` in JavaScript with English data and `jiff` for time zones, loaded on first use (ADR-0012) |
| Simplified tree builder | Misnested markup differs from Chrome | Adopt html5lib-tests and implement the full insertion modes |
| Full relayout on every change | Fine for static pages; too slow for dynamic content | Introduce dirty bits once scripting lands |
| `ttf-parser` is vendored with one fix (ADR-0024) | A dependency upgrade can silently drop the fix | Cargo warns when the patch is unused; the kerning probe in TESTING §5 shows it |
| Pixel expectations tied to the platform's fonts | Comparison numbers differ per OS | Budgets are per page; CI runs the comparison on macOS only |
| UI metrics are approximations of Chrome's | The UI comparison shows larger diffs than content | Calibrate `chrominos-ui::metrics` with `scripts/compare-ui.sh` |
