# ADR-0036: GPU rasterisation of the display list

* Status: accepted (stages 1 and 2 done behind `CHROMINOS_GPU=1`; stage 3 in progress)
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
   * Paths (polygons, stroke outlines from the CPU path's stroker, ring
     sides cut by a wedge) as edges in a storage buffer: each pixel's
     coverage is the share of 4×4 samples inside by the fill rule, as
     tiny-skia supersamples. Strokes of 1 px or less stay CPU patches
     (tiny-skia draws them as hairlines).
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
   * The rasteriser keeps its frame and draws again only the damaged
     rectangles the window finds (as for the CPU path, NFR-PERF-20), each
     cleared and everything in it drawn scissored to it, so its pixels are
     those of a whole frame. A scroll or resize draws it whole.
   * In the window (macOS, `CHROMINOS_GPU=1`), the kept frame is copied on
     the GPU into the presenter's IOSurfaces (ADR-0032), wrapped as Metal
     textures: each surface gets only what it lacks, nothing is read back
     to the CPU. The window falls back to the CPU path if the GPU fails.
   * The CPU rasteriser stays, as the default for now, the fallback where
     there is no GPU, and for comparison.
2. **Layers and tiles**: fixed, transformed, scrolling and video content
   become composited layers, cut into GPU tiles. First step, done:
   * A page's scrolling content is drawn into 512-px tiles in page
     coordinates (`draw_tiled`), kept across frames. A frame places the
     tiles in view at the scroll offset (replacing what is under them, so
     a video hole stays one), then draws the page's fixed and sticky
     content (`Layering::Overlay`) and the chrome over them. A scroll
     draws only the tiles it brings into view; a change draws again the
     tiles its damage (`damage_scrolled` at equal offsets, in page
     coordinates) touches. Tiles two views beyond the visible ones go.
     Each frame draws at most one missing row ahead of the view, in the
     direction of the last scroll.
   * A transformed group's layer covers what the transform maps into its
     parent's view (the preimage of that view, so content held by a
     neighbouring tile, or off the frame, still lands), with signed
     device coordinates.
   * Only where that keeps paint order (`can_tile`): nothing that scrolls
     paints after fixed or sticky content, and no mask inside a transform
     (a mask is drawn in its target's pixels). Other pages are drawn as
     one list, as in stage 1.
   * Video layers are already composited by Core Animation (ADR-0034).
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
* − A GPU frame waits for the GPU before it is shown, on the window's
  thread.
* − A renderer of our own: shaders, an atlas, offscreen layers. Its
  anti-aliasing differs slightly from tiny-skia's and must stay within the
  comparison's tolerances.
* − Input still arrives on the main thread (the window's event loop), so
  a scroll waits while the main thread lays out or paints; Chrome's
  browser process forwards input to the compositor thread directly.

## Stage 3, first step: the compositor thread
The GPU rasteriser, its tiles and the window's presenter move to a
thread of their own. The main thread lays out and paints (scripts already
run on their own thread, ADR-0010), then hands each frame over as a
`Commit`: the page's display list (kept by the page in an `Arc`, so a
commit shares it), the chrome's, size, scale, zoom and scroll offset, the
frames its videos show, and an `EmbedSnapshot`, what embedded content
paints, detached from the page (videos' current frames and posters,
frames' display lists and their own embeds). The compositor draws the
newest commit waiting, waits for the GPU and shows it, and reports which
videos it shows through layers, so the page stops asking for repaints for
their new frames. Core Animation layers are changed there in explicit
transactions, flushed.

Then, as Chrome scrolls on its compositor thread: a wheel turn or key that
scrolls the viewport (`Scrolled::Viewport`) sends the compositor the new
offset alone. It draws its last commit there (the display list is in
document coordinates: tiles move, fixed and sticky content is placed for
the offset), with no new commit, layout or paint on the main thread. The
page is told the offset as before (scroll events, `scrollY`) and commits
again only if it paints differently. Scrolling a scrollable element
(`Scrolled::Element`) changes the display list and goes through a commit,
as Chrome's main-thread scrolling does for scrollers without a layer.

Not done: input handled off the main thread (the remaining main-thread
wait), scrollable elements as layers of their own, and animations on the
compositor (the engine starts transitions as events but does not yet
interpolate values, so there is nothing to animate).
