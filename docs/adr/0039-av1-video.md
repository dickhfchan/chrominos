# ADR-0039: AV1 video through VideoToolbox

* Status: accepted
* Date: 2026-12-11

## Context
The players decoded H.264 only (ADR-0021), so `isTypeSupported` said no
to AV1 and VP9, and YouTube sent H.264. On a slow connection (≈0.6–1.4
Mbit/s here) that meant 144p: YouTube picks the highest format whose
bitrate fits, and H.264 needs about twice AV1's bitrate for the same
picture. Chrome, measured at the same moment on the same connection, got
AV1 (`av01.0.04M.08`, itag 397) at 480p.

Chrome on macOS decodes AV1 with VideoToolbox where the hardware does
(Apple M3 and later) and with dav1d in software elsewhere. VideoToolbox
offers AV1 as a *supplemental* decoder: it must be registered with
`VTRegisterSupplementalVideoDecoderIfAvailable` before a session can be
made, and `VTIsHardwareDecodeSupported` says whether the chip has it.

## Decision
* `videotoolbox::Decoder::av1(av1c, width, height, timescale)` registers
  the decoder, describes the stream with `CMVideoFormatDescriptionCreate`
  (`kCMVideoCodecType_AV1`, the `av1C` box body as the
  `SampleDescriptionExtensionAtoms` entry) and makes a session like the
  H.264 one. Samples (a temporal unit's OBUs as ISO BMFF stores them) go
  to the decoder as they are; decoding, BGRA IOSurface output and frame
  delivery are shared with H.264.
* `mse::Config::Video` carries a `VideoCodec`: H.264 parameter sets or
  the `av1C` body, from an `avc1`/`avc3` or `av01` sample entry. A
  `changeType` or new initialization segment switches codec mid-stream
  (YouTube starts in H.264 and moves to AV1): the decode loop makes a new
  session when a sample's configuration changes.
* `chrominos_media::av1_supported()` is the hardware check. Only where it
  holds do `isTypeSupported`, `canPlayType` and `decodingInfo` accept
  `av01` strings, and then only Main profile, 8 or 10 bits, and SDR
  colour (the players show 8-bit BGRA pictures). No software decoder: on
  an M1 or M2, sites keep sending H.264, as they did.

## Consequences
* On this M4, YouTube moved to 720p AV1 where it had sent 144p H.264.
* Startup still differs from Chrome: YouTube's first segments for us are
  144p H.264, before it switches to AV1; Chrome starts in AV1. YouTube
  decides that before measuring anything, so something it reads from the
  page differs. That is a separate investigation.
* Not yet: AV1 in progressive `<video src>` files (the `mp4` crate path),
  a software AV1 decoder for older Macs, HDR, VP9, Opus.
* No AV1 clip is in the test assets yet: no encoder is installed here
  (macOS has no AV1 encoder). The decode path is verified live on
  YouTube; a fixture would make it a unit test.
