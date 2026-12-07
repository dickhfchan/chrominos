//! The native look of form controls, matching Chrome's light-scheme
//! controls on macOS (Blink's `ThemePainterDefault` / `NativeThemeBase`
//! with the 2020 form-controls refresh).
//!
//! Geometry and colours were measured from Chrome screenshots of
//! `tests/pages/080-form-controls.html`:
//!
//! * text fields, textareas and selects: a 1 px `#767676` frame on the
//!   border-box edge with its four corner pixels left out, over the
//!   background colour;
//! * buttons: the same frame with 2.5 px anti-aliased corners over the
//!   background colour;
//! * checkboxes and radio buttons: 13 px shapes with a 1 px frame, filled
//!   with the accent colour `#0075ff` (and a white tick or a dot) when
//!   checked;
//! * a select's arrow: a 1.5 px chevron 7 px from the right edge;
//! * a textarea's resize grip: two 1 px `#666666` diagonals.

use crate::color;
use chrominos_gfx::{Color, DisplayItem, DisplayList, RRect, RectF};
use chrominos_layout::{BoxFragment, ControlKind, FormControl};

const FRAME: Color = Color::rgb(0x76, 0x76, 0x76);
const FRAME_DISABLED: Color = Color { r: 0x76, g: 0x76, b: 0x76, a: 79 };
const ACCENT: Color = Color::rgb(0x00, 0x75, 0xff);
const ACCENT_DISABLED: Color = Color { r: 0x00, g: 0x75, b: 0xff, a: 77 };
const GRIP: Color = Color::rgb(0x66, 0x66, 0x66);
/// Background of a disabled text field (Chrome blends `#efefef` at
/// about 45 % over the page).
const FIELD_DISABLED: Color = Color { r: 0xef, g: 0xef, b: 0xef, a: 115 };

/// Paints a control's native frame and background (used instead of its CSS
/// background and borders when [`FormControl::native`]).
pub(crate) fn paint_native(dl: &mut DisplayList, f: &BoxFragment, c: &FormControl) {
    let r = border_rect(f);
    let frame = if c.disabled { FRAME_DISABLED } else { FRAME };
    match c.kind {
        ControlKind::TextField { .. } | ControlKind::TextArea { .. } | ControlKind::Select { .. } => {
            let bg = if c.disabled && matches!(c.kind, ControlKind::TextField { .. } | ControlKind::TextArea { .. }) {
                FIELD_DISABLED
            } else {
                color(f.style.background_color)
            };
            field_frame(dl, r, bg, frame);
        }
        ControlKind::Button => {
            let outer = RRect::new(r, [(2.5, 2.5); 4]);
            dl.push(DisplayItem::FillRRect { rrect: outer, color: color(f.style.background_color) });
            dl.push(DisplayItem::FillRing { outer, inner: outer.inset([1.0; 4]), color: frame, wedge: None });
        }
        ControlKind::Checkbox => checkbox(dl, r, c),
        ControlKind::Radio => radio(dl, r, c),
    }
}

/// Paints what a control draws over its background whether styled or
/// not: a select's arrow and a textarea's resize grip.
pub(crate) fn paint_decorations(dl: &mut DisplayList, f: &BoxFragment, c: &FormControl) {
    let r = border_rect(f);
    match c.kind {
        ControlKind::Select { .. } if c.arrow => {
            let (right, cy) = (r.x + r.w - f.style.border_width[1] + 1.0, r.y + r.h / 2.0);
            dl.push(DisplayItem::StrokePolyline {
                points: vec![(right - 10.7, cy - 2.7), (right - 7.0, cy + 1.1), (right - 3.3, cy - 2.7)],
                width: 2.0,
                color: color(f.style.color),
            });
        }
        // The grip shows when the textarea can be resized (`resize` is
        // not `none`, and only scroll containers can be).
        ControlKind::TextArea { .. } if f.style.resizable && f.style.is_scroll_container() => grip(dl, r),
        _ => {}
    }
}

fn border_rect(f: &BoxFragment) -> RectF {
    let bb = f.border_box;
    RectF::new(bb.x, bb.y, bb.width, bb.height).snapped()
}

/// A field's frame: background inside a 1 px frame without its corner
/// pixels.
fn field_frame(dl: &mut DisplayList, r: RectF, bg: Color, frame: Color) {
    if r.w < 2.0 || r.h < 2.0 {
        return;
    }
    if bg.a > 0 {
        dl.push(DisplayItem::FillRect { rect: RectF::new(r.x + 1.0, r.y + 1.0, r.w - 2.0, r.h - 2.0), color: bg });
    }
    for side in [
        RectF::new(r.x + 1.0, r.y, r.w - 2.0, 1.0),
        RectF::new(r.x + 1.0, r.y + r.h - 1.0, r.w - 2.0, 1.0),
        RectF::new(r.x, r.y + 1.0, 1.0, r.h - 2.0),
        RectF::new(r.x + r.w - 1.0, r.y + 1.0, 1.0, r.h - 2.0),
    ] {
        dl.push(DisplayItem::FillRect { rect: side, color: frame });
    }
}

/// Chromium's `NativeThemeBase::PaintCheckbox`: a rounded square, and when
/// checked an accent fill with a tick through (0.2, 0.5), (0.4, 0.7),
/// (0.9, 0.2) of the box, stroked at 0.16 of its height.
fn checkbox(dl: &mut DisplayList, r: RectF, c: &FormControl) {
    let outer = RRect::new(r, [(2.5, 2.5); 4]);
    if c.checked {
        dl.push(DisplayItem::FillRRect { rrect: outer, color: if c.disabled { ACCENT_DISABLED } else { ACCENT } });
        let p = |fx: f32, fy: f32| (r.x + r.w * fx, r.y + r.h * fy);
        dl.push(DisplayItem::StrokePolyline {
            points: vec![p(0.2, 0.5), p(0.4, 0.7), p(0.9, 0.2)],
            width: r.h * 0.16,
            color: Color::WHITE,
        });
    } else {
        dl.push(DisplayItem::FillRRect { rrect: outer.inset([0.2; 4]), color: Color::WHITE });
        let frame = if c.disabled { FRAME_DISABLED } else { FRAME };
        dl.push(DisplayItem::FillRing { outer, inner: outer.inset([1.0; 4]), color: frame, wedge: None });
    }
}

/// Chromium's `NativeThemeBase::PaintRadio`: a 1 px circle, in the accent
/// colour with a dot inset by 0.2 of the box when checked.
fn radio(dl: &mut DisplayList, r: RectF, c: &FormControl) {
    let half = r.w.min(r.h) / 2.0;
    let outer = RRect::new(r, [(half, half); 4]);
    let accent = if c.disabled { ACCENT_DISABLED } else { ACCENT };
    let frame = if c.checked {
        accent
    } else if c.disabled {
        FRAME_DISABLED
    } else {
        FRAME
    };
    dl.push(DisplayItem::FillRRect { rrect: outer.inset([0.2; 4]), color: Color::WHITE });
    dl.push(DisplayItem::FillRing { outer, inner: outer.inset([1.0; 4]), color: frame, wedge: None });
    if c.checked {
        let inset = 0.5 + (r.w - 1.0) * 0.2;
        let dot = RectF::new(r.x + inset, r.y + inset, r.w - 2.0 * inset, r.h - 2.0 * inset);
        let rad = dot.w.min(dot.h) / 2.0;
        dl.push(DisplayItem::FillRRect { rrect: RRect::new(dot, [(rad, rad); 4]), color: accent });
    }
}

/// The resize grip in a textarea's bottom-right corner: two 1 px
/// diagonals, 7 and 3 px long, 3 px inside the frame.
fn grip(dl: &mut DisplayList, r: RectF) {
    let (right, bottom) = (r.x + r.w, r.y + r.h);
    for (start, len) in [(10.0, 7), (6.0, 3)] {
        for i in 0..len {
            let i = i as f32;
            dl.push(DisplayItem::FillRect { rect: RectF::new(right - start + i, bottom - 4.0 - i, 1.0, 1.0), color: GRIP });
        }
    }
}
