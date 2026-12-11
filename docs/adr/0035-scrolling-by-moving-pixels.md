# ADR-0035: Scrolling by moving drawn pixels

Status: accepted (2026-12-10)

## Context
The window keeps its last frame and repaints only where the display list
changed (NFR-PERF-20). A scroll, though, changed the frame's key, so every
scroll step redrew the whole window in software: 60–100 ms on a YouTube
watch page at 2400×1720, so scrolling ran at 10–15 frames a second while
the video kept playing. Chrome's compositor scrolls by moving the
rasterised content and rasterising only what becomes visible.

Profiling the redraws showed three more costs that made even partial
redraws slow:

* YouTube adds comments and recommendations as the page scrolls. The
  display list's length changes, and the damage computation gave up, so
  those frames were full redraws too. The comments sit inside a
  transformed container, where damage was not tracked at all.
* Scaled images (the sidebar's thumbnails) were resampled with
  tiny-skia's bilinear pattern every time they were drawn.
* A border side drawn in a wedge (sides of different colours) allocated a
  canvas-sized mask and intersected the wedge over the whole canvas, for
  every side, in every redraw pass.

## Decision
* `frame::Retained::compose` draws at a scroll offset snapped to whole
  device pixels. When only the scroll changed, it moves the page area's
  pixel rows by the difference (`Canvas::shift_rows`). It then repaints:
  the band the scroll uncovered; 16 rows at each edge of the view (shapes
  cut by the view's edge are anti-aliased against that clip); and what
  `chrominos_gfx::damage_scrolled` reports.
* `damage_scrolled` compares the old list, placed where its pixels are
  after the move, with the new one. Content that scrolls and is unchanged
  needs nothing. Fixed and sticky content, which the move displaced, is
  repainted at both places. Items inserted or removed between an unchanged
  start and end of the list are repainted where they draw, which is
  usually outside the view. Item bounds are mapped through the affine
  transforms they are inside. Videos shown through layers (ADR-0034) are
  not repainted for a new frame or a scroll; their hole is carried along
  with the pixels.
* A scaled image keeps its last scaled copy at the device size it was
  drawn at (`Bitmap::scaled`, produced by the existing fast scaler). It is
  blitted at whole pixels while the size stays the same.
* A wedged border side is drawn within its own bounds: a mask of that
  size, multiplied by the clip's, then a small pixmap composited into
  place.
* `CHROMINOS_CHECK_DAMAGE=1` compares every partial frame with one drawn
  from scratch and logs where they differ.

## Consequences
* Scrolling the YouTube watch page while its video plays takes 12–41 ms a
  frame, mostly under 30 ms (it took 60–200 ms). No frame falls back to a
  full redraw because of the scroll or the comments loading.
* `scrolling_moves_pixels_and_repaints_exactly_what_it_must` (shell)
  checks that the frames equal frames drawn from scratch, over scrolls up
  and down past fixed, sticky, transformed, rounded and image content.
* A list whose structure changes elsewhere (an animated transform or
  opacity) still redraws whole; repainting such a group's bounds is a
  later step.
* The rasterisation is still on the CPU. A GPU compositor with tiled
  layers remains the long-term route (ADR-0003); this keeps the CPU path
  usable until then.
