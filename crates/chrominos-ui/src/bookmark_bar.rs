//! The bookmarks bar (Chrome's `BookmarkBarView`, ADR-0047): under the
//! toolbar, the Bookmarks bar folder's items as buttons (favicon or folder
//! and title), the apps shortcut first, "All Bookmarks" at the end, a »
//! for what does not fit; a folder opens a drop-down of what it holds.
//! Geometry measured from Chrome at 1000 px (see TESTING).

use crate::paint::{push_text, ui_font};
use crate::theme::Theme;
use crate::{BrowserUi, UiAction, icons, metrics as m};
use chrominos_gfx::{Color, DisplayItem, DisplayList, RectF};
use chrominos_text::FontContext;

/// The bar's height, its bottom separator included: the page starts this
/// much lower while it is shown.
pub const BAR_HEIGHT: f32 = 35.0;
const BUTTON_H: f32 = 28.0;
/// Label starts, from a button's left: after a favicon, after a folder.
const LABEL_X: f32 = 30.0;
const FOLDER_LABEL_X: f32 = 33.0;
const RIGHT_PAD: f32 = 8.0;
/// Chrome elides titles longer than this.
const MAX_LABEL: f32 = 118.0;
const FONT_SIZE: f32 = m::UI_FONT_SIZE;
const ROW_H: f32 = 28.0;
const MENU_W: f32 = 240.0;

/// A bookmark or folder on the bar, or in a drop-down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BarItem {
    /// The bookmark's id.
    pub id: u64,
    /// Its title (a bookmark without one shows its URL).
    pub title: String,
    /// Whether it is a folder.
    pub folder: bool,
}

/// What the bar shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BookmarkBar {
    /// The Bookmarks bar folder's items.
    pub items: Vec<BarItem>,
    /// Whether "All Bookmarks" is shown (there are bookmarks elsewhere).
    pub all_bookmarks: bool,
    /// An open drop-down: what button it hangs from, and its items.
    pub menu: Option<(BarTarget, Vec<BarItem>)>,
}

/// A button on the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarTarget {
    /// Item `i` of [`BookmarkBar::items`].
    Item(usize),
    /// The » button: the items that do not fit.
    Overflow,
    /// "All Bookmarks".
    AllBookmarks,
    /// The apps shortcut.
    Apps,
}

/// Where the bar's parts are.
#[derive(Clone, Debug)]
pub struct BarLayout {
    /// The bar, separator included.
    pub bar: RectF,
    /// The apps button.
    pub apps: RectF,
    /// The separator after it.
    pub separator: RectF,
    /// The items that fit, by index.
    pub items: Vec<(usize, RectF)>,
    /// The » button, when some do not fit.
    pub overflow: Option<RectF>,
    /// "All Bookmarks" and the separator before it.
    pub all_bookmarks: Option<(RectF, RectF)>,
    /// The open drop-down's rows.
    pub menu: Vec<RectF>,
}

fn label_width(fonts: &FontContext, title: &str) -> f32 {
    fonts.shape(title, ui_font(fonts, FONT_SIZE)).width.min(MAX_LABEL)
}

fn button_width(fonts: &FontContext, item: &BarItem) -> f32 {
    (if item.folder { FOLDER_LABEL_X } else { LABEL_X }) + label_width(fonts, &item.title) + RIGHT_PAD
}

impl BookmarkBar {
    /// Laid out in a window `width` px wide.
    #[must_use]
    pub fn layout(&self, width: f32) -> BarLayout {
        let fonts = FontContext::global();
        let top = BrowserUi::top_height();
        let bar = RectF::new(0.0, top, width, BAR_HEIGHT);
        let y = top;
        let apps = RectF::new(6.0, y, BUTTON_H, BUTTON_H);
        let separator = RectF::new(42.0, y + 6.0, 2.0, 16.0);
        let all_bookmarks = self.all_bookmarks.then(|| {
            let w = FOLDER_LABEL_X + label_width(fonts, "All Bookmarks") + RIGHT_PAD;
            let r = RectF::new(width - 6.0 - w, y, w, BUTTON_H);
            (r, RectF::new(r.x - 10.0, y + 6.0, 2.0, 16.0))
        });
        let end = all_bookmarks.map_or(width - 6.0, |(_, s)| s.x - 8.0);
        let mut x = 51.0;
        let mut items = Vec::new();
        let mut overflow = None;
        for (i, item) in self.items.iter().enumerate() {
            let w = button_width(fonts, item);
            // The last one needs no room for the ».
            let room = if i + 1 == self.items.len() { end } else { end - BUTTON_H };
            if x + w > room {
                overflow = Some(RectF::new(x, y, BUTTON_H, BUTTON_H));
                break;
            }
            items.push((i, RectF::new(x, y, w, BUTTON_H)));
            x += w;
        }
        let menu = match &self.menu {
            Some((target, rows)) => {
                let anchor = match target {
                    BarTarget::Item(i) => items.iter().find(|(j, _)| j == i).map(|(_, r)| *r),
                    BarTarget::Overflow => overflow,
                    BarTarget::AllBookmarks => all_bookmarks.map(|(r, _)| r),
                    BarTarget::Apps => Some(apps),
                }
                .unwrap_or(apps);
                let mx = anchor.x.min(width - MENU_W - 4.0).max(0.0);
                #[allow(clippy::cast_precision_loss)]
                rows.iter().enumerate().map(|(i, _)| RectF::new(mx, top + BAR_HEIGHT - 4.0 + 8.0 + i as f32 * ROW_H, MENU_W, ROW_H)).collect()
            }
            None => Vec::new(),
        };
        BarLayout { bar, apps, separator, items, overflow, all_bookmarks, menu }
    }

    /// What is at `(x, y)` on the bar or its drop-down.
    #[must_use]
    pub fn hit(&self, width: f32, x: f32, y: f32) -> Option<UiAction> {
        let l = self.layout(width);
        if let Some(i) = l.menu.iter().position(|r| r.contains(x, y)) {
            return Some(UiAction::BarMenuItem(i));
        }
        if !l.bar.contains(x, y) {
            return None;
        }
        let target = if let Some((i, _)) = l.items.iter().find(|(_, r)| r.contains(x, y)) {
            BarTarget::Item(*i)
        } else if l.overflow.is_some_and(|r| r.contains(x, y)) {
            BarTarget::Overflow
        } else if l.all_bookmarks.is_some_and(|(r, _)| r.contains(x, y)) {
            BarTarget::AllBookmarks
        } else if l.apps.contains(x, y) {
            BarTarget::Apps
        } else {
            return Some(UiAction::BarEmpty);
        };
        Some(UiAction::Bar(target))
    }

    /// The items the » holds.
    #[must_use]
    pub fn overflowed(&self, width: f32) -> Vec<BarItem> {
        let shown = self.layout(width).items.len();
        self.items[shown..].to_vec()
    }
}

/// A folder outline (the bookmark folder icon).
pub(crate) fn folder_icon(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let (l, rt, t, b) = (cx - 7.5, cx + 7.5, cy - 5.5, cy + 5.5);
    dl.push(DisplayItem::StrokePolyline {
        points: vec![(l, b), (l, t), (cx - 2.5, t), (cx - 0.5, t + 2.0), (rt, t + 2.0), (rt, b), (l, b)],
        width: 1.5,
        color: c,
    });
}

/// The apps shortcut: four rounded squares, 14 px across.
fn apps_icon(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    for (dx, dy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        let rect = RectF::new(cx + dx * 3.6 - 2.6, cy + dy * 3.6 - 2.6, 5.2, 5.2);
        dl.push(DisplayItem::StrokeRoundedRect { rect, radius: 1.0, width: 1.4, color: c });
    }
}

/// The default favicon on the bar: a filled globe.
fn globe_filled(dl: &mut DisplayList, r: RectF, c: Color) {
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    dl.push(DisplayItem::FillCircle { cx, cy, r: 7.0, color: c });
    let w = Color::WHITE;
    dl.push(DisplayItem::FillPolygon { points: vec![(cx - 5.5, cy - 3.0), (cx - 1.5, cy - 5.6), (cx - 0.5, cy - 2.0), (cx - 2.5, cy + 0.5), (cx - 1.5, cy + 4.0), (cx - 3.5, cy + 3.0), (cx - 5.6, cy - 0.5)], color: w });
    dl.push(DisplayItem::FillPolygon { points: vec![(cx + 1.5, cy + 1.0), (cx + 4.5, cy + 0.5), (cx + 5.0, cy + 3.0), (cx + 2.0, cy + 5.5), (cx + 1.0, cy + 3.5)], color: w });
}

impl BrowserUi {
    pub(crate) fn paint_bookmark_bar(&self, dl: &mut DisplayList, width: f32, t: &Theme, fonts: &FontContext) {
        let Some(bar) = &self.bookmark_bar else { return };
        let l = bar.layout(width);
        dl.push(DisplayItem::FillRect { rect: l.bar, color: t.toolbar });
        let font = ui_font(fonts, FONT_SIZE);
        let hover = |dl: &mut DisplayList, target: BarTarget, r: RectF| {
            let open = bar.menu.as_ref().is_some_and(|(m, _)| *m == target);
            if open || self.hovered == Some(UiAction::Bar(target)) {
                dl.push(DisplayItem::FillRoundedRect { rect: r, radius: r.h / 2.0, color: t.button_hover });
            }
        };
        // Labels sit 1 px above the buttons' middle, as Chrome's do.
        let cy = l.bar.y + BUTTON_H / 2.0 - 1.0;
        hover(dl, BarTarget::Apps, l.apps);
        apps_icon(dl, l.apps, t.icon);
        dl.push(DisplayItem::FillRoundedRect { rect: l.separator, radius: 1.0, color: t.frame });
        if bar.items.is_empty() {
            push_text(dl, fonts, font, "For quick access, place your bookmarks here on the bookmarks bar.", 58.0, cy, width - 120.0, t.icon);
        }
        for (i, r) in &l.items {
            let item = &bar.items[*i];
            hover(dl, BarTarget::Item(*i), *r);
            let icon = RectF::new(r.x + 8.0, r.y + (BUTTON_H - 16.0) / 2.0, 16.0, 16.0);
            let x = if item.folder {
                folder_icon(dl, RectF::new(icon.x + 0.5, icon.y, 16.0, 16.0), t.icon);
                r.x + FOLDER_LABEL_X
            } else {
                globe_filled(dl, RectF::new(icon.x - 1.0, icon.y, 16.0, 16.0), t.icon);
                r.x + LABEL_X
            };
            push_text(dl, fonts, font, &item.title, x, cy, MAX_LABEL, t.icon);
        }
        if let Some(r) = l.overflow {
            hover(dl, BarTarget::Overflow, r);
            let (cx, c) = (r.x + r.w / 2.0, t.icon);
            for dx in [-3.0, 1.0] {
                dl.push(DisplayItem::StrokePolyline { points: vec![(cx + dx - 1.5, cy - 4.0), (cx + dx + 2.0, cy), (cx + dx - 1.5, cy + 4.0)], width: 1.5, color: c });
            }
        }
        if let Some((r, sep)) = l.all_bookmarks {
            dl.push(DisplayItem::FillRoundedRect { rect: sep, radius: 1.0, color: t.frame });
            hover(dl, BarTarget::AllBookmarks, r);
            folder_icon(dl, RectF::new(r.x + 8.5, r.y + (BUTTON_H - 16.0) / 2.0, 16.0, 16.0), t.icon);
            push_text(dl, fonts, font, "All Bookmarks", r.x + FOLDER_LABEL_X, cy, MAX_LABEL, t.icon);
        }
        dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, l.bar.y + l.bar.h - 1.0, width, 1.0), color: t.toolbar_separator });
    }

    /// The bar's drop-down, over the page.
    pub(crate) fn paint_bookmark_bar_menu(&self, dl: &mut DisplayList, width: f32, t: &Theme, fonts: &FontContext) {
        let Some(bar) = &self.bookmark_bar else { return };
        let Some((_, rows)) = &bar.menu else { return };
        let l = bar.layout(width);
        let (Some(first), Some(last)) = (l.menu.first(), l.menu.last()) else {
            let r = RectF::new(l.apps.x, l.bar.y + l.bar.h + 4.0, MENU_W, ROW_H + 16.0);
            crate::menu::paint_panel(dl, r);
            push_text(dl, fonts, ui_font(fonts, FONT_SIZE), "(empty)", r.x + 16.0, r.y + r.h / 2.0, MENU_W, t.icon_subtle);
            return;
        };
        crate::menu::paint_panel(dl, RectF::new(first.x, first.y - 8.0, first.w, last.y + last.h + 8.0 - (first.y - 8.0)));
        let font = ui_font(fonts, FONT_SIZE);
        for (i, (r, item)) in l.menu.iter().zip(rows).enumerate() {
            if self.hovered == Some(UiAction::BarMenuItem(i)) {
                dl.push(DisplayItem::FillRect { rect: *r, color: t.button_hover });
            }
            let icon = RectF::new(r.x + 12.0, r.y + (ROW_H - 16.0) / 2.0, 16.0, 16.0);
            if item.folder {
                folder_icon(dl, icon, t.icon);
                icons::chevron_right(dl, RectF::new(r.x + r.w - 28.0, r.y, 20.0, r.h), t.icon);
            } else {
                globe_filled(dl, icon, t.icon);
            }
            push_text(dl, fonts, font, &item.title, r.x + 40.0, r.y + r.h / 2.0, r.w - 72.0, t.text);
        }
    }

    /// Where the page starts: under the toolbar, and under the bookmarks
    /// bar while it is shown.
    #[must_use]
    pub fn content_top(&self) -> f32 {
        Self::top_height() + if self.bookmark_bar.is_some() { BAR_HEIGHT } else { 0.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(n: usize) -> BookmarkBar {
        let items = (0..n).map(|i| BarItem { id: i as u64 + 4, title: format!("Bookmark number {i}"), folder: i % 3 == 2 }).collect();
        BookmarkBar { items, all_bookmarks: true, menu: None }
    }

    /// Chrome at 1000 px: apps at 6, the separator at 42, the first button
    /// at 51; "All Bookmarks" 6 px from the right; a 35 px bar.
    #[test]
    fn the_bar_lays_out_as_chromes() {
        let b = bar(2);
        let l = b.layout(1000.0);
        assert_eq!((l.bar.y, l.bar.h), (86.0, 35.0));
        assert_eq!(l.apps.x, 6.0);
        assert_eq!(l.separator.x, 42.0);
        assert_eq!(l.items[0].1.x, 51.0);
        assert_eq!(l.items[1].1.x, l.items[0].1.x + l.items[0].1.w, "buttons abut");
        let (all, sep) = l.all_bookmarks.unwrap();
        assert!((all.x + all.w - 994.0).abs() < 0.01);
        assert!((sep.x - (all.x - 10.0)).abs() < 0.01);
        assert!(l.overflow.is_none());
        let ui = BrowserUi { bookmark_bar: Some(b), ..BrowserUi::default() };
        assert_eq!(ui.content_top(), 121.0);
        assert_eq!(BrowserUi::default().content_top(), 86.0);
    }

    #[test]
    fn what_does_not_fit_goes_behind_the_chevron() {
        let mut b = bar(30);
        let l = b.layout(1000.0);
        let o = l.overflow.expect("30 do not fit in 1000 px");
        let (_, sep) = l.all_bookmarks.unwrap();
        assert!(o.x + o.w <= sep.x);
        let shown = l.items.len();
        assert_eq!(b.overflowed(1000.0).len(), 30 - shown);
        assert_eq!(b.hit(1000.0, o.x + 5.0, o.y + 5.0), Some(UiAction::Bar(BarTarget::Overflow)));
        let r = l.items[1].1;
        assert_eq!(b.hit(1000.0, r.x + 5.0, r.y + 5.0), Some(UiAction::Bar(BarTarget::Item(1))));
        assert_eq!(b.hit(1000.0, 500.0, 300.0), None);
        b.menu = Some((BarTarget::Item(2), vec![BarItem { id: 9, title: "x".into(), folder: false }]));
        let row = b.layout(1000.0).menu[0];
        assert!(row.x == b.layout(1000.0).items[2].1.x && row.y > 121.0);
        assert_eq!(b.hit(1000.0, row.x + 5.0, row.y + 5.0), Some(UiAction::BarMenuItem(0)));
    }
}
