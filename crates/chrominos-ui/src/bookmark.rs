//! The bookmark bubble (Chrome's `BookmarkBubbleView`, ADR-0046): under
//! the star after ⌘D, "Bookmark added" (or "Edit bookmark"), with the
//! name, the folder (a drop-down of all folders), Remove and Done.

use crate::paint::{push_text, ui_font, ui_font_weight};
use crate::theme::Theme;
use crate::{BrowserUi, Omnibox, UiAction, icons};
use chrominos_gfx::{Color, DisplayItem, DisplayList, RectF};
use chrominos_text::FontContext;

const WIDTH: f32 = 320.0;
const PAD: f32 = 20.0;
const FIELD_H: f32 = 36.0;
const ROW_H: f32 = 32.0;
const BORDER: Color = Color::rgba(0x74, 0x77, 0x75, 0xff);
const LABEL: Color = Color::rgba(0x47, 0x47, 0x47, 0xff);
const BLUE: Color = Color::rgba(0x0b, 0x57, 0xd0, 0xff);
const OUTLINE: Color = Color::rgba(0xa8, 0xc7, 0xfa, 0xff);

/// The bubble's state.
#[derive(Clone, Debug, Default)]
pub struct BookmarkBubble {
    /// The bookmark being shown.
    pub id: u64,
    /// Just added ("Bookmark added") or already there ("Edit bookmark").
    pub added: bool,
    /// Its name, editable.
    pub name: Omnibox,
    /// Every folder: id, name and depth, in tree order.
    pub folders: Vec<(u64, String, usize)>,
    /// The chosen folder.
    pub folder: u64,
    /// Whether the folder drop-down is open.
    pub folder_open: bool,
}

/// Where the bubble's parts are.
#[derive(Clone, Debug)]
pub struct BubbleLayout {
    /// The panel.
    pub panel: RectF,
    /// The name field.
    pub name: RectF,
    /// The folder drop-down.
    pub folder: RectF,
    /// Remove.
    pub remove: RectF,
    /// Done.
    pub done: RectF,
    /// The drop-down's rows, while open.
    pub choices: Vec<RectF>,
}

impl BookmarkBubble {
    /// Laid out under a star at `star`.
    #[must_use]
    pub fn layout(&self, star: RectF) -> BubbleLayout {
        let x = (star.x + star.w + 8.0 - WIDTH).max(8.0);
        let y = BrowserUi::top_height() - 4.0;
        let name = RectF::new(x + PAD, y + 76.0, WIDTH - 2.0 * PAD, FIELD_H);
        let folder = RectF::new(x + PAD, y + 140.0, WIDTH - 2.0 * PAD, FIELD_H);
        let by = y + 196.0;
        let done = RectF::new(x + WIDTH - PAD - 72.0, by, 72.0, FIELD_H);
        let remove = RectF::new(done.x - 8.0 - 86.0, by, 86.0, FIELD_H);
        let panel = RectF::new(x, y, WIDTH, by + FIELD_H + PAD - y);
        #[allow(clippy::cast_precision_loss)]
        let choices = if self.folder_open {
            (0..self.folders.len()).map(|i| RectF::new(folder.x, folder.y + folder.h + 4.0 + i as f32 * ROW_H, folder.w, ROW_H)).collect()
        } else {
            Vec::new()
        };
        BubbleLayout { panel, name, folder, remove, done, choices }
    }

    /// What is at `(x, y)`: a part of the bubble, `Bubble` for the rest of
    /// it, `None` outside.
    #[must_use]
    pub fn hit(&self, star: RectF, x: f32, y: f32) -> Option<UiAction> {
        let l = self.layout(star);
        if let Some(i) = l.choices.iter().position(|r| r.contains(x, y)) {
            return Some(UiAction::BubbleFolderChoice(i));
        }
        if !l.panel.contains(x, y) {
            return None;
        }
        Some(if l.name.contains(x, y) {
            UiAction::BubbleName
        } else if l.folder.contains(x, y) {
            UiAction::BubbleFolder
        } else if l.remove.contains(x, y) {
            UiAction::BubbleRemove
        } else if l.done.contains(x, y) {
            UiAction::BubbleDone
        } else {
            UiAction::Bubble
        })
    }
}

impl BrowserUi {
    pub(crate) fn paint_bookmark_bubble(&self, dl: &mut DisplayList, star: RectF, t: &Theme, fonts: &FontContext) {
        let Some(b) = &self.bookmark_bubble else { return };
        let l = b.layout(star);
        crate::menu::paint_panel(dl, l.panel);
        let title = if b.added { "Bookmark added" } else { "Edit bookmark" };
        push_text(dl, fonts, ui_font(fonts, 16.0), title, l.panel.x + PAD, l.panel.y + 32.0, WIDTH, t.text);
        let label = ui_font(fonts, 12.0);
        let font = ui_font(fonts, 13.0);
        push_text(dl, fonts, label, "Name", l.name.x, l.name.y - 12.0, 100.0, LABEL);
        push_text(dl, fonts, label, "Folder", l.folder.x, l.folder.y - 12.0, 100.0, LABEL);
        // The name field: blue and thicker while it has the keyboard.
        let focused = b.name.focused;
        dl.push(DisplayItem::StrokeRoundedRect { rect: l.name, radius: 8.0, width: if focused { 2.0 } else { 1.0 }, color: if focused { BLUE } else { BORDER } });
        let cy = l.name.y + l.name.h / 2.0;
        let tx = l.name.x + 12.0;
        if focused && b.name.select_all && !b.name.text.is_empty() {
            let w = fonts.shape(&b.name.text, font).width.min(l.name.w - 24.0);
            dl.push(DisplayItem::FillRect { rect: RectF::new(tx - 1.0, cy - 9.0, w + 2.0, 18.0), color: t.selection });
        }
        let end = push_text(dl, fonts, font, &b.name.text, tx, cy, l.name.w - 24.0, t.text);
        if focused && !b.name.select_all {
            dl.push(DisplayItem::FillRect { rect: RectF::new(end, cy - 8.0, 1.0, 16.0), color: t.text });
        }
        // The folder drop-down.
        dl.push(DisplayItem::StrokeRoundedRect { rect: l.folder, radius: 8.0, width: 1.0, color: BORDER });
        let chosen = b.folders.iter().find(|f| f.0 == b.folder).map_or("", |f| f.1.as_str());
        let fcy = l.folder.y + l.folder.h / 2.0;
        push_text(dl, fonts, font, chosen, l.folder.x + 12.0, fcy, l.folder.w - 48.0, t.text);
        icons::chevron_down(dl, RectF::new(l.folder.x + l.folder.w - 36.0, l.folder.y, 28.0, l.folder.h), t.icon);
        // Buttons: Remove (outlined), Done (filled).
        let button = ui_font_weight(fonts, 13.0, 500);
        dl.push(DisplayItem::StrokeRoundedRect { rect: l.remove, radius: l.remove.h / 2.0, width: 1.0, color: OUTLINE });
        let w = fonts.shape("Remove", button).width;
        push_text(dl, fonts, button, "Remove", l.remove.x + (l.remove.w - w) / 2.0, l.remove.y + l.remove.h / 2.0, w + 1.0, BLUE);
        dl.push(DisplayItem::FillRoundedRect { rect: l.done, radius: l.done.h / 2.0, color: BLUE });
        let w = fonts.shape("Done", button).width;
        push_text(dl, fonts, button, "Done", l.done.x + (l.done.w - w) / 2.0, l.done.y + l.done.h / 2.0, w + 1.0, Color::WHITE);
        if b.folder_open
            && let (Some(first), Some(last)) = (l.choices.first(), l.choices.last())
        {
            let menu = RectF::new(first.x, first.y - 8.0, first.w, last.y + last.h + 8.0 - (first.y - 8.0));
            crate::menu::paint_panel(dl, menu);
            for (r, (id, name, depth)) in l.choices.iter().zip(&b.folders) {
                if *id == b.folder {
                    dl.push(DisplayItem::FillRect { rect: *r, color: Color::rgba(0xd3, 0xe3, 0xfd, 0xff) });
                }
                #[allow(clippy::cast_precision_loss)]
                let indent = 16.0 + 16.0 * *depth as f32;
                push_text(dl, fonts, font, name, r.x + indent, r.y + r.h / 2.0, r.w - indent - 8.0, t.text);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bubble_hangs_under_the_star_and_hit_tests() {
        let star = RectF::new(1050.0, 50.0, 28.0, 28.0);
        let mut b = BookmarkBubble { folders: vec![(1, "Bookmarks bar".into(), 0), (2, "Other bookmarks".into(), 0)], folder: 1, ..BookmarkBubble::default() };
        let l = b.layout(star);
        assert!((l.panel.x + l.panel.w - (star.x + star.w + 8.0)).abs() < 0.01);
        let c = |r: RectF| (r.x + r.w / 2.0, r.y + r.h / 2.0);
        assert_eq!(b.hit(star, c(l.done).0, c(l.done).1), Some(UiAction::BubbleDone));
        assert_eq!(b.hit(star, c(l.remove).0, c(l.remove).1), Some(UiAction::BubbleRemove));
        assert_eq!(b.hit(star, c(l.name).0, c(l.name).1), Some(UiAction::BubbleName));
        assert_eq!(b.hit(star, l.panel.x - 5.0, l.panel.y + 5.0), None);
        b.folder_open = true;
        let l = b.layout(star);
        assert_eq!(b.hit(star, c(l.choices[1]).0, c(l.choices[1]).1), Some(UiAction::BubbleFolderChoice(1)));
    }
}
