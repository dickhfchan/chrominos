//! Form controls (HTML §4.10): `<input>`, `<button>`, `<select>` and
//! `<textarea>`.
//!
//! Like Blink, each control is an ordinary box whose content is generated
//! here rather than taken from the DOM: a text field gets an anonymous
//! *inner editor* block holding its value (or placeholder), a button input
//! its label, a select its selected option's label. Checkboxes and radio
//! buttons are 13 × 13 px replaced boxes. An empty inner editor holds a
//! line break, as Blink's does, so it still has one line of height and a
//! baseline.
//!
//! Sizing follows Blink's `LayoutTextControl` family (see
//! [`intrinsic_width`]); painting of the native look lives in
//! `chrominos-paint`, which also decides from [`FormControl::native`]
//! whether an author-styled control is painted with plain CSS instead.

use crate::box_tree::{LayoutBox, LayoutBoxKind};
use crate::{LayoutContext, block};
use chrominos_css::properties::{Display, FontFamily, WhiteSpace};
use chrominos_dom::{Document, ElementData, NodeData, NodeId};
use chrominos_style::{Appearance, ComputedStyle, LengthPercentage, Overflow, StyleMap};
use chrominos_text::Font;
use std::sync::Arc;

/// What kind of control a box is.
#[derive(Clone, Debug, PartialEq)]
pub enum ControlKind {
    /// A single-line text field (`text`, `search`, `password`, …), with
    /// its `size` attribute (default 20).
    TextField {
        /// Visible width in average characters.
        size: u32,
    },
    /// A multi-line `<textarea>`.
    TextArea {
        /// The `cols` attribute (default 20).
        cols: u32,
        /// The `rows` attribute (default 2).
        rows: u32,
    },
    /// `<button>` or a `submit` / `reset` / `button` input.
    Button,
    /// A checkbox.
    Checkbox,
    /// A radio button.
    Radio,
    /// A drop-down `<select>`, with every option's label (its width is
    /// that of the widest).
    Select {
        /// Option labels in tree order.
        labels: Vec<String>,
    },
}

/// A form control's state, carried from the box tree to its fragment.
#[derive(Clone, Debug, PartialEq)]
pub struct FormControl {
    /// The control type.
    pub kind: ControlKind,
    /// Whether it paints its native look: `appearance` is not `none` and,
    /// except for checkboxes and radio buttons, the author set neither a
    /// background nor a border (Blink's `LayoutTheme::IsControlStyled`).
    pub native: bool,
    /// Whether a select draws its drop-down arrow (`appearance` is not
    /// `none`, styled or not).
    pub arrow: bool,
    /// `:checked`.
    pub checked: bool,
    /// `:disabled`.
    pub disabled: bool,
}

impl FormControl {
    /// Whether the control's content is centred vertically in a box taller
    /// than it (Chrome centres text fields, buttons and selects).
    #[must_use]
    pub fn centers_content(&self) -> bool {
        matches!(self.kind, ControlKind::TextField { .. } | ControlKind::Button | ControlKind::Select { .. })
    }
}

/// Chrome's default extra width of a `<textarea>` for its vertical
/// scrollbar (measured: 16 px whenever `overflow-y` is not `hidden`).
const TEXTAREA_SCROLLBAR_WIDTH: f32 = 16.0;

/// Size of a checkbox or radio button with its native look.
const CHECKBOX_SIZE: f32 = 13.0;

/// Builds the box of a form control element, or `None` if `el` is not one
/// (or is `<button>`, which keeps its DOM children: see [`button`]).
pub(crate) fn build(doc: &Document, styles: &StyleMap, node: NodeId, el: &ElementData, style: &Arc<ComputedStyle>) -> Option<LayoutBox> {
    let disabled = is_disabled(doc, node, el);
    let auto = style.appearance == Appearance::Auto;
    let unstyled = auto && !style.author_background && !style.author_border;
    let control =
        |kind: ControlKind, native: bool| FormControl { kind, native, arrow: auto, checked: el.attr("checked").is_some(), disabled };
    let outer = |control: FormControl, children: Vec<LayoutBox>, replaced: Option<(f32, f32)>| LayoutBox {
        kind: outer_kind(style),
        style: Arc::clone(style),
        node: Some(node),
        children,
        marker: None,
        replaced,
        control: Some(Arc::new(control)),
        colspan: 1,
        rowspan: 1,
    };
    match el.local_name.as_str() {
        "input" => {
            let ty = el.attr("type").unwrap_or("text").trim().to_ascii_lowercase();
            match ty.as_str() {
                "checkbox" | "radio" => {
                    let kind = if ty == "checkbox" { ControlKind::Checkbox } else { ControlKind::Radio };
                    let size = if auto { CHECKBOX_SIZE } else { 0.0 };
                    Some(outer(control(kind, auto), Vec::new(), Some((size, size))))
                }
                "submit" | "reset" | "button" => {
                    let label = el.attr("value").map(str::to_owned).unwrap_or_else(|| match ty.as_str() {
                        "submit" => "Submit".to_owned(),
                        "reset" => "Reset".to_owned(),
                        _ => String::new(),
                    });
                    let inner = inner_editor(style, label, None, WhiteSpace::Pre);
                    Some(outer(control(ControlKind::Button, unstyled), vec![inner], None))
                }
                _ => {
                    let size = el.attr("size").and_then(|s| s.trim().parse::<u32>().ok()).filter(|&n| n > 0).unwrap_or(20);
                    let value = el.attr("value").unwrap_or_default();
                    let (text, ph) = if value.is_empty() {
                        (el.attr("placeholder").unwrap_or_default().to_owned(), styles.placeholder(node))
                    } else if ty == "password" {
                        ("\u{2022}".repeat(value.chars().count()), None)
                    } else {
                        (value.replace(['\n', '\r'], ""), None)
                    };
                    let inner = inner_editor(style, text, ph, WhiteSpace::Pre);
                    Some(outer(control(ControlKind::TextField { size }, unstyled), vec![inner], None))
                }
            }
        }
        "textarea" => {
            let attr =
                |name: &str, default: u32| el.attr(name).and_then(|s| s.trim().parse::<u32>().ok()).filter(|&n| n > 0).unwrap_or(default);
            let value: String = doc
                .children(node)
                .filter_map(|c| match &doc.node(c).data {
                    NodeData::Text(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect();
            let (text, ph) = if value.is_empty() {
                (el.attr("placeholder").unwrap_or_default().to_owned(), styles.placeholder(node))
            } else {
                (value, None)
            };
            // The inner editor keeps the textarea's own `white-space`.
            let inner = inner_editor(style, text, ph, style.white_space);
            let kind = ControlKind::TextArea { cols: attr("cols", 20), rows: attr("rows", 2) };
            Some(outer(control(kind, unstyled), vec![inner], None))
        }
        "select" => {
            let labels = option_labels(doc, node);
            let selected = selected_label(doc, node, &labels);
            let mut inner = inner_editor(style, selected, None, WhiteSpace::Pre);
            if auto {
                // Blink's menu-list inner padding: 4px before the text, and
                // room for the arrow after it (4px more in the default theme
                // than on macOS, measured against Chrome on Linux); 1px above
                // and below.
                let arrow = if cfg!(target_os = "macos") { 12.0 } else { 16.0 };
                let s = Arc::make_mut(&mut inner.style);
                s.padding = [LengthPercentage::Px(1.0), LengthPercentage::Px(arrow), LengthPercentage::Px(1.0), LengthPercentage::Px(4.0)];
            }
            let mut b = outer(control(ControlKind::Select { labels }, unstyled), vec![inner], None);
            let s = Arc::make_mut(&mut b.style);
            s.overflow_x = Overflow::Clip;
            s.overflow_y = Overflow::Clip;
            Some(b)
        }
        _ => None,
    }
}

/// Marks a `<button>` element's box as a button control (its content comes
/// from the DOM like any element's).
pub(crate) fn button(doc: &Document, node: NodeId, el: &ElementData, b: &mut LayoutBox) {
    let s = &b.style;
    let auto = s.appearance == Appearance::Auto;
    b.control = Some(Arc::new(FormControl {
        kind: ControlKind::Button,
        native: auto && !s.author_background && !s.author_border,
        arrow: false,
        checked: false,
        disabled: is_disabled(doc, node, el),
    }));
    // Buttons are atomic: an inline button is laid out like inline-block.
    if b.kind == LayoutBoxKind::Inline {
        b.kind = LayoutBoxKind::AtomicInline;
    }
}

/// Controls are atomic inline-level boxes, or block-level when blockified.
fn outer_kind(style: &ComputedStyle) -> LayoutBoxKind {
    match style.display {
        Display::Inline
        | Display::InlineBlock
        | Display::InlineFlex
        | Display::WebkitInlineBox
        | Display::InlineGrid
        | Display::InlineTable
        | Display::TableCell
        | Display::Contents => LayoutBoxKind::AtomicInline,
        _ => LayoutBoxKind::Block,
    }
}

/// The anonymous block holding a control's text (or a line break when
/// there is no text), styled by `text_style` if given, with the given
/// `white-space` (`pre` for single-line controls).
fn inner_editor(style: &Arc<ComputedStyle>, text: String, text_style: Option<&Arc<ComputedStyle>>, white_space: WhiteSpace) -> LayoutBox {
    let inner_style = Arc::new({
        let mut s = style.inherit();
        s.display = Display::Block;
        s.white_space = white_space;
        s
    });
    let text_style = text_style.map(|t| {
        let mut t = (**t).clone();
        t.white_space = white_space;
        Arc::new(t)
    });
    let child = if text.is_empty() {
        LayoutBox {
            kind: LayoutBoxKind::LineBreak,
            style: Arc::clone(&inner_style),
            node: None,
            children: Vec::new(),
            marker: None,
            replaced: None,
            control: None,
            colspan: 1,
            rowspan: 1,
        }
    } else {
        LayoutBox {
            kind: LayoutBoxKind::Text(text),
            style: text_style.unwrap_or_else(|| Arc::clone(&inner_style)),
            node: None,
            children: Vec::new(),
            marker: None,
            replaced: None,
            control: None,
            colspan: 1,
            rowspan: 1,
        }
    };
    LayoutBox {
        kind: LayoutBoxKind::AnonymousBlock,
        style: inner_style,
        node: None,
        children: vec![child],
        marker: None,
        replaced: None,
        control: None,
        colspan: 1,
        rowspan: 1,
    }
}

/// `:disabled`, computed from the DOM (see `Element::is_disabled`).
fn is_disabled(doc: &Document, node: NodeId, el: &ElementData) -> bool {
    if el.attr("disabled").is_some() {
        return true;
    }
    let mut p = doc.node(node).parent();
    while let Some(a) = p {
        if doc.node(a).as_element().is_some_and(|e| e.local_name == "fieldset" && e.attr("disabled").is_some()) {
            return true;
        }
        p = doc.node(a).parent();
    }
    false
}

/// The labels of a select's options: the `label` attribute, else the text
/// with white space stripped and collapsed (HTML §4.10.10).
fn option_labels(doc: &Document, select: NodeId) -> Vec<String> {
    options(doc, select)
        .into_iter()
        .map(|o| {
            let el = doc.node(o).as_element().expect("options are elements");
            el.attr("label").map_or_else(|| text_content(doc, o).split_ascii_whitespace().collect::<Vec<_>>().join(" "), str::to_owned)
        })
        .collect()
}

/// The label shown by a drop-down select: its selected option's (none,
/// when script left it with no selection).
fn selected_label(doc: &Document, select: NodeId, labels: &[String]) -> String {
    let opts = options(doc, select);
    let Some(chosen) = doc.selected_options(select).first().copied() else { return String::new() };
    opts.iter().position(|&o| o == chosen).and_then(|i| labels.get(i)).cloned().unwrap_or_default()
}

/// The `<option>` elements of a select (direct or inside `<optgroup>`).
fn options(doc: &Document, select: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    for c in doc.children(select) {
        match doc.node(c).as_element().map(|e| e.local_name.as_str()) {
            Some("option") => out.push(c),
            Some("optgroup") => out.extend(doc.children(c).filter(|&o| doc.node(o).as_element().is_some_and(|e| e.local_name == "option"))),
            _ => {}
        }
    }
    out
}

fn text_content(doc: &Document, node: NodeId) -> String {
    let mut s = String::new();
    for c in doc.children(node) {
        match &doc.node(c).data {
            NodeData::Text(t) => s.push_str(t),
            NodeData::Element(_) => s.push_str(&text_content(doc, c)),
            _ => {}
        }
    }
    s
}

/// Families whose OS/2 average character width Blink distrusts on macOS
/// (`LayoutTextControl::HasValidAvgCharWidth`): they use the width of "0".
const INVALID_AVG_CHAR_WIDTH: &[&str] = &[
    "American Typewriter",
    "Arial Hebrew",
    "Chalkboard",
    "Cochin",
    "Corsiva Hebrew",
    "Courier",
    "Euphemia UCAS",
    "Geneva",
    "Gill Sans",
    "Hei",
    "Helvetica",
    "Hoefler Text",
    "InaiMathi",
    "Kai",
    "Lucida Grande",
    "Marker Felt",
    "Monaco",
    "Mshtakan",
    "New Peninim MT",
    "Osaka",
    "Raanana",
    "STHeiti",
    "Symbol",
    "Times",
    "Apple Braille",
    "Apple LiGothic",
    "Apple LiSung",
    "Apple Symbols",
    "AppleGothic",
    "AppleMyungjo",
];

/// Blink's `GetAvgCharWidth` and max-char-width term for `style`:
/// `(avg, Some(max))` for a trusted family, else `(width of "0", None)` —
/// on macOS generic families have no family name and are never trusted.
/// On macOS `avg` is the rounded width of "x" and `max` the rounded larger
/// of that and the ascent; elsewhere Skia gives the font's OS/2 average
/// character width (or the width of "x" without one) and its bounding
/// box's width, each rounded.
fn char_widths(ctx: &LayoutContext<'_>, style: &ComputedStyle) -> (f32, Option<f32>) {
    let font: Font = ctx.font_for(style);
    let trusted = match style.font_family.first() {
        Some(FontFamily::Named(n)) => !n.starts_with('.') && !INVALID_AVG_CHAR_WIDTH.iter().any(|f| f.eq_ignore_ascii_case(n)),
        // Off macOS a generic family keeps its name ("monospace") and is
        // trusted like any other (measured against Chrome on Linux).
        Some(_) => !cfg!(target_os = "macos"),
        None => false,
    };
    if trusted && cfg!(target_os = "macos") {
        let x = ctx.fonts.shape("x", font).width;
        let ascent = ctx.fonts.metrics(font).ascent;
        (x.round(), Some(x.max(ascent).round()))
    } else if trusted {
        let (avg, bbox) = ctx.fonts.char_width_metrics(font);
        let avg = avg.unwrap_or_else(|| ctx.fonts.shape("x", font).width);
        (avg.round(), Some(bbox.round()))
    } else {
        (ctx.fonts.shape("0", font).width, None)
    }
}

/// The content-box width a control has when its `width` is `auto`, if it
/// is fixed by the control rather than by its content:
///
/// * text field: `ceil(size × avg + (max − avg))` (Blink's
///   `TextFieldIntrinsicInlineSize`);
/// * textarea: `ceil(cols × avg)` plus the scrollbar allowance;
/// * select: its widest option label, rounded up, plus the inner padding
///   around the label (16 px with the arrow).
#[must_use]
pub(crate) fn intrinsic_width(ctx: &LayoutContext<'_>, b: &LayoutBox) -> Option<f32> {
    let c = b.control.as_ref()?;
    let s = &b.style;
    match &c.kind {
        ControlKind::TextField { size } => {
            let (avg, max) = char_widths(ctx, s);
            let w = *size as f32 * avg + max.map_or(0.0, |m| m - avg);
            Some(w.ceil())
        }
        ControlKind::TextArea { cols, .. } => {
            let (avg, _) = char_widths(ctx, s);
            let scrollbar = if s.overflow_y == Overflow::Hidden { 0.0 } else { TEXTAREA_SCROLLBAR_WIDTH };
            Some((*cols as f32 * avg).ceil() + scrollbar)
        }
        ControlKind::Select { labels } => {
            let font = ctx.font_for(s);
            let widest = labels.iter().map(|l| ctx.fonts.shape(l, font).width).fold(0.0f32, f32::max);
            let inner = b.children.first().map_or(0.0, |i| i.style.padding[1].resolve(0.0) + i.style.padding[3].resolve(0.0));
            Some(widest.ceil() + inner)
        }
        _ => None,
    }
}

/// The content-box height of a `<textarea>` with `height: auto`: `rows`
/// lines (plus nothing for a horizontal scrollbar, which `pre-wrap` text
/// never needs).
#[must_use]
pub(crate) fn intrinsic_height(ctx: &LayoutContext<'_>, b: &LayoutBox) -> Option<f32> {
    let c = b.control.as_ref()?;
    let ControlKind::TextArea { rows, .. } = c.kind else { return None };
    let (above, below) = crate::inline::strut(ctx, &b.style);
    Some(rows as f32 * (above + below))
}

/// The shrink-to-fit width of a block-level control with `width: auto`
/// (controls do not stretch to fill their containing block).
pub(crate) fn auto_width(ctx: &LayoutContext<'_>, b: &LayoutBox, cb_width: f32) -> Option<f32> {
    b.control.as_ref()?;
    if !b.style.width.is_auto() || b.replaced.is_some() {
        return None;
    }
    let (min, max) = block::content_sizes(ctx, b);
    let s = &b.style;
    let bp = s.border_width[1] + s.border_width[3] + s.padding[1].resolve(cb_width) + s.padding[3].resolve(cb_width);
    let margins = s.margin[1].resolve(cb_width).unwrap_or(0.0) + s.margin[3].resolve(cb_width).unwrap_or(0.0);
    Some(min.max((cb_width - bp - margins).max(0.0)).min(max))
}
