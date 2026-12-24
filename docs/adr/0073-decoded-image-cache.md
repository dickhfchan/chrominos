# ADR-0073: A decoded-image cache with a byte budget

* Status: accepted
* Date: 2026-12-14

## Context
A window with a long-scrolled Facebook feed, a YouTube watch page and an
Amazon product page reached a 13 GB footprint in 18 minutes, and macOS
swapped 8 GB. `heap` showed 11 GB of plain malloc blocks, the largest
size classes whole decoded bitmaps: 311 × 1080×1350 RGBA, 258 ×
1080×1080, 190 × 1280×960, 197 × 1280×720.

Every image a document ever had was kept decoded for the document's
lifetime: `chrominos_gfx::Bitmap` owned its pixels, and each `<img>`,
`url()` image and poster held its `Arc<Bitmap>` in the engine's `Images`
and in the display list. Images script loaded (all of a feed's) were worse:
decoded into a `Bitmap`, copied into a pixmap for `drawImage`, copied into
the document (`Document::images`, as RGBA bytes) and copied again into a
`Bitmap` for paint: three decoded copies each, about 17 MB per 1080×1350
picture. Every bitmap also kept a copy scaled to the size it was last
drawn at. A local feed of 1080×1350 PNGs scrolled at 3,000 px/s grew 14 GB
in 195 s (794 images).

Chrome keeps the encoded bytes and decodes at raster time into a bounded
cache: `cc::SoftwareImageDecodeCache` / `GpuImageDecodeCache` (budgets of
128–256 MB on desktop, LRU), so an image off screen beyond the pre-raster
margin is not decoded, and one evicted is decoded again when it comes
back. Background renderers drop their decoded images and tiles.

## Decision
* **Discardable bitmaps.** `Bitmap::decode_discardable` (and
  `from_svg_intrinsic_discardable`) decode the image once, so a corrupt one
  is still broken at load, keep its encoded bytes (`Arc<[u8]>`), and leave
  the pixels to the cache. A bitmap knows its size without its pixels, so
  layout and paint need nothing else. `Bitmap::pixels()` returns the
  pixels borrowed (a bitmap that owns them: canvases, video frames,
  rendered inline SVG) or shared with the cache (`Pixels`, `Arc` inside),
  decoding again on a miss (once, under a per-bitmap lock, if raster bands
  on several threads draw it at once). Every web image is discardable: the
  engine's `<img>`, `url()` and poster loads and script-loaded images.
* **One process-wide LRU (`chrominos_gfx::image_cache`).** Entries are a
  bitmap's decoded pixels or its copy scaled to the drawn size (the scaled
  copy of any bitmap, owned or not). Drawing touches the entry; an insert
  over the budget evicts the least recently drawn entries (never the one
  being inserted). Images not drawn (far off screen, or in a hidden tab)
  are the ones that go. A bitmap dropped removes its entries. The budget is
  256 MiB (`CHROMINOS_IMAGE_CACHE_MB` overrides it). The raster draws a
  scaled image from its scaled copy without touching the full-size pixels,
  so those age out first: drawn smaller than it is, an image costs about
  its drawn size (the effect of Chrome's decode-at-scale, without a
  scaled decoder).
* **One copy of script images.** The script context's decoded image is a
  discardable `Arc<Bitmap>`; the document carries that same `Arc`
  (`chrominos_dom::ScriptImage`, as `dyn Any` so the DOM crate stays free of
  graphics), and the engine paints it. `drawImage` takes the cache's pixels.
* **Background tabs.** When another tab is shown,
  `Browser::background_hidden_tabs` asks the page sent to the background
  to `discard_decoded_images`: its images' and frames' images' decoded
  pixels and scaled copies go. Shown again, it decodes what it draws.
* **GPU textures.** The GPU rasteriser's image textures are keyed by the
  bitmap (or scaled copy) instead of the pixels' address, so a kept texture
  does not need the decoded pixels, and kept within 256 MiB, least
  recently drawn first, besides the 120-frame expiry.
* **MSE buffers** (with this change, not part of the cache): each
  `SourceBuffer` holds at most Chrome's limits, 150 MB of video and 12 MB
  of audio. `appendBuffer` runs the coded frame eviction algorithm (MSE
  §3.5.13) first, as Chrome's `GarbageCollectIfNeeded`: groups of pictures
  played before the current one, oldest first, then those furthest ahead;
  if the append still does not fit it throws `QuotaExceededError`.

## Consequences
* The feed above: 14 GB at 794 images before, about 0.8 GB at 674 images
  after, growing only with the encoded bytes, the bounded HTTP memory cache
  and the MSE buffer. Decoded pixels never exceed the budget
  (T `scrolling_hundreds_of_large_images_stays_within_the_budget`: 300
  images of 3 MB in a 32 MB budget, scrolled down and back, each painting
  its own colour).
* An image scrolled back after eviction is decoded again on the raster
  thread that draws it: a large JPEG costs a few milliseconds there, as in
  Chrome when its budget is exceeded. Images are still decoded once at load
  (to detect broken ones and get their size), so a page with more image
  bytes than the budget decodes some twice.
* Not done: decoding at the drawn size (the scaled copy is made from a full
  decode), animated images (first frame only, as before), a time-based
  purge of idle entries, and memory-pressure notifications from the system.
