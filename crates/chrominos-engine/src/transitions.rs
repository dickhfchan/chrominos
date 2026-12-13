//! CSS transitions as events (FR-CSS-TRANSITION-1, CSS Transitions 1 §3):
//! each style and layout for the page's scripts is a style change event,
//! and an element whose computed value of a transitioned property differs
//! from the one before starts a transition. Values are not interpolated:
//! the new one shows at once, and the events arrive when a browser's would.

use chrominos_css::properties::Easing;
use chrominos_css::{CssRule, PropertyId, Stylesheet};
use chrominos_dom::NodeId;
use chrominos_js::TransitionStart;
use chrominos_style::{ComputedStyle, LineHeight, StyleMap};
use std::fmt::Debug;
use std::sync::Arc;

/// Whether any rule sets a transition duration: the page may then start a
/// transition by a change that asks for no layout.
pub(crate) fn declared(sheets: &[std::sync::Arc<Stylesheet>]) -> bool {
    fn any(rules: &[CssRule]) -> bool {
        rules.iter().any(|r| match r {
            CssRule::Style(s) => s.declarations.iter().any(|d| d.property == PropertyId::TransitionDuration),
            CssRule::Media { rules, .. } => any(rules),
            _ => false,
        })
    }
    sheets.iter().any(|s| any(&s.rules))
}

/// Whether `style` transitions some property over a positive time.
pub(crate) fn wanted(style: &ComputedStyle) -> bool {
    style.transition_duration.iter().any(|d| *d > 0.0) || style.transition_delay.iter().any(|d| *d > 0.0)
}

/// The transitions that start between two style passes, for the elements
/// in `rendered` (in the given order): those rendered in both, whose
/// after-change style transitions a property whose value changed between
/// two values that can be interpolated (§3 "starting of transitions").
pub(crate) fn starts(old: &StyleMap, new: &StyleMap, rendered: &[NodeId]) -> Vec<TransitionStart> {
    let mut out = Vec::new();
    for &node in rendered {
        let (Some(before), Some(after)) = (old.get(node), new.get(node)) else { continue };
        if Arc::ptr_eq(before, after) || !wanted(after) {
            continue;
        }
        for ((property, a), (_, b)) in values(before).into_iter().zip(values(after)) {
            let (Some(a), Some(b)) = (a, b) else { continue };
            if a == b {
                continue;
            }
            // The last entry of `transition-property` that covers the
            // property is the one used (§2.1); the other lists repeat to
            // its length.
            let Some(i) = after.transition_property.iter().rposition(|name| covers(name, property)) else { continue };
            let nth = |list: &[f32]| if list.is_empty() { 0.0 } else { list[i % list.len()] };
            let (duration, delay) = (nth(&after.transition_duration).max(0.0), nth(&after.transition_delay));
            if duration + delay > 0.0 {
                let easing = &after.transition_timing_function;
                let easing = if easing.is_empty() { Easing::EASE } else { easing[i % easing.len()] };
                out.push(TransitionStart { node, property, duration, delay, easing: easing_text(easing), from: a, to: b });
            }
        }
    }
    out
}

/// An easing function as `getComputedStyle` gives it (CSS Easing 1 §2.5).
pub(crate) fn easing_text(e: Easing) -> String {
    match e {
        Easing::Linear => "linear".to_owned(),
        Easing::CubicBezier([0.25, 0.1, 0.25, 1.0]) => "ease".to_owned(),
        Easing::CubicBezier([0.42, 0.0, 1.0, 1.0]) => "ease-in".to_owned(),
        Easing::CubicBezier([0.0, 0.0, 0.58, 1.0]) => "ease-out".to_owned(),
        Easing::CubicBezier([0.42, 0.0, 0.58, 1.0]) => "ease-in-out".to_owned(),
        Easing::CubicBezier([a, b, c, d]) => format!("cubic-bezier({a}, {b}, {c}, {d})"),
        Easing::Steps(n, true) => format!("steps({n}, start)"),
        Easing::Steps(n, false) => format!("steps({n})"),
    }
}

/// Whether the `transition-property` entry `name` (a longhand, a shorthand
/// or `all`) includes the longhand `property`.
fn covers(name: &str, property: &str) -> bool {
    let sided = |prefix: &str, suffix: &str| property.starts_with(prefix) && property.ends_with(suffix);
    match name {
        "all" => true,
        "none" => false,
        "inset" => matches!(property, "top" | "right" | "bottom" | "left"),
        "gap" | "grid-gap" => matches!(property, "row-gap" | "column-gap"),
        "border-color" => sided("border-", "-color"),
        "border-width" => sided("border-", "-width"),
        "border-radius" => sided("border-", "-radius"),
        "background" => property.starts_with("background-"),
        "flex" => matches!(property, "flex-grow" | "flex-shrink" | "flex-basis"),
        _ => {
            name == property
                || (matches!(name, "margin" | "padding" | "border" | "border-top" | "border-right" | "border-bottom" | "border-left")
                    && property.starts_with(name)
                    && property[name.len()..].starts_with('-'))
        }
    }
}

/// The animatable properties the engine computes, each with its computed
/// value as a comparable key, or `None` for a value nothing interpolates
/// with (`auto`, `none`, `normal`).
fn values(s: &ComputedStyle) -> Vec<(&'static str, Option<String>)> {
    fn key(v: impl Debug) -> Option<String> {
        Some(format!("{v:?}"))
    }
    // A colour equal to `color` is taken for `currentcolor`, the initial
    // value of these, which follows `color` without a transition of its own.
    let current = |c| if c == s.color { Some("currentcolor".to_owned()) } else { key(c) };
    let auto = |v: &chrominos_style::LengthPercentageAuto| if v.is_auto() { None } else { key(v) };
    let mut out: Vec<(&'static str, Option<String>)> = vec![
        ("opacity", key(s.opacity)),
        ("visibility", key(s.visibility)),
        ("transform", key(&s.transform)),
        ("transform-origin", key(s.transform_origin)),
        ("color", key(s.color)),
        ("background-color", key(s.background_color)),
        ("background-position", key(&s.background_layers.position)),
        ("background-size", key(&s.background_layers.size)),
        ("width", auto(&s.width)),
        ("height", auto(&s.height)),
        ("min-width", auto(&s.min_width)),
        ("min-height", auto(&s.min_height)),
        ("max-width", auto(&s.max_width)),
        ("max-height", auto(&s.max_height)),
        ("flex-basis", auto(&s.flex_basis)),
        ("flex-grow", key(s.flex_grow)),
        ("flex-shrink", key(s.flex_shrink)),
        ("order", key(s.order)),
        ("z-index", s.z_index.and_then(key)),
        ("font-size", key(s.font_size)),
        ("font-weight", key(s.font_weight)),
        ("line-height", if matches!(s.line_height, LineHeight::Normal) { None } else { key(s.line_height) }),
        ("row-gap", key(s.row_gap)),
        ("column-gap", key(s.column_gap)),
        ("stroke-width", key(s.stroke_width)),
    ];
    const SIDES: [[&str; 4]; 5] = [
        ["top", "right", "bottom", "left"],
        ["margin-top", "margin-right", "margin-bottom", "margin-left"],
        ["padding-top", "padding-right", "padding-bottom", "padding-left"],
        ["border-top-width", "border-right-width", "border-bottom-width", "border-left-width"],
        ["border-top-color", "border-right-color", "border-bottom-color", "border-left-color"],
    ];
    const CORNERS: [&str; 4] =
        ["border-top-left-radius", "border-top-right-radius", "border-bottom-right-radius", "border-bottom-left-radius"];
    for i in 0..4 {
        out.push((SIDES[0][i], auto(&s.inset[i])));
        out.push((SIDES[1][i], auto(&s.margin[i])));
        out.push((SIDES[2][i], key(s.padding[i])));
        out.push((SIDES[3][i], key(s.border_width[i])));
        out.push((SIDES[4][i], current(s.border_color[i])));
        out.push((CORNERS[i], key(s.border_radius[i])));
    }
    out
}
