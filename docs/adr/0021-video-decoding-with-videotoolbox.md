# ADR-0021: Video decoding with VideoToolbox

Status: accepted (2026-12-07)

## Context
Chrominos had no media playback (FR-MEDIA-1: every source failed as
unsupported). Watching YouTube needs H.264 (or VP9/AV1) video, AAC or Opus
audio, Media Source Extensions and frame compositing. Step 1 of that plan
plays `<video src="….mp4">` with picture only.

YouTube's H.264 is High profile with B-frames (pictures stored out of
presentation order). We measured two decoders on a test clip made by
macOS's encoder (`scripts/make-test-clip.swift`: frame n draws n in binary,
so order errors show):

* **OpenH264** (the `openh264` crate; Cisco's C library behind a safe
  API, so no `unsafe` of ours, and portable): 60/60 frames in order for
  Baseline, but on High profile with B-frames 22 of 60 samples failed and
  the output was out of order. It cannot play YouTube's streams.
* **VideoToolbox** (macOS's decoder, which Chrome uses on macOS through
  `VTVideoDecodeAccelerator`): 60/60 frames, correct once ordered by
  presentation time, hardware-accelerated.

VideoToolbox is a C API. The `objc2-video-toolbox`, `objc2-core-media`,
`objc2-core-video` and `objc2-core-foundation` crates bind it, but their
calls are `unsafe`, and the workspace denies `unsafe_code` (ADR-0020: one
audited exception).

## Decision
* A new crate, `chrominos-media` (layer 2: it uses `gfx` bitmaps and `net`
  fetches; `chrominos-js` moves to layer 3 to use it), plays MP4/H.264:
  demuxing through the pure-Rust `mp4` crate, decoding through
  VideoToolbox, the clock and frame queue in safe Rust.
* Its module `videotoolbox` is the second audited exception: it carries
  `#![allow(unsafe_code)]`, every `unsafe` block has a `SAFETY` comment,
  and it exposes only a safe `Decoder` (parameter sets in, RGBA pictures
  out). Nothing else in the crate is `unsafe`.
* Decoding is synchronous on a per-player thread (one sample in, its
  picture out, in decoding order). The player orders pictures by
  presentation time and shows a frame only once every earlier-presented
  frame is decoded, so B-frames never show out of order.
* On other platforms the decoder is absent and every video fails as
  unsupported (as before); a portable decoder is future work.

## Consequences
* `<video>` plays MP4/H.264 on macOS, the platform the project targets
  and compares against Chrome on.
* `grep -rn 'allow(unsafe_code)' crates` now finds two exceptions:
  `mark_html_dda` (ADR-0020) and `chrominos-media/src/videotoolbox.rs`.
* Sound (step 2, 2026-12-07) needs no new `unsafe`: AAC is decoded by
  symphonia (pure Rust; it matches macOS's decoder to 133 dB) and played
  through cpal, whose platform calls are its own. The picture's clock
  leads; the sound follows it. Media Source Extensions and other codecs
  are later steps; each new platform call goes in this module or needs its
  own ADR.
* Files are read on demand (2026-12-16, FR-MEDIA-5): `file.rs` fetches
  ranges on a thread per player, and the sample tables come from `moov`
  without reading the samples. Closing a request is what limits it: the
  network layer reads multiplexed responses up to 32 MB ahead of their
  consumer (so that one stream cannot stall the connection), so a
  transfer merely left unread would not stop.
