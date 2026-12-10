# ADR-0028: AVIF and HEIC decoding with ImageIO

Status: accepted (2026-12-09)

## Context
YouTube serves its thumbnails as AVIF. The `image` crate's decoders the
project builds (PNG, JPEG, GIF, WebP, BMP, ICO) do not read it, so every
thumbnail stayed blank; the page shows an image only once it has loaded.
Chrome decodes AVIF itself with dav1d, an AV1 decoder in C and assembly.
Pure-Rust AV1 decoding (`rav1d`, a port of dav1d) is a large dependency
with `unsafe` throughout; the `image` crate's `avif-native` feature links
dav1d itself.

## Decision
On macOS, `Bitmap::decode` hands ISO media files (bytes 4..8 are `ftyp`)
to the system's ImageIO: a `CGImageSource` over the bytes, its first image
drawn into an 8-bit premultiplied sRGB RGBA bitmap context. That is the
pixel format `Bitmap` already holds, and drawing converts the image's
colour space to sRGB as Chrome's colour management does. Pictures over
64 megapixels are refused. If ImageIO cannot read the bytes, decoding
goes on to the `image` crate as before and fails there.

The calls are in one module, `gfx/src/imageio.rs`, the gfx crate's only
`unsafe` code (`#![allow(unsafe_code)]`, like ADR-0021's VideoToolbox
module), through the `objc2-image-io` and `objc2-core-graphics` bindings.
Each `unsafe` block states why it is sound.

Images scripts load (`new Image()`, `img.src = …`) decode with the same
`Bitmap::decode` (they called the `image` crate directly before), so every
format the page's own images have loads from script too.

## Consequences
* AVIF and HEIC images show on macOS; the decoder is the system's, kept up
  to date by the OS, and nothing is added to the binary.
* The decoded pixels are the system's, not dav1d's: differences of a level
  or two against Chrome are possible in lossy pictures.
* Animated AVIF shows its first frame.
* Other platforms do not decode AVIF until a decoder is chosen for them.

## Alternatives considered
* **`image` with `avif-native`** (dav1d): Chrome's own decoder, but a C
  library to build and link on every platform.
* **`rav1d`**: no C toolchain, but a very large `unsafe` dependency.
* **Asking servers for other formats** (leaving `image/avif` out of
  `Accept`): the header must stay Chrome's, and YouTube's thumbnail URLs
  name the format themselves.
