# ADR-0056: WebGL

* Status: accepted
* Date: 2026-12-12

## Context
Pages draw 3D, and many 2D libraries draw, through `canvas.getContext('webgl')`
and `getContext('webgl2')` (WebGL 1.0 and 2.0, Khronos). Until now
`getContext` returned `null` for them (FR-CANVAS-1), so map viewers, charts,
games and shader backgrounds stayed blank, and libraries that probe for WebGL
took slower fallbacks or gave up.

Chrome's WebGL is ANGLE: GLSL ES is translated to the platform's shading
language (Metal on macOS) and runs in the GPU process. The workspace already
has a GPU stack for rasterisation, wgpu 28 (ADR-0036), and naga comes with it.
naga's GLSL front end needs the `pp-rs` crate, which the workspace doesn't have,
and it doesn't take WebGL's dialect anyway: `attribute`/`varying`,
`gl_FragColor`, `texture2D`, sampler uniforms, `precision` statements, or
WebGL's limits and error messages.

## Decision
* **A new crate, `chrominos-webgl` (layer 2, wgpu only).** It holds the
  whole GL state machine behind one entry point,
  `Context::call(op, args) -> Value`. The script host drives it.
* **Our own GLSL ES translator (`glsl/`).**
  * It covers GLSL ES 1.00 and 3.00: a preprocessor, a parser and type
    checker, then WGSL output.
  * naga validates the output. A program fails to link with an info log if
    validation fails.
  * Uniforms live in a storage buffer per stage, laid out by us; values are
    copied from a CPU shadow at each draw.
  * Uniform blocks use std140 at group 2, samplers group 1 (a texture and a
    sampler per unit).
  * Attributes come in at their GL locations, and fragment outputs at
    their draw-buffer locations.
* **Rendering is y-flipped**, so texel rows are GL rows. The vertex stage
  applies the viewport and depth range itself (`_vp`, `_dr`). The front
  face is reversed to match.
* **One render pass per target.** It stays open across draws and ends only
  when something needs the results: a readback, an upload into a texture
  being drawn, presenting.
* **Clears are drawn.** A clear is a full-screen triangle that respects the
  scissor and the colour, depth and stencil masks, as GL clears do.
* **Vertex fetch:**
  * Attributes use wgpu's formats when aligned. Otherwise they are converted
    to 32-bit on the CPU.
  * Instancing divisors above 1, LINE_LOOP, TRIANGLE_FAN and 8-bit indices
    are expanded on the CPU.
  * Buffers keep a CPU copy (for `getBufferSubData`, index validation and
    conversions). Their GPU copies are padded by 256 bytes: Metal needs a
    whole stride past the last vertex, and GL needs only that vertex's
    attribute.
* **Textures:**
  * Each level's shape is realised as a wgpu texture with a full mip chain.
  * Incomplete textures (including WebGL 1's non-power-of-two rules) sample
    as black.
  * Uploads go through one unpacking path: alignment, row length, skips,
    `UNPACK_FLIP_Y_WEBGL` and premultiplication. Format conversion
    (luminance, packed 16-bit, half floats) happens on the CPU.
  * DOM sources (`ImageData`, and whatever `drawImage` accepts: images,
    2D and WebGL canvases, `ImageBitmap`s) arrive as unpremultiplied RGBA.
    Cross-origin sources throw `SecurityError`.
* **The drawing buffer:**
  * Rgba8 colour, with 4× MSAA and a resolve when `antialias` is on.
  * Depth24PlusStencil8.
  * The clear when `preserveDrawingBuffer` is false.
  * Canvas integration works the same way as a 2D canvas: at the end of
    each task the host presents the context's premultiplied pixels into
    the canvas's pixmap. Pages show them, `drawImage` and `toDataURL` read
    them.
* **The JavaScript side (`webgl.js`) loads lazily** on the first WebGL
  context or interface use. It covers:
  * the interfaces and their object types, with Chrome's prototype key
    order, constants, `length`s and argument-count `TypeError` messages;
  * argument conversion and object-ownership checks;
  * extensions and context loss.

  Members, constants and extension lists come from a dump of Chrome 159.
* **Parameters are Chrome's** wherever the device allows:
  * `VENDOR` "WebKit", `RENDERER` "WebKit WebGL", and Chrome's version
    strings.
  * Limits are clamped to Chrome's on this hardware (e.g. 30 varying
    vectors).
  * `WEBGL_debug_renderer_info` gives "Chrominos (<GPU vendor>)" /
    "wgpu (<backend>, <GPU name>)", not ANGLE's strings.
* **GPU setup is not script time.** Creating the device, shader modules
  and pipelines counts in `chrominos_webgl::setup_time()`. The script host
  leaves it out of a script's deadline, as it does network and font waits.
  Chrome does this work in its GPU process.
* **One device per process**, created on first use.
  `CHROMINOS_NO_WEBGL` turns WebGL off (`getContext` then gives `null`).

## Consequences
* **Matches Chrome:**
  * The oracle suite `crates/chrominos-js/tests/webgl` matches all 74 cases,
    recorded from Chrome 159 with its GPU. Pixel cases use flat colours and
    nearest filtering, which every GPU agrees on.
  * All 90 WebGL 1 and 155 WebGL 2 `getParameter` values, the context
    attributes and all 443/792 prototype keys (in order) match on an Apple
    M4.
  * A page with an interpolated triangle and a scaled WebGL 2 canvas renders
    within 1 level of Chrome's screenshot on every pixel.
* **Extensions are a subset:** 22 of Chrome's 39 for WebGL 1, 8 of 37 for
  WebGL 2. Missing:
  * compressed textures (S3TC, ETC, ASTC, PVRTC, BPTC, RGTC);
  * `WEBGL_multi_draw`, `EXT_disjoint_timer_query`, `EXT_clip_control`,
    `EXT_depth_clamp`, `EXT_polygon_offset_clamp`, `WEBGL_polygon_mode`;
  * WebGL 2's `OES_draw_buffers_indexed`, `EXT_texture_norm16`,
    `EXT_render_snorm` and the shader-language extensions.
* **Known differences:**
  * `gl_PointSize` is ignored (points are 1 px) and lines are 1 px wide;
    wgpu has neither.
  * Framebuffer attachments of different sizes are
    `FRAMEBUFFER_INCOMPLETE_DIMENSIONS` (WebGL 2 allows them).
  * No transform feedback or pixel buffer objects.
  * Occlusion queries always report samples passed.
  * Blits go through the CPU.
  * `readPixels` outside the framebuffer leaves zeros, as Chrome does, but
    reads are synchronous (a GPU round trip each).
  * Depth formats other than DEPTH_COMPONENT16 can't take uploaded data.
  * `FRONT_AND_BACK` culling is emulated with masks.
  * `depthRange` clips at the range rather than at the unit cube.
* **Compilation is synchronous** on the page's thread.
  `KHR_parallel_shader_compile` reports completion at once.
* **Script time:** a program's first draw compiles a Metal pipeline (tens
  of milliseconds). With setup time excluded, the pixel probe that timed
  out runs in about 120 ms.
* **WebGPU** (ADR-0057) shares the device-creation approach but not this
  crate's state machine.
