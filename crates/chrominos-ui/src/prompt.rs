//! A one-field prompt: Chrome's window-modal text dialogs, such as "Name
//! this window" (⋮ › More tools › Name window…). It has a title, one
//! field, Cancel and OK, and hangs from the toolbar over a dimmed window.

use crate::paint::{push_text, ui_font, ui_font_weight};
use crate::theme::Theme;
use crate::{BrowserUi, Omnibox, UiAction};
use chrominos_gfx::{Color, DisplayItem, DisplayList, RectF};
use chrominos_text::FontContext;

const WIDTH: f32 = 448.0;
const PAD: f32 = 24.0;
const FIELD_H: f32 = 36.0;
const BORDER: Color = Color::rgba(0x74, 0x77, 0x75, 0xff);
const BLUE: Color = Color::rgba(0x0b, 0x57, 0xd0, 0xff);
const OUTLINE: Color = Color::rgba(0xa8, 0xc7, 0xfa, 0xff);

/// What a prompt asks for (what OK does).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    /// The window's name.
    NameWindow,
}

/// A prompt's state.
#[derive(Clone, Debug)]
pub struct Prompt {
    /// What it asks for.
    pub kind: PromptKind,
    /// Its title.
    pub title: String,
    /// The field.
    pub field: Omnibox,
}

/// Where a prompt's parts are.
#[derive(Clone, Debug)]
pub struct PromptLayout {
    /// The dialog.
    pub panel: RectF,
    /// The field.
    pub field: RectF,
    /// Cancel.
    pub cancel: RectF,
    /// OK.
    pub ok: RectF,
}

impl Prompt {
    /// "Name this window", with the window's name now.
    #[must_use]
    pub fn name_window(current: &str) -> Self {
        Self { kind: PromptKind::NameWindow, title: "Name this window".to_owned(), field: Omnibox { text: current.to_owned(), focused: true, select_all: !current.is_empty() } }
    }

    /// Laid out centred at the top of a `width`-wide window.
    #[must_use]
    pub fn layout(&self, width: f32) -> PromptLayout {
        let x = ((width - WIDTH) / 2.0).max(8.0).round();
        let y = BrowserUi::top_height() - 4.0;
        let field = RectF::new(x + PAD, y + 64.0, WIDTH - 2.0 * PAD, FIELD_H);
        let by = field.y + field.h + 24.0;
        let ok = RectF::new(x + WIDTH - PAD - 60.0, by, 60.0, FIELD_H);
        let cancel = RectF::new(ok.x - 8.0 - 80.0, by, 80.0, FIELD_H);
        PromptLayout { panel: RectF::new(x, y, WIDTH, by + FIELD_H + PAD - y), field, cancel, ok }
    }

    /// What is at `(x, y)`; the prompt is modal, so everywhere else is
    /// [`UiAction::Prompt`].
    #[must_use]
    pub fn hit(&self, width: f32, x: f32, y: f32) -> UiAction {
        let l = self.layout(width);
        if l.field.contains(x, y) {
            UiAction::PromptField
        } else if l.cancel.contains(x, y) {
            UiAction::PromptCancel
        } else if l.ok.contains(x, y) {
            UiAction::PromptOk
        } else {
            UiAction::Prompt
        }
    }
}

impl BrowserUi {
    pub(crate) fn paint_prompt(&self, dl: &mut DisplayList, width: f32, height: f32, t: &Theme, fonts: &FontContext) {
        let Some(p) = &self.prompt else { return };
        let l = p.layout(width);
        dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, width, height), color: Color::rgba(0, 0, 0, 0x4d) });
        crate::menu::paint_panel(dl, l.panel);
        push_text(dl, fonts, ui_font(fonts, 16.0), &p.title, l.panel.x + PAD, l.panel.y + 36.0, WIDTH - 2.0 * PAD, t.text);
        let font = ui_font(fonts, 13.0);
        let focused = p.field.focused;
        dl.push(DisplayItem::StrokeRoundedRect { rect: l.field, radius: 8.0, width: if focused { 2.0 } else { 1.0 }, color: if focused { BLUE } else { BORDER } });
        let cy = l.field.y + l.field.h / 2.0;
        let tx = l.field.x + 12.0;
        if focused && p.field.select_all && !p.field.text.is_empty() {
            let w = fonts.shape(&p.field.text, font).width.min(l.field.w - 24.0);
            dl.push(DisplayItem::FillRect { rect: RectF::new(tx - 1.0, cy - 9.0, w + 2.0, 18.0), color: t.selection });
        }
        let end = push_text(dl, fonts, font, &p.field.text, tx, cy, l.field.w - 24.0, t.text);
        if focused && !p.field.select_all {
            dl.push(DisplayItem::FillRect { rect: RectF::new(end, cy - 8.0, 1.0, 16.0), color: t.text });
        }
        let button = ui_font_weight(fonts, 13.0, 500);
        dl.push(DisplayItem::StrokeRoundedRect { rect: l.cancel, radius: l.cancel.h / 2.0, width: 1.0, color: OUTLINE });
        let w = fonts.shape("Cancel", button).width;
        push_text(dl, fonts, button, "Cancel", l.cancel.x + (l.cancel.w - w) / 2.0, l.cancel.y + l.cancel.h / 2.0, w + 1.0, BLUE);
        dl.push(DisplayItem::FillRoundedRect { rect: l.ok, radius: l.ok.h / 2.0, color: BLUE });
        let w = fonts.shape("OK", button).width;
        push_text(dl, fonts, button, "OK", l.ok.x + (l.ok.w - w) / 2.0, l.ok.y + l.ok.h / 2.0, w + 1.0, Color::WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_is_modal_and_hit_tests() {
        let p = Prompt::name_window("Work");
        assert!(p.field.select_all);
        let l = p.layout(1000.0);
        let c = |r: RectF| (r.x + r.w / 2.0, r.y + r.h / 2.0);
        assert_eq!(p.hit(1000.0, c(l.ok).0, c(l.ok).1), UiAction::PromptOk);
        assert_eq!(p.hit(1000.0, c(l.cancel).0, c(l.cancel).1), UiAction::PromptCancel);
        assert_eq!(p.hit(1000.0, c(l.field).0, c(l.field).1), UiAction::PromptField);
        assert_eq!(p.hit(1000.0, 3.0, 700.0), UiAction::Prompt);
    }
}
