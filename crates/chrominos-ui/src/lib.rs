//! # chrominos-ui
//!
//! The browser chrome — tab strip, toolbar and omnibox — as a pure model
//! with layout, painting (to a [`DisplayList`](chrominos_gfx::DisplayList)) and hit testing. It has no
//! windowing dependency, so it can be unit-tested and rendered offscreen for
//! side-by-side comparison with Chrome's UI.
//!
//! Structure mirrors Chromium's `chrome/browser/ui/views` split:
//! [`BrowserUi`] ≈ `BrowserView`, the tab strip ≈ `TabStrip`, the toolbar ≈
//! `ToolbarView`, the omnibox ≈ `LocationBarView`. Dimensions and colours
//! live in [`metrics`] and [`theme`] (≈ `layout_constants.cc`, color mixers)
//! and were calibrated against Chrome window captures with
//! `scripts/compare-ui.sh`.

mod bookmark;
mod bookmark_all;
mod prompt;
mod task_manager;
pub mod qr;
mod qr_bubble;
mod bookmark_bar;
mod extensions;
pub use extensions::{ExtensionPopup, ExtensionsLayout, ExtensionsMenuLayout, ExtensionsUi, ToolbarExtension};
pub use bookmark_bar::{BAR_HEIGHT, BarItem, BarLayout, BarTarget, BookmarkBar};
mod find;
pub use bookmark::{BookmarkBubble, BubbleLayout};
pub use bookmark_all::{BookmarkAllDialog, DialogLayout};
pub use prompt::{Prompt, PromptKind, PromptLayout};
pub use qr_bubble::{MAX_INPUT as QR_MAX_INPUT, QrBubble, QrLayout, file_name as qr_file_name, image as qr_image};
pub use task_manager::{TaskHit, TaskManagerView, TaskRow, format_memory, format_rate};
mod icons;
pub use find::{FindBar, FindLayout};
mod menu;
pub mod metrics;
mod paint;
pub mod theme;
pub mod url_display;

use chrominos_gfx::RectF;
pub use menu::{Group, MenuCommand, MenuLayout, Row, Submenu, SubmenuLayout, Trailing};
use metrics as m;

/// One tab's model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabModel {
    /// Page title (falls back to the URL).
    pub title: String,
    /// Page URL.
    pub url: String,
    /// Whether a navigation is in progress.
    pub loading: bool,
    /// The page's icon, once fetched (a globe until then).
    pub favicon: Option<std::sync::Arc<chrominos_gfx::Bitmap>>,
}

/// The omnibox (location bar) edit state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Omnibox {
    /// Current text.
    pub text: String,
    /// Whether it has keyboard focus.
    pub focused: bool,
    /// Whether all text is selected (after focusing, as in Chrome).
    pub select_all: bool,
}

impl Omnibox {
    /// Inserts typed text, replacing a full selection.
    pub fn insert(&mut self, s: &str) {
        if self.select_all {
            self.text.clear();
            self.select_all = false;
        }
        self.text.push_str(s);
    }

    /// Deletes one character (or the whole selection).
    pub fn backspace(&mut self) {
        if self.select_all {
            self.text.clear();
            self.select_all = false;
        } else {
            self.text.pop();
        }
    }
}

/// Something the user clicked in the browser chrome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiAction {
    /// Navigate back.
    Back,
    /// Navigate forward.
    Forward,
    /// Reload (or stop).
    Reload,
    /// Focus the omnibox.
    FocusOmnibox,
    /// Activate tab `i`.
    SelectTab(usize),
    /// Close tab `i`.
    CloseTab(usize),
    /// Open a new tab.
    NewTab,
    /// The tab-search button.
    TabSearch,
    /// The bookmark star in the omnibox.
    Bookmark,
    /// The profile (avatar) button.
    Profile,
    /// The downloads button (shown once there was a download).
    Downloads,
    /// The find bar's query field (or its background).
    FindField,
    /// The find bar's previous-match button.
    FindPrevious,
    /// The find bar's next-match button.
    FindNext,
    /// The find bar's close button.
    FindClose,
    /// The bookmark bubble, off its controls.
    Bubble,
    /// The bubble's name field.
    BubbleName,
    /// The bubble's folder drop-down.
    BubbleFolder,
    /// Folder `i` in the open drop-down.
    BubbleFolderChoice(usize),
    /// The bubble's Remove button.
    BubbleRemove,
    /// The bubble's Done button.
    BubbleDone,
    /// The "Bookmark all tabs" dialog, off its controls (it is modal).
    AllTabsDialog,
    /// Its name field.
    AllTabsName,
    /// Folder row `i` of its tree.
    AllTabsFolder(usize),
    /// Its New folder button.
    AllTabsNewFolder,
    /// Its Cancel button.
    AllTabsCancel,
    /// Its Save button.
    AllTabsSave,
    /// The QR code bubble, off its controls.
    Qr,
    /// Its close button.
    QrClose,
    /// Its URL field.
    QrField,
    /// Its Copy button.
    QrCopy,
    /// Its Download button.
    QrDownload,
    /// A prompt ("Name this window"), off its controls (it is modal).
    Prompt,
    /// The prompt's field.
    PromptField,
    /// The prompt's Cancel.
    PromptCancel,
    /// The prompt's OK.
    PromptOk,
    /// A button on the bookmarks bar (ADR-0047).
    Bar(BarTarget),
    /// The bookmarks bar between its buttons.
    BarEmpty,
    /// Row `i` of the bookmarks bar's open drop-down.
    BarMenuItem(usize),
    /// The puzzle button: opens or closes the extensions menu (ADR-0062).
    Extensions,
    /// Extension `i`'s button (pinned, or its row in the menu).
    ExtensionAction(usize),
    /// Pins or unpins extension `i` (its row's pin in the menu).
    ExtensionPin(usize),
    /// "Manage extensions" in the menu.
    ManageExtensions,
    /// The extensions menu, off its controls.
    ExtensionsPanel,
    /// The open extension popup.
    ExtensionPopup,
    /// The app menu (⋮): opens or closes it.
    Menu,
    /// A command chosen in the app menu.
    Command(MenuCommand),
}

/// The complete browser chrome state.
#[derive(Clone, Debug)]
pub struct BrowserUi {
    /// Open tabs.
    pub tabs: Vec<TabModel>,
    /// Index of the active tab.
    pub active: usize,
    /// Location bar state.
    pub omnibox: Omnibox,
    /// Whether back navigation is possible.
    pub can_go_back: bool,
    /// Whether forward navigation is possible.
    pub can_go_forward: bool,
    /// Element under the mouse, for hover highlights.
    pub hovered: Option<UiAction>,
    /// Whether the app menu is open.
    pub menu_open: bool,
    /// The app menu's open submenu.
    pub submenu: Option<Submenu>,
    /// The page zoom shown in the menu, in percent.
    pub zoom_percent: u32,
    /// DevTools docked beside the page, when the active tab has it open
    /// (ADR-0041).
    pub devtools: Option<DevToolsPane>,
    /// The toolbar's downloads button, once the window has downloaded
    /// something (as Chrome shows it): `Some(None)` idle, `Some(Some(f))`
    /// with the share `f` of what is downloading received (ADR-0043).
    pub downloads: Option<Option<f32>>,
    /// The find bar, while open (ADR-0045).
    pub find: Option<FindBar>,
    /// Whether the page shown is bookmarked (the star is filled).
    pub bookmarked: bool,
    /// The bookmark bubble, while open (ADR-0046).
    pub bookmark_bubble: Option<BookmarkBubble>,
    /// The "Bookmark all tabs" dialog, while open.
    pub bookmark_all: Option<BookmarkAllDialog>,
    /// The "Create QR code" bubble, while open.
    pub qr_bubble: Option<QrBubble>,
    /// A one-field prompt, while open.
    pub prompt: Option<Prompt>,
    /// The bookmarks bar, while shown (ADR-0047).
    pub bookmark_bar: Option<BookmarkBar>,
    /// Installed extensions' buttons, menu and popup (ADR-0062).
    pub extensions: ExtensionsUi,
}

/// DevTools docked to the right of the page, as Chrome docks it by
/// default: what its front-end last drew.
#[derive(Clone, Debug)]
pub struct DevToolsPane {
    /// Width in CSS px, the divider included.
    pub width: f32,
    /// The window's height in CSS px.
    pub window_height: f32,
    /// The front-end as last drawn, and the size in CSS px it was drawn
    /// for: it is shown at that size, never stretched (while the divider
    /// moves it may be a size behind).
    pub frame: Option<(std::sync::Arc<chrominos_gfx::Bitmap>, f32, f32)>,
}

impl DevToolsPane {
    /// Where the pane is in a window `window_width` CSS px wide whose page
    /// starts at `top`, divider included.
    #[must_use]
    pub fn rect(&self, window_width: f32, top: f32) -> RectF {
        RectF::new(window_width - self.width, top, self.width, (self.window_height - top).max(0.0))
    }

    /// Where the front-end is drawn: right of the 1 px divider.
    #[must_use]
    pub fn content(&self, window_width: f32, top: f32) -> RectF {
        let r = self.rect(window_width, top);
        RectF::new(r.x + 1.0, r.y, (r.w - 1.0).max(0.0), r.h)
    }
}

impl Default for BrowserUi {
    fn default() -> Self {
        Self {
            tabs: vec![TabModel { title: "New Tab".into(), url: String::new(), loading: false, favicon: None }],
            active: 0,
            omnibox: Omnibox::default(),
            can_go_back: false,
            can_go_forward: false,
            hovered: None,
            menu_open: false,
            submenu: None,
            zoom_percent: 100,
            devtools: None,
            downloads: None,
            find: None,
            bookmarked: false,
            bookmark_bubble: None,
            bookmark_all: None,
            prompt: None,
            qr_bubble: None,
            bookmark_bar: None,
            extensions: ExtensionsUi::default(),
        }
    }
}

/// Computed rectangles of the chrome's controls for a window width.
#[derive(Clone, Debug, PartialEq)]
pub struct UiLayout {
    /// Tab-search button.
    pub tab_search: RectF,
    /// Each tab's bounds.
    pub tabs: Vec<RectF>,
    /// Each tab's close button.
    pub tab_close: Vec<RectF>,
    /// The new-tab button.
    pub new_tab: RectF,
    /// Back button.
    pub back: RectF,
    /// Forward button.
    pub forward: RectF,
    /// Reload button.
    pub reload: RectF,
    /// Omnibox.
    pub omnibox: RectF,
    /// Bookmark star (inside the omnibox, at its end).
    pub bookmark: RectF,
    /// Profile button.
    pub profile: RectF,
    /// Downloads button, when shown.
    pub downloads: Option<RectF>,
    /// App menu button.
    pub menu: RectF,
    /// The extensions' buttons, once an extension is installed.
    pub extensions: Option<ExtensionsLayout>,
    /// Total height of the chrome; page content starts below it.
    pub top_height: f32,
}

impl BrowserUi {
    /// Height of the browser chrome above the page.
    #[must_use]
    pub fn top_height() -> f32 {
        m::TAB_STRIP_HEIGHT + m::TOOLBAR_HEIGHT
    }

    /// Lays out controls for a window `width` px wide.
    #[must_use]
    pub fn layout(&self, width: f32) -> UiLayout {
        let tab_y = m::TAB_STRIP_HEIGHT - m::TAB_HEIGHT;
        let ts = m::TAB_SEARCH_SIZE;
        let tab_search = RectF::new(m::TAB_SEARCH_X, tab_y, ts, ts);

        let n = self.tabs.len().max(1);
        let avail = width - m::TAB_STRIP_LEADING - m::NEW_TAB_BUTTON_SIZE - m::NEW_TAB_GAP - 8.0;
        #[allow(clippy::cast_precision_loss)]
        let tab_w = (avail / n as f32 - m::TAB_SPACING).clamp(m::TAB_MIN_WIDTH, m::TAB_MAX_WIDTH);
        let mut tabs = Vec::new();
        let mut tab_close = Vec::new();
        for i in 0..self.tabs.len() {
            #[allow(clippy::cast_precision_loss)]
            let x = m::TAB_STRIP_LEADING + i as f32 * (tab_w + m::TAB_SPACING);
            tabs.push(RectF::new(x, tab_y, tab_w, m::TAB_HEIGHT));
            let cs = m::TAB_CLOSE_SIZE;
            let content_cy = tab_y + (m::TAB_HEIGHT - m::TAB_FOOT_RADIUS + 2.0) / 2.0;
            tab_close.push(RectF::new(x + tab_w - m::TAB_PADDING - cs, content_cy - cs / 2.0, cs, cs));
        }
        let after_tabs = tabs.last().map_or(m::TAB_STRIP_LEADING, |r| r.x + r.w) + m::NEW_TAB_GAP;
        let nt = m::NEW_TAB_BUTTON_SIZE;
        let new_tab = RectF::new(after_tabs, tab_y + (m::TAB_HEIGHT - nt) / 2.0 - 3.0, nt, nt);

        let ty = m::TAB_STRIP_HEIGHT;
        let b = m::TOOLBAR_BUTTON_SIZE;
        let by = ty + (m::TOOLBAR_HEIGHT - b) / 2.0;
        let pitch = b + m::TOOLBAR_BUTTON_SPACING;
        let back = RectF::new(m::TOOLBAR_LEADING, by, b, b);
        let forward = RectF::new(back.x + pitch, by, b, b);
        let reload = RectF::new(forward.x + pitch, by, b, b);
        let menu = RectF::new(width - m::TOOLBAR_TRAILING - b, by, b, b);
        let profile = RectF::new(menu.x - pitch, by, b, b);
        // Chrome puts the downloads button before the profile button.
        let downloads = self.downloads.map(|_| RectF::new(profile.x - pitch, by, b, b));
        let before_buttons = downloads.unwrap_or(profile);
        // Extensions sit between the omnibox and those buttons (Chrome
        // leaves 14 px before them).
        let extensions = self.extensions_layout(before_buttons, by, b);
        let omnibox_end = extensions.as_ref().map_or(before_buttons.x - m::OMNIBOX_TRAILING_GAP, |e| e.start() - 14.0);
        let ox = m::OMNIBOX_X;
        let omnibox = RectF::new(ox, ty + (m::TOOLBAR_HEIGHT - m::OMNIBOX_HEIGHT) / 2.0, (omnibox_end - ox).max(40.0), m::OMNIBOX_HEIGHT);
        let bs = m::OMNIBOX_ICON_BUTTON_SIZE;
        let bookmark = RectF::new(omnibox.x + omnibox.w - 4.0 - bs, omnibox.y + (omnibox.h - bs) / 2.0, bs, bs);
        UiLayout {
            tab_search,
            tabs,
            tab_close,
            new_tab,
            back,
            forward,
            reload,
            omnibox,
            bookmark,
            profile,
            downloads,
            menu,
            extensions,
            top_height: Self::top_height(),
        }
    }

    /// Hit-tests a click at `(x, y)` in window coordinates.
    #[must_use]
    pub fn hit_test(&self, width: f32, x: f32, y: f32) -> Option<UiAction> {
        if let Some(p) = &self.prompt {
            return Some(p.hit(width, x, y));
        }
        if let Some(d) = &self.bookmark_all {
            return Some(d.hit(width, x, y));
        }
        if self.menu_open {
            return self.menu_hit_test(width, x, y);
        }
        if let Some(b) = &self.qr_bubble
            && let Some(a) = b.hit(self.layout(width).bookmark, x, y)
        {
            return Some(a);
        }
        if let Some(a) = self.extensions_hit(width, x, y) {
            return Some(a);
        }
        if let Some(b) = &self.bookmark_bubble
            && let Some(a) = b.hit(self.layout(width).bookmark, x, y)
        {
            return Some(a);
        }
        if let Some(a) = self.bookmark_bar.as_ref().and_then(|b| b.hit(width, x, y)) {
            return Some(a);
        }
        if let Some(a) = self.find_layout(width).and_then(|f| f.hit(x, y)) {
            return Some(a);
        }
        let l = self.layout(width);
        if let Some(i) = l.tab_close.iter().position(|r| r.contains(x, y)) {
            return Some(UiAction::CloseTab(i));
        }
        if let Some(i) = l.tabs.iter().position(|r| r.contains(x, y)) {
            return Some(UiAction::SelectTab(i));
        }
        [
            (l.tab_search, UiAction::TabSearch),
            (l.new_tab, UiAction::NewTab),
            (l.back, UiAction::Back),
            (l.forward, UiAction::Forward),
            (l.reload, UiAction::Reload),
            (l.bookmark, UiAction::Bookmark),
            (l.omnibox, UiAction::FocusOmnibox),
            (l.profile, UiAction::Profile),
            (l.menu, UiAction::Menu),
        ]
        .into_iter()
        .chain(l.downloads.map(|r| (r, UiAction::Downloads)))
        .find_map(|(r, a)| r.contains(x, y).then_some(a))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrominos_text::FontContext;

    #[test]
    fn menu_opens_under_its_button_and_hit_tests() {
        let mut ui = BrowserUi::default();
        assert_eq!(ui.hit_test(1000.0, 990.0, 300.0), None, "closed: the page area is not the menu's");
        ui.menu_open = true;
        let l = ui.layout(1000.0);
        let m = ui.menu_layout(&l);
        assert!(m.panel.x + m.panel.w <= l.menu.x + l.menu.w + 0.5 && m.panel.y > l.menu.y);
        for (r, c) in &m.targets {
            assert_eq!(ui.hit_test(1000.0, r.x + r.w / 2.0, r.y + r.h / 2.0), Some(UiAction::Command(*c)));
        }
        assert_eq!(ui.hit_test(1000.0, 10.0, 400.0), Some(UiAction::Menu), "a click outside closes it");
        assert_eq!(ui.hit_test(1000.0, m.panel.x + 2.0, m.panel.y + 2.0), None, "the panel's padding does nothing");
        let commands: Vec<_> = m.targets.iter().map(|(_, c)| *c).collect();
        for c in [MenuCommand::NewTab, MenuCommand::NewWindow, MenuCommand::Incognito, MenuCommand::ZoomIn, MenuCommand::ZoomOut, MenuCommand::FullScreen, MenuCommand::Settings] {
            assert!(commands.contains(&c), "{c:?}");
        }
        // Chrome's sizes: 322 wide, 32 px rows.
        assert_eq!(m.panel.w, 322.0);
        assert!(m.rows.iter().all(|(r, _, _)| r.h == 32.0));
        assert_eq!(m.headers.iter().map(|(t, _)| *t).collect::<Vec<_>>(), ["Your Chrominos", "Tools and actions"]);
    }

    #[test]
    fn submenus_open_on_hover_and_greyed_commands_do_nothing() {
        let mut ui = BrowserUi { menu_open: true, ..BrowserUi::default() };
        let more = UiAction::Command(MenuCommand::Open(Submenu::MoreTools));
        assert!(ui.set_hovered(Some(more)));
        assert_eq!(ui.submenu, Some(Submenu::MoreTools));
        let m = ui.menu_layout(&ui.layout(1000.0));
        let s = m.submenu.expect("open");
        assert!(s.panel.x + s.panel.w <= m.panel.x + 2.0, "no room on the right: it opens on the left");
        let (dev, _) = s.rows.iter().find(|(_, r)| r.command == MenuCommand::DevTools).expect("Developer tools is listed");
        let hit = ui.hit_test(1000.0, dev.x + 20.0, dev.y + 10.0);
        assert_eq!(hit, Some(UiAction::Command(MenuCommand::DevTools)));
        // Moving down the submenu keeps it open; a row of the menu closes it.
        assert!(!ui.set_hovered(hit) || ui.submenu == Some(Submenu::MoreTools));
        assert_eq!(ui.submenu, Some(Submenu::MoreTools));
        ui.set_hovered(Some(UiAction::Command(MenuCommand::History)));
        assert_eq!(ui.submenu, None);
        // Greyed out: the click is ignored and the menu stays open.
        assert_eq!(ui.menu_click(MenuCommand::Translate), None);
        assert!(ui.menu_open);
        // Clicking a › row opens its submenu; Esc closes it, then the menu.
        assert_eq!(ui.menu_click(MenuCommand::Open(Submenu::Help)), None);
        assert_eq!(ui.submenu, Some(Submenu::Help));
        ui.menu_escape();
        assert!(ui.menu_open && ui.submenu.is_none());
        ui.menu_escape();
        assert!(!ui.menu_open);
        ui.menu_open = true;
        assert_eq!(ui.menu_click(MenuCommand::CopyLink), Some(MenuCommand::CopyLink));
        assert!(!ui.menu_open);
    }

    #[test]
    fn layout_is_ordered_and_fits() {
        let ui = BrowserUi::default();
        let l = ui.layout(1024.0);
        assert!(l.tab_search.x + l.tab_search.w < l.tabs[0].x);
        assert!(l.back.x < l.forward.x && l.forward.x < l.reload.x && l.reload.x < l.omnibox.x);
        assert!(l.omnibox.x + l.omnibox.w < l.profile.x && l.profile.x < l.menu.x);
        assert!(l.menu.x + l.menu.w <= 1024.0);
        assert!(l.tabs[0].x + l.tabs[0].w < l.new_tab.x);
    }

    #[test]
    fn matches_chrome_measurements() {
        // Measured on Chrome 158 / macOS (scripts/compare-ui.sh, 1000 px window).
        let l = BrowserUi::default().layout(1000.0);
        assert_eq!(l.tabs[0].x, 126.0);
        assert_eq!(l.tabs[0].y, 6.0);
        assert_eq!(l.back.x + l.back.w / 2.0, 23.0);
        assert_eq!(l.reload.x + l.reload.w / 2.0, 95.0);
        assert_eq!(l.omnibox.x, 121.0);
        assert_eq!((l.omnibox.y, l.omnibox.h), (46.0, 34.0));
        assert_eq!(BrowserUi::top_height(), 86.0);
    }

    #[test]
    fn hit_testing() {
        let mut ui = BrowserUi::default();
        ui.tabs.push(TabModel { title: "Two".into(), url: String::new(), loading: false, favicon: None });
        let l = ui.layout(1024.0);
        let c = |r: RectF| (r.x + r.w / 2.0, r.y + r.h / 2.0);
        for (r, a) in [
            (l.back, UiAction::Back),
            (l.omnibox, UiAction::FocusOmnibox),
            (l.bookmark, UiAction::Bookmark),
            (l.tab_close[1], UiAction::CloseTab(1)),
            (l.menu, UiAction::Menu),
            (l.tab_search, UiAction::TabSearch),
        ] {
            let (x, y) = c(r);
            assert_eq!(ui.hit_test(1024.0, x, y), Some(a));
        }
        let (x, y) = (l.tabs[1].x + 20.0, l.tabs[1].y + 10.0);
        assert_eq!(ui.hit_test(1024.0, x, y), Some(UiAction::SelectTab(1)));
        assert_eq!(ui.hit_test(1024.0, 500.0, 500.0), None);
    }

    #[test]
    fn omnibox_editing() {
        let mut o = Omnibox { text: "old".into(), focused: true, select_all: true };
        o.insert("n");
        o.insert("ew");
        assert_eq!(o.text, "new");
        o.backspace();
        assert_eq!(o.text, "ne");
    }

    #[test]
    fn paints_something() {
        let ui = BrowserUi::default();
        let dl = ui.paint(800.0, FontContext::global());
        assert!(dl.len() > 10);
    }
}
