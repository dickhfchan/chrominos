# ADR-0013: Canvas 2D: state in JavaScript, drawing in tiny-skia

* Status: accepted
* Date: 2026-12-06

## Context
Pages draw charts, captchas (Baidu's security verification is a slider drawn
on a canvas) and fingerprints with the Canvas 2D API, and read pixels back
with `getImageData`/`toDataURL`. Chrome implements it in Blink over Skia.
Chrominos already rasterises pages with tiny-skia (ADR-0002), a Rust port of
a subset of Skia whose paths, strokes, shaders and blend modes match the
Canvas model closely.

The API is wide (about 80 members on the context alone) and mostly about
state: the drawing-state stack, attribute validation, colour and font
serialisation, path building under the current transform. Each script call
into the host costs a QuickJS → Rust crossing.

## Decision
We will split the API at the drawing operation:

* `crates/chrominos-js/src/canvas.js` keeps all state: the drawing-state
  stack, the current default path (already in device space, as the spec's
  "transform each point when added" requires), `Path2D` (with SVG path
  data), `DOMMatrix`/`DOMPoint`, gradients, patterns, `ImageData`. Setting an
  attribute or building a path never calls the host. It is loaded on the first
  use of a canvas API through lazy accessors, like `Intl` (ADR-0012).
* `crates/chrominos-js/src/canvas.rs` performs one host operation per draw
  (`cvFill`, `cvStroke`, `cvImage`, `cvText`, `cvPut`, ...) into a tiny-skia
  `Pixmap` per canvas, keyed by the element's node index. Clips, shadows and
  operators that affect pixels outside the shape are done by drawing into a
  layer and compositing it. Colours and fonts are parsed by `chrominos-css`
  and text is shaped with `chrominos-text`, so canvas text uses the same faces
  as the page.
* After each script turn the changed pixmaps are handed to the document
  (`Document.canvases`, premultiplied RGBA in an `Arc`); the engine turns them
  into `Bitmap`s in its image map and layout treats `<canvas>` as a replaced
  element sized by its attributes.

Cross-origin images taint the canvas (origin-clean flag); `getImageData`,
`toDataURL` and `toBlob` then throw `SecurityError`.

## Consequences
* Attribute-heavy code costs no host crossings; a draw costs one.
* `chrominos-js` depends on `chrominos-text` (layer 0), tiny-skia and `image`.
* Pixel output is close to Chrome's but not identical where anti-aliasing
  differs (curves, glyph edges); fills, composites and premultiplication
  rounding match single-pixel reads recorded from Chrome
  (`tests/canvas`, `scripts/js-oracle.py canvas`).
* Not covered: `filter`, letter and word spacing (stored, not applied),
  WebGL, `OffscreenCanvas`, video frames.
