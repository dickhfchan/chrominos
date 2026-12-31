//! CSS transitions as events (FR-CSS-TRANSITION-1, CSS Transitions 1 §3):
//! each style and layout for the page's scripts is a style change event,
//! and an element whose computed value of a transitioned property differs
//! from the one before starts a transition, and the events arrive when a
//! browser's would. The rendering side draws `transform`, `opacity` and
//! `visibility` as they run (`Animations::transition`); other properties
//! show their new value at once.

use chrominos_css::properties::Easing;
use chrominos_css::{CssRule, PropertyId, Stylesheet};
use chrominos_dom::NodeId;
use chrominos_css::MediaEnvironment;
use chrominos_js::{AnimationChange, AnimationTiming, TransitionStart};
use chrominos_style::{ComputedStyle, LineHeight, StyleMap};
use std::collections::{HashMap, HashSet};
use std::fmt::Debug;
use std::sync::Arc;

/// The rendered elements' running CSS animations, by `@keyframes` name:
/// what the next style pass starts and stops against.
pub(crate) type Animated = HashMap<NodeId, Vec<String>>;

/// Whether any stylesheet has a `@keyframes` rule: a script's change may
/// then start an animation, whose events the page waits for.
pub(crate) fn has_keyframes(sheets: &[Arc<Stylesheet>]) -> bool {
    fn any(rules: &[CssRule]) -> bool {
        rules.iter().any(|r| match r {
            CssRule::Keyframes(_) => true,
            CssRule::Media { rules, .. } => any(rules),
            _ => false,
        })
    }
    sheets.iter().any(|s| any(&s.rules))
}

/// The CSS animations a style pass starts and stops (CSS Animations 1
/// §3.1, §4): on the elements in `rendered` (in the given order), a name
/// of `animation-name` that has `@keyframes` and was not running before
/// starts; one running before that is gone, or whose element is no longer
/// rendered, is taken away. Returns what runs now, for the next pass.
pub(crate) fn animation_changes(
    before: &Animated,
    styles: &StyleMap,
    rendered: &[NodeId],
    sheets: &[Arc<Stylesheet>],
    env: &MediaEnvironment,
) -> (Animated, Vec<AnimationChange>) {
    let named = |s: &ComputedStyle| s.animation_name.iter().any(|n| n != "none");
    let animating: Vec<NodeId> = rendered.iter().copied().filter(|&n| styles.get(n).is_some_and(|s| named(s))).collect();
    if animating.is_empty() && before.is_empty() {
        return (Animated::new(), Vec::new());
    }
    let matches = |q: &chrominos_css::media::MediaQueryList| q.matches(env);
    let defined: HashSet<&str> = sheets.iter().flat_map(|s| s.keyframes(&matches)).map(|k| k.name.as_str()).collect();
    let mut now = Animated::new();
    let mut changes = Vec::new();
    for node in animating {
        let Some(style) = styles.get(node) else { continue };
        let old = before.get(&node);
        let mut names: Vec<String> = Vec::new();
        for (i, name) in style.animation_name.iter().enumerate() {
            if name == "none" || !defined.contains(name.as_str()) || names.contains(name) {
                continue;
            }
            names.push(name.clone());
            if old.is_some_and(|o| o.contains(name)) {
                continue;
            }
            let nth = |list: &[f32], d: f32| if list.is_empty() { d } else { list[i % list.len()] };
            let timing = AnimationTiming {
                duration: nth(&style.animation_duration, 0.0).max(0.0),
                delay: nth(&style.animation_delay, 0.0),
                iterations: nth(&style.animation_iteration_count, 1.0).max(0.0),
            };
            changes.push(AnimationChange { node, name: name.clone(), start: Some(timing) });
        }
        if let Some(old) = old {
            for name in old.iter().filter(|n| !names.contains(n)) {
                changes.push(AnimationChange { node, name: name.clone(), start: None });
            }
        }
        if !names.is_empty() {
            now.insert(node, names);
        }
    }
    // Elements no longer rendered, or no longer animated.
    let mut gone: Vec<(&NodeId, &Vec<String>)> = before.iter().filter(|(n, _)| !now.contains_key(n) && !changes.iter().any(|c| c.node == **n)).collect();
    gone.sort_unstable_by_key(|(n, _)| n.index());
    for (&node, names) in gone {
        changes.extend(names.iter().map(|name| AnimationChange { node, name: name.clone(), start: None }));
    }
    (now, changes)
}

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
pub(crate) fn covers(name: &str, property: &str) -> bool {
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
        ("visibility", key(s.own_visibility)),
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
