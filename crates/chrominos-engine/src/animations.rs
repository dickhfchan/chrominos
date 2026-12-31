//! CSS Animations (CSS Animations 1, FR-CSS-ANIM-1): `@keyframes` run on
//! the elements whose `animation-name` names them, as time passes.
//!
//! After each style pass the running animations are brought in line with
//! the rendered elements' styles: new names start now, names kept keep
//! their start, others stop (§3.1). Each keyframe's values are computed
//! once then, on the element's style (`keyframe_style`). On each frame
//! (the page's thread wakes for it, `Page::script_wake`) the animated
//! values are interpolated and written into the layout's fragments, and
//! the page is painted again.
//!
//! Animated: `transform` and `opacity`, the properties Chrome runs on its
//! compositor and what loading spinners and fades use; and `visibility`,
//! which pages delay content with. That one is inherited and changes at
//! most a few times in a run, so it is an input of the style pass
//! ([`Animations::visibility`]) and the page is styled again when it
//! changes. Other properties keep their static values. CSS transitions of
//! the same three properties run here too, as two-keyframe runs under the
//! animations ([`Animations::transition`]). Their events are the scripts' side
//! (`transitions::animation_changes`). Not yet: animated `transform` and
//! `opacity` in `getComputedStyle`.

use chrominos_css::properties::{DeclaredValue, Easing, PropertyId, PropertyValue, Visibility};
use chrominos_css::{Keyframes, MediaEnvironment, Stylesheet};
use chrominos_dom::{Document, NodeId};
use chrominos_layout::{BoxFragment, Fragment};
use chrominos_style::{ComputedStyle, LengthPercentage, StyleMap, TransformOp};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often running animations are sampled: Chrome's frame rate.
const FRAME: Duration = Duration::from_micros(16_667);

/// A computed `transform` list.
type Transform = Arc<[TransformOp]>;

/// One property's keyframes: offset, the easing to the next, value.
type Track<T> = Vec<(f32, Easing, T)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

/// One running animation of an element.
struct Running {
    name: String,
    /// When it started; its delay counts from here.
    start: Instant,
    /// Since when it is paused (`animation-play-state: paused`).
    paused_at: Option<Instant>,
    duration: f32,
    delay: f32,
    iterations: f32,
    direction: Direction,
    /// `fill-mode` backwards and forwards.
    backwards: bool,
    forwards: bool,
    transform: Option<Track<Arc<[TransformOp]>>>,
    opacity: Option<Track<f32>>,
    visibility: Option<Track<Visibility>>,
}

/// The tracks of the animated properties: `transform`, `opacity`, `visibility`.
type Tracks = (Option<Track<Transform>>, Option<Track<f32>>, Option<Track<Visibility>>);

/// An element's animated values at one moment.
#[derive(Default)]
struct Values {
    transform: Option<Arc<[TransformOp]>>,
    opacity: Option<f32>,
}

/// The page's running animations.
#[derive(Default)]
pub(crate) struct Animations {
    running: HashMap<NodeId, Vec<Running>>,
    /// Running CSS transitions of `transform`, `opacity` and `visibility`
    /// (CSS Transitions 1 §3), each a two-keyframe run named by its
    /// property; under the animations, which override them (§4.1).
    transitions: HashMap<NodeId, Vec<Running>>,
    /// Elements whose fragments carry animated values.
    applied: HashSet<NodeId>,
    /// When they were last sampled.
    sampled: Option<Instant>,
}

impl Animations {
    /// Brings the running animations in line with the rendered elements'
    /// styles after a style pass.
    pub(crate) fn sync(
        &mut self,
        doc: &Document,
        styles: &StyleMap,
        root: Option<&BoxFragment>,
        sheets: &[Arc<Stylesheet>],
        env: &MediaEnvironment,
        now: Instant,
    ) {
        let mut animated = Vec::new();
        if let Some(root) = root {
            collect_animated(root, &mut animated);
        }
        if animated.is_empty() {
            self.running.clear();
            return;
        }
        // The `@keyframes` in effect: a later rule of a name wins (§4).
        let mut frames: HashMap<&str, &Keyframes> = HashMap::new();
        let matches = |q: &chrominos_css::media::MediaQueryList| q.matches(env);
        for sheet in sheets {
            for k in sheet.keyframes(&matches) {
                frames.insert(k.name.as_str(), k);
            }
        }
        let root_font_size = doc.document_element().and_then(|r| styles.get(r)).map_or(16.0, |s| s.font_size);
        let mut next: HashMap<NodeId, Vec<Running>> = HashMap::new();
        for node in animated {
            let Some(style) = styles.get(node) else { continue };
            let parent = doc.node(node).parent().and_then(|p| styles.get(p)).map_or_else(|| Arc::new(ComputedStyle::initial()), Arc::clone);
            let mut old = self.running.remove(&node).unwrap_or_default();
            let mut list = Vec::new();
            for (i, name) in style.animation_name.iter().enumerate() {
                let Some(rule) = frames.get(name.as_str()).filter(|_| name != "none") else { continue };
                let at = |v: &[String], d: &str| v.get(i % v.len().max(1)).cloned().unwrap_or_else(|| d.to_owned());
                let num = |v: &[f32], d: f32| v.get(i % v.len().max(1)).copied().unwrap_or(d);
                let easing =
                    style.animation_timing_function.get(i % style.animation_timing_function.len().max(1)).copied().unwrap_or(Easing::EASE);
                let fill = at(&style.animation_fill_mode, "none");
                let paused = at(&style.animation_play_state, "running") == "paused";
                // A name kept keeps its start (§3.1); a new one starts now.
                let (mut start, mut paused_at) = (now, None);
                if let Some(j) = old.iter().position(|r| r.name == *name) {
                    let r = old.remove(j);
                    (start, paused_at) = (r.start, r.paused_at);
                }
                match (paused, paused_at) {
                    (true, None) => paused_at = Some(now),
                    (false, Some(p)) => {
                        start += now.saturating_duration_since(p);
                        paused_at = None;
                    }
                    _ => {}
                }
                let (transform, opacity, visibility) = tracks(rule, style, &parent, easing, root_font_size, env);
                list.push(Running {
                    name: name.clone(),
                    start,
                    paused_at,
                    duration: num(&style.animation_duration, 0.0),
                    delay: num(&style.animation_delay, 0.0),
                    iterations: num(&style.animation_iteration_count, 1.0),
                    direction: match at(&style.animation_direction, "normal").as_str() {
                        "reverse" => Direction::Reverse,
                        "alternate" => Direction::Alternate,
                        "alternate-reverse" => Direction::AlternateReverse,
                        _ => Direction::Normal,
                    },
                    backwards: fill == "backwards" || fill == "both",
                    forwards: fill == "forwards" || fill == "both",
                    transform,
                    opacity,
                    visibility,
                });
            }
            if !list.is_empty() {
                next.insert(node, list);
            }
        }
        self.running = next;
    }

    /// The `visibility` the animations give their elements at `now`, for
    /// the style pass.
    pub(crate) fn visibility(&self, now: Instant) -> HashMap<NodeId, Visibility> {
        let mut out = HashMap::new();
        for (&node, list) in self.transitions.iter().chain(&self.running) {
            for r in list {
                if let (Some(track), Some(p)) = (&r.visibility, progress(r, now)) {
                    out.insert(node, sample(track, p, interpolate_visibility));
                }
            }
        }
        out
    }

    /// When the animations next change what is drawn: a frame from the
    /// last sample while one is under way, or when a delay ends.
    pub(crate) fn next_wake(&self, now: Instant) -> Option<Instant> {
        let mut wake: Option<Instant> = None;
        for r in self.transitions.values().flatten().chain(self.running.values().flatten()) {
            if r.paused_at.is_some() {
                continue;
            }
            let delay_end = r.start + secs(r.delay.max(0.0));
            let end = r.start + secs((r.delay + r.duration * r.iterations).max(0.0));
            let at = if now < delay_end {
                delay_end
            } else if r.iterations.is_infinite() || now < end {
                self.sampled.map_or(now, |s| s + FRAME)
            } else {
                // Finished: once more, to show its end (or its removal).
                if self.sampled.is_some_and(|s| s >= end) {
                    continue;
                }
                end
            };
            wake = Some(wake.map_or(at, |w| w.min(at)));
        }
        // Values to take back off elements no longer animated.
        if self.running.is_empty() && self.transitions.is_empty() && !self.applied.is_empty() {
            wake = Some(now);
        }
        wake
    }

    /// Writes the animated values at `now` into the layout's fragments
    /// (and the static ones back where an animation ended). Returns
    /// whether any fragment changed.
    pub(crate) fn apply(&mut self, root: Option<&mut BoxFragment>, styles: &StyleMap, now: Instant) -> bool {
        self.sampled = Some(now);
        let mut values: HashMap<NodeId, Values> = HashMap::new();
        // Transitions first: an animation of the same property overrides
        // its transition (CSS Transitions 1 §4.1).
        let both = self.transitions.keys().chain(self.running.keys()).copied().collect::<HashSet<_>>();
        for node in both {
            let mut v = Values::default();
            // Later animations in the list override earlier ones (§4.2).
            let list = self.transitions.get(&node).into_iter().flatten().chain(self.running.get(&node).into_iter().flatten());
            for r in list {
                let Some(p) = progress(r, now) else { continue };
                if let Some(t) = &r.transform {
                    v.transform = Some(sample(t, p, interpolate_transform));
                }
                if let Some(t) = &r.opacity {
                    v.opacity = Some(sample(t, p, |a, b, k| a + (b - a) * k));
                }
            }
            values.insert(node, v);
        }
        let touched: HashSet<NodeId> = values.keys().copied().chain(self.applied.iter().copied()).collect();
        if touched.is_empty() {
            return false;
        }
        let mut changed = false;
        if let Some(root) = root {
            write(root, &touched, &values, styles, &mut changed);
        }
        self.applied = values.into_iter().filter(|(_, v)| v.transform.is_some() || v.opacity.is_some()).map(|(n, _)| n).collect();
        changed
    }
}

impl Animations {
    /// Starts, retargets and ends CSS transitions of `transform`,
    /// `opacity` and `visibility` after a style pass (CSS Transitions 1
    /// §3): an element rendered before and now whose after-change style
    /// transitions a property whose value changed runs from the value it
    /// had (where a running transition of it is now, if one is) to the
    /// new one, over its duration after its delay, eased. A transition
    /// whose element no longer asks for one, or is no longer rendered,
    /// ends; one whose end value is still the property's goes on.
    pub(crate) fn transition(&mut self, old: &StyleMap, new: &StyleMap, before: Option<&BoxFragment>, now_root: Option<&BoxFragment>, now: Instant) {
        let mut wanted = Vec::new();
        if let Some(root) = now_root {
            collect_transitioned(root, &mut wanted);
        }
        if wanted.is_empty() {
            self.transitions.clear();
            return;
        }
        let mut rendered_before = HashSet::new();
        if let Some(root) = before {
            collect_nodes(root, &mut rendered_before);
        }
        let mut next: HashMap<NodeId, Vec<Running>> = HashMap::new();
        for node in wanted {
            let (Some(s), Some(o)) = (new.get(node), old.get(node)) else { continue };
            if !rendered_before.contains(&node) {
                continue;
            }
            let mut kept = self.transitions.remove(&node).unwrap_or_default();
            let mut list = Vec::new();
            for property in ["transform", "opacity", "visibility"] {
                let running = kept.iter().position(|r| r.name == property).map(|i| kept.remove(i)).filter(|r| !finished(r, now));
                let Some(i) = s.transition_property.iter().rposition(|n| crate::transitions::covers(n.strip_prefix("-webkit-").unwrap_or(n), property)) else {
                    continue;
                };
                let pick = |v: &[f32]| v.get(i % v.len().max(1)).copied().unwrap_or(0.0);
                let (duration, delay) = (pick(&s.transition_duration).max(0.0), pick(&s.transition_delay));
                if duration + delay <= 0.0 {
                    continue;
                }
                let easing = s.transition_timing_function.get(i % s.transition_timing_function.len().max(1)).copied().unwrap_or(Easing::EASE);
                let run = |from_to: Tracks| Running {
                    name: property.to_owned(),
                    start: now,
                    paused_at: None,
                    duration,
                    delay,
                    iterations: 1.0,
                    direction: Direction::Normal,
                    // The start value shows through the delay (§3).
                    backwards: true,
                    forwards: false,
                    transform: from_to.0,
                    opacity: from_to.1,
                    visibility: from_to.2,
                };
                let at = |r: &Running| progress(r, now).unwrap_or(1.0);
                match property {
                    "transform" => {
                        let to = Arc::clone(&s.transform);
                        let from = match &running {
                            Some(r) => match &r.transform {
                                Some(t) if t.last().is_some_and(|l| l.2 == to) => {
                                    list.push(running.unwrap());
                                    continue;
                                }
                                Some(t) => sample(t, at(r), interpolate_transform),
                                None => Arc::clone(&o.transform),
                            },
                            None if o.transform == to => continue,
                            None => Arc::clone(&o.transform),
                        };
                        list.push(run((Some(two(easing, from, to)), None, None)));
                    }
                    "opacity" => {
                        let to = s.opacity;
                        let from = match &running {
                            Some(r) => match &r.opacity {
                                Some(t) if t.last().is_some_and(|l| l.2 == to) => {
                                    list.push(running.unwrap());
                                    continue;
                                }
                                Some(t) => sample(t, at(r), |a, b, k| a + (b - a) * k),
                                None => o.opacity,
                            },
                            None if o.opacity == to => continue,
                            None => o.opacity,
                        };
                        list.push(run((None, Some(two(easing, from, to)), None)));
                    }
                    _ => {
                        let to = s.own_visibility;
                        let from = match &running {
                            Some(r) => match &r.visibility {
                                Some(t) if t.last().is_some_and(|l| l.2 == to) => {
                                    list.push(running.unwrap());
                                    continue;
                                }
                                Some(t) => sample(t, at(r), interpolate_visibility),
                                None => o.own_visibility,
                            },
                            None if o.own_visibility == to => continue,
                            None => o.own_visibility,
                        };
                        list.push(run((None, None, Some(two(easing, from, to)))));
                    }
                }
            }
            if !list.is_empty() {
                next.insert(node, list);
            }
        }
        self.transitions = next;
    }
}

/// A transition's keyframes: `a` to `b`, eased.
fn two<T>(easing: Easing, a: T, b: T) -> Track<T> {
    vec![(0.0, easing, a), (1.0, easing, b)]
}

/// Whether a transition has run its course.
fn finished(r: &Running, now: Instant) -> bool {
    now.saturating_duration_since(r.start) >= secs(r.delay + r.duration)
}

/// Rendered elements whose style transitions something.
fn collect_transitioned(f: &BoxFragment, out: &mut Vec<NodeId>) {
    if let Some(node) = f.node
        && crate::transitions::wanted(&f.style)
        && !out.contains(&node)
    {
        out.push(node);
    }
    for c in &f.children {
        if let Fragment::Box(b) = c {
            collect_transitioned(b, out);
        }
    }
}

/// The elements a layout rendered.
fn collect_nodes(f: &BoxFragment, out: &mut HashSet<NodeId>) {
    if let Some(node) = f.node {
        out.insert(node);
    }
    for c in &f.children {
        if let Fragment::Box(b) = c {
            collect_nodes(b, out);
        }
    }
}

fn secs(s: f32) -> Duration {
    Duration::from_secs_f32(s.clamp(0.0, 1.0e9))
}

/// Rendered elements with an `animation-name`.
fn collect_animated(f: &BoxFragment, out: &mut Vec<NodeId>) {
    if let Some(node) = f.node
        && f.style.animation_name.iter().any(|n| n != "none")
        && !out.contains(&node)
    {
        out.push(node);
    }
    for c in &f.children {
        if let Fragment::Box(b) = c {
            collect_animated(b, out);
        }
    }
}

/// The keyframes of `rule` for the animated properties, on the element's
/// style; a missing 0% or 100% keyframe is the element's own value (§4).
fn tracks(
    rule: &Keyframes,
    style: &ComputedStyle,
    parent: &ComputedStyle,
    easing: Easing,
    root_font_size: f32,
    env: &MediaEnvironment,
) -> Tracks {
    let mut transform: Track<Arc<[TransformOp]>> = Vec::new();
    let mut opacity: Track<f32> = Vec::new();
    let mut visibility: Track<Visibility> = Vec::new();
    for frame in &rule.frames {
        let declares = |id: PropertyId| frame.declarations.iter().any(|d| d.property == id);
        let (t, o, v) = (declares(PropertyId::Transform), declares(PropertyId::Opacity), declares(PropertyId::Visibility));
        if !t && !o && !v {
            continue;
        }
        // A keyframe's own easing applies from it to the next (§4).
        let eased = frame
            .declarations
            .iter()
            .rev()
            .find_map(|d| match (&d.property, &d.value) {
                (PropertyId::AnimationTimingFunction, DeclaredValue::Value(PropertyValue::Easings(e))) => e.first().copied(),
                _ => None,
            })
            .unwrap_or(easing);
        let computed = chrominos_style::keyframe_style(style, parent, &frame.declarations, root_font_size, env);
        for &offset in &frame.offsets {
            if t {
                set(&mut transform, offset, eased, Arc::clone(&computed.transform));
            }
            if o {
                set(&mut opacity, offset, eased, computed.opacity);
            }
            if v {
                set(&mut visibility, offset, eased, computed.visibility);
            }
        }
    }
    let t = finish(&mut transform, easing, &style.transform).then_some(transform);
    let o = finish(&mut opacity, easing, &style.opacity).then_some(opacity);
    let v = finish(&mut visibility, easing, &style.own_visibility).then_some(visibility);
    (t, o, v)
}

/// Orders a property's keyframes and adds the missing ends from the
/// element's own value. Returns whether the property is animated at all.
fn finish<T: Clone>(track: &mut Track<T>, easing: Easing, own: &T) -> bool {
    if track.is_empty() {
        return false;
    }
    track.sort_by(|a, b| a.0.total_cmp(&b.0));
    if track[0].0 > 0.0 {
        track.insert(0, (0.0, easing, own.clone()));
    }
    if track[track.len() - 1].0 < 1.0 {
        track.push((1.0, easing, own.clone()));
    }
    true
}

/// Sets the value at `offset` (a later keyframe at the same offset wins).
fn set<T>(track: &mut Track<T>, offset: f32, easing: Easing, value: T) {
    match track.iter_mut().find(|f| (f.0 - offset).abs() < 1.0e-6) {
        Some(f) => *f = (offset, easing, value),
        None => track.push((offset, easing, value)),
    }
}

/// How far through its keyframes `r` is at `now` (0–1), or `None` when it
/// has no effect then (before its delay without backwards fill, after its
/// end without forwards fill; §3.8).
fn progress(r: &Running, now: Instant) -> Option<f32> {
    let at = r.paused_at.unwrap_or(now);
    #[allow(clippy::cast_possible_truncation)]
    let elapsed = at.saturating_duration_since(r.start).as_secs_f64() as f32 - r.delay;
    let active = r.duration * r.iterations;
    let directed = |iteration: f32, frac: f32| {
        let odd = iteration.rem_euclid(2.0) >= 1.0;
        match r.direction {
            Direction::Normal => frac,
            Direction::Reverse => 1.0 - frac,
            Direction::Alternate if odd => 1.0 - frac,
            Direction::AlternateReverse if !odd => 1.0 - frac,
            _ => frac,
        }
    };
    if elapsed < 0.0 {
        return r.backwards.then(|| directed(0.0, 0.0));
    }
    if elapsed >= active {
        if !r.forwards {
            return None;
        }
        // The end of the last iteration (a whole number of them ends at 1).
        let iterations = r.iterations;
        let frac = if iterations.fract() == 0.0 { 1.0 } else { iterations.fract() };
        let last = if iterations.fract() == 0.0 { (iterations - 1.0).max(0.0) } else { iterations.floor() };
        return Some(directed(last, frac));
    }
    if r.duration <= 0.0 {
        return Some(directed(0.0, 1.0));
    }
    let t = elapsed / r.duration;
    Some(directed(t.floor(), t.fract()))
}

/// The value of `track` at `p`, eased within its segment.
fn sample<T: Clone>(track: &Track<T>, p: f32, lerp: impl Fn(T, T, f32) -> T) -> T {
    let i = track.iter().rposition(|f| f.0 <= p).unwrap_or(0).min(track.len().saturating_sub(2));
    let (a, b) = (&track[i], &track[(i + 1).min(track.len() - 1)]);
    if b.0 <= a.0 {
        return a.2.clone();
    }
    let k = ease(a.1, ((p - a.0) / (b.0 - a.0)).clamp(0.0, 1.0));
    lerp(a.2.clone(), b.2.clone(), k)
}

/// An easing function at `x` (CSS Easing 1 §2).
pub(crate) fn ease(e: Easing, x: f32) -> f32 {
    match e {
        Easing::Linear => x,
        Easing::Steps(n, start) => {
            let n = n.max(1) as f32;
            let mut step = (x * n).floor();
            if start {
                step += 1.0;
            }
            if x >= 1.0 { 1.0 } else { (step / n).clamp(0.0, 1.0) }
        }
        Easing::CubicBezier([x1, y1, x2, y2]) => {
            let curve = |a: f32, b: f32, t: f32| 3.0 * a * t * (1.0 - t) * (1.0 - t) + 3.0 * b * t * t * (1.0 - t) + t * t * t;
            // The curve's parameter where its x is `x`, by bisection.
            let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
            for _ in 0..30 {
                let mid = (lo + hi) / 2.0;
                if curve(x1, x2, mid) < x {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            curve(y1, y2, (lo + hi) / 2.0)
        }
    }
}

/// Interpolates `visibility` (CSS Display 4 §4): between `visible` and
/// another value it is `visible` all the way, the ends excepted; other
/// pairs swap half way.
fn interpolate_visibility(a: Visibility, b: Visibility, k: f32) -> Visibility {
    let either = a == Visibility::Visible || b == Visibility::Visible;
    match k {
        k if k <= 0.0 => a,
        k if k >= 1.0 => b,
        _ if either => Visibility::Visible,
        k if k < 0.5 => a,
        _ => b,
    }
}

/// Interpolates two transform lists (CSS Transforms 2 §16): function by
/// function where they match, the shorter list (`none` included) padded
/// with identity functions; otherwise the nearer one.
fn interpolate_transform(a: Arc<[TransformOp]>, b: Arc<[TransformOp]>, k: f32) -> Arc<[TransformOp]> {
    let identity = |op: &TransformOp| match op {
        TransformOp::Matrix(_) => TransformOp::Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
        TransformOp::Translate(..) => TransformOp::Translate(LengthPercentage::Px(0.0), LengthPercentage::Px(0.0)),
        TransformOp::Scale(..) => TransformOp::Scale(1.0, 1.0),
        TransformOp::Rotate(_) => TransformOp::Rotate(0.0),
        TransformOp::Skew(..) => TransformOp::Skew(0.0, 0.0),
        TransformOp::Translate3d(..) => TransformOp::Translate3d(LengthPercentage::Px(0.0), LengthPercentage::Px(0.0), 0.0),
        TransformOp::Scale3d(..) => TransformOp::Scale3d(1.0, 1.0, 1.0),
        TransformOp::Rotate3d(x, y, z, _) => TransformOp::Rotate3d(*x, *y, *z, 0.0),
        TransformOp::Perspective(_) => TransformOp::Perspective(f32::INFINITY),
        TransformOp::Matrix3d(_) => TransformOp::Matrix3d(chrominos_style::IDENTITY4),
    };
    // A 2-D function and its 3-D form interpolate as the 3-D one
    // (Transforms 2 §16: the common primitive).
    let lift = |op: &TransformOp| match *op {
        TransformOp::Translate(x, y) => TransformOp::Translate3d(x, y, 0.0),
        TransformOp::Scale(x, y) => TransformOp::Scale3d(x, y, 1.0),
        TransformOp::Rotate(a) => TransformOp::Rotate3d(0.0, 0.0, 1.0, a),
        other => other,
    };
    let (mut a, mut b) = (a.to_vec(), b.to_vec());
    if a.len() < b.len() {
        a.extend(b[a.len()..].iter().map(identity));
    } else {
        b.extend(a[b.len()..].iter().map(identity));
    }
    let l = |x: f32, y: f32| x + (y - x) * k;
    let mixed: Option<Vec<TransformOp>> = (a.len() == b.len())
        .then(|| {
            a.iter()
                .zip(&b)
                .map(|(p, q)| {
                    let three = |o: &TransformOp| matches!(o, TransformOp::Translate3d(..) | TransformOp::Scale3d(..) | TransformOp::Rotate3d(..));
                    if three(p) != three(q) { (lift(p), lift(q)) } else { (*p, *q) }
                })
                .map(|pair| match (&pair.0, &pair.1) {
                    (TransformOp::Rotate(x), TransformOp::Rotate(y)) => Some(TransformOp::Rotate(l(*x, *y))),
                    (TransformOp::Translate3d(x1, y1, z1), TransformOp::Translate3d(x2, y2, z2)) => {
                        Some(TransformOp::Translate3d(lerp_lp(x1, x2, k)?, lerp_lp(y1, y2, k)?, l(*z1, *z2)))
                    }
                    (TransformOp::Scale3d(x1, y1, z1), TransformOp::Scale3d(x2, y2, z2)) => {
                        Some(TransformOp::Scale3d(l(*x1, *x2), l(*y1, *y2), l(*z1, *z2)))
                    }
                    // About one axis: the angle; otherwise the nearer one.
                    (TransformOp::Rotate3d(x1, y1, z1, a1), TransformOp::Rotate3d(x2, y2, z2, a2)) => {
                        let unit = |x: f32, y: f32, z: f32| {
                            let n = (x * x + y * y + z * z).sqrt();
                            (n > 0.0).then(|| (x / n, y / n, z / n))
                        };
                        let (u, v) = (unit(*x1, *y1, *z1), unit(*x2, *y2, *z2));
                        let same = match (u, v) {
                            (Some(u), Some(v)) => (u.0 - v.0).abs() < 1e-4 && (u.1 - v.1).abs() < 1e-4 && (u.2 - v.2).abs() < 1e-4,
                            _ => true,
                        };
                        same.then(|| {
                            let (x, y, z) = u.or(v).unwrap_or((0.0, 0.0, 1.0));
                            TransformOp::Rotate3d(x, y, z, l(*a1, *a2))
                        })
                    }
                    // Perspective interpolates as its −1/d entry.
                    (TransformOp::Perspective(d1), TransformOp::Perspective(d2)) => {
                        let inv = l(1.0 / d1.max(1.0), 1.0 / d2.max(1.0));
                        Some(TransformOp::Perspective(if inv <= 0.0 { f32::INFINITY } else { 1.0 / inv }))
                    }
                    (TransformOp::Matrix3d(m1), TransformOp::Matrix3d(m2)) => {
                        Some(TransformOp::Matrix3d(std::array::from_fn(|i| l(m1[i], m2[i]))))
                    }
                    (TransformOp::Scale(x1, y1), TransformOp::Scale(x2, y2)) => Some(TransformOp::Scale(l(*x1, *x2), l(*y1, *y2))),
                    (TransformOp::Skew(x1, y1), TransformOp::Skew(x2, y2)) => Some(TransformOp::Skew(l(*x1, *x2), l(*y1, *y2))),
                    (TransformOp::Translate(x1, y1), TransformOp::Translate(x2, y2)) => {
                        Some(TransformOp::Translate(lerp_lp(x1, x2, k)?, lerp_lp(y1, y2, k)?))
                    }
                    (TransformOp::Matrix(m1), TransformOp::Matrix(m2)) => {
                        Some(TransformOp::Matrix(std::array::from_fn(|i| l(m1[i], m2[i]))))
                    }
                    _ => None,
                })
                .collect()
        })
        .flatten();
    match mixed {
        Some(ops) => ops.into(),
        None if k < 0.5 => a.into(),
        None => b.into(),
    }
}

fn lerp_lp(a: &LengthPercentage, b: &LengthPercentage, k: f32) -> Option<LengthPercentage> {
    let parts = |v: &LengthPercentage| match *v {
        LengthPercentage::Px(px) => Some((px, 0.0)),
        LengthPercentage::Percent(p) => Some((0.0, p)),
        LengthPercentage::Calc { px, percent } => Some((px, percent)),
        LengthPercentage::Expr(_) => None,
    };
    let ((px1, p1), (px2, p2)) = (parts(a)?, parts(b)?);
    let (px, percent) = (px1 + (px2 - px1) * k, p1 + (p2 - p1) * k);
    Some(if percent == 0.0 {
        LengthPercentage::Px(px)
    } else if px == 0.0 {
        LengthPercentage::Percent(percent)
    } else {
        LengthPercentage::Calc { px, percent }
    })
}

/// Writes each touched element's values (animated, else its own) into its
/// fragments.
fn write(f: &mut BoxFragment, touched: &HashSet<NodeId>, values: &HashMap<NodeId, Values>, styles: &StyleMap, changed: &mut bool) {
    if let Some(node) = f.node
        && touched.contains(&node)
        && let Some(own) = styles.get(node)
    {
        let v = values.get(&node);
        let transform = v.and_then(|v| v.transform.clone()).unwrap_or_else(|| Arc::clone(&own.transform));
        let opacity = v.and_then(|v| v.opacity).unwrap_or(own.opacity).clamp(0.0, 1.0);
        if *f.style.transform != *transform || f.style.opacity != opacity {
            let s = Arc::make_mut(&mut f.style);
            s.transform = transform;
            s.opacity = opacity;
            *changed = true;
        }
    }
    for c in &mut f.children {
        if let Fragment::Box(b) = c {
            write(b, touched, values, styles, changed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easings_follow_their_curves() {
        assert!((ease(Easing::Linear, 0.3) - 0.3).abs() < 1e-6);
        assert!((ease(Easing::EASE, 0.5) - 0.8024).abs() < 1e-3, "{}", ease(Easing::EASE, 0.5));
        assert_eq!(ease(Easing::Steps(4, false), 0.3), 0.25);
        assert_eq!(ease(Easing::Steps(1, true), 0.01), 1.0);
        assert_eq!(ease(Easing::Steps(4, false), 1.0), 1.0);
    }

    #[test]
    fn transforms_interpolate_function_by_function() {
        let r = |a: f32| -> Arc<[TransformOp]> { Arc::from([TransformOp::Rotate(a)]) };
        assert_eq!(&*interpolate_transform(r(0.0), r(2.0), 0.25), &[TransformOp::Rotate(0.5)]);
        assert_eq!(&*interpolate_transform(Arc::from([]), r(2.0), 0.5), &[TransformOp::Rotate(1.0)], "none is the identity");
        let padded = interpolate_transform(r(0.0), Arc::from([TransformOp::Rotate(2.0), TransformOp::Scale(3.0, 3.0)]), 0.5);
        assert_eq!(&*padded, &[TransformOp::Rotate(1.0), TransformOp::Scale(2.0, 2.0)], "the shorter list is padded");
        let t = interpolate_transform(
            Arc::from([TransformOp::Translate(LengthPercentage::Px(10.0), LengthPercentage::Px(0.0))]),
            Arc::from([TransformOp::Translate(LengthPercentage::Percent(50.0), LengthPercentage::Px(0.0))]),
            0.5,
        );
        assert_eq!(&*t, &[TransformOp::Translate(LengthPercentage::Calc { px: 5.0, percent: 25.0 }, LengthPercentage::Px(0.0))]);
    }
}
