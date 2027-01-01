//! Frame composition: page content + browser chrome → one canvas.
//!
//! Shared by the window (each redraw) and `chrominos screenshot-ui`
//! (offscreen), so the UI comparison exercises exactly what users see.

use crate::browser::Browser;
use chrominos_gfx::{Canvas, Color, DisplayList, GfxError, RectF, VideoHole};
use chrominos_text::FontContext;
use chrominos_ui::BrowserUi;

/// Renders a full window frame of `width`×`height` CSS px at device scale
/// `scale`.
///
/// # Errors
/// Fails for a zero-sized window.
pub fn compose(browser: &Browser, ui: &BrowserUi, width: f32, height: f32, scale: f32) -> Result<Canvas, GfxError> {
    let mut kept = None;
    Retained::compose(&mut kept, browser, ui, width, height, scale, false)?;
    kept.map(|k: Retained| k.canvas).ok_or(GfxError::InvalidSize)
}

/// The window's last frame and what was drawn into it: the next frame
/// repaints only where its display lists draw differently (NFR-PERF-20).
/// A video frame is then the video's rectangle, not the whole window,
/// which software rasterisation cannot redraw thirty times a second.
pub struct Retained {
    canvas: Canvas,
    page: DisplayList,
    ui: DisplayList,
    /// Size, device scale, zoom and scroll offset the frame was drawn at.
    key: [f32; 6],
    /// The device pixels (`[x0, y0, x1, y1)`) the last `compose` drew
    /// again; `None` after a whole frame.
    damage: Option<Vec<[u32; 4]>>,
    /// Where videos were left transparent for layers of their own
    /// (ADR-0034). A visible video is drawn again by every `compose` (its
    /// frame counts as changed), so this is always up to date.
    holes: Vec<VideoHole>,
}

/// Damage beyond this share of the window is repainted whole: each
/// rectangle walks the display list again.
const WHOLE: f32 = 0.6;

/// What a frame shows: the page and the browser's chrome, as drawn.
struct Scene<'a> {
    /// The page's display list and what its embeds paint.
    page: Option<(&'a DisplayList, &'a chrominos_engine::EmbedSnapshot)>,
    ui: &'a DisplayList,
    /// Window size in CSS px.
    width: f32,
    height: f32,
    /// Height of the chrome above the page.
    top: f32,
    zoom: f32,
    scale: f32,
    scroll_y: f32,
    video_holes: bool,
}

/// Rows and columns drawn around a part of the frame rasterised apart and
/// then dropped: shapes its edge cuts are anti-aliased against that clip
/// within a corner radius or so of it.
const OVERLAP: u32 = 16;

impl Scene<'_> {
    /// Draws the device pixels `[x0, y0, x1, y1)` of the frame, with
    /// [`OVERLAP`] around them, into a canvas of their own: the canvas,
    /// where the region's top left is in it, and the video holes left
    /// (in frame pixels).
    fn draw(&self, [x0, y0, x1, y1]: [u32; 4], (fw, fh): (u32, u32)) -> Option<(Canvas, (u32, u32), Vec<chrominos_gfx::VideoHole>)> {
        let (ex0, ey0) = (x0.saturating_sub(OVERLAP), y0.saturating_sub(OVERLAP));
        let (ex1, ey1) = ((x1 + OVERLAP).min(fw), (y1 + OVERLAP).min(fh));
        let mut canvas = Canvas::new(ex1.checked_sub(ex0)?, ey1.checked_sub(ey0)?).ok()?;
        canvas.set_scale(self.scale);
        canvas.set_video_holes(self.video_holes);
        canvas.clear(Color::WHITE);
        // Window CSS px of the canvas's top left.
        #[allow(clippy::cast_precision_loss)]
        let (ox, oy) = (ex0 as f32 / self.scale, ey0 as f32 / self.scale);
        if let Some((list, embeds)) = self.page {
            // Clipped to the viewport below the chrome; the page draws
            // `zoom` times larger.
            canvas.push_clip(RectF::new(-ox, self.top - oy, self.width, self.height - self.top));
            canvas.set_scale(self.scale * self.zoom);
            // The canvas is a part of the frame: sticky boxes are placed in
            // the whole viewport.
            canvas.set_scrollport(Some((self.width / self.zoom, (self.height - self.top) / self.zoom)));
            canvas.draw_scrolled_with(
                list,
                FontContext::global(),
                -ox / self.zoom,
                (self.top - oy) / self.zoom,
                self.scroll_y,
                &mut |c, id, area| embeds.paint_embed(c, id, area),
            );
            canvas.set_scale(self.scale);
            canvas.pop_clip();
        }
        canvas.draw_display_list(self.ui, FontContext::global(), -ox, -oy);
        #[allow(clippy::cast_precision_loss)]
        let holes = canvas
            .take_video_holes()
            .into_iter()
            .map(|mut h| {
                h.frame.x += ex0 as f32;
                h.frame.y += ey0 as f32;
                h.clip.x += ex0 as f32;
                h.clip.y += ey0 as f32;
                h
            })
            .collect();
        Some((canvas, (x0 - ex0, y0 - ey0), holes))
    }
}

/// One window frame as the main thread hands it to the compositor thread
/// (ADR-0036, stage 3): what the page and the chrome paint, and where,
/// detached from the browser.
#[cfg(target_os = "macos")]
pub struct Commit {
    /// The active page's display list.
    pub page: Option<std::sync::Arc<DisplayList>>,
    /// What its embeds paint.
    pub embeds: std::sync::Arc<chrominos_engine::EmbedSnapshot>,
    /// The chrome's display list.
    pub ui: DisplayList,
    /// Window size (CSS px), device scale, zoom and scroll offset.
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub zoom: f32,
    pub scroll_y: f32,
    /// Where the page starts (under the bookmarks bar while shown).
    pub top: f32,
    /// The frames the page's videos show now: id, time, frame.
    pub videos: Vec<(usize, i64, std::sync::Arc<chrominos_engine::VideoFrame>)>,
}

#[cfg(target_os = "macos")]
impl Commit {
    /// The browser's current frame.
    pub fn new(browser: &Browser, ui: &BrowserUi, width: f32, height: f32, scale: f32) -> Self {
        let tab = browser.tabs.get(browser.active);
        let view = tab.and_then(|t| t.page.as_ref()).map(crate::renderer::PageHost::view);
        Self {
            page: view.as_ref().map(|v| std::sync::Arc::clone(&v.list)),
            embeds: view.as_ref().map(|v| std::sync::Arc::clone(&v.embeds)).unwrap_or_default(),
            ui: ui.paint(width, FontContext::global()),
            width,
            height,
            scale,
            zoom: browser.zoom,
            scroll_y: tab.map_or(0.0, |t| t.scroll_y),
            top: ui.content_top(),
            videos: view.map(|v| v.videos.clone()).unwrap_or_default(),
        }
    }
}

/// What the GPU's last window frame drew (ADR-0036): the next draws again
/// only where its display lists draw differently.
#[cfg(target_os = "macos")]
pub struct GpuKept {
    page: std::sync::Arc<DisplayList>,
    ui: DisplayList,
    /// Size, device scale, zoom and scroll offset it was drawn at.
    key: [f32; 6],
    /// Videos left as holes for layers.
    videos: Vec<usize>,
    /// Whether the page was drawn in tiles (the rasteriser's tiles are
    /// then up to date with `page`).
    tiled: bool,
}

/// A window frame drawn with the GPU into the frame it keeps (ADR-0036).
#[cfg(target_os = "macos")]
pub struct GpuFrame {
    /// Device size.
    pub width: u32,
    pub height: u32,
    /// The device rectangles drawn again; `None` for all of it.
    pub damage: Option<Vec<[u32; 4]>>,
    /// Where videos were left as holes (device px).
    pub holes: Vec<VideoHole>,
}

/// Draws the window frame `c` with the GPU: the page below the chrome,
/// scrolled and zoomed as [`Retained::compose`] draws it, then the chrome;
/// only where it differs from the frame `kept` describes. The page's
/// scrolling content is kept in tiles where it can be (stage 2). With
/// `video_holes`, playing videos are left transparent.
#[cfg(target_os = "macos")]
pub fn draw_gpu(gpu: &mut chrominos_gpu::GpuRaster, kept: &mut Option<GpuKept>, c: &Commit, video_holes: bool) -> GpuFrame {
    let top = c.top;
    let fonts = FontContext::global();
    let (width, height, scale, zoom) = (c.width, c.height, c.scale, c.zoom);
    let px_per_css = scale * zoom;
    let scroll_y = (c.scroll_y * px_per_css).round() / px_per_css;
    let key = [width, height, scale, zoom, top, scroll_y];
    let ui_list = &c.ui;
    let page_list = c.page.clone().unwrap_or_default();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (pw, ph) = ((width * scale).round().max(1.0) as u32, (height * scale).round().max(1.0) as u32);
    let playing = |id: &usize| c.videos.iter().any(|v| v.0 == *id);
    let embed = |canvas: &mut Canvas, id: usize, area: RectF| c.embeds.paint_embed(canvas, id, area);
    let page_clip = RectF::new(0.0, top * scale, width * scale, (height - top) * scale);
    let ui_pass = chrominos_gpu::Pass {
        list: ui_list,
        scale,
        dx: 0.0,
        dy: 0.0,
        scroll_y: 0.0,
        clip: None,
        embed: None,
        video_holes: false,
        layer: chrominos_gpu::Layering::All,
    };

    // The page's scrolling content in tiles, its fixed and sticky content
    // and the chrome over them (stage 2): a scroll draws only the tiles it
    // brings into view.
    if c.page.is_some() && chrominos_gpu::can_tile(&page_list) {
        // What changed on the page, from its origin: the tiles there are
        // drawn again (all of them after a frame drawn otherwise, or at
        // another size, scale or zoom).
        let same = kept.as_ref().filter(|k| k.tiled && k.key[..5] == key[..5]);
        let still: Vec<usize> = match same {
            Some(k) if video_holes => k.videos.iter().copied().filter(playing).collect(),
            _ => Vec::new(),
        };
        let invalid =
            same.and_then(|k| chrominos_gfx::damage_scrolled(&k.page, &page_list, 0.0, 0.0, 0.0, 0.0, (width / zoom, 1.0e7), &still));
        let ui_same =
            same.and_then(|k| chrominos_gfx::damage(&k.ui, ui_list, 0.0, 0.0, 0.0, (width, height))).is_some_and(|d| d.is_empty());
        // Nothing changed or moved: nothing to draw.
        let idle = ui_same && invalid.as_ref().is_some_and(Vec::is_empty) && same.is_some_and(|k| k.key[5] == scroll_y);
        if !idle {
            let tiled = chrominos_gpu::TiledPage {
                list: &page_list,
                scale: px_per_css,
                origin: (0.0, top * scale),
                scroll_y,
                clip: page_clip,
                embed: Some(&embed),
                video_holes,
                invalid: invalid.as_deref(),
            };
            let overlay = chrominos_gpu::Pass {
                list: &page_list,
                scale: px_per_css,
                dx: 0.0,
                dy: top / zoom,
                scroll_y,
                clip: Some(page_clip),
                embed: Some(&embed),
                video_holes,
                layer: chrominos_gpu::Layering::Overlay,
            };
            gpu.draw_tiled(&tiled, &[overlay, ui_pass], fonts, pw, ph, Color::WHITE);
        }
        let holes = gpu.video_holes().to_vec();
        *kept = Some(GpuKept { page: page_list, ui: c.ui.clone(), key, videos: holes.iter().map(|h| h.id).collect(), tiled: true });
        return GpuFrame { width: pw, height: ph, damage: if idle { Some(Vec::new()) } else { None }, holes };
    }

    // Damage, as `Retained::compose` finds it; a video shown through a
    // layer needs no repaint for a new frame of it.
    let damage = kept.as_ref().filter(|k| k.key == key && !k.tiled).and_then(|k| {
        let still: Vec<usize> = if video_holes { k.videos.iter().copied().filter(playing).collect() } else { Vec::new() };
        let page_area = RectF::new(0.0, top, width, height - top);
        let view = (width / zoom, height / zoom);
        let mut rects: Vec<RectF> = chrominos_gfx::damage_scrolled(&k.page, &page_list, 0.0, top / zoom, scroll_y, scroll_y, view, &still)?
            .into_iter()
            .map(|r| RectF::new(r.x * zoom, r.y * zoom, r.w * zoom, r.h * zoom).intersect(&page_area))
            .collect();
        rects.extend(chrominos_gfx::damage(&k.ui, ui_list, 0.0, 0.0, 0.0, (width, height))?);
        rects.retain(|r| !r.is_empty());
        merge_rects(&mut rects, 2.0 / scale);
        let area: f32 = rects.iter().map(|r| r.w * r.h).sum();
        (rects.len() <= 8 && area < WHOLE * width * height).then(|| {
            rects
                .iter()
                .map(|r| {
                    // Whole device pixels, a pixel beyond what changed.
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let px = |v: f32, max: u32| (v.max(0.0) as u32).min(max);
                    [
                        px((r.x * scale).floor() - 1.0, pw),
                        px((r.y * scale).floor() - 1.0, ph),
                        px(((r.x + r.w) * scale).ceil() + 1.0, pw),
                        px(((r.y + r.h) * scale).ceil() + 1.0, ph),
                    ]
                })
                .collect::<Vec<_>>()
        })
    });

    let mut passes = Vec::with_capacity(2);
    if c.page.is_some() {
        passes.push(chrominos_gpu::Pass {
            list: &page_list,
            scale: px_per_css,
            dx: 0.0,
            dy: top / zoom,
            scroll_y,
            clip: Some(page_clip),
            embed: Some(&embed),
            video_holes,
            layer: chrominos_gpu::Layering::All,
        });
    }
    passes.push(ui_pass);
    // Nothing changed: nothing to draw.
    if damage.as_ref().is_none_or(|d| !d.is_empty()) {
        gpu.draw(&passes, fonts, pw, ph, Color::WHITE, damage.as_deref());
    }
    let holes = gpu.video_holes().to_vec();
    *kept = Some(GpuKept { page: page_list, ui: c.ui.clone(), key, videos: holes.iter().map(|h| h.id).collect(), tiled: false });
    GpuFrame { width: pw, height: ph, damage, holes }
}

/// Threads that rasterise a large repaint, this one included: one a
/// performance core (`hw.perflevel0.physicalcpu` on Apple silicon; a band
/// on an efficiency core finishes last), or as the environment's
/// `CHROMINOS_RASTER_THREADS` says (1: this thread alone).
static RASTER_WORKERS: std::sync::LazyLock<usize> = std::sync::LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    std::env::var("CHROMINOS_RASTER_THREADS").ok().and_then(|v| v.parse().ok()).or_else(performance_cores).unwrap_or(cores).clamp(1, 16)
});

/// Performance cores, where the system tells them apart.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn performance_cores() -> Option<usize> {
    let mut n: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>();
    // SAFETY: a NUL-terminated name, and an int-sized out buffer whose
    // size is passed.
    let ok =
        unsafe { libc::sysctlbyname(c"hw.perflevel0.physicalcpu".as_ptr(), (&raw mut n).cast(), &raw mut len, std::ptr::null_mut(), 0) }
            == 0;
    usize::try_from(n).ok().filter(|n| ok && *n > 0)
}

#[cfg(not(target_os = "macos"))]
fn performance_cores() -> Option<usize> {
    None
}

/// Runs the calling thread at the priority of the window's own (user
/// interactive), as Chrome's raster workers do while a frame waits.
#[allow(unsafe_code)]
fn interactive() {
    #[cfg(target_os = "macos")]
    // SAFETY: sets the calling thread's own class.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
    }
}

/// Raster threads to use whatever the area, when not 0 (benchmarks).
static RASTER_THREADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Draws `regions` (device px) of `scene` into `canvas`, in horizontal
/// bands on as many threads as there are cores, as Chrome rasterises
/// tiles on worker threads.
fn raster(canvas: &mut Canvas, scene: &Scene<'_>, regions: &[[u32; 4]]) {
    let forced = RASTER_THREADS.load(std::sync::atomic::Ordering::Relaxed);
    let size = (canvas.width(), canvas.height());
    let area: u64 = regions.iter().map(|r| u64::from(r[2].saturating_sub(r[0])) * u64::from(r[3].saturating_sub(r[1]))).sum();
    let threads = if forced > 0 {
        forced
    } else if area < 200_000 {
        1
    } else {
        *RASTER_WORKERS
    };
    // About three bands a thread, so that one held up (by an efficiency
    // core, or a busy machine) holds up a small part of the frame; bands
    // of at least 64 rows, as each is a pass over the display list.
    let mut bands = Vec::new();
    for &[x0, y0, x1, y1] in regions {
        let h = y1.saturating_sub(y0);
        let n = u32::try_from(threads * 3).unwrap_or(1).min(h / 64).max(1);
        let step = h.div_ceil(n);
        let mut y = y0;
        while y < y1 {
            bands.push([x0, y, x1, (y + step).min(y1)]);
            y += step;
        }
    }
    let results: Vec<_> = if threads == 1 || bands.len() == 1 {
        bands.iter().map(|b| scene.draw(*b, size)).collect()
    } else {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let slots: Vec<std::sync::Mutex<Option<_>>> = bands.iter().map(|_| std::sync::Mutex::new(None)).collect();
        let work = || {
            loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(b) = bands.get(i) else { break };
                *slots[i].lock().unwrap_or_else(std::sync::PoisonError::into_inner) = scene.draw(*b, size);
            }
        };
        std::thread::scope(|s| {
            for _ in 1..threads.min(bands.len()) {
                s.spawn(|| {
                    interactive();
                    work();
                });
            }
            // This thread draws too.
            work();
        });
        slots.into_iter().map(|m| m.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner)).collect()
    };
    for (band, result) in bands.iter().zip(results) {
        if let Some((part, (sx, sy), holes)) = result {
            canvas.put(&part, sx, sy, *band);
            for h in holes {
                canvas.add_video_hole(h);
            }
        }
    }
}

/// Joins rectangles that overlap or lie within `gap` of each other: each
/// is a pass over the whole display list, which costs more than the few
/// pixels a join adds.
fn merge_rects(rects: &mut Vec<RectF>, gap: f32) {
    let near = |a: &RectF, b: &RectF| a.x <= b.x + b.w + gap && b.x <= a.x + a.w + gap && a.y <= b.y + b.h + gap && b.y <= a.y + a.h + gap;
    let mut i = 0;
    while i < rects.len() {
        if let Some(j) = (0..rects.len()).find(|&j| j != i && near(&rects[i], &rects[j])) {
            let b = rects.swap_remove(j.max(i));
            let a = rects.swap_remove(j.min(i));
            rects.push(a.union(&b));
            i = 0;
        } else {
            i += 1;
        }
    }
}

/// Device rows next to the view's edges that a scroll draws again: shapes
/// cut by the edge are anti-aliased against its clip within a corner
/// radius or so of it.
const EDGE_ROWS: f32 = 16.0;

impl Retained {
    /// The frame's pixels.
    #[must_use]
    pub fn canvas(&self) -> &Canvas {
        &self.canvas
    }

    /// Where videos show through the frame, for layers behind it.
    #[must_use]
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))] // Where a presenter layers videos.
    pub fn video_holes(&self) -> &[VideoHole] {
        &self.holes
    }

    /// Where the last [`Retained::compose`] changed the frame: `None`
    /// when it drew all of it.
    #[must_use]
    pub fn damage(&self) -> Option<&[[u32; 4]]> {
        self.damage.as_deref()
    }

    /// Brings `kept` up to date with the browser's current state, drawing
    /// a whole frame when there is none to start from or too much changed.
    /// With `video_holes`, playing videos are left transparent for layers
    /// behind the frame ([`Retained::video_holes`]) instead of drawn.
    ///
    /// # Errors
    /// Fails for a zero-sized window.
    pub fn compose(kept: &mut Option<Retained>, browser: &Browser, ui: &BrowserUi, width: f32, height: f32, scale: f32, video_holes: bool) -> Result<(), GfxError> {
        let top = ui.content_top();
        let fonts = FontContext::global();
        let tab = browser.tabs.get(browser.active);
        let view = tab.and_then(|t| t.page.as_ref()).map(crate::renderer::PageHost::view);
        let page = view.as_deref();
        // Drawn at whole device pixels, as Chrome's compositor scrolls:
        // a scroll then moves pixels already drawn by a whole number of
        // rows.
        let px_per_css = scale * browser.zoom;
        let scroll_y = tab.map_or(0.0, |t| (t.scroll_y * px_per_css).round() / px_per_css);
        let key = [width, height, scale, browser.zoom, top, scroll_y];
        let ui_list = ui.paint(width, fonts);
        let empty = DisplayList::default();
        let page_list = page.map_or(&empty, |v| &*v.list);
        let zoom = browser.zoom;

        // Damage in window CSS px: the page's (drawn `zoom` times larger,
        // below the chrome) and the chrome's.
        // A scroll alone (same size, scale and zoom) moves what is drawn:
        // by `shift` device rows.
        let scrolled = kept.as_ref().filter(|k| k.key[..5] == key[..5] && k.key[5] != scroll_y).map(|k| k.key[5]);
        #[allow(clippy::cast_possible_truncation)]
        let shift = scrolled.map_or(0, |old| ((scroll_y - old) * px_per_css).round() as i32);
        let page_area = RectF::new(0.0, top, width, height - top);
        // Videos shown through layers with a frame to show: a new frame
        // or a scroll needs no repaint of them (ADR-0034).
        let still: Vec<usize> = match (kept.as_ref(), page) {
            (Some(k), Some(v)) if video_holes => k.holes.iter().map(|h| h.id).filter(|id| v.videos.iter().any(|f| f.0 == *id)).collect(),
            _ => Vec::new(),
        };
        let damage = kept.as_ref().filter(|k| k.key[..5] == key[..5]).and_then(|k| {
            let view = (width / zoom, height / zoom);
            let mut rects: Vec<RectF> = chrominos_gfx::damage_scrolled(&k.page, page_list, 0.0, top / zoom, k.key[5], scroll_y, view, &still)?
                .into_iter()
                .map(|r| RectF::new(r.x * zoom, r.y * zoom, r.w * zoom, r.h * zoom).intersect(&page_area))
                .collect();
            // The band the scroll uncovered, and a few rows more: what was
            // drawn against the old view's edge is anti-aliased against
            // that clip, and is drawn again.
            #[allow(clippy::cast_precision_loss)]
            let band = if shift == 0 { 0.0 } else { (shift.unsigned_abs() as f32 + EDGE_ROWS) / scale };
            if shift > 0 {
                rects.push(RectF::new(0.0, height - band, width, band));
            } else if shift < 0 {
                rects.push(RectF::new(0.0, top, width, band));
            }
            // Content against the view's edges is drawn against their clip.
            if shift != 0 {
                let edge = EDGE_ROWS / scale;
                rects.push(RectF::new(0.0, top, width, edge));
                rects.push(RectF::new(0.0, height - edge, width, edge));
            }
            rects.extend(chrominos_gfx::damage(&k.ui, &ui_list, 0.0, 0.0, 0.0, (width, height))?);
            rects.retain(|r| !r.is_empty());
            merge_rects(&mut rects, 2.0 / scale);
            let area: f32 = rects.iter().map(|r| r.w * r.h).sum();
            (rects.len() <= 8 && area < WHOLE * width * height).then_some(rects)
        });
        // Only when the rest is repainted from the moved pixels.
        let shift = if damage.is_some() { shift } else { 0 };

        let scene =
            Scene { page: page.map(|v| (&*v.list, &*v.embeds)), ui: &ui_list, width, height, top, zoom, scale, scroll_y, video_holes };
        if let (Some(k), Some(rects)) = (kept.as_mut(), damage) {
            k.canvas.set_scale(scale);
            k.canvas.set_video_holes(video_holes);
            k.canvas.take_video_holes();
            let mut drawn = Vec::with_capacity(rects.len() + 1);
            if shift != 0 {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let page_top = (top * scale).round() as u32;
                let bottom = k.canvas.height();
                k.canvas.shift_rows(page_top, bottom, shift);
                // All of the page's pixels moved: the window takes them all.
                drawn.push([0, page_top, k.canvas.width(), bottom]);
            }
            let (cw, ch) = (k.canvas.width(), k.canvas.height());
            let regions: Vec<[u32; 4]> = rects
                .iter()
                .map(|r| {
                    // Whole device pixels, a pixel beyond what changed.
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let px = |v: f32, max: u32| (v.max(0.0) as u32).min(max);
                    [
                        px((r.x * scale).floor() - 1.0, cw),
                        px((r.y * scale).floor() - 1.0, ch),
                        px(((r.x + r.w) * scale).ceil() + 1.0, cw),
                        px(((r.y + r.h) * scale).ceil() + 1.0, ch),
                    ]
                })
                .collect();
            raster(&mut k.canvas, &scene, &regions);
            drawn.extend(regions);
            k.page.clone_from(page_list);
            k.ui = ui_list;
            k.key = key;
            k.damage = Some(drawn);
            // Holes not repainted are where they were, moved by the scroll.
            let mut holes = k.canvas.take_video_holes();
            #[allow(clippy::cast_precision_loss)]
            let moved = shift as f32;
            #[allow(clippy::cast_precision_loss)]
            let page_px = RectF::new(0.0, (top * scale).round(), k.canvas.width() as f32, k.canvas.height() as f32 - (top * scale).round());
            for h in &k.holes {
                if !still.contains(&h.id) {
                    continue;
                }
                let mut h = *h;
                h.frame.y -= moved;
                h.clip.y -= moved;
                // Not under the chrome, nor out of the window.
                h.clip = h.clip.intersect(&page_px);
                // Partly redrawn (a band the scroll uncovered): the hole is
                // what was moved and what was drawn.
                if !holes.iter_mut().any(|n| n.join(&h)) && !holes.iter().any(|n| n.id == h.id) {
                    holes.push(h);
                }
            }
            k.holes = holes;
            // Debugging (`CHROMINOS_CHECK_DAMAGE`): the frame must equal one
            // drawn from scratch.
            static CHECK: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("CHROMINOS_CHECK_DAMAGE").is_some());
            if *CHECK {
                let mut fresh = None;
                if Retained::compose(&mut fresh, browser, ui, width, height, scale, video_holes).is_ok()
                    && let Some(f) = fresh
                {
                    let w = k.canvas.width() as usize;
                    let bad: Vec<usize> = k
                        .canvas
                        .data()
                        .chunks(4)
                        .zip(f.canvas.data().chunks(4))
                        .enumerate()
                        .filter(|(_, (x, y))| x.iter().zip(y.iter()).any(|(p, q)| p.abs_diff(*q) > 8))
                        .map(|(i, _)| i)
                        .collect();
                    if !bad.is_empty() {
                        let (y0, y1) = (bad.iter().map(|i| i / w).min().unwrap_or(0), bad.iter().map(|i| i / w).max().unwrap_or(0));
                        eprintln!(
                            "[damage-check] {} px differ, rows {y0}..{y1}; scroll {scroll_y}, shift {shift}, rects {:?}",
                            bad.len(),
                            k.damage
                        );
                    }
                }
            }
            return Ok(());
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (pw, ph) = ((width * scale).round().max(1.0) as u32, (height * scale).round().max(1.0) as u32);
        // The old frame's canvas is drawn over when the size is the same:
        // its layers are kept.
        let mut canvas = match kept.take() {
            Some(k) if k.canvas.width() == pw && k.canvas.height() == ph => k.canvas,
            _ => Canvas::new(pw, ph)?,
        };
        canvas.set_scale(scale);
        canvas.set_video_holes(video_holes);
        canvas.take_video_holes();
        raster(&mut canvas, &scene, &[[0, 0, pw, ph]]);
        let holes = canvas.take_video_holes();
        *kept = Some(Retained { canvas, page: page_list.clone(), ui: ui_list, key, damage: None, holes });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrominos_engine::{Page, Viewport};

    /// A page with what scrolling must keep right: fixed and sticky
    /// content, a transformed section, rounded boxes, scaled images.
    fn page_html() -> String {
        let mut rows = String::new();
        for i in 0..80 {
            rows.push_str(&format!("<div class=row style='background: hsl({}, 60%, 80%)'>row {i}<img width=37 height=21 src='data:image/svg+xml,%3Csvg xmlns=%22http://www.w3.org/2000/svg%22 width=%2210%22 height=%2210%22%3E%3Crect width=%2210%22 height=%2210%22 fill=%22red%22/%3E%3C/svg%3E'></div>", i * 7 % 360));
        }
        format!(
            "<!doctype html><style>body {{ margin: 0; font: 13px sans-serif }} header {{ position: fixed; top: 0; left: 0; right: 0; height: 40px; background: #333; color: white; z-index: 2 }}\
             .t {{ transform: translateZ(0); margin-top: 50px }} .row {{ height: 31.5px; border-radius: 8px; margin: 3px 10px }} h2 {{ position: sticky; top: 40px; background: yellow; margin: 0 }}\
             footer {{ position: sticky; bottom: 0; height: 30px; border: 1px solid; border-radius: 12px; background: #cfc }}</style>\
             <header>header</header><div class=t><h2>sticky</h2>{rows}<footer>stuck to the bottom</footer></div>"
        )
    }

    /// The compositor thread scrolls by drawing the last commit at a new
    /// offset (ADR-0036, stage 3): each such frame equals one drawn from
    /// scratch at that offset.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_commit_drawn_at_new_offsets_matches_frames_drawn_afresh() {
        let Some(mut gpu) = chrominos_gpu::GpuRaster::new() else { return };
        let (w, h, scale) = (400.0, 300.0, 2.0);
        let mut b = Browser::new(Viewport::new(400, 300 - BrowserUi::top_height() as u32));
        let req = b.new_tab(chrominos_net::Url::parse("about:blank").unwrap());
        // Fixed and sticky content over scrolling rows, no transform: drawn
        // in tiles.
        let html = page_html().replace("<div class=t>", "<div style='margin-top:50px'>");
        let page = Page::from_html(&html, Some(req.url.clone()), req.viewport);
        assert!(b.complete(req.tab_id, req.nav_id, Ok(page), &req.url));
        let ui = BrowserUi::default();
        let mut commit = Commit::new(&b, &ui, w, h, scale);
        assert!(chrominos_gpu::can_tile(commit.page.as_ref().unwrap()));
        let mut kept = None;
        draw_gpu(&mut gpu, &mut kept, &commit, false);
        for y in [37.5, 57.5, 61.0, 21.0, 431.0] {
            commit.scroll_y = y;
            draw_gpu(&mut gpu, &mut kept, &commit, false);
            let scrolled = gpu.read_frame();
            let mut fresh_gpu = chrominos_gpu::GpuRaster::new().unwrap();
            draw_gpu(&mut fresh_gpu, &mut None, &commit, false);
            let fresh = fresh_gpu.read_frame();
            let bad =
                scrolled.chunks(4).zip(fresh.chunks(4)).filter(|(a, f)| a.iter().zip(f.iter()).any(|(p, q)| p.abs_diff(*q) > 1)).count();
            assert_eq!(bad, 0, "scrolled to {y}");
        }
    }

    #[test]
    fn a_wheel_says_what_it_scrolled() {
        let mut b = Browser::new(Viewport::new(400, 300));
        let req = b.new_tab(chrominos_net::Url::parse("about:blank").unwrap());
        let html = "<!doctype html><body style='margin:0'><div style='overflow:auto;width:200px;height:100px'><div style='height:500px'></div></div><div style='height:2000px'></div>";
        let page = Page::from_html(html, Some(req.url.clone()), req.viewport);
        assert!(b.complete(req.tab_id, req.nav_id, Ok(page), &req.url));
        assert_eq!(b.wheel(300.0, 50.0, 0.0, -40.0), crate::browser::Scrolled::Nothing, "at the top already");
        let before = b.active_page().unwrap().view().list.clone();
        assert_eq!(
            b.wheel(50.0, 50.0, 0.0, 40.0),
            crate::browser::Scrolled::Page,
            "the scrollable box under the pointer: the page decides"
        );
        assert_eq!(b.wheel(300.0, 50.0, 0.0, 40.0), crate::browser::Scrolled::Viewport, "elsewhere the viewport scrolls at once");
        assert!((b.active_tab().scroll_y - 40.0).abs() < 0.01);
        // The box scrolled on the page's thread: the view shows it.
        b.active_page().unwrap().sync();
        assert!(!std::sync::Arc::ptr_eq(&before, &b.active_page().unwrap().view().list));
    }

    #[test]
    fn scrolling_moves_pixels_and_repaints_exactly_what_it_must() {
        // ADR-0035: a scroll moves what is drawn and repaints the rest; the
        // frame must equal one drawn from scratch.
        let (w, h, scale) = (400.0, 300.0, 2.0);
        let mut b = Browser::new(Viewport::new(400, 300 - BrowserUi::top_height() as u32));
        let req = b.new_tab(chrominos_net::Url::parse("about:blank").unwrap());
        let page = Page::from_html(&page_html(), Some(req.url.clone()), req.viewport);
        assert!(b.complete(req.tab_id, req.nav_id, Ok(page), &req.url));
        let ui = BrowserUi::default();
        let mut kept = None;
        Retained::compose(&mut kept, &b, &ui, w, h, scale, false).unwrap();
        let (mut failures, mut partial) = (0, 0);
        for dy in [37.5, 20.0, 3.25, -40.0, 410.0, -17.0] {
            b.scroll_by(dy);
            Retained::compose(&mut kept, &b, &ui, w, h, scale, false).unwrap();
            let k = kept.as_ref().unwrap();
            partial += usize::from(k.damage().is_some());
            let fresh = compose(&b, &ui, w, h, scale).unwrap();
            let (a, f) = (k.canvas().data(), fresh.data());
            let bad: Vec<usize> = a
                .chunks(4)
                .zip(f.chunks(4))
                .enumerate()
                .filter(|(_, (x, y))| x.iter().zip(y.iter()).any(|(p, q)| p.abs_diff(*q) > 2))
                .map(|(i, _)| i)
                .collect();
            if !bad.is_empty() {
                let rows: std::collections::BTreeSet<usize> = bad.iter().map(|i| i / 800).collect();
                eprintln!(
                    "dy {dy}: {} px differ, rows {:?}, x {}..{}, damage {:?}",
                    bad.len(),
                    rows,
                    bad.iter().map(|i| i % 800).min().unwrap(),
                    bad.iter().map(|i| i % 800).max().unwrap(),
                    k.damage()
                );
            }
            // A few edge pixels may round differently: bands are drawn at
            // their own offsets. A missed repaint is thousands.
            if bad.len() > 8 {
                failures += 1;
            }
        }
        assert_eq!(failures, 0, "scrolled frames equal frames drawn from scratch");
        assert!(partial >= 4, "small scrolls redraw only part of the frame ({partial} did)");
    }

    /// A player's controls repaint over its video while the page is
    /// scrolled: the hole stays all of the video in view, as a frame drawn
    /// from scratch has it, or the picture is cut to what was repainted.
    #[test]
    fn a_partial_repaint_keeps_the_whole_video_hole() {
        let clip = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets/frames-320x240-high.mp4").canonicalize().unwrap();
        let url = chrominos_net::Url::from_file_path(&clip).unwrap();
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for top in ["40px", "40.33px", "41.5px", "40.67px"] {
                let (w, h) = (600.0, 500.0);
                let mut b = Browser::new(Viewport::new(600, 500 - BrowserUi::top_height() as u32));
                let req = b.new_tab(chrominos_net::Url::parse("about:blank").unwrap());
                let html = format!("<!doctype html><body style='margin:0'><div style='position:relative;margin:{top} 16px;width:500.33px;height:375.25px'><video src='{url}' style='width:100%;height:100%'></video><div id=c style='position:absolute;left:20px;bottom:10px;width:60px;height:20px;background:red'></div></div><div style='height:3000px'></div><script>addEventListener('click', () => {{ const c = document.getElementById('c'); c.style.background = c.style.background === 'blue' ? 'red' : 'blue'; }});</script>");
                let page = Page::from_html(&html, Some(url.clone()), req.viewport);
                assert!(b.complete(req.tab_id, req.nav_id, Ok(page), &req.url));
                let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
                while b.active_page().unwrap().view().videos.is_empty() && std::time::Instant::now() < end {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                let ui = BrowserUi::default();
                let mut kept = None;
                Retained::compose(&mut kept, &b, &ui, w, h, scale, true).unwrap();
                assert_eq!(kept.as_ref().unwrap().video_holes().len(), 1);
                let mut partial = 0;
                for dy in [0.0, 37.0, -20.0, 0.0, 101.0, -60.0] {
                    b.scroll_by(dy);
                    let host = b.active_page().unwrap();
                    host.send(|p, _| p.pointer_down(300.0, 100.0));
                    host.send(|p, _| p.pointer_up(300.0, 100.0));
                    host.sync();
                    std::thread::sleep(std::time::Duration::from_millis(30));
                    Retained::compose(&mut kept, &b, &ui, w, h, scale, true).unwrap();
                    let k = kept.as_ref().unwrap();
                    partial += usize::from(k.damage().is_some());
                    let mut fresh = None;
                    Retained::compose(&mut fresh, &b, &ui, w, h, scale, true).unwrap();
                    let f = fresh.unwrap();
                    let seen = |h: &VideoHole| h.frame.intersect(&h.clip);
                    let close = |a: RectF, b: RectF| [a.x - b.x, a.y - b.y, a.w - b.w, a.h - b.h].iter().all(|d| d.abs() <= 1.0);
                    let (a, c) = (k.video_holes().iter().map(seen).collect::<Vec<_>>(), f.video_holes().iter().map(seen).collect::<Vec<_>>());
                    assert!(a.len() == c.len() && a.iter().zip(&c).all(|(a, c)| close(*a, *c)), "{a:?}, from scratch {c:?}; scale {scale}, top {top}, scrolled by {dy}; damage {:?}", k.damage());
                }
                assert!(partial >= 3, "{partial} partial repaints");
            }
        }
    }

    /// Frame times with one raster thread and with all of them
    /// (`cargo test --release -p chrominos-shell raster_bench -- --ignored --nocapture`).
    #[test]
    #[ignore = "a benchmark"]
    fn raster_bench() {
        let (w, h, scale) = (1200.0, 860.0, 2.0);
        let mut b = Browser::new(Viewport::new(1200, 860 - BrowserUi::top_height() as u32));
        let req = b.new_tab(chrominos_net::Url::parse("about:blank").unwrap());
        let page = Page::from_html(&page_html(), Some(req.url.clone()), req.viewport);
        assert!(b.complete(req.tab_id, req.nav_id, Ok(page), &req.url));
        let ui = BrowserUi::default();
        let mut times: [(Vec<u128>, Vec<u128>); 2] = Default::default();
        for round in 0..20 {
            for (i, threads) in [1, 0].into_iter().enumerate() {
                RASTER_THREADS.store(threads, std::sync::atomic::Ordering::Relaxed);
                let t = std::time::Instant::now();
                let mut kept = None;
                Retained::compose(&mut kept, &b, &ui, w, h, scale, false).unwrap();
                let full = t.elapsed().as_micros();
                let dy = if round % 2 == 0 { 60.0 } else { -60.0 };
                b.scroll_by(dy);
                let t = std::time::Instant::now();
                Retained::compose(&mut kept, &b, &ui, w, h, scale, false).unwrap();
                let scrolled = t.elapsed().as_micros();
                b.scroll_by(-dy);
                times[i].0.push(full);
                times[i].1.push(scrolled);
            }
        }
        RASTER_THREADS.store(0, std::sync::atomic::Ordering::Relaxed);
        let median = |v: &mut Vec<u128>| {
            v.sort_unstable();
            v[v.len() / 2]
        };
        for (name, (f, s)) in ["1 thread", "all threads"].iter().zip(times.iter_mut()) {
            eprintln!("{name}: full {} us, scrolled {} us", median(f), median(s));
        }
    }
}
