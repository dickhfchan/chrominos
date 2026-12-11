# ADR-0034: Showing video frames through layers of their own

Status: accepted (2026-12-10)

## Context
ADR-0032 put the window on screen through IOSurface, and left video as
the remaining cost. Each frame VideoToolbox decoded was:

1. read back from its pixel buffer and turned from BGRA to RGBA (`swizzle_row`);
2. scaled into the page's canvas by tiny-skia (a 1080p frame into an
   860×484 CSS px box at 2× is 3.3 Mpx a frame);
3. copied again, as damage, into the presenter's surface.

Every new frame also repainted the page under the video's damage
rectangle. On a YouTube watch page this cost 13 ms median per frame (p90
26 ms) and about 40 % of a core: video was choppy, and the page's
scripts had less time. Chrome hands the decoder's frames to the GPU
compositor as layers: they are never read back by the CPU or redrawn
into the page.

## Decision
Where the window presents through IOSurface (macOS), a playing video is
a layer of its own, behind the page:

* VideoToolbox outputs IOSurface-backed `CVPixelBuffer`s
  (`kCVPixelBufferIOSurfacePropertiesKey`). `chrominos-media` keeps the
  buffer itself (`Frame`) and makes an RGBA bitmap from it only when
  something draws the frame in software (`Frame::bitmap`: screenshots, a
  video inside an opacity, mask or transform layer, other platforms).
* The page's canvas, in video-hole mode (`Canvas::set_video_holes`),
  clears the video's fitted frame rectangle, within the clip, at the
  video's place in paint order (`Canvas::punch_video_hole`), and records
  the frame and clip (`VideoHole`). What the page draws before the video
  ends up under it; what it draws after (the player's controls) covers it,
  as in Chrome. Inside offscreen layers the hole is refused and the frame
  is drawn as before.
* The presenter has a container layer below the page layer, holding a
  clipping layer (`masksToBounds`) per video with a content layer inside.
  Its `contents` is the frame's IOSurface, scaled by Core Animation on the
  GPU. The page layer stops being opaque while there are holes, and its
  pixels carry their real (premultiplied) alpha.
* A new frame of a video shown this way needs no repaint:
  `Media::set_layered` tells the players which videos these are, and
  `take_changes` reports their new frames as `Changes::frames`. The shell
  then swaps only the layer's `contents`. The page repaints only when the
  video appears or disappears, or when its box moves.
* The presenter holds the last three frames it showed: the decoder reuses
  a buffer's memory once nothing retains it, and the window server may
  still be reading the previous one.

## Consequences
* Per video frame, the CPU does no readback, colour swizzle, scaling or
  page repaint: a frame costs one `setContents` in a transaction. On the
  YouTube watch page the browser process uses 5–6 % of a core while it
  plays (it used about 40 %).
* Screenshots (`chrominos render`, the compare harness) draw video in
  software as before, so page tests are unchanged.
* A rounded clip around a video (YouTube's player has one) is honoured:
  the hole is erased through the clip's anti-aliased mask, so the page
  keeps its pixels outside the curve and covers the layer there. The layer
  itself is clipped to the clip's bounds. The hole is erased with a
  destination-out path fill, because tiny-skia fills a rectangle in Clear
  mode without its mask.
* A partial redraw draws a video once per damaged rectangle. The hole's
  clip is the union of what those passes cleared, so the layer is never
  cut to one damage rectangle.
* `present.rs` gains `setContents` with an IOSurface (the documented
  `contents` type), the same audited `unsafe` exception as ADR-0032;
  `videotoolbox` retains the decoder's `CVPixelBuffer` and asks for its
  IOSurface.

## Alternatives considered
* **`AVSampleBufferDisplayLayer`**: it times frames itself, but would
  take playback timing away from the player's clock, which the sound
  follows (FR-MEDIA-3), and adds AVFoundation.
* **Metal texture from the IOSurface, drawn into the canvas**: still a
  GPU→CPU readback, because the page is rasterised on the CPU.
* **NV12 output**: halves decoder bandwidth again, but Core Animation
  shows NV12 surfaces only with colour-space attachments set right.
  Kept as a later step.
