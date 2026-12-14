//! "Bookmark all tabs" (Chrome's `BookmarkEditorView` for a new folder,
//! ⇧⌘D, ADR-0046): a window-modal dialog with the folder's name ("New
//! folder", selected), the folder tree to put it in, New folder, Cancel
//! and Save. Save makes the folder with a bookmark for each tab.

use crate::paint::{push_text, ui_font, ui_font_weight};
use crate::theme::Theme;
use crate::{BrowserUi, Omnibox, UiAction};
use chrominos_gfx::{Color, DisplayItem, DisplayList, RectF};
use chrominos_text::FontContext;

const WIDTH: f32 = 448.0;
const PAD: f32 = 24.0;
const FIELD_H: f32 = 36.0;
const ROW_H: f32 = 28.0;
const TREE_H: f32 = 280.0;
const BORDER: Color = Color::rgba(0x74, 0x77, 0x75, 0xff);
const TREE_BORDER: Color = Color::rgba(0xc4, 0xc7, 0xc5, 0xff);
const BLUE: Color = Color::rgba(0x0b, 0x57, 0xd0, 0xff);
const OUTLINE: Color = Color::rgba(0xa8, 0xc7, 0xfa, 0xff);
const SELECTED: Color = Color::rgba(0xd3, 0xe3, 0xfd, 0xff);

/// The dialog's state.
#[derive(Clone, Debug, Default)]
pub struct BookmarkAllDialog {
    /// The new folder's name.
    pub name: Omnibox,
    /// The folder tree: id, name and depth, in tree order. Folders made
    /// with New folder (not saved yet) have ids from [`Self::PENDING`].
    pub folders: Vec<(u64, String, usize)>,
    /// The folder the new one goes in.
    pub folder: u64,
    /// The first tree row shown (the tree scrolls).
    pub scroll: usize,
}

/// Where the dialog's parts are.
#[derive(Clone, Debug)]
pub struct DialogLayout {
    /// The dialog.
    pub panel: RectF,
    /// The name field.
    pub name: RectF,
    /// The folder tree's box.
    pub tree: RectF,
    /// The visible tree rows, with the index into `folders` each shows.
    pub rows: Vec<(RectF, usize)>,
    /// New folder.
    pub new_folder: RectF,
    /// Cancel.
    pub cancel: RectF,
    /// Save.
    pub save: RectF,
}

impl BookmarkAllDialog {
    /// Ids from here up are folders made in the dialog, not yet saved.
    pub const PENDING: u64 = u64::MAX / 2;

    /// Laid out centred at the top of a `width`-wide window, hanging from
    /// the toolbar as Chrome's window-modal dialogs do.
    #[must_use]
    pub fn layout(&self, width: f32) -> DialogLayout {
        let x = ((width - WIDTH) / 2.0).max(8.0).round();
        let y = BrowserUi::top_height() - 4.0;
        let name = RectF::new(x + PAD + 56.0, y + 64.0, WIDTH - 2.0 * PAD - 56.0, FIELD_H);
        let tree = RectF::new(x + PAD, name.y + name.h + 16.0, WIDTH - 2.0 * PAD, TREE_H);
        let by = tree.y + tree.h + 24.0;
        let save = RectF::new(x + WIDTH - PAD - 68.0, by, 68.0, FIELD_H);
        let cancel = RectF::new(save.x - 8.0 - 80.0, by, 80.0, FIELD_H);
        let new_folder = RectF::new(x + PAD, by, 104.0, FIELD_H);
        let panel = RectF::new(x, y, WIDTH, by + FIELD_H + PAD - y);
        #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let visible = ((TREE_H - 8.0) / ROW_H) as usize;
        #[allow(clippy::cast_precision_loss)]
        let rows = (self.scroll..self.folders.len().min(self.scroll + visible))
            .enumerate()
            .map(|(k, i)| (RectF::new(tree.x + 1.0, tree.y + 4.0 + k as f32 * ROW_H, tree.w - 2.0, ROW_H), i))
            .collect();
        DialogLayout { panel, name, tree, rows, new_folder, cancel, save }
    }

    /// What is at `(x, y)`. The dialog is modal: everywhere else is
    /// [`UiAction::AllTabsDialog`] too.
    #[must_use]
    pub fn hit(&self, width: f32, x: f32, y: f32) -> UiAction {
        let l = self.layout(width);
        if let Some((_, i)) = l.rows.iter().find(|(r, _)| r.contains(x, y)) {
            return UiAction::AllTabsFolder(*i);
        }
        if l.name.contains(x, y) {
            UiAction::AllTabsName
        } else if l.new_folder.contains(x, y) {
            UiAction::AllTabsNewFolder
        } else if l.cancel.contains(x, y) {
            UiAction::AllTabsCancel
        } else if l.save.contains(x, y) {
            UiAction::AllTabsSave
        } else {
            UiAction::AllTabsDialog
        }
    }

    /// New folder: a folder "New folder" in the chosen one, chosen in its
    /// place (made on Save).
    pub fn new_folder(&mut self) {
        let Some(at) = self.folders.iter().position(|f| f.0 == self.folder) else { return };
        let depth = self.folders[at].2 + 1;
        // After the chosen folder's subtree.
        let mut end = at + 1;
        while end < self.folders.len() && self.folders[end].2 >= depth {
            end += 1;
        }
        let id = Self::PENDING + self.folders.iter().filter(|f| f.0 >= Self::PENDING).count() as u64;
        self.folders.insert(end, (id, "New folder".to_owned(), depth));
        self.folder = id;
        self.reveal(end);
    }

    /// Where Save puts the new folder: the nearest existing folder at or
    /// above the chosen one, and the names of the folders made with New
    /// folder below it, top down.
    #[must_use]
    pub fn destination(&self) -> (u64, Vec<String>) {
        let mut names = Vec::new();
        let mut at = self.folders.iter().position(|f| f.0 == self.folder);
        while let Some(i) = at {
            let (id, name, _) = &self.folders[i];
            if *id < Self::PENDING {
                names.reverse();
                return (*id, names);
            }
            names.push(name.clone());
            at = self.parent_of(i);
        }
        names.reverse();
        (self.folders.first().map_or(0, |f| f.0), names)
    }

    /// The parent of folder row `i` (`None` for a root).
    #[must_use]
    pub fn parent_of(&self, i: usize) -> Option<usize> {
        let depth = self.folders.get(i)?.2;
        (0..i).rev().find(|&j| self.folders[j].2 + 1 == depth)
    }

    /// Scrolls the tree so row `i` shows.
    pub fn reveal(&mut self, i: usize) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let visible = ((TREE_H - 8.0) / ROW_H) as usize;
        if i < self.scroll {
            self.scroll = i;
        } else if i >= self.scroll + visible {
            self.scroll = i + 1 - visible;
        }
    }

    /// Scrolls the tree by `rows`.
    pub fn scroll_by(&mut self, rows: i32) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let visible = ((TREE_H - 8.0) / ROW_H) as usize;
        let max = self.folders.len().saturating_sub(visible);
        self.scroll = self.scroll.saturating_add_signed(rows as isize).min(max);
    }
}

impl BrowserUi {
    pub(crate) fn paint_bookmark_all(&self, dl: &mut DisplayList, width: f32, height: f32, t: &Theme, fonts: &FontContext) {
        let Some(d) = &self.bookmark_all else { return };
        let l = d.layout(width);
        // The window dims behind the modal dialog.
        dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, width, height), color: Color::rgba(0, 0, 0, 0x4d) });
        crate::menu::paint_panel(dl, l.panel);
        push_text(dl, fonts, ui_font(fonts, 16.0), "Bookmark all tabs", l.panel.x + PAD, l.panel.y + 36.0, WIDTH - 2.0 * PAD, t.text);
        let font = ui_font(fonts, 13.0);
        push_text(dl, fonts, font, "Name", l.panel.x + PAD, l.name.y + l.name.h / 2.0, 56.0, t.text);
        let focused = d.name.focused;
        dl.push(DisplayItem::StrokeRoundedRect { rect: l.name, radius: 8.0, width: if focused { 2.0 } else { 1.0 }, color: if focused { BLUE } else { BORDER } });
        let cy = l.name.y + l.name.h / 2.0;
        let tx = l.name.x + 12.0;
        if focused && d.name.select_all && !d.name.text.is_empty() {
            let w = fonts.shape(&d.name.text, font).width.min(l.name.w - 24.0);
            dl.push(DisplayItem::FillRect { rect: RectF::new(tx - 1.0, cy - 9.0, w + 2.0, 18.0), color: t.selection });
        }
        let end = push_text(dl, fonts, font, &d.name.text, tx, cy, l.name.w - 24.0, t.text);
        if focused && !d.name.select_all {
            dl.push(DisplayItem::FillRect { rect: RectF::new(end, cy - 8.0, 1.0, 16.0), color: t.text });
        }
        // The folder tree.
        dl.push(DisplayItem::StrokeRoundedRect { rect: l.tree, radius: 4.0, width: 1.0, color: TREE_BORDER });
        dl.push(DisplayItem::PushClip(l.tree));
        for (r, i) in &l.rows {
            let (id, name, depth) = &d.folders[*i];
            if *id == d.folder {
                dl.push(DisplayItem::FillRect { rect: *r, color: SELECTED });
            }
            #[allow(clippy::cast_precision_loss)]
            let indent = 12.0 + 20.0 * *depth as f32;
            crate::bookmark_bar::folder_icon(dl, RectF::new(r.x + indent, r.y + (r.h - 16.0) / 2.0, 16.0, 16.0), t.icon);
            push_text(dl, fonts, font, name, r.x + indent + 24.0, r.y + r.h / 2.0, r.w - indent - 32.0, t.text);
        }
        dl.push(DisplayItem::PopClip);
        // Buttons: New folder and Cancel outlined, Save filled.
        let button = ui_font_weight(fonts, 13.0, 500);
        for (r, label) in [(l.new_folder, "New folder"), (l.cancel, "Cancel")] {
            dl.push(DisplayItem::StrokeRoundedRect { rect: r, radius: r.h / 2.0, width: 1.0, color: OUTLINE });
            let w = fonts.shape(label, button).width;
            push_text(dl, fonts, button, label, r.x + (r.w - w) / 2.0, r.y + r.h / 2.0, w + 1.0, BLUE);
        }
        let enabled = !d.name.text.trim().is_empty();
        dl.push(DisplayItem::FillRoundedRect { rect: l.save, radius: l.save.h / 2.0, color: if enabled { BLUE } else { Color::rgba(0x1f, 0x1f, 0x1f, 0x1f) } });
        let w = fonts.shape("Save", button).width;
        let c = if enabled { Color::WHITE } else { Color::rgba(0x1f, 0x1f, 0x1f, 0x61) };
        push_text(dl, fonts, button, "Save", l.save.x + (l.save.w - w) / 2.0, l.save.y + l.save.h / 2.0, w + 1.0, c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog() -> BookmarkAllDialog {
        BookmarkAllDialog {
            name: Omnibox { text: "New folder".into(), focused: true, select_all: true },
            folders: vec![(1, "Bookmarks bar".into(), 0), (5, "Work".into(), 1), (2, "Other bookmarks".into(), 0)],
            folder: 1,
            scroll: 0,
        }
    }

    #[test]
    fn the_dialog_is_centred_modal_and_hit_tests() {
        let d = dialog();
        let l = d.layout(1200.0);
        assert!((l.panel.x + l.panel.w / 2.0 - 600.0).abs() <= 0.5);
        let c = |r: RectF| (r.x + r.w / 2.0, r.y + r.h / 2.0);
        assert_eq!(d.hit(1200.0, c(l.save).0, c(l.save).1), UiAction::AllTabsSave);
        assert_eq!(d.hit(1200.0, c(l.cancel).0, c(l.cancel).1), UiAction::AllTabsCancel);
        assert_eq!(d.hit(1200.0, c(l.rows[1].0).0, c(l.rows[1].0).1), UiAction::AllTabsFolder(1));
        assert_eq!(d.hit(1200.0, 5.0, 5.0), UiAction::AllTabsDialog);
    }

    #[test]
    fn new_folder_goes_after_the_chosen_folders_subtree() {
        let mut d = dialog();
        d.new_folder();
        assert_eq!(d.folders[2], (BookmarkAllDialog::PENDING, "New folder".into(), 1));
        assert_eq!(d.folder, BookmarkAllDialog::PENDING);
        assert_eq!(d.parent_of(2), Some(0));
        d.new_folder();
        assert_eq!(d.folders[3].2, 2);
        assert_eq!(d.parent_of(3), Some(2));
        assert_eq!(d.destination(), (1, vec!["New folder".to_owned(), "New folder".to_owned()]));
        d.folder = 5;
        assert_eq!(d.destination(), (5, vec![]));
    }
}
