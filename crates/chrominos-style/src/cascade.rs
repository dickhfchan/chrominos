//! The cascade ([CSS Cascade 4 §6]) and computed-value resolution.
//!
//! For each element, in tree order:
//! 1. **Collect** declarations from matching rules (UA sheet, author sheets,
//!    the `style` attribute).
//! 2. **Sort** by origin & importance, then specificity, then source order.
//! 3. **Pick winners** — the last declaration per longhand.
//! 4. **Compute** values in dependency order: font properties first (since
//!    `em` depends on font-size), then `color` (for `currentcolor`), then the
//!    rest.
//!
//! [CSS Cascade 4 §6]: https://www.w3.org/TR/css-cascade-4/#cascading

use crate::computed::{
    ComputedStyle, DEFAULT_FONT_SIZE, DEFAULT_MONOSPACE_FONT_SIZE, LengthPercentage, LengthPercentageAuto, LineHeight, TransformOp,
    VerticalAlign,
};
use crate::dom_adapter::DomElement;
use chrominos_css::hash::FastMap;
use chrominos_css::custom::{CustomValue, contains_var, custom_property_id, resolve_unparsed, substitute};
use chrominos_css::properties::{Display, FontSize, FontWeight, LineHeight as SpecifiedLineHeight, Overflow, PropertyValue};
use chrominos_css::selectors::PseudoElement;
use chrominos_css::values::{self, Color, Length, Rgba};
use chrominos_css::{Declaration, DeclaredValue, MediaEnvironment, MediaQueryList, PropertyId, Specificity, Stylesheet};
use chrominos_dom::{Document, NodeId};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

/// Where a declaration came from; ordering is cascade precedence for
/// *normal* declarations (important ones reverse the origin order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    /// The browser's built-in stylesheet.
    UserAgent,
    /// Page stylesheets and `style` attributes.
    Author,
}

/// Computed styles for a document, indexed by [`NodeId`].
#[derive(Clone, Debug, Default)]
pub struct StyleMap {
    styles: Vec<Option<Arc<ComputedStyle>>>,
    /// `::placeholder` styles of `<input>`/`<textarea>` elements that have
    /// a non-empty `placeholder` attribute.
    placeholders: FastMap<NodeId, Arc<ComputedStyle>>,
    /// `::before` / `::after` boxes, keyed by element and `is_after`.
    generated: FastMap<(NodeId, bool), Generated>,
    /// Elements in `display: none` subtrees, styled only when
    /// [`StyleContext::undisplayed`] asks (`getComputedStyle` reads them;
    /// they generate no boxes, so layout never sees them).
    undisplayed: FastMap<NodeId, Arc<ComputedStyle>>,
    /// Whether any applicable rule is inside `@container`.
    container_queries: bool,
}

/// A `::before` or `::after` pseudo-element that generates a box (its
/// `content` is not `normal`/`none` and its `display` is not `none`).
#[derive(Clone, Debug)]
pub struct Generated {
    /// The pseudo-element's style (inherits from its element).
    pub style: Arc<ComputedStyle>,
    /// Its `content`, evaluated: strings, attribute values and quotes.
    pub text: String,
}

impl StyleMap {
    /// The first node (in tree order) whose styles differ from `other`'s:
    /// its own, its `::placeholder`'s or its generated content's. For
    /// checking a cached pass against a full one (`CHROMINOS_STYLE_CHECK`).
    #[must_use]
    pub fn first_difference(&self, doc: &Document, other: &Self) -> Option<NodeId> {
        fn same(a: Option<&Arc<ComputedStyle>>, b: Option<&Arc<ComputedStyle>>) -> bool {
            match (a, b) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
                (None, None) => true,
                _ => false,
            }
        }
        doc.descendants(doc.root()).find(|&n| {
            let i = n.index();
            !same(self.styles.get(i).and_then(Option::as_ref), other.styles.get(i).and_then(Option::as_ref))
                || !same(self.undisplayed.get(&n), other.undisplayed.get(&n))
                || !same(self.placeholders.get(&n), other.placeholders.get(&n))
                || [false, true].iter().any(|&after| match (self.generated.get(&(n, after)), other.generated.get(&(n, after))) {
                    (Some(a), Some(b)) => a.text != b.text || a.style != b.style,
                    (None, None) => false,
                    _ => true,
                })
        })
    }

    /// Whether the styles depend on `@container` queries, so they must be
    /// recomputed once layout has sized the query containers.
    #[must_use]
    pub fn container_queries(&self) -> bool {
        self.container_queries
    }

    /// The computed style of an element, displayed or not: elements in
    /// `display: none` subtrees only when the map was computed with
    /// [`StyleContext::undisplayed`].
    #[must_use]
    pub fn computed(&self, node: NodeId) -> Option<&Arc<ComputedStyle>> {
        self.get(node).or_else(|| self.undisplayed.get(&node))
    }

    /// The computed style of an element, or `None` for non-elements and
    /// elements inside `display: none` subtrees.
    #[must_use]
    pub fn get(&self, node: NodeId) -> Option<&Arc<ComputedStyle>> {
        self.styles.get(node.index()).and_then(Option::as_ref)
    }

    /// The `::placeholder` style of a text control, if it has a placeholder.
    #[must_use]
    pub fn placeholder(&self, node: NodeId) -> Option<&Arc<ComputedStyle>> {
        self.placeholders.get(&node)
    }

    /// The element's `::before` (or, with `after`, `::after`) box, if any.
    #[must_use]
    pub fn generated(&self, node: NodeId, after: bool) -> Option<&Generated> {
        self.generated.get(&(node, after))
    }
}

/// The user-agent stylesheet, parsed once.
pub fn user_agent_stylesheet() -> &'static Stylesheet {
    static UA: OnceLock<Stylesheet> = OnceLock::new();
    UA.get_or_init(|| Stylesheet::parse(include_str!("ua.css")))
}

/// Inputs to style resolution.
pub struct StyleContext<'a> {
    /// Author stylesheets in document order.
    pub author_sheets: &'a [Arc<Stylesheet>],
    /// Viewport, for media queries and viewport units.
    pub viewport: MediaEnvironment,
    /// Whether scripting is enabled: then `<noscript>` is hidden (HTML
    /// §15.3.1, `noscript { display: none !important }`).
    pub scripting: bool,
    /// Whether to style elements in `display: none` subtrees too, for
    /// [`StyleMap::computed`] (CSSOM's `getComputedStyle`).
    pub undisplayed: bool,
    /// The content-box sizes of query containers from the last layout, for
    /// `@container` rules (CSS Conditional 5 §6). Without a size a
    /// container's queries are unknown (false); the engine lays out and
    /// restyles until the sizes settle ([`StyleMap::container_queries`]).
    pub container_sizes: Option<&'a HashMap<NodeId, (f32, f32)>>,
    /// The `visibility` that running animations give elements now (CSS
    /// Animations 1 §3): above the cascade's, and inherited from there.
    pub animated_visibility: Option<&'a HashMap<NodeId, chrominos_css::properties::Visibility>>,
}

/// A matched declaration with its sort key.
struct Matched<'a> {
    decl: &'a Declaration,
    origin: Origin,
    /// From the `style` attribute (element-attached, CSS Cascade 5 §6.1).
    inline: bool,
    /// Cascade layer rank ([`layer_ranks`]): [`UNLAYERED`] outside layers,
    /// [`HINTS_LAYER`] for presentational hints.
    layer: u32,
    specificity: Specificity,
    order: usize,
    /// From the element's own tree rather than a shadow tree's `:host` or
    /// `::slotted()` rules (CSS Cascade 5 §6.1 "context"): the outer
    /// context wins for normal declarations, the inner for important ones.
    outer: bool,
}

/// The layer rank of rules outside any cascade layer: above every layer.
const UNLAYERED: u32 = u32::MAX;
/// Presentational hints sit below every author layer (as in Blink: a
/// layered `img { height: auto }` overrides `<img height>`).
const HINTS_LAYER: u32 = 0;

impl Matched<'_> {
    /// Cascade sort key (CSS Cascade 5 §6.1): precedence band (origin and
    /// importance), element-attached styles, layer (reversed for
    /// `!important`), specificity, order.
    fn key(&self) -> (u8, bool, bool, u32, Specificity, usize) {
        let band = match (self.origin, self.decl.important) {
            (Origin::UserAgent, false) => 0,
            (Origin::Author, false) => 1,
            (Origin::Author, true) => 2,
            (Origin::UserAgent, true) => 3,
        };
        let layer = if self.decl.important { u32::MAX - self.layer } else { self.layer };
        (band, self.outer != self.decl.important, self.inline, layer, self.specificity, self.order)
    }
}

/// Ranks the cascade layers `names` (full dotted names in order of first
/// declaration) from 1 upwards (CSS Cascade 5 §6.4.3): later layers rank
/// higher, and a layer's own rules outrank its sub-layers, so the ranks
/// come from a post-order walk of the layer tree.
fn layer_ranks(names: impl IntoIterator<Item = Arc<str>>) -> HashMap<Arc<str>, u32> {
    #[derive(Default)]
    struct Node {
        children: Vec<(String, Node)>,
    }
    fn walk(node: &Node, path: &str, next: &mut u32, out: &mut HashMap<Arc<str>, u32>) {
        for (seg, child) in &node.children {
            let full = if path.is_empty() { seg.clone() } else { format!("{path}.{seg}") };
            walk(child, &full, next, out);
            out.insert(full.into(), *next);
            *next += 1;
        }
    }
    let mut root = Node::default();
    for name in names {
        let mut node = &mut root;
        for seg in name.split('.') {
            let i = match node.children.iter().position(|(s, _)| s == seg) {
                Some(i) => i,
                None => {
                    node.children.push((seg.to_owned(), Node::default()));
                    node.children.len() - 1
                }
            };
            node = &mut node.children[i].1;
        }
    }
    let mut out = HashMap::new();
    let mut next = HINTS_LAYER + 1;
    walk(&root, "", &mut next, &mut out);
    out
}

/// A map keyed by property: every element's cascade fills two, and the
/// standard library's keyed SipHash cost a third of style computation
/// (NFR-PERF-12). The keys are small enum values the page does not choose
/// freely, so a multiplicative hash does.
type PropMap<V> = HashMap<PropertyId, V, std::hash::BuildHasherDefault<PropHasher>>;

#[derive(Default)]
struct PropHasher(u64);

impl PropHasher {
    fn add(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl std::hash::Hasher for PropHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.add(u64::from(b));
        }
    }
    fn write_u32(&mut self, v: u32) {
        self.add(u64::from(v));
    }
    fn write_u64(&mut self, v: u64) {
        self.add(v);
    }
    fn write_usize(&mut self, v: usize) {
        self.add(v as u64);
    }
    fn write_isize(&mut self, v: isize) {
        #[allow(clippy::cast_sign_loss)]
        self.add(v as u64);
    }
}

/// Computes styles for every element in `doc`.
#[must_use]
pub fn compute_styles(doc: &Document, ctx: &StyleContext<'_>) -> StyleMap {
    styles(doc, ctx, None)
}

/// [`compute_styles`], reusing what `cache` kept from the last pass for
/// the elements nothing changed for: the same result, sooner.
pub fn compute_styles_cached(doc: &Document, ctx: &StyleContext<'_>, cache: &mut StyleCache) -> StyleMap {
    styles(doc, ctx, Some(cache))
}

/// What one style pass keeps for the next: each element's style with
/// fingerprints of everything it was computed from. An element whose
/// fingerprints are the same in the next pass, under ancestors for which
/// that holds too, gets the same style without matching a selector
/// (Blink restyles only what its invalidation sets mark; this reaches
/// the same elements from the other side, by checking what could have
/// changed an element's style).
#[derive(Default)]
pub struct StyleCache {
    key: Option<CacheKey>,
    /// The index of the document's rules, the same while the key is.
    index: Option<Arc<RuleIndex>>,
    /// Shared: a pass reads them while it changes the cache.
    features: Arc<chrominos_css::ContextFeatures>,
    /// By node index, boxed: a slot per node the document ever made
    /// costs a pointer, and only elements of the last pass hold an entry
    /// (the others are dropped every [`Self::SWEEP`] passes).
    entries: Vec<Option<Box<CacheEntry>>>,
    /// The number of the last pass; an entry counts only if it is from it.
    pass: u64,
    root_font_size: f32,
    /// The custom element names defined at the last pass.
    defined: std::collections::HashSet<String>,
    /// The `:has()` prints of the last pass, by node index.
    has_prints: Vec<Option<HasPrint>>,
    /// Elements the last pass took from the cache.
    pub reused: usize,
    /// Elements the last pass matched and computed.
    pub computed: usize,
}

impl StyleCache {
    /// How many passes the entries of elements a pass did not reach
    /// (removed ones, mostly) are kept at most.
    const SWEEP: u64 = 16;

    /// The [`chrominos_css::selectors::state`] bits the last pass's
    /// stylesheets test (`:hover`, `:focus`, …): a change of any other
    /// changes no style. All of them when the pass kept nothing.
    #[must_use]
    pub fn dynamic_states(&self) -> u8 {
        if self.key.is_some() { self.features.dynamic } else { u8::MAX }
    }
}

/// What every style of a pass depends on.
struct CacheKey {
    sheets: Vec<Arc<Stylesheet>>,
    viewport: MediaEnvironment,
    flags: [bool; 3],
    /// Of the open popovers.
    popovers: u64,
    /// Of the defined custom element names.
    defined: u64,
}

impl CacheKey {
    /// The same rules, and so the same index of them.
    fn same_rules(&self, o: &Self) -> bool {
        self.viewport == o.viewport
            && self.flags == o.flags
            && self.popovers == o.popovers
            && self.sheets.len() == o.sheets.len()
            && self.sheets.iter().zip(&o.sheets).all(|(a, b)| Arc::ptr_eq(a, b))
    }

    fn same(&self, o: &Self) -> bool {
        self.same_rules(o) && self.defined == o.defined
    }

    /// When `new` differs from this key only in sheets added or removed
    /// (the others keeping their order) and in custom elements defined:
    /// the sheets added and removed. Only elements their rules could
    /// match can then have another style (with what inherits from them,
    /// which the parent check catches), as Blink's rule-set invalidation
    /// restyles only those. `None` when anything else changed, or a sheet
    /// added or removed has cascade layers, whose order is shared with
    /// the other sheets.
    fn changed_sheets(&self, new: &Self, media: &dyn Fn(&MediaQueryList) -> bool) -> Option<Vec<Arc<Stylesheet>>> {
        if self.viewport != new.viewport || self.flags != new.flags || self.popovers != new.popovers {
            return None;
        }
        let has = |list: &[Arc<Stylesheet>], s: &Arc<Stylesheet>| list.iter().any(|t| Arc::ptr_eq(t, s));
        let kept_old = self.sheets.iter().filter(|s| has(&new.sheets, s));
        let kept_new = new.sheets.iter().filter(|s| has(&self.sheets, s));
        if !kept_old.zip(kept_new).all(|(a, b)| Arc::ptr_eq(a, b)) {
            return None;
        }
        let changed: Vec<Arc<Stylesheet>> = (self.sheets.iter().filter(|s| !has(&new.sheets, s)))
            .chain(new.sheets.iter().filter(|s| !has(&self.sheets, s)))
            .cloned()
            .collect();
        changed.iter().all(|s| s.layer_names(media).is_empty() && s.style_rules(media).all(|r| r.layer.is_none())).then_some(changed)
    }
}

struct CacheEntry {
    pass: u64,
    /// Of the element's own attributes (and whether it is `:empty`).
    own: u64,
    /// Of what other elements' selectors read on this one.
    shown_to_others: u64,
    /// Of its parent and its place among its siblings.
    place: u64,
    /// Of what the rules that read its place give for the elements below
    /// it ([`place_answers`]).
    place_answers: u64,
    /// The element it is a child of: under another, other ancestors.
    under: Option<NodeId>,
    parent: Option<Arc<ComputedStyle>>,
    /// Of the query containers above it, with their sizes, and its own
    /// size as one (`@container` rules).
    containers: u64,
    own_size: Option<(u32, u32)>,
    /// Whether it is inside a `display: none` subtree.
    undisplayed: bool,
    /// Whether it can take one of [`PAINT_ONLY`]'s values from its parent
    /// (`inherit`, or a `var()` that may become it).
    reads_paint: bool,
    style: Arc<ComputedStyle>,
    /// Whether it generates boxes (its style is in the map proper).
    rendered: bool,
    placeholder: Option<Arc<ComputedStyle>>,
    generated: [Option<Generated>; 2],
    /// What the element and its pseudo-elements matched, for a pass in
    /// which only its parent's style changed.
    matched: Option<Arc<MatchedDecls>>,
}

/// The winning declarations of an element (and of its pseudo-elements),
/// kept from the pass that matched them: while nothing a selector reads
/// changed, a new parent style only needs them computed again (Blink's
/// `MatchedPropertiesCache`). An inherited change at the root (claude.ai
/// sets custom properties on `<html>`) re-matched every element against
/// 29 000 rules: 300 ms a keystroke.
#[derive(Default)]
struct MatchedDecls {
    winners: Vec<(PropertyId, DeclaredValue)>,
    author: Vec<(PropertyId, bool)>,
    placeholder: Option<Vec<(PropertyId, DeclaredValue)>>,
    pseudo: [Option<Vec<(PropertyId, DeclaredValue)>>; 2],
}

fn owned(winners: &PropMap<&DeclaredValue>) -> Vec<(PropertyId, DeclaredValue)> {
    winners.iter().map(|(&id, &v)| (id, v.clone())).collect()
}

fn borrowed(kept: &[(PropertyId, DeclaredValue)]) -> PropMap<&DeclaredValue> {
    kept.iter().map(|(id, v)| (*id, v)).collect()
}

/// Properties that are not inherited and that no element's style reads
/// on its parent but by `inherit`: a parent's change in them alone leaves
/// the styles of its children as they were (Blink restyles children only
/// when what they inherit changed).
const PAINT_ONLY: [PropertyId; 3] = [PropertyId::Opacity, PropertyId::Transform, PropertyId::TransformOrigin];

/// Whether `old` and `new` differ in nothing but [`PAINT_ONLY`]'s values.
fn paint_only_change(old: &ComputedStyle, new: &ComputedStyle) -> bool {
    let mut t = new.clone();
    t.opacity = old.opacity;
    t.transform = Arc::clone(&old.transform);
    t.transform_origin = old.transform_origin;
    t == *old
}

/// Whether the declared values can take one of [`PAINT_ONLY`]'s values
/// from the parent.
fn reads_paint(winners: &PropMap<&DeclaredValue>) -> bool {
    winners.iter().any(|(id, v)| PAINT_ONLY.contains(id) && !matches!(v, DeclaredValue::Value(_) | DeclaredValue::Initial))
}

fn fnv(h: u64, bytes: &[u8]) -> u64 {
    chrominos_dom::mix(h, bytes)
}

const FNV_SEED: u64 = 0xcbf2_9ce4_8422_2325;

fn is_empty_element(doc: &Document, node: NodeId) -> bool {
    doc.children(node).all(|c| match &doc.node(c).data {
        chrominos_dom::NodeData::Element(_) => false,
        chrominos_dom::NodeData::Text(t) => t.is_empty(),
        _ => true,
    })
}

/// The fingerprint of everything an element's own match and style read
/// on the element.
fn own_print(doc: &Document, node: NodeId, el: &chrominos_dom::ElementData, f: Option<&chrominos_css::ContextFeatures>, indices: &crate::SiblingIndices) -> u64 {
    own_print_with(doc, node, el, f, indices, None)
}

fn own_print_with(
    doc: &Document,
    node: NodeId,
    el: &chrominos_dom::ElementData,
    f: Option<&chrominos_css::ContextFeatures>,
    indices: &crate::SiblingIndices,
    memo: Option<(&HasPass, bool)>,
) -> u64 {
    let mut h = fnv(FNV_SEED, el.local_name.as_bytes());
    for a in &el.attributes {
        h = fnv(fnv(h, a.name.as_bytes()), a.value.as_bytes());
    }
    // Selectedness script set on an option, apart from `selected` (the
    // attribute is already in the print).
    let dirty = doc.option_state(node).map_or(0, |(selected, dirty)| 1 + u8::from(selected) + 2 * u8::from(dirty));
    h = fnv(h, &[u8::from(is_empty_element(doc, node)), crate::dom_adapter::interaction_state(doc, node), dirty]);
    f.map_or(h, |f| print_has(h, doc, node, el, f, indices, false, memo))
}

/// The fingerprint of what the selectors with a `:has()` read on an
/// element: its type, its state and the names they mention.
fn print_for_has(doc: &Document, node: NodeId, el: &chrominos_dom::ElementData, reads: &chrominos_css::HasReads) -> u64 {
    // In quirks mode names are compared without case.
    if reads.all || doc.quirks_mode {
        return own_print(doc, node, el, None, &crate::SiblingIndices::default());
    }
    let mut h = fnv(FNV_SEED, el.local_name.as_bytes());
    for a in &el.attributes {
        let name = a.name.as_str();
        if reads.attrs.contains(name) || name.bytes().any(|b| b.is_ascii_uppercase()) || (name == "id" && reads.ids.contains(a.value.as_str())) {
            h = fnv(fnv(h, name.as_bytes()), a.value.as_bytes());
            continue;
        }
        let mut answers = fnv(h, name.as_bytes());
        if reads.answers(name, &a.value, |i| answers = fnv(answers, &i.to_le_bytes())) {
            h = answers;
        }
        if name == "class" {
            for c in a.value.split_ascii_whitespace().filter(|c| reads.classes.contains(*c)) {
                h = fnv(h, c.as_bytes());
            }
        }
    }
    let dirty = doc.option_state(node).map_or(0, |(selected, dirty)| 1 + u8::from(selected) + 2 * u8::from(dirty));
    let state = if reads.states == 0 { 0 } else { crate::dom_adapter::interaction_state(doc, node) & reads.states };
    fnv(h, &[u8::from(is_empty_element(doc, node)), state, dirty])
}

/// Adds to `h` what the `:has()`s that can be tested on the element give:
/// their answers depend on its descendants and later siblings.
fn print_has(
    h: u64,
    doc: &Document,
    node: NodeId,
    el: &chrominos_dom::ElementData,
    f: &chrominos_css::ContextFeatures,
    indices: &crate::SiblingIndices,
    for_others: bool,
    memo: Option<(&HasPass, bool)>,
) -> u64 {
    if f.has.is_empty() {
        return h;
    }
    let fresh = || {
        let mut d = 0u64;
        let names = el.attributes.iter().map(|a| a.name.as_str());
        // Only those that hold, in no order: a sheet added with others
        // disturbs nothing.
        f.has.holding(DomElement::new(doc, node).indexed(indices), names, for_others, |name| {
            d = d.wrapping_add(fnv(FNV_SEED, &name.to_le_bytes()));
        });
        d
    };
    h.wrapping_add(memo.map_or_else(fresh, |(m, clean)| m.print(doc, node, for_others, clean, fresh)))
}

/// What the `:has()`s tested on an element gave in a pass, and the
/// fingerprint of what they could read: its siblings' subtrees (its own
/// among them), which cover the descendants and later siblings an
/// argument reaches and the earlier siblings a selector's other
/// compounds can. With the ancestors unchanged (the pass's `clean`), the
/// same fingerprint gives the same answers: testing each of a large
/// sheet's `:has()`s on every element in every pass cost claude.ai
/// hundreds of milliseconds a keystroke (Blink tests them again only
/// where its invalidation sets say).
#[derive(Clone, Copy)]
struct HasPrint {
    pass: u64,
    key: u64,
    prints: [Option<u64>; 2],
}

/// One pass's [`HasPrint`]s, with the last pass's.
struct HasPass {
    /// By node index: the fold of the element children's subtree prints.
    kids: Vec<u64>,
    memo: std::cell::RefCell<Vec<Option<HasPrint>>>,
    pass: u64,
}

impl HasPass {
    fn new(doc: &Document, reads: &chrominos_css::HasReads, memo: Vec<Option<HasPrint>>, pass: u64) -> Self {
        let mut kids = vec![FNV_SEED; doc.len()];
        let mut sub = vec![0u64; doc.len()];
        let order = doc.shadow_including_descendants(doc.root());
        for &n in order.iter().rev() {
            let Some(el) = doc.node(n).as_element() else { continue };
            let mut k = FNV_SEED;
            for c in doc.children(n) {
                if doc.node(c).as_element().is_some() {
                    k = fnv(k, &sub[c.index()].to_le_bytes());
                }
            }
            kids[n.index()] = k;
            sub[n.index()] = fnv(print_for_has(doc, n, el, reads), &k.to_le_bytes());
        }
        Self { kids, memo: std::cell::RefCell::new(memo), pass }
    }

    fn key(&self, doc: &Document, node: NodeId) -> u64 {
        let around = doc.node(node).parent().map_or(FNV_SEED, |p| self.kids[p.index()]);
        fnv(fnv(around, &node.index().to_le_bytes()), &self.kids[node.index()].to_le_bytes())
    }

    fn print(&self, doc: &Document, node: NodeId, for_others: bool, clean: bool, fresh: impl FnOnce() -> u64) -> u64 {
        let key = self.key(doc, node);
        let k = usize::from(for_others);
        let mut memo = self.memo.borrow_mut();
        if memo.len() < doc.len() {
            memo.resize(doc.len(), None);
        }
        let slot = &mut memo[node.index()];
        let mut entry = match *slot {
            Some(e) if e.key == key && (e.pass == self.pass || (clean && e.pass + 1 == self.pass)) => HasPrint { pass: self.pass, ..e },
            _ => HasPrint { pass: self.pass, key, prints: [None, None] },
        };
        let v = match entry.prints[k] {
            Some(v) => v,
            None => {
                drop(memo);
                let v = fresh();
                memo = self.memo.borrow_mut();
                v
            }
        };
        entry.prints[k] = Some(v);
        memo[node.index()] = Some(entry);
        v
    }
}

/// The fingerprint of what selectors matching *other* elements read on
/// this one (see [`chrominos_css::ContextFeatures`]).
fn print_for_others(
    doc: &Document,
    node: NodeId,
    el: &chrominos_dom::ElementData,
    f: &chrominos_css::ContextFeatures,
    indices: &crate::SiblingIndices,
    memo: Option<(&HasPass, bool)>,
) -> u64 {
    let mut h = fnv(FNV_SEED, el.local_name.as_bytes());
    for a in &el.attributes {
        let name = a.name.as_str();
        let whole = f.attrs.contains(name) || name.bytes().any(|b| b.is_ascii_uppercase());
        if whole || (name == "id" && f.ids.contains(a.value.as_str())) {
            h = fnv(fnv(h, name.as_bytes()), a.value.as_bytes());
        } else if name == "class" {
            for c in a.value.split_ascii_whitespace().filter(|c| f.classes.contains(*c)) {
                h = fnv(h, c.as_bytes());
            }
        }
    }
    if f.empty {
        h = fnv(h, &[u8::from(is_empty_element(doc, node))]);
    }
    if f.states {
        // Only the states some selector reads on an element like this one.
        let mut mask = f.state_any | f.state_types.get(el.local_name.as_str()).copied().unwrap_or(0);
        if !f.state_ids.is_empty() {
            mask |= el.attr("id").and_then(|id| f.state_ids.get(id)).copied().unwrap_or(0);
        }
        if !f.state_classes.is_empty()
            && let Some(classes) = el.attr("class")
        {
            mask |= classes.split_ascii_whitespace().fold(0, |m, c| m | f.state_classes.get(c).copied().unwrap_or(0));
        }
        if mask != 0 {
            h = fnv(h, &[crate::dom_adapter::interaction_state(doc, node) & mask]);
        }
    }
    print_has(h, doc, node, el, f, indices, true, memo)
}

/// Which of the selectors that read an element's place for the styles of
/// those below it hold (see [`chrominos_css::PlaceFeatures`]).
fn place_answers(doc: &Document, node: NodeId, el: &chrominos_dom::ElementData, f: &chrominos_css::ContextFeatures, indices: &crate::SiblingIndices) -> u64 {
    let mut h = FNV_SEED;
    let names = el.attributes.iter().map(|a| a.name.as_str());
    f.places.holding(DomElement::new(doc, node).indexed(indices), names, |i| h = fnv(h, &i.to_le_bytes()));
    h
}

/// For each of `kids` (the children of `parent`, in order) that is an
/// element: its [`print_for_others`] and the fingerprint of its place,
/// which covers the siblings a selector can reach from it.
fn places(
    doc: &Document,
    parent: NodeId,
    kids: &[NodeId],
    f: &chrominos_css::ContextFeatures,
    indices: &crate::SiblingIndices,
    memo: Option<(&HasPass, bool)>,
) -> Vec<(u64, u64)> {
    let mut out = vec![(0, 0); kids.len()];
    let elements: Vec<usize> = (0..kids.len()).filter(|&i| doc.node(kids[i]).as_element().is_some()).collect();
    let base = fnv(FNV_SEED, &parent.index().to_le_bytes());
    let mut before = base;
    for (at, &i) in elements.iter().enumerate() {
        let kid = kids[i];
        let shown = doc.node(kid).as_element().map_or(0, |el| print_for_others(doc, kid, el, f, indices, memo));
        let mut place = fnv(base, &[u8::from(at == 0), u8::from(at + 1 == elements.len())]);
        if f.siblings || f.nth_forward {
            place = fnv(place, &before.to_le_bytes());
            before = fnv(before, &kid.index().to_le_bytes());
            if f.siblings {
                before = fnv(before, &shown.to_le_bytes());
            }
        }
        out[i] = (shown, place);
    }
    if f.nth_backward {
        let mut after = base;
        for &i in elements.iter().rev() {
            out[i].1 = fnv(out[i].1, &after.to_le_bytes());
            after = fnv(after, &kids[i].index().to_le_bytes());
        }
    }
    out
}

/// `above` (the print of the query containers above `node`) with `node`
/// added if it is one: what `@container` rules can ask of it.
fn with_container(above: u64, node: NodeId, style: &ComputedStyle, ctx: &StyleContext<'_>) -> u64 {
    if style.container_type == chrominos_css::properties::ContainerType::Normal {
        return above;
    }
    let size = ctx.container_sizes.and_then(|s| s.get(&node)).map(|&(w, h)| (w.to_bits(), h.to_bits()));
    fnv(
        above,
        format!("{} {:?} {:?} {} {size:?}", node.index(), style.container_type, style.container_name, style.font_size.to_bits()).as_bytes(),
    )
}

fn styles(doc: &Document, ctx: &StyleContext<'_>, mut cache: Option<&mut StyleCache>) -> StyleMap {
    let env = ctx.viewport;
    let media = |q: &MediaQueryList| q.matches(&env);
    // Flatten applicable rules once: (origin, rule, layer rank).
    let mut rules = Vec::new();
    for r in user_agent_stylesheet().style_rules(&media) {
        rules.push((Origin::UserAgent, r, UNLAYERED));
    }
    if doc.quirks_mode {
        // The table font inheritance quirk (Blink's `quirks.css`).
        static QUIRKS: OnceLock<Stylesheet> = OnceLock::new();
        let sheet = QUIRKS.get_or_init(|| {
            Stylesheet::parse("table { white-space: normal; line-height: normal; font-weight: normal; font-size: medium; font-variant: normal; font-style: normal; text-align: start }")
        });
        for r in sheet.style_rules(&media) {
            rules.push((Origin::UserAgent, r, UNLAYERED));
        }
    }
    if ctx.scripting {
        static SCRIPTING: OnceLock<Stylesheet> = OnceLock::new();
        let sheet = SCRIPTING.get_or_init(|| Stylesheet::parse("noscript { display: none !important }"));
        for r in sheet.style_rules(&media) {
            rules.push((Origin::UserAgent, r, UNLAYERED));
        }
    }
    let ua_rules = rules.len();
    // The document's author sheets, then sheets it adopted.
    let adopted_doc: Vec<Arc<Stylesheet>> = doc.adopted_sheets.get(&doc.root()).map(|t| t.iter().map(|t| parsed_sheet(t)).collect()).unwrap_or_default();
    // Extensions' injected sheets come first: the page's rules win at
    // equal specificity, as in Chrome.
    let injected: Vec<Arc<Stylesheet>> = doc.injected_sheets.iter().map(|t| parsed_sheet(t)).collect();
    let doc_sheets: Vec<&Stylesheet> = injected.iter().chain(ctx.author_sheets.iter()).chain(adopted_doc.iter()).map(|s| &**s).collect();
    push_author_rules(&mut rules, &doc_sheets, &media);
    // What every style of the pass depends on: with the same key as the
    // last pass, the rules are the same and so is their index.
    let mut key = cache.is_some().then(|| {
        // Order-independent: the sets are unordered.
        let mut defined = FNV_SEED;
        for n in &doc.defined_custom_elements {
            defined ^= fnv(FNV_SEED, n.as_bytes());
        }
        let mut popovers = FNV_SEED;
        for n in &doc.open_popovers {
            popovers ^= fnv(1, &n.index().to_le_bytes());
        }
        CacheKey {
            sheets: injected.iter().chain(ctx.author_sheets.iter()).chain(adopted_doc.iter()).cloned().collect(),
            viewport: env,
            flags: [ctx.scripting, ctx.undisplayed, doc.quirks_mode],
            popovers,
            defined,
        }
    });
    let kept_index = match (cache.as_deref(), &key) {
        (Some(c), Some(k)) if c.key.as_ref().is_some_and(|ck| ck.same_rules(k)) => c.index.clone(),
        _ => None,
    };
    let mut scopes = vec![Scope::with(rules, kept_index)];
    // Each shadow tree's `<style>`s and adopted sheets apply only inside
    // it (CSS Scoping 1 §3.1); trees with the same sheets share a scope.
    let shadow_sheets: Vec<(NodeId, Vec<Arc<Stylesheet>>)> = if doc.has_shadow_trees() { shadow_tree_sheets(doc) } else { Vec::new() };
    let mut scope_of: HashMap<NodeId, usize> = HashMap::new();
    scope_of.insert(doc.root(), 0);
    {
        let mut by_sheets: HashMap<Vec<usize>, usize> = HashMap::new();
        for (root, sheets) in &shadow_sheets {
            let key: Vec<usize> = sheets.iter().map(|s| Arc::as_ptr(s) as usize).collect();
            let i = *by_sheets.entry(key).or_insert_with(|| {
                let mut r = scopes[0].rules[..ua_rules].to_vec();
                let refs: Vec<&Stylesheet> = sheets.iter().map(|s| &**s).collect();
                push_author_rules(&mut r, &refs, &media);
                scopes.push(Scope::new(r));
                scopes.len() - 1
            });
            scope_of.insert(*root, i);
        }
    }
    let scope_for = |tree: NodeId| scope_of.get(&tree).copied().unwrap_or(0);

    let any_container_rule = scopes.iter().any(|s| s.rules.iter().any(|(_, r, _)| !r.containers.is_empty()));
    let mut candidates: Vec<u32> = Vec::new();
    let mut map = StyleMap {
        styles: vec![None; doc.len()],
        placeholders: FastMap::default(),
        generated: FastMap::default(),
        undisplayed: FastMap::default(),
        container_queries: any_container_rule,
    };
    let Some(root) = doc.document_element() else { return map };
    let shadows = doc.has_shadow_trees();
    // Sheets added or removed since the last pass, and custom element
    // names defined (or not) since: the styles they can change are
    // recomputed, the others kept.
    let mut changed_sheets: Vec<Arc<Stylesheet>> = Vec::new();
    let mut toggled: std::collections::HashSet<String> = std::collections::HashSet::new();
    // Whether the last pass's [`place_answers`] are of the same rules.
    let mut same_rules = true;
    if let (Some(c), Some(key)) = (cache.as_deref_mut(), key.take()) {
        if !c.key.as_ref().is_some_and(|k| k.same(&key)) {
            same_rules = c.key.as_ref().is_some_and(|k| k.same_rules(&key));
            let mut features = chrominos_css::ContextFeatures::default();
            for (_, rule, _) in &scopes[0].rules {
                for s in &rule.selectors {
                    features.add(s);
                }
            }
            // A table's `cellpadding` and `border` reach its cells
            // (`legacy_hints`).
            features.attrs.extend(["cellpadding", "border"].map(str::to_owned));
            let features = Arc::new(features);
            toggled = c.defined.symmetric_difference(&doc.defined_custom_elements).cloned().collect();
            // Kept only where `:defined` is read on the styled element
            // alone.
            let partial = c.key.as_ref().and_then(|k| k.changed_sheets(&key, &media)).filter(|_| toggled.is_empty() || !features.defined);
            let index = Some(Arc::clone(&scopes[0].index));
            match partial {
                Some(sheets) => {
                    changed_sheets = sheets;
                    // They lack the answers of the new sheets' `:has()`s.
                    if !same_rules {
                        c.has_prints.clear();
                    }
                    (c.key, c.index, c.features) = (Some(key), index, features);
                }
                None => {
                    toggled.clear();
                    *c = StyleCache { key: Some(key), index, features, ..StyleCache::default() };
                }
            }
            c.defined.clone_from(&doc.defined_custom_elements);
        }
        c.entries.resize_with(doc.len().max(c.entries.len()), || None);
        (c.reused, c.computed) = (0, 0);
    }
    let changed_refs: Vec<&Stylesheet> = changed_sheets.iter().map(|s| &**s).collect();
    let mut changed_rules = Vec::new();
    push_author_rules(&mut changed_rules, &changed_refs, &media);
    let changed_index = (!changed_rules.is_empty()).then(|| RuleIndex::new(&changed_rules));
    let mut changed_candidates: Vec<u32> = Vec::new();
    let last_pass = cache.as_ref().map_or(0, |c| c.pass);
    let features = cache.as_deref().map(|c| Arc::clone(&c.features));
    // Set when the root's font size changed: every `rem` with it.
    let mut all_stale = false;
    // Which tree a shadow tree's host is in, recorded on the way down.
    let mut host_tree: HashMap<NodeId, NodeId> = HashMap::new();
    let mut root_font_size = DEFAULT_FONT_SIZE;
    // Iterative DFS over the flat tree carrying the parent style, the
    // root of the node's tree (the document or a shadow root), and the
    // slot it is assigned to. The flag marks elements inside a
    // `display: none` subtree.
    struct Item {
        node: NodeId,
        parent: Option<Arc<ComputedStyle>>,
        undisplayed: bool,
        tree: NodeId,
        slot: Option<NodeId>,
        /// With a cache: [`print_for_others`], the place among the
        /// siblings, and whether every ancestor shows other elements what
        /// it did in the last pass, from the same place.
        shown_to_others: u64,
        place: u64,
        clean: bool,
        /// As `clean`, but a change of the root's font size does not
        /// count: what elements match does not depend on it.
        match_clean: bool,
        /// The print of the query containers above ([`with_container`]).
        containers: u64,
        /// The parent's style of the last pass, when it changed only in
        /// [`PAINT_ONLY`]'s values.
        parent_was: Option<Arc<ComputedStyle>>,
    }
    // The document does not change during the pass.
    let indices = crate::SiblingIndices::default();
    let has_pass = cache.as_deref_mut().filter(|c| !c.features.has.is_empty()).map(|c| HasPass::new(doc, &c.features.has.reads, std::mem::take(&mut c.has_prints), last_pass + 1));
    let has_pass = has_pass.as_ref();
    let mut filters: HashMap<NodeId, chrominos_css::AncestorFilter> = HashMap::new();
    let root_item = {
        let at = cache.as_deref().map(|c| places(doc, doc.root(), &[root], &c.features, &indices, has_pass.map(|m| (m, true)))[0]).unwrap_or_default();
        Item {
            node: root,
            parent: None,
            undisplayed: false,
            tree: doc.root(),
            slot: None,
            shown_to_others: at.0,
            place: at.1,
            clean: true,
            match_clean: true,
            containers: FNV_SEED,
            parent_was: None,
        }
    };
    let mut stack: Vec<Item> = vec![root_item];
    while let Some(Item { node, parent: parent_style, undisplayed, tree, slot, shown_to_others, place, clean, match_clean, containers, parent_was }) = stack.pop() {
        let Some(el) = doc.node(node).as_element() else { continue };
        // What the last pass kept for this element, and whether it holds.
        let animated = ctx.animated_visibility.and_then(|a| a.get(&node)).copied();
        let own = if cache.is_some() {
            let own = own_print_with(doc, node, el, features.as_deref(), &indices, has_pass.map(|m| (m, match_clean)));
            animated.map_or(own, |v| fnv(own, format!("{v:?}").as_bytes()))
        } else {
            0
        };
        let own_size = if any_container_rule {
            ctx.container_sizes.and_then(|s| s.get(&node)).map(|&(w, h)| (w.to_bits(), h.to_bits()))
        } else {
            None
        };
        let kept = cache.as_deref_mut().and_then(|c| c.entries[node.index()].take()).filter(|e| e.pass == last_pass && last_pass > 0);
        // A new place among the siblings is the element's own affair
        // unless some selector reads an ancestor's place, and then while
        // it gives what it gave.
        let same_place = kept.as_ref().is_some_and(|e| e.place == place);
        let child_of = doc.node(node).parent();
        let same_shown = kept.as_ref().is_some_and(|e| e.shown_to_others == shown_to_others && e.under == child_of);
        let answers = match (&features, &kept) {
            (None, _) => 0,
            (Some(_), Some(e)) if match_clean && same_shown && same_place && same_rules => e.place_answers,
            (Some(f), _) => place_answers(doc, node, el, f, &indices),
        };
        let same_context = same_shown
            && (same_place
                || if same_rules {
                    kept.as_ref().is_some_and(|e| e.place_answers == answers)
                } else {
                    let names = el.attributes.iter().map(|a| a.name.as_str());
                    features.as_ref().is_some_and(|f| !f.places.read_on(DomElement::new(doc, node).indexed(&indices), names))
                });
        let kids_clean = clean && !all_stale && same_context;
        let kids_match_clean = match_clean && same_context;
        // Whether the element matches what it matched in the last pass:
        // nothing a selector reads on it, its ancestors or its siblings
        // changed. Its style is then reused if its parent's is too, and
        // else computed again from what it matched.
        let same_matches = kids_match_clean
            // `@container` conditions in `rem` follow the root's font size.
            && !(all_stale && any_container_rule)
            && same_place
            && kept.as_ref().is_some_and(|e| e.own == own && e.containers == containers && e.own_size == own_size && e.undisplayed == undisplayed)
            && !toggled.contains(el.local_name.as_str())
            // Styles are reused only where every dependency is
            // fingerprinted: in a document with shadow trees, for the
            // document's own elements, which no shadow tree's rules can
            // match. A shadow host (`:host`), an element in a shadow tree
            // and one assigned to a slot (`::slotted`) are computed again.
            && (!shadows || (tree == doc.root() && slot.is_none() && doc.shadow_root(node).is_none()))
            && changed_index.as_ref().is_none_or(|ix| {
                ix.candidates(el, &mut changed_candidates);
                let dom_el = DomElement::new(doc, node).indexed(&indices);
                !changed_candidates.iter().any(|&i| changed_rules[i as usize].1.selectors.iter().any(|s| s.matches(dom_el)))
            });
        let reusable = same_matches
            && kids_clean
            && kept.as_ref().is_some_and(|e| match (&e.parent, &parent_style) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || (!e.reads_paint && parent_was.as_ref().is_some_and(|w| Arc::ptr_eq(a, w))),
                _ => false,
            });
        let features = features.as_deref();
        // The flat-tree children, with their tree and slot.
        let own_shadow = if shadows { doc.shadow_root(node) } else { None };
        let children = |stack: &mut Vec<Item>, host_tree: &mut HashMap<NodeId, NodeId>, style: &Arc<ComputedStyle>, undisplayed: bool, was: Option<&Arc<ComputedStyle>>| {
            let push = |stack: &mut Vec<Item>, kids: Vec<NodeId>, tree: NodeId, slot: Option<NodeId>| {
                let at = features.map(|f| places(doc, node, &kids, f, &indices, has_pass.map(|m| (m, kids_match_clean))));
                let containers = if any_container_rule { with_container(containers, node, style, ctx) } else { containers };
                for (i, child) in kids.into_iter().enumerate().rev() {
                    let (shown_to_others, place) = at.as_ref().map_or((0, 0), |v| v[i]);
                    stack.push(Item {
                        node: child,
                        parent: Some(Arc::clone(style)),
                        undisplayed,
                        tree,
                        slot,
                        shown_to_others,
                        place,
                        clean: kids_clean,
                        match_clean: kids_match_clean,
                        containers,
                        parent_was: was.cloned(),
                    });
                }
            };
            if let Some(r) = own_shadow {
                host_tree.insert(r, tree);
                push(stack, doc.children(r).collect(), r, None);
            } else if shadows && el.local_name == "slot" && tree != doc.root() && host_tree.contains_key(&tree) {
                let assigned = doc.assigned_nodes(node);
                if assigned.is_empty() {
                    push(stack, doc.children(node).collect(), tree, None);
                } else {
                    push(stack, assigned, host_tree[&tree], Some(node));
                }
            } else {
                push(stack, doc.children(node).collect(), tree, None);
            }
        };
        if reusable && let Some(mut e) = kept {
            if parent_style.is_none() {
                root_font_size = e.style.font_size;
            }
            if e.rendered {
                map.styles[node.index()] = Some(Arc::clone(&e.style));
                if let Some(p) = &e.placeholder {
                    map.placeholders.insert(node, Arc::clone(p));
                }
                for (after, g) in e.generated.iter().enumerate() {
                    if let Some(g) = g {
                        map.generated.insert((node, after == 1), g.clone());
                    }
                }
                children(&mut stack, &mut host_tree, &e.style, false, None);
            } else if ctx.undisplayed {
                map.undisplayed.insert(node, Arc::clone(&e.style));
                children(&mut stack, &mut host_tree, &e.style, true, None);
            }
            if let Some(c) = cache.as_deref_mut() {
                e.pass = last_pass + 1;
                e.place_answers = answers;
                e.parent.clone_from(&parent_style);
                c.entries[node.index()] = Some(e);
                c.reused += 1;
            }
            continue;
        }
        // The same style as before keeps its allocation, so the children
        // still see the parent they were computed under.
        let (old_style, old_matched) = kept.map_or((None, None), |e| (Some(e.style), e.matched));
        let again = old_matched.filter(|_| same_matches);
        let share = |style: ComputedStyle| match &old_style {
            Some(old) if **old == style => Arc::clone(old),
            _ => Arc::new(style),
        };
        let dom_el = DomElement::new(doc, node).indexed(&indices);
        let under = ancestor_filter(doc, node, &mut filters);
        let scope = &scopes[scope_for(tree)];
        // The rules that reach an element (for a pseudo-element): its own
        // tree's, its shadow tree's `:host` rules, and the `::slotted()`
        // rules of the tree its slot is in.
        let collect = |pseudo: Option<PseudoElement>, candidates: &mut Vec<u32>, holds: &dyn Fn(&chrominos_css::StyleRule) -> bool| {
            let mut matched = Vec::new();
            let matched_ref = &mut matched;
            scope.index.candidates(el, candidates);
            collect_matches(&scope.rules, candidates, &scope.index.offsets, dom_el, pseudo, true, None, Some(&under), matched_ref, holds);
            if let Some(r) = own_shadow {
                let inner = &scopes[scope_for(r)];
                inner.index.candidates(el, candidates);
                candidates.retain(|&i| inner.rules[i as usize].0 == Origin::Author);
                collect_matches(
                    &inner.rules,
                    candidates,
                    &inner.index.offsets,
                    DomElement::featureless_host(doc, node),
                    pseudo,
                    false,
                    None,
                    None,
                    matched_ref,
                    holds,
                );
            }
            if pseudo.is_none()
                && let Some(s) = slot
                && let Some(slot_el) = doc.node(s).as_element()
                && let Some(slot_tree) = doc.containing_shadow_root(s)
            {
                let inner = &scopes[scope_for(slot_tree)];
                inner.index.candidates(slot_el, candidates);
                candidates.retain(|&i| inner.rules[i as usize].0 == Origin::Author);
                collect_matches(
                    &inner.rules,
                    candidates,
                    &inner.index.offsets,
                    DomElement::new(doc, s).indexed(&indices),
                    Some(PseudoElement::Slotted),
                    false,
                    Some(dom_el),
                    None,
                    matched_ref,
                    holds,
                );
            }
            matched
        };

        let hints: Vec<Declaration>;
        let inline: Vec<Declaration>;
        let mut matched: Vec<Matched<'_>>;
        let mut decls = MatchedDecls::default();
        let (winners, author) = if let Some(m) = &again {
            (borrowed(&m.winners), m.author.iter().copied().collect::<PropMap<bool>>())
        } else {
        matched = collect(None, &mut candidates, &|r| containers_hold(r, doc, node, false, &map, ctx, root_font_size));
        let mut order = scopes.iter().map(|s| s.index.total).max().unwrap_or(0);
        // Presentational hints (`<img width=…>`): author origin, below every
        // author rule (HTML §15.3.1, Blink's
        // `CollectStyleForPresentationAttribute`).
        hints = presentational_hints(doc, node, el);
        for decl in &hints {
            matched.push(Matched {
                decl,
                origin: Origin::Author,
                inline: false,
                layer: HINTS_LAYER,
                specificity: Specificity(0, 0, 0),
                order: 0,
                outer: true,
            });
        }
        // The style attribute: author origin, beats any selector.
        inline = el.attr("style").map(chrominos_css::parse_declaration_list).unwrap_or_default();
        for decl in &inline {
            matched.push(Matched {
                decl,
                origin: Origin::Author,
                inline: true,
                layer: UNLAYERED,
                specificity: Specificity(0, 0, 0),
                order,
                outer: true,
            });
            order += 1;
        }
        matched.sort_by_key(Matched::key);

        let mut winners: PropMap<&DeclaredValue> = PropMap::default();
        let mut author: PropMap<bool> = PropMap::default();
        for m in &matched {
            winners.insert(m.decl.property, &m.decl.value);
            author.insert(m.decl.property, m.origin == Origin::Author);
        }
        decls.winners = owned(&winners);
        decls.author = author.iter().map(|(&id, &a)| (id, a)).collect();
        (winners, author)
        };

        let is_root = parent_style.is_none();
        let parent = parent_style.as_deref();
        let mut style = compute(&winners, parent, root_font_size, &env);
        style.own_visibility = style.visibility;
        if let Some(v) = animated {
            style.visibility = v;
        }
        style.flex_or_grid_item = parent.is_some_and(|p| {
            use chrominos_css::properties::Display;
            matches!(
                p.display,
                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid | Display::WebkitBox | Display::WebkitInlineBox
            )
        }) && !matches!(style.position, crate::Position::Absolute | crate::Position::Fixed);
        // Author backgrounds and borders turn off a control's native look
        // (Blink's `LayoutTheme::IsControlStyled`).
        let by_author = |f: fn(PropertyId) -> bool| author.iter().any(|(id, a)| *a && f(*id));
        style.author_background = by_author(|id| matches!(id, PropertyId::BackgroundColor | PropertyId::BackgroundImage));
        style.author_border = by_author(|id| {
            matches!(id, PropertyId::BorderWidth(_) | PropertyId::BorderStyle(_) | PropertyId::BorderColor(_) | PropertyId::BorderRadius(_))
        });
        if is_root {
            root_font_size = style.font_size;
            if let Some(c) = cache.as_deref_mut() {
                all_stale = c.pass > 0 && c.root_font_size.to_bits() != root_font_size.to_bits();
                c.root_font_size = root_font_size;
            }
            // The root element is always blockified (CSS Display 3 §2.7).
            style.display = blockify(style.display);
        }
        if undisplayed || style.display == Display::None {
            // No styles in the map for the subtree: it generates no boxes.
            let style = share(style);
            if ctx.undisplayed {
                map.undisplayed.insert(node, Arc::clone(&style));
                children(&mut stack, &mut host_tree, &style, true, None);
            }
            if let Some(c) = cache.as_deref_mut() {
                c.entries[node.index()] = Some(Box::new(CacheEntry {
                    pass: last_pass + 1,
                    own,
                    shown_to_others,
                    place,
                    place_answers: answers,
                    under: child_of,
                    parent: parent_style,
                    containers,
                    own_size,
                    undisplayed,
                    reads_paint: reads_paint(&winners),
                    style,
                    rendered: false,
                    placeholder: None,
                    generated: [None, None],
                    matched: Some(again.unwrap_or_else(|| Arc::new(decls))),
                }));
                c.computed += 1;
            }
            continue;
        }
        let style = share(style);
        // Children may keep their styles under a parent whose change
        // they do not inherit.
        let was = old_style.as_ref().filter(|old| !Arc::ptr_eq(old, &style) && paint_only_change(old, &style)).cloned();
        let mut entry = CacheEntry {
            pass: last_pass + 1,
            own,
            shown_to_others,
            place,
            place_answers: answers,
            under: child_of,
            parent: parent_style.clone(),
            containers,
            own_size,
            undisplayed,
            reads_paint: reads_paint(&winners),
            style: Arc::clone(&style),
            rendered: true,
            placeholder: None,
            generated: [None, None],
            matched: None,
        };
        map.styles[node.index()] = Some(Arc::clone(&style));
        if matches!(el.local_name.as_str(), "input" | "textarea") && el.attr("placeholder").is_some_and(|p| !p.is_empty()) {
            let ph = if let Some(m) = again.as_ref().and_then(|m| m.placeholder.as_ref()) {
                compute(&borrowed(m), Some(&style), root_font_size, &env)
            } else {
                let mut matched = collect(Some(PseudoElement::Placeholder), &mut candidates, &|r| {
                    containers_hold(r, doc, node, true, &map, ctx, root_font_size)
                });
                matched.sort_by_key(Matched::key);
                let winners: PropMap<&DeclaredValue> = matched.iter().map(|m| (m.decl.property, &m.decl.value)).collect();
                decls.placeholder = Some(owned(&winners));
                compute(&winners, Some(&style), root_font_size, &env)
            };
            let ph = Arc::new(ph);
            entry.placeholder = Some(Arc::clone(&ph));
            map.placeholders.insert(node, ph);
        }
        // CSS Pseudo 4 §2.1: `::before`/`::after` on elements that can have
        // children (replaced elements and void controls do not get them).
        if !matches!(
            el.local_name.as_str(),
            "img" | "input" | "textarea" | "select" | "br" | "hr" | "video" | "audio" | "iframe" | "canvas" | "object" | "embed"
        ) {
            for (after, pseudo) in [(false, PseudoElement::Before), (true, PseudoElement::After)] {
                let ps = if let Some(m) = &again {
                    let Some(kept) = &m.pseudo[usize::from(after)] else { continue };
                    compute(&borrowed(kept), Some(&style), root_font_size, &env)
                } else {
                    let mut matched =
                        collect(Some(pseudo), &mut candidates, &|r| containers_hold(r, doc, node, true, &map, ctx, root_font_size));
                    if matched.is_empty() {
                        continue;
                    }
                    matched.sort_by_key(Matched::key);
                    let winners: PropMap<&DeclaredValue> = matched.iter().map(|m| (m.decl.property, &m.decl.value)).collect();
                    decls.pseudo[usize::from(after)] = Some(owned(&winners));
                    compute(&winners, Some(&style), root_font_size, &env)
                };
                let Some(text) = generated_text(&ps.content, el, None) else { continue };
                if ps.display == Display::None {
                    continue;
                }
                let g = Generated { style: Arc::new(ps), text };
                entry.generated[usize::from(after)] = Some(g.clone());
                map.generated.insert((node, after), g);
            }
        }
        children(&mut stack, &mut host_tree, &style, false, was.as_ref());
        if let Some(c) = cache.as_deref_mut() {
            entry.matched = Some(again.unwrap_or_else(|| Arc::new(decls)));
            c.entries[node.index()] = Some(Box::new(entry));
            c.computed += 1;
        }
    }
    if let Some(c) = cache {
        c.pass = last_pass + 1;
        if let Some(m) = has_pass {
            c.has_prints = m.memo.take();
        }
        // Elements this pass did not reach can never reuse their entries,
        // which hold their styles: removed elements' would stay forever.
        if c.pass.is_multiple_of(StyleCache::SWEEP) {
            let pass = c.pass;
            for slot in &mut c.entries {
                if slot.as_ref().is_some_and(|e| e.pass != pass) {
                    *slot = None;
                }
            }
        }
    }
    resolve_counters(doc, &mut map);
    map
}

/// Appends the author rules of `sheets` (in order) with their layer ranks.
fn push_author_rules<'a>(
    rules: &mut Vec<(Origin, &'a chrominos_css::StyleRule, u32)>,
    sheets: &[&'a Stylesheet],
    media: &'a dyn Fn(&MediaQueryList) -> bool,
) {
    let ranks = layer_ranks(sheets.iter().flat_map(|s| s.layer_names(media)));
    for sheet in sheets {
        for r in sheet.style_rules(media) {
            let layer = r.layer.as_ref().and_then(|l| ranks.get(l).copied()).unwrap_or(UNLAYERED);
            rules.push((Origin::Author, r, layer));
        }
    }
}

/// One tree's rules (the user agent's and its author rules), indexed.
struct Scope<'a> {
    rules: Vec<(Origin, &'a chrominos_css::StyleRule, u32)>,
    index: Arc<RuleIndex>,
}

impl<'a> Scope<'a> {
    fn new(rules: Vec<(Origin, &'a chrominos_css::StyleRule, u32)>) -> Self {
        Self::with(rules, None)
    }

    /// With the index an earlier pass made of the same rules, if any:
    /// indexing a large site's rules costs more than a pass that keeps
    /// most styles.
    fn with(rules: Vec<(Origin, &'a chrominos_css::StyleRule, u32)>, index: Option<Arc<RuleIndex>>) -> Self {
        let index = index.unwrap_or_else(|| Arc::new(RuleIndex::new(&rules)));
        Self { rules, index }
    }
}

/// Parses stylesheet text, remembering results: shadow trees stamped
/// from one component repeat the same `<style>`, and every style pass
/// asks again for each sheet in use. The memo has two generations: a
/// text asked for is kept in the current one; when that one is full
/// ([`SHEET_MEMO_BYTES`]) it becomes the old one and the previous old one
/// is dropped. Sheets still in use move back on their next request, so a
/// page whose sheets fit is never parsed again, while the versions of a
/// sheet a page keeps replacing are dropped.
fn parsed_sheet(text: &str) -> Arc<Stylesheet> {
    SHEETS.with_borrow_mut(|m| {
        if let Some(s) = m.current.get(text) {
            return Arc::clone(s);
        }
        let sheet = match m.old.remove_entry(text) {
            Some((_, s)) => s,
            None => {
                m.parsed += 1;
                Arc::new(Stylesheet::parse(text))
            }
        };
        if m.bytes + text.len() > SHEET_MEMO_BYTES {
            m.old = std::mem::take(&mut m.current);
            m.bytes = 0;
        }
        m.bytes += text.len();
        m.current.insert(text.to_owned(), Arc::clone(&sheet));
        sheet
    })
}

/// [`parsed_sheet`]'s two generations, by text.
#[derive(Default)]
struct SheetMemo {
    current: HashMap<String, Arc<Stylesheet>>,
    old: HashMap<String, Arc<Stylesheet>>,
    /// The size of the current generation's texts.
    bytes: usize,
    /// How many texts were parsed (for tests).
    parsed: u64,
}

thread_local! {
    static SHEETS: std::cell::RefCell<SheetMemo> = std::cell::RefCell::new(SheetMemo::default());
}

/// The most stylesheet text a generation of [`parsed_sheet`] keeps, per
/// thread (one text larger than this fills a generation by itself).
const SHEET_MEMO_BYTES: usize = 16 << 20;

/// Every shadow root's stylesheets: its `<style>` elements in tree order
/// (not those of nested shadow trees), then its adopted sheets.
/// `<link rel=stylesheet>` in shadow trees is not loaded yet.
fn shadow_tree_sheets(doc: &Document) -> Vec<(NodeId, Vec<Arc<Stylesheet>>)> {
    let roots: Vec<NodeId> = doc.shadow_including_descendants(doc.root()).into_iter().filter(|&n| doc.shadow_host(n).is_some()).collect();
    roots
        .into_iter()
        .map(|r| {
            let mut sheets: Vec<Arc<Stylesheet>> = doc
                .descendants(r)
                .filter(|&n| doc.node(n).as_element().is_some_and(|e| e.local_name == "style"))
                .map(|n| parsed_sheet(&doc.text_content(n)))
                .collect();
            if let Some(texts) = doc.adopted_sheets.get(&r) {
                sheets.extend(texts.iter().map(|t| parsed_sheet(t)));
            }
            (r, sheets)
        })
        .collect()
}

/// Evaluates `content` for a `::before`/`::after` (CSS Generated Content 3
/// §1.1), or `None` when it generates no box (`normal`, `none`). Quotes
/// use the outermost level of Chrome's English `quotes: auto` (“ ”);
/// counters read `counters`, when given (see [`resolve_counters`]).
fn generated_text(
    content: &chrominos_css::properties::Content,
    el: &chrominos_dom::ElementData,
    mut counters: Option<&mut Counters>,
) -> Option<String> {
    use chrominos_css::properties::{Content, ContentItem};
    let Content::Items(items) = content else { return None };
    let mut text = String::new();
    for item in items {
        match item {
            ContentItem::String(s) => text.push_str(s),
            ContentItem::Attr(name) => text.push_str(el.attr(name).unwrap_or_default()),
            // Quotes nest (CSS Generated Content 3 §3.2): the outer pair
            // is “ ”, those inside it ‘ ’, as Chrome's for English.
            ContentItem::OpenQuote | ContentItem::NoOpenQuote => {
                let depth = counters.as_deref_mut().map_or(0, |c| {
                    c.quote_depth += 1;
                    c.quote_depth - 1
                });
                if *item == ContentItem::OpenQuote {
                    text.push(if depth == 0 { '\u{201C}' } else { '\u{2018}' });
                }
            }
            ContentItem::CloseQuote | ContentItem::NoCloseQuote => {
                let depth = counters.as_deref_mut().map_or(0, |c| {
                    c.quote_depth = c.quote_depth.saturating_sub(1);
                    c.quote_depth
                });
                if *item == ContentItem::CloseQuote {
                    text.push(if depth == 0 { '\u{201D}' } else { '\u{2019}' });
                }
            }
            ContentItem::Counter { name, separator, style } => {
                let Some(counters) = counters.as_deref() else { continue };
                let values = counters.values(name);
                match separator {
                    // counter(): the innermost one, or 0 when there is none.
                    None => text.push_str(&counter_text(values.last().copied().unwrap_or(0), style)),
                    Some(_) if values.is_empty() => text.push_str(&counter_text(0, style)),
                    Some(sep) => {
                        for (i, v) in values.iter().enumerate() {
                            if i > 0 {
                                text.push_str(sep);
                            }
                            text.push_str(&counter_text(*v, style));
                        }
                    }
                }
            }
            ContentItem::Image => {}
        }
    }
    Some(text)
}

/// The counters in scope at one point of the document (CSS Lists 3 §4.4):
/// per name, the nested counters with the element whose children they are
/// in scope for.
#[derive(Default)]
struct Counters {
    scopes: HashMap<String, Vec<(Option<NodeId>, i32)>>,
    /// How many quotes are open (`open-quote` without its `close-quote`).
    quote_depth: usize,
}

impl Counters {
    fn values(&self, name: &str) -> Vec<i32> {
        self.scopes.get(name).map(|v| v.iter().map(|(_, n)| *n).collect()).unwrap_or_default()
    }

    /// `counter-reset`, `counter-increment` and `counter-set` of a box
    /// whose parent is `parent`.
    fn apply(&mut self, style: &ComputedStyle, parent: Option<NodeId>) {
        for (name, value) in &style.counter_reset {
            let stack = self.scopes.entry(name.clone()).or_default();
            // A counter an earlier sibling made is replaced; otherwise this
            // one nests inside those of the ancestors.
            match stack.last_mut() {
                Some(top) if top.0 == parent => top.1 = *value,
                _ => stack.push((parent, *value)),
            }
        }
        for (list, add) in [(&style.counter_increment, true), (&style.counter_set, false)] {
            for (name, value) in list {
                let stack = self.scopes.entry(name.clone()).or_default();
                if stack.is_empty() {
                    stack.push((parent, 0));
                }
                if let Some(top) = stack.last_mut() {
                    top.1 = if add { top.1.saturating_add(*value) } else { *value };
                }
            }
        }
    }

    /// Ends the scope of the counters made by `parent`'s children.
    fn leave(&mut self, parent: NodeId) {
        for stack in self.scopes.values_mut() {
            while stack.last().is_some_and(|top| top.0 == Some(parent)) {
                stack.pop();
            }
        }
    }
}

/// `value` in the counter style `style` (CSS Counter Styles 3 §6): the
/// predefined numeric and alphabetic styles; others fall back to decimal.
fn counter_text(value: i32, style: &str) -> String {
    let alphabetic = |first: u8| {
        if value <= 0 {
            return value.to_string();
        }
        let mut n = value;
        let mut out = Vec::new();
        while n > 0 {
            n -= 1;
            out.push(first + u8::try_from(n % 26).unwrap_or(0));
            n /= 26;
        }
        out.reverse();
        String::from_utf8(out).unwrap_or_default()
    };
    let roman = || {
        if !(1..4000).contains(&value) {
            return value.to_string();
        }
        const TABLE: [(i32, &str); 13] = [
            (1000, "M"),
            (900, "CM"),
            (500, "D"),
            (400, "CD"),
            (100, "C"),
            (90, "XC"),
            (50, "L"),
            (40, "XL"),
            (10, "X"),
            (9, "IX"),
            (5, "V"),
            (4, "IV"),
            (1, "I"),
        ];
        let mut n = value;
        let mut out = String::new();
        for (v, s) in TABLE {
            while n >= v {
                out.push_str(s);
                n -= v;
            }
        }
        out
    };
    match style {
        "none" => String::new(),
        "disc" => "\u{2022}".to_owned(),
        "circle" => "\u{25E6}".to_owned(),
        "square" => "\u{25AA}".to_owned(),
        "lower-alpha" | "lower-latin" => alphabetic(b'a'),
        "upper-alpha" | "upper-latin" => alphabetic(b'A'),
        "lower-roman" => roman().to_lowercase(),
        "upper-roman" => roman(),
        "decimal-leading-zero" if (-9..=9).contains(&value) => format!("{}0{}", if value < 0 { "-" } else { "" }, value.abs()),
        _ => value.to_string(),
    }
}

/// Evaluates the counters and nested quotes of the generated content (CSS
/// Lists 3 §4, CSS Generated Content 3 §3.2): one
/// walk of the styled tree in document order, each element's counter
/// properties first, then its `::before`, its children and its `::after`.
/// Does nothing for a document whose generated content has neither.
fn resolve_counters(doc: &Document, map: &mut StyleMap) {
    use chrominos_css::properties::{Content, ContentItem};
    let uses = |g: &Generated| matches!(&g.style.content, Content::Items(items) if items.iter().any(|i| !matches!(i, ContentItem::String(_) | ContentItem::Attr(_) | ContentItem::Image)));
    if !map.generated.values().any(uses) {
        return;
    }
    let mut counters = Counters::default();
    // (node, entered): a node is visited again once its subtree is done.
    let mut stack = vec![(doc.root(), false)];
    while let Some((node, entered)) = stack.pop() {
        if entered {
            if let Some(g) = map.generated.get(&(node, true)) {
                let style = Arc::clone(&g.style);
                counters.apply(&style, Some(node));
                if let Some(text) = doc.node(node).as_element().and_then(|el| generated_text(&style.content, el, Some(&mut counters)))
                    && let Some(g) = map.generated.get_mut(&(node, true))
                {
                    g.text = text;
                }
            }
            counters.leave(node);
            continue;
        }
        let Some(el) = doc.node(node).as_element() else {
            // The document and shadow roots: only their children count.
            if doc.node(node).as_text().is_none() {
                stack.extend(doc.children(node).collect::<Vec<_>>().into_iter().rev().map(|c| (c, false)));
            }
            continue;
        };
        // An element without a box and its subtree do not touch counters.
        let Some(style) = map.styles.get(node.index()).and_then(Option::as_ref).filter(|s| s.display != Display::None).cloned() else {
            continue;
        };
        counters.apply(&style, doc.parent_element(node));
        if let Some(g) = map.generated.get(&(node, false)) {
            let style = Arc::clone(&g.style);
            counters.apply(&style, Some(node));
            if let Some(text) = generated_text(&style.content, el, Some(&mut counters))
                && let Some(g) = map.generated.get_mut(&(node, false))
            {
                g.text = text;
            }
        }
        stack.push((node, true));
        stack.extend(doc.children(node).collect::<Vec<_>>().into_iter().rev().map(|c| (c, false)));
    }
}

/// Appends the declarations of every rule whose selectors match `el` (for
/// the given pseudo-element), with the most specific matching selector.
/// The applicable rules filed by [`chrominos_css::BucketKey`], so each
/// element is matched only against rules it could match (Blink's
/// `RuleSet`).
struct RuleIndex {
    ids: HashMap<String, Vec<u32>>,
    classes: HashMap<String, Vec<u32>>,
    types: HashMap<String, Vec<u32>>,
    /// By lower-cased attribute name.
    attrs: HashMap<String, Vec<u32>>,
    universal: Vec<u32>,
    /// Each rule's first declaration's position in cascade order.
    offsets: Vec<usize>,
    /// Declarations in all rules.
    total: usize,
}

impl RuleIndex {
    fn new(rules: &[(Origin, &chrominos_css::StyleRule, u32)]) -> Self {
        use chrominos_css::BucketKey;
        let mut ix = Self {
            ids: HashMap::new(),
            classes: HashMap::new(),
            types: HashMap::new(),
            attrs: HashMap::new(),
            universal: Vec::new(),
            offsets: Vec::with_capacity(rules.len()),
            total: 0,
        };
        for (i, (_, rule, _)) in rules.iter().enumerate() {
            ix.offsets.push(ix.total);
            ix.total += rule.declarations.len();
            #[allow(clippy::cast_possible_truncation)]
            let i = i as u32;
            for sel in &rule.selectors {
                let bucket = match sel.bucket_key() {
                    BucketKey::Id(k) => ix.ids.entry(k.to_ascii_lowercase()).or_default(),
                    BucketKey::Class(k) => ix.classes.entry(k.to_ascii_lowercase()).or_default(),
                    BucketKey::Type(k) => ix.types.entry(k.to_ascii_lowercase()).or_default(),
                    BucketKey::Attribute(k) => ix.attrs.entry(k.to_ascii_lowercase()).or_default(),
                    BucketKey::Universal => &mut ix.universal,
                };
                if bucket.last() != Some(&i) {
                    bucket.push(i);
                }
            }
        }
        ix
    }

    /// The rules `el` could match, in cascade order, into `out`.
    fn candidates(&self, el: &chrominos_dom::ElementData, out: &mut Vec<u32>) {
        out.clear();
        out.extend_from_slice(&self.universal);
        // Lower-cased only when needed: no allocation for the usual name.
        fn lower(s: &str) -> std::borrow::Cow<'_, str> {
            if s.bytes().any(|b| b.is_ascii_uppercase()) {
                std::borrow::Cow::Owned(s.to_ascii_lowercase())
            } else {
                std::borrow::Cow::Borrowed(s)
            }
        }
        if let Some(v) = self.types.get(lower(&el.local_name).as_ref()) {
            out.extend_from_slice(v);
        }
        if let Some(v) = el.attr("id").and_then(|id| self.ids.get(lower(id).as_ref())) {
            out.extend_from_slice(v);
        }
        if let Some(classes) = el.attr("class") {
            for c in classes.split_ascii_whitespace() {
                if let Some(v) = self.classes.get(lower(c).as_ref()) {
                    out.extend_from_slice(v);
                }
            }
        }
        if !self.attrs.is_empty() {
            for a in &el.attributes {
                if let Some(v) = self.attrs.get(lower(&a.name).as_ref()) {
                    out.extend_from_slice(v);
                }
            }
        }
        out.sort_unstable();
        out.dedup();
    }
}

/// The filter of `node`'s ancestors, through shadow hosts: every element
/// a combinator can reach from it going up.
fn ancestor_filter(
    doc: &Document,
    node: NodeId,
    memo: &mut HashMap<NodeId, chrominos_css::AncestorFilter>,
) -> chrominos_css::AncestorFilter {
    // The chain of ancestors that are not counted yet, then down again:
    // each element's filter is its parent's with the parent added, kept
    // for its siblings and descendants.
    let mut chain = Vec::new();
    let mut filter = chrominos_css::AncestorFilter::default();
    let mut at = doc.node(node).parent();
    while let Some(p) = at {
        let Some(e) = doc.node(p).as_element() else { break };
        if e.local_name == chrominos_dom::SHADOW_ROOT {
            at = doc.shadow_host(p);
            continue;
        }
        // `memo[p]`: the filter of `p` and everything above it.
        if let Some(f) = memo.get(&p) {
            filter = *f;
            break;
        }
        chain.push(p);
        at = doc.node(p).parent();
    }
    for p in chain.into_iter().rev() {
        if let Some(e) = doc.node(p).as_element() {
            filter.add(&e.local_name, e.attr("id"), e.attr("class"));
        }
        memo.insert(p, filter);
    }
    filter
}

#[allow(clippy::too_many_arguments)]
fn collect_matches<'a>(
    rules: &[(Origin, &'a chrominos_css::StyleRule, u32)],
    candidates: &[u32],
    offsets: &[usize],
    el: DomElement<'_>,
    pseudo: Option<PseudoElement>,
    outer: bool,
    slotted: Option<DomElement<'_>>,
    under: Option<&chrominos_css::AncestorFilter>,
    matched: &mut Vec<Matched<'a>>,
    containers_hold: &dyn Fn(&chrominos_css::StyleRule) -> bool,
) {
    for &i in candidates {
        let (origin, rule, layer) = &rules[i as usize];
        let mut order = offsets[i as usize];
        let order = &mut order;
        let best = rule
            .selectors
            .iter()
            .filter(|s| {
                s.pseudo_element == pseudo
                    && under.is_none_or(|f| s.may_match_under(f))
                    && slotted.is_none_or(|e| s.slotted_matches(e))
                    && s.matches(el)
            })
            .map(chrominos_css::Selector::specificity)
            .max()
            .filter(|_| rule.containers.is_empty() || containers_hold(rule));
        if let Some(specificity) = best {
            for decl in &rule.declarations {
                matched.push(Matched { decl, origin: *origin, inline: false, layer: *layer, specificity, order: *order, outer });
                *order += 1;
            }
        }
    }
}

/// Whether every `@container` condition around `rule` holds for `node`
/// (CSS Conditional 5 §6.2): each is asked of the nearest ancestor (or
/// the element itself, for its pseudo-elements) that is a query container
/// able to answer it, with that name if the query names one, sized by the
/// last layout.
fn containers_hold(
    rule: &chrominos_css::StyleRule,
    doc: &Document,
    node: NodeId,
    include_self: bool,
    map: &StyleMap,
    ctx: &StyleContext<'_>,
    root_font_size: f32,
) -> bool {
    use chrominos_css::properties::ContainerType;
    let Some(sizes) = ctx.container_sizes else { return false };
    rule.containers.iter().all(|cond| {
        let mut at = if include_self { Some(node) } else { doc.node(node).parent() };
        while let Some(a) = at {
            if let Some(s) = map.computed(a)
                && s.container_type != ContainerType::Normal
                && (s.container_type == ContainerType::Size || !cond.needs_height())
                && cond.name.as_ref().is_none_or(|n| s.container_name.iter().any(|m| m == n))
            {
                let Some(&(w, h)) = sizes.get(&a) else { return false };
                let size = chrominos_css::ContainerSize {
                    width: Some(w),
                    height: (s.container_type == ContainerType::Size).then_some(h),
                    font_size: s.font_size,
                    root_font_size,
                    viewport: (ctx.viewport.width, ctx.viewport.height),
                };
                return cond.matches(&size);
            }
            at = doc.node(a).parent();
        }
        false
    })
}

fn blockify(d: Display) -> Display {
    match d {
        Display::Inline | Display::InlineBlock | Display::Contents => Display::Block,
        Display::InlineFlex => Display::Flex,
        Display::WebkitInlineBox => Display::WebkitBox,
        Display::InlineGrid => Display::Grid,
        Display::InlineTable => Display::Table,
        Display::TableRowGroup
        | Display::TableHeaderGroup
        | Display::TableFooterGroup
        | Display::TableRow
        | Display::TableCell
        | Display::TableColumnGroup
        | Display::TableColumn
        | Display::TableCaption => Display::Block,
        other => other,
    }
}

/// Resolution context for one element.
struct Ctx<'a> {
    parent: &'a ComputedStyle,
    root_font_size: f32,
    env: &'a MediaEnvironment,
}

impl Ctx<'_> {
    /// Resolves a length using `font_size` for `em` units.
    fn length(&self, l: &Length, font_size: f32) -> f32 {
        match *l {
            Length::Calc(ref node) => node.eval(&|l| self.length(l, font_size)).px,
            Length::Px(v) => v,
            Length::Em(v) => v * font_size,
            Length::Rem(v) => v * self.root_font_size,
            Length::Ex(v) | Length::Ch(v) => v * font_size * 0.5,
            Length::Vw(v) => v * self.env.width / 100.0,
            Length::Vh(v) => v * self.env.height / 100.0,
            Length::Vmin(v) => v * self.env.width.min(self.env.height) / 100.0,
            Length::Vmax(v) => v * self.env.width.max(self.env.height) / 100.0,
        }
    }

    /// An `<image>` with colours and lengths resolved; `None` for `none`
    /// and images not rendered.
    fn image(&self, img: &chrominos_css::background::BgImage, fs: f32, current: Rgba) -> Option<crate::computed::ComputedImage> {
        use chrominos_css::background::BgImage;
        match img {
            BgImage::Url(u) if !u.is_empty() => Some(crate::computed::ComputedImage::Url(Arc::from(u.as_str()))),
            BgImage::Gradient(_) => self.gradient(img, fs, current).map(crate::computed::ComputedImage::Gradient),
            _ => None,
        }
    }

    fn bg_size(&self, s: &chrominos_css::background::BgSize, fs: f32) -> crate::computed::BgSize {
        use chrominos_css::background::BgSize as S;
        match s {
            S::Cover => crate::computed::BgSize::Cover,
            S::Contain => crate::computed::BgSize::Contain,
            S::Explicit(w, h) => crate::computed::BgSize::Explicit(w.as_ref().map(|l| self.lp(l, fs)), h.as_ref().map(|l| self.lp(l, fs))),
        }
    }

    /// A position edge as an offset from the start: `right 10px` is
    /// `calc(100% - 10px)`.
    fn bg_position(&self, p: &chrominos_css::background::BgPosition, fs: f32) -> (LengthPercentage, LengthPercentage) {
        let edge = |e: &chrominos_css::background::BgEdge| {
            let v = self.lp(&e.offset, fs);
            if !e.from_end {
                return v;
            }
            match v {
                LengthPercentage::Px(px) => LengthPercentage::Calc { px: -px, percent: 100.0 },
                LengthPercentage::Percent(p) => LengthPercentage::Percent(100.0 - p),
                LengthPercentage::Calc { px, percent } => LengthPercentage::Calc { px: -px, percent: 100.0 - percent },
                LengthPercentage::Expr(_) => LengthPercentage::Percent(100.0),
            }
        };
        (edge(&p.0), edge(&p.1))
    }

    /// A background image with colours (`currentcolor` → `current`) and
    /// lengths resolved; `None` when it is not a gradient.
    fn gradient(&self, img: &chrominos_css::background::BgImage, fs: f32, current: Rgba) -> Option<crate::computed::ComputedGradient> {
        use crate::computed::{ComputedGradient, GradientShape, RadialExtent};
        use chrominos_css::background::{BgImage, GradientKind, RadialSize};
        let BgImage::Gradient(g) = img else { return None };
        let shape = match &g.kind {
            GradientKind::Linear(d) => GradientShape::Linear(*d),
            GradientKind::Radial { circle, size, at } => GradientShape::Radial {
                circle: *circle,
                size: match size {
                    RadialSize::ClosestSide => RadialExtent::ClosestSide,
                    RadialSize::FarthestSide => RadialExtent::FarthestSide,
                    RadialSize::ClosestCorner => RadialExtent::ClosestCorner,
                    RadialSize::FarthestCorner => RadialExtent::FarthestCorner,
                    RadialSize::Explicit(a, b) => RadialExtent::Explicit(self.lp(a, fs), self.lp(b, fs)),
                },
                at: (self.lp(&at.0, fs), self.lp(&at.1, fs)),
            },
        };
        let stops = g.stops.iter().map(|s| (resolve_color(s.color, current), s.position.as_ref().map(|p| self.lp(p, fs)))).collect();
        Some(ComputedGradient { shape, stops, repeating: g.repeating })
    }

    fn lp(&self, v: &values::LengthPercentage, font_size: f32) -> LengthPercentage {
        match v {
            values::LengthPercentage::Length(l) => LengthPercentage::Px(self.length(l, font_size)),
            values::LengthPercentage::Percent(p) => LengthPercentage::Percent(*p),
            values::LengthPercentage::Calc(node) if node.is_linear() => {
                let v = node.eval(&|l| self.length(l, font_size));
                LengthPercentage::from_parts(v.px, v.percent)
            }
            values::LengthPercentage::Calc(node) => {
                LengthPercentage::Expr(crate::computed::CalcExpr::intern(node.absolutize(&|l| self.length(l, font_size))))
            }
        }
    }

    /// Like [`Self::lp`], clamping a negative `calc()` result to 0 for
    /// properties that reject negative values (CSS Values 4 §10.12).
    fn non_negative_lp(&self, v: &values::LengthPercentage, font_size: f32) -> LengthPercentage {
        match self.lp(v, font_size) {
            LengthPercentage::Px(px) => LengthPercentage::Px(px.max(0.0)),
            other => other,
        }
    }

    fn lpa(&self, v: &values::LengthPercentageAuto, font_size: f32) -> LengthPercentageAuto {
        match v {
            values::LengthPercentageAuto::Auto => LengthPercentageAuto::Auto,
            values::LengthPercentageAuto::LengthPercentage(lp) => match self.lp(lp, font_size) {
                LengthPercentage::Px(px) => LengthPercentageAuto::Px(px),
                LengthPercentage::Percent(p) => LengthPercentageAuto::Percent(p),
                LengthPercentage::Calc { px, percent } => LengthPercentageAuto::Calc { px, percent },
                LengthPercentage::Expr(e) => LengthPercentageAuto::Expr(e),
            },
        }
    }

    fn non_negative_lpa(&self, v: &values::LengthPercentageAuto, font_size: f32) -> LengthPercentageAuto {
        match self.lpa(v, font_size) {
            LengthPercentageAuto::Px(px) => LengthPercentageAuto::Px(px.max(0.0)),
            other => other,
        }
    }
}

/// Order in which longhands are computed: dependencies first.
fn compute_order(id: PropertyId) -> u8 {
    match id {
        PropertyId::FontFamily => 0,
        PropertyId::FontSize => 1,
        PropertyId::FontWeight | PropertyId::FontStyle | PropertyId::LineHeight => 2,
        PropertyId::Color => 3,
        _ => 4,
    }
}

fn compute(
    winners: &PropMap<&DeclaredValue>,
    parent: Option<&ComputedStyle>,
    root_font_size: f32,
    env: &MediaEnvironment,
) -> ComputedStyle {
    let initial = ComputedStyle::initial();
    let parent_or_initial = parent.unwrap_or(&initial);
    let mut style = parent.map_or_else(ComputedStyle::initial, ComputedStyle::inherit);
    let ctx = Ctx { parent: parent_or_initial, root_font_size, env };

    // Custom properties first: any other value may reference them.
    resolve_custom_properties(&mut style, winners, parent_or_initial);
    let customs = style.custom_properties.clone();
    let mut lookup = |name: &str| customs.get(&custom_property_id(name)).cloned();

    let mut ordered: Vec<(PropertyId, Cow<'_, DeclaredValue>)> = winners
        .iter()
        .filter(|(id, _)| !matches!(id, PropertyId::Custom(_)))
        .map(|(&id, &v)| match v {
            DeclaredValue::Unparsed { property, tokens } => (id, Cow::Owned(resolve_unparsed(id, property, tokens, &mut lookup))),
            other => (id, Cow::Borrowed(other)),
        })
        .collect();
    ordered.sort_by_key(|(id, _)| compute_order(*id));

    let mut font_size_set = false;
    let mut border_color_set = [false; 4];
    for (id, value) in ordered {
        if id == PropertyId::FontSize {
            font_size_set = true;
        }
        if let PropertyId::BorderColor(side) = id {
            border_color_set[side as usize] = true;
        }
        match &*value {
            DeclaredValue::Value(v) => apply(&mut style, id, v, &ctx),
            // Custom values are filtered out above; unparsed ones resolved.
            DeclaredValue::Custom(_) | DeclaredValue::Unparsed { .. } => {}
            DeclaredValue::Inherit => copy_property(&mut style, id, parent_or_initial),
            DeclaredValue::Initial => copy_property(&mut style, id, &initial),
            DeclaredValue::Unset => {
                let from = if id.is_inherited() { parent_or_initial } else { &initial };
                copy_property(&mut style, id, from);
            }
        }
        if id == PropertyId::FontFamily && !font_size_set {
            // Family changed but size is inherited: re-derive keyword sizes so
            // `font-family: monospace` alone gives 13px (Chromium quirk).
            if let Some(k) = style.font_size_keyword {
                style.font_size = keyword_font_size(k, &style);
            }
        }
    }
    // A shadow without a colour takes the element's (`currentcolor`),
    // whichever of the two was declared first.
    if style.box_shadow.iter().any(|s| s.current && s.color != style.color) {
        let color = style.color;
        style.box_shadow = style.box_shadow.iter().map(|s| if s.current { crate::computed::BoxShadow { color, ..*s } } else { *s }).collect();
    }
    // Unset border colours default to currentcolor (initial value).
    for (i, set) in border_color_set.iter().enumerate() {
        if !set {
            style.border_color[i] = style.color;
            style.border_color_current[i] = true;
        }
    }
    // Used border widths: 0 when not drawn; otherwise Blink snaps
    // thin borders to at least 1px and floors the rest to whole pixels.
    for i in 0..4 {
        let w = style.border_width[i];
        style.border_width[i] = if !style.border_style[i].is_visible() {
            0.0
        } else if w > 0.0 && w < 1.0 {
            1.0
        } else {
            w.floor()
        };
    }
    // A vertical `-webkit-box` with `-webkit-line-clamp` is a block
    // container that clamps its lines (CSS Overflow 4 §5.2): Chrome
    // computes its `display` to `flow-root` (`inline-block` for the
    // inline box).
    if style.legacy_box.vertical && style.line_clamp.is_some() && style.is_legacy_box() {
        style.display = if style.display == Display::WebkitInlineBox { Display::InlineBlock } else { Display::FlowRoot };
        style.clamps = true;
    }
    // CSS 2.1 §9.7: absolute positioning wins over float, and floated or
    // absolutely positioned boxes are blockified.
    if style.is_absolutely_positioned() {
        style.float = chrominos_css::properties::Float::None;
    }
    if style.is_out_of_flow() && style.display != Display::Contents {
        style.positioned_from_inline = style.is_absolutely_positioned()
            && matches!(
                style.display,
                Display::Inline
                    | Display::InlineBlock
                    | Display::InlineFlex
                    | Display::InlineGrid
                    | Display::InlineTable
                    | Display::WebkitInlineBox
            );
        style.display = blockify(style.display);
    }
    // CSS Overflow 3 §3.1: if one axis is scrollable, `visible` on the other
    // computes to `auto` and `clip` to `hidden`.
    if style.overflow_x.is_scrollable() || style.overflow_y.is_scrollable() {
        let fix = |o: Overflow| match o {
            Overflow::Visible => Overflow::Auto,
            Overflow::Clip => Overflow::Hidden,
            other => other,
        };
        style.overflow_x = fix(style.overflow_x);
        style.overflow_y = fix(style.overflow_y);
    }
    // Flex and grid items are blockified and do not float (CSS Flexbox §4,
    // CSS Grid 1 §6.1). A `-webkit-box`'s children are not: Chrome keeps
    // their `display`, and inline-level ones go into anonymous items.
    if parent.is_some_and(|p| p.is_legacy_box()) && style.display != Display::Contents {
        style.float = chrominos_css::properties::Float::None;
    } else if parent.is_some_and(|p| p.is_flex_container() || p.is_grid_container()) && style.display != Display::Contents {
        style.float = chrominos_css::properties::Float::None;
        style.display = blockify(style.display);
    }
    // Text decorations propagate to descendants, but not into floats,
    // absolutely positioned boxes or atomic inlines (CSS 2 §16.3.1).
    if style.is_out_of_flow()
        || matches!(
            style.display,
            Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable | Display::WebkitInlineBox
        )
    {
        style.applied_text_decorations = chrominos_css::properties::TextDecorationLine::NONE;
    }
    if style.text_decoration_line.any() {
        let own = style.text_decoration_line;
        let inherited = style.applied_text_decorations;
        style.applied_text_decorations = chrominos_css::properties::TextDecorationLine {
            underline: own.underline || inherited.underline,
            overline: own.overline || inherited.overline,
            line_through: own.line_through || inherited.line_through,
        };
        style.text_decoration_color = style.color;
    }
    style
}

/// Computes the element's custom properties: declared ones are
/// substituted (CSS Variables 1 §3), the rest inherited. A reference cycle
/// or a `var()` with nothing to substitute makes the property
/// guaranteed-invalid, i.e. absent.
fn resolve_custom_properties(style: &mut ComputedStyle, winners: &PropMap<&DeclaredValue>, parent: &ComputedStyle) {
    let mut declared: IdMap<&DeclaredValue> = IdMap::default();
    for (id, v) in winners {
        if let PropertyId::Custom(n) = id {
            declared.insert(*n, *v);
        }
    }
    if declared.is_empty() {
        return; // share the parent's map
    }
    let declared_len = declared.len();
    let mut r = CustomResolver {
        declared,
        parent,
        inherited: &style.custom_properties,
        map: IdMap::with_capacity_and_hasher(declared_len, Default::default()),
        state: IdMap::with_capacity_and_hasher(declared_len, Default::default()),
        stack: Vec::new(),
        cyclic: std::collections::HashSet::new(),
    };
    let ids: Vec<u32> = r.declared.keys().copied().collect();
    for id in ids {
        r.resolve(id);
    }
    // Declared values that are what the element inherits anyway (utility
    // classes reset `--tw-*` on most elements): the parent's map serves,
    // and a copy of its hundreds of values is made only for a change.
    let same = |id: &u32, v: &Option<CustomValue>| match (v, r.inherited.get(id)) {
        (Some(v), Some(w)) => Arc::ptr_eq(v, w) || **v == **w,
        (None, None) => true,
        _ => false,
    };
    if r.map.iter().all(|(id, v)| same(id, v)) {
        return;
    }
    let mut map = (**r.inherited).clone();
    for (id, v) in r.map {
        match v {
            Some(v) => map.insert(id, v),
            None => map.remove(&id),
        };
    }
    style.custom_properties = crate::computed::CustomProperties::new(map);
}

/// Resolution state of one element's custom properties.
/// A map by custom property id.
type IdMap<V> = HashMap<u32, V, std::hash::BuildHasherDefault<crate::computed::IdHasher>>;

struct CustomResolver<'a> {
    declared: IdMap<&'a DeclaredValue>,
    parent: &'a ComputedStyle,
    /// The map the element inherits.
    inherited: &'a crate::computed::CustomProperties,
    /// The declared properties resolved so far (`None`: guaranteed-invalid).
    map: IdMap<Option<CustomValue>>,
    /// `false` while resolving (a cycle if reached again), `true` when done.
    state: IdMap<bool>,
    /// Properties being resolved, outermost first.
    stack: Vec<u32>,
    /// Members of a reference cycle: invalid even where the reference has
    /// a fallback (CSS Variables 1 §2.3).
    cyclic: std::collections::HashSet<u32>,
}

impl CustomResolver<'_> {
    fn resolve(&mut self, id: u32) -> Option<CustomValue> {
        let Some(decl) = self.declared.get(&id).copied() else {
            return self.inherited.get(&id).cloned();
        };
        match self.state.get(&id) {
            Some(true) => return self.map.get(&id).cloned().flatten(),
            Some(false) => {
                // A reference cycle: every property on it is invalid.
                let start = self.stack.iter().position(|&s| s == id).unwrap_or(0);
                self.cyclic.extend(self.stack[start..].iter().copied());
                return None;
            }
            None => {}
        }
        self.state.insert(id, false);
        self.stack.push(id);
        let value = match decl {
            DeclaredValue::Custom(tokens) if contains_var(tokens) => {
                substitute(tokens, &mut |name| self.resolve(custom_property_id(name))).map(CustomValue::from)
            }
            DeclaredValue::Custom(tokens) => Some(Arc::clone(tokens)),
            DeclaredValue::Inherit | DeclaredValue::Unset => self.parent.custom_properties.get(&id).cloned(),
            _ => None, // `initial`: the guaranteed-invalid value
        };
        let value = value.filter(|_| !self.cyclic.contains(&id));
        self.stack.pop();
        self.state.insert(id, true);
        self.map.insert(id, value.clone());
        value
    }
}

/// SVG elements that take presentation attributes (the DOM has no
/// namespaces; the parser keeps SVG names' case, SVG 2 §6.6).
const SVG_ELEMENTS: &[&str] = &[
    "svg",
    "g",
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "use",
    "symbol",
    "defs",
    "text",
    "tspan",
    "textPath",
    "clipPath",
    "mask",
    "marker",
    "pattern",
    "linearGradient",
    "radialGradient",
    "stop",
    "image",
    "switch",
    "a",
];

/// Declarations implied by presentational attributes.
fn presentational_hints(doc: &Document, node: NodeId, el: &chrominos_dom::ElementData) -> Vec<Declaration> {
    let mut css = String::new();
    legacy_hints(doc, node, el, &mut css);
    if matches!(el.local_name.as_str(), "img" | "canvas" | "video" | "iframe" | "embed" | "object") {
        for prop in ["width", "height"] {
            if let Some(v) = el.attr(prop).and_then(parse_dimension_value) {
                css.push_str(&format!("{prop}:{v};"));
            }
        }
    }
    // Both dimension attributes give the ratio a box keeps until its
    // image arrives (HTML §15.4.3: `aspect-ratio: auto w / h`).
    if matches!(el.local_name.as_str(), "img" | "canvas" | "video")
        && let (Some(w), Some(h)) =
            (el.attr("width").and_then(|v| v.trim().parse::<f32>().ok()), el.attr("height").and_then(|v| v.trim().parse::<f32>().ok()))
        && w > 0.0
        && h > 0.0
    {
        css.push_str(&format!("aspect-ratio:auto {w}/{h};"));
    }
    // SVG presentation attributes (SVG 2 §6.6) map to their properties;
    // the outer `<svg>`'s `width`/`height` size its box (SVG 2 §8.1).
    if SVG_ELEMENTS.contains(&el.local_name.as_str()) {
        for prop in ["fill", "stroke", "stroke-width"] {
            if let Some(v) = el.attr(prop) {
                css.push_str(&format!("{prop}:{};", v.replace([';', '{', '}'], "")));
            }
        }
        if el.local_name == "svg" {
            for prop in ["width", "height"] {
                if let Some(v) = el.attr(prop).map(str::trim).filter(|v| !v.is_empty()) {
                    let v =
                        if v.bytes().all(|b| b.is_ascii_digit() || b == b'.') { format!("{v}px") } else { v.replace([';', '{', '}'], "") };
                    css.push_str(&format!("{prop}:{v};"));
                }
            }
        }
    }
    // frameborder="0" / "no" removes the frame's border (Chromium's
    // HTMLFrameElementBase).
    if el.local_name == "iframe" && el.attr("frameborder").is_some_and(|v| v.trim() == "0" || v.trim().eq_ignore_ascii_case("no")) {
        css.push_str("border-width:0;");
    }
    if css.is_empty() { Vec::new() } else { chrominos_css::parse_declaration_list(&css) }
}

/// The legacy presentational attributes of HTML §15.3 (`bgcolor`,
/// `align`, `cellpadding`, `<font size>`, …), as CSS declarations: old
/// pages (and table-built ones such as Hacker News) are laid out with
/// them alone.
fn legacy_hints(doc: &Document, node: NodeId, el: &chrominos_dom::ElementData, css: &mut String) {
    use std::fmt::Write;
    let name = el.local_name.as_str();
    let attr = |n: &str| el.attr(n).map(str::trim).filter(|v| !v.is_empty());
    let pixels = |n: &str| el.attr(n).and_then(|v| v.trim().parse::<u32>().ok());
    let dimension = |n: &str| el.attr(n).and_then(parse_dimension_value);
    let color = |n: &str| el.attr(n).and_then(legacy_color);
    let cell = matches!(name, "td" | "th");
    let table_part = cell || matches!(name, "table" | "thead" | "tbody" | "tfoot" | "tr");
    if (table_part || name == "body")
        && let Some(c) = color("bgcolor")
    {
        let _ = write!(css, "background-color:{c};");
    }
    if (table_part || name == "body")
        && let Some(u) = attr("background")
        && !u.contains(['"', ')', '\\', ';'])
    {
        let _ = write!(css, "background-image:url(\"{u}\");");
    }
    if name == "body"
        && let Some(c) = color("text")
    {
        let _ = write!(css, "color:{c};");
    }
    match name {
        "table" => {
            // A zero width is ignored (HTML §15.3.8).
            if let Some(w) = dimension("width").filter(|w| w != "0px" && w != "0%") {
                let _ = write!(css, "width:{w};");
            }
            if let Some(h) = dimension("height") {
                let _ = write!(css, "height:{h};");
            }
            if let Some(n) = pixels("cellspacing") {
                let _ = write!(css, "border-spacing:{n}px;");
            }
            if let Some(b) = el.attr("border") {
                let n = b.trim().parse::<u32>().unwrap_or(1);
                let _ = write!(css, "border-width:{n}px;border-style:outset;");
            }
            match attr("align").map(str::to_ascii_lowercase).as_deref() {
                Some("center") => css.push_str("margin-left:auto;margin-right:auto;"),
                Some("left") => css.push_str("float:left;"),
                Some("right") => css.push_str("float:right;"),
                _ => {}
            }
        }
        "td" | "th" | "tr" | "thead" | "tbody" | "tfoot" => {
            if cell {
                // Zero is ignored for cell sizes.
                for prop in ["width", "height"] {
                    if let Some(v) = dimension(prop).filter(|v| v != "0px" && v != "0%") {
                        let _ = write!(css, "{prop}:{v};");
                    }
                }
                if el.attr("nowrap").is_some() {
                    css.push_str("white-space:nowrap;");
                }
                // The table's `cellpadding` and `border` reach its cells.
                let table = std::iter::successors(doc.node(node).parent(), |&p| doc.node(p).parent())
                    .take(3)
                    .find_map(|p| doc.node(p).as_element().filter(|e| e.local_name == "table"));
                if let Some(t) = table {
                    if let Some(n) = t.attr("cellpadding").and_then(|v| v.trim().parse::<u32>().ok()) {
                        let _ = write!(css, "padding:{n}px;");
                    }
                    if t.attr("border").is_some_and(|b| b.trim().parse::<u32>().unwrap_or(1) > 0) {
                        css.push_str("border-width:1px;border-style:inset;");
                    }
                }
            } else if name == "tr"
                && let Some(h) = dimension("height")
            {
                let _ = write!(css, "height:{h};");
            }
            match attr("align").map(str::to_ascii_lowercase).as_deref() {
                Some("center" | "middle") => css.push_str("text-align:-webkit-center;"),
                Some("left") => css.push_str("text-align:-webkit-left;"),
                Some("right") => css.push_str("text-align:-webkit-right;"),
                Some("justify") => css.push_str("text-align:justify;"),
                _ => {}
            }
            if let Some(v @ ("top" | "middle" | "bottom" | "baseline")) = attr("valign").map(str::to_ascii_lowercase).as_deref() {
                let _ = write!(css, "vertical-align:{v};");
            }
        }
        "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => match attr("align").map(str::to_ascii_lowercase).as_deref() {
            Some("center" | "middle") => css.push_str(if name == "div" { "text-align:-webkit-center;" } else { "text-align:center;" }),
            Some("left") => css.push_str(if name == "div" { "text-align:-webkit-left;" } else { "text-align:left;" }),
            Some("right") => css.push_str(if name == "div" { "text-align:-webkit-right;" } else { "text-align:right;" }),
            Some("justify") => css.push_str("text-align:justify;"),
            _ => {}
        },
        "font" => {
            if let Some(c) = color("color") {
                let _ = write!(css, "color:{c};");
            }
            if let Some(f) = attr("face").filter(|f| !f.contains([';', '{', '}'])) {
                let _ = write!(css, "font-family:{f};");
            }
            if let Some(size) = attr("size").and_then(legacy_font_size) {
                let _ = write!(css, "font-size:{size};");
            }
        }
        "br" => {
            // HTML §15.3.6: `clear` maps to the property.
            match attr("clear").map(str::to_ascii_lowercase).as_deref() {
                Some("left") => css.push_str("clear:left;"),
                Some("right") => css.push_str("clear:right;"),
                Some("all" | "both") => css.push_str("clear:both;"),
                _ => {}
            }
        }
        "img" => {
            if let Some(n) = pixels("border") {
                let _ = write!(css, "border-width:{n}px;border-style:solid;");
            }
            if let Some(n) = pixels("hspace") {
                let _ = write!(css, "margin-left:{n}px;margin-right:{n}px;");
            }
            if let Some(n) = pixels("vspace") {
                let _ = write!(css, "margin-top:{n}px;margin-bottom:{n}px;");
            }
            match attr("align").map(str::to_ascii_lowercase).as_deref() {
                Some("left") => css.push_str("float:left;"),
                Some("right") => css.push_str("float:right;"),
                Some("top") => css.push_str("vertical-align:top;"),
                Some("middle" | "absmiddle" | "center") => css.push_str("vertical-align:middle;"),
                Some("texttop") => css.push_str("vertical-align:text-top;"),
                Some("bottom" | "baseline") => css.push_str("vertical-align:baseline;"),
                Some("absbottom") => css.push_str("vertical-align:bottom;"),
                _ => {}
            }
        }
        "hr" => {
            if let Some(w) = dimension("width") {
                let _ = write!(css, "width:{w};");
            }
            match attr("align").map(str::to_ascii_lowercase).as_deref() {
                Some("left") => css.push_str("margin-left:0;margin-right:auto;"),
                Some("right") => css.push_str("margin-left:auto;margin-right:0;"),
                _ => {}
            }
            if let Some(c) = color("color") {
                let _ = write!(css, "border-color:{c};background-color:{c};");
            }
            // As Blink maps them (`HTMLHRElement`): a `color` or `noshade`
            // rule is solid, and `size` is its thickness, the height
            // between the two 1px borders.
            if el.attr("color").is_some() {
                css.push_str("border-style:solid;");
            } else if el.attr("noshade").is_some() {
                css.push_str("border-style:solid;border-color:gray;background-color:gray;");
            }
            if let Some(n) = pixels("size") {
                if n > 1 {
                    let _ = write!(css, "height:{}px;", n - 2);
                } else {
                    css.push_str("border-bottom-width:0;");
                }
            }
        }
        _ => {}
    }
}

/// HTML's "rules for parsing a legacy colour value", as `#rrggbb`.
fn legacy_color(v: &str) -> Option<String> {
    let v = v.trim_matches(|c: char| c.is_ascii_whitespace());
    if v.is_empty() || v.eq_ignore_ascii_case("transparent") {
        return None;
    }
    if let Some(c) = chrominos_css::named_color(&v.to_ascii_lowercase()) {
        return Some(format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b));
    }
    if v.len() == 4
        && let Some(h) = v.strip_prefix('#')
        && h.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Some(h.chars().fold(String::from("#"), |mut s, c| {
            s.push(c);
            s.push(c);
            s
        }));
    }
    let mut digits: Vec<u8> = Vec::new();
    for c in v.chars().take(128) {
        if c as u32 > 0xFFFF {
            digits.extend(b"00");
        } else {
            digits.push(if c.is_ascii_hexdigit() { c as u8 } else { b'0' });
        }
    }
    if v.starts_with('#') {
        digits.remove(0);
    }
    while digits.is_empty() || !digits.len().is_multiple_of(3) {
        digits.push(b'0');
    }
    let mut len = digits.len() / 3;
    let mut parts: Vec<&[u8]> = digits.chunks(len).collect();
    if len > 8 {
        for p in &mut parts {
            *p = &p[len - 8..];
        }
        len = 8;
    }
    while len > 2 && parts.iter().all(|p| p[0] == b'0') {
        for p in &mut parts {
            *p = &p[1..];
        }
        len -= 1;
    }
    let mut out = String::from("#");
    for p in parts {
        let two = if len == 1 { vec![b'0', p[0]] } else { p[..2].to_vec() };
        out.push_str(std::str::from_utf8(&two).ok()?);
    }
    Some(out)
}

/// `<font size>` (HTML §15.3.4): 1 to 7, or relative to 3 with a sign.
fn legacy_font_size(v: &str) -> Option<&'static str> {
    let (sign, digits) = match v.as_bytes().first()? {
        b'+' => (1, &v[1..]),
        b'-' => (-1, &v[1..]),
        _ => (0, v),
    };
    let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
    let n: i32 = digits[..end].parse().ok()?;
    let n = if sign == 0 { n } else { 3 + sign * n };
    Some(["x-small", "small", "medium", "large", "x-large", "xx-large", "xxx-large"][(n.clamp(1, 7) - 1) as usize])
}

/// HTML's "rules for parsing dimension values": leading digits (with an
/// optional fraction), then `%` for percentages; anything after is ignored.
/// Returns a CSS value (`"120px"`, `"50%"`).
fn parse_dimension_value(v: &str) -> Option<String> {
    let v = v.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let end = v.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(v.len());
    let n: f32 = v[..end].trim_end_matches('.').parse().ok()?;
    if v[end..].starts_with('%') { Some(format!("{n}%")) } else { Some(format!("{n}px")) }
}

/// Font size for absolute-size keyword `k` (0 = xx-small … 7 = xxx-large),
/// following Blink's `FontSizeFunctions`: medium is 16px, or 13px for the
/// generic monospace family.
fn keyword_font_size(k: u8, style: &ComputedStyle) -> f32 {
    const TABLE_16: [f32; 8] = [9.0, 10.0, 13.0, 16.0, 18.0, 24.0, 32.0, 48.0];
    const SCALE: [f32; 8] = [0.6, 0.75, 0.889, 1.0, 1.2, 1.5, 2.0, 3.0];
    let medium = if style.is_generic_monospace() { DEFAULT_MONOSPACE_FONT_SIZE } else { DEFAULT_FONT_SIZE };
    let k = usize::from(k.min(7));
    #[allow(clippy::float_cmp)]
    if medium == DEFAULT_FONT_SIZE { TABLE_16[k] } else { (medium * SCALE[k]).round().max(9.0) }
}

fn resolve_color(c: Color, current: Rgba) -> Rgba {
    match c {
        Color::CurrentColor => current,
        Color::Rgba(rgba) => rgba,
    }
}

fn bolder(w: u16) -> u16 {
    match w {
        0..350 => 400,
        350..550 => 700,
        _ => 900,
    }
}

fn lighter(w: u16) -> u16 {
    match w {
        0..100 => w,
        100..550 => 100,
        550..750 => 400,
        _ => 700,
    }
}

fn apply(style: &mut ComputedStyle, id: PropertyId, v: &PropertyValue, ctx: &Ctx<'_>) {
    use PropertyId as P;
    use PropertyValue as V;
    let fs = style.font_size;
    match (id, v) {
        (P::Display, V::Display(d)) => style.display = *d,
        (P::Color, V::Color(c)) => style.color = resolve_color(*c, ctx.parent.color),
        (P::BackgroundColor, V::Color(c)) => style.background_color = resolve_color(*c, style.color),
        (P::BackgroundImage, V::BackgroundImages(imgs)) => {
            style.background_image = imgs.iter().map(|i| ctx.image(i, fs, style.color)).collect();
        }
        (P::MaskImage, V::BackgroundImages(imgs)) => style.mask.image = imgs.iter().map(|i| ctx.image(i, fs, style.color)).collect(),
        (P::BackgroundSize, V::BackgroundSizes(v)) => style.background_layers.size = v.iter().map(|s| ctx.bg_size(s, fs)).collect(),
        (P::MaskSize, V::BackgroundSizes(v)) => style.mask.size = v.iter().map(|s| ctx.bg_size(s, fs)).collect(),
        (P::BackgroundPosition, V::BackgroundPositions(v)) => {
            style.background_layers.position = v.iter().map(|s| ctx.bg_position(s, fs)).collect()
        }
        (P::MaskPosition, V::BackgroundPositions(v)) => style.mask.position = v.iter().map(|s| ctx.bg_position(s, fs)).collect(),
        (P::BackgroundRepeat, V::BackgroundRepeats(v)) => style.background_layers.repeat = Arc::from(v.as_slice()),
        (P::MaskRepeat, V::BackgroundRepeats(v)) => style.mask.repeat = Arc::from(v.as_slice()),
        (P::BackgroundClip, V::BackgroundBoxes(b)) => style.background_clip = Arc::from(b.as_slice()),
        (P::BackgroundOrigin, V::BackgroundBoxes(b)) => style.background_origin = Arc::from(b.as_slice()),
        (P::BorderColor(s), V::Color(c)) => {
            style.border_color[s as usize] = resolve_color(*c, style.color);
            style.border_color_current[s as usize] = matches!(c, Color::CurrentColor);
        }
        (P::Margin(s), V::LengthPercentageAuto(l)) => style.margin[s as usize] = ctx.lpa(l, fs),
        (P::Padding(s), V::LengthPercentage(l)) => style.padding[s as usize] = ctx.non_negative_lp(l, fs),
        (P::BorderWidth(s), V::Length(l)) => style.border_width[s as usize] = ctx.length(l, fs).max(0.0),
        (P::BorderStyle(s), V::BorderStyle(b)) => style.border_style[s as usize] = *b,
        (P::Width, V::LengthPercentageAuto(l)) => {
            style.width = ctx.non_negative_lpa(l, fs);
            style.width_keyword = None;
        }
        (P::Width, V::SizeKeyword(k)) => {
            style.width = LengthPercentageAuto::Auto;
            style.width_keyword = Some(*k);
        }
        (P::Height, V::LengthPercentageAuto(l)) => {
            style.height = ctx.non_negative_lpa(l, fs);
            style.size_keywords.height = None;
        }
        (P::MinWidth, V::LengthPercentageAuto(l)) => {
            style.min_width = ctx.non_negative_lpa(l, fs);
            style.size_keywords.min_width = None;
        }
        (P::MinHeight, V::LengthPercentageAuto(l)) => {
            style.min_height = ctx.non_negative_lpa(l, fs);
            style.size_keywords.min_height = None;
        }
        // An intrinsic keyword: the length is `auto` (`none`), and layout
        // takes the size from the content.
        (P::Height, V::SizeKeyword(k)) => {
            style.height = LengthPercentageAuto::Auto;
            style.size_keywords.height = Some(*k);
        }
        (P::MinWidth, V::SizeKeyword(k)) => {
            style.min_width = LengthPercentageAuto::Auto;
            style.size_keywords.min_width = Some(*k);
        }
        (P::MaxWidth, V::SizeKeyword(k)) => {
            style.max_width = LengthPercentageAuto::Auto;
            style.size_keywords.max_width = Some(*k);
        }
        (P::MinHeight, V::SizeKeyword(k)) => {
            style.min_height = LengthPercentageAuto::Auto;
            style.size_keywords.min_height = Some(*k);
        }
        (P::MaxHeight, V::SizeKeyword(k)) => {
            style.max_height = LengthPercentageAuto::Auto;
            style.size_keywords.max_height = Some(*k);
        }
        (P::MaxWidth, V::LengthPercentageAuto(l)) => {
            style.max_width = ctx.non_negative_lpa(l, fs);
            style.size_keywords.max_width = None;
        }
        (P::MaxHeight, V::LengthPercentageAuto(l)) => {
            style.max_height = ctx.non_negative_lpa(l, fs);
            style.size_keywords.max_height = None;
        }
        (P::BoxSizing, V::BoxSizing(b)) => style.box_sizing = *b,
        (P::OverflowAnchor, V::OverflowAnchor(none)) => style.overflow_anchor_none = *none,
        (P::ObjectFit, V::ObjectFit(fit)) => style.object_fit = *fit,
        (P::ObjectPosition, V::ObjectPosition(p)) => style.object_position = ctx.bg_position(p, fs),
        (P::BoxShadow, V::BoxShadow(list)) => {
            style.box_shadow = list
                .iter()
                .map(|s| crate::computed::BoxShadow {
                    x: ctx.length(&s.x, fs),
                    y: ctx.length(&s.y, fs),
                    blur: ctx.length(&s.blur, fs).max(0.0),
                    spread: ctx.length(&s.spread, fs),
                    color: resolve_color(s.color, style.color),
                    current: matches!(s.color, Color::CurrentColor),
                    inset: s.inset,
                })
                .collect();
        }
        (P::FontFamily, V::FontFamily(f)) => style.font_family = Arc::from(f.clone()),
        (P::FontSize, V::FontSize(size)) => {
            let parent_size = ctx.parent.font_size;
            let (px, keyword) = match size {
                FontSize::Keyword(k) => (keyword_font_size(*k, style), Some(*k)),
                FontSize::Smaller => (parent_size / 1.2, None),
                FontSize::Larger => (parent_size * 1.2, None),
                // Percentages and `em` refer to the parent's font size.
                FontSize::Length(lp) => (ctx.lp(lp, parent_size).resolve(parent_size).max(0.0), None),
            };
            style.font_size = px;
            style.font_size_keyword = keyword;
        }
        (P::FontWeight, V::FontWeight(w)) => {
            style.font_weight = match w {
                FontWeight::Absolute(a) => *a,
                FontWeight::Bolder => bolder(ctx.parent.font_weight),
                FontWeight::Lighter => lighter(ctx.parent.font_weight),
            };
        }
        (P::FontStyle, V::FontStyle(s)) => style.font_style = *s,
        (P::LineHeight, V::LineHeight(lh)) => {
            style.line_height = match lh {
                SpecifiedLineHeight::Normal => LineHeight::Normal,
                SpecifiedLineHeight::Number(n) => LineHeight::Number(*n),
                SpecifiedLineHeight::Length(lp) => LineHeight::Px(ctx.lp(lp, fs).resolve(fs).max(0.0)),
            };
        }
        (P::TextAlign, V::TextAlign(t)) => style.text_align = *t,
        (P::TextDecorationLine, V::TextDecorationLine(t)) => style.text_decoration_line = *t,
        (P::TextTransform, V::TextTransform(t)) => style.text_transform = *t,
        (P::WhiteSpace, V::WhiteSpace(w)) => style.white_space = *w,
        (P::OverflowWrap, V::OverflowWrap(w)) => style.overflow_wrap = *w,
        (P::ListStyleType, V::ListStyleType(l)) => style.list_style_type = *l,
        (P::Visibility, V::Visibility(vis)) => style.visibility = *vis,
        (P::PointerEvents, V::PointerEvents(pe)) => style.pointer_events = *pe,
        (P::Float, V::Float(f)) => style.float = *f,
        (P::Clear, V::Clear(c)) => style.clear = *c,
        (P::Content, V::Content(c)) => style.content = c.clone(),
        (P::VerticalAlign, V::VerticalAlign(v)) => {
            use chrominos_css::properties::VerticalAlign as S;
            style.vertical_align = match v {
                S::Baseline => VerticalAlign::Baseline,
                S::Sub => VerticalAlign::Sub,
                S::Super => VerticalAlign::Super,
                S::TextTop => VerticalAlign::TextTop,
                S::TextBottom => VerticalAlign::TextBottom,
                S::Middle => VerticalAlign::Middle,
                S::Top => VerticalAlign::Top,
                S::Bottom => VerticalAlign::Bottom,
                S::Shift(lp) => VerticalAlign::Shift(ctx.lp(lp, fs)),
            };
        }
        (P::Position, V::Position(pos)) => style.position = *pos,
        (P::Inset(s), V::LengthPercentageAuto(l)) => style.inset[s as usize] = ctx.lpa(l, fs),
        (P::ZIndex, V::ZIndex(z)) => style.z_index = *z,
        (P::Fill, V::SvgPaint(v)) => style.fill = v.clone(),
        (P::Stroke, V::SvgPaint(v)) => style.stroke = v.clone(),
        (P::StrokeWidth, V::LengthPercentage(l)) => style.stroke_width = ctx.lp(l, fs),
        (P::ContainerType, V::ContainerType(t)) => style.container_type = *t,
        (P::JustifyItems, V::ItemAlignment(a)) => style.justify_items = *a,
        (P::JustifySelf, V::ItemAlignment(a)) => style.justify_self = *a,
        (P::GridTemplateColumns, V::TrackList(l)) => style.grid_template_columns = Arc::new(l.map(&|l| ctx.lp(l, fs))),
        (P::GridTemplateRows, V::TrackList(l)) => style.grid_template_rows = Arc::new(l.map(&|l| ctx.lp(l, fs))),
        (P::GridTemplateAreas, V::GridAreas(a)) => style.grid_template_areas = a.clone().map(Arc::new),
        (P::GridAutoColumns, V::TrackSizes(v)) => style.grid_auto_columns = v.iter().map(|t| t.map(&|l| ctx.lp(l, fs))).collect(),
        (P::GridAutoRows, V::TrackSizes(v)) => style.grid_auto_rows = v.iter().map(|t| t.map(&|l| ctx.lp(l, fs))).collect(),
        (P::GridAutoFlow, V::AutoFlow(f)) => style.grid_auto_flow = *f,
        (P::GridRowStart | P::GridColumnStart | P::GridRowEnd | P::GridColumnEnd, V::GridLine(l)) => {
            let i = match id {
                P::GridRowStart => 0,
                P::GridColumnStart => 1,
                P::GridRowEnd => 2,
                _ => 3,
            };
            if style.grid_placement[i] != *l {
                Arc::make_mut(&mut style.grid_placement)[i] = l.clone();
            }
        }
        (P::ContainerName, V::ContainerName(n)) => style.container_name = n.iter().cloned().collect(),
        (P::CaptionSide, V::CaptionBottom(b)) => style.caption_bottom = *b,
        (P::AspectRatio, V::AspectRatio(auto, r)) => style.aspect_ratio = r.map(|r| (*auto, r)),
        (P::ColumnWidth, V::ColumnWidth(w)) => {
            style.column_width = w.as_ref().map(|l| ctx.length(l, fs));
            style.multicol.0 = w.is_some();
        }
        (P::ColumnCount, V::ColumnCount(n)) => {
            style.column_count = *n;
            style.multicol.1 = n.is_some();
        }
        // The width is the specified one: the used width is zero when
        // the style draws nothing (see `layout::columns`).
        (P::ColumnRule, V::ColumnRule(w, line, c)) => style.column_rule = (ctx.length(w, fs), *line, resolve_color(*c, style.color)),
        (P::ColumnRuleWidth, V::Length(w)) => style.column_rule.0 = ctx.length(w, fs),
        (P::ColumnRuleStyle, V::BorderStyle(line)) => style.column_rule.1 = *line,
        (P::ColumnRuleColor, V::Color(c)) => style.column_rule.2 = resolve_color(*c, style.color),
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        (P::Orphans, V::Integer(n)) => style.orphans_widows.0 = (*n).clamp(1, 1000) as u16,
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        (P::Widows, V::Integer(n)) => style.orphans_widows.1 = (*n).clamp(1, 1000) as u16,
        (P::ColumnFill, V::ColumnFill(b)) => style.column_balance = *b,
        (P::BreakInside, V::ColumnFill(b)) => style.break_inside_avoid = *b,
        (P::ColumnSpan, V::ColumnFill(b)) => style.column_span_all = *b,
        (P::BreakBefore, V::ColumnFill(b)) => style.break_column.0 = *b,
        (P::BreakAfter, V::ColumnFill(b)) => style.break_column.1 = *b,
        (P::WordSpacing, V::LengthPercentage(l)) => style.word_spacing = ctx.lp(l, fs).resolve(0.0),
        (P::WebkitLineClamp, V::ColumnCount(n)) => style.line_clamp = *n,
        (P::WebkitBoxOrient, V::Names(k)) => style.legacy_box.vertical = k.first().is_some_and(|k| k == "vertical"),
        (P::WebkitBoxDirection, V::Names(k)) => style.legacy_box.reverse = k.first().is_some_and(|k| k == "reverse"),
        (P::WebkitBoxPack, V::Names(k)) => {
            style.legacy_box.pack = match k.first().map(String::as_str) {
                Some("end") => crate::computed::BoxPack::End,
                Some("center") => crate::computed::BoxPack::Center,
                Some("justify") => crate::computed::BoxPack::Justify,
                _ => crate::computed::BoxPack::Start,
            }
        }
        (P::WebkitBoxAlign, V::Names(k)) => {
            style.legacy_box.align = match k.first().map(String::as_str) {
                Some("start") => crate::computed::BoxAlign::Start,
                Some("end") => crate::computed::BoxAlign::End,
                Some("center") => crate::computed::BoxAlign::Center,
                Some("baseline") => crate::computed::BoxAlign::Baseline,
                _ => crate::computed::BoxAlign::Stretch,
            }
        }
        (P::WebkitBoxFlex, V::Number(n)) => style.legacy_box.flex = *n,
        #[allow(clippy::cast_sign_loss)]
        (P::WebkitBoxOrdinalGroup, V::Integer(n)) => style.legacy_box.ordinal_group = (*n).max(1) as u32,
        (P::LetterSpacing, V::LengthPercentage(l)) => style.letter_spacing = ctx.lp(l, fs).resolve(0.0),
        (P::ContentVisibility, V::ColumnFill(b)) => style.content_hidden = *b,
        (P::FontVariantCaps, V::ColumnFill(b)) => style.small_caps = *b,
        (P::ColumnGap, V::GapNormal) => {
            style.column_gap = LengthPercentage::ZERO;
            style.column_gap_normal = true;
        }
        (P::RowGap, V::GapNormal) => style.row_gap = LengthPercentage::ZERO,
        (P::CounterReset, V::Counters(c)) => style.counter_reset.clone_from(c),
        (P::CounterIncrement, V::Counters(c)) => style.counter_increment.clone_from(c),
        (P::CounterSet, V::Counters(c)) => style.counter_set.clone_from(c),
        (P::ClipPath, V::ClipInset(r)) => style.clip_path = r.as_ref().map(|r| [0, 1, 2, 3].map(|i| ctx.lp(&r[i], fs))),
        (P::Clip, V::ClipRect(r)) => style.clip = r.as_ref().map(|r| r.clone().map(|l| l.map(|l| ctx.length(&l, fs)))),
        (P::FlexDirection, V::FlexDirection(d)) => style.flex_direction = *d,
        (P::FlexWrap, V::FlexWrap(w)) => style.flex_wrap = *w,
        (P::FlexGrow, V::Number(n)) => style.flex_grow = *n,
        (P::FlexShrink, V::Number(n)) => style.flex_shrink = *n,
        (P::FlexBasis, V::LengthPercentageAuto(l)) => style.flex_basis = ctx.lpa(l, fs),
        (P::Order, V::Integer(o)) => style.order = *o,
        (P::JustifyContent, V::ContentAlignment(a)) => style.justify_content = *a,
        (P::AlignContent, V::ContentAlignment(a)) => style.align_content = *a,
        (P::AlignItems, V::ItemAlignment(a)) => style.align_items = *a,
        (P::AlignSelf, V::ItemAlignment(a)) => style.align_self = *a,
        (P::RowGap, V::LengthPercentage(l)) => style.row_gap = ctx.lp(l, fs),
        (P::ColumnGap, V::LengthPercentage(l)) => {
            style.column_gap = ctx.lp(l, fs);
            style.column_gap_normal = false;
        }
        (P::BorderSpacingX, V::LengthPercentage(l)) => style.border_spacing.0 = ctx.lp(l, fs).resolve(0.0),
        (P::BorderSpacingY, V::LengthPercentage(l)) => style.border_spacing.1 = ctx.lp(l, fs).resolve(0.0),
        (P::BorderCollapse, V::BorderCollapse(c)) => style.border_collapse = *c,
        (P::OverflowX, V::Overflow(o)) => style.overflow_x = *o,
        (P::OverflowY, V::Overflow(o)) => style.overflow_y = *o,
        (P::Opacity, V::Number(n)) => style.opacity = *n,
        (P::TransitionProperty, V::Names(v)) => style.transition_property = v.as_slice().into(),
        (P::TransitionDuration, V::Times(v)) => style.transition_duration = v.as_slice().into(),
        (P::TransitionDelay, V::Times(v)) => style.transition_delay = v.as_slice().into(),
        (P::TransitionTimingFunction, V::Easings(v)) => style.transition_timing_function = v.as_slice().into(),
        (P::AnimationName, V::Names(v)) => style.animation_name = v.as_slice().into(),
        (P::AnimationDuration, V::Times(v)) => style.animation_duration = v.as_slice().into(),
        (P::AnimationDelay, V::Times(v)) => style.animation_delay = v.as_slice().into(),
        (P::AnimationTimingFunction, V::Easings(v)) => style.animation_timing_function = v.as_slice().into(),
        (P::AnimationIterationCount, V::Numbers(v)) => style.animation_iteration_count = v.as_slice().into(),
        (P::AnimationDirection, V::Names(v)) => style.animation_direction = v.as_slice().into(),
        (P::AnimationFillMode, V::Names(v)) => style.animation_fill_mode = v.as_slice().into(),
        (P::AnimationPlayState, V::Names(v)) => style.animation_play_state = v.as_slice().into(),
        (P::Appearance, V::Appearance(a)) => style.appearance = *a,
        (P::Resize, V::Resize(r)) => style.resizable = *r,
        (P::Transform, V::Transform(list)) => {
            use chrominos_css::properties::TransformFunction as F;
            style.transform = list
                .iter()
                .map(|f| match f {
                    F::Matrix(m) => TransformOp::Matrix(*m),
                    F::Translate(x, y) => TransformOp::Translate(ctx.lp(x, fs), ctx.lp(y, fs)),
                    F::Scale(x, y) => TransformOp::Scale(*x, *y),
                    F::Rotate(a) => TransformOp::Rotate(*a),
                    F::Skew(x, y) => TransformOp::Skew(*x, *y),
                    F::Translate3d(x, y, z) => TransformOp::Translate3d(ctx.lp(x, fs), ctx.lp(y, fs), ctx.lp(z, fs).resolve(0.0)),
                    F::Scale3d(x, y, z) => TransformOp::Scale3d(*x, *y, *z),
                    F::Rotate3d(x, y, z, a) => TransformOp::Rotate3d(*x, *y, *z, *a),
                    F::Perspective(d) => TransformOp::Perspective(d.as_ref().map_or(f32::INFINITY, |d| ctx.lp(d, fs).resolve(0.0))),
                    F::Matrix3d(m) => TransformOp::Matrix3d(*m),
                })
                .collect();
        }
        (P::TransformOrigin, V::Pair(x, y)) => style.transform_origin = (ctx.lp(x, fs), ctx.lp(y, fs)),
        (P::BorderRadius(c), V::Pair(h, v)) => {
            style.border_radius[usize::from(c)] = (ctx.non_negative_lp(h, fs), ctx.non_negative_lp(v, fs))
        }
        (id, v) => debug_assert!(false, "type mismatch: {id:?} = {v:?}"),
    }
}

/// `base` with a keyframe's declarations applied (CSS Animations 1 §4): the
/// computed values an animation interpolates between. `var()` resolves
/// against the element's custom properties; animation properties in a
/// keyframe are ignored.
#[must_use]
pub fn keyframe_style(
    base: &ComputedStyle,
    parent: &ComputedStyle,
    declarations: &[chrominos_css::properties::Declaration],
    root_font_size: f32,
    env: &MediaEnvironment,
) -> ComputedStyle {
    let mut style = base.clone();
    let ctx = Ctx { parent, root_font_size, env };
    let customs = base.custom_properties.clone();
    let mut lookup = |name: &str| customs.get(&custom_property_id(name)).cloned();
    let initial = ComputedStyle::initial();
    for d in declarations {
        let id = d.property;
        if matches!(
            id,
            PropertyId::Custom(_)
                | PropertyId::AnimationName
                | PropertyId::AnimationDuration
                | PropertyId::AnimationTimingFunction
                | PropertyId::AnimationIterationCount
                | PropertyId::AnimationDirection
                | PropertyId::AnimationPlayState
                | PropertyId::AnimationDelay
                | PropertyId::AnimationFillMode
        ) {
            continue;
        }
        let value = match &d.value {
            DeclaredValue::Unparsed { property, tokens } => Cow::Owned(resolve_unparsed(id, property, tokens, &mut lookup)),
            other => Cow::Borrowed(other),
        };
        match &*value {
            DeclaredValue::Value(v) => apply(&mut style, id, v, &ctx),
            DeclaredValue::Inherit => copy_property(&mut style, id, parent),
            DeclaredValue::Initial => copy_property(&mut style, id, &initial),
            DeclaredValue::Unset => copy_property(&mut style, id, if id.is_inherited() { parent } else { &initial }),
            DeclaredValue::Custom(_) | DeclaredValue::Unparsed { .. } => {}
        }
    }
    style
}

/// Copies one longhand's computed value (for `inherit` / `initial` / `unset`).
fn copy_property(style: &mut ComputedStyle, id: PropertyId, from: &ComputedStyle) {
    use PropertyId as P;
    match id {
        P::Display => style.display = from.display,
        P::Color => style.color = from.color,
        P::BackgroundColor => style.background_color = from.background_color,
        P::BackgroundImage => style.background_image = Arc::clone(&from.background_image),
        P::BackgroundClip => style.background_clip = Arc::clone(&from.background_clip),
        P::BackgroundOrigin => style.background_origin = Arc::clone(&from.background_origin),
        P::BackgroundSize => style.background_layers.size = Arc::clone(&from.background_layers.size),
        P::BackgroundPosition => style.background_layers.position = Arc::clone(&from.background_layers.position),
        P::BackgroundRepeat => style.background_layers.repeat = Arc::clone(&from.background_layers.repeat),
        P::MaskImage => style.mask.image = Arc::clone(&from.mask.image),
        P::MaskSize => style.mask.size = Arc::clone(&from.mask.size),
        P::MaskPosition => style.mask.position = Arc::clone(&from.mask.position),
        P::MaskRepeat => style.mask.repeat = Arc::clone(&from.mask.repeat),
        P::Margin(s) => style.margin[s as usize] = from.margin[s as usize],
        P::Padding(s) => style.padding[s as usize] = from.padding[s as usize],
        P::BorderWidth(s) => style.border_width[s as usize] = from.border_width[s as usize],
        P::BorderStyle(s) => style.border_style[s as usize] = from.border_style[s as usize],
        P::BorderColor(s) => {
            style.border_color[s as usize] = from.border_color[s as usize];
            style.border_color_current[s as usize] = from.border_color_current[s as usize];
        }
        P::Width => {
            style.width = from.width;
            style.width_keyword = from.width_keyword;
        }
        P::Height => {
            style.height = from.height;
            style.size_keywords.height = from.size_keywords.height;
        }
        P::MinWidth => {
            style.min_width = from.min_width;
            style.size_keywords.min_width = from.size_keywords.min_width;
        }
        P::MinHeight => {
            style.min_height = from.min_height;
            style.size_keywords.min_height = from.size_keywords.min_height;
        }
        P::MaxWidth => {
            style.max_width = from.max_width;
            style.size_keywords.max_width = from.size_keywords.max_width;
        }
        P::MaxHeight => {
            style.max_height = from.max_height;
            style.size_keywords.max_height = from.size_keywords.max_height;
        }
        P::BoxSizing => style.box_sizing = from.box_sizing,
        P::OverflowAnchor => style.overflow_anchor_none = from.overflow_anchor_none,
        P::ObjectFit => style.object_fit = from.object_fit,
        P::ObjectPosition => style.object_position = from.object_position.clone(),
        P::BoxShadow => style.box_shadow = Arc::clone(&from.box_shadow),
        P::FontFamily => style.font_family = Arc::clone(&from.font_family),
        P::FontSize => {
            style.font_size = from.font_size;
            style.font_size_keyword = from.font_size_keyword;
        }
        P::FontWeight => style.font_weight = from.font_weight,
        P::FontStyle => style.font_style = from.font_style,
        P::LineHeight => style.line_height = from.line_height,
        P::TextAlign => style.text_align = from.text_align,
        P::TextDecorationLine => style.text_decoration_line = from.text_decoration_line,
        P::TextTransform => style.text_transform = from.text_transform,
        P::WhiteSpace => style.white_space = from.white_space,
        P::OverflowWrap => style.overflow_wrap = from.overflow_wrap,
        P::ListStyleType => style.list_style_type = from.list_style_type,
        P::Visibility => style.visibility = from.visibility,
        P::PointerEvents => style.pointer_events = from.pointer_events,
        P::Float => style.float = from.float,
        P::Clear => style.clear = from.clear,
        P::Content => style.content = from.content.clone(),
        P::VerticalAlign => style.vertical_align = from.vertical_align,
        P::Position => style.position = from.position,
        P::Inset(s) => style.inset[s as usize] = from.inset[s as usize],
        P::ZIndex => style.z_index = from.z_index,
        P::Clip => style.clip = from.clip,
        P::ClipPath => style.clip_path = from.clip_path,
        P::CaptionSide => style.caption_bottom = from.caption_bottom,
        P::AspectRatio => style.aspect_ratio = from.aspect_ratio,
        P::ColumnWidth => {
            style.multicol.0 = from.multicol.0;
            style.column_width = from.column_width;
        }
        P::ColumnCount => {
            style.multicol.1 = from.multicol.1;
            style.column_count = from.column_count;
        }
        P::ColumnRule => style.column_rule = from.column_rule,
        P::ColumnRuleWidth => style.column_rule.0 = from.column_rule.0,
        P::ColumnRuleStyle => style.column_rule.1 = from.column_rule.1,
        P::ColumnRuleColor => style.column_rule.2 = from.column_rule.2,
        P::Orphans => style.orphans_widows.0 = from.orphans_widows.0,
        P::Widows => style.orphans_widows.1 = from.orphans_widows.1,
        P::ColumnFill => style.column_balance = from.column_balance,
        P::BreakInside => style.break_inside_avoid = from.break_inside_avoid,
        P::ColumnSpan => style.column_span_all = from.column_span_all,
        P::BreakBefore => style.break_column.0 = from.break_column.0,
        P::BreakAfter => style.break_column.1 = from.break_column.1,
        P::WordSpacing => style.word_spacing = from.word_spacing,
        P::WebkitLineClamp => style.line_clamp = from.line_clamp,
        P::WebkitBoxOrient => style.legacy_box.vertical = from.legacy_box.vertical,
        P::WebkitBoxDirection => style.legacy_box.reverse = from.legacy_box.reverse,
        P::WebkitBoxPack => style.legacy_box.pack = from.legacy_box.pack,
        P::WebkitBoxAlign => style.legacy_box.align = from.legacy_box.align,
        P::WebkitBoxFlex => style.legacy_box.flex = from.legacy_box.flex,
        P::WebkitBoxOrdinalGroup => style.legacy_box.ordinal_group = from.legacy_box.ordinal_group,
        P::LetterSpacing => style.letter_spacing = from.letter_spacing,
        P::ContentVisibility => style.content_hidden = from.content_hidden,
        P::FontVariantCaps => style.small_caps = from.small_caps,
        P::CounterReset => style.counter_reset.clone_from(&from.counter_reset),
        P::CounterIncrement => style.counter_increment.clone_from(&from.counter_increment),
        P::CounterSet => style.counter_set.clone_from(&from.counter_set),
        P::Fill => style.fill = from.fill.clone(),
        P::Stroke => style.stroke = from.stroke.clone(),
        P::StrokeWidth => style.stroke_width = from.stroke_width,
        P::ContainerType => style.container_type = from.container_type,
        P::JustifyItems => style.justify_items = from.justify_items,
        P::JustifySelf => style.justify_self = from.justify_self,
        P::GridTemplateColumns => style.grid_template_columns = Arc::clone(&from.grid_template_columns),
        P::GridTemplateRows => style.grid_template_rows = Arc::clone(&from.grid_template_rows),
        P::GridTemplateAreas => style.grid_template_areas = from.grid_template_areas.clone(),
        P::GridAutoColumns => style.grid_auto_columns = Arc::clone(&from.grid_auto_columns),
        P::GridAutoRows => style.grid_auto_rows = Arc::clone(&from.grid_auto_rows),
        P::GridAutoFlow => style.grid_auto_flow = from.grid_auto_flow,
        P::GridRowStart | P::GridColumnStart | P::GridRowEnd | P::GridColumnEnd => {
            let i = match id {
                P::GridRowStart => 0,
                P::GridColumnStart => 1,
                P::GridRowEnd => 2,
                _ => 3,
            };
            if style.grid_placement[i] != from.grid_placement[i] {
                Arc::make_mut(&mut style.grid_placement)[i] = from.grid_placement[i].clone();
            }
        }
        P::ContainerName => style.container_name = Arc::clone(&from.container_name),
        P::FlexDirection => style.flex_direction = from.flex_direction,
        P::FlexWrap => style.flex_wrap = from.flex_wrap,
        P::FlexGrow => style.flex_grow = from.flex_grow,
        P::FlexShrink => style.flex_shrink = from.flex_shrink,
        P::FlexBasis => style.flex_basis = from.flex_basis,
        P::Order => style.order = from.order,
        P::JustifyContent => style.justify_content = from.justify_content,
        P::AlignContent => style.align_content = from.align_content,
        P::AlignItems => style.align_items = from.align_items,
        P::AlignSelf => style.align_self = from.align_self,
        P::RowGap => style.row_gap = from.row_gap,
        P::ColumnGap => {
            style.column_gap = from.column_gap;
            style.column_gap_normal = from.column_gap_normal;
        }
        P::BorderSpacingX => style.border_spacing.0 = from.border_spacing.0,
        P::BorderSpacingY => style.border_spacing.1 = from.border_spacing.1,
        P::BorderCollapse => style.border_collapse = from.border_collapse,
        P::OverflowX => style.overflow_x = from.overflow_x,
        P::OverflowY => style.overflow_y = from.overflow_y,
        P::Opacity => style.opacity = from.opacity,
        P::TransitionProperty => style.transition_property = Arc::clone(&from.transition_property),
        P::TransitionDuration => style.transition_duration = Arc::clone(&from.transition_duration),
        P::TransitionDelay => style.transition_delay = Arc::clone(&from.transition_delay),
        P::TransitionTimingFunction => style.transition_timing_function = Arc::clone(&from.transition_timing_function),
        P::AnimationName => style.animation_name = Arc::clone(&from.animation_name),
        P::AnimationDuration => style.animation_duration = Arc::clone(&from.animation_duration),
        P::AnimationDelay => style.animation_delay = Arc::clone(&from.animation_delay),
        P::AnimationTimingFunction => style.animation_timing_function = Arc::clone(&from.animation_timing_function),
        P::AnimationIterationCount => style.animation_iteration_count = Arc::clone(&from.animation_iteration_count),
        P::AnimationDirection => style.animation_direction = Arc::clone(&from.animation_direction),
        P::AnimationFillMode => style.animation_fill_mode = Arc::clone(&from.animation_fill_mode),
        P::AnimationPlayState => style.animation_play_state = Arc::clone(&from.animation_play_state),
        P::Appearance => style.appearance = from.appearance,
        P::Resize => style.resizable = from.resizable,
        P::Transform => style.transform = Arc::clone(&from.transform),
        P::TransformOrigin => style.transform_origin = from.transform_origin,
        P::BorderRadius(c) => style.border_radius[usize::from(c)] = from.border_radius[usize::from(c)],
        P::Custom(_) => {} // resolved before the other properties
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn removed_elements_leave_the_style_cache() {
        // NFR-PERF-32: the cache's entries hold their elements' styles; an
        // element no pass reaches again (removed) loses its entry.
        let mut doc = chrominos_html_for_tests::parse("<html><body><div id=a></div></body></html>");
        let body = doc.body().expect("body");
        let sheets = [Arc::new(Stylesheet::parse("p { color: red } .x { margin: 1px }"))];
        let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false }, scripting: false, undisplayed: false, container_sizes: None, animated_visibility: None };
        let mut cache = StyleCache::default();
        for _ in 0..(StyleCache::SWEEP * 3) {
            let p = doc.create_element("p", vec![chrominos_dom::Attribute::new("class", "x")]);
            doc.append_child(body, p);
            let _ = compute_styles_cached(&doc, &ctx, &mut cache);
            doc.detach(p);
        }
        let _ = compute_styles_cached(&doc, &ctx, &mut cache);
        let held = cache.entries.iter().filter(|e| e.is_some()).count();
        let live = doc.descendants(doc.root()).filter(|&n| doc.node(n).as_element().is_some()).count();
        assert!(held <= live + StyleCache::SWEEP as usize, "{held} entries for {live} elements");
    }

    #[test]
    fn the_sheet_memo_is_bounded() {
        // A page replacing a large sheet: the memo keeps a bounded amount.
        let big = "a { color: red }\n".repeat(SHEET_MEMO_BYTES / 4 / 17);
        for i in 0..40 {
            let _ = parsed_sheet(&format!("{big}.v{i} {{ color: blue }}"));
        }
        let bytes: usize = SHEETS.with_borrow(|m| m.current.keys().chain(m.old.keys()).map(String::len).sum());
        assert!(bytes <= 2 * SHEET_MEMO_BYTES, "{bytes} bytes of sheet text kept");
    }

    #[test]
    fn sheets_in_use_are_not_parsed_again() {
        // Every style pass asks for the sheets in use: if they fit, none is
        // parsed twice, however many other texts come and go.
        let used: Vec<String> = (0..3).map(|i| format!("{}.u{i} {{ color: blue }}", "b { color: red }\n".repeat(SHEET_MEMO_BYTES / 5 / 17))).collect();
        let start = SHEETS.with_borrow(|m| m.parsed);
        for pass in 0..30 {
            for t in &used {
                let _ = parsed_sheet(t);
            }
            let _ = parsed_sheet(&format!("{}.once{pass} {{ color: green }}", "i { color: red }\n".repeat(SHEET_MEMO_BYTES / 8 / 17)));
        }
        let parsed = SHEETS.with_borrow(|m| m.parsed) - start;
        assert_eq!(parsed, 3 + 30, "each sheet in use parsed once");
    }

    use super::*;
    use chrominos_css::properties::{FontFamily, TextAlign};

    fn styles(html: &str, css: &str) -> (Document, StyleMap) {
        let doc = chrominos_html_for_tests::parse(html);
        let sheets = [Arc::new(Stylesheet::parse(css))];
        let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false }, scripting: false, undisplayed: false, container_sizes: None, animated_visibility: None };
        let map = compute_styles(&doc, &ctx);
        (doc, map)
    }

    /// Extensions' injected sheets cascade before the page's: the page
    /// wins at equal specificity, `!important` wins over it (Chrome, with
    /// a content script's `css`).
    #[test]
    fn injected_sheets_come_before_the_pages() {
        let mut doc = chrominos_html_for_tests::parse("<html><body><p id=\"t\">T</p><p id=\"u\">U</p></body></html>");
        doc.injected_sheets.push("#t { color: rgb(255, 0, 0) } #u { color: rgb(255, 0, 0) !important }".into());
        let sheets = [Arc::new(Stylesheet::parse("#t { color: rgb(0, 0, 255) } #u { color: rgb(0, 0, 255) }"))];
        let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false }, scripting: false, undisplayed: false, container_sizes: None, animated_visibility: None };
        let map = compute_styles(&doc, &ctx);
        assert_eq!(by_id(&doc, &map, "t").color, chrominos_css::values::Rgba { r: 0, g: 0, b: 255, a: 255 });
        assert_eq!(by_id(&doc, &map, "u").color, chrominos_css::values::Rgba { r: 255, g: 0, b: 0, a: 255 });
    }

    fn by_id<'a>(doc: &Document, map: &'a StyleMap, id: &str) -> &'a ComputedStyle {
        let n = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().and_then(|e| e.id()) == Some(id)).unwrap();
        map.get(n).unwrap()
    }

    /// Minimal stand-in for the HTML parser so this crate's tests don't
    /// depend on `chrominos-html` (which sits in a parallel layer).
    mod chrominos_html_for_tests {
        use chrominos_dom::{Attribute, Document};

        /// Parses a tiny subset: `<tag attr="v">…</tag>` nesting, no text.
        pub fn parse(src: &str) -> Document {
            let mut doc = Document::new();
            let mut stack = vec![doc.root()];
            let mut rest = src;
            while let Some(lt) = rest.find('<') {
                rest = &rest[lt + 1..];
                let gt = rest.find('>').unwrap();
                let tag = &rest[..gt];
                rest = &rest[gt + 1..];
                if let Some(_end) = tag.strip_prefix('/') {
                    stack.pop();
                    continue;
                }
                let mut parts = tag.splitn(2, ' ');
                let name = parts.next().unwrap();
                let mut attrs = Vec::new();
                if let Some(a) = parts.next() {
                    for kv in a.split("\" ") {
                        let (k, v) = kv.split_once('=').unwrap();
                        attrs.push(Attribute::new(k.trim(), v.trim_matches('"')));
                    }
                }
                let el = doc.create_element(name, attrs);
                doc.append_child(*stack.last().unwrap(), el);
                stack.push(el);
            }
            doc
        }
    }

    #[test]
    fn form_controls_author_styling_and_placeholder() {
        let (doc, map) = styles(
            "<html><body><input id=\"a\"></input><input id=\"b\" class=\"x\"></input><input id=\"c\" placeholder=\"hi\"></input><input id=\"d\" type=\"hidden\"></input></body></html>",
            ".x { border: 0; appearance: none } input::placeholder { color: red }",
        );
        let a = by_id(&doc, &map, "a");
        assert_eq!(a.appearance, chrominos_css::properties::Appearance::Auto);
        assert!(!a.author_border && !a.author_background);
        assert_eq!(a.border_width[0], 2.0, "UA `2px inset`");
        assert_eq!(a.font_size, 13.333_333);
        let b = by_id(&doc, &map, "b");
        assert!(b.author_border && !b.author_background);
        assert_eq!(b.appearance, chrominos_css::properties::Appearance::None);
        let c = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().and_then(|e| e.id()) == Some("c")).unwrap();
        assert_eq!(map.placeholder(c).unwrap().color, Rgba::rgb(255, 0, 0));
        assert!(map.placeholder(map_node(&doc, "a")).is_none(), "no placeholder attribute");
        assert!(map.get(map_node(&doc, "d")).is_none(), "hidden inputs are display: none");
    }

    fn map_node(doc: &Document, id: &str) -> NodeId {
        doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().and_then(|e| e.id()) == Some(id)).unwrap()
    }

    #[test]
    fn ua_defaults() {
        let (doc, map) = styles("<html><body id=\"b\"><h1 id=\"h\"></h1><p id=\"p\"></p></body></html>", "");
        let body = by_id(&doc, &map, "b");
        assert_eq!(body.display, Display::Block);
        assert_eq!(body.margin[0], LengthPercentageAuto::Px(8.0));
        let h1 = by_id(&doc, &map, "h");
        assert_eq!(h1.font_size, 32.0);
        assert_eq!(h1.font_weight, 700);
        assert!(matches!(h1.margin[0], LengthPercentageAuto::Px(v) if (v - 21.44).abs() < 0.01));
        let p = by_id(&doc, &map, "p");
        assert_eq!(p.margin[2], LengthPercentageAuto::Px(16.0));
    }

    #[test]
    fn specificity_order_and_important() {
        let (doc, map) = styles(
            "<html><body><div id=\"d\" class=\"c\"></div></body></html>",
            "#d { color: red } .c { color: blue } div { color: green !important }",
        );
        assert_eq!(by_id(&doc, &map, "d").color, Rgba::rgb(0, 128, 0));
    }

    #[test]
    fn cascade_layers_order_rules() {
        // Declared order theme < base < utilities; unlayered beats every
        // layer; a layer's own rules beat its sub-layers; `!important`
        // reverses layer order; hints sit below layers; inline beats all.
        let (doc, map) = styles(
            "<html><body><div id=\"a\" class=\"x\"></div><div id=\"b\" class=\"x\"></div><div id=\"c\"></div><img id=\"i\" height=\"50\"><p id=\"p\" class=\"x\" style=\"color: rgb(9, 9, 9)\"></p><div id=\"n\"></div></body></html>",
            "@layer theme, base, utilities;\
             @layer utilities { .x { color: rgb(0, 0, 3) } #c { color: rgb(0, 0, 3) !important } }\
             @layer base { #a { color: rgb(0, 0, 2) } #c { color: rgb(0, 0, 2) !important } img { height: auto; width: 7px } }\
             #b { color: rgb(0, 0, 9) }\
             @layer base.inner { #n { color: rgb(1, 0, 0) } }\
             @layer base { #n { color: rgb(2, 0, 0) } }\
             @layer { #n { width: 3px } }\
             @layer theme { .x, #c { color: rgb(0, 0, 1) } }",
        );
        assert_eq!(by_id(&doc, &map, "a").color, Rgba::rgb(0, 0, 3), "a later layer beats a more specific selector in an earlier one");
        assert_eq!(by_id(&doc, &map, "b").color, Rgba::rgb(0, 0, 9), "unlayered beats layered");
        assert_eq!(by_id(&doc, &map, "c").color, Rgba::rgb(0, 0, 2), "!important: earlier layer wins");
        assert_eq!(by_id(&doc, &map, "n").color, Rgba::rgb(2, 0, 0), "a layer's own rules beat its sub-layers");
        assert_eq!(by_id(&doc, &map, "p").color, Rgba::rgb(9, 9, 9), "the style attribute beats every layer");
        assert!(by_id(&doc, &map, "i").height.is_auto(), "a layered rule beats the height attribute");
    }

    #[test]
    fn inline_style_wins_and_inherits() {
        let (doc, map) = styles(
            "<html><body id=\"b\" style=\"color: red; text-align: center\"><div id=\"d\"></div></body></html>",
            "#b { color: blue }",
        );
        let d = by_id(&doc, &map, "d");
        assert_eq!(d.color, Rgba::rgb(255, 0, 0));
        assert_eq!(d.text_align, TextAlign::Center);
    }

    #[test]
    fn em_units_and_currentcolor() {
        let (doc, map) = styles(
            "<html><body><div id=\"d\"></div></body></html>",
            "div { font-size: 20px; padding: 1em; color: lime; border: 2.5px solid }",
        );
        let d = by_id(&doc, &map, "d");
        assert_eq!(d.padding[0], LengthPercentage::Px(20.0));
        assert_eq!(d.border_color[3], Rgba::rgb(0, 255, 0));
        assert_eq!(d.border_width[1], 2.0, "border widths floor to whole px");
    }

    #[test]
    fn flex_items_are_blockified_and_do_not_float() {
        let (doc, map) = styles(
            r#"<html><body><div id="f"><span id="s"></span><span id="fl"></span></div></body></html>"#,
            "#f{display:inline-flex;flex-flow:column wrap} #fl{float:left;display:inline-block} #s{flex:2}",
        );
        assert_eq!(by_id(&doc, &map, "f").display, Display::InlineFlex);
        assert_eq!(by_id(&doc, &map, "f").flex_direction, chrominos_css::properties::FlexDirection::Column);
        assert_eq!(by_id(&doc, &map, "s").display, Display::Block);
        assert_eq!(by_id(&doc, &map, "s").flex_grow, 2.0);
        assert_eq!(by_id(&doc, &map, "fl").display, Display::Block);
        assert!(!by_id(&doc, &map, "fl").is_floating());
    }

    #[test]
    fn image_dimension_attributes_are_hints() {
        assert_eq!(parse_dimension_value("120"), Some("120px".into()));
        assert_eq!(parse_dimension_value(" 50%"), Some("50%".into()));
        assert_eq!(parse_dimension_value("80px"), Some("80px".into()));
        assert_eq!(parse_dimension_value("abc"), None);
        let (doc, map) = styles(
            r#"<html><body><img id="a" width="120" height="40"></img><img id="b" width="120"></img></body></html>"#,
            "#b{width:10px}",
        );
        assert_eq!(by_id(&doc, &map, "a").width, LengthPercentageAuto::Px(120.0));
        assert_eq!(by_id(&doc, &map, "a").height, LengthPercentageAuto::Px(40.0));
        assert_eq!(by_id(&doc, &map, "b").width, LengthPercentageAuto::Px(10.0), "author CSS beats the hint");
    }

    #[test]
    fn floats_and_absolute_positioning_blockify() {
        let (doc, map) = styles(
            r#"<html><body><span id="f"></span><span id="a"></span></body></html>"#,
            "#f{float:left} #a{position:absolute; float:right; top:10%; z-index:2}",
        );
        let f = by_id(&doc, &map, "f");
        assert_eq!(f.display, Display::Block);
        assert!(f.is_floating());
        let a = by_id(&doc, &map, "a");
        assert_eq!(a.display, Display::Block);
        assert!(!a.is_floating(), "absolute positioning forces float: none");
        assert_eq!(a.inset[0], LengthPercentageAuto::Percent(10.0));
        assert_eq!(a.z_index, Some(2));
    }

    #[test]
    fn monospace_quirk() {
        let (doc, map) =
            styles("<html><body><pre id=\"p\"></pre><div id=\"d\" style=\"font-family: monospace, serif\"></div></body></html>", "");
        assert_eq!(by_id(&doc, &map, "p").font_size, 13.0);
        assert_eq!(&*by_id(&doc, &map, "p").font_family, &[FontFamily::Monospace]);
        assert_eq!(by_id(&doc, &map, "d").font_size, 16.0);
    }

    #[test]
    fn display_none_subtree_has_no_styles() {
        let (doc, map) = styles("<html><body><div id=\"d\" style=\"display:none\"><p id=\"p\"></p></div></body></html>", "");
        let p = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.local_name == "p")).unwrap();
        assert!(map.get(p).is_none());
    }

    #[test]
    fn border_style_none_zeroes_width() {
        let (doc, map) = styles("<html><body><div id=\"d\"></div></body></html>", "div { border-width: 5px }");
        assert_eq!(by_id(&doc, &map, "d").border_width, [0.0; 4]);
    }

    #[test]
    fn inherit_keyword_and_decorations() {
        let (doc, map) = styles(
            "<html><body><div id=\"a\" style=\"text-decoration: underline; color: red\"><span id=\"s\" style=\"color: blue; margin-left: inherit\"></span></div></body></html>",
            "",
        );
        let s = by_id(&doc, &map, "s");
        assert!(s.applied_text_decorations.underline);
        assert_eq!(s.text_decoration_color, Rgba::rgb(255, 0, 0));
        assert_eq!(s.color, Rgba::rgb(0, 0, 255));
    }

    /// FR-CSS-27: a link's underline does not reach into the atomic
    /// inlines, floats and positioned boxes inside it (CSS 2 §16.3.1).
    #[test]
    fn decorations_stop_at_atomic_and_out_of_flow_boxes() {
        let (doc, map) = styles(
            "<html><body><a id=\"a\"><span id=\"in\"></span><span id=\"ib\"><b id=\"deep\"></b></span><span id=\"fl\"></span><span id=\"abs\"></span><span id=\"own\"></span></a></body></html>",
            "a { text-decoration: underline } #ib { display: inline-block } #fl { float: left } #abs { position: absolute } \
             #own { display: inline-flex; text-decoration: line-through }",
        );
        let deco = |id| by_id(&doc, &map, id).applied_text_decorations;
        assert!(deco("in").underline);
        assert!(!deco("ib").underline && !deco("deep").underline && !deco("fl").underline && !deco("abs").underline);
        assert!(deco("own").line_through && !deco("own").underline);
    }

    #[test]
    fn custom_properties_cascade_and_inherit() {
        let (doc, map) = styles(
            "<html><body><div id=\"a\"><p id=\"b\"></p><p id=\"c\" class=\"o\"></p></div><p id=\"d\"></p></body></html>",
            ":root { --gap: 4px; --fg: red } \
             #a { --gap: 10px; --pad: var(--gap) calc(var(--gap) * 2); padding: var(--pad); color: var(--fg) } \
             p { margin: var(--gap); color: var(--missing, blue) } \
             .o { --gap: initial; width: var(--gap, 33px); color: var(--missing) }",
        );
        let a = by_id(&doc, &map, "a");
        assert_eq!(
            a.padding,
            [LengthPercentage::Px(10.0), LengthPercentage::Px(20.0), LengthPercentage::Px(10.0), LengthPercentage::Px(20.0)]
        );
        assert_eq!(a.color, Rgba::rgb(255, 0, 0));
        assert_eq!(by_id(&doc, &map, "b").margin[0], LengthPercentageAuto::Px(10.0), "inherited from #a");
        assert_eq!(by_id(&doc, &map, "d").margin[0], LengthPercentageAuto::Px(4.0), "from :root");
        assert_eq!(by_id(&doc, &map, "b").color, Rgba::rgb(0, 0, 255), "fallback");
        let c = by_id(&doc, &map, "c");
        assert_eq!(c.width, LengthPercentageAuto::Px(33.0), "`initial` makes the variable guaranteed-invalid");
        assert_eq!(c.margin[0], LengthPercentageAuto::Px(0.0), "invalid at computed-value time: unset");
        assert_eq!(c.color, Rgba::rgb(255, 0, 0), "color unset: inherited");
    }

    #[test]
    fn custom_property_cycles_are_invalid() {
        let (doc, map) = styles(
            "<html><body><div id=\"a\"></div></body></html>",
            "#a { --x: var(--y); --y: var(--x); --z: var(--z, 1px); width: var(--x, 5px); height: var(--z, 6px) }",
        );
        let a = by_id(&doc, &map, "a");
        assert_eq!(a.width, LengthPercentageAuto::Px(5.0));
        assert_eq!(a.height, LengthPercentageAuto::Px(6.0));
    }

    #[test]
    fn calc_resolves_relative_units() {
        let (doc, map) = styles(
            "<html><body><div id=\"a\"></div></body></html>",
            "#a { font-size: calc(10px + 50%); width: calc(100% - 2em); height: max(10vh, 20px); padding-left: calc(10px - 20px); \
                  margin-left: min(10px, 2em); line-height: calc(1em + 4px) }",
        );
        let a = by_id(&doc, &map, "a");
        assert_eq!(a.font_size, 18.0);
        assert_eq!(a.width, LengthPercentageAuto::Calc { px: -36.0, percent: 100.0 });
        assert_eq!(a.width.resolve(200.0), Some(164.0));
        assert_eq!(a.height, LengthPercentageAuto::Px(60.0));
        assert_eq!(a.padding[3], LengthPercentage::Px(0.0), "negative calc clamps for padding");
        assert_eq!(a.margin[3], LengthPercentageAuto::Px(10.0));
        assert_eq!(a.line_height, LineHeight::Px(22.0));
    }

    #[test]
    fn noscript_hidden_only_with_scripting() {
        let doc = chrominos_html_for_tests::parse("<html><body><noscript id=\"n\"></noscript></body></html>");
        let n = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().and_then(|e| e.id()) == Some("n")).unwrap();
        let sheets = [Arc::new(Stylesheet::parse("noscript { display: block !important }"))];
        for (scripting, shown) in [(false, true), (true, false)] {
            let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false }, scripting, undisplayed: false, container_sizes: None, animated_visibility: None };
            assert_eq!(compute_styles(&doc, &ctx).get(n).is_some(), shown, "scripting = {scripting}");
        }
    }

    #[test]
    fn before_and_after_generate_boxes() {
        let doc = chrominos_html_for_tests::parse(
            "<html><body><a id=\"a\" href=\"/x\" title=\"T\">l</a><p id=\"p\"></p><img id=\"i\"></body></html>",
        );
        let id = |name: &str| doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().and_then(|e| e.id()) == Some(name)).unwrap();
        let sheets = [Arc::new(Stylesheet::parse(
            "a::before { content: \"<\" attr(title) open-quote; color: red } a:after { content: close-quote counter(c) }\
             p::before { content: none } p::after { content: normal } img::before { content: 'x' }",
        ))];
        let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false }, scripting: false, undisplayed: false, container_sizes: None, animated_visibility: None };
        let map = compute_styles(&doc, &ctx);
        let before = map.generated(id("a"), false).unwrap();
        assert_eq!(before.text, "<T\u{201C}");
        assert_eq!(before.style.display, Display::Inline, "pseudo-elements are inline by default");
        assert_eq!(map.generated(id("a"), true).unwrap().text, "\u{201D}0", "legacy single-colon syntax; a counter nothing set is 0");
        assert!(map.generated(id("p"), false).is_none() && map.generated(id("p"), true).is_none());
        assert!(map.generated(id("i"), false).is_none(), "replaced elements have no ::before");
    }

    /// The document for `html` (the tests' subset: every element closed,
    /// attributes in double quotes, no text), styled with `css`.
    fn styled(html: &str, css: &str, quirks: bool) -> (Document, StyleMap) {
        let mut doc = chrominos_html_for_tests::parse(&format!("<html><body>{html}</body></html>"));
        doc.quirks_mode = quirks;
        let sheets = [Arc::new(Stylesheet::parse(css))];
        let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false }, scripting: false, undisplayed: false, container_sizes: None, animated_visibility: None };
        let map = compute_styles(&doc, &ctx);
        (doc, map)
    }

    fn node(doc: &Document, name: &str) -> NodeId {
        doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().and_then(|e| e.id()) == Some(name)).unwrap()
    }

    #[test]
    fn counters_count_in_document_order_and_nest() {
        let (doc, map) = styled(
            "<h3 id=\"h1\"></h3><h4 id=\"s1\"></h4><h4 id=\"s2\"></h4><div class=\"skip\"></div><h3 id=\"h2\"></h3><h4 id=\"s3\"></h4>\
             <ol><li id=\"l1\"><ol><li id=\"l2\"></li><li id=\"l3\"></li></ol></li><li id=\"l4\"></li></ol>",
            "body { counter-reset: sec } h3 { counter-reset: sub } h3::before { counter-increment: sec; content: counter(sec, upper-roman) \". \" }\
             h4::before { counter-increment: sub; content: counter(sec) \".\" counter(sub, lower-alpha) }\
             .skip { display: none; counter-increment: sec 10 }\
             ol { counter-reset: item } li::before { counter-increment: item; content: counters(item, \"-\") }",
            false,
        );
        let text = |name: &str| map.generated(node(&doc, name), false).unwrap().text.clone();
        assert_eq!([text("h1"), text("h2")], ["I. ", "II. "], "an element without a box does not count");
        assert_eq!([text("s1"), text("s2"), text("s3")], ["1.a", "1.b", "2.a"], "counter-reset starts over");
        assert_eq!([text("l1"), text("l2"), text("l3"), text("l4")], ["1", "1-1", "1-2", "2"], "counters() joins the nested ones");
        assert_eq!(counter_text(4, "lower-roman"), "iv");
        assert_eq!(counter_text(28, "upper-alpha"), "AB");
        assert_eq!(counter_text(7, "decimal-leading-zero"), "07");
    }

    /// What a `:has()` tests for can be ruled out by a Bloom filter of
    /// what is below an element (its tags, ids, classes, attributes, their
    /// values and states); one that is there never is.
    #[test]
    fn has_finds_what_is_below_by_value_state_and_case() {
        let html = "<div id=\"v\"><p data-x=\"1\"></p></div><div id=\"nv\"><p data-x=\"2\"></p></div>\
            <div id=\"h\"><p><b id=\"over\"></b></p></div><div id=\"nh\"><p></p></div>\
            <div id=\"c\"><i class=\"Big x\"></i></div>\
            <div id=\"d\"><i id=\"deep\"><u title=\"t\"></u></i></div><div id=\"l\"><i lang=\"en-GB\"></i></div>";
        let css = "div:has([data-x=\"1\"]) { margin-top: 1px } div:has(:hover) { margin-left: 2px } \
            div:has(.Big) { padding-top: 4px } div:has(.x.Big) { padding-left: 5px } \
            div:has(#deep > [title=\"t\"]) { padding-right: 6px } div:has([lang|=\"en\"]) { padding-bottom: 7px } \
            div:has([data-x=\"1\" i]) { margin-bottom: 8px }";
        for quirks in [false, true] {
            let mut doc = chrominos_html_for_tests::parse(&format!("<html><body>{html}</body></html>"));
            doc.quirks_mode = quirks;
            doc.interaction.hover = Some(node(&doc, "over"));
            let sheets = [Arc::new(Stylesheet::parse(css))];
            let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false }, scripting: false, undisplayed: false, container_sizes: None, animated_visibility: None };
            let map = compute_styles(&doc, &ctx);
            let st = |id: &str| by_id(&doc, &map, id);
            let px = |l: &LengthPercentageAuto| match l {
                LengthPercentageAuto::Px(v) => *v,
                _ => -1.0,
            };
            assert_eq!(px(&st("v").margin[0]), 1.0, "an attribute's value below");
            assert_eq!(px(&st("nv").margin[0]), 0.0, "another value");
            assert_eq!(px(&st("h").margin[3]), 2.0, ":hover below");
            assert_eq!(px(&st("nh").margin[3]), 0.0, "nothing hovered below");
            assert_eq!(st("c").padding[0], LengthPercentage::Px(4.0), "a class in mixed case");
            assert_eq!(st("c").padding[3], LengthPercentage::Px(5.0), "two classes on one element");
            assert_eq!(st("d").padding[1], LengthPercentage::Px(6.0), "an id and an attribute further down");
            assert_eq!(st("l").padding[2], LengthPercentage::Px(7.0), "|= is not tested by its whole value");
            assert_eq!(px(&st("v").margin[2]), 8.0, "a case-insensitive value");
            assert_eq!(st("nv").padding, [LengthPercentage::Px(0.0); 4], "quirks {quirks}");
        }
    }

    #[test]
    fn quotes_nest() {
        let (doc, map) = styled("<q id=\"a\"><q id=\"b\"></q></q><q id=\"c\"></q>", "", false);
        let text = |name: &str, after: bool| map.generated(node(&doc, name), after).unwrap().text.clone();
        assert_eq!(
            [text("a", false), text("b", false), text("b", true), text("a", true)],
            ["\u{201C}", "\u{2018}", "\u{2019}", "\u{201D}"]
        );
        assert_eq!(text("c", false), "\u{201C}", "back at the outer level");
    }

    #[test]
    fn sizing_keywords_ratio_and_columns_compute() {
        let (doc, map) = styled(
            "<div id=\"a\"></div><div id=\"b\"></div><img id=\"i\" width=\"250\" height=\"125\"></img><img id=\"j\" width=\"250\"></img><div id=\"m\"></div>",
            "#a { width: max-content; aspect-ratio: 16 / 9 } #b { width: fit-content; width: 10px; aspect-ratio: auto 2 } #m { column-width: 30em }",
            false,
        );
        let style = |name: &str| map.get(node(&doc, name)).unwrap();
        assert_eq!(style("a").width_keyword, Some(chrominos_css::properties::SizeKeyword::MaxContent));
        assert!(style("a").width.is_auto());
        assert_eq!(style("a").aspect_ratio.map(|(auto, r)| (auto, (r * 1000.0).round())), Some((false, 1778.0)));
        assert_eq!(style("b").width_keyword, None, "a later length replaces the keyword");
        assert_eq!(style("b").aspect_ratio, Some((true, 2.0)));
        assert_eq!(style("i").aspect_ratio, Some((true, 2.0)), "width and height attributes give `auto w / h`");
        assert_eq!(style("j").aspect_ratio, None);
        assert_eq!(style("m").multicol, (true, false));
    }

    #[test]
    fn columns_spacing_small_caps_and_content_visibility_compute() {
        let (doc, map) = styled(
            "<div id=\"m\"><p id=\"p\"></p></div><div id=\"n\"></div><div id=\"h\" hidden=\"until-found\"></div><div id=\"g\" hidden=\"\"></div>",
            "#m { columns: 3 12em; column-gap: 20px; column-rule: 2px dotted red; column-fill: auto; font: small-caps 10px serif; word-spacing: -0.5em; letter-spacing: 2px } \
             #p { break-inside: avoid } #n { column-count: 2; font-variant: small-caps; font-variant: normal; letter-spacing: normal }",
            false,
        );
        let style = |name: &str| map.get(node(&doc, name)).unwrap();
        let m = style("m");
        assert_eq!((m.column_count, m.column_width, m.column_gap_normal, m.column_balance), (Some(3), Some(120.0), false, false));
        assert_eq!((m.column_rule.0, m.column_rule.1), (2.0, chrominos_css::properties::BorderStyle::Dotted));
        assert!(m.small_caps);
        assert_eq!((m.word_spacing, m.letter_spacing), (-5.0, 2.0));
        let p = style("p");
        assert!(p.break_inside_avoid);
        assert!(p.small_caps, "small capitals inherit");
        assert_eq!((p.word_spacing, p.letter_spacing), (-5.0, 2.0), "spacing inherits, as a length");
        assert_eq!(p.column_count, None, "columns do not inherit");
        let n = style("n");
        assert_eq!((n.column_count, n.column_width, n.column_gap_normal, n.column_balance), (Some(2), None, true, true));
        assert!(!n.small_caps);
        assert!(style("h").content_hidden, "hidden=until-found keeps the box and skips its contents");
        assert_ne!(style("h").display, chrominos_css::properties::Display::None);
        assert!(
            map.get(node(&doc, "g")).is_none_or(|s| s.display == chrominos_css::properties::Display::None),
            "plain hidden is display: none"
        );
    }

    #[test]
    fn legacy_attributes_are_presentational_hints() {
        let (doc, map) = styled(
            "<table id=\"t\" width=\"85%\" cellpadding=\"4\" bgcolor=\"#f6f6ef\"><tbody><tr><td id=\"d\" width=\"18\" bgcolor=\"ff6600\" nowrap=\"\" valign=\"top\"></td></tr></tbody></table>\
             <font id=\"f\" color=\"#828282\" size=\"1\"></font><br id=\"r\" clear=\"all\"></br><p id=\"p\" align=\"right\"></p>",
            "#p { text-align: left }",
            false,
        );
        let style = |name: &str| map.get(node(&doc, name)).unwrap();
        assert_eq!(style("t").width, LengthPercentageAuto::Percent(85.0));
        assert_eq!(style("d").width, LengthPercentageAuto::Px(18.0));
        assert_eq!(style("d").padding[0].resolve(0.0), 4.0, "cellpadding is the cells' padding");
        assert_eq!(style("d").background_color, Rgba::rgb(0xff, 0x66, 0), "a colour without `#`");
        assert!(!style("d").white_space.wraps());
        assert_eq!(style("f").color, Rgba::rgb(0x82, 0x82, 0x82));
        assert_eq!(style("f").font_size, 10.0, "size=1 is x-small");
        assert_eq!(style("r").clear, chrominos_css::properties::Clear::Both);
        assert_eq!(style("p").text_align, TextAlign::Left, "author rules win over the hints");
    }

    #[test]
    fn tables_start_over_in_quirks_mode_only() {
        let html = "<div style=\"font-size:30px;font-weight:bold\"><table><tbody><tr><td id=\"d\"></td></tr></tbody></table></div>";
        let (doc, map) = styled(html, "", true);
        let d = map.get(node(&doc, "d")).unwrap();
        assert_eq!((d.font_size, d.font_weight), (16.0, 400), "quirks: a table does not inherit the font");
        let (doc, map) = styled(html, "", false);
        let d = map.get(node(&doc, "d")).unwrap();
        assert_eq!((d.font_size, d.font_weight), (30.0, 700));
    }

    /// The first node whose styles differ between two maps.
    fn difference(doc: &Document, a: &StyleMap, b: &StyleMap) -> Option<String> {
        if let Some(n) = a.first_difference(doc, b) {
            return Some(format!("styles of {:?}", doc.node(n).as_element().map(|e| format!("{} {:?}", e.local_name, e.attributes))));
        }
        (a.undisplayed.len() != b.undisplayed.len()
            || a.generated.len() != b.generated.len()
            || a.placeholders.len() != b.placeholders.len())
        .then(|| "entries for nodes outside the tree".to_owned())
    }

    /// An item appended to a list leaves the subtrees of the others as
    /// they were, though rules read the items' places for what is in
    /// them: only the one whose answers changed is styled again.
    #[test]
    fn a_change_of_place_restyles_subtrees_only_where_a_rule_answers_differently() {
        let css = ".i:not(:last-child) b { color: red } .i:nth-child(1) b { top: 1px } .i + .i b { left: 2px } .i:nth-last-child(9) b { top: 3px }";
        let sheets = [Arc::new(Stylesheet::parse(css))];
        let ctx = StyleContext {
            author_sheets: &sheets,
            viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false },
            scripting: false,
            undisplayed: false,
            container_sizes: None,
            animated_visibility: None,
        };
        let mut doc = Document::new();
        let html = doc.create_element("html", Vec::new());
        doc.append_child(doc.root(), html);
        let add = |doc: &mut Document, before: Option<NodeId>| {
            let item = doc.create_element("div", vec![chrominos_dom::Attribute::new("class", "i")]);
            for _ in 0..10 {
                let b = doc.create_element("b", Vec::new());
                doc.append_child(item, b);
            }
            doc.insert_before(html, item, before);
            item
        };
        let first = add(&mut doc, None);
        for _ in 0..4 {
            add(&mut doc, None);
        }
        let mut cache = StyleCache::default();
        compute_styles_cached(&doc, &ctx, &mut cache);
        for before in [None, Some(first)] {
            add(&mut doc, before);
            let cached = compute_styles_cached(&doc, &ctx, &mut cache);
            assert_eq!(cached.first_difference(&doc, &compute_styles(&doc, &ctx)), None);
            // The new item and the one whose answers changed, with what is
            // in them, and the other items themselves.
            assert!(cache.computed <= 2 * 11 + 5, "{} computed", cache.computed);
        }
    }

    /// The `:has()` rules of a sheet added later are followed like the
    /// first ones': the answers kept from before the sheet lack them.
    #[test]
    fn has_rules_of_an_added_sheet_are_followed() {
        let first = Arc::new(Stylesheet::parse(".a:has(.x) b { color: red }"));
        let added = Arc::new(Stylesheet::parse(".a:has(i) b { top: 1px }"));
        let mut doc = Document::new();
        let html = doc.create_element("html", Vec::new());
        doc.append_child(doc.root(), html);
        let class = |c: &str| vec![chrominos_dom::Attribute::new("class", c)];
        let a = doc.create_element("div", class("a"));
        doc.append_child(html, a);
        // Inside another element, so that its own place never changes.
        let inner = doc.create_element("p", Vec::new());
        doc.append_child(a, inner);
        let b = doc.create_element("b", Vec::new());
        doc.append_child(inner, b);
        let y = doc.create_element("i", Vec::new());
        doc.append_child(a, y);
        let mut cache = StyleCache::default();
        let mut check = |doc: &Document, sheets: &[Arc<Stylesheet>]| {
            let ctx = StyleContext {
                author_sheets: sheets,
                viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false },
                scripting: false,
                undisplayed: false,
                container_sizes: None,
                animated_visibility: None,
            };
            let cached = compute_styles_cached(doc, &ctx, &mut cache);
            assert_eq!(cached.first_difference(doc, &compute_styles(doc, &ctx)), None);
        };
        check(&doc, std::slice::from_ref(&first));
        let both = [first, added];
        check(&doc, &both);
        doc.detach(y);
        check(&doc, &both);
    }

    /// A pass with the cache gives exactly the styles of a pass without,
    /// whatever changed in between: attributes, classes, the tree, text.
    #[test]
    fn cached_passes_give_the_styles_of_full_passes() {
        use chrominos_dom::NodeData;
        const WITH_SIBLINGS: &str = "
            html { font-size: 10px } .big { font-size: 2rem } .em { font-size: 1.5em; color: red }
            .a .b { color: blue } .a > .c { margin-left: 3px } .c + .d { padding-left: 2px } .a ~ .e { padding-top: 4px }
            li:nth-child(2n+1) { color: green } li:nth-last-child(2) { margin-top: 7px } li:first-child { margin-left: 9px }
            p:last-child { margin-bottom: 1px } span:only-child { padding-right: 5px } div:first-of-type > span { color: teal }
            p:last-of-type { text-align: center } div:empty { width: 11px } div:empty + p { width: 12px }
            input:checked + span { color: purple } input:disabled { color: gray } fieldset:disabled span { margin-right: 6px }
            :not(.a) > .f { padding-bottom: 8px } :is(.b, .c) .f { margin-right: 2px } [data-x] .b { text-align: right }
            [data-x=\"2\"] { width: 20px } #one .d { height: 5px } .hide { display: none } .hide .b { color: orange }
            td { color: navy } .q::before { content: 'x'; color: red } .a .q::after { content: attr(data-x) }
            input::placeholder { color: pink } .a input::placeholder { color: brown }
            .a:hover .b { margin-top: 13px } li:hover { color: maroon } div:focus-within > span { padding-top: 6px }
            :target { width: 77px } p:active + p { height: 9px } input:focus { width: 31px } :focus-visible { height: 17px }
            .a:first-child .b { top: 1px } li:not(:last-child) span { top: 2px } .c + .d .f { left: 3px } :is(.a + .b) .q { left: 4px }
[data-x]:last-child .f { top: 9px } [placeholder] + p span { left: 10px }
            .a:has(.b) { min-width: 1px } .c:has(> .d) .f { min-width: 2px } .b:has(+ .e) { min-width: 3px } .d:has(~ .a .q) + .f { min-width: 4px }
            div:not(:has(> :nth-child(3))) { min-height: 5px } [data-x]:has(input:checked) span { min-height: 6px } :is(.e:has(.f), .q) { min-height: 7px }
            li:has(:hover) { max-width: 91px } :has(> .big > .em) { max-width: 92px } .c:has(:empty) ~ p { max-width: 93px }
            .d:has([style*='lime']) { max-width: 94px } div:has([data-x='2'] [class~='q']) .e { max-width: 95px } .b:has([style^='FONT' i] + .c) { max-width: 96px }
            .e:not(:hover) > .f { right: 5px } #one:nth-child(2) td { bottom: 6px } ul:only-child li { right: 7px } :not(.c ~ .d) > .big { bottom: 8px }";
        const PLAIN: &str = "
            html { font-size: 12px } .big { font-size: 2rem } .a .b { color: blue } .a > .c { margin-left: 3px }
            li:first-child { margin-left: 9px } p:last-child { margin-bottom: 1px } .hide { display: none } .em { font-size: 1.5em }
            [data-x] .b { text-align: right } .q::before { content: 'x' } div:empty { width: 11px } #one .d { height: 5px }
.b:hover { margin-top: 13px } :target { width: 77px } input:focus { width: 31px }
.f { opacity: 0.5 } .d { opacity: 0.4 } .e { transform: translateX(3px) } .big { transform-origin: 1px 2px }
            li { opacity: inherit } td { transform: inherit; transform-origin: inherit }";
        let tags = ["div", "span", "p", "ul", "li", "input", "table", "tr", "td", "fieldset"];
        let classes = ["a", "b", "c", "d", "e", "f", "big", "em", "hide", "q"];
        const CONTAINERS: &str = "
            .c { container-type: inline-size } .e { container-type: size; container-name: side }
            @container (min-width: 100px) { .d { color: cyan } .q::before { content: 'wide' } .big { font-size: 3rem } }
            @container side (min-height: 100px) { span { margin-left: 21px } .hide { display: block } }";
        let with_containers = format!("{WITH_SIBLINGS}{CONTAINERS}");
        let plain_with_containers = format!("{PLAIN}{CONTAINERS}");
        for (seed, css, undisplayed) in [
            (1u64, WITH_SIBLINGS, true),
            (2, WITH_SIBLINGS, false),
            (3, PLAIN, true),
            (4, PLAIN, false),
            (5, with_containers.as_str(), true),
            (6, plain_with_containers.as_str(), false),
        ] {
            let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let mut rnd = |n: usize| {
                state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                usize::try_from((state >> 33) % (n as u64)).unwrap()
            };
            let mut doc = Document::new();
            let html = doc.create_element("html", Vec::new());
            doc.append_child(doc.root(), html);
            let body = doc.create_element("body", Vec::new());
            doc.append_child(html, body);
            let mut nodes = vec![body];
            for i in 0..70 {
                // With container rules: containers with content that asks.
                let class = if !css.contains("@container") {
                    Vec::new()
                } else {
                    vec![chrominos_dom::Attribute::new("class", ["c", "d q", "e", "big hide"][i % 4])]
                };
                let el = doc.create_element(tags[rnd(tags.len())], class);
                let parent = nodes[rnd(nodes.len())];
                doc.append_child(parent, el);
                nodes.push(el);
            }
            let sheets = [Arc::new(Stylesheet::parse(css))];
            // Query containers' sizes, as layout would report them.
            let mut sizes: HashMap<NodeId, (f32, f32)> = HashMap::new();
            let mut cache = StyleCache::default();
            let (mut reused, mut computed) = (0, 0);
            for step in 0..400 {
                let n = nodes[1 + rnd(nodes.len() - 1)];
                let what = if css.contains("@container") && rnd(4) == 0 { 14 } else { rnd(14) };
                let class = classes[rnd(classes.len())];
                let attr = |doc: &mut Document, name: &str, on: bool| {
                    if let NodeData::Element(e) = doc.data_mut(n) {
                        if on { e.set_attr(name, "2") } else { e.remove_attr(name) }
                    }
                };
                match what {
                    0..=2 => {
                        let old = doc.node(n).as_element().and_then(|e| e.attr("class")).unwrap_or("").to_owned();
                        let new = if old.split(' ').any(|c| c == class) {
                            old.split(' ').filter(|c| *c != class).collect::<Vec<_>>().join(" ")
                        } else {
                            format!("{old} {class}")
                        };
                        if let NodeData::Element(e) = doc.data_mut(n) {
                            e.set_attr("class", new.trim());
                        }
                    }
                    3 => attr(&mut doc, "checked", rnd(2) == 0),
                    4 => attr(&mut doc, "disabled", rnd(2) == 0),
                    5 => attr(&mut doc, "data-x", rnd(2) == 0),
                    6 => attr(&mut doc, "placeholder", rnd(2) == 0),
                    7 => {
                        if let NodeData::Element(e) = doc.data_mut(n) {
                            if rnd(2) == 0 {
                                e.set_attr("id", "one")
                            } else {
                                e.set_attr("style", ["color: lime", "font-size: 3em", "display: none", ""][step % 4])
                            }
                        }
                    }
                    8 => {
                        // Move under another element that is not inside it.
                        let to = nodes[rnd(nodes.len())];
                        if !std::iter::successors(Some(to), |&p| doc.node(p).parent()).any(|p| p == n) {
                            let before = doc.children(to).nth(rnd(3));
                            doc.insert_before(to, n, before);
                        }
                    }
                    9 => doc.detach(n),
                    10 => {
                        let el = doc.create_element(tags[rnd(tags.len())], Vec::new());
                        let before = doc.children(n).nth(rnd(3));
                        doc.insert_before(n, el, before);
                        nodes.push(el);
                    }
                    14 => {
                        // A query container changes size (or one that will be).
                        let containers: Vec<NodeId> = nodes
                            .iter()
                            .copied()
                            .filter(|&c| {
                                doc.node(c)
                                    .as_element()
                                    .and_then(|e| e.attr("class"))
                                    .is_some_and(|v| v.split(' ').any(|c| c == "c" || c == "e"))
                            })
                            .collect();
                        let n = if containers.is_empty() { n } else { containers[rnd(containers.len())] };
                        if rnd(4) == 0 {
                            sizes.remove(&n);
                        } else {
                            sizes.insert(n, ([50.0, 150.0][rnd(2)], [50.0, 150.0][rnd(2)]));
                        }
                    }
                    12 | 13 => {
                        // The pointer, the button, the focus or the fragment moves.
                        let to = (rnd(4) > 0).then_some(n);
                        match rnd(4) {
                            0 => doc.interaction.hover = to,
                            1 => doc.interaction.active = to,
                            2 => doc.interaction.focus = to,
                            _ => doc.interaction.target = to,
                        }
                    }
                    _ => match doc.children(n).find(|&c| doc.node(c).as_text().is_some()) {
                        Some(t) => doc.detach(t),
                        None => doc.append_text(n, "t"),
                    },
                }
                let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false }, scripting: false, undisplayed, container_sizes: Some(&sizes), animated_visibility: None };
                let full = compute_styles(&doc, &ctx);
                let cached = compute_styles_cached(&doc, &ctx, &mut cache);
                if let Some(d) = difference(&doc, &full, &cached) {
                    panic!("seed {seed}, step {step} (change {what}): {d}");
                }
                reused += cache.reused;
                computed += cache.computed;
            }
            // Nothing changed: nothing is computed.
            let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false }, scripting: false, undisplayed, container_sizes: Some(&sizes), animated_visibility: None };
            let again = compute_styles_cached(&doc, &ctx, &mut cache);
            assert!(difference(&doc, &compute_styles(&doc, &ctx), &again).is_none());
            assert_eq!(cache.computed, 0, "seed {seed}");
            assert!(reused > computed, "seed {seed}: reused {reused}, computed {computed}");
        }
    }

    /// Sheets added, removed, replaced and reordered, and custom elements
    /// defined, between cached passes: the styles are those of full
    /// passes, and adding a sheet keeps the styles it cannot change.
    #[test]
    fn cached_passes_follow_sheets_and_definitions() {
        use chrominos_dom::NodeData;
        const POOL: [&str; 9] = [
            ".a .b { color: blue } .q::before { content: 'x' } li:first-child { margin-left: 9px }",
            ".b { color: red } x-foo { width: 5px } x-foo:defined { height: 3px } x-bar:not(:defined) { display: none }",
            ".c + .d { padding-left: 2px } .e:hover .f { top: 1px } [data-x] span { left: 2px } .q::after { content: 'y' }",
            "@media (min-width: 100px) { .a { font-size: 20px } } .big { font-size: 2rem } html { font-size: 11px }",
            "@layer base { .b { color: green } .d { color: olive } } .d { color: navy }",
            "x-foo:defined .b { color: teal } :not(:defined) > span { margin-top: 4px }",
            ".em { font-size: 1.5em } .f { color: inherit; margin-left: 1px } span { color: purple }",
            // Layers' order is shared: this one restyles by order alone.
            "@layer top, base;",
            "@layer top { .b { color: maroon } .d { color: lime } }",
        ];
        let tags = ["div", "span", "p", "li", "x-foo", "x-bar"];
        let classes = ["a", "b", "c", "d", "e", "f", "big", "em", "q"];
        let mut kept_on_add = 0;
        for seed in 1..=6u64 {
            let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let mut rnd = |n: usize| {
                state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                usize::try_from((state >> 33) % (n as u64)).unwrap()
            };
            let mut doc = Document::new();
            let html = doc.create_element("html", Vec::new());
            doc.append_child(doc.root(), html);
            let body = doc.create_element("body", Vec::new());
            doc.append_child(html, body);
            let mut nodes = vec![body];
            for _ in 0..60 {
                let class = vec![chrominos_dom::Attribute::new("class", classes[rnd(classes.len())])];
                let el = doc.create_element(tags[rnd(tags.len())], class);
                let parent = nodes[rnd(nodes.len())];
                doc.append_child(parent, el);
                nodes.push(el);
            }
            let mut sheets: Vec<Arc<Stylesheet>> = vec![Arc::new(Stylesheet::parse(POOL[0]))];
            let mut cache = StyleCache::default();
            for step in 0..300 {
                let what = rnd(10);
                let n = nodes[1 + rnd(nodes.len() - 1)];
                let mut added = false;
                match what {
                    0 | 1 => {
                        sheets.insert(rnd(sheets.len() + 1), Arc::new(Stylesheet::parse(POOL[rnd(POOL.len())])));
                        added = true;
                    }
                    2 if sheets.len() > 1 => {
                        sheets.remove(rnd(sheets.len()));
                    }
                    3 if !sheets.is_empty() => {
                        // A `<style>` whose text changed: another sheet in its place.
                        let i = rnd(sheets.len());
                        sheets[i] = Arc::new(Stylesheet::parse(POOL[rnd(POOL.len())]));
                    }
                    4 if sheets.len() > 1 => {
                        let (i, j) = (rnd(sheets.len()), rnd(sheets.len()));
                        sheets.swap(i, j);
                    }
                    5 => {
                        let name = ["x-foo", "x-bar"][rnd(2)].to_owned();
                        if !doc.defined_custom_elements.remove(&name) {
                            doc.defined_custom_elements.insert(name);
                        }
                    }
                    6 => {
                        if let NodeData::Element(e) = doc.data_mut(n) {
                            e.set_attr("class", classes[rnd(classes.len())]);
                        }
                    }
                    7 => {
                        let el = doc.create_element(tags[rnd(tags.len())], Vec::new());
                        doc.append_child(n, el);
                        nodes.push(el);
                    }
                    8 => {
                        if let NodeData::Element(e) = doc.data_mut(n) {
                            if rnd(2) == 0 { e.set_attr("data-x", "1") } else { e.remove_attr("data-x") }
                        }
                    }
                    _ => doc.interaction.hover = (rnd(3) > 0).then_some(n),
                }
                let ctx = StyleContext {
                    author_sheets: &sheets,
                    viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false },
                    scripting: false,
                    undisplayed: seed % 2 == 0,
                    container_sizes: None, animated_visibility: None,
                };
                let full = compute_styles(&doc, &ctx);
                let cached = compute_styles_cached(&doc, &ctx, &mut cache);
                if let Some(d) = difference(&doc, &full, &cached) {
                    panic!("seed {seed}, step {step} (change {what}): {d}");
                }
                if added && cache.reused > 0 {
                    kept_on_add += 1;
                }
            }
        }
        assert!(kept_on_add > 50, "adding a sheet kept styles {kept_on_add} times");
    }

    /// A document with shadow trees (`:host`, `::slotted`, slots, a
    /// shadow tree's own `<style>`) changed at random between cached
    /// passes: the styles are those of full passes, and the document's own
    /// elements keep theirs when nothing about them changed.
    #[test]
    fn cached_passes_with_shadow_trees_match_full_passes() {
        use chrominos_dom::{Attribute, NodeData};
        const DOC: &str = ".a .b { color: blue } .host { margin-left: 4px } .a > .c { padding-left: 3px } x-h { display: block } \
            .b:hover { margin-top: 13px } [data-x] span { left: 2px } .host .b { width: 7px } p:first-child { top: 1px } \
            .a > div:has(.b) { margin-bottom: 2px } .c div:not(:has(> span)) .b { right: 3px } .host:has(+ .a) span { bottom: 4px } \
            [data-x] > :is(p, span:has(.c)) { padding-bottom: 5px } .b:has(:hover) { border-top-width: 1px }";
        const SHADOW: [&str; 3] = [
            ":host { color: red } :host(.a) { margin-top: 9px } ::slotted(.b) { font-size: 20px } .in { width: 3px } slot { display: block } ::slotted(.z) { margin-right: 15px }",
            ":host(.c) .in { height: 4px } ::slotted(*) { color: green } .in.b { left: 5px } :host([data-x]) slot { margin-left: 6px }",
            ".in { color: purple } ::slotted(span) { padding-top: 8px } :host(.z) { padding-right: 11px } .in.z { top: 6px }",
        ];
        // `z` is only in the shadow trees' rules.
        let classes = ["a", "b", "c", "host", "in", "z", ""];
        for seed in 1u64..=6 {
            let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let mut rnd = |n: usize| {
                state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                usize::try_from((state >> 33) % (n as u64)).unwrap()
            };
            let mut doc = Document::new();
            let html = doc.create_element("html", Vec::new());
            doc.append_child(doc.root(), html);
            let body = doc.create_element("body", Vec::new());
            doc.append_child(html, body);
            let mut light = vec![body];
            let mut inside = Vec::new();
            let mut hosts = Vec::new();
            let mut slots = Vec::new();
            let mut styles = Vec::new();
            for i in 0..60 {
                let tag = ["div", "span", "p", "x-h"][rnd(4)];
                let el = doc.create_element(tag, vec![Attribute::new("class", classes[rnd(classes.len())])]);
                let parent = light[rnd(light.len())];
                doc.append_child(parent, el);
                light.push(el);
                if i % 9 == 4 {
                    // A shadow host: a style, a slot (maybe named) and
                    // elements of its own.
                    let root = doc.attach_shadow(el, "open");
                    let style = doc.create_element("style", Vec::new());
                    doc.append_child(root, style);
                    doc.append_text(style, SHADOW[rnd(SHADOW.len())]);
                    styles.push(style);
                    let wrap = doc.create_element("div", vec![Attribute::new("class", "in")]);
                    doc.append_child(root, wrap);
                    let named = rnd(2) == 0;
                    let slot = doc.create_element("slot", if named { vec![Attribute::new("name", "s")] } else { Vec::new() });
                    doc.append_child(wrap, slot);
                    let other = doc.create_element("slot", Vec::new());
                    doc.append_child(root, other);
                    let span = doc.create_element("span", vec![Attribute::new("class", "in b")]);
                    doc.append_child(wrap, span);
                    inside.extend([wrap, span]);
                    slots.extend([slot, other]);
                    hosts.push(el);
                }
            }
            let sheets = [Arc::new(Stylesheet::parse(DOC))];
            let mut cache = StyleCache::default();
            let (mut reused, mut computed) = (0, 0);
            for step in 0..400 {
                let what = rnd(10);
                let n = match what {
                    0..=3 => light[1 + rnd(light.len() - 1)],
                    4 | 5 => inside[rnd(inside.len())],
                    _ => hosts[rnd(hosts.len())],
                };
                match what {
                    0 | 4 | 6 => {
                        if let NodeData::Element(e) = doc.data_mut(n) {
                            e.set_attr("class", classes[rnd(classes.len())]);
                        }
                    }
                    1 | 7 => {
                        if let NodeData::Element(e) = doc.data_mut(n) {
                            if rnd(2) == 0 { e.set_attr("data-x", "1") } else { e.remove_attr("data-x") }
                        }
                    }
                    2 => {
                        // Into a slot by name, or back to the default one.
                        if let NodeData::Element(e) = doc.data_mut(n) {
                            if rnd(2) == 0 { e.set_attr("slot", "s") } else { e.remove_attr("slot") }
                        }
                    }
                    3 => doc.interaction.hover = (rnd(3) > 0).then_some(n),
                    9 => {
                        // A shadow tree's sheet is replaced.
                        let style = styles[rnd(styles.len())];
                        let old: Vec<NodeId> = doc.children(style).collect();
                        for t in old {
                            doc.detach(t);
                        }
                        doc.append_text(style, SHADOW[rnd(SHADOW.len())]);
                    }
                    5 => {
                        // A slot is renamed.
                        let slot = slots[rnd(slots.len())];
                        if let NodeData::Element(e) = doc.data_mut(slot) {
                            if rnd(2) == 0 { e.set_attr("name", "s") } else { e.remove_attr("name") }
                        }
                    }
                    _ => {
                        // A child moves to another host, or out of one.
                        let to = if rnd(2) == 0 { hosts[rnd(hosts.len())] } else { light[rnd(light.len())] };
                        let child = light[1 + rnd(light.len() - 1)];
                        let mut up = Some(to);
                        let mut cycle = false;
                        while let Some(a) = up {
                            cycle |= a == child;
                            up = doc.node(a).parent();
                        }
                        if !cycle {
                            doc.detach(child);
                            doc.append_child(to, child);
                        }
                    }
                }
                let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false }, scripting: false, undisplayed: seed % 2 == 0, container_sizes: None, animated_visibility: None };
                let full = compute_styles(&doc, &ctx);
                let cached = compute_styles_cached(&doc, &ctx, &mut cache);
                if let Some(d) = difference(&doc, &full, &cached) {
                    panic!("seed {seed}, step {step} (change {what}): {d}");
                }
                reused += cache.reused;
                computed += cache.computed;
            }
            // Slotted elements and shadow trees are computed every pass;
            // the document's own elements are mostly kept.
            assert!(reused * 2 > computed, "seed {seed}: reused {reused}, computed {computed}");
        }
    }

    /// Times a cached pass over a page of claude.ai's size (2,000
    /// elements, 6,000 rules), with and without shadow trees: run with
    /// `--ignored --nocapture`.
    #[test]
    #[ignore = "a benchmark"]
    fn cached_pass_cost() {
        use chrominos_dom::Attribute;
        let mut css = String::new();
        for i in 0..6000 {
            css.push_str(&format!(".c{} .d{} > span.e{} {{ color: red; margin-left: {}px }} ", i % 700, i % 13, i % 50, i % 9));
        }
        let sheets = [Arc::new(Stylesheet::parse(&css))];
        for shadows in [0, 1, 5] {
            let mut doc = Document::new();
            let html = doc.create_element("html", Vec::new());
            doc.append_child(doc.root(), html);
            let body = doc.create_element("body", Vec::new());
            doc.append_child(html, body);
            let mut nodes = vec![body];
            for i in 0..2000 {
                let el = doc.create_element(["div", "span", "p"][i % 3], vec![Attribute::new("class", &format!("c{} d{} e{}", i % 700, i % 13, i % 50))]);
                doc.append_child(nodes[i / 4], el);
                nodes.push(el);
            }
            for k in 0..shadows {
                let root = doc.attach_shadow(nodes[100 + k * 7], "open");
                let style = doc.create_element("style", Vec::new());
                doc.append_child(root, style);
                doc.append_text(style, ":host { display: block } .x { color: blue }");
                let x = doc.create_element("div", vec![Attribute::new("class", "x")]);
                doc.append_child(root, x);
            }
            let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false }, scripting: true, undisplayed: true, container_sizes: None, animated_visibility: None };
            let mut cache = StyleCache::default();
            let _ = compute_styles_cached(&doc, &ctx, &mut cache);
            let t = std::time::Instant::now();
            for _ in 0..5 {
                let _ = compute_styles_cached(&doc, &ctx, &mut cache);
            }
            eprintln!("{shadows} shadow trees: {:?} a cached pass ({} reused, {} computed)", t.elapsed() / 5, cache.reused, cache.computed);
        }
    }
}
