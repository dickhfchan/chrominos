# ADR-0031: Media Source Extensions on the file players

Status: accepted (2026-12-10). Step 3 of the YouTube plan in ADR-0021.

## Context
ADR-0021 plays a media file: one URL, demuxed whole. YouTube offers that
for few videos. For the rest its player wants `MediaSource`: it fetches the
stream in pieces itself (separate video and sound streams, fragmented MP4)
and hands them to the browser with `SourceBuffer.appendBuffer`. Without
the interface the watch page shows a still picture and requests no media
(`watch?v=GrAPrgBuAB8`; the log named `MediaSource` and
`ManagedMediaSource` as missing).

## Decision
`chrominos-media::mse` adds a second source for the existing players: a
`Store` of track buffers that script fills, in place of a demuxed file.

* **Bytes in**: `Buffer::append` parses ISO BMFF itself (the `mp4` crate
  reads whole files, not fragments): an initialization segment (`moov`:
  `mdhd` timescale, `stsd` `avc1`/`avcC` or `mp4a`/`esds`, `trex`
  defaults) and media segments (`moof`: `tfhd`, `tfdt`, `trun`, then
  `mdat`). Boxes may arrive split across appends; what is incomplete
  waits. Samples are kept in decode order with times in microseconds;
  new samples replace those they overlap (MSE §3.5.8, coded frame
  processing, without splicing inside a frame).
* **Playing**: the same decode and sound threads, clock and frame queue as
  a file's player (`video_loop`, `sound_loop`). The clock runs only while
  every buffer holds the current time; ranges closer than 500 ms count as
  one (Chrome plays across small gaps too). Where it runs out the
  player reports `HAVE_CURRENT_DATA`, the element fires `waiting`, and
  playback goes on when more is appended. Decoding starts from the last
  sync sample at or before the time wanted.
* **Script side**: `MediaSource`, `SourceBuffer`, `SourceBufferList`,
  `URL.createObjectURL(mediaSource)`, and real `TimeRanges` for
  `buffered` and `seekable`. Appends complete in a task
  (`updatestart`, `update`, `updateend`); a parse error runs the append
  error algorithm (`error`, `updateend`, `endOfStream('decode')`).
* **What is claimed**: `MediaSource.isTypeSupported` answers yes for
  `video/mp4` with `avc1`/`avc3` and `audio/mp4` with `mp4a.40.2`, up to
  1920×1088 and 30 frames a second (the `width`, `height` and `framerate`
  parameters YouTube sends), and no for everything else (VP9, AV1, Opus,
  WebM, 4K, 60 fps). A site then offers what can be played.
  (Superseded in part by ADR-0039: like Chrome, the size, frame-rate and
  other parameters are no longer checked, and AV1 is offered on capable
  hardware.) This is the
  honest answer, not a disguise: no interface is present that does
  nothing.
* **Memory**: a buffer holds about 160 MiB; past that an append evicts
  whole groups of frames more than 10 s behind the play position (the
  coded frame eviction §3.5.13 allows).

Not done: `ManagedMediaSource`, `changeType` to another codec, append
windows that cut frames, `sequence` mode offsets, encrypted media, text
tracks, workers.

## Consequences
* YouTube videos served only through MSE play, with sound, seek and
  quality limited to H.264 at 1080p30.
* The parser is the engine's own and reads untrusted bytes: it is safe
  Rust, bounds-checked, and tested with segments made from the test clip
  (`write_fragmented_assets`), split at arbitrary points.
* Frames are still converted and drawn in software; the limit claimed in
  `isTypeSupported` reflects that.

## Alternatives considered
* **AVFoundation's `AVSampleBufferDisplayLayer`/`AVStreamDataParser`**:
  the platform's own MSE machinery, with hardware-composited frames, but a
  second player beside the file one, macOS-only in a larger way, and a
  layer the software compositor cannot draw over (the page's controls sit
  on top of the video).
* **Feeding appended bytes to the `mp4` crate**: it needs `Seek` over a
  complete file with sample tables; fragments have neither.
