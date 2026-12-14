//! Printing (Chrome's print preview, ADR-0049): the document laid out
//! for print ([`chrominos_engine::Page::print_layout`]), cut into pages
//! between lines, drawn with Chrome's headers and footers, previewed by
//! `chrominos://print`, and written as a PDF or sent to a printer.
//!
//! Geometry is Chrome's, in CSS px (96 per inch): the paper sizes of its
//! PDF destination, "Default" margins of 0.4 in, and headers and footers
//! in 8 pt serif, 32 px in from the sides, the date and title on the
//! first baseline 30 px down, the URL and "n/N" on one 23 px up, the
//! title centred 60 px right of the page's middle (measured from Chrome's
//! PDFs, TESTING).

use crate::renderer::PageHandle;
use chrominos_engine::PrintLayout;
use chrominos_gfx::{Canvas, Color, DisplayItem, DisplayList, PositionedGlyph, RectF};
use chrominos_text::{FamilyName, Font, FontContext};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, PoisonError};

const PX_PER_MM: f32 = 96.0 / 25.4;
/// Chrome's "Default" margins: 1 cm in whole dots at the PDF's 300 dpi
/// (`PrintSettings::SetPrinterPrintableArea`), 118 dots.
const DEFAULT_MARGIN: f32 = 118.0 * 96.0 / 300.0;
/// CSS px per point.
const PX_PER_PT: f32 = 96.0 / 72.0;
/// Headers and footers: 8 pt.
const HEADER_SIZE: f32 = 8.0 * 96.0 / 72.0;
/// The PDF's resolution: device px per CSS px (192 dpi).
const PDF_SCALE: f32 = 2.0;
/// The preview's.
const PREVIEW_SCALE: f32 = 1.25;

/// A paper size.
pub struct Paper {
    /// Its name in the dialog.
    pub name: &'static str,
    w_mm: f32,
    h_mm: f32,
}

/// The sizes Chrome's Save as PDF offers.
pub const PAPERS: [Paper; 6] = [
    Paper { name: "A3", w_mm: 297.0, h_mm: 420.0 },
    Paper { name: "A4", w_mm: 210.0, h_mm: 297.0 },
    Paper { name: "A5", w_mm: 148.0, h_mm: 210.0 },
    Paper { name: "Legal", w_mm: 215.9, h_mm: 355.6 },
    Paper { name: "Letter", w_mm: 215.9, h_mm: 279.4 },
    Paper { name: "Tabloid", w_mm: 279.4, h_mm: 431.8 },
];

/// What the dialog chose.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// The paper, portrait, CSS px.
    pub paper: (f32, f32),
    pub landscape: bool,
    /// The margins, CSS px: top, right, bottom, left.
    pub margins: [f32; 4],
    /// The scale, 1.0 for "Default".
    pub scale: f32,
    pub headers: bool,
    /// The pages chosen ("Custom"), 1-based; `None` for all.
    pub pages: Option<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self { paper: paper_size(default_paper()), landscape: false, margins: [DEFAULT_MARGIN; 4], scale: 1.0, headers: true, pages: None }
    }
}

/// Paper `i` of [`PAPERS`], CSS px.
fn paper_size(i: usize) -> (f32, f32) {
    let p = &PAPERS[i.min(PAPERS.len() - 1)];
    (p.w_mm * PX_PER_MM, p.h_mm * PX_PER_MM)
}

/// The system's default paper (macOS's print settings), else A4.
fn default_paper() -> usize {
    let name = crate::dialogs::default_paper().unwrap_or_default().to_ascii_lowercase();
    let want = if name.contains("letter") {
        "Letter"
    } else if name.contains("legal") {
        "Legal"
    } else if name.contains("a3") {
        "A3"
    } else if name.contains("a5") {
        "A5"
    } else if name.contains("tabloid") {
        "Tabloid"
    } else {
        "A4"
    };
    PAPERS.iter().position(|p| p.name == want).unwrap_or(1)
}

impl Options {
    /// From the dialog's message.
    #[must_use]
    pub fn from_json(v: &Value) -> Self {
        let d = Self::default();
        Self {
            paper: v["paper"].as_u64().and_then(|i| usize::try_from(i).ok()).filter(|i| *i < PAPERS.len()).map_or(d.paper, paper_size),
            landscape: v["landscape"].as_bool().unwrap_or(d.landscape),
            margins: if v["margins"].as_bool().unwrap_or(true) { d.margins } else { [0.0; 4] },
            #[allow(clippy::cast_possible_truncation)]
            scale: v["scale"].as_f64().map_or(d.scale, |s| (s as f32).clamp(0.1, 2.0)),
            headers: v["headers"].as_bool().unwrap_or(d.headers),
            pages: v["pages"].as_str().filter(|s| !s.trim().is_empty()).map(str::to_owned),
        }
    }

    /// Page.printToPDF's parameters (inches), with its defaults: Letter,
    /// 0.4 in margins, no headers and footers. As in Chrome, the paper is
    /// rounded up to whole points and the margins down (measured: 0.3 in
    /// margins on 8 in paper leave 534 pt, A4 is 596 pt wide).
    #[must_use]
    pub fn from_cdp(v: &Value) -> Self {
        let inches = |key: &str, default: f64| v[key].as_f64().unwrap_or(default).max(0.0) * 72.0;
        #[allow(clippy::cast_possible_truncation)]
        let paper = |key: &str, default: f64| (inches(key, default).ceil() as f32).max(1.0) * PX_PER_PT;
        #[allow(clippy::cast_possible_truncation)]
        let m = |key: &str| inches(key, 0.4).floor() as f32 * PX_PER_PT;
        Self {
            paper: (paper("paperWidth", 8.5), paper("paperHeight", 11.0)),
            landscape: v["landscape"].as_bool().unwrap_or(false),
            margins: [m("marginTop"), m("marginRight"), m("marginBottom"), m("marginLeft")],
            #[allow(clippy::cast_possible_truncation)]
            scale: v["scale"].as_f64().map_or(1.0, |s| (s as f32).clamp(0.1, 2.0)),
            headers: v["displayHeaderFooter"].as_bool().unwrap_or(false),
            pages: v["pageRanges"].as_str().filter(|s| !s.trim().is_empty()).map(str::to_owned),
        }
    }

    /// The page's size in CSS px.
    #[must_use]
    pub fn page_size(&self) -> (f32, f32) {
        let (w, h) = self.paper;
        if self.landscape { (h, w) } else { (w, h) }
    }

    /// The printable area over the scale: the document's page, CSS px.
    #[must_use]
    pub fn content_size(&self) -> (f32, f32) {
        let (w, h) = self.page_size();
        let [t, r, b, l] = self.margins;
        (((w - l - r) / self.scale).max(1.0), ((h - t - b) / self.scale).max(1.0))
    }

    /// The viewport the document is laid out at: [`Options::content_size`]
    /// in whole px.
    #[must_use]
    pub fn layout_size(&self) -> (u32, u32) {
        let (w, h) = self.content_size();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let px = |v: f32| v.round().max(1.0) as u32;
        (px(w), px(h))
    }
}

/// Where pages start and end in the document: each about a page's height
/// (`page_h`), ending above any line box or image (`unbreakable`) the
/// page's end would cut, as Chrome breaks between lines (what is taller
/// than a page is cut), and leaving at least two of a paragraph's lines
/// on each side (`orphans` and `widows`' initial 2) or none. The next page
/// starts at the first box or line (`starts`) at or after the break: the
/// margin between is truncated.
#[must_use]
pub fn breaks(unbreakable: &[(f32, f32)], starts: &[f32], paragraphs: &[Vec<(f32, f32)>], doc_h: f32, page_h: f32) -> Vec<(f32, f32)> {
    const ORPHANS: usize = 2;
    const WIDOWS: usize = 2;
    let whole: Vec<(f32, f32)> = unbreakable.iter().copied().filter(|(t, b)| b - t < page_h).collect();
    let mut pages = Vec::new();
    let mut start = 0.0f32;
    let doc_h = doc_h.max(1.0);
    loop {
        let limit = start + page_h;
        if limit >= doc_h - 0.5 {
            pages.push((start, doc_h.max(start + 1.0)));
            break;
        }
        let mut cut = limit;
        // Up above whatever the cut goes through, until nothing is.
        while let Some(top) = whole.iter().filter(|(t, b)| *t < cut - 0.01 && *b > cut + 0.01 && *t > start + 0.5).map(|(t, _)| *t).reduce(f32::min) {
            cut = top;
        }
        // A paragraph the break splits keeps two lines on each side.
        if let Some(lines) = paragraphs.iter().find(|p| p.first().is_some_and(|f| f.0 < cut - 0.01) && p.last().is_some_and(|l| l.0 >= cut - 0.01)) {
            let before = lines.iter().filter(|l| l.0 < cut - 0.01).count();
            let after = lines.len() - before;
            if before < ORPHANS {
                cut = lines[0].0;
            } else if after < WIDOWS {
                // When both cannot hold, orphans win (as in Chrome: a
                // three-line paragraph breaks two and one).
                let keep = lines.len().saturating_sub(WIDOWS);
                if keep >= ORPHANS {
                    cut = lines[keep].0;
                }
            }
        }
        if cut < start + page_h * 0.25 {
            cut = limit;
        }
        pages.push((start, cut));
        start = starts.iter().copied().filter(|s| *s >= cut - 0.01 && *s < cut + page_h).reduce(f32::min).unwrap_or(cut).max(cut);
        if start >= doc_h - 0.5 {
            break;
        }
    }
    pages
}

/// The pages a "Custom" range names ("1-5, 8, 11-13"), 1-based, in order
/// and once each; `Err` if it names none of `1..=total` or is malformed.
pub fn parse_ranges(text: &str, total: usize) -> Result<Vec<usize>, ()> {
    let mut out = Vec::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => {
                let a: usize = a.trim().parse().map_err(|_| ())?;
                let b: usize = if b.trim().is_empty() { total } else { b.trim().parse().map_err(|_| ())? };
                (a, b)
            }
            None => {
                let n: usize = part.parse().map_err(|_| ())?;
                (n, n)
            }
        };
        if a == 0 || b < a || a > total {
            return Err(());
        }
        out.extend(a..=b.min(total));
    }
    out.sort_unstable();
    out.dedup();
    if out.is_empty() { Err(()) } else { Ok(out) }
}

/// The date and time as Chrome's header shows it in English: "12/12/26,
/// 4:44 PM".
fn header_date() -> String {
    let (y, mo, d, h, mi) = local_now();
    let (h12, ampm) = match h {
        0 => (12, "AM"),
        1..=11 => (h, "AM"),
        12 => (12, "PM"),
        _ => (h - 12, "PM"),
    };
    format!("{mo}/{d}/{:02}, {h12}:{mi:02} {ampm}", y % 100)
}

/// Local year, month, day, hour, minute.
fn local_now() -> (i32, u32, u32, u32, u32) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    #[cfg(target_os = "macos")]
    #[allow(unsafe_code)]
    {
        // localtime_r: the system's time zone.
        let t = libc::time_t::try_from(secs).unwrap_or_default();
        // SAFETY: `tm` is plain data, filled by localtime_r from `t`.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if !unsafe { libc::localtime_r(&raw const t, &raw mut tm) }.is_null() {
            let u = |v: i32| u32::try_from(v).unwrap_or(0);
            return (tm.tm_year + 1900, u(tm.tm_mon + 1), u(tm.tm_mday), u(tm.tm_hour), u(tm.tm_min));
        }
    }
    // UTC: days since 1970 to a civil date.
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let u = |v: i64| u32::try_from(v).unwrap_or(0);
    (i32::try_from(y).unwrap_or(1970), u(m), u(d), u(i64::try_from(rem / 3600).unwrap_or(0)), u(i64::try_from(rem % 3600 / 60).unwrap_or(0)))
}

/// A line of header text, `align` 0 left at `x`, 1 centred on it, 2 right
/// ending at it.
fn header_text(dl: &mut DisplayList, fonts: &FontContext, text: &str, x: f32, baseline: f32, max_w: f32, align: u8) {
    let font = Font { face: fonts.select(&[FamilyName::Serif], 400, false), size: HEADER_SIZE };
    let mut run = fonts.shape(text, font);
    if run.width > max_w {
        let mut chars: Vec<char> = text.chars().collect();
        while !chars.is_empty() && run.width > max_w {
            chars.pop();
            run = fonts.shape(&(chars.iter().collect::<String>().trim_end().to_owned() + "…"), font);
        }
    }
    let x = match align {
        0 => x,
        1 => x - run.width / 2.0,
        _ => x - run.width,
    };
    let glyphs = run.glyphs.iter().map(|g| PositionedGlyph { face: g.face, glyph_id: g.glyph_id, x: x + g.x, y: baseline - g.y_offset }).collect();
    dl.push(DisplayItem::Glyphs { glyphs, size: HEADER_SIZE, color: Color::BLACK });
}

/// Page `number` of `total`, the document from `start` to `end`, drawn at
/// `k` device px per CSS px.
fn render_page(doc: &PrintLayout, o: &Options, (start, end): (f32, f32), number: usize, total: usize, k: f32) -> Option<Canvas> {
    let fonts = FontContext::global();
    let (w, h) = o.page_size();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let mut c = Canvas::new((w * k).round() as u32, (h * k).round() as u32).ok()?;
    c.clear(Color::WHITE);
    let [top, _, _, left] = o.margins;
    let s = o.scale;
    c.set_scale(k * s);
    let (cw, _) = o.content_size();
    c.push_clip(RectF::new(left / s, top / s, cw, end - start));
    c.draw_scrolled(&doc.list, fonts, left / s, top / s, start);
    c.pop_clip();
    if o.headers {
        c.set_scale(k);
        let mut dl = DisplayList::default();
        header_text(&mut dl, fonts, &header_date(), 32.0, 30.0, w / 3.0, 0);
        header_text(&mut dl, fonts, &doc.title, w / 2.0 + 60.0, 30.0, w / 2.0, 1);
        let url = doc.url.as_ref().map(ToString::to_string).unwrap_or_default();
        header_text(&mut dl, fonts, &url, 32.0, h - 23.0, w * 0.7, 0);
        header_text(&mut dl, fonts, &format!("{number}/{total}"), w - 32.0, h - 23.0, w / 4.0, 2);
        c.draw_display_list(&dl, fonts, 0.0, 0.0);
    }
    Some(c)
}

/// A PDF of `pages` (RGB images, Flate), each `size` points.
#[must_use]
pub fn pdf(pages: &[Canvas], size: (f32, f32), title: &str) -> Vec<u8> {
    let mut out: Vec<u8> = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    let n = pages.len();
    let obj = |out: &mut Vec<u8>, offsets: &mut Vec<usize>, body: &[u8]| {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", offsets.len()).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 3 + 3 * i)).collect();
    obj(&mut out, &mut offsets, b"<< /Type /Catalog /Pages 2 0 R >>");
    obj(&mut out, &mut offsets, format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")).as_bytes());
    let (pw, ph) = size;
    for (i, page) in pages.iter().enumerate() {
        let (image, content) = (4 + 3 * i, 5 + 3 * i);
        obj(&mut out, &mut offsets, format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.2} {ph:.2}] /Resources << /XObject << /Im0 {image} 0 R >> >> /Contents {content} 0 R >>").as_bytes());
        let rgb: Vec<u8> = page.data().as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        let data = miniz_oxide::deflate::compress_to_vec_zlib(&rgb, 6);
        let mut body = format!("<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n", page.width(), page.height(), data.len()).into_bytes();
        body.extend_from_slice(&data);
        body.extend_from_slice(b"\nendstream");
        obj(&mut out, &mut offsets, &body);
        let draw = format!("q {pw:.2} 0 0 {ph:.2} 0 0 cm /Im0 Do Q");
        obj(&mut out, &mut offsets, format!("<< /Length {} >>\nstream\n{draw}\nendstream", draw.len()).as_bytes());
    }
    // The title as UTF-16BE, as PDF text strings may be.
    let title_hex: String = std::iter::once(0xFEFFu16).chain(title.encode_utf16()).map(|u| format!("{u:04X}")).collect();
    obj(&mut out, &mut offsets, format!("<< /Title <{title_hex}> /Producer (Chrominos) /Creator (Chrominos) >>").as_bytes());
    let info = offsets.len();
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
    for o in &offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R /Info {info} 0 R >>\nstartxref\n{xref}\n%%EOF\n", offsets.len() + 1).as_bytes());
    out
}

/// A file name from a title, as Chrome names a saved PDF: characters
/// file systems refuse become `_`; "document" if nothing is left.
#[must_use]
pub fn file_stem(title: &str) -> String {
    let s: String = title.trim().chars().map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '_' } else { c }).collect();
    let s = s.trim_matches('.').trim().to_owned();
    if s.is_empty() { "document".to_owned() } else { s.chars().take(200).collect() }
}

/// Sends a PDF to a CUPS printer (`lp -d`).
///
/// # Errors
/// The file cannot be written or `lp` fails.
pub fn send_to_printer(bytes: &[u8], printer: &str) -> std::io::Result<()> {
    let path = std::env::temp_dir().join(format!("chrominos-print-{}.pdf", std::process::id()));
    std::fs::write(&path, bytes)?;
    let status = std::process::Command::new("lp").arg("-d").arg(printer).arg(&path).status();
    let _ = std::fs::remove_file(&path);
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(std::io::Error::other(format!("lp exited with {s}"))),
        Err(e) => Err(e),
    }
}

pub(crate) fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            s.push(if i <= c.len() { char::from(T[(n >> shift) as usize & 63]) } else { '=' });
        }
    }
    s
}

/// `doc` printed with `o` as a PDF; `Err` if `o`'s pages name none.
fn render_pdf(doc: &PrintLayout, o: &Options) -> Result<Vec<u8>, String> {
    let pages = breaks(&doc.unbreakable, &doc.starts, &doc.paragraphs, doc.height, o.content_size().1);
    let total = pages.len();
    let chosen = chosen(o, total).map_err(|()| "Page range exceeds page count".to_owned())?;
    let canvases: Vec<Canvas> = chosen.iter().filter_map(|n| render_page(doc, o, pages[n - 1], *n, total, PDF_SCALE)).collect();
    let (w, h) = o.page_size();
    Ok(pdf(&canvases, (w * 0.75, h * 0.75), &doc.title))
}

/// Page.printToPDF (DevTools): `page` printed with Chrome's parameters.
///
/// # Errors
/// The page range names no page.
pub fn print_to_pdf(page: &mut chrominos_engine::Page, params: &Value) -> Result<Vec<u8>, String> {
    let o = Options::from_cdp(params);
    let (w, h) = o.layout_size();
    render_pdf(&page.print_layout(w, h), &o)
}

/// What the dialog ended with.
pub enum Outcome {
    Cancel,
    /// Save the PDF (asking where), named after the title.
    Save(Vec<u8>, String),
    /// Send the PDF to this printer.
    Print(Vec<u8>, String),
}

/// The print under way: the document, the layout last made of it, and
/// who hears the outcome.
struct Job {
    doc: PageHandle,
    laid_out: Option<((u32, u32), Arc<PrintLayout>)>,
    done: Arc<dyn Fn(Outcome) + Send + Sync>,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);

fn job() -> std::sync::MutexGuard<'static, Option<Job>> {
    JOB.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts printing the document `doc`; `done` hears how it ended.
pub fn begin(doc: PageHandle, done: Arc<dyn Fn(Outcome) + Send + Sync>) {
    *job() = Some(Job { doc, laid_out: None, done });
}

/// Ends the job (the dialog closed).
pub fn end() {
    *job() = None;
}

/// The document laid out for `o` (made again only when its size changes).
fn layout_for(o: &Options) -> Option<Arc<PrintLayout>> {
    let size = o.layout_size();
    let doc = {
        let j = job();
        let j = j.as_ref()?;
        if let Some((s, l)) = &j.laid_out
            && *s == size
        {
            return Some(Arc::clone(l));
        }
        j.doc.clone()
    };
    let laid = Arc::new(doc.call(move |p| p.print_layout(size.0, size.1))?);
    if let Some(j) = job().as_mut() {
        j.laid_out = Some((size, Arc::clone(&laid)));
    }
    Some(laid)
}

/// The pages `o` prints: all, or the custom ones; with how many there are.
fn chosen(o: &Options, total: usize) -> Result<Vec<usize>, ()> {
    match &o.pages {
        Some(text) => parse_ranges(text, total),
        None => Ok((1..=total).collect()),
    }
}

/// Printers, as CUPS lists them (`lpstat -e`).
fn printers() -> Vec<String> {
    std::process::Command::new("lpstat").arg("-e").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect()).unwrap_or_default()
}

/// `chrominos.send('print.*')` for `chrominos://print`; the rest goes on
/// down the chain.
pub fn webui(name: &str, args: &Value) -> Option<Value> {
    match name {
        "print.get" => {
            let d = Options::default();
            let title = layout_for(&d).map(|l| l.title.clone()).unwrap_or_default();
            Some(json!({"papers": PAPERS.iter().map(|p| p.name).collect::<Vec<_>>(), "paper": default_paper(), "printers": printers(), "title": title}))
        }
        "print.preview" => {
            let o = Options::from_json(args);
            let Some(doc) = layout_for(&o) else { return Some(json!({"error": "gone"})) };
            let pages = breaks(&doc.unbreakable, &doc.starts, &doc.paragraphs, doc.height, o.content_size().1);
            let total = pages.len();
            let Ok(chosen) = chosen(&o, total) else { return Some(json!({"total": total, "invalid": true})) };
            let images: Vec<String> = chosen.iter().filter_map(|n| render_page(&doc, &o, pages[n - 1], *n, total, PREVIEW_SCALE)).filter_map(|c| c.encode_png().ok()).map(|png| format!("data:image/png;base64,{}", base64(&png))).collect();
            let (w, h) = o.page_size();
            Some(json!({"total": total, "pages": chosen, "images": images, "width": w, "height": h}))
        }
        "print.save" | "print.print" => {
            let o = Options::from_json(args);
            let doc = layout_for(&o)?;
            let bytes = render_pdf(&doc, &o).ok()?;
            let done = job().as_ref().map(|j| Arc::clone(&j.done))?;
            let printer = args["printer"].as_str().filter(|p| !p.is_empty() && name == "print.print");
            done(match printer {
                Some(p) => Outcome::Print(bytes, p.to_owned()),
                None => Outcome::Save(bytes, doc.title.clone()),
            });
            Some(json!({}))
        }
        "print.cancel" => {
            let done = job().as_ref().map(|j| Arc::clone(&j.done))?;
            done(Outcome::Cancel);
            Some(json!({}))
        }
        _ => crate::prefs::webui(name, args),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pages end above a line the cut would go through, as Chrome's do.
    #[test]
    fn pages_break_between_lines() {
        // Line boxes 24 px tall, one under the other.
        let lines: Vec<(f32, f32)> = (0..17).map(|i| (i as f32 * 24.0, i as f32 * 24.0 + 24.0)).collect();
        let starts: Vec<f32> = lines.iter().map(|l| l.0).collect();
        let pages = breaks(&lines, &starts, &[], 408.0, 100.0);
        // 100 cuts the line at 96..120: the first page ends above it.
        assert_eq!(pages[0], (0.0, 96.0));
        assert!(pages.windows(2).all(|w| w[0].1 == w[1].0), "pages abut");
        assert_eq!(pages.last().unwrap().1, 408.0);
        // A document shorter than a page is one page; what is taller than
        // a page is cut.
        assert_eq!(breaks(&[], &[], &[], 50.0, 100.0), [(0.0, 50.0)]);
        assert_eq!(breaks(&[(0.0, 250.0)], &[0.0], &[], 250.0, 100.0)[0], (0.0, 100.0));
        // A break in the margin between two paragraphs: the next page
        // starts at the second, its margin truncated.
        let paras = [(0.0, 90.0), (106.0, 150.0)];
        assert_eq!(breaks(&paras, &[0.0, 106.0], &[], 150.0, 100.0), [(0.0, 100.0), (106.0, 150.0)]);
    }

    /// No paragraph leaves one line behind or carries one over: orphans
    /// and widows are 2.
    #[test]
    fn paragraphs_keep_two_lines_each_side() {
        let para = |top: f32, n: usize| -> Vec<(f32, f32)> { (0..n).map(|i| (top + 24.0 * i as f32, top + 24.0 * (i as f32 + 1.0))).collect() };
        let check = |paragraph: Vec<(f32, f32)>, expect: f32| {
            let lines = paragraph.clone();
            let starts: Vec<f32> = lines.iter().map(|l| l.0).collect();
            let end = lines.last().unwrap().1;
            assert_eq!(breaks(&lines, &starts, &[paragraph], end, 100.0)[0].1, expect);
        };
        // Two lines, one fits (60..84, 84..108): both go over.
        check(para(60.0, 2), 60.0);
        // Five lines from 0: four fit, one would be a widow; three stay.
        check(para(0.0, 5), 72.0);
        // Three lines from 60: one fits (an orphan), all go over.
        check(para(60.0, 3), 60.0);
        // Three lines from 30, two fit: the widow stays a widow (both
        // rules cannot hold, orphans win), as Chrome breaks them.
        check(para(30.0, 3), 78.0);
    }

    #[test]
    fn custom_page_ranges_read_as_chromes() {
        assert_eq!(parse_ranges("1-3, 5", 6), Ok(vec![1, 2, 3, 5]));
        assert_eq!(parse_ranges("5, 2-", 6), Ok(vec![2, 3, 4, 5, 6]));
        assert_eq!(parse_ranges("2-9", 3), Ok(vec![2, 3]));
        assert!(parse_ranges("7", 6).is_err());
        assert!(parse_ranges("3-1", 6).is_err());
        assert!(parse_ranges("a", 6).is_err());
    }

    /// A4 at the dialog's default margins (1 cm): 718 × 1047 CSS px.
    #[test]
    fn paper_and_margins_are_chromes() {
        let o = Options { paper: paper_size(1), ..Options::default() };
        let (w, h) = o.page_size();
        assert!((w - 793.7).abs() < 0.1 && (h - 1122.5).abs() < 0.1);
        assert_eq!(o.layout_size(), (718, 1047));
        let wide = Options { landscape: true, scale: 0.5, ..o };
        assert_eq!(wide.layout_size(), (2094, 1436));
    }

    /// Page.printToPDF's inches become whole points as Chrome makes them
    /// (the widths Chrome's `@media print and (min-width)` saw).
    #[test]
    fn devtools_paper_is_rounded_as_chromes() {
        let width = |pw: f64, m: f64| Options::from_cdp(&json!({"paperWidth": pw, "marginLeft": m, "marginRight": m})).content_size().0;
        for (pw, m, chrome) in [(8.0, 0.3, 712.0), (8.0, 0.1, 749.33), (8.0, 0.4, 693.33), (8.267_716_535, 0.0, 794.67), (8.1, 0.0, 778.67), (8.267_716_535, 0.4, 720.0)] {
            assert!((width(pw, m) - chrome).abs() < 0.01, "{pw} in, {m} in margins: {} (Chrome {chrome})", width(pw, m));
        }
        let d = Options::from_cdp(&json!({}));
        assert_eq!((d.paper, d.headers), ((816.0, 1056.0), false));
    }

    /// The PDF is well formed: objects in order, an xref that points at
    /// them, and one image per page.
    #[test]
    fn pdfs_are_well_formed() {
        let mut c = Canvas::new(4, 4).unwrap();
        c.clear(Color::WHITE);
        let bytes = pdf(&[c], (100.0, 200.0), "Ünïcode");
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.starts_with("%PDF-1.4"));
        assert!(text.ends_with("%%EOF\n"));
        assert!(text.contains("/Count 1") && text.contains("/MediaBox [0 0 100.00 200.00]"));
        let xref: usize = text.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        // Offsets are of bytes (the image streams are binary).
        assert!(bytes[xref..].starts_with(b"xref"));
        let table = String::from_utf8_lossy(&bytes[xref..]);
        for (i, line) in table.lines().skip(3).take(5).enumerate() {
            let at: usize = line[..10].parse().unwrap();
            assert!(bytes[at..].starts_with(format!("{} 0 obj", i + 1).as_bytes()), "object {}", i + 1);
        }
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
    }
}
