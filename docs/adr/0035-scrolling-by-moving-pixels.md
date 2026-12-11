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
  transforms they are inside. Items at the start and end of the lists
  correspond when they are equal or draw the same kind of thing (the
  page's background, resized as content loads, is the first item). A
  filled rectangle that only moved one edge repaints just the strip
  between. Videos shown through layers (ADR-0034) are
  not repainted for a new frame or a scroll; their hole is carried along
  with the pixels.
* A transform or opacity that changed (an animation, such as YouTube's
  progress bar growing by `scaleX`) repaints what its group draws, under
  the old and the new value, instead of the whole frame.
* Damage rectangles that overlap or touch are joined: each is a pass
  over the whole display list.
* A scaled image is snapped to whole device pixels, as Blink paints
  images (`PixelSnappedIntRect`), and keeps its last scaled copy at that
  size (`Bitmap::scaled`, produced by the existing fast scaler). It is
  blitted while the size stays the same. A transform layer moved by whole
  pixels is composited with nearest sampling.
* A wedged border side is drawn within its own bounds: a mask of that
  size, multiplied by the clip's, then a small pixmap composited into
  place.
* A repaint of over 200 000 device pixels is rasterised on several
  threads, as Chrome rasterises tiles on worker threads
  (`frame::raster`). The regions are cut into horizontal bands, about
  three per thread and at least 64 rows high, which the threads take in
  turn. Each band is drawn with 16 rows and columns more on every side,
  into a canvas of its own, through `chrominos_engine::Painter`: the part
  of a page painting needs, which threads can share. Only the band is
  copied into the frame (`Canvas::put`), so shapes the band's edges cut
  are anti-aliased against the frame's clips, not the band's. There is
  one thread per performance core (an efficiency core finishes its band
  last), the window's thread included, at its priority (user
  interactive). `CHROMINOS_RASTER_THREADS` sets the count.
* `CHROMINOS_CHECK_DAMAGE=1` compares every partial frame with one drawn
  from scratch and logs where they differ.

## Consequences
* Scrolling the YouTube watch page while its video plays takes 13–27 ms a
  frame, about 19 ms typically (it took 60–200 ms). No frame falls back
  to a full redraw because of the scroll, the comments loading or the
  progress bar. A full redraw, when one happens, takes about 25 ms (it
  took 60–100 ms), mostly thanks to the scaled-image copies.
* On the shell's test page at 2400×1720 (`raster_bench`, ignored), four
  raster threads take a full frame from 19–21 ms to 12.5–13.6 ms, and a
  scrolled one from 7.7–11 ms to 6.3–6.9 ms, measured with the machine's
  load average between 150 and 250 from other work.
* Scroll input reaches its frame within a few milliseconds (0 ms
  median): the page's script work does not run in between.
* What remains above 16 ms, on a busy machine, is rasterisation on the
  CPU, which other processes compete for. Chrome scrolls on a compositor
  thread from tiles already rasterised on the GPU.
* `scrolling_moves_pixels_and_repaints_exactly_what_it_must` (shell)
  checks that the frames equal frames drawn from scratch, over scrolls up
  and down past fixed, sticky, transformed, rounded and image content.
* A frame still redraws whole when its changes cover most of the window
  or are spread over more than eight rectangles, or when a clip, mask or
  offset changes.
* Shapes cut by a repainted rectangle's edge can differ from a full
  redraw by a few anti-aliasing levels in a few dozen pixels:
  `CHROMINOS_CHECK_DAMAGE` reports them.
* The rasterisation is still on the CPU. A GPU compositor with tiled
  layers remains the long-term route (ADR-0002: a GPU backend behind the same `DisplayList`); this keeps the CPU path
  usable until then.
