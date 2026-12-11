# ADR-0032: Presenting frames through IOSurface on macOS

Status: accepted (2026-12-10)

## Context
The window is rasterised in software and was put on screen with softbuffer
(ADR-0003). On macOS softbuffer allocates a buffer the size of the window
for every frame, the shell converts the whole canvas into it, softbuffer
wraps it in a `CGImage`, and Core Animation copies that again when the
transaction commits. For a 2400×1720 window that is 16 MB written three
times per frame, whatever changed. With frames repainted only where they
differ (NFR-PERF-20) this became most of a video frame: 25–45 ms a frame
on a YouTube watch page, of which the picture itself took a few, so a
30 fps video could not be shown at 30 fps.

## Decision
On macOS the shell presents frames itself (`chrominos-shell::present`):

* a `CALayer` of its own above the view's layer shows an `IOSurface`
  (32-bit BGRA), memory the window server composites directly;
* up to three surfaces alternate; one is written only when it is not on
  screen and the window server no longer uses it (`IOSurfaceIsInUse`);
* each surface remembers what changed since it was last written (the
  damage rectangles `frame::Retained::compose` reports, accumulated), and
  a frame copies only those rectangles into it, converting RGBA to BGRA,
  on several threads when the area is large;
* the layer's frame and scale follow the view's layer at each present, in
  a transaction with actions disabled.

softbuffer stays for other platforms and as the fallback: if a surface
cannot be made or locked the presenter is dropped (its layer removed) and
frames go through softbuffer as before.

`present.rs` is an audited `unsafe` exception (the workspace denies
`unsafe_code`): it sends three Objective-C messages to the window's view
(as softbuffer does), creates surfaces from a property dictionary, and
writes pixels through the locked base address after checking the row
stride and allocation size. Each block carries its safety argument. The
bindings are the `objc2` crates already in the tree for softbuffer and
video decoding.

## Consequences
* A full-window video frame (2400×1720, the test clip scaled up) takes
  6–8 ms from display list to screen, where it took 25–45 ms: 30 fps
  video plays at 30 fps with time left for the page.
* Frames are tagged as the surface's default colour space (sRGB) rather
  than softbuffer's device RGB: colours on wide-gamut displays are as
  Chrome shows them, no longer stretched to the display's gamut.
* Rasterisation is still on the CPU. A GPU compositor (video as its own
  layer, ADR-0003's later step) would remove the remaining scale and
  copy; this change does not block it, and its layer handling is what
  such a compositor starts from.

## Alternatives considered
* **A newer softbuffer**: its `present_with_damage` on macOS ignores the
  damage and still builds a `CGImage` in 0.4.8.
* **`AVSampleBufferDisplayLayer` for the video alone**: hardware frames
  with no copy, but the page's controls are drawn over the video by the
  software canvas, which would then need a transparent hole and a second
  layer in step with it: the compositor work this ADR leaves for later.
* **wgpu/Metal presentation of the canvas as a texture**: a full-window
  texture upload per frame costs what the copy did; partial uploads need
  the same damage tracking and add a GPU stack for no gain yet.
