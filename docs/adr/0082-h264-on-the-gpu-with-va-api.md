# ADR-0082: H.264 decoded on the GPU with VA-API on Linux

Status: accepted (2027-01-01)

## Context
With videos on surfaces of their own (ADR-0081), decoding with OpenH264 and
turning its pictures to RGBA was what a playing video cost: 1.2 CPU cores
for 1080p at 60 frames a second, which still came at 52. The GPU of the
machine this was measured on, a Mac Pro (Late 2013) with two FirePro D300,
decodes H.264 (UVD 3.1, up to level 4.1), and the compositor shows GPU
memory (`zwp_linux_dmabuf_v1`) in the decoder's NV12 format.

## Decision
* libavcodec parses the stream and drives VA-API. Its structures change
  between major versions, so the calls are in a C file (`csrc/vaapi.c`)
  compiled against the installed headers; `vaapi.rs` sees plain values.
  `build.rs` finds libavcodec (FFmpeg 6.1 or later) and libva with
  pkg-config. Without them the crate builds as before, in software.
* The GPU is used by a helper process (`gpu_process.rs`), the program
  started again with `--video-decoder`. Mesa ends a process whose work the
  kernel refuses: on YouTube's change from 720p to 1080p the kernel found no
  room for the buffers (-12), and the browser was gone. Now the helper is
  lost, and its videos go on in software. After three losses no more is
  started. Requests go over a socket, one at a time; pictures come back as
  dma-buf descriptors.
* UVD 3.1 wants its buffers in 256 MB of the GPU's memory, which the
  compositor uses too. The pool is sized from the stream's own number of
  reference pictures, not libavcodec's fixed 16.
* `h264.rs` chooses. The GPU decodes only for a window that can show its
  pictures: the Wayland presenter names the GPU the compositor draws with,
  from the dma-buf feedback. Headless rendering, X11 and tests stay with
  OpenH264. `CHROMINOS_HWVIDEO=0` turns it off.
* Where the GPU refuses a stream or fails, OpenH264 takes over from a sync
  sample kept for it. Pictures already returned are left out, so none is
  lost or repeated.
* A picture goes to the compositor without a copy, as a `wl_buffer` over its
  memory, made once per surface. It is kept from the decoder's reuse until
  the compositor releases it. The first buffer of each size is asked for
  with `create`, since a refused `create_immed` may end the connection.
* Where a picture is needed in memory (a canvas, a video under opacity), it
  is copied out on first use and converted as OpenH264's are (BT.601).
* A stream that does not say how far it reorders pictures makes libavcodec
  learn it, losing a picture each time. The samples are then decoded again
  by a decoder that knows.

### One picture at a time
Stress tests showed that UVD 3.1, under Linux 7.3, loses completion
interrupts when jobs from different decoders are queued together. Pictures
then come 0.5 s late ("Fence fallback timer expired on ring uvd" in the
kernel's log) or wrong, and neither Mesa nor libavcodec reports an error. So:

* the helper gives the GPU one picture at a time and waits for it; closing a
  decoder takes a turn as well;
* one Chrominos process at a time decodes on the GPU, by a lock on
  `$XDG_RUNTIME_DIR/chrominos-video.lock`; others use the CPU meanwhile;
* at most four decoders use it. The GPU ran ten at once, and gave wrong
  pictures with eleven;
* a picture that takes 0.45 s means that another program is in the way: that
  video goes on in software.

## Consequences
* In an 860×484 box, decoding on the CPU and on the GPU:

  | Clip | CPU | GPU |
  |---|---|---|
  | 1280×720, 60 frames/s | 69 % of a core | 9 % |
  | 1920×1080, 60 frames/s | 123 % (52 frames/s) | 9 % (60 frames/s) |

  A YouTube page still takes 160–180 %: its scripts.
* A build with the libraries needs them to run (`libavcodec`, `libavutil`,
  `libva`).
* The compositor chooses the colour matrix of NV12 pictures.
* Another program decoding on the same GPU at the same time can still
  disturb a video until the stall is noticed.

## Alternatives considered
* **VA-API without libavcodec**: H.264 parsing and reference handling would
  be ours to write.
* **GStreamer**: a second pipeline, clock and demuxer beside the player's.
* **Vulkan Video**: not offered for these GPUs.

## Verification
`the_gpu_decodes_what_software_does_and_hands_over` compares the GPU's
pictures with OpenH264's, also when the helper is killed in the middle and
software takes over; it does nothing without a GPU. `decoders_pausing`, `decoders_at_once` and
`quality_switches` (ignored: they load the second GPU, `renderD128`) count wrong pictures with
many decoders. Killing the helper
while a 1080p clip played in the window lost none of 944 frames.
`CHROMINOS_VIDEO_LOG=1` marks each frame shown
from GPU memory with `gpu`.
