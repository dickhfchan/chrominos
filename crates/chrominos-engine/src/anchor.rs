//! Scroll anchoring for the viewport (CSS Scroll Anchoring 1): when the
//! content above what the user is looking at changes height, the scroll
//! offset moves with it, so what was in view stays where it was.
//!
//! Before a layout an anchor is chosen from the old one (§2.2): the first
//! box, in tree order, that is in view, as deep as one can be found. After
//! the layout the viewport scrolls by however far that box moved, unless
//! the page itself moved it (§2.3's suppression triggers: a change to the
//! position, insets, margins, padding, sizes or transform of the anchor or
//! of a box around it).

use chrominos_dom::NodeId;
use chrominos_layout::{BoxFragment, BoxKind, Fragment};
use chrominos_style::{ComputedStyle, Position};

/// The box the view is held to, from the layout before a change.
pub(crate) struct Anchor {
    node: NodeId,
    /// Its border box's top, in the document.
    top: f32,
    /// The anchor and the boxes around it, innermost first, each with the
    /// properties whose change suppresses the adjustment.
    path: Vec<(NodeId, String)>,
    /// The tops of the boxes of `path`.
    tops: Vec<f32>,
    /// Each box of `path`: its top within the box around it, its width
    /// and its height.
    shapes: Vec<[f32; 3]>,
}

/// The top of each box within the next one out, with its size (`boxes`
/// innermost first).
fn shapes(boxes: &[&BoxFragment]) -> Vec<[f32; 3]> {
    boxes.iter().enumerate().map(|(i, b)| [b.border_box.y - boxes.get(i + 1).map_or(0.0, |p| p.border_box.y), b.border_box.width, b.border_box.height]).collect()
}

impl Anchor {
    /// The anchor's node and where its box began, for the log.
    pub(crate) fn describe(&self) -> (NodeId, f32) {
        (self.node, self.top)
    }
}

/// The properties of §2.3 whose change on the anchor's path suppresses
/// the adjustment.
fn trigger_key(s: &ComputedStyle) -> String {
    format!(
        "{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}",
        s.position,
        s.inset,
        s.margin,
        s.padding,
        s.width,
        s.height,
        s.min_width,
        s.min_height,
        s.max_width,
        s.max_height,
        s.has_transform()
    )
}

/// Whether a box with style `s` and what is in it cannot be anchors
/// (§2.2: `overflow-anchor: none`, and boxes that do not move with the
/// scrolled content).
fn excluded(s: &ComputedStyle) -> bool {
    s.overflow_anchor_none || matches!(s.position, Position::Fixed | Position::Sticky)
}

/// The style a box of the old layout has now (its own if its node has
/// none any more).
pub(crate) type StyleNow<'a> = &'a dyn Fn(&BoxFragment) -> std::sync::Arc<ComputedStyle>;

fn boxes(f: &BoxFragment) -> impl Iterator<Item = &BoxFragment> {
    f.children.iter().filter_map(|c| match c {
        Fragment::Box(b) => Some(b),
        _ => None,
    })
}

/// The anchor among the boxes in `f` for a view from `top` to `bottom`:
/// the first in tree order that is in view, entirely if possible, else the
/// deepest partly in view. `path` holds the boxes around `f`'s children.
fn select<'f>(f: &'f BoxFragment, top: f32, bottom: f32, now: StyleNow<'_>, path: &mut Vec<&'f BoxFragment>) -> Option<&'f BoxFragment> {
    for b in boxes(f) {
        if excluded(&now(b)) {
            continue;
        }
        let bb = b.border_box;
        let candidate = b.node.is_some() && !matches!(b.kind, BoxKind::InlineBox { .. });
        if candidate && bb.height > 0.0 && bb.y >= top && bb.y + bb.height <= bottom {
            path.push(b);
            return Some(b);
        }
        // Boxes that begin above the view or overflow their own box can
        // still hold what is in view. A scroll container's contents move
        // with its own offset: it is an anchor, they are not.
        let inside = !b.style.is_scroll_container();
        path.push(b);
        if inside && let Some(found) = select(b, top, bottom, now, path) {
            return Some(found);
        }
        if candidate && bb.height > 0.0 && bb.y < bottom && bb.y + bb.height > top {
            return Some(b);
        }
        path.pop();
    }
    None
}

impl Anchor {
    /// Chooses the anchor in the layout under `root` (the one before the
    /// change) for a viewport `height` tall scrolled to `scroll_y`. Which
    /// boxes are left out is decided by their styles `now`, after the
    /// change, as Chrome chooses its anchor between the style and the
    /// layout passes. None at the top of the document (§2.2: no anchoring
    /// at offset zero).
    pub(crate) fn choose(root: &BoxFragment, scroll_y: f32, height: f32, now: StyleNow<'_>) -> Option<Self> {
        if scroll_y <= 0.0 {
            return None;
        }
        let mut path = vec![root];
        let found = select(root, scroll_y, scroll_y + height, now, &mut path)?;
        let around: Vec<&BoxFragment> = path.iter().rev().copied().filter(|b| b.node.is_some()).collect();
        Some(Self {
            node: found.node?,
            top: found.border_box.y,
            path: around.iter().filter_map(|b| Some((b.node?, trigger_key(&b.style)))).collect(),
            tops: around.iter().map(|b| b.border_box.y).collect(),
            shapes: shapes(&around),
        })
    }

    /// How far the anchor moved down in the layout under `root`; an error
    /// (why, for the log) when the page moved it itself. An anchor that
    /// has no box any more is stood in for by the nearest box around it
    /// that has one: Chrome lays out between a script's steps and so
    /// rarely loses its anchor to a change that also moved it, while this
    /// compares whole tasks.
    pub(crate) fn moved(&self, root: &BoxFragment) -> Result<f32, &'static str> {
        fn find<'f>(f: &'f BoxFragment, node: NodeId, path: &mut Vec<&'f BoxFragment>) -> bool {
            path.push(f);
            if f.node == Some(node) && !matches!(f.kind, BoxKind::InlineBox { .. }) {
                return true;
            }
            if boxes(f).any(|b| find(b, node, path)) {
                return true;
            }
            path.pop();
            false
        }
        for (k, &(node, _)) in self.path.iter().enumerate() {
            let mut path = Vec::new();
            if !find(root, node, &mut path) {
                continue;
            }
            let around: Vec<&BoxFragment> = path.iter().rev().copied().filter(|b| b.node.is_some()).collect();
            let now: Vec<(NodeId, String)> = around.iter().filter_map(|b| Some((b.node?, trigger_key(&b.style)))).collect();
            let was = &self.path[k..];
            if now.len() != was.len() || now.iter().zip(was).any(|(a, b)| a.0 != b.0) {
                continue; // moved elsewhere in the tree: not the same place
            }
            // A changed property counts when it changed its box. Chrome
            // suppresses on the property alone, but it lays out between a
            // script's steps: a page that records a post's height on it
            // (Facebook's `min-height`) in the task that drops the posts
            // above does not lose the adjustment there, and must not here.
            let shaped = shapes(&around);
            let reshaped = |i: usize| shaped[i].iter().zip(&self.shapes[k + i]).any(|(a, b)| (a - b).abs() >= 0.5);
            if (0..now.len()).any(|i| now[i].1 != was[i].1 && reshaped(i)) {
                return Err("a box on the anchor's path changed position or size properties, and its place or size with them");
            }
            return Ok(path.last().map_or(0.0, |b| b.border_box.y - self.tops[k]));
        }
        Err("the anchor and the boxes around it are gone")
    }
}
