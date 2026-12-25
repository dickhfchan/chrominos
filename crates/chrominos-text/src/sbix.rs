//! Bitmap colour glyphs from a font file's `sbix` table (Apple's colour
//! format: PNG images in strikes of fixed pixel sizes), read from the file
//! on demand (ADR-0074).
//!
//! Apple Color Emoji is about 190 MB, nearly all of it its `sbix` table.
//! Reading the whole file into memory for a few emoji, as other fonts are
//! read (ADR-0004), would cost that much for the life of the process. So a
//! face whose `sbix` table is large is loaded as a *stub*: a font file
//! built in memory from all its other tables (about 1 MB: `cmap`, `morx`,
//! `GSUB`, metrics), which shapes and measures as the real one does, plus
//! an [`SbixFile`] that knows where each strike's glyph images are in the
//! file and reads one image when a glyph is drawn. Decoded images are
//! cached by the rasteriser, in a bounded cache.
//!
//! Formats: `sbix` (Apple, version 1), with `png ` images and `dupe`
//! references; other image types are not drawn.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// A `sbix` table larger than this is read from the file on demand.
pub(crate) const LAZY_SBIX_BYTES: u32 = 4 << 20;

/// One glyph's image in a strike.
#[derive(Clone, Debug, PartialEq)]
pub struct RasterGlyph {
    /// The image file (PNG).
    pub png: Vec<u8>,
    /// The strike's size in pixels per em: the image is drawn scaled by
    /// `em / ppem`.
    pub ppem: u16,
    /// The size in px of the em the image is drawn for (the font size, or
    /// what the platform draws the face at for it).
    pub em: f32,
    /// How far below its place in the strike the image is drawn, in px.
    pub dy: f32,
    /// Where the image's left edge is from the glyph origin, in strike
    /// pixels.
    pub x: i16,
    /// Where the image's bottom edge is from the baseline, in strike
    /// pixels, up.
    pub y: i16,
}

/// A strike: its size and where its glyph records start.
struct Strike {
    ppem: u16,
    /// Offset of the strike in the file.
    at: u64,
    /// `numGlyphs + 1` offsets of the glyph records, from `at`.
    offsets: Vec<u32>,
}

/// The `sbix` table of a font file, read lazily.
pub struct SbixFile {
    path: PathBuf,
    /// Offset of the `sbix` table in the file, and its length.
    table: (u64, u32),
    glyphs: u16,
    strikes: OnceLock<Vec<Strike>>,
}

impl std::fmt::Debug for SbixFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SbixFile").field("path", &self.path).field("table", &self.table).finish_non_exhaustive()
    }
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes([*b.get(at)?, *b.get(at + 1)?, *b.get(at + 2)?, *b.get(at + 3)?]))
}

fn read_at(file: &mut File, at: u64, len: usize) -> Option<Vec<u8>> {
    file.seek(SeekFrom::Start(at)).ok()?;
    let mut buf = vec![0; len];
    file.read_exact(&mut buf).ok()?;
    Some(buf)
}

/// A table record of a face's table directory.
#[derive(Clone, Copy)]
struct Record {
    tag: [u8; 4],
    offset: u32,
    length: u32,
}

/// The face's sfnt version and table directory (`index` within a
/// collection).
fn directory(file: &mut File, index: u32) -> Option<(u32, Vec<Record>)> {
    let head = read_at(file, 0, 12)?;
    let start = if &head[0..4] == b"ttcf" {
        let n = be32(&head, 8)?;
        if index >= n {
            return None;
        }
        u64::from(be32(&read_at(file, 12 + 4 * u64::from(index), 4)?, 0)?)
    } else {
        0
    };
    let off = read_at(file, start, 12)?;
    let version = be32(&off, 0)?;
    let n = usize::from(be16(&off, 4)?);
    let dir = read_at(file, start + 12, n * 16)?;
    let records = (0..n)
        .filter_map(|i| {
            let r = &dir[i * 16..i * 16 + 16];
            Some(Record { tag: [r[0], r[1], r[2], r[3]], offset: be32(r, 8)?, length: be32(r, 12)? })
        })
        .collect();
    Some((version, records))
}

/// If the face `index` of the font file at `path` has a large `sbix`
/// table: a font file of its other tables, and the `sbix` table to read
/// images from. `None` for other fonts (they are read whole).
pub(crate) fn stub(path: &Path, index: u32) -> Option<(Vec<u8>, SbixFile)> {
    let mut file = File::open(path).ok()?;
    let (version, records) = directory(&mut file, index)?;
    let sbix = records.iter().find(|r| &r.tag == b"sbix" && r.length > LAZY_SBIX_BYTES)?;
    let keep: Vec<Record> = records.iter().filter(|r| &r.tag != b"sbix").copied().collect();
    // numGlyphs, from `maxp`.
    let maxp = keep.iter().find(|r| &r.tag == b"maxp")?;
    let glyphs = be16(&read_at(&mut file, u64::from(maxp.offset), 6)?, 4)?;
    // The sfnt: offset table, records (sorted by tag), then each table
    // at a 4-byte boundary. Checksums are not checked by the parser.
    let n = u16::try_from(keep.len()).ok()?;
    let mut out = Vec::new();
    out.extend_from_slice(&version.to_be_bytes());
    let entry_selector = 15 - n.max(1).leading_zeros() as u16;
    let search_range = (1u16 << entry_selector) * 16;
    for v in [n, search_range, entry_selector, n * 16 - search_range] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    let mut sorted = keep;
    sorted.sort_by_key(|r| r.tag);
    let mut at = 12 + 16 * u32::from(n);
    let mut placed = Vec::with_capacity(sorted.len());
    for r in &sorted {
        out.extend_from_slice(&r.tag);
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&at.to_be_bytes());
        out.extend_from_slice(&r.length.to_be_bytes());
        placed.push(at);
        at += r.length.next_multiple_of(4);
    }
    for r in &sorted {
        let data = read_at(&mut file, u64::from(r.offset), usize::try_from(r.length).ok()?)?;
        out.extend_from_slice(&data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    let table = (u64::from(sbix.offset), sbix.length);
    Some((out, SbixFile { path: path.to_path_buf(), table, glyphs, strikes: OnceLock::new() }))
}

impl SbixFile {
    fn strikes(&self) -> &[Strike] {
        self.strikes.get_or_init(|| self.read_strikes().unwrap_or_default())
    }

    fn read_strikes(&self) -> Option<Vec<Strike>> {
        let mut file = File::open(&self.path).ok()?;
        let (base, len) = self.table;
        let head = read_at(&mut file, base, 8)?;
        let n = usize::try_from(be32(&head, 4)?).ok()?.min(64);
        let offs = read_at(&mut file, base + 8, n * 4)?;
        let count = usize::from(self.glyphs) + 1;
        let mut strikes = Vec::with_capacity(n);
        for i in 0..n {
            let off = be32(&offs, i * 4)?;
            if off >= len {
                continue;
            }
            let at = base + u64::from(off);
            let data = read_at(&mut file, at, 4 + count * 4)?;
            let offsets = (0..count).filter_map(|g| be32(&data, 4 + g * 4)).collect();
            strikes.push(Strike { ppem: be16(&data, 0)?, at, offsets });
        }
        strikes.sort_by_key(|s| s.ppem);
        Some(strikes)
    }

    /// The strike sizes, smallest first.
    #[must_use]
    pub fn sizes(&self) -> Vec<u16> {
        self.strikes().iter().map(|s| s.ppem).collect()
    }

    /// The image of `glyph` for drawing at `ppem` pixels per em: from the
    /// smallest strike at least that large (the largest if none is), as
    /// Core Text picks the strike it scales down from.
    #[must_use]
    pub fn glyph(&self, glyph: u16, ppem: f32) -> Option<RasterGlyph> {
        let strikes = self.strikes();
        let strike = strikes.iter().find(|s| f32::from(s.ppem) >= ppem).or_else(|| strikes.last())?;
        let mut file = File::open(&self.path).ok()?;
        let mut glyph = glyph;
        // A `dupe` record names another glyph whose image to use.
        for _ in 0..4 {
            let g = usize::from(glyph);
            let (start, end) = (*strike.offsets.get(g)?, *strike.offsets.get(g + 1)?);
            if end <= start + 8 || end - start > 16 << 20 {
                return None;
            }
            let rec = read_at(&mut file, strike.at + u64::from(start), usize::try_from(end - start).ok()?)?;
            let x = i16::from_be_bytes([rec[0], rec[1]]);
            let y = i16::from_be_bytes([rec[2], rec[3]]);
            match &rec[4..8] {
                b"png " => return Some(RasterGlyph { png: rec[8..].to_vec(), ppem: strike.ppem, em: ppem, dy: 0.0, x, y }),
                b"dupe" => glyph = be16(&rec, 8)?,
                _ => return None,
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-face font file with a big `sbix` table holding two strikes
    /// (20 and 40 ppem) of three glyphs: glyph 1 an image, glyph 2 a
    /// `dupe` of it, glyph 0 nothing.
    fn sample() -> Vec<u8> {
        let png = b"\x89PNG-fake".to_vec();
        let strike = |ppem: u16| {
            let mut s = Vec::new();
            s.extend_from_slice(&ppem.to_be_bytes());
            s.extend_from_slice(&72u16.to_be_bytes());
            let rec1_len = 8 + png.len() as u32;
            let base = 4 + 4 * 4;
            for o in [base, base, base + rec1_len, base + rec1_len + 10] {
                s.extend_from_slice(&o.to_be_bytes());
            }
            s.extend_from_slice(&(-1i16).to_be_bytes());
            s.extend_from_slice(&(-5i16).to_be_bytes());
            s.extend_from_slice(b"png ");
            s.extend_from_slice(&png);
            s.extend_from_slice(&[0, 0, 0, 0]);
            s.extend_from_slice(b"dupe");
            s.extend_from_slice(&1u16.to_be_bytes());
            s
        };
        let (s20, s40) = (strike(20), strike(40));
        let mut sbix = Vec::new();
        sbix.extend_from_slice(&1u16.to_be_bytes());
        sbix.extend_from_slice(&1u16.to_be_bytes());
        sbix.extend_from_slice(&2u32.to_be_bytes());
        sbix.extend_from_slice(&16u32.to_be_bytes());
        sbix.extend_from_slice(&(16 + s20.len() as u32).to_be_bytes());
        sbix.extend_from_slice(&s20);
        sbix.extend_from_slice(&s40);
        sbix.resize(LAZY_SBIX_BYTES as usize + 16, 0);
        let mut maxp = vec![0, 0, 0x50, 0];
        maxp.extend_from_slice(&3u16.to_be_bytes());
        let tables: [(&[u8; 4], Vec<u8>); 2] = [(b"maxp", maxp), (b"sbix", sbix)];
        let mut out = vec![0, 1, 0, 0, 0, 2, 0, 32, 0, 1, 0, 0];
        let mut at = 12 + 16 * 2;
        for (tag, data) in &tables {
            out.extend_from_slice(*tag);
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&(at as u32).to_be_bytes());
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            at += data.len().next_multiple_of(4);
        }
        for (_, data) in &tables {
            out.extend_from_slice(data);
            out.resize(out.len().next_multiple_of(4), 0);
        }
        out
    }

    #[test]
    fn reads_glyph_images_from_the_strike_for_the_size() {
        let dir = std::env::temp_dir().join(format!("chrominos-sbix-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.ttf");
        std::fs::write(&path, sample()).unwrap();
        let (font, sbix) = stub(&path, 0).expect("a stub");
        // The stub keeps the other tables and drops `sbix`.
        assert!(font.len() < 200, "{}", font.len());
        assert_eq!(&font[12..16], b"maxp");
        assert_eq!(sbix.sizes(), [20, 40]);
        let g = sbix.glyph(1, 16.0).unwrap();
        assert_eq!((g.ppem, g.x, g.y, g.png.as_slice()), (20, -1, -5, &b"\x89PNG-fake"[..]));
        assert_eq!(sbix.glyph(1, 21.0).unwrap().ppem, 40);
        assert_eq!(sbix.glyph(1, 80.0).unwrap().ppem, 40, "the largest strike when none is large enough");
        assert_eq!(sbix.glyph(2, 16.0).unwrap().png, g.png, "dupe");
        assert_eq!(sbix.glyph(0, 16.0), None);
        assert_eq!(sbix.glyph(9, 16.0), None);
        std::fs::remove_dir_all(&dir).ok();
    }
}
