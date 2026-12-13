# ADR-0054: Create QR code

* Status: accepted
* Date: 2026-12-12

## Context
Chrome's ⋮ › Cast, save, and share › Create QR code opens a bubble
under the end of the omnibox titled "Scan QR code". It has:
* the page's URL as a QR code, drawn with round dots and rounded
  finder patterns;
* the URL in an editable field (the code follows as you type);
* Copy (the image) and Download (`qrcode_<host>.png` into the download
  folder, listed in Downloads).

Chrominos had no QR encoder. The workspace has no QR crate, and adding
one means a download.

## Decision
* **Encoder** (`chrominos_ui::qr`). The text is encoded in byte mode at
  error correction level M, at the smallest version from 5 up that
  holds it. Chrome also starts at 5, so short URLs give same-sized
  codes. The steps follow ISO/IEC 18004:
  * Reed-Solomon over GF(256) with 0x11D;
  * the level-M block table for versions 1–40;
  * interleaving;
  * function patterns, and version information from version 7;
  * zig-zag placement;
  * the eight masks scored with the standard's penalty rules, the
    lowest one kept;
  * BCH-coded format bits.

  Texts over 2,000 bytes (Chrome's limit) make no code. The bubble then
  says the URL is too long, and Copy and Download are disabled.
* **Drawing** (`qr::paint`): data modules as round dots, finder
  patterns as rounded rings around rounded squares, a 4-module quiet
  zone, as Chrome draws them. Chrome's dino in the centre is not drawn.
* **Bubble** (`qr_bubble.rs`): 320 px wide, under the star. It holds
  the title, close, a 240 px code, the field, and Copy and Download.
  * The field takes the keyboard once clicked.
  * Esc, close, or a click elsewhere closes the bubble.
* **Copy** puts the PNG on the pasteboard (`NSPasteboard`,
  `public.png`; arboard's image support would mean new crates).
* **Download** writes the image (10 px a module) as `qrcode_<host>.png`
  in the download folder, with a unique name. It is listed as a
  finished download (`downloads::save_generated`).

## Consequences
* Codes are checked by decoding: macOS's CoreImage QR detector reads
  the bubble's code, and sixteen lengths up to 2,000 characters
  (versions 5 to 37), back to their text.
* Chrome's dino centre image is not drawn. Its exact module geometry
  and the "too long" wording were not measured against Chrome.
