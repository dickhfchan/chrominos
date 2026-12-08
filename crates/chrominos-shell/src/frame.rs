//! Frame composition: page content + browser chrome → one canvas.
//!
//! Shared by the window (each redraw) and `chrominos screenshot-ui`
//! (offscreen), so the UI comparison exercises exactly what users see.

use crate::browser::Browser;
use chrominos_gfx::{Canvas, Color, GfxError, RectF};
use chrominos_text::FontContext;
use chrominos_ui::BrowserUi;

/// Renders a full window frame of `width`×`height` CSS px at device scale
/// `scale`.
///
/// # Errors
/// Fails for a zero-sized window.
pub fn compose(browser: &Browser, ui: &BrowserUi, width: f32, height: f32, scale: f32) -> Result<Canvas, GfxError> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let mut canvas = Canvas::new((width * scale).round().max(1.0) as u32, (height * scale).round().max(1.0) as u32)?;
    canvas.set_scale(scale);
    canvas.clear(Color::WHITE);
    let top = BrowserUi::top_height();
    let fonts = FontContext::global();

    if let Some(tab) = browser.tabs.get(browser.active)
        && let Some(page) = &tab.page
    {
        // Clip page content to the viewport area below the chrome; the
        // page draws `zoom` times larger.
        canvas.push_clip(RectF::new(0.0, top, width, height - top));
        canvas.set_scale(scale * browser.zoom);
        page.paint_into(&mut canvas, 0.0, top / browser.zoom, tab.scroll_y);
        canvas.set_scale(scale);
        canvas.pop_clip();
    }
    canvas.draw_display_list(&ui.paint(width, fonts), fonts, 0.0, 0.0);
    Ok(canvas)
}
