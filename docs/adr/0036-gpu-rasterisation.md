# ADR-0036: GPU rasterisation of the display list

* Status: accepted (stage 1 in progress)
* Date: 2026-12-10

## Context
Pages are rasterised on the CPU with tiny-skia (ADR-0002), now in bands on
the performance cores (ADR-0035). A full 2400×1720 frame still takes 12–25
ms, more when other processes load the machine, and scrolling repaints
on the window's thread. Chrome rasterises with Skia's GPU backend, keeps
the page as GPU tiles, and scrolls them on a compositor thread.

ADR-0002 foresaw a GPU backend behind the same `DisplayList`. The
comparison pages are matched against Chrome to the pixel, and text was
tuned for that (`glyph_cache`: outlines filled at four sub-pixel phases,
coverage boosted to match CoreText's smoothing).

## Decision
GPU work happens in three stages, each usable alone:

1. **GPU rasterisation** (`chrominos-gpu`): the display list is drawn with
   wgpu (Metal on macOS), the same way Skia's GPU backend (Ganesh) draws:
   * Text from a glyph atlas: the CPU glyph cache's coverage masks, the
     same as the CPU path draws, uploaded once and drawn as tinted quads.
   * Rectangles, rounded rectangles, circles and rings (borders) with
     analytic coverage in a shader.
   * Images as textures: the same snapped, pre-scaled copy the CPU path
     draws (`Bitmap::scaled`), so their pixels match.
   * Clips as scissor rectangles, plus a rounded clip in the shader.
   * Opacity and transform groups in offscreen textures, composited as
     the CPU composites them.
   * Anything not drawn natively yet is drawn by the CPU rasteriser into
     a patch the size of its bounds and composited like an image. So the
     GPU path is correct from the start, and items move to native drawing
     one kind at a time, checked against Chrome by `chrominos-compare`.
   * Items drawn as CPU patches are kept across frames: one the same,
     at the same place, as the frame before drew reuses its texture.
   * Embedded videos and frames are painted by the engine into patches;
     a video shown through a layer of its own (ADR-0034) leaves a hole,
     erased with destination-out, as the CPU path punches one.
   * In the window (macOS, `CHROMINOS_GPU=1`), frames are drawn whole
     straight into the presenter's IOSurfaces (ADR-0032), wrapped as Metal
     textures: nothing is read back or copied. The window falls back to
     the CPU path if the GPU fails.
   * The CPU rasteriser stays, as the default for now, the fallback where
     there is no GPU, and for comparison.
2. **Layers and tiles**: fixed, transformed, scrolling and video content
   become composited layers, cut into GPU tiles.
3. **A compositor thread** scrolls tiles and runs simple animations apart
   from the page's scripts.

Vello, a GPU renderer in Rust, was the alternative. It draws text from
outlines with its own anti-aliasing, so every page with text would leave
the pixels it matches Chrome with, and its compute pipeline gives less
control over how each kind of item is drawn.

## Consequences
* \+ Text keeps the CPU path's pixels; other items can be checked one
  kind at a time.
* \+ The window shows the GPU's frame without a copy, through the
  IOSurface presentation (ADR-0032).
* − Each GPU frame is drawn whole (the CPU path repaints only what
  changed), and waits for the GPU before it is shown.
* − A renderer of our own: shaders, an atlas, offscreen layers. Its
  anti-aliasing differs slightly from tiny-skia's and must stay within the
  comparison's tolerances.
* − Until stage 3, the window's thread still drives rasterisation.
