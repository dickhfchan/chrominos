//! Painting the browser chrome into a [`DisplayList`]
//! (≈ `TabStrip::OnPaint`, `ToolbarView`, `LocationBarView` painting).

use crate::icons;
use crate::metrics as m;
use crate::theme::{self, Theme};
use crate::url_display::display_url;
use crate::{BrowserUi, UiAction, UiLayout};
use chrominos_gfx::{Color, DisplayItem, DisplayList, PositionedGlyph, RectF};
use chrominos_text::{FamilyName, Font, FontContext};

impl BrowserUi {
    /// Paints the chrome for a window `width` px wide.
    #[must_use]
    pub fn paint(&self, width: f32, fonts: &FontContext) -> DisplayList {
        let l = self.layout(width);
        let t = theme::LIGHT;
        let mut dl = DisplayList::default();
        dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, width, m::TAB_STRIP_HEIGHT), color: t.frame });
        dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, m::TAB_STRIP_HEIGHT, width, m::TOOLBAR_HEIGHT), color: t.toolbar });
        if self.bookmark_bar.is_none() {
            dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, Self::top_height() - 1.0, width, 1.0), color: t.toolbar_separator });
        }
        self.paint_bookmark_bar(&mut dl, width, &t, fonts);
        self.paint_tab_strip(&mut dl, &l, &t, fonts);
        self.paint_toolbar(&mut dl, &l, &t);
        if let Some(e) = &l.extensions {
            self.paint_extensions(&mut dl, e, &t, fonts);
        }
        self.paint_omnibox(&mut dl, &l, &t, fonts);
        if let Some(pane) = &self.devtools {
            // Chrome's docked DevTools: a 1 px divider, then the front-end.
            let r = pane.rect(width, self.content_top());
            dl.push(DisplayItem::FillRect { rect: RectF::new(r.x, r.y, 1.0, r.h), color: t.toolbar_separator });
            let c = pane.content(width, self.content_top());
            dl.push(DisplayItem::FillRect { rect: c, color: Color::WHITE });
            if let Some((frame, fw, fh)) = &pane.frame {
                let (fw, fh) = (*fw, *fh);
                dl.push(DisplayItem::PushClip(c));
                dl.push(DisplayItem::Image { rect: RectF::new(c.x, c.y, fw, fh), bitmap: std::sync::Arc::clone(frame) });
                dl.push(DisplayItem::PopClip);
            }
        }
        self.paint_find(&mut dl, width, &t, fonts);
        self.paint_bookmark_bar_menu(&mut dl, width, &t, fonts);
        self.paint_bookmark_bubble(&mut dl, l.bookmark, &t, fonts);
        self.paint_qr_bubble(&mut dl, l.bookmark, &t, fonts);
        self.paint_extension_popup(&mut dl, width);
        self.paint_extensions_menu(&mut dl, width, &t, fonts);
        if self.menu_open {
            self.paint_menu(&mut dl, &l, &t, fonts);
        }
        // Modal: over everything (the window clips the scrim).
        self.paint_bookmark_all(&mut dl, width, 16384.0, &t, fonts);
        self.paint_prompt(&mut dl, width, 16384.0, &t, fonts);
        dl
    }

    pub(crate) fn hover_circle(&self, dl: &mut DisplayList, action: UiAction, r: RectF, t: &Theme) {
        if self.hovered == Some(action) {
            dl.push(DisplayItem::FillCircle { cx: r.x + r.w / 2.0, cy: r.y + r.h / 2.0, r: r.w / 2.0, color: t.button_hover });
        }
    }

    fn paint_tab_strip(&self, dl: &mut DisplayList, l: &UiLayout, t: &Theme, fonts: &FontContext) {
        let title_font = ui_font(fonts, m::UI_FONT_SIZE);
        for (i, (tab, r)) in self.tabs.iter().zip(&l.tabs).enumerate() {
            if i == self.active {
                paint_active_tab_shape(dl, *r, t);
            } else if self.hovered == Some(UiAction::SelectTab(i)) {
                dl.push(DisplayItem::FillRoundedRect {
                    rect: RectF::new(r.x, r.y + 2.0, r.w, r.h - 6.0),
                    radius: m::TAB_CORNER_RADIUS,
                    color: t.tab_hover,
                });
            } else if i + 1 != self.active && i + 1 < self.tabs.len() {
                dl.push(DisplayItem::FillRect {
                    rect: RectF::new(r.x + r.w + m::TAB_SPACING / 2.0 - 0.5, r.y + 9.0, 1.0, r.h - 18.0),
                    color: t.tab_separator,
                });
            }
            // Contents are centred above the part of the tab that merges into the toolbar.
            let cy = r.y + (r.h - m::TAB_FOOT_RADIUS + 2.0) / 2.0;
            let icon = RectF::new(r.x + m::TAB_PADDING, cy - 8.0, 16.0, 16.0);
            if tab.loading {
                icons::spinner(dl, icon, t.accent);
            } else if let Some(bitmap) = &tab.favicon {
                dl.push(DisplayItem::Image { rect: icon, bitmap: std::sync::Arc::clone(bitmap) });
            } else {
                icons::globe(dl, icon, t.icon);
            }
            let title = if tab.title.is_empty() { &tab.url } else { &tab.title };
            let close = l.tab_close[i];
            let text_x = icon.x + icon.w + 8.0;
            push_text(dl, fonts, title_font, title, text_x, cy, close.x - text_x - 4.0, t.text);
            self.hover_circle(dl, UiAction::CloseTab(i), close, t);
            icons::cross(dl, close, 4.0, t.icon);
        }
        // Painted after the tabs so the active tab's foot never overlaps it.
        // Tab search: a tonal rounded square with a chevron.
        let ts = l.tab_search;
        dl.push(DisplayItem::FillRoundedRect { rect: ts, radius: 8.0, color: t.frame_button });
        icons::chevron_down(dl, ts, t.frame_button_icon);

        self.hover_circle(dl, UiAction::NewTab, l.new_tab, t);
        icons::plus(dl, l.new_tab, t.icon);
    }

    fn paint_toolbar(&self, dl: &mut DisplayList, l: &UiLayout, t: &Theme) {
        if let (Some(r), Some(progress)) = (l.downloads, self.downloads) {
            self.hover_circle(dl, UiAction::Downloads, r, t);
            icons::download_progress(dl, r, t.icon, t.toolbar_separator, t.accent, progress);
        }
        for (r, action, enabled) in [
            (l.back, UiAction::Back, self.can_go_back),
            (l.forward, UiAction::Forward, self.can_go_forward),
            (l.reload, UiAction::Reload, true),
            (l.profile, UiAction::Profile, true),
            (l.menu, UiAction::Menu, true),
        ] {
            if enabled {
                self.hover_circle(dl, action, r, t);
            }
            let c = if enabled { t.icon } else { t.icon_disabled };
            match action {
                UiAction::Back => icons::arrow(dl, r, -1.0, c),
                UiAction::Forward => icons::arrow(dl, r, 1.0, c),
                UiAction::Reload => icons::reload(dl, r, c),
                UiAction::Profile => icons::avatar(dl, r, c),
                _ => icons::kebab(dl, r, c),
            }
        }
    }

    fn paint_omnibox(&self, dl: &mut DisplayList, l: &UiLayout, t: &Theme, fonts: &FontContext) {
        let o = l.omnibox;
        let focused = self.omnibox.focused;
        dl.push(DisplayItem::FillRoundedRect { rect: o, radius: o.h / 2.0, color: if focused { t.toolbar } else { t.omnibox } });
        if focused {
            dl.push(DisplayItem::StrokeRoundedRect { rect: o, radius: o.h / 2.0, width: 2.0, color: t.accent });
        }
        let cy = o.y + o.h / 2.0;
        let url_font = ui_font(fonts, m::OMNIBOX_FONT_SIZE);
        let text_end = l.bookmark.x - 4.0;

        if focused {
            let text = &self.omnibox.text;
            let tx = o.x + 16.0;
            if self.omnibox.select_all && !text.is_empty() {
                let w = fonts.shape(text, url_font).width.min(text_end - tx);
                dl.push(DisplayItem::FillRect { rect: RectF::new(tx - 1.0, cy - 9.0, w + 2.0, 18.0), color: t.selection });
            }
            let end_x = push_text(dl, fonts, url_font, text, tx, cy, text_end - tx, t.text);
            if !self.omnibox.select_all {
                dl.push(DisplayItem::FillRect { rect: RectF::new(end_x + 1.0, cy - 8.0, 1.0, 16.0), color: t.text });
            }
            return;
        }

        // Unfocused: [chip | page-info icon] URL … ☆
        let shown = display_url(&self.omnibox.text);
        let icon_box = |x: f32| RectF::new(x, cy - 8.0, 16.0, 16.0);
        let tx = if let Some(label) = shown.chip {
            let chip_font = ui_font(fonts, m::CHIP_FONT_SIZE);
            let label_w = fonts.shape(label, chip_font).width;
            let h = m::OMNIBOX_CHIP_HEIGHT;
            let chip = RectF::new(o.x + m::OMNIBOX_CHIP_INSET, cy - h / 2.0, 25.0 + label_w + 7.0, h);
            dl.push(DisplayItem::FillRoundedRect { rect: chip, radius: h / 2.0, color: t.chip });
            icons::info(dl, icon_box(chip.x + 5.0), t.text);
            push_text(dl, fonts, chip_font, label, chip.x + 25.0, cy, label_w + 1.0, t.text);
            chip.x + chip.w + m::OMNIBOX_CHIP_GAP
        } else if !shown.text.is_empty() {
            icons::tune(dl, icon_box(o.x + 10.0), t.icon);
            o.x + 36.0
        } else {
            o.x + 16.0
        };
        push_text(dl, fonts, url_font, &shown.text, tx, cy, text_end - tx, t.text);
        if !shown.text.is_empty() {
            self.hover_circle(dl, UiAction::Bookmark, l.bookmark, t);
            if self.bookmarked {
                icons::star_filled(dl, l.bookmark, t.accent);
            } else {
                icons::star(dl, l.bookmark, t.icon);
            }
        }
    }
}

/// The active tab: rounded top corners, merged into the toolbar, with
/// concave "feet" at both bottom corners as in ChromeRefresh2023.
fn paint_active_tab_shape(dl: &mut DisplayList, r: RectF, t: &Theme) {
    let bottom = m::TAB_STRIP_HEIGHT;
    let fr = m::TAB_FOOT_RADIUS;
    dl.push(DisplayItem::FillRoundedRect {
        rect: RectF::new(r.x, r.y, r.w, bottom - r.y + m::TAB_CORNER_RADIUS),
        radius: m::TAB_CORNER_RADIUS,
        color: t.toolbar,
    });
    for (sx, cx) in [(r.x - fr, r.x - fr), (r.x + r.w, r.x + r.w + fr)] {
        dl.push(DisplayItem::FillRect { rect: RectF::new(sx, bottom - fr, fr, fr), color: t.toolbar });
        dl.push(DisplayItem::FillCircle { cx, cy: bottom - fr, r: fr, color: t.frame });
    }
}

pub(crate) fn ui_font(fonts: &FontContext, size: f32) -> Font {
    ui_font_weight(fonts, size, 400)
}

pub(crate) fn ui_font_weight(fonts: &FontContext, size: f32, weight: u16) -> Font {
    Font { face: fonts.select(&[FamilyName::SystemUi, FamilyName::SansSerif], weight, false), size }
}

/// Shapes and appends single-line text vertically centred on `cy`, elided
/// to `max_w` with an ellipsis. Returns the pen x after the text.
#[allow(clippy::too_many_arguments)]
pub(crate) fn push_text(
    dl: &mut DisplayList,
    fonts: &FontContext,
    font: Font,
    text: &str,
    x: f32,
    cy: f32,
    max_w: f32,
    color: Color,
) -> f32 {
    if text.is_empty() || max_w <= 0.0 {
        return x;
    }
    let metrics = fonts.metrics(font);
    let baseline = (cy + (metrics.ascent - metrics.descent) / 2.0).round();
    let mut run = fonts.shape(text, font);
    if run.width > max_w {
        let mut chars: Vec<char> = text.chars().collect();
        while !chars.is_empty() {
            chars.pop();
            // Chrome's eliding drops the spaces before the ellipsis.
            let candidate: String = chars.iter().collect::<String>().trim_end().to_owned() + "…";
            run = fonts.shape(&candidate, font);
            if run.width <= max_w {
                break;
            }
        }
    }
    let glyphs =
        run.glyphs.iter().map(|g| PositionedGlyph { face: g.face, glyph_id: g.glyph_id, x: x + g.x, y: baseline - g.y_offset }).collect();
    dl.push(DisplayItem::Glyphs { glyphs, size: font.size, color });
    x + run.width
}
