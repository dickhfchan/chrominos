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
    placeholders: HashMap<NodeId, Arc<ComputedStyle>>,
    /// `::before` / `::after` boxes, keyed by element and `is_after`.
    generated: HashMap<(NodeId, bool), Generated>,
    /// Elements in `display: none` subtrees, styled only when
    /// [`StyleContext::undisplayed`] asks (`getComputedStyle` reads them;
    /// they generate no boxes, so layout never sees them).
    undisplayed: HashMap<NodeId, Arc<ComputedStyle>>,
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
    let env = ctx.viewport;
    let media = |q: &MediaQueryList| q.matches(&env);
    // Flatten applicable rules once: (origin, rule, layer rank).
    let mut rules = Vec::new();
    for r in user_agent_stylesheet().style_rules(&media) {
        rules.push((Origin::UserAgent, r, UNLAYERED));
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
    let doc_sheets: Vec<&Stylesheet> = ctx.author_sheets.iter().chain(adopted_doc.iter()).map(|s| &**s).collect();
    push_author_rules(&mut rules, &doc_sheets, &media);
    let mut scopes = vec![Scope::new(rules)];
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
    let mut map = StyleMap { styles: vec![None; doc.len()], placeholders: HashMap::new(), generated: HashMap::new(), undisplayed: HashMap::new(), container_queries: any_container_rule };
    let Some(root) = doc.document_element() else { return map };
    let shadows = doc.has_shadow_trees();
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
    }
    let mut stack: Vec<Item> = vec![Item { node: root, parent: None, undisplayed: false, tree: doc.root(), slot: None }];
    while let Some(Item { node, parent: parent_style, undisplayed, tree, slot }) = stack.pop() {
        let Some(el) = doc.node(node).as_element() else { continue };
        let dom_el = DomElement::new(doc, node);
        let under = ancestor_filter(doc, node);
        let scope = &scopes[scope_for(tree)];
        let own_shadow = if shadows { doc.shadow_root(node) } else { None };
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
                collect_matches(&inner.rules, candidates, &inner.index.offsets, DomElement::featureless_host(doc, node), pseudo, false, None, None, matched_ref, holds);
            }
            if pseudo.is_none()
                && let Some(s) = slot
                && let Some(slot_el) = doc.node(s).as_element()
                && let Some(slot_tree) = doc.containing_shadow_root(s)
            {
                let inner = &scopes[scope_for(slot_tree)];
                inner.index.candidates(slot_el, candidates);
                candidates.retain(|&i| inner.rules[i as usize].0 == Origin::Author);
                collect_matches(&inner.rules, candidates, &inner.index.offsets, DomElement::new(doc, s), Some(PseudoElement::Slotted), false, Some(dom_el), None, matched_ref, holds);
            }
            matched
        };

        let mut matched = collect(None, &mut candidates, &|r| containers_hold(r, doc, node, false, &map, ctx, root_font_size));
        let mut order = scopes.iter().map(|s| s.index.total).max().unwrap_or(0);
        // Presentational hints (`<img width=…>`): author origin, below every
        // author rule (HTML §15.3.1, Blink's
        // `CollectStyleForPresentationAttribute`).
        let hints = presentational_hints(el);
        for decl in &hints {
            matched.push(Matched { decl, origin: Origin::Author, inline: false, layer: HINTS_LAYER, specificity: Specificity(0, 0, 0), order: 0, outer: true });
        }
        // The style attribute: author origin, beats any selector.
        let inline: Vec<Declaration> = el.attr("style").map(chrominos_css::parse_declaration_list).unwrap_or_default();
        for decl in &inline {
            matched.push(Matched { decl, origin: Origin::Author, inline: true, layer: UNLAYERED, specificity: Specificity(0, 0, 0), order, outer: true });
            order += 1;
        }
        matched.sort_by_key(Matched::key);

        let mut winners: PropMap<&DeclaredValue> = PropMap::default();
        let mut author: PropMap<bool> = PropMap::default();
        for m in &matched {
            winners.insert(m.decl.property, &m.decl.value);
            author.insert(m.decl.property, m.origin == Origin::Author);
        }

        let is_root = parent_style.is_none();
        let parent = parent_style.as_deref();
        let mut style = compute(&winners, parent, root_font_size, &env);
        style.flex_or_grid_item = parent.is_some_and(|p| {
            use chrominos_css::properties::Display;
            matches!(p.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid)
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
            // The root element is always blockified (CSS Display 3 §2.7).
            style.display = blockify(style.display);
        }
        // The flat-tree children, with their tree and slot.
        let children = |stack: &mut Vec<Item>, host_tree: &mut HashMap<NodeId, NodeId>, style: &Arc<ComputedStyle>, undisplayed: bool| {
            let push = |stack: &mut Vec<Item>, kids: Vec<NodeId>, tree: NodeId, slot: Option<NodeId>| {
                for child in kids.into_iter().rev() {
                    stack.push(Item { node: child, parent: Some(Arc::clone(style)), undisplayed, tree, slot });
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
        if undisplayed || style.display == Display::None {
            // No styles in the map for the subtree: it generates no boxes.
            if ctx.undisplayed {
                let style = Arc::new(style);
                map.undisplayed.insert(node, Arc::clone(&style));
                children(&mut stack, &mut host_tree, &style, true);
            }
            continue;
        }
        let style = Arc::new(style);
        map.styles[node.index()] = Some(Arc::clone(&style));
        if matches!(el.local_name.as_str(), "input" | "textarea") && el.attr("placeholder").is_some_and(|p| !p.is_empty()) {
            let mut matched = collect(Some(PseudoElement::Placeholder), &mut candidates, &|r| containers_hold(r, doc, node, true, &map, ctx, root_font_size));
            matched.sort_by_key(Matched::key);
            let winners: PropMap<&DeclaredValue> = matched.iter().map(|m| (m.decl.property, &m.decl.value)).collect();
            let ph = compute(&winners, Some(&style), root_font_size, &env);
            map.placeholders.insert(node, Arc::new(ph));
        }
        // CSS Pseudo 4 §2.1: `::before`/`::after` on elements that can have
        // children (replaced elements and void controls do not get them).
        if !matches!(el.local_name.as_str(), "img" | "input" | "textarea" | "select" | "br" | "hr" | "video" | "audio" | "iframe" | "canvas" | "object" | "embed") {
            for (after, pseudo) in [(false, PseudoElement::Before), (true, PseudoElement::After)] {
                let mut matched = collect(Some(pseudo), &mut candidates, &|r| containers_hold(r, doc, node, true, &map, ctx, root_font_size));
                if matched.is_empty() {
                    continue;
                }
                matched.sort_by_key(Matched::key);
                let winners: PropMap<&DeclaredValue> = matched.iter().map(|m| (m.decl.property, &m.decl.value)).collect();
                let ps = compute(&winners, Some(&style), root_font_size, &env);
                let Some(text) = generated_text(&ps.content, el) else { continue };
                if ps.display == Display::None {
                    continue;
                }
                map.generated.insert((node, after), Generated { style: Arc::new(ps), text });
            }
        }
        children(&mut stack, &mut host_tree, &style, false);
    }
    map
}

/// Appends the author rules of `sheets` (in order) with their layer ranks.
fn push_author_rules<'a>(rules: &mut Vec<(Origin, &'a chrominos_css::StyleRule, u32)>, sheets: &[&'a Stylesheet], media: &'a dyn Fn(&MediaQueryList) -> bool) {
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
    index: RuleIndex,
}

impl<'a> Scope<'a> {
    fn new(rules: Vec<(Origin, &'a chrominos_css::StyleRule, u32)>) -> Self {
        let index = RuleIndex::new(&rules);
        Self { rules, index }
    }
}

/// Parses stylesheet text, remembering recent results: shadow trees
/// stamped from one component repeat the same `<style>`.
fn parsed_sheet(text: &str) -> Arc<Stylesheet> {
    thread_local! {
        static SHEETS: std::cell::RefCell<HashMap<String, Arc<Stylesheet>>> = std::cell::RefCell::new(HashMap::new());
    }
    if let Some(s) = SHEETS.with_borrow(|m| m.get(text).cloned()) {
        return s;
    }
    let sheet = Arc::new(Stylesheet::parse(text));
    SHEETS.with_borrow_mut(|m| {
        if m.len() > 512 {
            m.clear();
        }
        m.insert(text.to_owned(), Arc::clone(&sheet));
    });
    sheet
}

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
/// counters are not evaluated yet and render as nothing.
fn generated_text(content: &chrominos_css::properties::Content, el: &chrominos_dom::ElementData) -> Option<String> {
    use chrominos_css::properties::{Content, ContentItem};
    let Content::Items(items) = content else { return None };
    let mut text = String::new();
    for item in items {
        match item {
            ContentItem::String(s) => text.push_str(s),
            ContentItem::Attr(name) => text.push_str(el.attr(name).unwrap_or_default()),
            ContentItem::OpenQuote => text.push('\u{201C}'),
            ContentItem::CloseQuote => text.push('\u{201D}'),
            ContentItem::NoOpenQuote | ContentItem::NoCloseQuote | ContentItem::Counter(_) | ContentItem::Image => {}
        }
    }
    Some(text)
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
    universal: Vec<u32>,
    /// Each rule's first declaration's position in cascade order.
    offsets: Vec<usize>,
    /// Declarations in all rules.
    total: usize,
}

impl RuleIndex {
    fn new(rules: &[(Origin, &chrominos_css::StyleRule, u32)]) -> Self {
        use chrominos_css::BucketKey;
        let mut ix = Self { ids: HashMap::new(), classes: HashMap::new(), types: HashMap::new(), universal: Vec::new(), offsets: Vec::with_capacity(rules.len()), total: 0 };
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
        if let Some(v) = self.types.get(&el.local_name.to_ascii_lowercase()) {
            out.extend_from_slice(v);
        }
        if let Some(v) = el.attr("id").and_then(|id| self.ids.get(&id.to_ascii_lowercase())) {
            out.extend_from_slice(v);
        }
        if let Some(classes) = el.attr("class") {
            for c in classes.split_ascii_whitespace() {
                if let Some(v) = self.classes.get(&c.to_ascii_lowercase()) {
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
fn ancestor_filter(doc: &Document, node: NodeId) -> chrominos_css::AncestorFilter {
    let mut filter = chrominos_css::AncestorFilter::default();
    let mut at = doc.node(node).parent();
    while let Some(p) = at {
        let Some(e) = doc.node(p).as_element() else { break };
        if e.local_name == chrominos_dom::SHADOW_ROOT {
            at = doc.shadow_host(p);
            continue;
        }
        filter.add(&e.local_name, e.attr("id"), e.attr("class"));
        at = doc.node(p).parent();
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
            .filter(|s| s.pseudo_element == pseudo && under.is_none_or(|f| s.may_match_under(f)) && slotted.is_none_or(|e| s.slotted_matches(e)) && s.matches(el))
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
fn containers_hold(rule: &chrominos_css::StyleRule, doc: &Document, node: NodeId, include_self: bool, map: &StyleMap, ctx: &StyleContext<'_>, root_font_size: f32) -> bool {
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
    let customs = Arc::clone(&style.custom_properties);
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
    // Unset border colours default to currentcolor (initial value).
    for (i, set) in border_color_set.iter().enumerate() {
        if !set {
            style.border_color[i] = style.color;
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
    // CSS 2.1 §9.7: absolute positioning wins over float, and floated or
    // absolutely positioned boxes are blockified.
    if style.is_absolutely_positioned() {
        style.float = chrominos_css::properties::Float::None;
    }
    if style.is_out_of_flow() && style.display != Display::Contents {
        style.positioned_from_inline =
            style.is_absolutely_positioned() && matches!(style.display, Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable);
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
    // CSS Grid 1 §6.1).
    if parent.is_some_and(|p| p.is_flex_container() || p.is_grid_container()) && style.display != Display::Contents {
        style.float = chrominos_css::properties::Float::None;
        style.display = blockify(style.display);
    }
    // Text decorations propagate to descendants.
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
    let declared: HashMap<u32, &DeclaredValue> = winners
        .iter()
        .filter_map(|(id, v)| match id {
            PropertyId::Custom(n) => Some((*n, *v)),
            _ => None,
        })
        .collect();
    if declared.is_empty() {
        return; // share the parent's map
    }
    let mut r = CustomResolver {
        declared,
        parent,
        map: (*style.custom_properties).clone(),
        state: HashMap::new(),
        stack: Vec::new(),
        cyclic: std::collections::HashSet::new(),
    };
    let ids: Vec<u32> = r.declared.keys().copied().collect();
    for id in ids {
        r.resolve(id);
    }
    style.custom_properties = Arc::new(r.map);
}

/// Resolution state of one element's custom properties.
struct CustomResolver<'a> {
    declared: HashMap<u32, &'a DeclaredValue>,
    parent: &'a ComputedStyle,
    map: HashMap<u32, CustomValue>,
    /// `false` while resolving (a cycle if reached again), `true` when done.
    state: HashMap<u32, bool>,
    /// Properties being resolved, outermost first.
    stack: Vec<u32>,
    /// Members of a reference cycle: invalid even where the reference has
    /// a fallback (CSS Variables 1 §2.3).
    cyclic: std::collections::HashSet<u32>,
}

impl CustomResolver<'_> {
    fn resolve(&mut self, id: u32) -> Option<CustomValue> {
        let Some(decl) = self.declared.get(&id).copied() else {
            return self.map.get(&id).cloned(); // inherited
        };
        match self.state.get(&id) {
            Some(true) => return self.map.get(&id).cloned(),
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
        match &value {
            Some(v) => self.map.insert(id, Arc::clone(v)),
            None => self.map.remove(&id),
        };
        value
    }
}

/// SVG elements that take presentation attributes (the DOM has no
/// namespaces; the parser keeps SVG names' case, SVG 2 §6.6).
const SVG_ELEMENTS: &[&str] = &[
    "svg", "g", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "use", "symbol", "defs", "text", "tspan", "textPath",
    "clipPath", "mask", "marker", "pattern", "linearGradient", "radialGradient", "stop", "image", "switch", "a",
];

/// Declarations implied by presentational attributes.
fn presentational_hints(el: &chrominos_dom::ElementData) -> Vec<Declaration> {
    let mut css = String::new();
    if matches!(el.local_name.as_str(), "img" | "canvas" | "video" | "iframe" | "embed" | "object") {
        for prop in ["width", "height"] {
            if let Some(v) = el.attr(prop).and_then(parse_dimension_value) {
                css.push_str(&format!("{prop}:{v};"));
            }
        }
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
                    let v = if v.bytes().all(|b| b.is_ascii_digit() || b == b'.') { format!("{v}px") } else { v.replace([';', '{', '}'], "") };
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
        (P::BackgroundPosition, V::BackgroundPositions(v)) => style.background_layers.position = v.iter().map(|s| ctx.bg_position(s, fs)).collect(),
        (P::MaskPosition, V::BackgroundPositions(v)) => style.mask.position = v.iter().map(|s| ctx.bg_position(s, fs)).collect(),
        (P::BackgroundRepeat, V::BackgroundRepeats(v)) => style.background_layers.repeat = Arc::from(v.as_slice()),
        (P::MaskRepeat, V::BackgroundRepeats(v)) => style.mask.repeat = Arc::from(v.as_slice()),
        (P::BackgroundClip, V::BackgroundBoxes(b)) => style.background_clip = Arc::from(b.as_slice()),
        (P::BackgroundOrigin, V::BackgroundBoxes(b)) => style.background_origin = Arc::from(b.as_slice()),
        (P::BorderColor(s), V::Color(c)) => style.border_color[s as usize] = resolve_color(*c, style.color),
        (P::Margin(s), V::LengthPercentageAuto(l)) => style.margin[s as usize] = ctx.lpa(l, fs),
        (P::Padding(s), V::LengthPercentage(l)) => style.padding[s as usize] = ctx.non_negative_lp(l, fs),
        (P::BorderWidth(s), V::Length(l)) => style.border_width[s as usize] = ctx.length(l, fs).max(0.0),
        (P::BorderStyle(s), V::BorderStyle(b)) => style.border_style[s as usize] = *b,
        (P::Width, V::LengthPercentageAuto(l)) => style.width = ctx.non_negative_lpa(l, fs),
        (P::Height, V::LengthPercentageAuto(l)) => style.height = ctx.non_negative_lpa(l, fs),
        (P::MinWidth, V::LengthPercentageAuto(l)) => style.min_width = ctx.non_negative_lpa(l, fs),
        (P::MinHeight, V::LengthPercentageAuto(l)) => style.min_height = ctx.non_negative_lpa(l, fs),
        (P::MaxWidth, V::LengthPercentageAuto(l)) => style.max_width = ctx.non_negative_lpa(l, fs),
        (P::MaxHeight, V::LengthPercentageAuto(l)) => style.max_height = ctx.non_negative_lpa(l, fs),
        (P::BoxSizing, V::BoxSizing(b)) => style.box_sizing = *b,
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
        (P::ColumnGap, V::LengthPercentage(l)) => style.column_gap = ctx.lp(l, fs),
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
        P::BorderColor(s) => style.border_color[s as usize] = from.border_color[s as usize],
        P::Width => style.width = from.width,
        P::Height => style.height = from.height,
        P::MinWidth => style.min_width = from.min_width,
        P::MinHeight => style.min_height = from.min_height,
        P::MaxWidth => style.max_width = from.max_width,
        P::MaxHeight => style.max_height = from.max_height,
        P::BoxSizing => style.box_sizing = from.box_sizing,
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
        P::ColumnGap => style.column_gap = from.column_gap,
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
    use super::*;
    use chrominos_css::properties::{FontFamily, TextAlign};

    fn styles(html: &str, css: &str) -> (Document, StyleMap) {
        let doc = chrominos_html_for_tests::parse(html);
        let sheets = [Arc::new(Stylesheet::parse(css))];
        let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: 800.0, height: 600.0 }, scripting: false, undisplayed: false, container_sizes: None };
        let map = compute_styles(&doc, &ctx);
        (doc, map)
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
            let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: 800.0, height: 600.0 }, scripting, undisplayed: false, container_sizes: None };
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
        let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: 800.0, height: 600.0 }, scripting: false, undisplayed: false, container_sizes: None };
        let map = compute_styles(&doc, &ctx);
        let before = map.generated(id("a"), false).unwrap();
        assert_eq!(before.text, "<T\u{201C}");
        assert_eq!(before.style.display, Display::Inline, "pseudo-elements are inline by default");
        assert_eq!(map.generated(id("a"), true).unwrap().text, "\u{201D}", "legacy single-colon syntax; counters render nothing yet");
        assert!(map.generated(id("p"), false).is_none() && map.generated(id("p"), true).is_none());
        assert!(map.generated(id("i"), false).is_none(), "replaced elements have no ::before");
    }
}
