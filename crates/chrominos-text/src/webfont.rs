//! Web fonts: decoding downloaded font files and the per-document set of
//! `@font-face` families (Blink's `FontFaceSet` / `CSSFontSelector`).
//!
//! Faces are loaded into the process-wide [`FontContext`](crate::FontContext)
//! (their bytes are interned like system fonts, ADR-0004), but the *names*
//! are scoped to a [`WebFonts`] set owned by one document, so two pages can
//! each define their own `iconfont`.

use crate::FaceId;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// What became of each `@font-face` source URL the engine fetched for
/// rendering (true: it loaded as a font), and the named families text
/// asked for with web fonts in reach, each with the weight and style
/// asked. Scripts read both to tell which of a document's CSS-connected
/// faces are loaded (CSS Font Loading 3 §2.1: a face loads when text
/// uses it). Both are process-wide, so a font another page used counts
/// here too.
static SOURCES: Mutex<Option<HashMap<String, bool>>> = Mutex::new(None);
static REQUESTS: Mutex<Option<HashSet<(String, u16, bool)>>> = Mutex::new(None);

/// Records whether the engine's fetch of font `url` gave a usable font.
pub fn note_source(url: &str, loaded: bool) {
    if let Ok(mut m) = SOURCES.lock() {
        m.get_or_insert_with(HashMap::new).insert(url.to_owned(), loaded);
    }
}

/// Whether the engine fetched font `url` (`Some(true)`: it loaded).
#[must_use]
pub fn source_state(url: &str) -> Option<bool> {
    SOURCES.lock().ok()?.as_ref()?.get(url).copied()
}

/// Records that text asked for `family` at `weight` and style.
pub(crate) fn note_request(family: &str, weight: u16, italic: bool) {
    if let Ok(mut s) = REQUESTS.lock() {
        s.get_or_insert_with(HashSet::new).insert((family.to_lowercase(), weight, italic));
    }
}

/// The families text has asked for (lower-cased), with weight and style.
#[must_use]
pub fn requests() -> Vec<(String, u16, bool)> {
    REQUESTS.lock().ok().and_then(|s| s.as_ref().map(|s| s.iter().cloned().collect())).unwrap_or_default()
}

/// Container formats recognised by [`decode_font`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontFormat {
    /// TrueType or OpenType (`sfnt`), used as is.
    Sfnt,
    /// WOFF 1.0: zlib-compressed tables.
    Woff,
    /// WOFF 2.0 (Brotli and transformed tables): not supported yet.
    Woff2,
}

/// Sniffs the container format from the file signature.
#[must_use]
pub fn sniff_format(data: &[u8]) -> Option<FontFormat> {
    match data.get(..4)? {
        [0, 1, 0, 0] | b"OTTO" | b"true" | b"ttcf" => Some(FontFormat::Sfnt),
        b"wOFF" => Some(FontFormat::Woff),
        b"wOF2" => Some(FontFormat::Woff2),
        _ => None,
    }
}

/// Whether a `format()` hint names a format we can decode (CSS Fonts 4
/// §4.3: sources with unsupported formats are skipped without download).
#[must_use]
pub fn supports_format_hint(hint: &str) -> bool {
    matches!(
        hint,
        "truetype" | "opentype" | "woff" | "woff2" | "truetype-variations" | "opentype-variations" | "woff-variations" | "woff2-variations"
    )
}

/// Turns a downloaded font file into `sfnt` bytes, or `None` if the format
/// is unsupported or the file is malformed.
#[must_use]
pub fn decode_font(data: &[u8]) -> Option<Vec<u8>> {
    match sniff_format(data)? {
        FontFormat::Sfnt => Some(data.to_vec()),
        FontFormat::Woff => decode_woff(data),
        // WOFF 2.0 (W3C WOFF2): Brotli and the glyf/loca/hmtx transforms,
        // undone by the `wuff` crate. What Google Fonts serves Chrome.
        FontFormat::Woff2 => wuff::decompress_woff2(data).ok(),
    }
}

fn be16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(d.get(at..at + 2)?.try_into().ok()?))
}

fn be32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

/// Decodes WOFF 1.0 (W3C WOFF §3–5) back into the original `sfnt`.
fn decode_woff(d: &[u8]) -> Option<Vec<u8>> {
    let flavor = be32(d, 4)?;
    let num_tables = be16(d, 12)?;
    let n = usize::from(num_tables);
    let mut tables = Vec::with_capacity(n);
    for i in 0..n {
        let e = 44 + i * 20;
        let tag = be32(d, e)?;
        let offset = be32(d, e + 4)? as usize;
        let comp_len = be32(d, e + 8)? as usize;
        let orig_len = be32(d, e + 12)? as usize;
        let checksum = be32(d, e + 16)?;
        let raw = d.get(offset..offset.checked_add(comp_len)?)?;
        let data = if comp_len < orig_len {
            let out = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(raw, orig_len).ok()?;
            (out.len() == orig_len).then_some(out)?
        } else if comp_len == orig_len {
            raw.to_vec()
        } else {
            return None;
        };
        tables.push((tag, checksum, data));
    }
    // sfnt offset table + table records, then 4-byte aligned table data.
    let entry_selector = 15 - num_tables.max(1).leading_zeros() as u16; // floor(log2(n))
    let search_range = (1u16 << entry_selector) * 16;
    let mut out = Vec::new();
    out.extend_from_slice(&flavor.to_be_bytes());
    out.extend_from_slice(&num_tables.to_be_bytes());
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&entry_selector.to_be_bytes());
    out.extend_from_slice(&(num_tables * 16 - search_range).to_be_bytes());
    let mut offset = 12 + n * 16;
    for (tag, checksum, data) in &tables {
        out.extend_from_slice(&tag.to_be_bytes());
        out.extend_from_slice(&checksum.to_be_bytes());
        out.extend_from_slice(&u32::try_from(offset).ok()?.to_be_bytes());
        out.extend_from_slice(&u32::try_from(data.len()).ok()?.to_be_bytes());
        offset += data.len().next_multiple_of(4);
    }
    for (_, _, data) in &tables {
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    Some(out)
}

/// One `@font-face` rule's loaded face.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WebFace {
    face: FaceId,
    weight: (u16, u16),
    italic: bool,
}

/// The `@font-face` families of one document.
#[derive(Debug)]
pub struct WebFonts {
    id: u64,
    families: HashMap<String, Vec<WebFace>>,
}

impl Default for WebFonts {
    fn default() -> Self {
        Self::new()
    }
}

impl WebFonts {
    /// An empty set with a process-unique id (used in selection caches).
    #[must_use]
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self { id: NEXT.fetch_add(1, Ordering::Relaxed), families: HashMap::new() }
    }

    /// Process-unique identity of this set.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Whether no family is defined.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.families.is_empty()
    }

    /// Adds a loaded face under `family` (matched case-insensitively, CSS
    /// Fonts 4 §5.1).
    pub fn add(&mut self, family: &str, face: FaceId, weight: (u16, u16), italic: bool) {
        self.families.entry(family.to_lowercase()).or_default().push(WebFace { face, weight, italic });
    }

    /// The face of `family` that best matches `weight` and style
    /// (CSS Fonts 4 §5.2 steps 4b–4d), or `None` if the family is not
    /// defined here. Later rules win ties, as in Blink.
    #[must_use]
    pub fn select(&self, family: &str, weight: u16, italic: bool) -> Option<FaceId> {
        let faces = self.families.get(&family.to_lowercase())?;
        let style_ok: Vec<&WebFace> = if faces.iter().any(|f| f.italic == italic) {
            faces.iter().filter(|f| f.italic == italic).collect()
        } else {
            faces.iter().collect()
        };
        style_ok.into_iter().rev().min_by_key(|f| weight_distance(weight, f.weight)).map(|f| f.face)
    }
}

/// Sort key of a face's weight range for a desired weight (smaller is
/// better), per CSS Fonts 4 §5.2 step 4d.
fn weight_distance(w: u16, (lo, hi): (u16, u16)) -> (u8, u16) {
    if (lo..=hi).contains(&w) {
        return (0, 0);
    }
    let above = w < lo;
    let (near, gap) = if above { (lo, lo - w) } else { (hi, w - hi) };
    let tier = match (w, above) {
        (400..=500, true) if near <= 500 => 1,
        (400..=500, false) => 2,
        (400..=500, true) => 3,
        (0..400, false) | (501.., true) => 1,
        _ => 2,
    };
    (tier, gap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weight_matching_follows_css_fonts_4() {
        let mut w = WebFonts::new();
        let (f300, f600, f400_700) = (FaceId(1), FaceId(2), FaceId(3));
        w.add("X", f300, (300, 300), false);
        w.add("X", f600, (600, 600), false);
        assert_eq!(w.select("x", 400, false), Some(f300), "400 looks up to 500, then down");
        assert_eq!(w.select("x", 500, false), Some(f300));
        assert_eq!(w.select("x", 550, false), Some(f600), "above 500 looks up first");
        assert_eq!(w.select("x", 350, false), Some(f300), "below 400 looks down first");
        assert_eq!(w.select("x", 200, false), Some(f300));
        w.add("X", f400_700, (400, 700), false);
        assert_eq!(w.select("X", 650, false), Some(f400_700), "inside a range");
        assert_eq!(w.select("y", 400, false), None);
    }

    #[test]
    fn style_matching_prefers_requested_style() {
        let mut w = WebFonts::new();
        w.add("X", FaceId(1), (400, 400), false);
        w.add("X", FaceId(2), (700, 700), true);
        assert_eq!(w.select("X", 400, true), Some(FaceId(2)));
        assert_eq!(w.select("X", 700, false), Some(FaceId(1)));
    }

    #[test]
    fn sniffs_formats() {
        assert_eq!(sniff_format(b"wOFF...."), Some(FontFormat::Woff));
        assert_eq!(sniff_format(b"wOF2...."), Some(FontFormat::Woff2));
        assert_eq!(sniff_format(&[0, 1, 0, 0, 9]), Some(FontFormat::Sfnt));
        assert_eq!(sniff_format(b"<htm"), None);
        assert!(decode_font(b"wOF2xxxxxxxx").is_none());
    }

    #[test]
    fn woff_round_trip() {
        // Wrap a system font's tables in WOFF (compressing each) and check
        // decoding restores the same tables.
        let db = {
            let mut db = fontdb::Database::new();
            db.load_system_fonts();
            db
        };
        let Some(face) = db.faces().find(|f| matches!(f.source, fontdb::Source::File(ref p) if p.extension().is_some_and(|e| e == "ttf")))
        else {
            return; // no plain TTF installed
        };
        let sfnt = db.with_face_data(face.id, |d, _| d.to_vec()).unwrap();
        let woff = encode_woff_for_test(&sfnt);
        let decoded = decode_font(&woff).expect("decodes");
        let a = ttf_parser::Face::parse(&sfnt, 0).unwrap();
        let b = ttf_parser::Face::parse(&decoded, 0).expect("valid sfnt");
        assert_eq!(a.number_of_glyphs(), b.number_of_glyphs());
        assert_eq!(a.units_per_em(), b.units_per_em());
        assert_eq!(a.glyph_index('A'), b.glyph_index('A'));
    }

    fn encode_woff_for_test(sfnt: &[u8]) -> Vec<u8> {
        let n = usize::from(be16(sfnt, 4).unwrap());
        let mut dir = Vec::new();
        let mut body = Vec::new();
        let data_start = 44 + n * 20;
        for i in 0..n {
            let r = 12 + i * 16;
            let (tag, sum, off, len) = (
                be32(sfnt, r).unwrap(),
                be32(sfnt, r + 4).unwrap(),
                be32(sfnt, r + 8).unwrap() as usize,
                be32(sfnt, r + 12).unwrap() as usize,
            );
            let raw = &sfnt[off..off + len];
            let comp = miniz_oxide::deflate::compress_to_vec_zlib(raw, 6);
            let stored: &[u8] = if comp.len() < raw.len() { &comp } else { raw };
            for v in [
                tag,
                u32::try_from(data_start + body.len()).unwrap(),
                u32::try_from(stored.len()).unwrap(),
                u32::try_from(len).unwrap(),
                sum,
            ] {
                dir.extend_from_slice(&v.to_be_bytes());
            }
            body.extend_from_slice(stored);
            body.resize(body.len().next_multiple_of(4), 0);
        }
        let mut out = b"wOFF".to_vec();
        out.extend_from_slice(&sfnt[0..4]);
        out.extend_from_slice(&u32::try_from(data_start + body.len()).unwrap().to_be_bytes());
        out.extend_from_slice(&u16::try_from(n).unwrap().to_be_bytes());
        out.resize(44, 0);
        out.extend_from_slice(&dir);
        out.extend_from_slice(&body);
        out
    }
}
