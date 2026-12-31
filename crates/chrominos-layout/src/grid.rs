//! Grid layout (CSS Grid Layout 1, [ADR-0017]; Blink's
//! `GridLayoutAlgorithm`).
//!
//! Per grid container:
//!
//! 1. The explicit grid: template tracks, `repeat(auto-fill | auto-fit)`
//!    expanded against the container's size, line names, and the lines
//!    `grid-template-areas` implies (§7).
//! 2. Placement (§8.5): definite positions, then items locked to a row
//!    (column with `grid-auto-flow: column`), then the rest by the
//!    auto-placement cursor, sparse or dense. Implicit tracks are added as
//!    needed, before the explicit grid too.
//! 3. Track sizing (§11), columns then rows: base sizes and growth limits,
//!    intrinsic contributions by increasing span, maximising, `fr`
//!    expansion and `auto` stretching. Row contributions come from laying
//!    the items out at their column areas' widths.
//! 4. Alignment (§10): `justify-content`/`align-content` between tracks,
//!    then each item in its area by `justify-self`/`align-self` (or the
//!    container's `-items`), auto margins first.
//!
//! [ADR-0017]: ../../../docs/adr/0017-grid-layout.md

use crate::LayoutContext;
use crate::block::{self, BlockInput, BlockOutput, ContainingBlock};
use crate::box_tree::LayoutBox;
use crate::flex::{Distribution, distribute};
use crate::float::ExclusionSpace;
use crate::fragment::Fragment;
use crate::positioned::{self, OofCandidate};
use crate::replaced;
use chrominos_css::grid::{Breadth, GridLine};
use chrominos_css::properties::BoxSizing;
use chrominos_style::{ComputedStyle, ContentAlignment, GridTrackList, GridTrackSize, ItemAlignment, LengthPercentage};

/// The grid container's content box, as known before its items are laid
/// out.
pub(crate) struct GridInput {
    /// Content-box left edge.
    pub x: f32,
    /// Content-box top edge.
    pub y: f32,
    /// Content-box width (always definite).
    pub width: f32,
    /// Content-box height, if definite.
    pub height: Option<f32>,
    /// Minimum content-box height.
    pub min_height: f32,
    /// Maximum content-box height.
    pub max_height: Option<f32>,
}

/// Laid-out grid items.
pub(crate) struct GridOutput<'b> {
    pub fragments: Vec<Fragment>,
    /// The content height the rows need (before the container's own
    /// min/max clamping).
    pub content_height: f32,
    pub first_baseline: Option<f32>,
    pub oof: Vec<OofCandidate<'b>>,
}

/// A track sizing function with lengths resolved.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sz {
    Fixed(f32),
    Fr(f32),
    Auto,
    MinContent,
    MaxContent,
}

impl Sz {
    fn is_intrinsic(self) -> bool {
        matches!(self, Self::Auto | Self::MinContent | Self::MaxContent)
    }
}

#[derive(Clone, Debug)]
struct Track {
    min: Sz,
    max: Sz,
    fit_content: Option<f32>,
    base: f32,
    limit: f32,
    /// An empty `auto-fit` repetition: sized 0, its gutters collapse.
    collapsed: bool,
}

impl Track {
    fn new(t: &GridTrackSize, basis: Option<f32>) -> Self {
        let res = |b: &Breadth<LengthPercentage>, is_min: bool| match b {
            Breadth::Length(l) => match (l, basis) {
                (LengthPercentage::Px(v), _) => Sz::Fixed(*v),
                (l, Some(basis)) => Sz::Fixed(l.resolve(basis)),
                // A percentage of an indefinite size behaves as `auto`.
                (_, None) => Sz::Auto,
            },
            Breadth::Fr(v) if !is_min => Sz::Fr(*v),
            Breadth::Fr(_) | Breadth::Auto => Sz::Auto,
            Breadth::MinContent => Sz::MinContent,
            Breadth::MaxContent => Sz::MaxContent,
        };
        let fit_content = t.fit_content.and_then(|l| match (l, basis) {
            (LengthPercentage::Px(v), _) => Some(v),
            (l, Some(b)) => Some(l.resolve(b)),
            (_, None) => None,
        });
        Self { min: res(&t.min, true), max: res(&t.max, false), fit_content, base: 0.0, limit: f32::INFINITY, collapsed: false }
    }

    fn flex(&self) -> Option<f32> {
        match self.max {
            Sz::Fr(v) => Some(v),
            _ => None,
        }
    }
}

/// One axis of the explicit grid.
struct Explicit {
    tracks: Vec<GridTrackSize>,
    /// Names per line, `tracks.len() + 1` entries.
    names: Vec<Vec<String>>,
    /// The tracks of an `auto-fit` repetition: `(first, count)`.
    auto_fit: Option<(usize, usize)>,
}

impl Explicit {
    fn lines(&self) -> i32 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
        let n = self.tracks.len() as i32 + 1;
        n
    }

    /// The 1-based numbers of the lines named `name`.
    fn named(&self, name: &str) -> Vec<i32> {
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
        self.names.iter().enumerate().filter(|(_, n)| n.iter().any(|m| m == name)).map(|(i, _)| i as i32 + 1).collect()
    }
}

/// The size a track counts as when fitting `auto-fill` repetitions
/// (§7.2.3.2): its fixed max, else its fixed min.
fn repeat_size(t: &GridTrackSize, basis: Option<f32>) -> f32 {
    let tr = Track::new(t, basis);
    match (tr.max, tr.min) {
        (Sz::Fixed(v), Sz::Fixed(m)) => v.max(m),
        (Sz::Fixed(v), _) | (_, Sz::Fixed(v)) => v,
        _ => 0.0,
    }
}

/// Builds one axis of the explicit grid. `avail`/`max_avail` size
/// `auto-fill` repetitions; `area_tracks` is how many tracks the template
/// areas need on this axis and `area_lines` the names they add.
fn explicit(
    list: &GridTrackList,
    avail: Option<f32>,
    max_avail: Option<f32>,
    min_avail: f32,
    gap: f32,
    area_tracks: usize,
    area_lines: &[(String, i32, i32)],
) -> Explicit {
    let mut tracks = list.tracks.clone();
    let mut names: Vec<Vec<String>> = if list.line_names.is_empty() { vec![Vec::new(); tracks.len() + 1] } else { list.line_names.clone() };
    let mut auto_fit = None;
    if let Some(r) = &list.auto_repeat {
        // How many repetitions fit (at least one).
        let space = avail.or(max_avail);
        let fixed: f32 = tracks.iter().map(|t| repeat_size(t, avail)).sum::<f32>();
        let one: f32 = r.tracks.iter().map(|t| repeat_size(t, avail)).sum::<f32>();
        let per = one + gap * r.tracks.len() as f32;
        let others = fixed + gap * tracks.len() as f32;
        let count = match space {
            Some(s) if per > 0.0 => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let n = ((s - others + gap) / per).floor().max(1.0) as usize;
                n
            }
            None if per > 0.0 && min_avail > 0.0 => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let n = ((min_avail - others + gap) / per).ceil().max(1.0) as usize;
                n
            }
            _ => 1,
        }
        .min(1000);
        let at = r.at.min(tracks.len());
        let mut rep_tracks = Vec::new();
        let mut rep_names: Vec<Vec<String>> = vec![Vec::new()];
        for _ in 0..count {
            if let Some(l) = rep_names.last_mut() {
                l.extend(r.line_names[0].iter().cloned());
            }
            rep_tracks.extend(r.tracks.iter().cloned());
            rep_names.extend(r.line_names[1..].iter().cloned());
        }
        if r.fit {
            auto_fit = Some((at, rep_tracks.len()));
        }
        // Splice the repetitions in at line `at`.
        let tail_tracks = tracks.split_off(at);
        let tail_names = names.split_off(at + 1);
        let mut at_names = names.pop().unwrap_or_default();
        at_names.extend(rep_names[0].iter().cloned());
        names.push(at_names);
        names.extend(rep_names[1..rep_names.len() - 1].iter().cloned());
        let mut last = rep_names.last().cloned().unwrap_or_default();
        let mut tail_names = tail_names;
        if let Some(first) = tail_names.first() {
            last.extend(first.iter().cloned());
            tail_names.remove(0);
        }
        names.push(last);
        names.extend(tail_names);
        tracks.extend(rep_tracks);
        tracks.extend(tail_tracks);
        if names.len() != tracks.len() + 1 {
            names.resize(tracks.len() + 1, Vec::new());
        }
    }
    // Areas can make the explicit grid larger than the template.
    while tracks.len() < area_tracks {
        tracks.push(GridTrackSize::auto());
        names.push(Vec::new());
    }
    for (name, start, end) in area_lines {
        #[allow(clippy::cast_sign_loss)]
        for (line, suffix) in [(*start, "-start"), (*end, "-end")] {
            if let Some(n) = names.get_mut((line - 1) as usize) {
                n.push(format!("{name}{suffix}"));
            }
        }
    }
    Explicit { tracks, names, auto_fit }
}

/// Resolves a placement line to a 1-based line number (possibly outside
/// the explicit grid), or `None` for `auto`/`span`.
fn resolve_line(l: &GridLine, is_start: bool, ex: &Explicit) -> Option<i32> {
    let lines = ex.lines();
    let named = |name: &str, n: i32| -> i32 {
        let found = ex.named(name);
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
        let k = found.len() as i32;
        if n > 0 {
            // Every implicit line counts as having the name (§8.3.1).
            if n <= k { found[(n - 1) as usize] } else { lines + (n - k) }
        } else if -n <= k {
            found[(k + n) as usize]
        } else {
            1 - (-n - k)
        }
    };
    match l {
        GridLine::Auto | GridLine::Span(..) => None,
        GridLine::Line(n, None) => Some(if *n > 0 { *n } else { lines + 1 + n }),
        GridLine::Line(n, Some(name)) => Some(named(name, *n)),
        GridLine::Ident(name) => {
            let suffixed = format!("{name}{}", if is_start { "-start" } else { "-end" });
            Some(ex.named(&suffixed).first().copied().unwrap_or_else(|| named(name, 1)))
        }
    }
}

/// An item's position on one axis: definite start line (1-based) and span.
fn resolve_pair(start: &GridLine, end: &GridLine, ex: &Explicit) -> (Option<i32>, i32) {
    let span_of = |l: &GridLine| match l {
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
        GridLine::Span(n, _) => Some((*n).min(1000) as i32),
        _ => None,
    };
    match (resolve_line(start, true, ex), resolve_line(end, false, ex)) {
        (Some(s), Some(e)) => {
            let (s, e) = if e == s { (s, s + 1) } else { (s.min(e), s.max(e)) };
            (Some(s), e - s)
        }
        (Some(s), None) => (Some(s), span_of(end).unwrap_or(1)),
        (None, Some(e)) => {
            let n = span_of(start).unwrap_or(1);
            (Some(e - n), n)
        }
        (None, None) => (None, span_of(start).or_else(|| span_of(end)).unwrap_or(1)),
    }
}

/// Cells taken by placed items, `[row][column]`, growing as needed.
#[derive(Default)]
struct Occupancy(Vec<Vec<bool>>);

impl Occupancy {
    fn free(&self, a: usize, b: usize, sa: usize, sb: usize) -> bool {
        (a..a + sa).all(|r| (b..b + sb).all(|c| !self.0.get(r).and_then(|row| row.get(c)).copied().unwrap_or(false)))
    }

    fn take(&mut self, a: usize, b: usize, sa: usize, sb: usize) {
        for r in a..a + sa {
            if self.0.len() <= r {
                self.0.resize(r + 1, Vec::new());
            }
            let row = &mut self.0[r];
            if row.len() < b + sb {
                row.resize(b + sb, false);
            }
            row[b..b + sb].fill(true);
        }
    }
}

/// A placed item: zero-based track ranges `[start, end)` per axis.
#[derive(Clone, Copy, Debug, Default)]
struct Area {
    rows: (usize, usize),
    cols: (usize, usize),
}

/// Places the items (§8.5). Returns their areas and the number of tracks
/// before the explicit grid on each axis (`[rows, columns]`).
fn place(items: &[&LayoutBox], cs: &ComputedStyle, rows: &Explicit, cols: &Explicit) -> (Vec<Area>, [usize; 2]) {
    let flow = cs.grid_auto_flow;
    // Per item, per axis (`a` = the axis the cursor advances along last:
    // rows for row flow, columns for column flow).
    let spec: Vec<[(Option<i32>, i32); 2]> = items
        .iter()
        .map(|it| {
            let p = &it.style.grid_placement;
            let r = resolve_pair(&p[0], &p[2], rows);
            let c = resolve_pair(&p[1], &p[3], cols);
            if flow.column { [c, r] } else { [r, c] }
        })
        .collect();
    // Implicit tracks before line 1.
    let mut before = [0i32; 2];
    for s in &spec {
        for ax in 0..2 {
            if let (Some(start), _) = s[ax] {
                before[ax] = before[ax].max(1 - start);
            }
        }
    }
    #[allow(clippy::cast_sign_loss)]
    let idx = |ax: usize, line: i32| (line - 1 + before[ax]) as usize;
    #[allow(clippy::cast_sign_loss)]
    let span = |n: i32| n.max(1) as usize;
    let ex_b = if flow.column { rows } else { cols };
    #[allow(clippy::cast_sign_loss)]
    let explicit_b = ex_b.tracks.len() + before[1] as usize;

    let mut occ = Occupancy::default();
    let mut placed: Vec<Option<(usize, usize, usize, usize)>> = vec![None; items.len()];
    // 1. Definite on both axes.
    for (i, s) in spec.iter().enumerate() {
        if let ((Some(a), sa), (Some(b), sb)) = (s[0], s[1]) {
            let (a, b, sa, sb) = (idx(0, a), idx(1, b), span(sa), span(sb));
            occ.take(a, b, sa, sb);
            placed[i] = Some((a, b, sa, sb));
        }
    }
    // 2. Locked to a definite `a` line.
    let mut row_cursor: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    for (i, s) in spec.iter().enumerate() {
        if let ((Some(a), sa), (None, sb)) = (s[0], s[1]) {
            let (a, sa, sb) = (idx(0, a), span(sa), span(sb));
            let mut b = if flow.dense { 0 } else { row_cursor.get(&a).copied().unwrap_or(0) };
            while !occ.free(a, b, sa, sb) {
                b += 1;
            }
            occ.take(a, b, sa, sb);
            row_cursor.insert(a, b + sb);
            placed[i] = Some((a, b, sa, sb));
        }
    }
    // 3. The implicit grid's extent along `b`.
    let mut count_b = explicit_b;
    for (i, s) in spec.iter().enumerate() {
        count_b = count_b.max(match (placed[i], s[1]) {
            (Some((_, b, _, sb)), _) => b + sb,
            (None, (Some(b), sb)) => idx(1, b) + span(sb),
            (None, (None, sb)) => span(sb),
        });
    }
    // 4. The rest, by the auto-placement cursor.
    let (mut ca, mut cb) = (0usize, 0usize);
    for (i, s) in spec.iter().enumerate() {
        if placed[i].is_some() {
            continue;
        }
        let (sa, sb) = (span(s[0].1), span(s[1].1));
        if flow.dense {
            (ca, cb) = (0, 0);
        }
        if let (Some(b), _) = s[1] {
            let b = idx(1, b);
            if !flow.dense && b < cb {
                ca += 1;
            }
            cb = b;
            while !occ.free(ca, cb, sa, sb) {
                ca += 1;
            }
        } else {
            loop {
                if cb + sb > count_b {
                    ca += 1;
                    cb = 0;
                    continue;
                }
                if occ.free(ca, cb, sa, sb) {
                    break;
                }
                cb += 1;
            }
        }
        occ.take(ca, cb, sa, sb);
        placed[i] = Some((ca, cb, sa, sb));
    }
    let areas = placed
        .into_iter()
        .map(|p| {
            let (a, b, sa, sb) = p.unwrap_or_default();
            if flow.column { Area { rows: (b, b + sb), cols: (a, a + sa) } } else { Area { rows: (a, a + sa), cols: (b, b + sb) } }
        })
        .collect();
    #[allow(clippy::cast_sign_loss)]
    let before = if flow.column { [before[1] as usize, before[0] as usize] } else { [before[0] as usize, before[1] as usize] };
    (areas, before)
}

/// The tracks of one axis: implicit ones before, the explicit grid, and
/// implicit ones after, sized by `auto` (cycling the `grid-auto-*` list
/// forwards after the explicit grid and backwards before it, §7.6).
fn tracks_for(ex: &Explicit, auto: &[GridTrackSize], before: usize, total: usize, basis: Option<f32>) -> Vec<Track> {
    let auto_at = |i: isize| -> &GridTrackSize {
        let n = auto.len() as isize;
        &auto[i.rem_euclid(n.max(1)) as usize]
    };
    let fallback = GridTrackSize::auto();
    (0..total)
        .map(|i| {
            if auto.is_empty() && (i < before || i >= before + ex.tracks.len()) {
                return Track::new(&fallback, basis);
            }
            if i < before {
                #[allow(clippy::cast_possible_wrap)]
                Track::new(auto_at(i as isize - before as isize), basis)
            } else if i - before < ex.tracks.len() {
                Track::new(&ex.tracks[i - before], basis)
            } else {
                #[allow(clippy::cast_possible_wrap)]
                Track::new(auto_at((i - before - ex.tracks.len()) as isize), basis)
            }
        })
        .collect()
}

/// An item's contributions along one axis (outer sizes).
#[derive(Clone, Copy, Debug, Default)]
struct Contribution {
    min_content: f32,
    max_content: f32,
    /// The minimum contribution (§6.6): the outer min size, or the
    /// content-based minimum.
    minimum: f32,
}

/// The available space a track sizing run works against.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Avail {
    Definite(f32),
    MinContent,
    MaxContent,
}

fn gaps(n: usize, gap: f32) -> f32 {
    gap * n.saturating_sub(1) as f32
}

/// Adds `extra` to `tracks` (by index) equally, first up to their growth
/// limits, then (if `beyond`) past them; `planned` collects the increases.
fn spread(tracks: &[Track], which: &[usize], mut extra: f32, of_limit: bool, beyond: bool, planned: &mut [f32]) {
    if which.is_empty() || extra <= 0.0 {
        return;
    }
    let current =
        |i: usize| if of_limit { if tracks[i].limit.is_finite() { tracks[i].limit } else { tracks[i].base } } else { tracks[i].base };
    let mut add = vec![0.0f32; which.len()];
    if !of_limit {
        // Up to the growth limits.
        let mut open: Vec<usize> = (0..which.len()).collect();
        while extra > 0.001 && !open.is_empty() {
            let share = extra / open.len() as f32;
            let mut still = Vec::new();
            for &k in &open {
                let t = &tracks[which[k]];
                let room = (t.limit - t.base - add[k]).max(0.0);
                let d = share.min(room);
                add[k] += d;
                extra -= d;
                if room > share {
                    still.push(k);
                }
            }
            if still.len() == open.len() {
                break;
            }
            open = still;
        }
    }
    if extra > 0.001 && (beyond || of_limit) {
        let share = extra / which.len() as f32;
        for a in &mut add {
            *a += share;
        }
    }
    for (k, &i) in which.iter().enumerate() {
        planned[i] = planned[i].max(current(i) + add[k]);
    }
}

/// The track sizing algorithm (§11.3–11.8) on one axis.
fn size_tracks(tracks: &mut [Track], items: &[((usize, usize), Contribution)], gap: f32, avail: Avail, stretch: bool, min_total: f32) {
    // §11.4 initialise.
    for t in tracks.iter_mut() {
        if t.collapsed {
            t.base = 0.0;
            t.limit = 0.0;
            continue;
        }
        t.base = if let Sz::Fixed(v) = t.min { v } else { 0.0 };
        t.limit = if let Sz::Fixed(v) = t.max { v.max(t.base) } else { f32::INFINITY };
    }
    let crosses_flex = |r: (usize, usize), tracks: &[Track]| (r.0..r.1).any(|i| tracks[i].flex().is_some());

    // §11.5 intrinsic sizes: items not crossing flexible tracks, by span.
    let mut by_span: Vec<&((usize, usize), Contribution)> = items.iter().filter(|(r, _)| r.1 > r.0 && !crosses_flex(*r, tracks)).collect();
    by_span.sort_by_key(|(r, _)| r.1 - r.0);
    let mut k = 0;
    while k < by_span.len() {
        let n = by_span[k].0.1 - by_span[k].0.0;
        let group: Vec<_> = by_span[k..].iter().take_while(|(r, _)| r.1 - r.0 == n).copied().collect();
        k += group.len();
        if n == 1 {
            for ((s, _), c) in &group {
                let t = &mut tracks[*s];
                if t.collapsed {
                    continue;
                }
                let min_c = match t.min {
                    Sz::MinContent => c.min_content,
                    Sz::MaxContent => c.max_content,
                    Sz::Auto => match avail {
                        Avail::MinContent => c.min_content.min(c.minimum.max(c.min_content)),
                        _ => c.minimum,
                    },
                    _ => 0.0,
                };
                // The content-based minimum is clamped by a fixed max (§6.6).
                let min_c = if let Sz::Fixed(m) = t.max { if t.min == Sz::Auto { min_c.min(m.max(t.base)) } else { min_c } } else { min_c };
                t.base = t.base.max(min_c);
                let max_c = match t.max {
                    Sz::MinContent => Some(c.min_content),
                    Sz::MaxContent | Sz::Auto => Some(match t.fit_content {
                        Some(f) => c.max_content.min(f.max(c.min_content.min(c.max_content))),
                        None => c.max_content,
                    }),
                    _ => None,
                };
                if let Some(m) = max_c {
                    let m = match t.fit_content {
                        Some(f) => m.min(f).max(t.base),
                        None => m,
                    };
                    t.limit = if t.limit.is_finite() { t.limit.max(m) } else { m };
                }
            }
        } else {
            let mut planned_base: Vec<f32> = tracks.iter().map(|t| t.base).collect();
            let mut planned_limit: Vec<f32> = tracks.iter().map(|t| if t.limit.is_finite() { t.limit } else { -1.0 }).collect();
            for ((s, e), c) in &group {
                let range: Vec<usize> = (*s..*e).filter(|&i| !tracks[i].collapsed).collect();
                let g = gaps(range.len(), gap);
                let intrinsic_min: Vec<usize> = range.iter().copied().filter(|&i| tracks[i].min.is_intrinsic()).collect();
                let want = if intrinsic_min.iter().any(|&i| tracks[i].min == Sz::Auto) { c.minimum } else { c.min_content };
                let have: f32 = range.iter().map(|&i| tracks[i].base).sum::<f32>() + g;
                let beyond: Vec<usize> = intrinsic_min.iter().copied().filter(|&i| tracks[i].max.is_intrinsic()).collect();
                spread(tracks, &intrinsic_min, want - have, false, beyond.is_empty(), &mut planned_base);
                if !beyond.is_empty() {
                    let after: f32 = range.iter().map(|&i| planned_base[i].max(tracks[i].base)).sum::<f32>() + g;
                    spread(tracks, &beyond, want - after, true, true, &mut planned_base);
                }
                let intrinsic_max: Vec<usize> = range.iter().copied().filter(|&i| tracks[i].max.is_intrinsic()).collect();
                let have_l: f32 =
                    range.iter().map(|&i| if tracks[i].limit.is_finite() { tracks[i].limit } else { tracks[i].base }).sum::<f32>() + g;
                spread(tracks, &intrinsic_max, c.max_content - have_l, true, true, &mut planned_limit);
            }
            for (i, t) in tracks.iter_mut().enumerate() {
                t.base = t.base.max(planned_base[i]);
                if planned_limit[i] >= 0.0 {
                    t.limit = if t.limit.is_finite() { t.limit.max(planned_limit[i]) } else { planned_limit[i] };
                }
            }
        }
    }
    // Items crossing flexible tracks feed those with an intrinsic minimum.
    let flexing: Vec<_> = items.iter().filter(|(r, _)| crosses_flex(*r, tracks)).collect();
    for ((s, e), c) in flexing {
        let range: Vec<usize> = (*s..*e).filter(|&i| !tracks[i].collapsed).collect();
        let have: f32 = range.iter().map(|&i| tracks[i].base).sum::<f32>() + gaps(range.len(), gap);
        let flex: Vec<usize> = range.iter().copied().filter(|&i| tracks[i].flex().is_some() && tracks[i].min.is_intrinsic()).collect();
        let total_flex: f32 = flex.iter().map(|&i| tracks[i].flex().unwrap_or(0.0)).sum();
        let extra = c.minimum - have;
        if extra > 0.0 && !flex.is_empty() {
            for &i in &flex {
                let share = if total_flex > 0.0 { tracks[i].flex().unwrap_or(0.0) / total_flex } else { 1.0 / flex.len() as f32 };
                tracks[i].base += extra * share;
            }
        }
    }
    for t in tracks.iter_mut() {
        if !t.limit.is_finite() {
            t.limit = t.base;
        }
        t.limit = t.limit.max(t.base);
    }
    let live = tracks.iter().filter(|t| !t.collapsed).count();
    let used = |tracks: &[Track]| tracks.iter().map(|t| t.base).sum::<f32>() + gaps(live, gap);

    // §11.6 maximise.
    match avail {
        Avail::Definite(a) => {
            let mut free = a - used(tracks);
            let mut open: Vec<usize> = (0..tracks.len()).filter(|&i| tracks[i].limit > tracks[i].base).collect();
            while free > 0.001 && !open.is_empty() {
                let share = free / open.len() as f32;
                let mut still = Vec::new();
                for &i in &open {
                    let d = share.min(tracks[i].limit - tracks[i].base);
                    tracks[i].base += d;
                    free -= d;
                    if tracks[i].limit - tracks[i].base > 0.001 {
                        still.push(i);
                    }
                }
                open = still;
            }
        }
        Avail::MaxContent => {
            for t in tracks.iter_mut() {
                t.base = t.limit;
            }
        }
        Avail::MinContent => {}
    }

    // §11.7 expand flexible tracks.
    if tracks.iter().any(|t| t.flex().is_some()) && avail != Avail::MinContent {
        let all: Vec<usize> = (0..tracks.len()).filter(|&i| !tracks[i].collapsed).collect();
        let mut fr = match avail {
            Avail::Definite(a) => find_fr(tracks, &all, a - gaps(live, gap)),
            _ => {
                let mut fr = 0.0f32;
                for t in tracks.iter().filter(|t| !t.collapsed) {
                    if let Some(f) = t.flex() {
                        fr = fr.max(if f > 1.0 { t.base / f } else { t.base });
                    }
                }
                for ((s, e), c) in items.iter().filter(|(r, _)| crosses_flex(*r, tracks)) {
                    let range: Vec<usize> = (*s..*e).filter(|&i| !tracks[i].collapsed).collect();
                    fr = fr.max(find_fr(tracks, &range, c.max_content - gaps(range.len(), gap)));
                }
                fr
            }
        };
        let total = |fr: f32, tracks: &[Track]| {
            tracks.iter().filter(|t| !t.collapsed).map(|t| t.flex().map_or(t.base, |f| t.base.max(f * fr))).sum::<f32>() + gaps(live, gap)
        };
        // A min-size on the container can make an indefinite axis definite.
        if avail == Avail::MaxContent && total(fr, tracks) < min_total {
            fr = find_fr(tracks, &all, min_total - gaps(live, gap));
        }
        for t in tracks.iter_mut() {
            if let Some(f) = t.flex() {
                t.base = t.base.max(f * fr);
            }
        }
    }

    // §11.8 stretch `auto` tracks.
    if stretch && let Avail::Definite(a) = avail {
        let free = a - used(tracks);
        let autos: Vec<usize> = (0..tracks.len()).filter(|&i| tracks[i].max == Sz::Auto && !tracks[i].collapsed).collect();
        if free > 0.0 && !autos.is_empty() {
            let share = free / autos.len() as f32;
            for i in autos {
                tracks[i].base += share;
            }
        }
    }
}

/// §11.7.1 "find the size of an fr".
fn find_fr(tracks: &[Track], which: &[usize], space: f32) -> f32 {
    let mut inflexible: Vec<bool> = which.iter().map(|&i| tracks[i].flex().is_none()).collect();
    loop {
        let leftover = space - which.iter().zip(&inflexible).filter(|(_, f)| **f).map(|(&i, _)| tracks[i].base).sum::<f32>();
        let flex_sum: f32 = which.iter().zip(&inflexible).filter(|(_, f)| !**f).map(|(&i, _)| tracks[i].flex().unwrap_or(0.0)).sum();
        let hyp = leftover / flex_sum.max(1.0);
        let mut changed = false;
        for (k, &i) in which.iter().enumerate() {
            if !inflexible[k]
                && let Some(f) = tracks[i].flex()
                && f * hyp < tracks[i].base
            {
                inflexible[k] = true;
                changed = true;
            }
        }
        if !changed {
            return hyp.max(0.0);
        }
    }
}

fn to_content(style: &ComputedStyle, v: f32, bp: f32) -> f32 {
    match style.box_sizing {
        BoxSizing::ContentBox => v,
        BoxSizing::BorderBox => (v - bp).max(0.0),
    }
}

/// Horizontal border + padding and margins (auto as 0) of an item.
fn h_extras(s: &ComputedStyle, basis: f32) -> (f32, [Option<f32>; 2]) {
    let bp = s.border_width[1] + s.border_width[3] + s.padding[1].resolve(basis) + s.padding[3].resolve(basis);
    (bp, [s.margin[3].resolve(basis), s.margin[1].resolve(basis)])
}

/// Vertical border + padding and margins (percentages of the inline
/// size, CSS Box 3 §5.3).
fn v_extras(s: &ComputedStyle, basis: f32) -> (f32, [Option<f32>; 2]) {
    let bp = s.border_width[0] + s.border_width[2] + s.padding[0].resolve(basis) + s.padding[2].resolve(basis);
    (bp, [s.margin[0].resolve(basis), s.margin[2].resolve(basis)])
}

fn justify_of(item: &ComputedStyle, cs: &ComputedStyle) -> ItemAlignment {
    match item.justify_self {
        ItemAlignment::Auto => cs.justify_items,
        a => a,
    }
}

fn align_of(item: &ComputedStyle, cs: &ComputedStyle) -> ItemAlignment {
    match item.align_self {
        ItemAlignment::Auto => cs.align_items,
        a => a,
    }
}

/// Whether an item stretches on an axis: `stretch`, or `normal` for a box
/// without a natural aspect ratio (§10.3, §10.4), with an `auto` size and
/// no `auto` margins.
fn stretches(a: ItemAlignment, b: &LayoutBox, size_auto: bool, margins: [Option<f32>; 2]) -> bool {
    let normal_stretches = b.replaced.is_none();
    (a == ItemAlignment::Stretch || (a == ItemAlignment::Normal && normal_stretches))
        && size_auto
        && margins[0].is_some()
        && margins[1].is_some()
}

/// The item's content-box width in an area `area_w` wide.
fn item_width(ctx: &LayoutContext<'_>, b: &LayoutBox, cs: &ComputedStyle, area_w: f32, area_h: Option<f32>) -> f32 {
    let s = &b.style;
    let (bp, m) = h_extras(s, area_w);
    let avail = (area_w - m[0].unwrap_or(0.0) - m[1].unwrap_or(0.0) - bp).max(0.0);
    let mut w = if let Some(v) = s.width.resolve(area_w) {
        to_content(s, v, bp)
    } else if let Some(n) = b.replaced {
        replaced::used_size(s, n, Some(area_w), area_h).0
    } else if stretches(justify_of(s, cs), b, true, m) || s.width_keyword == Some(chrominos_css::properties::SizeKeyword::Stretch) {
        // `width: stretch` fills the area whatever the alignment (CSS
        // Sizing 4 §6.1).
        avail
    } else {
        // Fit-content (shrink-to-fit) width.
        let (min, max) = block::content_sizes(ctx, b);
        max.min(avail).max(min)
    };
    let (min_w, max_w) = block::width_limits(ctx, b, area_w);
    if let Some(m) = max_w.resolve(area_w) {
        w = w.min(to_content(s, m, bp));
    }
    if let Some(m) = min_w.resolve(area_w) {
        w = w.max(to_content(s, m, bp));
    }
    w
}

/// Lays an item out as an independent formatting context at the given
/// content width (and height), with its margin box at (0, 0).
fn layout_item<'b>(
    ctx: &LayoutContext<'_>,
    b: &'b LayoutBox,
    area_w: f32,
    area_h: Option<f32>,
    width: f32,
    height: Option<f32>,
) -> BlockOutput<'b> {
    let height = height.or_else(|| {
        let (nw, nh) = b.replaced?;
        (b.style.height.is_auto() && nw > 0.0).then(|| width * nh / nw)
    });
    let cb = ContainingBlock { x: 0.0, width: area_w, height: area_h };
    let input = BlockInput { cb, bfc_root: true, width_override: Some(width), height_override: height, ..BlockInput::default() };
    block::layout_block(ctx, b, input, &mut ExclusionSpace::default())
}

/// Track start offsets along an axis (content-box relative), after
/// `justify-content`/`align-content` (§10.5) distribute `avail`'s leftover.
fn track_offsets(tracks: &[Track], gap: f32, avail: Option<f32>, align: ContentAlignment) -> Vec<f32> {
    let live = tracks.iter().filter(|t| !t.collapsed).count();
    let total = tracks.iter().map(|t| t.base).sum::<f32>() + gaps(live, gap);
    let (lead, between) = match avail.map(|a| distribute(align, a - total, live, false)) {
        Some(Distribution::Offsets(l, b)) => (l, b),
        _ => (0.0, 0.0),
    };
    let mut pos = lead;
    let mut out = Vec::with_capacity(tracks.len() + 1);
    let mut seen = 0;
    for t in tracks {
        out.push(pos);
        if t.collapsed {
            continue;
        }
        seen += 1;
        pos += t.base;
        if seen < live {
            pos += gap + between;
        }
    }
    out.push(pos);
    out
}

/// The extent of `range` given track offsets (excluding the trailing gap).
fn extent(offsets: &[f32], tracks: &[Track], range: (usize, usize)) -> f32 {
    if range.1 <= range.0 {
        return 0.0;
    }
    let last = range.1 - 1;
    (offsets[last] + tracks[last].base - offsets[range.0]).max(0.0)
}

struct Prepared<'b> {
    items: Vec<&'b LayoutBox>,
    areas: Vec<Area>,
    rows: Vec<Track>,
    cols: Vec<Track>,
    row_gap: f32,
    col_gap: f32,
    /// The explicit grid (rows, columns) and the implicit tracks before
    /// its first line, for placing absolutely positioned children.
    explicit: [Explicit; 2],
    before: [usize; 2],
}

/// Steps 1–2 and the column-axis track sizing, against `avail_w`.
fn prepare<'b>(
    ctx: &LayoutContext<'_>,
    b: &'b LayoutBox,
    width: Avail,
    height: Option<f32>,
    max_height: Option<f32>,
    min_height: f32,
) -> Prepared<'b> {
    let cs = &b.style;
    let w = match width {
        Avail::Definite(w) => Some(w),
        _ => None,
    };
    let col_gap = cs.column_gap.resolve(w.unwrap_or(0.0));
    let row_gap = cs.row_gap.resolve(height.unwrap_or(0.0));
    let mut items: Vec<&'b LayoutBox> = b.children.iter().filter(|c| !c.style.is_absolutely_positioned()).collect();
    items.sort_by_key(|c| c.style.order);

    let (area_rows, area_cols, row_lines, col_lines) = match &cs.grid_template_areas {
        Some(a) => (
            a.rows,
            a.columns,
            a.areas.iter().map(|(n, r)| (n.clone(), r[0], r[1])).collect::<Vec<_>>(),
            a.areas.iter().map(|(n, r)| (n.clone(), r[2], r[3])).collect::<Vec<_>>(),
        ),
        None => (0, 0, Vec::new(), Vec::new()),
    };
    let ex_cols = explicit(&cs.grid_template_columns, w, None, 0.0, col_gap, area_cols, &col_lines);
    let ex_rows = explicit(&cs.grid_template_rows, height, max_height, min_height, row_gap, area_rows, &row_lines);
    let (areas, before) = place(&items, cs, &ex_rows, &ex_cols);
    let n_rows = areas.iter().map(|a| a.rows.1).max().unwrap_or(0).max(ex_rows.tracks.len() + before[0]);
    let n_cols = areas.iter().map(|a| a.cols.1).max().unwrap_or(0).max(ex_cols.tracks.len() + before[1]);
    let mut cols = tracks_for(&ex_cols, &cs.grid_auto_columns, before[1], n_cols, w);
    let mut rows = tracks_for(&ex_rows, &cs.grid_auto_rows, before[0], n_rows, height);
    // Empty `auto-fit` repetitions collapse.
    for (ex, tracks, before, axis_cols) in [(&ex_cols, &mut cols, before[1], true), (&ex_rows, &mut rows, before[0], false)] {
        if let Some((at, n)) = ex.auto_fit {
            for i in before + at..before + at + n {
                let used = areas.iter().any(|a| {
                    let r = if axis_cols { a.cols } else { a.rows };
                    r.0 <= i && i < r.1
                });
                if !used && let Some(t) = tracks.get_mut(i) {
                    t.collapsed = true;
                }
            }
        }
    }

    // Column sizing: min/max-content contributions.
    let contribs: Vec<((usize, usize), Contribution)> = items
        .iter()
        .zip(&areas)
        .map(|(it, a)| {
            let (min_c, max_c) = block::contribution(ctx, it);
            let s = &it.style;
            let (bp, m) = h_extras(s, 0.0);
            let outer = bp + m[0].unwrap_or(0.0) + m[1].unwrap_or(0.0);
            let min_w = block::width_limits(ctx, it, 0.0).0;
            let minimum = match min_w.resolve(0.0) {
                Some(v) if !min_w.is_auto() => to_content(s, v, bp) + outer,
                // Scroll containers have no content-based minimum (§6.6).
                _ if s.is_scroll_container() => outer,
                _ => min_c,
            };
            (a.cols, Contribution { min_content: min_c, max_content: max_c, minimum })
        })
        .collect();
    let stretch = matches!(cs.justify_content, ContentAlignment::Normal | ContentAlignment::Stretch);
    size_tracks(&mut cols, &contribs, col_gap, width, stretch, 0.0);
    Prepared { items, areas, rows, cols, row_gap, col_gap, explicit: [ex_rows, ex_cols], before }
}

/// Runs grid layout for the children of `b`.
pub(crate) fn layout<'b>(ctx: &LayoutContext<'_>, b: &'b LayoutBox, input: &GridInput) -> GridOutput<'b> {
    let cs = &b.style;
    let mut oof = Vec::new();
    let mut in_flow = 0;
    for c in &b.children {
        if c.style.is_absolutely_positioned() {
            oof.push(OofCandidate { b: c, static_pos: (input.x, input.y), parent: None, index: in_flow, align: None, area: None });
        } else {
            in_flow += 1;
        }
    }
    let Prepared { items, areas, mut rows, cols, row_gap, col_gap, explicit, before } =
        prepare(ctx, b, Avail::Definite(input.width), input.height, input.max_height, input.min_height);
    let col_off = track_offsets(&cols, col_gap, Some(input.width), cs.justify_content);

    // Row sizing: each item's outer height at its column area's width.
    let mut measured: Vec<Option<BlockOutput<'b>>> = Vec::with_capacity(items.len());
    let contribs: Vec<((usize, usize), Contribution)> = items
        .iter()
        .zip(&areas)
        .map(|(it, a)| {
            let area_w = extent(&col_off, &cols, a.cols);
            let w = item_width(ctx, it, cs, area_w, None);
            let out = layout_item(ctx, it, area_w, None, w, None);
            let (_, m) = v_extras(&it.style, area_w);
            let h = out.fragment.border_box.height + m[0].unwrap_or(0.0) + m[1].unwrap_or(0.0);
            measured.push(Some(out));
            (a.rows, Contribution { min_content: h, max_content: h, minimum: h })
        })
        .collect();
    let row_avail = input.height.map_or(Avail::MaxContent, Avail::Definite);
    let stretch = matches!(cs.align_content, ContentAlignment::Normal | ContentAlignment::Stretch);
    size_tracks(&mut rows, &contribs, row_gap, row_avail, stretch, input.min_height);
    let live_rows = rows.iter().filter(|t| !t.collapsed).count();
    let rows_total = rows.iter().map(|t| t.base).sum::<f32>() + gaps(live_rows, row_gap);
    let content_height = rows_total;
    // Content alignment uses the final height (min/max clamped).
    let final_h = input.height.unwrap_or_else(|| {
        let mut h = rows_total.max(input.min_height);
        if let Some(m) = input.max_height {
            h = h.min(m).max(input.min_height);
        }
        h
    });
    let row_off = track_offsets(&rows, row_gap, Some(final_h), cs.align_content);

    // Lay the items out in their areas and align them.
    let mut fragments = Vec::with_capacity(items.len());
    let mut first_baseline: Option<(usize, usize, f32)> = None;
    for (k, (it, a)) in items.iter().zip(&areas).enumerate() {
        let s = &it.style;
        let area_x = input.x + col_off[a.cols.0];
        let area_y = input.y + row_off[a.rows.0];
        let area_w = extent(&col_off, &cols, a.cols);
        let area_h = extent(&row_off, &rows, a.rows);
        let w = item_width(ctx, it, cs, area_w, Some(area_h));
        let (bp_v, mv) = v_extras(s, area_w);
        let (bp_h, mh) = h_extras(s, area_w);
        let stretch_v = stretches(align_of(s, cs), it, s.height.is_auto(), mv);
        let out = if stretch_v {
            let mut h = (area_h - mv[0].unwrap_or(0.0) - mv[1].unwrap_or(0.0) - bp_v).max(0.0);
            if let Some(m) = s.max_height.resolve_opt(Some(area_h)) {
                h = h.min(to_content(s, m, bp_v));
            }
            if let Some(m) = s.min_height.resolve_opt(Some(area_h)) {
                h = h.max(to_content(s, m, bp_v));
            }
            layout_item(ctx, it, area_w, Some(area_h), w, Some(h))
        } else {
            match measured[k].take() {
                // The measuring layout used the same width and no area
                // height: reuse it unless percentages need the height.
                // `height: stretch` needs the area's height.
                Some(o) if s.height.is_auto() && s.size_keywords.height.is_none() && (o.fragment.border_box.width - (w + bp_h)).abs() < 0.01 => o,
                _ => layout_item(ctx, it, area_w, Some(area_h), w, None),
            }
        };
        let mut out = out;
        let bb = out.fragment.border_box;
        // The border box's offset in the area; auto margins take the free
        // space first (§10.2).
        let place = |free: f32, m: [Option<f32>; 2], a: ItemAlignment| -> f32 {
            match (m[0], m[1]) {
                (None, None) => free.max(0.0) / 2.0,
                (None, Some(e)) => (free - e).max(0.0),
                (Some(s), None) => s,
                (Some(s), Some(e)) => match a {
                    ItemAlignment::FlexEnd => free - e,
                    ItemAlignment::Center => s + (free - s - e) / 2.0,
                    _ => s,
                },
            }
        };
        let free_x = area_w - bb.width;
        let free_y = area_h - bb.height;
        let dx_in = place(free_x, mh, justify_of(s, cs));
        let dy_in = place(free_y, mv, align_of(s, cs));
        let (rx, ry) = positioned::relative_offset(s, area_w, Some(area_h));
        let (dx, dy) = (area_x + dx_in - bb.x + rx, area_y + dy_in - bb.y + ry);
        out.fragment.translate(dx, dy);
        positioned::translate_all(&mut out.oof, dx, dy);
        // The first baseline comes from the first row's first item (§10.7).
        let baseline = out.first_baseline.map_or(out.fragment.border_box.bottom(), |v| v + dy) - ry;
        if first_baseline.is_none_or(|(r, c, _)| (a.rows.0, a.cols.0) < (r, c)) {
            first_baseline = Some((a.rows.0, a.cols.0, baseline));
        }
        oof.append(&mut out.oof);
        fragments.push(Fragment::Box(out.fragment));
    }
    // The container's own positioned children (CSS Grid 1 §9.2, as Blink
    // places them): aligned by their self-alignment in the container's
    // padding box when it is their containing block, else in its content
    // box. One with a grid position keeps the content box's start.
    let pad = |i: usize| cs.padding[i].resolve(input.width);
    let whole = input.height.unwrap_or(content_height);
    for c in oof.iter_mut().filter(|c| b.children.iter().any(|k| std::ptr::eq(k, c.b))) {
        let s = &c.b.style;
        let part = |a: ItemAlignment| match a {
            ItemAlignment::Center => 0.5,
            ItemAlignment::FlexEnd => 1.0,
            _ => 0.0,
        };
        if s.grid_placement.iter().any(|l| *l != GridLine::Auto) {
            // With a grid position and the grid as containing block, the
            // containing block is the grid area; an `auto` line is the
            // padding edge (§9.2).
            if !cs.is_positioned() || s.position != chrominos_css::properties::Position::Absolute {
                continue;
            }
            let p = &s.grid_placement;
            let (y0, y1) = abs_lines(&p[0], &p[2], &explicit[0], before[0], &row_off, &rows);
            let (x0, x1) = abs_lines(&p[1], &p[3], &explicit[1], before[1], &col_off, &cols);
            let left = x0.map_or(input.x - pad(3), |v| input.x + v);
            let right = x1.map_or(input.x + input.width + pad(1), |v| input.x + v);
            let top = y0.map_or(input.y - pad(0), |v| input.y + v);
            let bottom = y1.map_or(input.y + whole + pad(2), |v| input.y + v);
            let area = crate::fragment::Rect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0));
            c.static_pos = (area.x, area.y);
            c.align = Some([(area.width, part(justify_of(s, cs))), (area.height, part(align_of(s, cs)))]);
            c.area = Some(area);
            continue;
        }
        let (mut w, mut h) = (input.width, whole);
        if cs.is_positioned() {
            c.static_pos = (input.x - pad(3), input.y - pad(0));
            w += pad(1) + pad(3);
            h += pad(0) + pad(2);
        }
        c.align = Some([(w, part(justify_of(s, cs))), (h, part(align_of(s, cs)))]);
    }
    GridOutput { fragments, content_height, first_baseline: first_baseline.map(|(_, _, b)| b), oof }
}

/// Where the lines of an absolutely positioned child's grid position lie
/// on one axis, from the content box's start; `None` for `auto` and for a
/// line that does not exist (§9.2).
fn abs_lines(
    start: &GridLine,
    end: &GridLine,
    ex: &Explicit,
    before: usize,
    offsets: &[f32],
    tracks: &[Track],
) -> (Option<f32>, Option<f32>) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
    let span = |l: &GridLine| if let GridLine::Span(n, _) = l { Some((*n).min(1000) as i32) } else { None };
    let (mut s, mut e) = (resolve_line(start, true, ex), resolve_line(end, false, ex));
    if let (Some(n), Some(e)) = (span(start), e) {
        s = Some(e - n);
    }
    if let (Some(n), Some(s)) = (span(end), s) {
        e = Some(s + n);
    }
    let at = |line: Option<i32>, is_end: bool| -> Option<f32> {
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
        let i = usize::try_from(line? - 1 + before as i32).ok()?;
        if i > tracks.len() {
            return None;
        }
        // A grid without tracks still has its first line.
        if tracks.is_empty() {
            return Some(0.0);
        }
        // A line has two sides when there is a gap: an area ends before
        // the gap and starts after it.
        Some(if (is_end && i > 0) || i == tracks.len() { offsets[i - 1] + tracks[i - 1].base } else { offsets[i] })
    };
    (at(s, false), at(e, true))
}

/// Min-/max-content widths of a grid container's content box (§12.1):
/// the column tracks sized under each constraint.
pub(crate) fn intrinsic(ctx: &LayoutContext<'_>, b: &LayoutBox) -> (f32, f32) {
    let sum = |p: &Prepared<'_>| {
        let live = p.cols.iter().filter(|t| !t.collapsed).count();
        p.cols.iter().map(|t| t.base).sum::<f32>() + gaps(live, p.col_gap)
    };
    let min = sum(&prepare(ctx, b, Avail::MinContent, None, None, 0.0));
    let max = sum(&prepare(ctx, b, Avail::MaxContent, None, None, 0.0));
    (min, max.max(min))
}
