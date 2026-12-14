//! The app menu (⋮), laid out as Chrome's (`AppMenuModel`/`AppMenu`,
//! the 2025 layout): New tab / New window / Incognito tiles, a "Your
//! Chrominos" section, a "Tools and actions" section with the zoom row,
//! and Help and Settings at the foot. Rows with › open a submenu beside
//! the menu. Commands Chrominos cannot perform yet are drawn greyed out,
//! as Chrome draws disabled commands, so the menu keeps Chrome's shape
//! (ADR-0040). Google-only rows (the signed-in profile, Gemini, Lens)
//! are left out, as in Chromium builds.

use crate::icons;
use crate::paint::{push_text, ui_font, ui_font_weight};
use crate::theme::Theme;
use crate::{BrowserUi, UiAction, UiLayout};
use chrominos_gfx::{Color, DisplayItem, DisplayList, RectF};
use chrominos_text::FontContext;

/// A submenu of the app menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submenu {
    /// History (⌘Y).
    History,
    /// Bookmark this tab, Show bookmarks bar, Bookmark manager, …
    Bookmarks,
    /// Find…, Cut, Copy, Paste.
    FindAndEdit,
    /// Cast…, Save page as…, Create shortcut…, Copy link, Create QR code.
    CastSaveShare,
    /// Name window…, Reading mode, Performance, Task manager, Developer tools.
    MoreTools,
    /// About Chrominos and the help pages.
    Help,
    /// Extensions: Manage Extensions, Visit Chrome Web Store.
    Extensions,
}

/// A menu command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuCommand {
    /// Open a new tab.
    NewTab,
    /// Open a new window.
    NewWindow,
    /// Open an Incognito window (nothing kept on disk).
    Incognito,
    /// Passwords and autofill.
    Passwords,
    /// History.
    History,
    /// Downloads.
    Downloads,
    /// Bookmarks and lists.
    Bookmarks,
    /// Tab groups.
    TabGroups,
    /// Extensions › Manage Extensions (`chrominos://extensions`).
    Extensions,
    /// Extensions › Visit Chrome Web Store (greyed: no Web Store).
    WebStore,
    /// Delete browsing data.
    DeleteBrowsingData,
    /// Zoom the page out one step.
    ZoomOut,
    /// Zoom the page in one step.
    ZoomIn,
    /// Back to 100%.
    ZoomReset,
    /// Toggle full screen.
    FullScreen,
    /// Print.
    Print,
    /// Translate the page.
    Translate,
    /// Find in page.
    Find,
    /// Cut.
    Cut,
    /// Copy.
    Copy,
    /// Paste.
    Paste,
    /// Cast the tab.
    Cast,
    /// Save the page to disk.
    SavePage,
    /// Create a shortcut to the page.
    CreateShortcut,
    /// Copy the page's address.
    CopyLink,
    /// Show a QR code for the page.
    QrCode,
    /// Name the window.
    NameWindow,
    /// Reading mode.
    ReadingMode,
    /// Performance settings.
    Performance,
    /// Task manager.
    TaskManager,
    /// Developer tools for the tab.
    DevTools,
    /// About Chrominos.
    About,
    /// What's new.
    WhatsNew,
    /// Help center.
    HelpCenter,
    /// Report an issue.
    ReportIssue,
    /// Settings.
    Settings,
    /// Bookmark this tab… (⌘D).
    BookmarkThisTab,
    /// Bookmark all tabs… (⇧⌘D).
    BookmarkAllTabs,
    /// Show bookmarks bar (⇧⌘B).
    ShowBookmarksBar,
    /// Bookmark manager (⌥⌘B).
    BookmarkManager,
    /// Import bookmarks and settings…
    ImportBookmarks,
    /// Open a submenu.
    Open(Submenu),
}

impl MenuCommand {
    /// Whether Chrominos can perform the command; the others are drawn
    /// greyed out and ignore clicks.
    #[must_use]
    pub fn enabled(self) -> bool {
        matches!(
            self,
            Self::NewTab
                | Self::NewWindow
                | Self::Incognito
                | Self::ZoomOut
                | Self::ZoomIn
                | Self::ZoomReset
                | Self::FullScreen
                | Self::SavePage
                | Self::CopyLink
                | Self::DevTools
                | Self::DeleteBrowsingData
                | Self::Downloads
                | Self::History
                | Self::Find
                | Self::Print
                | Self::Cut
                | Self::Copy
                | Self::Paste
                | Self::Extensions
                | Self::BookmarkThisTab
                | Self::BookmarkAllTabs
                | Self::NameWindow
                | Self::TaskManager
                | Self::HelpCenter
                | Self::QrCode
                | Self::WhatsNew
                | Self::ReportIssue
                | Self::ShowBookmarksBar
                | Self::BookmarkManager
                | Self::Settings
                | Self::About
                | Self::Open(_)
        )
    }
}

/// What a row shows at its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trailing {
    /// Nothing.
    None,
    /// A keyboard shortcut.
    Keys(&'static str),
    /// "›": the row opens a submenu.
    Chevron,
}

/// A row's icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Icon {
    Key,
    History,
    Download,
    Star,
    Grid,
    Puzzle,
    Trash,
    Print,
    Translate,
    FindPage,
    SavePage,
    Toolbox,
}

/// One row of the menu's lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    /// What it does.
    pub command: MenuCommand,
    /// Its label.
    pub label: &'static str,
    /// Shortcut or ›.
    pub trailing: Trailing,
    icon: Option<Icon>,
}

const fn row(command: MenuCommand, label: &'static str, icon: Icon, trailing: Trailing) -> Row {
    Row { command, label, trailing, icon: Some(icon) }
}

const fn sub(command: MenuCommand, label: &'static str, keys: &'static str) -> Option<Row> {
    let trailing = if keys.is_empty() { Trailing::None } else { Trailing::Keys(keys) };
    Some(Row { command, label, trailing, icon: None })
}

use MenuCommand as C;
use Trailing::{Chevron, Keys};

/// "Your Chrominos".
const YOURS: [Row; 7] = [
    row(C::Passwords, "Passwords and autofill", Icon::Key, Chevron),
    row(C::Open(Submenu::History), "History", Icon::History, Chevron),
    row(C::Downloads, "Downloads", Icon::Download, Keys("⌥⌘L")),
    row(C::Open(Submenu::Bookmarks), "Bookmarks and lists", Icon::Star, Chevron),
    row(C::TabGroups, "Tab groups", Icon::Grid, Chevron),
    row(C::Open(Submenu::Extensions), "Extensions", Icon::Puzzle, Chevron),
    row(C::DeleteBrowsingData, "Delete browsing data", Icon::Trash, Keys("⇧⌘⌫")),
];

/// "Tools and actions", under the zoom row.
const TOOLS: [Row; 5] = [
    row(C::Print, "Print", Icon::Print, Keys("⌘P")),
    row(C::Translate, "Translate", Icon::Translate, Trailing::None),
    row(C::Open(Submenu::FindAndEdit), "Find and edit", Icon::FindPage, Chevron),
    row(C::Open(Submenu::CastSaveShare), "Cast, save, and share", Icon::SavePage, Chevron),
    row(C::Open(Submenu::MoreTools), "More tools", Icon::Toolbox, Chevron),
];

/// A submenu's rows; `None` is a separator.
fn submenu_rows(s: Submenu) -> &'static [Option<Row>] {
    const FIND: [Option<Row>; 5] =
        [sub(C::Find, "Find…", "⌘F"), None, sub(C::Cut, "Cut", "⌘X"), sub(C::Copy, "Copy", "⌘C"), sub(C::Paste, "Paste", "⌘V")];
    const SHARE: [Option<Row>; 7] = [
        sub(C::Cast, "Cast…", ""),
        None,
        sub(C::SavePage, "Save page as…", "⌘S"),
        sub(C::CreateShortcut, "Create shortcut…", ""),
        None,
        sub(C::CopyLink, "Copy link", ""),
        sub(C::QrCode, "Create QR code", ""),
    ];
    const TOOLS: [Option<Row>; 6] = [
        sub(C::NameWindow, "Name window…", ""),
        sub(C::ReadingMode, "Reading mode", ""),
        sub(C::Performance, "Performance", ""),
        sub(C::TaskManager, "Task manager", ""),
        None,
        sub(C::DevTools, "Developer tools", "⌥⌘I"),
    ];
    const HELP: [Option<Row>; 5] = [
        sub(C::About, "About Chrominos", ""),
        sub(C::WhatsNew, "What's new", ""),
        sub(C::HelpCenter, "Help center", ""),
        None,
        sub(C::ReportIssue, "Report an issue…", "⌥⇧I"),
    ];
    const EXTENSIONS: [Option<Row>; 2] = [sub(C::Extensions, "Manage Extensions", ""), sub(C::WebStore, "Visit Chrome Web Store", "")];
    const HISTORY: [Option<Row>; 1] = [sub(C::History, "History", "⌘Y")];
    const BOOKMARKS: [Option<Row>; 5] = [
        sub(C::BookmarkThisTab, "Bookmark this tab…", "⌘D"),
        sub(C::BookmarkAllTabs, "Bookmark all tabs…", "⇧⌘D"),
        sub(C::ShowBookmarksBar, "Show bookmarks bar", "⇧⌘B"),
        sub(C::BookmarkManager, "Bookmark manager", "⌥⌘B"),
        sub(C::ImportBookmarks, "Import bookmarks and settings…", ""),
    ];
    match s {
        Submenu::Bookmarks => &BOOKMARKS,
        Submenu::History => &HISTORY,
        Submenu::Extensions => &EXTENSIONS,
        Submenu::FindAndEdit => &FIND,
        Submenu::CastSaveShare => &SHARE,
        Submenu::MoreTools => &TOOLS,
        Submenu::Help => &HELP,
    }
}

// Measured on Chrome's menu (macOS, 2025 layout), in DIPs from the
// panel's top left.
const WIDTH: f32 = 322.0;
const PAD: f32 = 12.0;
const TILE_TOP: f32 = 12.0;
const TILE_H: f32 = 55.0;
const TILE_GAP: f32 = 9.0;
/// A section header's height; its text is centred `HEADER_CY` down.
const HEADER_H: f32 = 42.0;
const HEADER_CY: f32 = 25.5;
const ROW_H: f32 = 32.0;
const LIST_PAD: f32 = 6.0;
const ZOOM_H: f32 = 46.0;
const GROUP_GAP: f32 = 5.0;
const FOOTER_H: f32 = 42.0;
const ICON_CX: f32 = 36.0;
const LABEL_X: f32 = 60.5;
const KEYS_RIGHT: f32 = 296.0;
const CHEVRON_CX: f32 = 290.0;
const RADIUS: f32 = 16.0;
const INNER_RADIUS: f32 = 4.0;
const SUB_W: f32 = 250.0;
const SUB_PAD: f32 = 8.0;
const SEPARATOR_H: f32 = 9.0;

/// Colours sampled from Chrome's menu.
const TINTED: Color = Color::rgb(0xED, 0xF2, 0xFA);
const TINTED_TEXT: Color = Color::rgb(0x05, 0x1E, 0x49);
const GREY: Color = Color::rgb(0xF2, 0xF2, 0xF2);
const HOVER: Color = Color::rgba(0x1F, 0x1F, 0x1F, 0x0F);
const TILE_BORDER: Color = Color::rgb(0xA8, 0xC7, 0xFA);
const SEPARATOR: Color = Color::rgb(0xC7, 0xC7, 0xC7);
const SUB_SEPARATOR: Color = Color::rgb(0xE3, 0xE3, 0xE3);
const SHORTCUT: Color = Color::rgb(0x47, 0x47, 0x47);
/// Disabled text and icons: the colour at 38%, as Material does.
const fn disabled(c: Color) -> Color {
    Color::rgba(c.r, c.g, c.b, 97)
}

/// A rounded background behind some rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Group {
    /// Its area.
    pub rect: RectF,
    /// Top corners' radius.
    pub top_radius: f32,
    /// Bottom corners' radius.
    pub bottom_radius: f32,
    /// Blue-tinted ("Your Chrominos") or grey.
    pub tinted: bool,
}

/// An open submenu's rectangles.
#[derive(Clone, Debug, PartialEq)]
pub struct SubmenuLayout {
    /// Which submenu.
    pub which: Submenu,
    /// Its panel.
    pub panel: RectF,
    /// Its rows.
    pub rows: Vec<(RectF, Row)>,
    /// The y of each separator line.
    pub separators: Vec<f32>,
}

/// The menu's rectangles.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuLayout {
    /// The panel.
    pub panel: RectF,
    /// Every clickable part of the panel and its command.
    pub targets: Vec<(RectF, MenuCommand)>,
    /// The list rows (also in `targets`).
    pub rows: Vec<(RectF, Row, bool)>,
    /// Backgrounds behind the sections' rows.
    pub groups: Vec<Group>,
    /// Section headers: text and its centre line.
    pub headers: Vec<(&'static str, f32)>,
    /// The zoom row's background.
    pub zoom_row: RectF,
    /// The zoom percentage label's centre.
    pub zoom_label: (f32, f32),
    /// The open submenu.
    pub submenu: Option<SubmenuLayout>,
}

impl BrowserUi {
    /// Lays out the open menu under the ⋮ button.
    #[must_use]
    pub fn menu_layout(&self, l: &UiLayout) -> MenuLayout {
        let window_w = l.menu.x + l.menu.w + crate::metrics::TOOLBAR_TRAILING;
        let x = (l.menu.x + l.menu.w - WIDTH).max(4.0);
        let y = l.menu.y + l.menu.h + 2.0;
        let inner = WIDTH - 2.0 * PAD;
        let mut targets = Vec::new();
        let mut rows = Vec::new();
        let mut groups = Vec::new();
        let mut headers = Vec::new();

        let tile_w = (inner - 2.0 * TILE_GAP) / 3.0;
        for (i, cmd) in [C::NewTab, C::NewWindow, C::Incognito].into_iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            targets.push((RectF::new(x + PAD + i as f32 * (tile_w + TILE_GAP), y + TILE_TOP, tile_w, TILE_H), cmd));
        }
        let mut cy = y + TILE_TOP + TILE_H;

        let mut out = Lists { targets: &mut targets, rows: &mut rows, groups: &mut groups, x: x + PAD, w: inner };
        headers.push(("Your Chrominos", cy + HEADER_CY));
        cy += HEADER_H;
        out.list(&mut cy, &YOURS, true, RADIUS);

        headers.push(("Tools and actions", cy + HEADER_CY));
        cy += HEADER_H;
        let zoom_row = RectF::new(x + PAD, cy, inner, ZOOM_H);
        let zcy = cy + ZOOM_H / 2.0;
        let b = 28.0;
        let circle = |cx: f32| RectF::new(x + cx - b / 2.0, zcy - b / 2.0, b, b);
        let (minus, plus) = (circle(129.0), circle(223.0));
        out.targets.push((minus, C::ZoomOut));
        out.targets.push((RectF::new(minus.x + b + 2.0, zcy - b / 2.0, plus.x - minus.x - b - 4.0, b), C::ZoomReset));
        out.targets.push((plus, C::ZoomIn));
        out.targets.push((circle(284.0), C::FullScreen));
        out.groups.push(Group { rect: zoom_row, top_radius: RADIUS, bottom_radius: INNER_RADIUS, tinted: false });
        cy += ZOOM_H + GROUP_GAP;
        out.list(&mut cy, &TOOLS, false, INNER_RADIUS);

        // Footer: Help › at the left, ⚙ Settings at the right.
        let fy = cy + (FOOTER_H - ROW_H) / 2.0;
        let help = RectF::new(x + 8.0, fy, 70.0, ROW_H);
        let settings = RectF::new(x + 222.0, fy, WIDTH - 222.0 - 8.0, ROW_H);
        targets.push((help, C::Open(Submenu::Help)));
        targets.push((settings, C::Settings));
        let panel = RectF::new(x, y, WIDTH, cy + FOOTER_H - y);

        let submenu = self.submenu.map(|which| {
            let opener = targets.iter().find(|(_, c)| *c == C::Open(which)).map_or(panel, |(r, _)| *r);
            let items = submenu_rows(which);
            let h: f32 = items.iter().map(|r| if r.is_some() { ROW_H } else { SEPARATOR_H }).sum::<f32>() + 2.0 * SUB_PAD;
            // Beside the menu on the right if it fits, else on the left.
            let sx = if panel.x + panel.w + SUB_W <= window_w { panel.x + panel.w - 2.0 } else { (panel.x - SUB_W + 2.0).max(0.0) };
            // Its first row level with the opener; Help's opens upwards.
            let sy = if which == Submenu::Help { opener.y + opener.h + SUB_PAD - h } else { opener.y - SUB_PAD };
            let mut ry = sy + SUB_PAD;
            let mut rows = Vec::new();
            let mut separators = Vec::new();
            for r in items {
                match r {
                    Some(r) => {
                        rows.push((RectF::new(sx, ry, SUB_W, ROW_H), *r));
                        ry += ROW_H;
                    }
                    None => {
                        separators.push(ry + SEPARATOR_H / 2.0);
                        ry += SEPARATOR_H;
                    }
                }
            }
            SubmenuLayout { which, panel: RectF::new(sx, sy, SUB_W, h), rows, separators }
        });

        MenuLayout { panel, targets, rows, groups, headers, zoom_row, zoom_label: (x + 176.0, zcy), submenu }
    }

    /// What a click at `(x, y)` does while the menu is open: a command
    /// (disabled ones too: see [`BrowserUi::menu_click`]), or `None` inside
    /// a panel but off any command. Outside the panels it returns
    /// `Some(UiAction::Menu)` (the click closes the menu).
    #[must_use]
    pub fn menu_hit_test(&self, width: f32, x: f32, y: f32) -> Option<UiAction> {
        let m = self.menu_layout(&self.layout(width));
        if let Some(s) = &m.submenu
            && s.panel.contains(x, y) {
                return s.rows.iter().find(|(r, _)| r.contains(x, y)).map(|(_, r)| UiAction::Command(r.command));
            }
        if !m.panel.contains(x, y) {
            return Some(UiAction::Menu);
        }
        m.targets.iter().find(|(r, _)| r.contains(x, y)).map(|(_, c)| UiAction::Command(*c))
    }

    /// A click on a menu command: opens a submenu (the menu stays open),
    /// ignores a disabled command, or closes the menu and returns the
    /// command to perform.
    pub fn menu_click(&mut self, c: MenuCommand) -> Option<MenuCommand> {
        if let C::Open(s) = c {
            self.submenu = Some(s);
            return None;
        }
        if !c.enabled() {
            return None;
        }
        self.close_menu();
        Some(c)
    }

    /// Closes the menu and its submenu.
    pub fn close_menu(&mut self) {
        self.menu_open = false;
        self.submenu = None;
    }

    /// Esc: closes the open submenu, else the menu.
    pub fn menu_escape(&mut self) {
        if self.submenu.take().is_none() {
            self.menu_open = false;
        }
    }

    /// Records what is under the pointer. In the menu, resting on a ›
    /// row opens its submenu and resting on another row of the menu
    /// closes it, as in Chrome. Returns whether anything changed.
    pub fn set_hovered(&mut self, hovered: Option<UiAction>) -> bool {
        let mut changed = hovered != self.hovered;
        self.hovered = hovered;
        if self.menu_open
            && let Some(UiAction::Command(c)) = hovered {
                let in_submenu = self.submenu.is_some_and(|s| submenu_rows(s).iter().flatten().any(|r| r.command == c));
                let next = match c {
                    C::Open(s) => Some(s),
                    _ if in_submenu => self.submenu,
                    _ => None,
                };
                if next != self.submenu {
                    self.submenu = next;
                    changed = true;
                }
            }
        changed
    }

    pub(crate) fn paint_menu(&self, dl: &mut DisplayList, l: &UiLayout, t: &Theme, fonts: &FontContext) {
        let m = self.menu_layout(l);
        paint_panel(dl, m.panel);
        let font = ui_font(fonts, 13.0);
        let header_font = ui_font_weight(fonts, 15.0, 500);
        let hovered = |cmd: MenuCommand| cmd.enabled() && self.hovered == Some(UiAction::Command(cmd));

        // Tiles.
        for (r, cmd) in m.targets.iter().take(3) {
            let fill = if hovered(*cmd) { TINTED } else { Color::WHITE };
            dl.push(DisplayItem::FillRoundedRect { rect: *r, radius: 12.0, color: fill });
            dl.push(DisplayItem::StrokeRoundedRect { rect: *r, radius: 12.0, width: 1.0, color: TILE_BORDER });
            let icon = RectF::new(r.x + r.w / 2.0 - 10.0, r.y + 19.5 - 10.0, 20.0, 20.0);
            let label = match cmd {
                C::NewTab => {
                    icons::tab_window(dl, icon, t.accent, false);
                    "New tab"
                }
                C::NewWindow => {
                    icons::tab_window(dl, icon, t.accent, true);
                    "New window"
                }
                _ => {
                    icons::incognito(dl, icon, t.accent);
                    "Incognito"
                }
            };
            let w = fonts.shape(label, font).width;
            push_text(dl, fonts, font, label, r.x + (r.w - w) / 2.0, r.y + 38.0, r.w, t.accent);
        }

        for (text, cy) in &m.headers {
            push_text(dl, fonts, header_font, text, m.panel.x + PAD, *cy, WIDTH, t.text);
        }
        for g in &m.groups {
            paint_group(dl, g);
        }

        // Zoom row.
        let zr = m.zoom_row;
        let zcy = zr.y + zr.h / 2.0;
        icons::zoom(dl, RectF::new(m.panel.x + ICON_CX - 10.0, zcy - 10.0, 20.0, 20.0), t.text);
        push_text(dl, fonts, font, "Zoom", m.panel.x + LABEL_X, zcy, 70.0, t.text);
        for (r, cmd) in &m.targets {
            match cmd {
                C::ZoomOut | C::ZoomIn | C::FullScreen => {
                    let fill = if hovered(*cmd) { Color::rgb(0xE3, 0xE3, 0xE3) } else { Color::WHITE };
                    dl.push(DisplayItem::FillCircle { cx: r.x + r.w / 2.0, cy: r.y + r.h / 2.0, r: r.w / 2.0, color: fill });
                    if *cmd == C::FullScreen {
                        icons::full_screen(dl, *r, t.text);
                    } else {
                        icons::minus_plus(dl, *r, *cmd == C::ZoomIn, t.text);
                    }
                }
                _ => {}
            }
        }
        let label = format!("{}%", self.zoom_percent);
        let w = fonts.shape(&label, font).width;
        push_text(dl, fonts, font, &label, m.zoom_label.0 - w / 2.0, m.zoom_label.1, 80.0, t.text);
        dl.push(DisplayItem::FillRect { rect: RectF::new(m.panel.x + 253.0, zr.y + 12.0, 1.0, zr.h - 24.0), color: SEPARATOR });

        // List rows.
        for (r, item, tinted) in &m.rows {
            let opener = matches!(item.command, C::Open(s) if self.submenu == Some(s));
            if hovered(item.command) || opener {
                dl.push(DisplayItem::FillRect { rect: *r, color: HOVER });
            }
            let base = if *tinted { TINTED_TEXT } else { t.text };
            let (c, keys) = if item.command.enabled() { (base, SHORTCUT) } else { (disabled(base), disabled(SHORTCUT)) };
            let cy = r.y + r.h / 2.0;
            if let Some(icon) = item.icon {
                paint_icon(dl, icon, RectF::new(m.panel.x + ICON_CX - 10.0, cy - 10.0, 20.0, 20.0), c);
            }
            push_text(dl, fonts, font, item.label, m.panel.x + LABEL_X, cy, 200.0, c);
            paint_trailing(dl, fonts, font, item.trailing, m.panel.x + KEYS_RIGHT, m.panel.x + CHEVRON_CX, cy, keys);
        }

        // Footer.
        let help = m.targets.iter().find(|(_, c)| *c == C::Open(Submenu::Help)).map(|(r, _)| *r);
        let settings = m.targets.iter().find(|(_, c)| *c == C::Settings).map(|(r, _)| *r);
        if let (Some(help), Some(settings)) = (help, settings) {
            let cy = help.y + help.h / 2.0;
            if hovered(C::Open(Submenu::Help)) || self.submenu == Some(Submenu::Help) {
                dl.push(DisplayItem::FillRoundedRect { rect: help, radius: 8.0, color: HOVER });
            }
            push_text(dl, fonts, font, "Help", m.panel.x + 20.5, cy, 60.0, t.accent);
            icons::chevron_right(dl, RectF::new(m.panel.x + 62.5 - 10.0, cy - 10.0, 20.0, 20.0), t.accent);
            if hovered(C::Settings) {
                dl.push(DisplayItem::FillRoundedRect { rect: settings, radius: 8.0, color: HOVER });
            }
            let c = t.accent;
            icons::gear(dl, RectF::new(m.panel.x + 237.0 - 10.0, cy - 10.0, 20.0, 20.0), c);
            let w = fonts.shape("Settings", font).width;
            push_text(dl, fonts, font, "Settings", settings.x + settings.w - 1.0 - w, cy, 80.0, c);
        }

        if let Some(s) = &m.submenu {
            paint_panel(dl, s.panel);
            for y in &s.separators {
                dl.push(DisplayItem::FillRect { rect: RectF::new(s.panel.x, y.round() - 0.5, s.panel.w, 1.0), color: SUB_SEPARATOR });
            }
            for (r, item) in &s.rows {
                if hovered(item.command) {
                    dl.push(DisplayItem::FillRect { rect: *r, color: HOVER });
                }
                let (c, keys) = if item.command.enabled() { (t.text, SHORTCUT) } else { (disabled(t.text), disabled(SHORTCUT)) };
                let cy = r.y + r.h / 2.0;
                push_text(dl, fonts, font, item.label, r.x + 16.0, cy, r.w - 90.0, c);
                paint_trailing(dl, fonts, font, item.trailing, r.x + r.w - 16.0, r.x + r.w - 20.0, cy, keys);
            }
        }
    }
}

/// Where [`MenuLayout`]'s lists are collected.
struct Lists<'a> {
    targets: &'a mut Vec<(RectF, MenuCommand)>,
    rows: &'a mut Vec<(RectF, Row, bool)>,
    groups: &'a mut Vec<Group>,
    x: f32,
    w: f32,
}

impl Lists<'_> {
    /// Lays out a group of rows from `*cy` down, moving `*cy` past it.
    fn list(&mut self, cy: &mut f32, items: &[Row], tinted: bool, top_radius: f32) {
        #[allow(clippy::cast_precision_loss)]
        let rect = RectF::new(self.x, *cy, self.w, items.len() as f32 * ROW_H + 2.0 * LIST_PAD);
        self.groups.push(Group { rect, top_radius, bottom_radius: RADIUS, tinted });
        for (i, r) in items.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let rr = RectF::new(rect.x, rect.y + LIST_PAD + i as f32 * ROW_H, self.w, ROW_H);
            self.targets.push((rr, r.command));
            self.rows.push((rr, *r, tinted));
        }
        *cy = rect.y + rect.h;
    }
}

/// A white panel with a soft shadow and a hairline edge.
pub(crate) fn paint_panel(dl: &mut DisplayList, p: RectF) {
    for (grow, alpha) in [(6.0, 5u8), (3.0, 9), (1.0, 22)] {
        dl.push(DisplayItem::FillRoundedRect {
            rect: RectF::new(p.x - grow, p.y - grow + 1.0, p.w + 2.0 * grow, p.h + 2.0 * grow),
            radius: 12.0 + grow,
            color: Color::rgba(0, 0, 0, alpha),
        });
    }
    dl.push(DisplayItem::FillRoundedRect { rect: p, radius: 12.0, color: Color::WHITE });
}

/// A group background with different top and bottom corner radii: the
/// union of two rounded rectangles of one colour.
fn paint_group(dl: &mut DisplayList, g: &Group) {
    let color = if g.tinted { TINTED } else { GREY };
    let r = g.rect;
    let (small, big) = (g.top_radius.min(g.bottom_radius), g.top_radius.max(g.bottom_radius));
    dl.push(DisplayItem::FillRoundedRect { rect: r, radius: big, color });
    if small < big {
        let half = r.h / 2.0;
        let rect = if g.top_radius < g.bottom_radius { RectF::new(r.x, r.y, r.w, half) } else { RectF::new(r.x, r.y + half, r.w, half) };
        dl.push(DisplayItem::FillRoundedRect { rect, radius: small, color });
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_trailing(dl: &mut DisplayList, fonts: &FontContext, font: chrominos_text::Font, t: Trailing, right: f32, chevron_cx: f32, cy: f32, c: Color) {
    match t {
        Trailing::Keys(keys) => {
            let w = fonts.shape(keys, font).width;
            push_text(dl, fonts, font, keys, right - w, cy, 80.0, c);
        }
        Trailing::Chevron => icons::chevron_right(dl, RectF::new(chevron_cx - 10.0, cy - 10.0, 20.0, 20.0), c),
        Trailing::None => {}
    }
}

fn paint_icon(dl: &mut DisplayList, icon: Icon, r: RectF, c: Color) {
    match icon {
        Icon::Key => icons::key(dl, r, c),
        Icon::History => icons::history(dl, r, c),
        Icon::Download => icons::download(dl, r, c),
        Icon::Star => icons::star(dl, r, c),
        Icon::Grid => icons::grid(dl, r, c),
        Icon::Puzzle => icons::puzzle(dl, r, c),
        Icon::Trash => icons::trash(dl, r, c),
        Icon::Print => icons::print(dl, r, c),
        Icon::Translate => icons::translate(dl, r, c),
        Icon::FindPage => icons::find_page(dl, r, c),
        Icon::SavePage => icons::save_page(dl, r, c),
        Icon::Toolbox => icons::toolbox(dl, r, c),
    }
}
