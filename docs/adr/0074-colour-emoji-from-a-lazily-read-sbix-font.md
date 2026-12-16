# ADR-0074: Colour emoji from a lazily read `sbix` font

* Status: accepted
* Date: 2026-12-14

## Context
Emoji were drawn as tofu boxes. Fallback went character by character
through a list of text fonts, none of which has emoji glyphs, and the
glyph rasteriser drew outlines only. Pages are full of emoji: YouTube
titles and comments, Facebook posts, X.

On macOS the emoji font is Apple Color Emoji, a 190 MB TrueType file
whose glyphs are PNG images in an `sbix` table (about 189 MB of it), with
strikes from 20 to 160 pixels per em. Its sequences (ZWJ families, skin
tones, flags, keycaps) are ligatures in GSUB and `morx`. Elsewhere the
emoji fonts are COLR/CPAL (Segoe UI Emoji, newer Noto Color Emoji) or
CBDT (older Noto).

Fonts are loaded into memory whole (fontdb's shared memory maps are
`unsafe`, which NFR-SAFE-1 rules out). Loading this font that way would
cost 190 MB per process, and decoding its images freely would cost more.

Measured in Chrome 159 on macOS, Core Text does not draw Apple Color
Emoji at the font size. It draws it 1.25 times larger up to 16px, at
`size / 2 + 12` px from 16 to 24px, and at its size from 24px up. A 16px
emoji is 20px wide and its line is 26px tall. The images sit an eighth of
an em lower than their strikes place them, and the extra size grows them
about their middle. Advances are whole pixels.

## Decision
* **Fallback by grapheme cluster** (UAX #29, `unicode-segmentation`). A
  cluster with emoji presentation (`unicode-properties`: emoji-default
  characters, VS16, ZWJ and modifier sequences, flag pairs, keycaps) goes
  to the emoji font first. The modifier bases `☝ ⛹ ✌ ✍` use the primary
  font if it has them and the emoji font if not, as Chrome does.
  Text-presentation characters (`❤ ☺ © ®`) stay with text fonts. A
  cluster goes to the first font that covers all of it, so a sequence
  reaches rustybuzz whole and the font's GSUB/`morx` makes it one glyph.
* **A stub font with the images read on demand.** A file over 16 MB whose
  `sbix` table is over 4 MB is loaded as a rebuilt sfnt holding every
  table except `sbix` (about 1 MB for Apple Color Emoji), which is enough
  for cmap, metrics and shaping. The `sbix` strikes' glyph offsets are
  read when the first image is needed (about 100 KB). A glyph's PNG is
  read from the file when it is first drawn (the file is opened, seeked
  and read; there is no memory map), from the smallest strike at or
  above the size it is drawn at (else the largest), following `dupe`
  records.
* **Image glyphs in the glyph cache.** A colour glyph is cached as a
  premultiplied pixmap beside the masks. A strike image is decoded once,
  then scaled to the size (area-averaged when shrinking, bilinear when
  growing). A COLR glyph is painted with tiny-skia through ttf-parser's
  COLR painter (v0 layers, v1 paint graph). Colour entries have their own
  32 MiB budget, and when it is exceeded they are all dropped (they
  re-decode on demand). The CPU painter composites the pixels faded by the
  text's alpha. The GPU painter draws them as an image quad.
* **Core Text's sizing on macOS.** On macOS the emoji face's advances,
  metrics and images use the size Core Text draws it at (above), so
  lines and widths match Chrome. Other platforms use the font size.

## Consequences
* ❤️, families, flags and keycaps are drawn in colour with Chrome's
  advances and line heights (`emoji_metrics_match_chrome`, `131-emoji`).
  Resident cost is about 1 MB for the font plus at most 32 MiB of
  decoded glyphs.
* A glyph image is read with file I/O on the paint path the first time
  it is drawn at a size (cached after that).
* Not yet: COLR sweep gradients are drawn flat in their middle colour.
  COLR glyphs use black for the foreground colour, because the cache key
  has no colour. Fonts that are not stubbed (CBDT, small `sbix` fonts) get
  their images through ttf-parser, PNG only.
