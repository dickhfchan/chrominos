//! Layout kept from one pass to the next (ADR-0027).
//!
//! A [`LayoutCache`] holds the fragments the last pass made for subtrees of
//! the document, with what each was made from. A pass that finds a subtree
//! unchanged, asked for with the same constraints, takes its fragments and
//! moves them to where they go now instead of laying the subtree out
//! (Blink keeps a `LayoutResult` on each `LayoutBox` for the same reuse,
//! `LayoutBox::CachedLayoutResult`).
//!
//! "Unchanged" is decided by a *print* of each DOM subtree, computed at the
//! start of the pass: a hash of everything the box tree is built from under
//! that node (each element's style, by allocation, which the style cache
//! keeps stable; attributes; text; image sizes; generated content).

use crate::LayoutContext;
use crate::block::{BlockInput, BlockOutput, MarginStrut};
use crate::box_tree::{LayoutBox, LayoutBoxKind, Marker};
use crate::fragment::BoxFragment;
use chrominos_dom::{Document, NodeData, NodeId};
use chrominos_style::{ComputedStyle, StyleMap};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// Subtrees with at most this many nodes are kept whole; larger ones are
/// laid out from their (kept) parts. Each fragment is then copied into the
/// cache once, not once per ancestor.
const WHOLE: u32 = 48;

/// A container of lines has no smaller parts to keep, so it is kept whole
/// up to this many nodes. (A page whose `<body>` holds only inline-level
/// elements is one container of lines: the blocks inside those are kept
/// instead.)
const LINES: u32 = 600;

/// What a layout pass keeps for the next. One per document view.
#[derive(Default)]
pub struct LayoutCache {
    inner: RefCell<Inner>,
}

#[derive(Default)]
struct Inner {
    /// Whether a pass is under way that may use the cache.
    active: bool,
    /// What every layout depends on: the viewport and the fonts.
    key: Option<(u32, u32, usize, u64)>,
    pass: u64,
    /// By node: the subtree's print and its number of nodes.
    prints: Vec<(u64, u32)>,
    /// Boxes that could not be kept (by node, with the print): the next
    /// pass does not try them again, so that their parts are kept.
    refused: HashMap<NodeId, u64>,
    /// How many boxes being laid out now will be kept: nothing inside one
    /// is kept on its own.
    depth: u32,
    blocks: HashMap<NodeId, Vec<Block>>,
    sizes: HashMap<NodeId, Vec<Sizes>>,
    /// The last pass's styles: while they live, no other style can take
    /// the address of one of them.
    keep: Option<StyleMap>,
    reused: usize,
    laid_out: usize,
}

/// What identifies a box, beyond its node's print.
struct Shape {
    style: Arc<ComputedStyle>,
    kind: std::mem::Discriminant<LayoutBoxKind>,
    children: usize,
    marker: Option<Marker>,
    replaced: Option<(u32, u32)>,
}

impl Shape {
    fn of(b: &LayoutBox) -> Self {
        Self {
            style: Arc::clone(&b.style),
            kind: std::mem::discriminant(&b.kind),
            children: b.children.len(),
            marker: b.marker.clone(),
            replaced: b.replaced.map(|(w, h)| (w.to_bits(), h.to_bits())),
        }
    }

    fn is(&self, b: &LayoutBox) -> bool {
        let o = Self::of(b);
        Arc::ptr_eq(&self.style, &o.style)
            && self.kind == o.kind
            && self.children == o.children
            && self.marker == o.marker
            && self.replaced == o.replaced
    }
}

/// One kept layout of a block-level box.
struct Block {
    used: u64,
    print: u64,
    shape: Shape,
    /// The constraints, less the position.
    given: [u64; 6],
    /// Where it was laid out: the containing block's left edge and the
    /// cursor.
    at: (f32, f32),
    fragment: BoxFragment,
    end_strut: MarginStrut,
    collapsed_through: bool,
    first_baseline: Option<f32>,
    last_baseline: Option<f32>,
}

/// A box's kept min- and max-content widths.
struct Sizes {
    used: u64,
    print: u64,
    shape: Shape,
    sizes: (f32, f32),
}

fn fnv(h: u64, bytes: &[u8]) -> u64 {
    chrominos_dom::mix(h, bytes)
}

const SEED: u64 = 0xcbf2_9ce4_8422_2325;

fn opt(v: Option<f32>) -> u64 {
    v.map_or(u64::MAX, |v| u64::from(v.to_bits()))
}

/// The constraints of a block layout, less the position (`cb.x`,
/// `cursor_y`): a box laid out with the same ones elsewhere is the same
/// box, moved.
fn given(input: &BlockInput) -> [u64; 6] {
    let flags = u64::from(input.bfc_root) | u64::from(input.natural_height) << 1 | (input.align.map_or(0, |a| a as u64 + 1) << 2);
    [
        u64::from(input.cb.width.to_bits()) | opt(input.cb.height) << 32,
        u64::from(input.incoming.positive.to_bits()) | u64::from(input.incoming.negative.to_bits()) << 32,
        opt(input.width_override),
        opt(input.height_override),
        opt(input.cb.height),
        flags,
    ]
}

impl LayoutCache {
    /// Starts a pass over `doc`: works out what changed since the last.
    pub(crate) fn begin(&self, doc: &Document, styles: &StyleMap, ctx: &LayoutContext<'_>) {
        let mut c = self.inner.borrow_mut();
        let key = (
            ctx.viewport_width.to_bits(),
            ctx.viewport_height.to_bits(),
            std::ptr::from_ref(ctx.fonts) as usize,
            ctx.web_fonts.filter(|w| !w.is_empty()).map_or(0, chrominos_text::WebFonts::id),
        );
        if c.key != Some(key) {
            *c = Inner { key: Some(key), ..Inner::default() };
        }
        c.pass += 1;
        c.depth = 0;
        (c.reused, c.laid_out) = (0, 0);
        c.active = true;
        let ptr = |s: Option<&Arc<ComputedStyle>>| s.map_or(0, |s| Arc::as_ptr(s) as usize).to_le_bytes();
        // Prints follow the tree boxes are built from: the flat tree
        // (CSS Scoping 1 §2.2) when there are shadow trees, so that a
        // host's print covers its shadow tree and a slot's its assigned
        // nodes. Each node with the parent its print goes into.
        let order: Vec<(NodeId, Option<NodeId>)> = if doc.has_shadow_trees() {
            let mut seen = vec![false; doc.len()];
            let mut out = Vec::with_capacity(doc.len());
            let mut stack = vec![(doc.root(), None)];
            while let Some((n, parent)) = stack.pop() {
                if std::mem::replace(&mut seen[n.index()], true) {
                    continue;
                }
                out.push((n, parent));
                stack.extend(doc.flat_children(n).into_iter().rev().map(|k| (k, Some(n))));
            }
            out
        } else {
            doc.descendants(doc.root()).map(|n| (n, doc.node(n).parent())).collect()
        };
        let mut acc: Vec<(u64, u32)> = vec![(SEED, 1); doc.len()];
        c.prints.clear();
        c.prints.resize(doc.len(), (0, 0));
        // Backwards through that order: every node after all of its
        // descendants.
        for &(n, parent) in order.iter().rev() {
            let (mut h, size) = acc[n.index()];
            h = fnv(h, &n.index().to_le_bytes());
            match &doc.node(n).data {
                NodeData::Element(el) => {
                    h = fnv(h, &ptr(styles.get(n)));
                    h = fnv(h, &ptr(styles.placeholder(n)));
                    for after in [false, true] {
                        if let Some(g) = styles.generated(n, after) {
                            h = fnv(fnv(h, &ptr(Some(&g.style))), g.text.as_bytes());
                        }
                    }
                    for a in &el.attributes {
                        h = fnv(fnv(h, a.name.as_bytes()), a.value.as_bytes());
                    }
                    if let Some((w, ht)) = ctx.images.get(&n) {
                        h = fnv(h, &[w.to_bits().to_le_bytes(), ht.to_bits().to_le_bytes()].concat());
                    }
                }
                NodeData::Text(t) => h = fnv(h, t.as_bytes()),
                _ => {}
            }
            c.prints[n.index()] = (h, size);
            if let Some(p) = parent {
                let a = &mut acc[p.index()];
                *a = (fnv(a.0, &h.to_le_bytes()), a.1.saturating_add(size));
            }
        }
    }

    /// Ends the pass: what it did not use is dropped.
    pub(crate) fn end(&self, styles: &StyleMap) {
        let mut c = self.inner.borrow_mut();
        let pass = c.pass;
        c.blocks.retain(|_, v| {
            v.retain(|e| e.used == pass);
            !v.is_empty()
        });
        c.sizes.retain(|_, v| {
            v.retain(|e| e.used == pass);
            !v.is_empty()
        });
        c.keep = c.active.then(|| styles.clone());
        c.active = false;
    }

    /// Boxes the last pass took from the cache, and boxes it laid out to
    /// keep.
    #[must_use]
    pub fn counts(&self) -> (usize, usize) {
        let c = self.inner.borrow();
        (c.reused, c.laid_out)
    }

    /// The node of `b` and its print, if `b`'s layout may be kept: it is
    /// an element's box, not inside a box that is being kept, and either
    /// small or a container of lines (which has no smaller parts to keep).
    fn keeps(&self, b: &LayoutBox) -> Option<(NodeId, u64)> {
        let c = self.inner.borrow();
        if !c.active || c.depth > 0 {
            return None;
        }
        let n = b.node?;
        let &(print, size) = c.prints.get(n.index())?;
        (c.refused.get(&n) != Some(&print) && (size <= WHOLE || (size <= LINES && b.has_inline_children()))).then_some((n, print))
    }

    /// The kept min- and max-content widths of `b`.
    pub(crate) fn sizes(&self, b: &LayoutBox) -> Option<(f32, f32)> {
        let mut c = self.inner.borrow_mut();
        if !c.active {
            return None;
        }
        let n = b.node?;
        let print = c.prints.get(n.index())?.0;
        let pass = c.pass;
        let e = c.sizes.get_mut(&n)?.iter_mut().find(|e| e.print == print && e.shape.is(b))?;
        e.used = pass;
        Some(e.sizes)
    }

    /// Keeps `b`'s min- and max-content widths.
    pub(crate) fn keep_sizes(&self, b: &LayoutBox, sizes: (f32, f32)) {
        let mut c = self.inner.borrow_mut();
        if !c.active {
            return;
        }
        let Some(n) = b.node else { return };
        let Some(&(print, _)) = c.prints.get(n.index()) else { return };
        let used = c.pass;
        c.sizes.entry(n).or_default().push(Sizes { used, print, shape: Shape::of(b), sizes });
    }
}

/// [`crate::block::layout_block_fresh`], or its kept result moved to
/// where `input` puts the box.
pub(crate) fn layout_block<'b>(
    ctx: &LayoutContext<'_>,
    b: &'b LayoutBox,
    input: BlockInput,
    space: &mut crate::float::ExclusionSpace,
) -> BlockOutput<'b> {
    // Floats reach into a box that is not a formatting context of its
    // own, and it may add to them: it is self-contained only if it starts
    // below every float and adds none.
    let floats = space.len();
    let alone = |space: &crate::float::ExclusionSpace, top: f32| input.bfc_root || (space.len() == floats && space.all_above(top));
    // Inside a clamping box every line must be reported (crate::clamp).
    let Some((cache, (n, print))) =
        ctx.cache.filter(|_| input.clearance_y.is_none() && !crate::clamp::counting()).and_then(|c| Some((c, c.keeps(b)?)))
    else {
        return crate::block::layout_block_fresh(ctx, b, input, space);
    };
    let given = given(&input);
    {
        let mut c = cache.inner.borrow_mut();
        let pass = c.pass;
        if let Some(e) = c.blocks.get_mut(&n).and_then(|v| v.iter_mut().find(|e| e.print == print && e.given == given && e.shape.is(b)))
            && alone(space, e.fragment.border_box.y + input.cursor_y - e.at.1)
        {
            e.used = pass;
            let (dx, dy) = (input.cb.x - e.at.0, input.cursor_y - e.at.1);
            let mut fragment = e.fragment.clone();
            if dx != 0.0 || dy != 0.0 {
                fragment.translate(dx, dy);
            }
            let out = BlockOutput {
                fragment,
                end_strut: e.end_strut,
                collapsed_through: e.collapsed_through,
                first_baseline: e.first_baseline.map(|v| v + dy),
                last_baseline: e.last_baseline.map(|v| v + dy),
                oof: Vec::new(),
            };
            c.reused += 1;
            return out;
        }
        c.depth += 1;
    }
    let out = crate::block::layout_block_fresh(ctx, b, input, space);
    let mut c = cache.inner.borrow_mut();
    c.depth -= 1;
    // Out-of-flow descendants that are positioned further out belong to
    // this pass's box tree: such a box is laid out again.
    if out.oof.is_empty() && alone(space, out.fragment.border_box.y) {
        let used = c.pass;
        c.laid_out += 1;
        c.blocks.entry(n).or_default().push(Block {
            used,
            print,
            shape: Shape::of(b),
            given,
            at: (input.cb.x, input.cursor_y),
            fragment: out.fragment.clone(),
            end_strut: out.end_strut,
            collapsed_through: out.collapsed_through,
            first_baseline: out.first_baseline,
            last_baseline: out.last_baseline,
        });
    } else {
        c.refused.insert(n, print);
    }
    out
}
