//! Extensions in the toolbar (Chrome's `ExtensionsToolbarContainer`,
//! ADR-0062): the pinned extensions' buttons with their badges, the
//! puzzle button and its menu (Chrome's `ExtensionsMenuView`: each
//! extension with a pin toggle, then "Manage extensions"), and an
//! extension's popup hanging under its button. Shown once an extension is
//! installed, as in Chrome. Positions measured from Chrome 159 at 1000 px.

use crate::paint::{push_text, ui_font, ui_font_weight};
use crate::theme::Theme;
use crate::{BrowserUi, UiAction, icons};
use chrominos_gfx::{Bitmap, Color, DisplayItem, DisplayList, RectF};
use chrominos_text::FontContext;
use std::sync::Arc;

/// An extension as the toolbar and the menu show it.
#[derive(Clone, Debug)]
pub struct ToolbarExtension {
    /// The extension's id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its toolbar icon, or none for Chrome's letter tile.
    pub icon: Option<Arc<Bitmap>>,
    /// Whether its button is in the toolbar.
    pub pinned: bool,
    /// The badge's text (none when empty).
    pub badge_text: String,
    /// The badge's colour, `None` for Chrome's default light grey.
    pub badge_color: Option<Color>,
    /// The button's tooltip (`action.default_title`, else the name).
    pub title: String,
}

/// An extension's popup, open under its button.
#[derive(Clone, Debug)]
pub struct ExtensionPopup {
    /// The extension (an index into [`ExtensionsUi::items`]).
    pub item: usize,
    /// Its size in CSS px, as its document asks (25×25 to 800×600).
    pub size: (f32, f32),
    /// What it last drew.
    pub frame: Option<Arc<Bitmap>>,
}

/// The extensions part of the browser chrome.
#[derive(Clone, Debug, Default)]
pub struct ExtensionsUi {
    /// The enabled extensions, in the order installed.
    pub items: Vec<ToolbarExtension>,
    /// Whether the puzzle button's menu is open.
    pub menu_open: bool,
    /// The popup, while one is open.
    pub popup: Option<ExtensionPopup>,
    /// The pinned buttons' items, left to right (Chrome keeps the order
    /// they were pinned in); empty for item order.
    pub pinned_order: Vec<usize>,
}

/// Where the toolbar's extension buttons are.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionsLayout {
    /// Pinned extensions' buttons: the item and its button.
    pub pinned: Vec<(usize, RectF)>,
    /// The puzzle button.
    pub puzzle: RectF,
    /// The separator between the extensions and the buttons after them.
    pub separator: RectF,
}

impl ExtensionsLayout {
    /// The left edge of the first button.
    #[must_use]
    pub fn start(&self) -> f32 {
        self.pinned.first().map_or(self.puzzle.x, |(_, r)| r.x)
    }
}

/// Where the menu's parts are.
#[derive(Clone, Debug)]
pub struct ExtensionsMenuLayout {
    /// The panel.
    pub panel: RectF,
    /// Each extension's row and pin button.
    pub rows: Vec<(RectF, RectF)>,
    /// "Manage extensions".
    pub manage: RectF,
}

const MENU_WIDTH: f32 = 320.0;
const MENU_ROW: f32 = 40.0;
const MENU_HEADER: f32 = 52.0;
/// Button pitch in the extensions container (34 + 2), as Chrome's.
const PITCH: f32 = 36.0;
/// The letter tile of an extension without an icon.
const TILE: Color = Color::rgba(0x6b, 0x6b, 0x6b, 0xff);
/// The badge when no colour is set.
const BADGE: Color = Color::rgba(0xf2, 0xf2, 0xf2, 0xff);
/// The pressed button and container outline while a popup is open.
const PRESSED: Color = Color::rgba(0xe1, 0xe1, 0xe1, 0xff);
const OUTLINE: Color = Color::rgba(0xb0, 0xb0, 0xb0, 0xff);

impl BrowserUi {
    /// The extension buttons before `next` (the first button after them),
    /// on a toolbar row at `by` of buttons `b` high; `None` with no
    /// extensions.
    pub(crate) fn extensions_layout(&self, next: RectF, by: f32, b: f32) -> Option<ExtensionsLayout> {
        let items = &self.extensions.items;
        if items.is_empty() {
            return None;
        }
        let separator = RectF::new(next.x - 11.0, by + (b - 16.0) / 2.0, 2.0, 16.0);
        let puzzle = RectF::new(separator.x - 9.0 - b, by, b, b);
        let pinned: Vec<usize> = if self.extensions.pinned_order.is_empty() {
            items.iter().enumerate().filter(|(_, e)| e.pinned).map(|(i, _)| i).collect()
        } else {
            self.extensions.pinned_order.iter().copied().filter(|i| items.get(*i).is_some_and(|e| e.pinned)).collect()
        };
        let n = pinned.len();
        #[allow(clippy::cast_precision_loss)]
        let pinned = pinned.into_iter().enumerate().map(|(k, i)| (i, RectF::new(puzzle.x - (n - k) as f32 * PITCH, by, b, b))).collect();
        Some(ExtensionsLayout { pinned, puzzle, separator })
    }

    /// Where the open popup is: under its button (the puzzle button when
    /// the extension is not pinned), right edges aligned, as Chrome hangs
    /// it.
    #[must_use]
    pub fn popup_rect(&self, width: f32) -> Option<RectF> {
        let p = self.extensions.popup.as_ref()?;
        let e = self.layout(width).extensions?;
        let anchor = e.pinned.iter().find(|(i, _)| *i == p.item).map_or(e.puzzle, |(_, r)| *r);
        let (w, h) = p.size;
        Some(RectF::new((anchor.x + anchor.w - 1.0 - w).max(8.0), anchor.y + anchor.h + 1.0, w, h))
    }

    /// The puzzle button's menu, when open.
    #[must_use]
    pub fn extensions_menu_layout(&self, width: f32) -> Option<ExtensionsMenuLayout> {
        if !self.extensions.menu_open {
            return None;
        }
        let e = self.layout(width).extensions?;
        let x = (e.puzzle.x + e.puzzle.w - MENU_WIDTH).max(8.0);
        let y = BrowserUi::top_height() - 4.0;
        #[allow(clippy::cast_precision_loss)]
        let rows: Vec<(RectF, RectF)> = (0..self.extensions.items.len())
            .map(|i| {
                let row = RectF::new(x, y + MENU_HEADER + i as f32 * MENU_ROW, MENU_WIDTH, MENU_ROW);
                (row, RectF::new(row.x + row.w - 16.0 - 28.0, row.y + 6.0, 28.0, 28.0))
            })
            .collect();
        let after = rows.last().map_or(y + MENU_HEADER, |(r, _)| r.y + r.h) + 9.0;
        let manage = RectF::new(x, after, MENU_WIDTH, MENU_ROW);
        Some(ExtensionsMenuLayout { panel: RectF::new(x, y, MENU_WIDTH, manage.y + manage.h + 8.0 - y), rows, manage })
    }

    /// What of the extensions UI is at `(x, y)`: the popup, the menu, or
    /// a toolbar button.
    pub(crate) fn extensions_hit(&self, width: f32, x: f32, y: f32) -> Option<UiAction> {
        if self.popup_rect(width).is_some_and(|r| r.contains(x, y)) {
            return Some(UiAction::ExtensionPopup);
        }
        if let Some(m) = self.extensions_menu_layout(width) {
            if let Some(i) = m.rows.iter().position(|(_, pin)| pin.contains(x, y)) {
                return Some(UiAction::ExtensionPin(i));
            }
            if let Some(i) = m.rows.iter().position(|(row, _)| row.contains(x, y)) {
                return Some(UiAction::ExtensionAction(i));
            }
            if m.manage.contains(x, y) {
                return Some(UiAction::ManageExtensions);
            }
            if m.panel.contains(x, y) {
                return Some(UiAction::ExtensionsPanel);
            }
        }
        let e = self.layout(width).extensions?;
        if e.puzzle.contains(x, y) {
            return Some(UiAction::Extensions);
        }
        e.pinned.iter().find(|(_, r)| r.contains(x, y)).map(|(i, _)| UiAction::ExtensionAction(*i))
    }

    pub(crate) fn paint_extensions(&self, dl: &mut DisplayList, e: &ExtensionsLayout, t: &Theme, fonts: &FontContext) {
        let popup = self.extensions.popup.as_ref().map(|p| p.item);
        if popup.is_some() {
            // Chrome outlines the container while a popup is open.
            let start = e.start();
            let r = RectF::new(start, e.puzzle.y, e.puzzle.x + e.puzzle.w - start, e.puzzle.h);
            dl.push(DisplayItem::StrokeRoundedRect { rect: r, radius: r.h / 2.0, width: 1.0, color: OUTLINE });
        }
        for &(i, r) in &e.pinned {
            let item = &self.extensions.items[i];
            if popup == Some(i) {
                dl.push(DisplayItem::FillCircle { cx: r.x + r.w / 2.0, cy: r.y + r.h / 2.0, r: r.w / 2.0, color: PRESSED });
            } else {
                self.hover_circle(dl, UiAction::ExtensionAction(i), r, t);
            }
            let icon = RectF::new(r.x + (r.w - 16.0) / 2.0, r.y + (r.h - 16.0) / 2.0, 16.0, 16.0);
            paint_icon(dl, fonts, item, icon);
            paint_badge(dl, fonts, item, icon);
        }
        self.hover_circle(dl, UiAction::Extensions, e.puzzle, t);
        icons::puzzle(dl, e.puzzle, t.icon);
        dl.push(DisplayItem::FillRect { rect: e.separator, color: t.frame });
    }

    pub(crate) fn paint_extensions_menu(&self, dl: &mut DisplayList, width: f32, t: &Theme, fonts: &FontContext) {
        let Some(m) = self.extensions_menu_layout(width) else { return };
        crate::menu::paint_panel(dl, m.panel);
        push_text(dl, fonts, ui_font_weight(fonts, 15.0, 500), "Extensions", m.panel.x + 20.0, m.panel.y + 28.0, m.panel.w - 40.0, t.text);
        let font = ui_font(fonts, 13.0);
        for (i, (row, pin)) in m.rows.iter().enumerate() {
            let item = &self.extensions.items[i];
            if self.hovered == Some(UiAction::ExtensionAction(i)) {
                dl.push(DisplayItem::FillRect { rect: *row, color: t.button_hover });
            }
            let icon = RectF::new(row.x + 20.0, row.y + 12.0, 16.0, 16.0);
            paint_icon(dl, fonts, item, icon);
            push_text(dl, fonts, font, &item.name, row.x + 52.0, row.y + row.h / 2.0, pin.x - row.x - 60.0, t.text);
            self.hover_circle(dl, UiAction::ExtensionPin(i), *pin, t);
            pin_icon(dl, *pin, item.pinned, if item.pinned { t.accent } else { t.icon });
        }
        let sep_y = m.manage.y - 5.0;
        dl.push(DisplayItem::FillRect { rect: RectF::new(m.panel.x, sep_y, m.panel.w, 1.0), color: t.toolbar_separator });
        if self.hovered == Some(UiAction::ManageExtensions) {
            dl.push(DisplayItem::FillRect { rect: m.manage, color: t.button_hover });
        }
        icons::gear(dl, RectF::new(m.manage.x + 14.0, m.manage.y + 6.0, 28.0, 28.0), t.icon);
        push_text(dl, fonts, font, "Manage extensions", m.manage.x + 52.0, m.manage.y + m.manage.h / 2.0, m.manage.w - 60.0, t.text);
    }

    pub(crate) fn paint_extension_popup(&self, dl: &mut DisplayList, width: f32) {
        let (Some(p), Some(r)) = (&self.extensions.popup, self.popup_rect(width)) else { return };
        // Square corners and a soft shadow, as Chrome's popup bubble.
        for (grow, alpha) in [(4.0, 6u8), (2.0, 10), (1.0, 24)] {
            dl.push(DisplayItem::FillRoundedRect { rect: RectF::new(r.x - grow, r.y - grow + 1.0, r.w + 2.0 * grow, r.h + 2.0 * grow), radius: grow, color: Color::rgba(0, 0, 0, alpha) });
        }
        dl.push(DisplayItem::FillRect { rect: r, color: Color::WHITE });
        if let Some(frame) = &p.frame {
            #[allow(clippy::cast_precision_loss)]
            let (bw, bh) = (frame.width() as f32, frame.height() as f32);
            // Drawn at the size it was drawn for, never stretched.
            let k = (bw / r.w).max(1e-3);
            dl.push(DisplayItem::Image { rect: RectF::new(r.x, r.y, bw / k, (bh / k).min(r.h + 1.0)), bitmap: Arc::clone(frame) });
        }
    }
}

/// An extension's icon, or Chrome's grey tile with its initial.
fn paint_icon(dl: &mut DisplayList, fonts: &FontContext, item: &ToolbarExtension, r: RectF) {
    if let Some(b) = &item.icon {
        dl.push(DisplayItem::Image { rect: r, bitmap: Arc::clone(b) });
        return;
    }
    dl.push(DisplayItem::FillRoundedRect { rect: r, radius: 2.0, color: TILE });
    let letter: String = item.name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_default();
    let font = ui_font_weight(fonts, 12.0, 500);
    let w = fonts.shape(&letter, font).width;
    push_text(dl, fonts, font, &letter, r.x + (r.w - w) / 2.0, r.y + r.h / 2.0, r.w, Color::WHITE);
}

/// The badge at the icon's bottom right: text on Chrome's light grey, or
/// on the extension's colour with black or white text, whichever reads.
fn paint_badge(dl: &mut DisplayList, fonts: &FontContext, item: &ToolbarExtension, icon: RectF) {
    if item.badge_text.is_empty() {
        return;
    }
    let font = ui_font_weight(fonts, 9.5, 600);
    let text: String = item.badge_text.chars().take(4).collect();
    let tw = fonts.shape(&text, font).width;
    let w = (tw + 6.0).clamp(16.0, 30.0);
    let rect = RectF::new(icon.x + icon.w + 6.0 - w, icon.y + icon.h + 6.0 - 13.5, w, 13.5);
    let bg = item.badge_color.unwrap_or(BADGE);
    let luminance = 0.2126 * f32::from(bg.r) + 0.7152 * f32::from(bg.g) + 0.0722 * f32::from(bg.b);
    let fg = if luminance > 140.0 || bg.a < 128 { Color::rgba(0x1f, 0x1f, 0x1f, 0xff) } else { Color::WHITE };
    dl.push(DisplayItem::FillRoundedRect { rect, radius: 3.0, color: bg });
    push_text(dl, fonts, font, &text, rect.x + (rect.w - tw) / 2.0, rect.y + rect.h / 2.0, rect.w, fg);
}

/// A pushpin: filled when pinned.
fn pin_icon(dl: &mut DisplayList, r: RectF, filled: bool, c: Color) {
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let head = vec![(cx - 3.5, cy - 6.5), (cx + 3.5, cy - 6.5), (cx + 2.5, cy - 5.0), (cx + 2.5, cy - 1.0), (cx + 5.0, cy + 2.0), (cx - 5.0, cy + 2.0), (cx - 2.5, cy - 1.0), (cx - 2.5, cy - 5.0)];
    if filled {
        dl.push(DisplayItem::FillPolygon { points: head.clone(), color: c });
    }
    let mut outline = head;
    outline.push((cx - 3.5, cy - 6.5));
    dl.push(DisplayItem::StrokePolyline { points: outline, width: 1.5, color: c });
    dl.push(DisplayItem::StrokePolyline { points: vec![(cx, cy + 2.0), (cx, cy + 7.0)], width: 1.5, color: c });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, pinned: bool) -> ToolbarExtension {
        ToolbarExtension { id: name.into(), name: name.into(), icon: None, pinned, badge_text: String::new(), badge_color: None, title: name.into() }
    }

    /// Chrome 159 at 1000 px with two pinned extensions: buttons at 665
    /// and 701, the puzzle at 737, the separator at 780, the omnibox
    /// ending 14 px before the first button; a 272 × 117 popup under the
    /// first, its right edge on the button's.
    #[test]
    fn buttons_and_popup_sit_where_chromes_do() {
        let mut ui = BrowserUi::default();
        ui.extensions.items = vec![item("Popup Test", true), item("Test One", true), item("Hidden", false)];
        let l = ui.layout(1000.0);
        let e = l.extensions.clone().expect("shown");
        assert_eq!(e.pinned.iter().map(|(i, r)| (*i, r.x)).collect::<Vec<_>>(), [(0, l.profile.x - 126.0), (1, l.profile.x - 90.0)]);
        assert_eq!(e.puzzle.x, l.profile.x - 54.0);
        assert_eq!(e.separator.x, l.profile.x - 11.0);
        assert_eq!(l.omnibox.x + l.omnibox.w, e.start() - 14.0);
        let b = e.pinned[0].1;
        assert_eq!(ui.hit_test(1000.0, b.x + 17.0, b.y + 17.0), Some(UiAction::ExtensionAction(0)));
        assert_eq!(ui.hit_test(1000.0, e.puzzle.x + 17.0, e.puzzle.y + 17.0), Some(UiAction::Extensions));
        ui.extensions.popup = Some(ExtensionPopup { item: 0, size: (272.0, 117.0), frame: None });
        let p = ui.popup_rect(1000.0).unwrap();
        assert_eq!((p.x + p.w, p.y, p.w, p.h), (b.x + b.w - 1.0, b.y + b.h + 1.0, 272.0, 117.0));
        assert_eq!(ui.hit_test(1000.0, p.x + 5.0, p.y + 5.0), Some(UiAction::ExtensionPopup));
        // No extensions: no buttons, the omnibox as before.
        assert_eq!(BrowserUi::default().layout(1000.0).extensions, None);
    }

    #[test]
    fn the_menu_lists_every_extension_with_a_pin() {
        let mut ui = BrowserUi::default();
        ui.extensions.items = vec![item("A", true), item("B", false)];
        ui.extensions.menu_open = true;
        let m = ui.extensions_menu_layout(1000.0).unwrap();
        let c = |r: RectF| (r.x + r.w / 2.0, r.y + r.h / 2.0);
        assert_eq!(ui.hit_test(1000.0, c(m.rows[1].1).0, c(m.rows[1].1).1), Some(UiAction::ExtensionPin(1)));
        assert_eq!(ui.hit_test(1000.0, m.rows[0].0.x + 60.0, c(m.rows[0].0).1), Some(UiAction::ExtensionAction(0)));
        assert_eq!(ui.hit_test(1000.0, c(m.manage).0, c(m.manage).1), Some(UiAction::ManageExtensions));
        assert_eq!(ui.hit_test(1000.0, m.panel.x + 30.0, m.panel.y + 10.0), Some(UiAction::ExtensionsPanel));
        let l = ui.layout(1000.0).extensions.unwrap();
        assert!((m.panel.x + m.panel.w - (l.puzzle.x + l.puzzle.w)).abs() < 0.01);
    }
}
