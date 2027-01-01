# ADR-0081: Videos on Wayland subsurfaces of their own

Status: accepted (2026-12-31)

## Context
On Linux every video frame was scaled into the page's canvas on the CPU,
with the page under it painted again, and copied to softbuffer's shared
memory. A 720p clip at 60 frames a second took 3.3 CPU cores on a Mac Pro
(Late 2013), of which decoding was a small part. On macOS a playing video
is a layer behind the page, which leaves a hole for it (ADR-0034).
softbuffer's buffers are opaque, so nothing behind the page can show.

## Decision
`present_wayland.rs` takes softbuffer's place on Wayland, with the
interface of the macOS presenter:

* The page goes to the window's `wl_surface` in `wl_shm` buffers with
  alpha (`argb8888`), at most three; each is brought up to date from the
  damage since it was last written.
* Each visible video is a `wl_subsurface` below the page. Its buffer has
  the decoded size and `wp_viewport` scales it, so the compositor does on
  the GPU what tiny-skia did. Its input region is empty.
* A new frame of a video that stays where it is commits only its own
  surface. One that is new or moved is committed in synchronised mode and
  shows with the page's next frame, so the hole and the video move
  together. Another size of picture in the same place does not wait for the
  page, which may not draw for seconds. A video that is gone is removed after the page's next frame.
* Subsurfaces sit at whole surface coordinates, which at a fractional
  scale are not whole pixels. The rectangle is rounded outwards, under the
  page's edge of the hole, and the viewport's source is moved by as much.
  The source is kept inside the picture: outside is a protocol error that
  ends the connection.
* The window is created transparent and each page frame sets its opaque
  region: all but the videos.
* Frames do not wait for the page. `pacer.rs`, a thread, looks at the
  players' clock every 4 ms while frames come and wakes the window, which
  takes the frame from the player itself. The page's thread reports new
  frames too, but between scripts and layouts: on YouTube about 9 % of a
  30 frames/s video was lost that way, 0.1–0.4 s at a time.
* The hole of a partly repainted page is joined from its parts
  (`VideoHole::join`), whose frames may differ by a pixel: each part is
  drawn at its own offset and rounds there. Compared exactly, the video
  was cut to the part repainted last, e.g. a player's controls.
* A video has four buffers. With all of them held by the compositor, the
  frame is skipped rather than waited for.

Under X11, without `wl_subcompositor` or `wp_viewporter`, or with
`CHROMINOS_VIDEO_LAYERS=0`, softbuffer presents and videos are drawn into
the page as before.

## Consequences
* On that machine, for an 860×484 box:

  | Clip | Drawn into the page | Subsurface |
  |---|---|---|
  | 1280×720, 60 frames/s | 335 % of a core | 65 % |
  | 1920×1080, 60 frames/s | 354 % (51 frames/s) | 121 % (53 frames/s) |

  A YouTube watch page playing a 720p60 video went from about 360 % to
  120–220 % (480p and 720p). Decoding and turning its output to RGBA
  still run on the CPU.
* `unsafe`: the window's `wl_display` and `wl_surface` are borrowed from
  winit, whose window the presenter keeps, and shared memory is mapped.
* wayland-client, wayland-protocols, rustix and memmap2 become direct
  dependencies; winit and softbuffer already build them.
* Videos inside an opacity, mask or transform layer are still drawn into
  the page, as on macOS.

## Alternatives considered
* **Videos above the page**: opaque page buffers could stay, but a
  player's controls would be hidden behind the video.
* **Drawing the whole window with the GPU** (ADR-0036's rasteriser):
  larger, and a video frame would still redraw the window.

## Verification
Unit tests cover where a video is placed (fractional scales, clips, the
window's edges), the damage copies, holes joined from parts, holes after
partial repaints and scrolls against a frame drawn from scratch, and
frames coming due with nothing polling the page.

Against COSMIC, with `CHROMINOS_VIDEO_LOG=1` printing each frame's place:
a 720p60 clip under controls repainted 20 times a second, with scripts
that block the page for 250 ms every second and scrolling, lost none of
1,062 frames.
