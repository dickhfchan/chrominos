//! Colour themes for the browser chrome (≈ Chromium's colour mixers,
//! `chrome/browser/ui/color/`).

use chrominos_gfx::Color;

/// Colours used by the chrome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    /// Window frame / tab strip background.
    pub frame: Color,
    /// Toolbar and active tab background.
    pub toolbar: Color,
    /// Line between toolbar and content.
    pub toolbar_separator: Color,
    /// Hovered inactive tab.
    pub tab_hover: Color,
    /// Separator between inactive tabs.
    pub tab_separator: Color,
    /// Omnibox background (unfocused).
    pub omnibox: Color,
    /// Primary text.
    pub text: Color,
    /// Icons.
    pub icon: Color,
    /// Subtle icons (default favicon).
    pub icon_subtle: Color,
    /// Disabled icons.
    pub icon_disabled: Color,
    /// Hover ink behind buttons.
    pub button_hover: Color,
    /// Focus ring, loading indicator.
    pub accent: Color,
    /// Text selection.
    pub selection: Color,
    /// Background of tonal buttons in the frame (tab search).
    pub frame_button: Color,
    /// Icon colour on frame buttons.
    pub frame_button_icon: Color,
    /// Background of the scheme chip in the omnibox.
    pub chip: Color,
    /// Secondary text (URL scheme parts).
    pub text_secondary: Color,
}

/// The default light theme, sampled from Chrome 158 / macOS with a fresh
/// profile (its frame is tinted by the system accent colour).
pub const LIGHT: Theme = Theme {
    frame: Color::rgb(0xD6, 0xE2, 0xFB),
    toolbar: Color::rgb(0xFF, 0xFF, 0xFF),
    toolbar_separator: Color::rgb(0xE1, 0xE3, 0xE1),
    tab_hover: Color::rgb(0xE6, 0xEE, 0xFC),
    tab_separator: Color::rgb(0xA8, 0xAB, 0xAF),
    omnibox: Color::rgb(0xEE, 0xF2, 0xF9),
    text: Color::rgb(0x1F, 0x1F, 0x1F),
    icon: Color::rgb(0x47, 0x47, 0x47),
    icon_subtle: Color::rgb(0x8E, 0x91, 0x8F),
    icon_disabled: Color::rgb(0xC4, 0xC7, 0xC5),
    button_hover: Color::rgba(0x1F, 0x1F, 0x1F, 0x14),
    accent: Color::rgb(0x0B, 0x57, 0xD0),
    selection: Color::rgb(0xC2, 0xE7, 0xFF),
    frame_button: Color::rgb(0xED, 0xF3, 0xFD),
    frame_button_icon: Color::rgb(0x0B, 0x1D, 0x46),
    chip: Color::rgb(0xFF, 0xFF, 0xFF),
    text_secondary: Color::rgb(0x5F, 0x63, 0x68),
};
