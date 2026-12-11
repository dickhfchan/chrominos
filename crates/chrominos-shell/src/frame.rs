//! Frame composition: page content + browser chrome → one canvas.
//!
//! Shared by the window (each redraw) and `chrominos screenshot-ui`
//! (offscreen), so the UI comparison exercises exactly what users see.

use crate::browser::Browser;
use chrominos_gfx::{Canvas, Color, DisplayList, GfxError, RectF};
use chrominos_text::FontContext;
use chrominos_ui::BrowserUi;

/// Renders a full window frame of `width`×`height` CSS px at device scale
/// `scale`.
///
/// # Errors
/// Fails for a zero-sized window.
pub fn compose(browser: &Browser, ui: &BrowserUi, width: f32, height: f32, scale: f32) -> Result<Canvas, GfxError> {
    let mut kept = None;
    Retained::compose(&mut kept, browser, ui, width, height, scale)?;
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
}

/// Damage beyond this share of the window is repainted whole: each
/// rectangle walks the display list again.
const WHOLE: f32 = 0.6;

impl Retained {
    /// The frame's pixels.
    #[must_use]
    pub fn canvas(&self) -> &Canvas {
        &self.canvas
    }

    /// Where the last [`Retained::compose`] changed the frame: `None`
    /// when it drew all of it.
    #[must_use]
    pub fn damage(&self) -> Option<&[[u32; 4]]> {
        self.damage.as_deref()
    }

    /// Brings `kept` up to date with the browser's current state, drawing
    /// a whole frame when there is none to start from or too much changed.
    ///
    /// # Errors
    /// Fails for a zero-sized window.
    pub fn compose(kept: &mut Option<Retained>, browser: &Browser, ui: &BrowserUi, width: f32, height: f32, scale: f32) -> Result<(), GfxError> {
        let top = BrowserUi::top_height();
        let fonts = FontContext::global();
        let tab = browser.tabs.get(browser.active);
        let page = tab.and_then(|t| t.page.as_ref());
        let scroll_y = tab.map_or(0.0, |t| t.scroll_y);
        let key = [width, height, scale, browser.zoom, scroll_y];
        let ui_list = ui.paint(width, fonts);
        let empty = DisplayList::default();
        let page_list = page.map_or(&empty, |p| p.display_list());
        let zoom = browser.zoom;

        // Damage in window CSS px: the page's (drawn `zoom` times larger,
        // below the chrome) and the chrome's.
        let damage = kept.as_ref().filter(|k| k.key == key).and_then(|k| {
            let view = (width / zoom, height / zoom);
            let mut rects: Vec<RectF> = chrominos_gfx::damage(&k.page, page_list, 0.0, top / zoom, scroll_y, view)?
                .into_iter()
                .map(|r| RectF::new(r.x * zoom, r.y * zoom, r.w * zoom, r.h * zoom).intersect(&RectF::new(0.0, top, width, height - top)))
                .collect();
            rects.extend(chrominos_gfx::damage(&k.ui, &ui_list, 0.0, 0.0, 0.0, (width, height))?);
            rects.retain(|r| !r.is_empty());
            let area: f32 = rects.iter().map(|r| r.w * r.h).sum();
            (rects.len() <= 8 && area < WHOLE * width * height).then_some(rects)
        });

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
            let mut drawn = Vec::with_capacity(rects.len());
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
            k.damage = Some(drawn);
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
        canvas.clear(Color::WHITE);
        draw(&mut canvas);
        *kept = Some(Retained { canvas, page: page_list.clone(), ui: ui_list, key, damage: None });
        Ok(())
    }
}
