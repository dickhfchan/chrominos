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
    key: [f32; 5],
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
        let top = BrowserUi::top_height();
        let fonts = FontContext::global();
        let tab = browser.tabs.get(browser.active);
        let page = tab.and_then(|t| t.page.as_ref());
        // Drawn at whole device pixels, as Chrome's compositor scrolls:
        // a scroll then moves pixels already drawn by a whole number of
        // rows.
        let px_per_css = scale * browser.zoom;
        let scroll_y = tab.map_or(0.0, |t| (t.scroll_y * px_per_css).round() / px_per_css);
        let key = [width, height, scale, browser.zoom, scroll_y];
        let ui_list = ui.paint(width, fonts);
        let empty = DisplayList::default();
        let page_list = page.map_or(&empty, |p| p.display_list());
        let zoom = browser.zoom;

        // Damage in window CSS px: the page's (drawn `zoom` times larger,
        // below the chrome) and the chrome's.
        // A scroll alone (same size, scale and zoom) moves what is drawn:
        // by `shift` device rows.
        let scrolled = kept.as_ref().filter(|k| k.key[..4] == key[..4] && k.key[4] != scroll_y).map(|k| k.key[4]);
        #[allow(clippy::cast_possible_truncation)]
        let shift = scrolled.map_or(0, |old| ((scroll_y - old) * px_per_css).round() as i32);
        let page_area = RectF::new(0.0, top, width, height - top);
        // Videos shown through layers with a frame to show: a new frame
        // or a scroll needs no repaint of them (ADR-0034).
        let still: Vec<usize> = match (kept.as_ref(), page) {
            (Some(k), Some(p)) if video_holes => k.holes.iter().map(|h| h.id).filter(|id| p.video_frame(*id).is_some()).collect(),
            _ => Vec::new(),
        };
        let damage = kept.as_ref().filter(|k| k.key[..4] == key[..4]).and_then(|k| {
            let view = (width / zoom, height / zoom);
            let mut rects: Vec<RectF> = chrominos_gfx::damage_scrolled(&k.page, page_list, 0.0, top / zoom, k.key[4], scroll_y, view, &still)?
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
            let area: f32 = rects.iter().map(|r| r.w * r.h).sum();
            (rects.len() <= 8 && area < WHOLE * width * height).then_some(rects)
        });
        // Only when the rest is repainted from the moved pixels.
        let shift = if damage.is_some() { shift } else { 0 };

        let draw = |canvas: &mut Canvas| {
            if let Some(page) = page {
                // Clip page content to the viewport area below the chrome;
                // the page draws `zoom` times larger.
                canvas.push_clip(RectF::new(0.0, top, width, height - top));
                canvas.set_scale(scale * zoom);
                page.paint_into(canvas, 0.0, top / zoom, scroll_y);
                canvas.set_scale(scale);
                canvas.pop_clip();
            }
            canvas.draw_display_list(&ui_list, fonts, 0.0, 0.0);
        };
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
            for r in rects {
                // Whole device pixels, a pixel beyond what changed.
                let (x0, y0) = (((r.x * scale).floor() - 1.0) / scale, ((r.y * scale).floor() - 1.0) / scale);
                let (x1, y1) = ((((r.x + r.w) * scale).ceil() + 1.0) / scale, (((r.y + r.h) * scale).ceil() + 1.0) / scale);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let px = |v: f32, max: u32| ((v * scale).round().max(0.0) as u32).min(max);
                drawn.push([px(x0, k.canvas.width()), px(y0, k.canvas.height()), px(x1, k.canvas.width()), px(y1, k.canvas.height())]);
                k.canvas.push_clip(RectF::new(x0, y0, x1 - x0, y1 - y0));
                k.canvas.fill_rect(RectF::new(0.0, 0.0, width * scale, height * scale), Color::WHITE);
                draw(&mut k.canvas);
                k.canvas.pop_clip();
            }
            k.page.clone_from(page_list);
            k.ui = ui_list;
            k.key = key;
            k.damage = Some(drawn);
            // Holes not repainted are where they were, moved by the scroll.
            let mut holes = k.canvas.take_video_holes();
            #[allow(clippy::cast_precision_loss)]
            let moved = shift as f32;
            for h in &k.holes {
                if still.contains(&h.id) && !holes.iter().any(|n| n.id == h.id) {
                    let mut h = *h;
                    h.frame.y -= moved;
                    h.clip.y -= moved;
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
                    let bad: Vec<usize> = k.canvas.data().chunks(4).zip(f.canvas.data().chunks(4)).enumerate().filter(|(_, (x, y))| x.iter().zip(y.iter()).any(|(p, q)| p.abs_diff(*q) > 8)).map(|(i, _)| i).collect();
                    if !bad.is_empty() {
                        let (y0, y1) = (bad.iter().map(|i| i / w).min().unwrap_or(0), bad.iter().map(|i| i / w).max().unwrap_or(0));
                        eprintln!("[damage-check] {} px differ, rows {y0}..{y1}; scroll {scroll_y}, shift {shift}, rects {:?}", bad.len(), k.damage);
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
        canvas.clear(Color::WHITE);
        draw(&mut canvas);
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
             .t {{ transform: translateZ(0); margin-top: 50px }} .row {{ height: 31.5px; border-radius: 8px; margin: 3px 10px }} h2 {{ position: sticky; top: 40px; background: yellow; margin: 0 }}</style>\
             <header>header</header><div class=t><h2>sticky</h2>{rows}</div>"
        )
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
            let bad: Vec<usize> = a.chunks(4).zip(f.chunks(4)).enumerate().filter(|(_, (x, y))| x.iter().zip(y.iter()).any(|(p, q)| p.abs_diff(*q) > 2)).map(|(i, _)| i).collect();
            if !bad.is_empty() {
                let rows: std::collections::BTreeSet<usize> = bad.iter().map(|i| i / 800).collect();
                eprintln!("dy {dy}: {} px differ, rows {:?}, x {}..{}, damage {:?}", bad.len(), rows, bad.iter().map(|i| i % 800).min().unwrap(), bad.iter().map(|i| i % 800).max().unwrap(), k.damage());
            }
            let differ = bad.first().copied();
            if differ.is_some() {
                failures += 1;
            }
        }
        assert_eq!(failures, 0, "scrolled frames equal frames drawn from scratch");
        assert!(partial >= 4, "small scrolls redraw only part of the frame ({partial} did)");
    }
}
