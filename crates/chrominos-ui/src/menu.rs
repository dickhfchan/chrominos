//! The app menu (⋮), laid out in the style of Chrome's
//! (`AppMenuModel`/`AppMenu`): new tab and new window tiles, a zoom row,
//! then a list of commands with their shortcuts. Only commands Chrominos
//! performs are listed.

use crate::paint::{push_text, ui_font};
use crate::theme::Theme;
use crate::{BrowserUi, UiAction, UiLayout};
use chrominos_gfx::{Color, DisplayItem, DisplayList, RectF};
use chrominos_text::FontContext;

/// A menu command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuCommand {
    /// Open a new tab.
    NewTab,
    /// Open a new window.
    NewWindow,
    /// Zoom the page out one step.
    ZoomOut,
    /// Zoom the page in one step.
    ZoomIn,
    /// Back to 100%.
    ZoomReset,
    /// Toggle full screen.
    FullScreen,
    /// Save the page to disk.
    SavePage,
    /// Reload the page.
    Reload,
    /// Close the current tab.
    CloseTab,
    /// Quit.
    Exit,
}

const WIDTH: f32 = 320.0;
const PAD: f32 = 12.0;
const TILE_H: f32 = 56.0;
const ZOOM_H: f32 = 48.0;
const ROW_H: f32 = 32.0;

/// The list rows: command, label, shortcut.
const ROWS: [(MenuCommand, &str, &str); 4] = [
    (MenuCommand::Reload, "Reload", "⌘R"),
    (MenuCommand::SavePage, "Save page", "⌘S"),
    (MenuCommand::CloseTab, "Close tab", "⌘W"),
    (MenuCommand::Exit, "Quit Chrominos", "⌘Q"),
];

/// The menu's rectangles.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuLayout {
    /// The panel.
    pub panel: RectF,
    /// Every clickable part and its command.
    pub targets: Vec<(RectF, MenuCommand)>,
    /// The zoom row's group background.
    pub zoom_row: RectF,
    /// The list's group background.
    pub list: RectF,
    /// The zoom percentage label's centre.
    pub zoom_label: (f32, f32),
}

impl BrowserUi {
    /// Lays out the open menu under the ⋮ button.
    #[must_use]
    pub fn menu_layout(&self, l: &UiLayout) -> MenuLayout {
        let x = (l.menu.x + l.menu.w - WIDTH).max(4.0);
        let y = l.menu.y + l.menu.h + 2.0;
        let inner = WIDTH - 2.0 * PAD;
        let mut targets = Vec::new();
        let tile_w = (inner - 8.0) / 2.0;
        targets.push((RectF::new(x + PAD, y + PAD, tile_w, TILE_H), MenuCommand::NewTab));
        targets.push((RectF::new(x + PAD + tile_w + 8.0, y + PAD, tile_w, TILE_H), MenuCommand::NewWindow));
        let zy = y + PAD + TILE_H + PAD;
        let zoom_row = RectF::new(x + PAD, zy, inner, ZOOM_H);
        let cy = zy + ZOOM_H / 2.0;
        let b = 28.0;
        let minus = RectF::new(x + PAD + 96.0, cy - b / 2.0, b, b);
        let plus = RectF::new(minus.x + 112.0, cy - b / 2.0, b, b);
        let full = RectF::new(x + WIDTH - PAD - 8.0 - b, cy - b / 2.0, b, b);
        targets.push((minus, MenuCommand::ZoomOut));
        targets.push((plus, MenuCommand::ZoomIn));
        targets.push((RectF::new(minus.x + b + 4.0, cy - b / 2.0, plus.x - minus.x - b - 8.0, b), MenuCommand::ZoomReset));
        targets.push((full, MenuCommand::FullScreen));
        let ly = zy + ZOOM_H + 8.0;
        #[allow(clippy::cast_precision_loss)]
        let list = RectF::new(x + PAD, ly, inner, ROWS.len() as f32 * ROW_H + 8.0);
        for (i, (cmd, _, _)) in ROWS.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            targets.push((RectF::new(list.x, ly + 4.0 + i as f32 * ROW_H, inner, ROW_H), *cmd));
        }
        let panel = RectF::new(x, y, WIDTH, list.y + list.h + PAD - y);
        MenuLayout { panel, targets, zoom_row, list, zoom_label: (minus.x + b + (plus.x - minus.x - b) / 2.0, cy) }
    }

    /// What a click at `(x, y)` does while the menu is open: a command, or
    /// `None` inside the panel but off any command. Outside the panel it
    /// returns `Some(UiAction::Menu)` (the click closes the menu).
    #[must_use]
    pub fn menu_hit_test(&self, width: f32, x: f32, y: f32) -> Option<UiAction> {
        let m = self.menu_layout(&self.layout(width));
        if !m.panel.contains(x, y) {
            return Some(UiAction::Menu);
        }
        m.targets.iter().find(|(r, _)| r.contains(x, y)).map(|(_, c)| UiAction::Command(*c))
    }

    pub(crate) fn paint_menu(&self, dl: &mut DisplayList, l: &UiLayout, t: &Theme, fonts: &FontContext) {
        let m = self.menu_layout(l);
        let p = m.panel;
        // A soft shadow, then the panel.
        for (grow, alpha) in [(6.0, 10u8), (3.0, 18), (1.0, 30)] {
            dl.push(DisplayItem::FillRoundedRect {
                rect: RectF::new(p.x - grow, p.y - grow + 2.0, p.w + 2.0 * grow, p.h + 2.0 * grow),
                radius: 12.0 + grow,
                color: Color::rgba(0, 0, 0, alpha),
            });
        }
        dl.push(DisplayItem::FillRoundedRect { rect: p, radius: 12.0, color: Color::WHITE });
        let font = ui_font(fonts, 13.0);
        let group = Color::rgb(0xEE, 0xF1, 0xF6);
        let hover = Color::rgb(0xDD, 0xE3, 0xEC);
        let hovered = |cmd: MenuCommand| self.hovered == Some(UiAction::Command(cmd));
        for (r, cmd) in &m.targets {
            match cmd {
                MenuCommand::NewTab | MenuCommand::NewWindow => {
                    let fill = if hovered(*cmd) { group } else { Color::WHITE };
                    dl.push(DisplayItem::FillRoundedRect { rect: *r, radius: 12.0, color: fill });
                    dl.push(DisplayItem::StrokeRoundedRect { rect: *r, radius: 12.0, width: 1.0, color: Color::rgb(0xA8, 0xC7, 0xFA) });
                    let icon = RectF::new(r.x + r.w / 2.0 - 8.0, r.y + 10.0, 16.0, 14.0);
                    dl.push(DisplayItem::StrokeRoundedRect { rect: icon, radius: 2.0, width: 1.6, color: t.accent });
                    dl.push(DisplayItem::FillRect { rect: RectF::new(icon.x, icon.y, icon.w, 3.0), color: t.accent });
                    if *cmd == MenuCommand::NewWindow {
                        // A plus badge at the top right.
                        let (bx, by) = (icon.x + icon.w + 1.0, icon.y - 1.0);
                        dl.push(DisplayItem::FillCircle { cx: bx, cy: by, r: 5.0, color: Color::WHITE });
                        dl.push(DisplayItem::FillRect { rect: RectF::new(bx - 3.5, by - 0.8, 7.0, 1.6), color: t.accent });
                        dl.push(DisplayItem::FillRect { rect: RectF::new(bx - 0.8, by - 3.5, 1.6, 7.0), color: t.accent });
                    }
                    let label = if *cmd == MenuCommand::NewTab { "New tab" } else { "New window" };
                    let w = fonts.shape(label, font).width;
                    push_text(dl, fonts, font, label, r.x + (r.w - w) / 2.0, r.y + 40.0, r.w, t.accent);
                }
                _ => {}
            }
        }
        // Zoom row.
        dl.push(DisplayItem::FillRoundedRect { rect: m.zoom_row, radius: 12.0, color: group });
        let zr = m.zoom_row;
        push_text(dl, fonts, font, "Zoom", zr.x + 16.0, zr.y + zr.h / 2.0, 70.0, t.text);
        for (r, cmd) in &m.targets {
            let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            match cmd {
                MenuCommand::ZoomOut | MenuCommand::ZoomIn => {
                    dl.push(DisplayItem::FillCircle { cx, cy, r: r.w / 2.0, color: if hovered(*cmd) { hover } else { Color::WHITE } });
                    dl.push(DisplayItem::FillRect { rect: RectF::new(cx - 5.0, cy - 0.75, 10.0, 1.5), color: t.icon });
                    if *cmd == MenuCommand::ZoomIn {
                        dl.push(DisplayItem::FillRect { rect: RectF::new(cx - 0.75, cy - 5.0, 1.5, 10.0), color: t.icon });
                    }
                }
                MenuCommand::FullScreen => {
                    dl.push(DisplayItem::FillCircle { cx, cy, r: r.w / 2.0, color: if hovered(*cmd) { hover } else { Color::WHITE } });
                    for (sx, sy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                        let (x0, y0) = (cx + sx * 6.0, cy + sy * 6.0);
                        dl.push(DisplayItem::StrokePolyline {
                            points: vec![(x0, y0 - sy * 3.5), (x0, y0), (x0 - sx * 3.5, y0)],
                            width: 1.6,
                            color: t.icon,
                        });
                    }
                }
                _ => {}
            }
        }
        let label = format!("{}%", self.zoom_percent);
        let w = fonts.shape(&label, font).width;
        push_text(dl, fonts, font, &label, m.zoom_label.0 - w / 2.0, m.zoom_label.1, 80.0, t.text);
        dl.push(DisplayItem::FillRect {
            rect: RectF::new(zr.x + zr.w - 52.0, zr.y + 12.0, 1.0, zr.h - 24.0),
            color: Color::rgb(0xC4, 0xC7, 0xC5),
        });
        // Command list.
        dl.push(DisplayItem::FillRoundedRect { rect: m.list, radius: 12.0, color: group });
        let rows = m.targets.iter().filter(|(_, c)| ROWS.iter().any(|(rc, _, _)| rc == c));
        for ((r, cmd), (_, label, keys)) in rows.zip(ROWS) {
            if hovered(*cmd) {
                dl.push(DisplayItem::FillRect { rect: *r, color: hover });
            }
            let cy = r.y + r.h / 2.0;
            push_text(dl, fonts, font, label, r.x + 16.0, cy, r.w - 80.0, t.text);
            let kw = fonts.shape(keys, font).width;
            push_text(dl, fonts, font, keys, r.x + r.w - 16.0 - kw, cy, 60.0, t.text_secondary);
        }
    }
}
