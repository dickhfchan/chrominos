//! The find bar (⌘F; Chrome's `FindBarView`, ADR-0045): a panel over the
//! top right of the page with the query, the match count, previous and
//! next, and close.

use crate::paint::{push_text, ui_font};
use crate::theme::Theme;
use crate::{BrowserUi, Omnibox, UiAction, icons};
use chrominos_gfx::{Color, DisplayItem, DisplayList, RectF};
use chrominos_text::FontContext;

/// Panel size and placement (DIPs).
const WIDTH: f32 = 372.0;
const HEIGHT: f32 = 48.0;
/// From the page's right edge, and below the toolbar.
const RIGHT_MARGIN: f32 = 16.0;
const TOP_MARGIN: f32 = 6.0;
const BUTTON: f32 = 28.0;
const FONT_SIZE: f32 = 13.0;
/// The match count's colour, and the separator's.
const COUNT: Color = Color::rgba(0x47, 0x47, 0x47, 0xff);
const SEPARATOR: Color = Color::rgba(0xc7, 0xc7, 0xc7, 0xff);

/// The find bar's state.
#[derive(Clone, Debug, Default)]
pub struct FindBar {
    /// The query field.
    pub field: Omnibox,
    /// The active match (from 1) and how many, once searched.
    pub result: Option<(usize, usize)>,
}

/// Where the find bar's parts are.
#[derive(Clone, Copy, Debug)]
pub struct FindLayout {
    /// The panel.
    pub bar: RectF,
    /// The query field.
    pub field: RectF,
    /// Previous match.
    pub previous: RectF,
    /// Next match.
    pub next: RectF,
    /// Close.
    pub close: RectF,
}

impl FindLayout {
    /// For a page whose right edge is at `right`.
    #[must_use]
    pub fn new(right: f32, top: f32) -> Self {
        let bar = RectF::new((right - RIGHT_MARGIN - WIDTH).max(0.0), top + TOP_MARGIN, WIDTH, HEIGHT);
        let cy = bar.y + (HEIGHT - BUTTON) / 2.0;
        let close = RectF::new(bar.x + bar.w - 10.0 - BUTTON, cy, BUTTON, BUTTON);
        let next = RectF::new(close.x - 4.0 - BUTTON, cy, BUTTON, BUTTON);
        let previous = RectF::new(next.x - 4.0 - BUTTON, cy, BUTTON, BUTTON);
        // The field runs to the separator, the count drawn at its end.
        let field = RectF::new(bar.x + 16.0, bar.y + 10.0, previous.x - 17.0 - (bar.x + 16.0), HEIGHT - 20.0);
        Self { bar, field, previous, next, close }
    }

    /// What is at `(x, y)` in the bar (the bar's background is the field,
    /// as a click there focuses it).
    #[must_use]
    pub fn hit(&self, x: f32, y: f32) -> Option<UiAction> {
        if !self.bar.contains(x, y) {
            return None;
        }
        Some(if self.previous.contains(x, y) {
            UiAction::FindPrevious
        } else if self.next.contains(x, y) {
            UiAction::FindNext
        } else if self.close.contains(x, y) {
            UiAction::FindClose
        } else {
            UiAction::FindField
        })
    }
}

/// Up chevron (previous match).
fn chevron_up(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    dl.push(DisplayItem::StrokePolyline { points: vec![(cx - 5.0, cy + 2.5), (cx, cy - 2.5), (cx + 5.0, cy + 2.5)], width: 2.0, color: c });
}

impl BrowserUi {
    /// The find bar's layout, while it is open.
    #[must_use]
    pub fn find_layout(&self, width: f32) -> Option<FindLayout> {
        self.find.as_ref()?;
        let top = self.content_top();
        let right = self.devtools.as_ref().map_or(width, |d| d.rect(width, top).x);
        Some(FindLayout::new(right, top))
    }

    pub(crate) fn paint_find(&self, dl: &mut DisplayList, width: f32, t: &Theme, fonts: &FontContext) {
        let (Some(bar), Some(l)) = (&self.find, self.find_layout(width)) else { return };
        crate::menu::paint_panel(dl, l.bar);
        let font = ui_font(fonts, FONT_SIZE);
        let cy = l.field.y + l.field.h / 2.0;
        // The count at the field's end: "2/7"; "0/0" when nothing matches.
        let count = match bar.result {
            Some((a, n)) if !bar.field.text.is_empty() => format!("{a}/{n}"),
            _ => String::new(),
        };
        let count_w = if count.is_empty() { 0.0 } else { fonts.shape(&count, font).width };
        let text_end = l.field.x + l.field.w - count_w - 8.0;
        let f = &bar.field;
        if f.focused && f.select_all && !f.text.is_empty() {
            let w = fonts.shape(&f.text, font).width.min(text_end - l.field.x);
            dl.push(DisplayItem::FillRect { rect: RectF::new(l.field.x - 1.0, cy - 9.0, w + 2.0, 18.0), color: t.selection });
        }
        let end = push_text(dl, fonts, font, &f.text, l.field.x, cy, text_end - l.field.x, t.text);
        if f.focused && !f.select_all {
            dl.push(DisplayItem::FillRect { rect: RectF::new(end.min(text_end), cy - 8.0, 1.0, 16.0), color: t.text });
        }
        if !count.is_empty() {
            push_text(dl, fonts, font, &count, l.field.x + l.field.w - count_w, cy, count_w + 1.0, COUNT);
        }
        let sep_x = l.previous.x - 9.0;
        dl.push(DisplayItem::FillRect { rect: RectF::new(sep_x, cy - 10.0, 1.0, 20.0), color: SEPARATOR });
        let any = bar.result.is_some_and(|(_, n)| n > 0);
        for (r, action) in [(l.previous, UiAction::FindPrevious), (l.next, UiAction::FindNext), (l.close, UiAction::FindClose)] {
            let enabled = action == UiAction::FindClose || any;
            if enabled {
                self.hover_circle(dl, action, r, t);
            }
            let c = if enabled { t.icon } else { t.icon_disabled };
            match action {
                UiAction::FindPrevious => chevron_up(dl, r, c),
                UiAction::FindNext => icons::chevron_down(dl, r, c),
                _ => icons::cross(dl, r, 5.0, c),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_sits_at_the_pages_top_right_and_hit_tests() {
        let l = FindLayout::new(1200.0, BrowserUi::top_height());
        assert!((l.bar.x + l.bar.w - (1200.0 - RIGHT_MARGIN)).abs() < 0.01);
        assert!((l.bar.y - (BrowserUi::top_height() + TOP_MARGIN)).abs() < 0.01);
        let c = |r: RectF| (r.x + r.w / 2.0, r.y + r.h / 2.0);
        assert_eq!(l.hit(c(l.next).0, c(l.next).1), Some(UiAction::FindNext));
        assert_eq!(l.hit(c(l.previous).0, c(l.previous).1), Some(UiAction::FindPrevious));
        assert_eq!(l.hit(c(l.close).0, c(l.close).1), Some(UiAction::FindClose));
        assert_eq!(l.hit(l.bar.x + 2.0, l.bar.y + 2.0), Some(UiAction::FindField));
        assert_eq!(l.hit(l.bar.x - 2.0, l.bar.y + 2.0), None);
    }
}
