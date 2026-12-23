# ADR-0078: Font files are mapped, not read

Status: accepted (2026-12-22)

## Context
`FontContext::load` copied every font file it used into memory and kept
the copy for the process lifetime (fonts are interned, ADR-0004). The
fallback fonts are loaded ahead of first use (CJK, emoji, symbols:
PingFang, Hiragino, Apple SD Gothic Neo, Arial Unicode MS, …), so every
process held their whole files, hundreds of megabytes, of which a page
uses a few glyphs. ADR-0077 measured this and left it open because the
change needs `unsafe` (NFR-SAFE-1).

Mapping a file is `unsafe` in Rust because the file can change under the
map: bytes the program already checked can change, and a file truncated
in place makes the next read of a vanished page fault (`SIGBUS`), which
ends the process.

## Decision
* The project allows one more `unsafe` call (decided 2026-12-22):
  `map_font_file` in `chrominos-text` maps a font file read-only with
  `memmap2::Mmap::map`, under `#[allow(unsafe_code)]`. The map is never
  unmapped; faces borrow it as `&'static [u8]` like the copies before.
* Only regular files are mapped. A file that cannot be mapped, and fonts
  not from a file, are read as before.

The risk accepted: a font file changed in place while Chrominos runs.
System fonts sit on the sealed, read-only system volume; installers and
font updates replace a file (a new inode, which the map does not see),
and do not rewrite it in place.

## Consequences
* A process's footprint no longer counts its font files: the system
  pages in the glyphs used, as clean pages it can drop and read again. A
  page of CJK, emoji and symbol text peaked at 378 MB, now 110 MB.
* A font file truncated in place while mapped ends the process.

## Verification
`font_files_are_mapped_not_read` (chrominos-text) loads the fallback
fonts and checks nothing was read into memory and the mapped bytes are
the file's; `vmmap -summary` on a local page.
