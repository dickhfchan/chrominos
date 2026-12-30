//! # chrominos-text
//!
//! Fonts and text shaping — the counterpart of Blink's
//! `platform/fonts` (font selection, `SimpleFontData` metrics, `HarfBuzzShaper`).
//!
//! * **Discovery & matching** — [`fontdb`] scans system fonts and implements
//!   the CSS font-matching algorithm (family list, weight, style).
//! * **Metrics** — [`FontMetrics`] reproduces Blink's rounding rules so that
//!   `line-height: normal` and baselines land on the same pixels as Chromium.
//! * **Shaping** — [`rustybuzz`], a Rust port of HarfBuzz (the shaper Chromium
//!   uses), provides kerning, ligatures and complex scripts.
//! * **Outlines** — glyph outlines are exposed through
//!   [`ttf_parser::OutlineBuilder`] so the graphics layer can rasterise them.
//!
//! Font data is loaded lazily and interned for the life of the process (see
//! ADR-0004); [`FontContext::global`] gives the shared instance.

mod emoji;
mod platform;
pub mod sbix;
pub mod webfont;

pub use sbix::RasterGlyph;
pub use ttf_parser::colr::{self, Painter};
pub use ttf_parser::{GlyphId, RgbaColor, Transform as FontTransform};
pub use webfont::WebFonts;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock};

pub use ttf_parser::OutlineBuilder;

/// A font family request, mirroring CSS `font-family` entries.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FamilyName {
    /// A specific family, e.g. `"Helvetica Neue"`.
    Named(String),
    /// `serif` (Chromium's "standard" font).
    Serif,
    /// `sans-serif`
    SansSerif,
    /// `monospace`
    Monospace,
    /// `cursive`
    Cursive,
    /// `fantasy`
    Fantasy,
    /// `system-ui`
    SystemUi,
}

/// Handle to a loaded face within a [`FontContext`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FaceId(u32);

/// A face at a given pixel size — what layout and paint pass around.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font {
    /// The primary face.
    pub face: FaceId,
    /// Size in CSS px (the em size).
    pub size: f32,
}

/// Vertical metrics in CSS px, rounded the way Blink rounds them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontMetrics {
    /// Distance from baseline to the top of the em box (positive, rounded).
    pub ascent: f32,
    /// Distance from baseline to the bottom (positive, rounded).
    pub descent: f32,
    /// Extra leading recommended by the font (rounded).
    pub line_gap: f32,
    /// `ascent + descent + line_gap`: the used value of `line-height: normal`.
    pub line_spacing: f32,
    /// Height of lowercase `x`.
    pub x_height: f32,
    /// Distance below the baseline to the top of an underline.
    pub underline_offset: f32,
    /// Underline / strike-through thickness.
    pub underline_thickness: f32,
}

/// One positioned glyph in a [`ShapedRun`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapedGlyph {
    /// Face the glyph id belongs to (differs from the primary on fallback).
    pub face: FaceId,
    /// Glyph id within `face`.
    pub glyph_id: u16,
    /// Pen x position relative to the run start, in px.
    pub x: f32,
    /// Vertical offset (positive = up), in px.
    pub y_offset: f32,
    /// Horizontal advance, in px.
    pub advance: f32,
    /// Byte offset of the source cluster in the shaped string.
    pub cluster: u32,
}

/// The result of shaping a string with one [`Font`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShapedRun {
    /// Glyphs in visual order (LTR only for now).
    pub glyphs: Vec<ShapedGlyph>,
    /// Total advance width in px.
    pub width: f32,
}

struct LoadedFace {
    family: String,
    hb: rustybuzz::Face<'static>,
    /// Whether Blink's macOS ascent adjustment applies (Times, Helvetica,
    /// Courier): see [`FontContext::metrics`].
    mac_ascent_hack: bool,
    /// The macOS system font (SF): its optical-size axis and its tracking
    /// table follow the font size, as Core Text applies them for Chrome.
    optical: bool,
    /// The font file and the face's index in it, for hinting; `None` for
    /// instances of variable fonts, which are drawn unhinted.
    source: Option<(&'static [u8], u32)>,
    /// A face loaded without its large `sbix` table (Apple Color Emoji):
    /// where to read its glyph images from (ADR-0074).
    sbix: Option<Arc<sbix::SbixFile>>,
}

/// A font file's bytes: mapped from the file, or read into memory.
enum FontBytes {
    Mapped(memmap2::Mmap),
    Read(Vec<u8>),
}

impl FontBytes {
    /// The bytes, kept for the process lifetime (fonts are interned,
    /// ADR-0004).
    fn keep(self) -> &'static [u8] {
        match self {
            FontBytes::Mapped(m) => Box::leak(Box::new(m)),
            FontBytes::Read(v) => Box::leak(v.into_boxed_slice()),
        }
    }
}

/// Maps a font file (ADR-0078): the fallback fonts are hundreds of
/// megabytes, of which a page uses a few glyphs, so the system pages in
/// only those instead of the process holding a copy of every file.
/// `None` when the file cannot be mapped (it is read instead).
#[allow(unsafe_code)]
fn map_font_file(path: &std::path::Path) -> Option<memmap2::Mmap> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    // SAFETY: the map is read-only and outlives every face made from it
    // (it is never unmapped). Font files are not changed in place: system
    // fonts sit on the sealed system volume, and installers and font
    // updates replace a file (a new inode, while the map keeps the old
    // one). A file truncated in place while mapped would fault on the
    // next read of its glyphs; ADR-0078 accepts that risk.
    unsafe { memmap2::Mmap::map(&file) }.ok()
}

impl LoadedFace {
    /// The size the face is drawn at for a font size of `size` px. Core
    /// Text draws Apple Color Emoji larger at small sizes: a quarter
    /// larger up to 16px, then `size / 2 + 12` up to 24px, where it is
    /// drawn at its size (measured in Chrome on macOS: 20px wide at 16px,
    /// 21 at 18px, 22 at 20px, 24 at 24px). The emoji's advance, image and
    /// line metrics all follow.
    fn em(&self, size: f32) -> f32 {
        if self.sbix.is_none() || !cfg!(target_os = "macos") {
            return size;
        }
        if size <= 16.0 {
            size * 1.25
        } else if size < 24.0 {
            size / 2.0 + 12.0
        } else {
            size
        }
    }

    /// Units per em from the `head` table (rustybuzz shadows this with an
    /// `i32` accessor, so go through ttf-parser explicitly).
    fn upem(&self) -> u16 {
        ttf_parser::Face::units_per_em(&self.hb)
    }
}

#[derive(Default)]
struct Inner {
    faces: Vec<Arc<LoadedFace>>,
    by_db_id: HashMap<fontdb::ID, FaceId>,
    data_by_path: HashMap<PathBuf, &'static [u8]>,
    /// Bytes of font files read into memory rather than mapped.
    read_bytes: usize,
    /// Keyed by the [`WebFonts`] id too (0 = none).
    query_cache: HashMap<(Vec<FamilyName>, u16, bool, u64), FaceId>,
    /// Downloaded faces by content hash, so re-loads share one face.
    web_faces: HashMap<u64, FaceId>,
    shape_cache: HashMap<(FaceId, u32, String), Arc<ShapedRun>>,
    /// The system font's instances by weight and italic (`None`: the
    /// font file is not there).
    system_faces: HashMap<(u16, bool), Option<FaceId>>,
    /// Instances of variable faces at a weight.
    instances: HashMap<(FaceId, u16), FaceId>,
    /// An optical face at a size (bits of the px size).
    sized: HashMap<(FaceId, u32), Arc<rustybuzz::Face<'static>>>,
    fallback_cache: HashMap<(FaceId, char), FaceId>,
    /// The emoji font (Apple Color Emoji on macOS), once looked for.
    emoji_face: Option<Option<FaceId>>,
    /// Hinting instances by face and px size (bits); `None` where the face
    /// cannot be hinted.
    hinters: HashMap<(FaceId, u32), Option<Arc<skrifa::outline::HintingInstance>>>,
}

/// Font database plus caches for selection, shaping and fallback.
///
/// All methods take `&self`; interior caches are behind an `RwLock`, so a
/// context can be shared across threads.
pub struct FontContext {
    db: fontdb::Database,
    inner: RwLock<Inner>,
}

impl std::fmt::Debug for FontContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontContext").field("faces", &self.db.len()).finish()
    }
}

impl FontContext {
    /// Creates a context backed by the operating system's fonts.
    #[must_use]
    pub fn with_system_fonts() -> Self {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        platform::configure_generic_families(&mut db);
        Self { db, inner: RwLock::new(Inner::default()) }
    }

    /// The process-wide context, created on first use.
    pub fn global() -> &'static FontContext {
        static CTX: OnceLock<FontContext> = OnceLock::new();
        CTX.get_or_init(|| {
            // The fallback fonts are large files (CJK, emoji: hundreds of
            // megabytes together): read ahead of the first text that
            // needs them, they do not stall a layout for half a second.
            let _ = std::thread::Builder::new().name("font-warm".into()).spawn(|| {
                let ctx = FontContext::global();
                for family in platform::FALLBACK_FAMILIES.iter().chain(platform::EMOJI_FAMILIES) {
                    let q = fontdb::Query { families: &[fontdb::Family::Name(family)], ..Default::default() };
                    if let Some(id) = ctx.db.query(&q) {
                        ctx.load(id);
                    }
                }
            });
            FontContext::with_system_fonts()
        })
    }

    /// Number of faces known to the database.
    #[must_use]
    pub fn available_faces(&self) -> usize {
        self.db.len()
    }

    fn face(&self, id: FaceId) -> Arc<LoadedFace> {
        Arc::clone(&self.inner.read().expect("font cache poisoned").faces[id.0 as usize])
    }

    /// Loads (or returns the cached handle for) a database face.
    fn load(&self, db_id: fontdb::ID) -> Option<FaceId> {
        if let Some(&id) = self.inner.read().ok()?.by_db_id.get(&db_id) {
            return Some(id);
        }
        let info = self.db.face(db_id)?;
        let family = info.families.first().map(|(f, _)| f.clone()).unwrap_or_default();
        let index = info.index;
        let path = match &info.source {
            fontdb::Source::File(p) => Some(p.clone()),
            _ => None,
        };

        // A big font file with a big `sbix` table (Apple Color Emoji is
        // 190 MB) is loaded without it, its images read when drawn.
        let stub = path
            .as_ref()
            .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > u64::from(sbix::LAZY_SBIX_BYTES) * 4))
            .and_then(|p| sbix::stub(p, index));
        if let Some((data, sbix)) = stub {
            let mut inner = self.inner.write().ok()?;
            if let Some(&id) = inner.by_db_id.get(&db_id) {
                return Some(id);
            }
            // Interned for the process lifetime (ADR-0004): about 1 MB.
            let leaked: &'static [u8] = Box::leak(data.into_boxed_slice());
            let hb = rustybuzz::Face::from_slice(leaked, 0)?;
            let id = FaceId(u32::try_from(inner.faces.len()).ok()?);
            inner.faces.push(Arc::new(LoadedFace {
                family,
                hb,
                mac_ascent_hack: false,
                optical: false,
                source: Some((leaked, 0)),
                sbix: Some(Arc::new(sbix)),
            }));
            inner.by_db_id.insert(db_id, id);
            return Some(id);
        }
        // The file is mapped (or read) without the lock: text in fonts
        // already loaded is shaped meanwhile.
        let known = path.as_ref().and_then(|p| self.inner.read().ok()?.data_by_path.get(p).copied());
        let got = match (known, &path) {
            (Some(_), _) => None,
            (None, Some(p)) => match map_font_file(p) {
                Some(m) => Some(FontBytes::Mapped(m)),
                None => Some(FontBytes::Read(self.db.with_face_data(db_id, |d, _| d.to_vec())?)),
            },
            (None, None) => Some(FontBytes::Read(self.db.with_face_data(db_id, |d, _| d.to_vec())?)),
        };
        let mut inner = self.inner.write().ok()?;
        // Another thread may have loaded the face since the read check;
        // re-check under the write lock so each face gets exactly one id.
        if let Some(&id) = inner.by_db_id.get(&db_id) {
            return Some(id);
        }
        let data: &'static [u8] = match (path.as_ref().and_then(|p| inner.data_by_path.get(p).copied()), got) {
            (Some(d), _) => d,
            (None, Some(bytes)) => {
                // Kept for the process lifetime (ADR-0004).
                if let FontBytes::Read(v) = &bytes {
                    inner.read_bytes += v.len();
                }
                let kept = bytes.keep();
                if let Some(p) = path {
                    inner.data_by_path.insert(p, kept);
                }
                kept
            }
            (None, None) => return None,
        };
        let hb = rustybuzz::Face::from_slice(data, index)?;
        let mac_ascent_hack = cfg!(target_os = "macos") && matches!(family.as_str(), "Times" | "Helvetica" | "Courier");
        let id = FaceId(u32::try_from(inner.faces.len()).ok()?);
        inner.faces.push(Arc::new(LoadedFace { family, hb, mac_ascent_hack, optical: false, source: Some((data, index)), sbix: None }));
        inner.by_db_id.insert(db_id, id);
        Some(id)
    }

    /// Selects the best face for a CSS font request (family list, weight,
    /// italic), falling back to the default serif font like Chromium does.
    ///
    /// # Panics
    /// Panics if the system has no usable fonts at all.
    pub fn select(&self, families: &[FamilyName], weight: u16, italic: bool) -> FaceId {
        self.select_with(families, weight, italic, None)
    }

    /// Like [`Self::select`], but named families defined by the document's
    /// `@font-face` rules take precedence over installed fonts (CSS Fonts 4
    /// §4.1).
    ///
    /// # Panics
    /// Panics if the system has no usable fonts at all.
    pub fn select_with(&self, families: &[FamilyName], weight: u16, italic: bool, web: Option<&WebFonts>) -> FaceId {
        let in_document = web.is_some();
        let web = web.filter(|w| !w.is_empty());
        let key = (families.to_vec(), weight, italic, web.map_or(0, WebFonts::id));
        if let Some(&id) = self.inner.read().expect("font cache poisoned").query_cache.get(&key) {
            return id;
        }
        let style = if italic { fontdb::Style::Italic } else { fontdb::Style::Normal };
        let mut id = None;
        for fam in families.iter().chain(std::iter::once(&FamilyName::Serif)) {
            // A document's text asks for this family: its `@font-face`
            // faces count as used (they are loaded or failed, not idle).
            if in_document && let FamilyName::Named(name) = fam {
                webfont::note_request(name, weight, italic);
            }
            if let (Some(web), FamilyName::Named(name)) = (web, fam)
                && let Some(found) = web.select(name, weight, italic).map(|f| self.weighted(f, weight))
            {
                id = Some(found);
                break;
            }
            let resolved = platform::resolve_alias(fam);
            if resolved == FamilyName::SystemUi
                && let Some(found) = self.system_face(weight, italic)
            {
                id = Some(found);
                break;
            }
            let resolved = if resolved == FamilyName::SystemUi { platform::system_ui_substitute() } else { resolved };
            let q_fam = match &resolved {
                FamilyName::Named(n) => fontdb::Family::Name(n),
                FamilyName::Serif => fontdb::Family::Serif,
                FamilyName::SansSerif | FamilyName::SystemUi => fontdb::Family::SansSerif,
                FamilyName::Monospace => fontdb::Family::Monospace,
                FamilyName::Cursive => fontdb::Family::Cursive,
                FamilyName::Fantasy => fontdb::Family::Fantasy,
            };
            let substitutes = match &resolved {
                FamilyName::Named(n) => platform::substitutes(n),
                _ => &[],
            };
            let mut found = None;
            for q_fam in std::iter::once(q_fam).chain(substitutes.iter().map(|n| fontdb::Family::Name(n))) {
                let query = fontdb::Query { families: &[q_fam], weight: fontdb::Weight(weight), stretch: fontdb::Stretch::Normal, style };
                found = self.db.query(&query).and_then(|db_id| self.load(db_id));
                if found.is_some() {
                    break;
                }
            }
            if let Some(found) = found {
                id = Some(found);
                break;
            }
        }
        let id = id.or_else(|| self.db.faces().find_map(|f| self.load(f.id))).expect("no usable fonts installed");
        self.inner.write().expect("font cache poisoned").query_cache.insert(key, id);
        id
    }

    /// The macOS system font at `weight`: an instance of the variable SF
    /// font Chrome gets from Core Text for `system-ui`, `-apple-system`
    /// and `BlinkMacSystemFont`. `None` elsewhere, or if the file is gone.
    fn system_face(&self, weight: u16, italic: bool) -> Option<FaceId> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        if let Some(&id) = self.inner.read().ok()?.system_faces.get(&(weight, italic)) {
            return id;
        }
        let path = PathBuf::from(if italic { "/System/Library/Fonts/SFNSItalic.ttf" } else { "/System/Library/Fonts/SFNS.ttf" });
        let mut inner = self.inner.write().ok()?;
        if let Some(&id) = inner.system_faces.get(&(weight, italic)) {
            return id;
        }
        let data: Option<&'static [u8]> = match inner.data_by_path.get(&path) {
            Some(d) => Some(d),
            None => std::fs::read(&path).ok().map(|bytes| {
                // Interned for the process lifetime (ADR-0004).
                let leaked: &'static [u8] = Box::leak(bytes.into_boxed_slice());
                inner.data_by_path.insert(path, leaked);
                leaked
            }),
        };
        let id = data.and_then(|d| rustybuzz::Face::from_slice(d, 0)).and_then(|mut hb| {
            hb.set_variation(ttf_parser::Tag::from_bytes(b"wght"), f32::from(weight));
            let id = FaceId(u32::try_from(inner.faces.len()).ok()?);
            inner.faces.push(Arc::new(LoadedFace {
                family: "system-ui".to_owned(),
                hb,
                mac_ascent_hack: false,
                optical: true,
                source: None,
                sbix: None,
            }));
            Some(id)
        });
        inner.system_faces.insert((weight, italic), id);
        id
    }

    /// `id` at `weight`: itself, or for a variable font (an `fvar` weight
    /// axis, as Google Fonts serves Roboto) the instance at that weight,
    /// within the axis's range. Chrome sets the same variation from
    /// `font-weight` (CSS Fonts 4 §5.2).
    fn weighted(&self, id: FaceId, weight: u16) -> FaceId {
        let wght = ttf_parser::Tag::from_bytes(b"wght");
        let f = self.face(id);
        let Some(axis) = f.hb.variation_axes().into_iter().find(|a| a.tag == wght) else { return id };
        let w = f32::from(weight).clamp(axis.min_value, axis.max_value);
        #[allow(clippy::float_cmp)]
        if w == axis.def_value {
            return id;
        }
        if let Some(&i) = self.inner.read().expect("font cache poisoned").instances.get(&(id, weight)) {
            return i;
        }
        let mut hb = f.hb.clone();
        hb.set_variation(wght, w);
        let mut inner = self.inner.write().expect("font cache poisoned");
        if let Some(&i) = inner.instances.get(&(id, weight)) {
            return i;
        }
        let Ok(n) = u32::try_from(inner.faces.len()) else { return id };
        inner.faces.push(Arc::new(LoadedFace {
            family: f.family.clone(),
            hb,
            mac_ascent_hack: f.mac_ascent_hack,
            optical: f.optical,
            source: None,
            sbix: f.sbix.clone(),
        }));
        inner.instances.insert((id, weight), FaceId(n));
        FaceId(n)
    }

    /// `face` as it is at `size`: itself, or for the system font the
    /// instance with the optical size and tracking of that size.
    fn sized(&self, id: FaceId, size: f32) -> Arc<rustybuzz::Face<'static>> {
        let f = self.face(id);
        if !f.optical {
            return Arc::new(f.hb.clone());
        }
        let key = (id, size.to_bits());
        if let Some(hb) = self.inner.read().expect("font cache poisoned").sized.get(&key) {
            return Arc::clone(hb);
        }
        let mut hb = f.hb.clone();
        hb.set_variation(ttf_parser::Tag::from_bytes(b"opsz"), size);
        hb.set_points_per_em(Some(size));
        let hb = Arc::new(hb);
        let mut inner = self.inner.write().expect("font cache poisoned");
        if inner.sized.len() > 512 {
            inner.sized.clear();
        }
        inner.sized.insert(key, Arc::clone(&hb));
        hb
    }

    /// Loads a downloaded font file (TrueType, OpenType or WOFF) for
    /// `@font-face`. Identical files share one face. `None` if the data is
    /// not a usable font.
    pub fn load_web_font(&self, data: &[u8]) -> Option<FaceId> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        data.hash(&mut h);
        let hash = h.finish();
        if let Some(&id) = self.inner.read().ok()?.web_faces.get(&hash) {
            return Some(id);
        }
        let sfnt = webfont::decode_font(data)?;
        // Validate before interning the bytes.
        let family = {
            let face = ttf_parser::Face::parse(&sfnt, 0).ok()?;
            face.names()
                .into_iter()
                .find(|n| n.name_id == ttf_parser::name_id::FAMILY && n.is_unicode())
                .and_then(|n| n.to_string())
                .unwrap_or_default()
        };
        let mut inner = self.inner.write().ok()?;
        if let Some(&id) = inner.web_faces.get(&hash) {
            return Some(id);
        }
        // Interned for the process lifetime, like system fonts (ADR-0004).
        let leaked: &'static [u8] = Box::leak(sfnt.into_boxed_slice());
        let hb = rustybuzz::Face::from_slice(leaked, 0)?;
        let id = FaceId(u32::try_from(inner.faces.len()).ok()?);
        inner.faces.push(Arc::new(LoadedFace {
            family,
            hb,
            mac_ascent_hack: false,
            optical: false,
            source: Some((leaked, 0)),
            sbix: None,
        }));
        inner.web_faces.insert(hash, id);
        Some(id)
    }

    /// The family name of a loaded face.
    #[must_use]
    pub fn family_name(&self, face: FaceId) -> String {
        self.face(face).family.clone()
    }

    /// The font's average character width (OS/2 `xAvgCharWidth`, `None`
    /// where it is missing or zero) and the width of its bounding box
    /// (`head` `xMax - xMin`), in px at `font`'s size: what Skia gives
    /// Blink as `fAvgCharWidth` and `fXMax - fXMin` off macOS.
    #[must_use]
    pub fn char_width_metrics(&self, font: Font) -> (Option<f32>, f32) {
        let f = self.face(font.face);
        let face: &ttf_parser::Face<'_> = &f.hb;
        let k = font.size / f32::from(f.upem());
        // xAvgCharWidth: the int16 after the OS/2 table's version.
        let avg = face
            .raw_face()
            .table(ttf_parser::Tag::from_bytes(b"OS/2"))
            .and_then(|t| Some(i16::from_be_bytes([*t.get(2)?, *t.get(3)?])))
            .filter(|w| *w > 0)
            .map(|w| f32::from(w) * k);
        let b = face.global_bounding_box();
        (avg, (f32::from(b.x_max) - f32::from(b.x_min)) * k)
    }

    /// Font units per em of `face`.
    #[must_use]
    pub fn units_per_em(&self, face: FaceId) -> u16 {
        self.face(face).upem()
    }

    /// Vertical metrics for `font`, following Blink's `SimpleFontData`:
    /// ascent, descent and line gap are each rounded to whole pixels, and on
    /// macOS Times/Helvetica/Courier get a 15% ascent boost to match their
    /// Windows counterparts.
    #[must_use]
    pub fn metrics(&self, font: Font) -> FontMetrics {
        let f = self.face(font.face);
        let face = &f.hb;
        let scale = f.em(font.size) / f32::from(f.upem());
        let mut ascent = (f32::from(face.ascender()) * scale).round();
        let descent = (-f32::from(face.descender()) * scale).round();
        let line_gap = (f32::from(face.line_gap()) * scale).round();
        if f.mac_ascent_hack {
            ascent += ((ascent + descent) * 0.15 + 0.5).floor();
        }
        let x_height = face.x_height().map_or(font.size * 0.5, |x| f32::from(x) * scale);
        let (underline_offset, underline_thickness) = match face.underline_metrics() {
            Some(m) => (-f32::from(m.position) * scale, (f32::from(m.thickness) * scale).max(1.0)),
            None => (font.size / 9.0, (font.size / 16.0).max(1.0)),
        };
        FontMetrics {
            ascent,
            descent,
            line_gap,
            line_spacing: ascent + descent + line_gap,
            x_height,
            underline_offset,
            underline_thickness,
        }
    }

    /// Finds a face that can render `ch`, preferring `primary`.
    fn face_for_char(&self, primary: FaceId, ch: char) -> FaceId {
        if ch.is_whitespace() || ch.is_control() || self.face(primary).hb.glyph_index(ch).is_some() {
            return primary;
        }
        if let Some(&id) = self.inner.read().expect("font cache poisoned").fallback_cache.get(&(primary, ch)) {
            return id;
        }
        let found = platform::FALLBACK_FAMILIES
            .iter()
            .filter_map(|fam| {
                let q = fontdb::Query { families: &[fontdb::Family::Name(fam)], ..Default::default() };
                self.db.query(&q).and_then(|id| self.load(id))
            })
            .find(|&id| self.face(id).hb.glyph_index(ch).is_some())
            .unwrap_or(primary);
        self.inner.write().expect("font cache poisoned").fallback_cache.insert((primary, ch), found);
        found
    }

    /// The emoji font: the first of the platform's that is installed.
    fn emoji_face(&self) -> Option<FaceId> {
        if let Some(id) = self.inner.read().ok()?.emoji_face {
            return id;
        }
        let id = platform::EMOJI_FAMILIES.iter().find_map(|fam| {
            let q = fontdb::Query { families: &[fontdb::Family::Name(fam)], ..Default::default() };
            self.db.query(&q).and_then(|id| self.load(id))
        });
        if let Ok(mut inner) = self.inner.write() {
            inner.emoji_face = Some(id);
        }
        id
    }

    /// Whether `face` has a glyph for every character of `cluster` that
    /// is drawn (joiners and selectors aside).
    fn covers(&self, face: FaceId, cluster: &str) -> bool {
        let f = self.face(face);
        cluster.chars().filter(|&c| !emoji::is_sequence_mark(c) && !c.is_control()).all(|c| f.hb.glyph_index(c).is_some())
    }

    /// Finds a face for one grapheme cluster, so that a cluster is never
    /// split between fonts (Blink's `FontFallbackIterator` works by
    /// cluster too): the emoji font for clusters that ask for emoji
    /// presentation, else the primary face if it has the whole cluster,
    /// else the first fallback font that does, else one for its first
    /// character.
    fn face_for_cluster(&self, primary: FaceId, cluster: &str) -> FaceId {
        let mut chars = cluster.chars();
        let Some(first) = chars.next() else { return primary };
        let presentation = emoji::presentation(cluster);
        if chars.next().is_none() && presentation == emoji::Presentation::None {
            return self.face_for_char(primary, first);
        }
        let emoji_face = || self.emoji_face().filter(|&e| self.face(e).hb.glyph_index(first).is_some());
        match presentation {
            emoji::Presentation::Emoji => {
                if let Some(e) = emoji_face() {
                    return e;
                }
            }
            emoji::Presentation::ModifierBase if !self.covers(primary, cluster) => {
                if let Some(e) = emoji_face() {
                    return e;
                }
            }
            _ => {}
        }
        if self.covers(primary, cluster) {
            return primary;
        }
        let fallback = platform::FALLBACK_FAMILIES.iter().find_map(|fam| {
            let q = fontdb::Query { families: &[fontdb::Family::Name(fam)], ..Default::default() };
            self.db.query(&q).and_then(|id| self.load(id)).filter(|&id| self.covers(id, cluster))
        });
        if let Some(id) = fallback {
            return id;
        }
        if presentation != emoji::Presentation::None
            && let Some(e) = emoji_face()
        {
            return e;
        }
        self.face_for_char(primary, first)
    }

    /// Shapes `text` with `font`, splitting into per-face sub-runs where
    /// the primary face lacks glyphs (by grapheme cluster). Results are
    /// cached.
    pub fn shape(&self, text: &str, font: Font) -> Arc<ShapedRun> {
        let key = (font.face, font.size.to_bits(), text.to_owned());
        if let Some(r) = self.inner.read().expect("font cache poisoned").shape_cache.get(&key) {
            return Arc::clone(r);
        }
        let mut run = ShapedRun::default();
        // Segment by face coverage.
        let mut seg_start = 0;
        let mut seg_face = None;
        for (i, cluster) in unicode_segmentation::UnicodeSegmentation::grapheme_indices(text, true) {
            let f = self.face_for_cluster(font.face, cluster);
            match seg_face {
                None => seg_face = Some(f),
                Some(sf) if sf != f => {
                    self.shape_segment(&text[seg_start..i], seg_start, sf, font.size, &mut run);
                    seg_start = i;
                    seg_face = Some(f);
                }
                _ => {}
            }
        }
        if let Some(sf) = seg_face {
            self.shape_segment(&text[seg_start..], seg_start, sf, font.size, &mut run);
        }
        let run = Arc::new(run);
        let mut inner = self.inner.write().expect("font cache poisoned");
        if inner.shape_cache.len() > 100_000 {
            inner.shape_cache.clear(); // crude bound; an LRU is a TODO
        }
        inner.shape_cache.insert(key, Arc::clone(&run));
        run
    }

    fn shape_segment(&self, text: &str, byte_offset: usize, face_id: FaceId, size: f32, run: &mut ShapedRun) {
        let f = self.face(face_id);
        let mut buf = rustybuzz::UnicodeBuffer::new();
        buf.push_str(text);
        buf.guess_segment_properties();
        let out = if f.optical { rustybuzz::shape(&self.sized(face_id, size), &[], buf) } else { rustybuzz::shape(&f.hb, &[], buf) };
        let scale = f.em(size) / f32::from(f.upem());
        for (info, pos) in out.glyph_infos().iter().zip(out.glyph_positions()) {
            #[allow(clippy::cast_precision_loss)]
            let advance = pos.x_advance as f32 * scale;
            // Bitmap glyphs advance by whole pixels (Core Text's advances
            // for Apple Color Emoji, as Chrome lays them out).
            let advance = if f.sbix.is_some() { advance.round() } else { advance };
            #[allow(clippy::cast_precision_loss)]
            run.glyphs.push(ShapedGlyph {
                face: face_id,
                glyph_id: u16::try_from(info.glyph_id).unwrap_or(0),
                x: run.width + pos.x_offset as f32 * scale,
                y_offset: pos.y_offset as f32 * scale,
                advance,
                cluster: info.cluster + u32::try_from(byte_offset).unwrap_or(0),
            });
            run.width += advance;
        }
    }

    /// Feeds the outline of `glyph_id` (in font units, y up) to `builder`.
    /// Returns `false` for glyphs without an outline (spaces, bitmap emoji).
    /// `size` is the px size the glyph is for: the system font's outlines
    /// change with it (optical size).
    pub fn outline_glyph(&self, face: FaceId, glyph_id: u16, size: f32, builder: &mut dyn OutlineBuilder) -> bool {
        let f = self.face(face);
        if f.optical {
            return self.sized(face, size).outline_glyph(ttf_parser::GlyphId(glyph_id), builder).is_some();
        }
        f.hb.outline_glyph(ttf_parser::GlyphId(glyph_id), builder).is_some()
    }

    /// The colour bitmap of `glyph_id` for drawing at `size` px (device
    /// pixels per em): from the face's `sbix` table (Apple Color Emoji,
    /// read from the file) or its PNG `sbix`/`CBDT` strikes. `None` for
    /// glyphs drawn from outlines.
    #[must_use]
    pub fn raster_glyph(&self, face: FaceId, glyph_id: u16, size: f32) -> Option<RasterGlyph> {
        let f = self.face(face);
        if let Some(sbix) = &f.sbix {
            let em = f.em(size);
            // Core Text draws Apple Color Emoji's images an eighth of an em
            // lower than their strikes place them, and grows them (see
            // `LoadedFace::em`) about their middle, 3/8 em up (measured
            // in Chrome: at 16px the image spans 4px below the baseline
            // to 16px above it, at 200px 25px below to 175px above).
            let dy = if cfg!(target_os = "macos") { 0.125 * em - 0.375 * (size - em) } else { 0.0 };
            return sbix.glyph(glyph_id, em).map(|g| RasterGlyph { em, dy, ..g });
        }
        let face: &ttf_parser::Face<'_> = &f.hb;
        let tables = face.tables();
        if tables.sbix.is_none() && tables.cbdt.is_none() {
            return None;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let img = face.glyph_raster_image(ttf_parser::GlyphId(glyph_id), size.ceil().clamp(1.0, 65535.0) as u16)?;
        (img.format == ttf_parser::RasterImageFormat::PNG).then(|| RasterGlyph {
            png: img.data.to_vec(),
            em: size,
            dy: 0.0,
            ppem: img.pixels_per_em,
            x: img.x,
            y: img.y,
        })
    }

    /// Whether `glyph_id` is a `COLR` colour glyph.
    #[must_use]
    pub fn is_color_glyph(&self, face: FaceId, glyph_id: u16) -> bool {
        self.face(face).hb.is_color_glyph(ttf_parser::GlyphId(glyph_id))
    }

    /// Paints the `COLR` (v0 or v1) colour glyph `glyph_id` with its first
    /// palette and `foreground` for the text colour, in font units (y up).
    /// The painter's outline calls name glyphs of the same face, whose
    /// outlines [`Self::outline_glyph`] gives. `false` if it is not one.
    pub fn paint_color_glyph(&self, face: FaceId, glyph_id: u16, foreground: RgbaColor, painter: &mut dyn Painter<'static>) -> bool {
        let f = self.face(face);
        let face: &ttf_parser::Face<'static> = &f.hb;
        face.paint_color_glyph(ttf_parser::GlyphId(glyph_id), 0, foreground, painter).is_some()
    }

    /// Feeds the outline of `glyph_id` at `size` px, hinted, to `builder`,
    /// in pixels (y up): FreeType's light hinting, as Chrome draws text on
    /// Linux with fontconfig's default `hintslight`. `false` if the glyph
    /// has no outline or the face cannot be hinted (draw it unhinted).
    pub fn outline_glyph_hinted(&self, face: FaceId, glyph_id: u16, size: f32, builder: &mut dyn OutlineBuilder) -> bool {
        use skrifa::MetadataProvider;
        let Some((data, index)) = self.face(face).source else { return false };
        let Ok(font) = skrifa::FontRef::from_index(data, index) else { return false };
        let outlines = font.outline_glyphs();
        let key = (face, size.to_bits());
        let cached = self.inner.read().ok().and_then(|i| i.hinters.get(&key).cloned());
        let hinter = cached.unwrap_or_else(|| {
            let h = skrifa::outline::HintingInstance::new(
                &outlines,
                skrifa::instance::Size::new(size),
                skrifa::instance::LocationRef::default(),
                hinting_options(),
            )
            .ok()
            .map(Arc::new);
            if let Ok(mut inner) = self.inner.write() {
                if inner.hinters.len() > 256 {
                    inner.hinters.clear();
                }
                inner.hinters.insert(key, h.clone());
            }
            h
        });
        let Some(hinter) = hinter else { return false };
        let Some(glyph) = outlines.get(skrifa::GlyphId::new(u32::from(glyph_id))) else { return false };
        let mut pen = Pen { builder, drawn: false };
        glyph.draw(skrifa::outline::DrawSettings::hinted(&hinter, false), &mut pen).is_ok() && pen.drawn
    }
}

/// What FreeType does for `FT_LOAD_TARGET_LIGHT`: its automatic hinter,
/// adjusting outlines vertically only. That matches Chrome on Linux more
/// closely than the fonts' own instructions (`CHROMINOS_TEXT_HINTING=
/// interpreter` or `fallback` selects those, for experiments).
fn hinting_options() -> skrifa::outline::HintingOptions {
    use skrifa::outline::{Engine, HintingOptions, SmoothMode, Target};
    let engine = match std::env::var("CHROMINOS_TEXT_HINTING").as_deref() {
        Ok("interpreter") => Engine::Interpreter,
        Ok("fallback") => Engine::AutoFallback,
        _ => Engine::Auto(None),
    };
    HintingOptions { engine, target: Target::Smooth { mode: SmoothMode::Light, symmetric_rendering: true, preserve_linear_metrics: true } }
}

/// Passes skrifa's outline commands on to a ttf-parser builder.
struct Pen<'a> {
    builder: &'a mut dyn OutlineBuilder,
    drawn: bool,
}

impl skrifa::outline::OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.drawn = true;
        self.builder.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.builder.line_to(x, y);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.builder.quad_to(cx0, cy0, x, y);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.builder.curve_to(cx0, cy0, cx1, cy1, x, y);
    }
    fn close(&mut self) {
        self.builder.close();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn font_files_are_mapped_not_read() {
        // NFR-PERF-32 (ADR-0078): installed fonts are mapped, and the
        // mapped bytes are the file's.
        let ctx = FontContext::with_system_fonts();
        let mut loaded = 0;
        for family in platform::FALLBACK_FAMILIES {
            let q = fontdb::Query { families: &[fontdb::Family::Name(family)], ..Default::default() };
            if let Some(id) = ctx.db.query(&q)
                && ctx.load(id).is_some()
            {
                loaded += 1;
            }
        }
        assert!(loaded > 0, "no fallback font installed");
        let inner = ctx.inner.read().expect("lock");
        assert_eq!(inner.read_bytes, 0, "font bytes copied into memory");
        let (path, data) = inner.data_by_path.iter().next().expect("a font file");
        assert_eq!(*data, std::fs::read(path).expect("font file").as_slice());
    }

    use super::*;

    fn ctx() -> &'static FontContext {
        FontContext::global()
    }

    #[test]
    fn selects_some_face_for_generics() {
        for fam in [FamilyName::Serif, FamilyName::SansSerif, FamilyName::Monospace] {
            let f = ctx().select(&[fam], 400, false);
            assert!(!ctx().family_name(f).is_empty());
        }
    }

    #[test]
    fn unknown_family_falls_back() {
        let f = ctx().select(&[FamilyName::Named("No Such Font 123".into())], 400, false);
        let serif = ctx().select(&[FamilyName::Serif], 400, false);
        assert_eq!(f, serif);
    }

    #[test]
    fn metrics_are_whole_pixels() {
        let face = ctx().select(&[FamilyName::Serif], 400, false);
        let m = ctx().metrics(Font { face, size: 16.0 });
        assert_eq!(m.ascent.fract(), 0.0);
        assert_eq!(m.descent.fract(), 0.0);
        assert!(m.line_spacing >= 16.0 && m.line_spacing < 24.0, "{m:?}");
    }

    #[test]
    fn shaping_produces_advances() {
        let face = ctx().select(&[FamilyName::SansSerif], 400, false);
        let font = Font { face, size: 16.0 };
        let a = ctx().shape("Hello", font);
        assert_eq!(a.glyphs.len(), 5);
        assert!(a.width > 20.0 && a.width < 60.0, "{}", a.width);
        let b = ctx().shape("Hello world", font);
        assert!(b.width > a.width);
    }

    /// Emoji come from the emoji font (Apple Color Emoji on macOS), one
    /// face per grapheme cluster: a ZWJ sequence, a flag or a keycap is
    /// one glyph, and its image is read from the file's `sbix` strikes.
    #[test]
    fn emoji_clusters_shape_with_the_emoji_font() {
        let Some(emoji) = ctx().emoji_face() else { return };
        let face = ctx().select(&[FamilyName::Named("Helvetica".into())], 400, false);
        let font = Font { face, size: 16.0 };
        let faces = |s: &str| ctx().shape(s, font).glyphs.iter().map(|g| (g.face, g.cluster)).collect::<Vec<_>>();
        // A, 🙏, B: three runs.
        assert_eq!(faces("A\u{1F64F}B"), [(face, 0), (emoji, 1), (face, 5)]);
        for seq in [
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}", // family
            "\u{1F44D}\u{1F3FD}",                                              // skin tone
            "\u{1F1FA}\u{1F1F8}",                                              // flag
            "1\u{FE0F}\u{20E3}",                                               // keycap
            "\u{2764}\u{FE0F}",                                                // red heart
        ] {
            let run = ctx().shape(seq, font);
            assert_eq!(run.glyphs.len(), 1, "{seq:?}: one glyph");
            let g = run.glyphs[0];
            assert_eq!(g.face, emoji, "{seq:?}");
            let img = ctx().raster_glyph(g.face, g.glyph_id, 32.0).expect("an image");
            assert!(img.ppem >= 32, "the strike at or above the size: {}", img.ppem);
            assert_eq!(&img.png[1..4], b"PNG");
        }
        // Text-presentation emoji with no VS16 stay in a text font.
        assert_ne!(ctx().shape("\u{2764}", font).glyphs[0].face, emoji);
        // The emoji font is a stub of about a megabyte, not 190 MB.
        assert!(ctx().face(emoji).hb.raw_face().data.len() < 8 << 20);
    }

    #[test]
    fn monospace_is_monospaced() {
        let face = ctx().select(&[FamilyName::Monospace], 400, false);
        let font = Font { face, size: 13.0 };
        let i = ctx().shape("iiii", font).width;
        let w = ctx().shape("WWWW", font).width;
        assert!((i - w).abs() < 0.01);
    }
}
