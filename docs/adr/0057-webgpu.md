# ADR-0057: WebGPU

* Status: accepted
* Date: 2026-12-12

## Context
WebGPU (W3C WebGPU and WGSL) is the modern GPU API: `navigator.gpu`, adapters
and devices, buffers and textures, WGSL shader modules, render and compute
pipelines, command encoders and queues, and a `'webgpu'` canvas context.
Pages use it for 3D, compute and machine learning, and libraries such as
three.js, Babylon.js and TensorFlow.js probe for it before falling back to
WebGL. Until now `navigator.gpu` was `undefined` and `getContext('webgpu')`
returned `null`.

Chrome's WebGPU is Dawn, which runs in the GPU process. The workspace already
has wgpu 28 (ADR-0036, ADR-0056). wgpu implements the same specification as
Dawn: its objects, validation and WGSL (naga) map onto WebGPU almost one to
one. So most of the work is the binding: Chrome's interfaces in script, ids
across the host boundary, errors routed as the specification routes them,
and the canvas.

## Decision
* **A new crate, `chrominos-webgpu` (layer 2: wgpu, pollster, serde_json).**
  * A `Session` per page holds the page's wgpu objects by u32 id: adapters,
    devices, buffers, textures, views, samplers, shader modules, layouts,
    bind groups, pipelines, encoders, command buffers and query sets.
  * There is one entry point, `Session::call(op, args) -> Result<Value,
    String>`. Arguments are JSON, and descriptors carry ids where script
    passes objects.
  * Errors come back as `"Name: message"`, and script throws or rejects
    with that `Name`: `TypeError`, `RangeError`, `OperationError`,
    `InvalidStateError` or `GPUPipelineError`.
  * Each call runs under `catch_unwind`, so a wgpu panic becomes an
    `OperationError`.
* **Errors follow WebGPU §22.** Each device's uncaptured-error handler
  collects wgpu's errors. After every call, the session gives each new error
  to the innermost error scope whose filter matches; that scope keeps its
  first error. If no scope matches, the error goes on an uncaptured list,
  and script fires `uncapturederror` from it in a later task.
  * Scopes are the session's own: wgpu's error-scope guard is not `Send`.
  * `popErrorScope` takes the scope off the stack at once and settles its
    promise later, as Chrome does.
* **Passes are recorded, then replayed.** Script records a render pass,
  compute pass or render bundle as an array of commands. `end()` sends the
  array, and Rust replays it into a wgpu pass on the encoder, so there is
  one host call per pass, not one per command.
  * Render bundles are inlined into the pass that executes them.
  * `executeBundles` clears the pass's state. A later draw with no pipeline
    makes the encoder invalid, as in Chrome.
* **Mapping is synchronous underneath.** `mapAsync` maps and waits for the
  device in a microtask, so the promise settles later and `mapState` is
  `pending` until then.
  * `getMappedRange` hands out an `ArrayBuffer` copy.
  * `unmap` writes the ranges of writable mappings back and detaches every
    `ArrayBuffer` it handed out.
* **Canvas, as for WebGL (ADR-0056):**
  * `configure` registers the canvas as a surface.
  * `getCurrentTexture` creates the frame's texture: the requested format
    and usage, plus `COPY_SRC`.
  * After the task, a timer presents the texture into the canvas's pixmap
    and expires it. The pixels are premultiplied, BGRA is swapped, and
    `alphaMode: 'opaque'` forces alpha to 255.
  * The page, `drawImage` and `toDataURL` then see the frame.
* **`copyExternalImageToTexture`** takes what `drawImage` takes (images,
  2D, WebGL and WebGPU canvases, `ImageBitmap`s) as unpremultiplied RGBA.
  The host applies `flipY`, premultiplication and the origin, then writes
  the texture. Cross-origin sources throw `SecurityError`.
* **Bytes cross the host boundary as Latin-1 strings**, one char per byte.
  Descriptors cross as JSON strings marked with a leading U+0100, which no
  byte string can contain.
* **Adapters report Chrome's limit tier.** Chrome buckets adapter limits
  into tiers so pages see fewer distinct values. An adapter here reports
  wgpu's limits capped at Chrome's tier for Apple silicon (for the `min…`
  alignments, the larger value). Devices get the specification's defaults
  unless `requiredLimits` asks for more.
  * Features are wgpu's, under WebGPU names, plus `core-features-and-limits`.
  * Adapter info is `vendor` "apple", `architecture` "metal-3" and subgroup
    size 32 on Apple GPUs, as in Chrome.
* **The JavaScript side (`webgpu.js`) loads lazily** on first use: by
  `navigator.gpu`, a `'webgpu'` context or a `GPU*` global. It holds the 40
  interfaces with Chrome's prototype key order (`constructor` last, as in
  Chrome), the flag namespaces, the `length`s and the argument-count
  messages. `FinalizationRegistry` drops the ids of collected wrappers.
* **GPU setup is not script time.** Creating adapters, devices, shader
  modules and pipelines counts in `chrominos_webgpu::setup_time()`. The host
  leaves it out of the script deadline, as it does for WebGL.

## Consequences
* **Matches Chrome:**
  * The oracle suite `crates/chrominos-js/tests/webgpu` matches all 58
    cases, recorded from Chrome 159 with its GPU by
    `node scripts/gpu-oracle.mjs webgpu`. The cases cover the interfaces,
    adapters and devices, limits, buffers and mapping, error scopes,
    compilation info, compute, rendering, bundles, copies, queries, external
    images, the canvas and device loss.
  * The device's 36 limits and features match Chrome's.
  * The adapter matches on 34 of 36 limits.
    `maxDynamicUniformBuffersPerPipelineLayout` is 8 (Chrome 10) and
    `maxDynamicStorageBuffersPerPipelineLayout` is 4 (Chrome 8): wgpu's
    Metal backend allows no more.
  * A page with an interpolated triangle and a compute-written texture,
    sampled into a scaled canvas, renders within 1 level of Chrome's
    screenshot on every pixel.
* **Fewer optional features:** the adapter has 16 of Chrome's 25. Missing
  are `clip-distances`, `float32-blendable`, `primitive-index`,
  `subgroup-size-control`, `texture-component-swizzle`,
  `texture-compression-unaligned`, `texture-formats-tier1/2` and
  `atomic-vec2u-min-max`. `wgslLanguageFeatures` lists 4 of Chrome's 13.
* **Known differences:**
  * Validation messages are wgpu's, not Dawn's. Error types, and where they
    are raised, match.
  * There is no WebGPU in workers and no `importExternalTexture`; video
    frames aren't sources yet.
  * The `timestampWrites` of passes are ignored.
  * Mapping waits for the GPU on the page's thread.
* **WebGL** (ADR-0056) keeps its own device. The two APIs don't share
  objects, as in Chrome.
