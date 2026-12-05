//! Layout constants for the browser chrome, in DIPs.
//!
//! Modelled on Chromium's ChromeRefresh2023 values
//! (`chrome/browser/ui/layout_constants.cc`, `tabs/tab_style.cc`) and
//! calibrated against Chrome 158 / macOS window captures with
//! `scripts/compare-ui.sh`. Tune these, not the painting code.

/// Height of the tab strip (window top to toolbar top).
pub const TAB_STRIP_HEIGHT: f32 = 40.0;
/// Height of a tab (its bottom merges with the toolbar).
pub const TAB_HEIGHT: f32 = 34.0;
/// Left edge of the tab-search button (after the macOS traffic lights).
pub const TAB_SEARCH_X: f32 = 92.0;
/// Tab-search button size.
pub const TAB_SEARCH_SIZE: f32 = 28.0;
/// Left edge of the first tab.
pub const TAB_STRIP_LEADING: f32 = 126.0;
/// Gap between tabs.
pub const TAB_SPACING: f32 = 2.0;
/// Narrowest tab.
pub const TAB_MIN_WIDTH: f32 = 60.0;
/// Widest tab.
pub const TAB_MAX_WIDTH: f32 = 232.0;
/// Horizontal content padding inside a tab.
pub const TAB_PADDING: f32 = 8.0;
/// Corner radius of the active tab's top corners.
pub const TAB_CORNER_RADIUS: f32 = 10.0;
/// Radius of the concave "feet" joining the active tab to the toolbar.
pub const TAB_FOOT_RADIUS: f32 = 8.0;
/// Tab close button size.
pub const TAB_CLOSE_SIZE: f32 = 16.0;
/// Gap between the last tab and the new-tab button.
pub const NEW_TAB_GAP: f32 = 6.0;
/// New-tab button size.
pub const NEW_TAB_BUTTON_SIZE: f32 = 28.0;

/// Height of the toolbar.
pub const TOOLBAR_HEIGHT: f32 = 46.0;
/// Toolbar button size.
pub const TOOLBAR_BUTTON_SIZE: f32 = 34.0;
/// Gap between toolbar buttons.
pub const TOOLBAR_BUTTON_SPACING: f32 = 2.0;
/// Left inset of the first toolbar button.
pub const TOOLBAR_LEADING: f32 = 6.0;
/// Right inset after the last toolbar button.
pub const TOOLBAR_TRAILING: f32 = 6.0;
/// Left edge of the omnibox.
pub const OMNIBOX_X: f32 = 121.0;
/// Gap between the omnibox and the next toolbar button.
pub const OMNIBOX_TRAILING_GAP: f32 = 8.0;
/// Omnibox height.
pub const OMNIBOX_HEIGHT: f32 = 34.0;
/// Size of icon buttons inside the omnibox (bookmark star).
pub const OMNIBOX_ICON_BUTTON_SIZE: f32 = 26.0;
/// Height of the security / scheme chip at the start of the omnibox.
pub const OMNIBOX_CHIP_HEIGHT: f32 = 24.0;
/// Left inset of the chip inside the omnibox.
pub const OMNIBOX_CHIP_INSET: f32 = 4.0;
/// Gap between the chip and the URL text.
pub const OMNIBOX_CHIP_GAP: f32 = 9.0;

/// UI font size (tab titles).
pub const UI_FONT_SIZE: f32 = 12.0;
/// Omnibox font size.
pub const OMNIBOX_FONT_SIZE: f32 = 14.0;
/// Chip label font size.
pub const CHIP_FONT_SIZE: f32 = 13.0;
