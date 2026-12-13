//! "Create QR code" (⋮ › Cast, save, and share › Create QR code;
//! Chrome's `QRCodeGeneratorBubble`, ADR-0054): a bubble under the
//! omnibox's end with the page's URL as a QR code, the URL (editable:
//! the code follows), Copy (the image) and Download (a PNG).

use crate::paint::{push_text, ui_font, ui_font_weight};
use crate::qr::{self, QrCode};
use crate::theme::Theme;
use crate::{BrowserUi, Omnibox, UiAction, icons};
use chrominos_gfx::{Color, DisplayItem, DisplayList, RectF};
use chrominos_text::FontContext;

const WIDTH: f32 = 320.0;
const PAD: f32 = 20.0;
const CODE: f32 = 240.0;
const FIELD_H: f32 = 36.0;
const BORDER: Color = Color::rgba(0x74, 0x77, 0x75, 0xff);
const BLUE: Color = Color::rgba(0x0b, 0x57, 0xd0, 0xff);
const OUTLINE: Color = Color::rgba(0xa8, 0xc7, 0xfa, 0xff);
const ERROR: Color = Color::rgba(0xb3, 0x26, 0x1e, 0xff);

/// The longest text made into a code, as Chrome's limit.
pub const MAX_INPUT: usize = 2000;

/// The bubble's state.
#[derive(Clone, Debug)]
pub struct QrBubble {
    /// The URL (or any text), editable.
    pub field: Omnibox,
    /// Its code, `None` when it is too long.
    pub code: Option<QrCode>,
}

/// Where the bubble's parts are.
#[derive(Clone, Debug)]
pub struct QrLayout {
    /// The bubble.
    pub panel: RectF,
    /// Its close button.
    pub close: RectF,
    /// The code.
    pub code: RectF,
    /// The URL field.
    pub field: RectF,
    /// Copy.
    pub copy: RectF,
    /// Download.
    pub download: RectF,
}

impl QrBubble {
    /// For `url`.
    #[must_use]
    pub fn new(url: &str) -> Self {
        let mut b = Self { field: Omnibox { text: url.to_owned(), focused: false, select_all: false }, code: None };
        b.update();
        b
    }

    /// Makes the code again after the field changed.
    pub fn update(&mut self) {
        let t = &self.field.text;
        self.code = if t.is_empty() || t.len() > MAX_INPUT { None } else { QrCode::encode(t) };
    }

    /// Laid out under the omnibox's end, at `anchor` (the star).
    #[must_use]
    pub fn layout(&self, anchor: RectF) -> QrLayout {
        let x = (anchor.x + anchor.w + 8.0 - WIDTH).max(8.0);
        let y = BrowserUi::top_height() - 4.0;
        let close = RectF::new(x + WIDTH - 12.0 - 32.0, y + 12.0, 32.0, 32.0);
        let code = RectF::new(x + (WIDTH - CODE) / 2.0, y + 56.0, CODE, CODE);
        let field = RectF::new(x + PAD, code.y + code.h + 16.0, WIDTH - 2.0 * PAD, FIELD_H);
        let by = field.y + field.h + 20.0;
        let download = RectF::new(x + WIDTH - PAD - 100.0, by, 100.0, FIELD_H);
        let copy = RectF::new(download.x - 8.0 - 72.0, by, 72.0, FIELD_H);
        QrLayout { panel: RectF::new(x, y, WIDTH, by + FIELD_H + PAD - y), close, code, field, copy, download }
    }

    /// What is at `(x, y)`: a part, [`UiAction::Qr`] for the rest of the
    /// bubble, `None` outside.
    #[must_use]
    pub fn hit(&self, anchor: RectF, x: f32, y: f32) -> Option<UiAction> {
        let l = self.layout(anchor);
        if !l.panel.contains(x, y) {
            return None;
        }
        Some(if l.close.contains(x, y) {
            UiAction::QrClose
        } else if l.field.contains(x, y) {
            UiAction::QrField
        } else if l.copy.contains(x, y) && self.code.is_some() {
            UiAction::QrCopy
        } else if l.download.contains(x, y) && self.code.is_some() {
            UiAction::QrDownload
        } else {
            UiAction::Qr
        })
    }
}

impl BrowserUi {
    pub(crate) fn paint_qr_bubble(&self, dl: &mut DisplayList, anchor: RectF, t: &Theme, fonts: &FontContext) {
        let Some(b) = &self.qr_bubble else { return };
        let l = b.layout(anchor);
        crate::menu::paint_panel(dl, l.panel);
        push_text(dl, fonts, ui_font(fonts, 16.0), "Scan QR code", l.panel.x + PAD, l.panel.y + 30.0, WIDTH - 2.0 * PAD - 40.0, t.text);
        icons::cross(dl, l.close, 6.0, t.icon);
        match &b.code {
            Some(code) => qr::paint(dl, code, l.code),
            None => {
                dl.push(DisplayItem::FillRoundedRect { rect: l.code, radius: 8.0, color: Color::rgba(0xf1, 0xf3, 0xf4, 0xff) });
                let msg = if b.field.text.is_empty() { "Enter a URL or text" } else { "Can't create QR code. URL is too long." };
                let f = ui_font(fonts, 12.0);
                let w = fonts.shape(msg, f).width.min(l.code.w - 16.0);
                push_text(dl, fonts, f, msg, l.code.x + (l.code.w - w) / 2.0, l.code.y + l.code.h / 2.0, l.code.w - 16.0, if b.field.text.is_empty() { t.text } else { ERROR });
            }
        }
        let font = ui_font(fonts, 13.0);
        let focused = b.field.focused;
        dl.push(DisplayItem::StrokeRoundedRect { rect: l.field, radius: 8.0, width: if focused { 2.0 } else { 1.0 }, color: if focused { BLUE } else { BORDER } });
        let cy = l.field.y + l.field.h / 2.0;
        let tx = l.field.x + 12.0;
        if focused && b.field.select_all && !b.field.text.is_empty() {
            let w = fonts.shape(&b.field.text, font).width.min(l.field.w - 24.0);
            dl.push(DisplayItem::FillRect { rect: RectF::new(tx - 1.0, cy - 9.0, w + 2.0, 18.0), color: t.selection });
        }
        let end = push_text(dl, fonts, font, &b.field.text, tx, cy, l.field.w - 24.0, t.text);
        if focused && !b.field.select_all {
            dl.push(DisplayItem::FillRect { rect: RectF::new(end, cy - 8.0, 1.0, 16.0), color: t.text });
        }
        let button = ui_font_weight(fonts, 13.0, 500);
        let on = b.code.is_some();
        let label_color = if on { BLUE } else { Color::rgba(0x1f, 0x1f, 0x1f, 0x61) };
        for (r, label) in [(l.copy, "Copy"), (l.download, "Download")] {
            dl.push(DisplayItem::StrokeRoundedRect { rect: r, radius: r.h / 2.0, width: 1.0, color: if on { OUTLINE } else { Color::rgba(0x1f, 0x1f, 0x1f, 0x1f) } });
            let w = fonts.shape(label, button).width;
            push_text(dl, fonts, button, label, r.x + (r.w - w) / 2.0, r.y + r.h / 2.0, w + 1.0, label_color);
        }
    }
}

/// The downloaded image: the code at 10 px a module, quiet zone
/// included, as a display list of `side` × `side` px.
#[must_use]
pub fn image(code: &QrCode) -> (DisplayList, f32) {
    #[allow(clippy::cast_precision_loss)]
    let side = ((code.size + 8) * 10) as f32;
    let mut dl = DisplayList::default();
    qr::paint(&mut dl, code, RectF::new(0.0, 0.0, side, side));
    (dl, side)
}

/// The downloaded file's name, as Chrome's: `qrcode_<host>.png`.
#[must_use]
pub fn file_name(url: &str) -> String {
    let host = url.split("://").nth(1).and_then(|r| r.split(['/', '?', '#']).next()).filter(|h| !h.is_empty());
    match host {
        Some(h) => format!("qrcode_{}.png", h.rsplit('@').next().unwrap_or(h).split(':').next().unwrap_or(h)),
        None => "qrcode_chrominos.png".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bubble_lays_out_and_follows_its_field() {
        let star = RectF::new(1050.0, 50.0, 28.0, 28.0);
        let mut b = QrBubble::new("https://a.test/");
        assert_eq!(b.code.as_ref().map(|c| c.size), Some(37));
        let l = b.layout(star);
        let c = |r: RectF| (r.x + r.w / 2.0, r.y + r.h / 2.0);
        assert_eq!(b.hit(star, c(l.download).0, c(l.download).1), Some(UiAction::QrDownload));
        assert_eq!(b.hit(star, c(l.close).0, c(l.close).1), Some(UiAction::QrClose));
        b.field.text = "x".repeat(MAX_INPUT + 1);
        b.update();
        assert!(b.code.is_none());
        assert_eq!(b.hit(star, c(l.download).0, c(l.download).1), Some(UiAction::Qr), "disabled");
    }

    #[test]
    fn downloads_are_named_after_the_host() {
        assert_eq!(file_name("https://www.example.com/a?b"), "qrcode_www.example.com.png");
        assert_eq!(file_name("http://u@host.test:8080/"), "qrcode_host.test.png");
        assert_eq!(file_name("not a url"), "qrcode_chrominos.png");
    }
}
