//! # chrominos-dom
//!
//! An arena-allocated Document Object Model.
//!
//! Chromium's Blink stores DOM nodes as garbage-collected heap objects linked by
//! raw pointers. In Rust we use the *arena + index* pattern instead: every node
//! lives in a single `Vec` owned by the [`Document`] and is addressed by a
//! copyable [`NodeId`]. This gives us:
//!
//! * no reference cycles or `Rc<RefCell<_>>` juggling,
//! * cheap, `Copy` handles that later pipeline stages (style, layout) can use as
//!   keys into their own side tables,
//! * cache-friendly traversal.
//!
//! Nodes are never freed individually; a detached node simply becomes
//! unreachable from the root. Documents are short-lived (one per navigation), so
//! this trade-off is acceptable and matches the WHATWG model where a node can be
//! re-inserted after removal.
//!
//! ## Example
//!
//! ```
//! use chrominos_dom::{Document, NodeData};
//!
//! let mut doc = Document::new();
//! let html = doc.create_element("html", vec![]);
//! doc.append_child(doc.root(), html);
//! let text = doc.create_text("hello");
//! doc.append_child(html, text);
//!
//! assert_eq!(doc.children(html).count(), 1);
//! assert!(matches!(doc.node(text).data, NodeData::Text(ref t) if t == "hello"));
//! ```

#![doc(html_root_url = "https://docs.rs/chrominos-dom")]

use std::fmt;

/// Stable handle to a node inside a [`Document`].
///
/// A `NodeId` is only meaningful for the document that created it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct NodeId(u32);

impl NodeId {
    /// The index of this node in the document arena. Useful as a key into
    /// dense side tables (e.g. `Vec<ComputedStyle>`).
    #[must_use]
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// A single attribute (`name="value"`) on an element.
///
/// Names are stored lower-cased, as the HTML parser normalises them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    /// Lower-cased attribute name.
    pub name: String,
    /// Attribute value, with character references already decoded.
    pub value: String,
}

impl Attribute {
    /// Convenience constructor.
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self { name: name.into(), value: value.into() }
    }
}

/// Element-specific data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElementData {
    /// Lower-cased local name, e.g. `"div"`.
    pub local_name: String,
    /// Attributes in source order. Duplicate names are dropped by the parser.
    pub attributes: Vec<Attribute>,
}

impl ElementData {
    /// Returns the value of the attribute `name`, if present.
    #[must_use]
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|a| a.name == name).map(|a| a.value.as_str())
    }

    /// The element's `id` attribute.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        self.attr("id")
    }

    /// Iterates over the whitespace-separated tokens of the `class` attribute.
    pub fn classes(&self) -> impl Iterator<Item = &str> {
        self.attr("class").unwrap_or("").split_ascii_whitespace()
    }

    /// Whether the `class` attribute contains `class`.
    #[must_use]
    pub fn has_class(&self, class: &str) -> bool {
        self.classes().any(|c| c == class)
    }

    /// Sets attribute `name` (lower-case), adding it if absent.
    pub fn set_attr(&mut self, name: &str, value: &str) {
        match self.attributes.iter_mut().find(|a| a.name == name) {
            Some(a) => value.clone_into(&mut a.value),
            None => self.attributes.push(Attribute::new(name, value)),
        }
    }

    /// Removes attribute `name`, if present.
    pub fn remove_attr(&mut self, name: &str) {
        self.attributes.retain(|a| a.name != name);
    }
}

/// The payload of a DOM node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeData {
    /// The document node; exactly one per [`Document`], always the root.
    Document,
    /// `<!DOCTYPE name>`.
    Doctype {
        /// The doctype name, normally `"html"`.
        name: String,
        /// Its public identifier, empty when it has none.
        public_id: String,
        /// Its system identifier, empty when it has none.
        system_id: String,
    },
    /// An element.
    Element(ElementData),
    /// A text node.
    Text(String),
    /// A comment node.
    Comment(String),
}

/// A node together with its tree links.
#[derive(Clone, Debug)]
pub struct Node {
    /// What kind of node this is.
    pub data: NodeData,
    parent: Option<NodeId>,
    first_child: Option<NodeId>,
    last_child: Option<NodeId>,
    prev_sibling: Option<NodeId>,
    next_sibling: Option<NodeId>,
}

impl Node {
    fn new(data: NodeData) -> Self {
        Self { data, parent: None, first_child: None, last_child: None, prev_sibling: None, next_sibling: None }
    }

    /// The element data, if this is an element.
    #[must_use]
    pub fn as_element(&self) -> Option<&ElementData> {
        match &self.data {
            NodeData::Element(e) => Some(e),
            _ => None,
        }
    }

    /// The text content, if this is a text node.
    #[must_use]
    pub fn as_text(&self) -> Option<&str> {
        match &self.data {
            NodeData::Text(t) => Some(t),
            _ => None,
        }
    }

    /// The parent node, if attached.
    #[must_use]
    pub fn parent(&self) -> Option<NodeId> {
        self.parent
    }
}

/// The bitmap of a `<canvas>` element as script last drew it (HTML
/// §4.12.5): premultiplied RGBA, row-major, `width × height × 4` bytes.
/// Shared, so copying the document does not copy pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasPixels {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Premultiplied RGBA bytes.
    pub rgba: std::sync::Arc<Vec<u8>>,
    /// The size it has in CSS px (an image's natural size): the pixel
    /// size, but for an SVG image, drawn at a multiple of it to stay sharp
    /// when scaled.
    pub natural: (f32, f32),
}

/// The decoded image of an `<img>` element that script loaded: the
/// renderer's bitmap (a `chrominos_gfx::Bitmap`, whose pixels the
/// decoded-image cache may drop and decode again, ADR-0073), shared with
/// the script context and every copy of the document.
#[derive(Clone)]
pub struct ScriptImage {
    /// The bitmap, as the renderer's type.
    pub bitmap: std::sync::Arc<dyn std::any::Any + Send + Sync>,
    /// Its natural size in CSS px (an SVG's own size; its bitmap is drawn
    /// larger).
    pub natural: (f32, f32),
}

impl std::fmt::Debug for ScriptImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ScriptImage({:?})", self.natural)
    }
}

/// Local name of the element nodes that stand for document fragments.
pub const FRAGMENT: &str = "#document-fragment";
/// Local name of the element nodes that stand for shadow roots.
pub const SHADOW_ROOT: &str = "#shadow-root";
/// Local name of the element nodes that stand for documents scripts
/// create (`document.implementation.createHTMLDocument`).
pub const INERT_DOCUMENT: &str = "#document";

/// What a released node's slot holds ([`Document::release_tree`]).
static RELEASED: std::sync::LazyLock<std::sync::Arc<Node>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(Node::new(NodeData::Comment(String::new()))));

/// The arena's nodes in blocks of [`Nodes::BLOCK`], each shared between
/// the document's copies until one of them writes to a node in it. A
/// long-running page's arena only grows (removed nodes stay), and the page
/// copies its document for every script task: with blocks a copy costs
/// 1/256 of a count per node, and a task copies only the blocks it wrote.
#[derive(Clone)]
struct Nodes {
    blocks: Vec<std::sync::Arc<Vec<std::sync::Arc<Node>>>>,
    len: usize,
}

impl Nodes {
    const BLOCK: usize = 256;

    fn with_root(root: std::sync::Arc<Node>) -> Self {
        let mut n = Self { blocks: Vec::new(), len: 0 };
        n.push(root);
        n
    }

    fn len(&self) -> usize {
        self.len
    }

    fn push(&mut self, node: std::sync::Arc<Node>) {
        if self.len.is_multiple_of(Self::BLOCK) {
            self.blocks.push(std::sync::Arc::new(Vec::with_capacity(Self::BLOCK)));
        }
        if let Some(last) = self.blocks.last_mut() {
            std::sync::Arc::make_mut(last).push(node);
        }
        self.len += 1;
    }
}

impl std::ops::Index<usize> for Nodes {
    type Output = std::sync::Arc<Node>;
    fn index(&self, i: usize) -> &Self::Output {
        &self.blocks[i / Self::BLOCK][i % Self::BLOCK]
    }
}

impl std::ops::IndexMut<usize> for Nodes {
    fn index_mut(&mut self, i: usize) -> &mut Self::Output {
        &mut std::sync::Arc::make_mut(&mut self.blocks[i / Self::BLOCK])[i % Self::BLOCK]
    }
}

/// A same-origin frame's document held in its parent's tree (see
/// [`Document::frame_documents`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameDocument {
    /// The inert document node ([`INERT_DOCUMENT`]) holding the frame's
    /// doctype and `<html>`.
    pub root: NodeId,
    /// The frame document's URL.
    pub url: String,
    /// Its scripts are to run in a realm of the page's runtime (ADR-0070):
    /// they have not run.
    pub scripts: bool,
    /// The document's source, when the realm is to parse it (its scripts
    /// running as the parser reaches them): the held document is empty
    /// until then.
    pub source: Option<std::sync::Arc<str>>,
}

/// An HTML document: the arena that owns every node.
#[derive(Clone)]
pub struct Document {
    /// Shared with the document's copies until one of them changes a
    /// node (the page keeps a copy to show while a script task has the
    /// document, NFR-PERF-17), in shared blocks: copying costs a count
    /// per block of nodes, not per node (NFR-PERF-31).
    nodes: Nodes,
    /// Counts the changes made through `&mut` methods (see
    /// [`Document::version`]).
    version: u64,
    /// What the user is doing to which element (`:hover`, `:focus`, …).
    /// Set by the embedder and by `focus()`; not counted in the version.
    pub interaction: Interaction,
    /// `true` when the parser saw no (or a legacy) doctype; enables quirks.
    pub quirks_mode: bool,
    /// Bitmaps of `<canvas>` elements that script has drawn on, by element.
    pub canvases: std::collections::HashMap<NodeId, CanvasPixels>,
    /// Shadow roots by host (DOM §4.2.2.4): a root is an element named
    /// [`SHADOW_ROOT`] with no parent, holding the shadow tree.
    shadow_roots: std::collections::HashMap<NodeId, NodeId>,
    /// Hosts by shadow root.
    shadow_hosts: std::collections::HashMap<NodeId, NodeId>,
    /// `<template>` contents (HTML §4.12.3): a [`FRAGMENT`] per template,
    /// outside the tree, so its nodes neither render nor match.
    template_contents: std::collections::HashMap<NodeId, NodeId>,
    // Content fragment → its `<template>` (`owner_root`).
    template_owners: std::collections::HashMap<NodeId, NodeId>,
    /// Names `customElements.define` registered: `:defined` matches
    /// elements with these names (and every non-custom element).
    pub defined_custom_elements: std::collections::HashSet<String>,
    /// Elements whose popover is showing (`showPopover()`): `:popover-open`
    /// matches them (HTML §6.12).
    pub open_popovers: std::collections::HashSet<NodeId>,
    /// Constructed stylesheets' text adopted by a document (the root
    /// node) or shadow root (`adoptedStyleSheets`), in order.
    pub adopted_sheets: std::collections::HashMap<NodeId, Vec<String>>,
    /// Stylesheets extensions injected (content scripts' `css`,
    /// `chrome.scripting.insertCSS`, ADR-0061): author sheets that cascade
    /// before the document's own and are not in `document.styleSheets`.
    pub injected_sheets: Vec<String>,
    /// The rules of `<style>` elements' sheets that script changed through
    /// the CSSOM (`insertRule`, `deleteRule`, `disabled`), as CSS text the
    /// style system uses in place of the element's text, until the text
    /// itself changes (CSSOM §6.1).
    pub sheet_overrides: std::collections::HashMap<NodeId, String>,
    /// Decoded images of `<img>` elements that scripts loaded after the
    /// page's own image loading, for the engine to paint.
    pub images: std::collections::HashMap<NodeId, ScriptImage>,
    /// Same-origin frames whose documents the page's scripts reach
    /// (ADR-0070, FR-FRAME-2), by `<iframe>` element: the frame's document
    /// is held in this tree as an inert document, and the frame is drawn
    /// from a copy of it.
    pub frame_documents: std::collections::HashMap<NodeId, FrameDocument>,
    /// Options whose selectedness differs from their `selected` attribute's
    /// say: (selected, dirty) — dirty ones (HTML §4.10.10) no longer follow
    /// the attribute.
    option_selectedness: std::collections::HashMap<NodeId, (bool, bool)>,
    /// Single selects script left with no option selected
    /// (`selectedIndex = -1`).
    selects_without_selection: std::collections::HashSet<NodeId>,
}

/// The elements the user's pointer and keyboard are on (Selectors 4 §9).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Interaction {
    /// Under the pointer (the innermost element): it and its ancestors
    /// match `:hover`.
    pub hover: Option<NodeId>,
    /// Where the primary button went down, while it is down: `:active`.
    pub active: Option<NodeId>,
    /// With the keyboard focus: `:focus`, and `:focus-within` up from it.
    pub focus: Option<NodeId>,
    /// Named by the URL's fragment: `:target`.
    pub target: Option<NodeId>,
}

/// Mixes `bytes` into the running 64-bit hash `h`, eight bytes at a time,
/// with a terminator (so consecutive strings do not run together). Not
/// for hash tables that take untrusted keys: it is what the style and
/// layout caches fingerprint attributes and text with, on every pass.
#[must_use]
pub fn mix(mut h: u64, bytes: &[u8]) -> u64 {
    const K: u64 = 0x9e37_79b9_7f4a_7c15;
    let (words, rest) = bytes.as_chunks::<8>();
    for w in words {
        h = (h ^ u64::from_le_bytes(*w)).wrapping_mul(K).rotate_left(29);
    }
    let mut tail = [0u8; 8];
    tail[..rest.len()].copy_from_slice(rest);
    h = (h ^ u64::from_le_bytes(tail)).wrapping_mul(K).rotate_left(29);
    // The length ends the string.
    h = (h ^ bytes.len() as u64 ^ 0xff00_0000_0000_0000).wrapping_mul(K);
    h ^ (h >> 32)
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    /// Creates an empty document containing only the document node.
    #[must_use]
    pub fn new() -> Self {
        Self {
            nodes: Nodes::with_root(std::sync::Arc::new(Node::new(NodeData::Document))),
            version: 0,
            interaction: Interaction::default(),
            quirks_mode: false,
            canvases: std::collections::HashMap::new(),
            images: std::collections::HashMap::new(),
            shadow_roots: std::collections::HashMap::new(),
            shadow_hosts: std::collections::HashMap::new(),
            template_contents: std::collections::HashMap::new(),
            template_owners: std::collections::HashMap::new(),
            defined_custom_elements: std::collections::HashSet::new(),
            open_popovers: std::collections::HashSet::new(),
            adopted_sheets: std::collections::HashMap::new(),
            injected_sheets: Vec::new(),
            sheet_overrides: std::collections::HashMap::new(),
            frame_documents: std::collections::HashMap::new(),
            option_selectedness: std::collections::HashMap::new(),
            selects_without_selection: std::collections::HashSet::new(),
        }
    }

    // ---- option selectedness (HTML §4.10.7, §4.10.10) --------------------
    //
    // An option's selectedness starts as its `selected` attribute. Script
    // can change it (the option it selects becomes "dirty", and then no
    // longer follows the attribute); the attribute of an option that is
    // not dirty still selects it, as in Chrome.

    /// A select's list of options: option children, and option children of
    /// optgroup children, in tree order.
    #[must_use]
    pub fn select_options(&self, select: NodeId) -> Vec<NodeId> {
        let is = |n: NodeId, name: &str| self.node(n).as_element().is_some_and(|e| e.local_name == name);
        let mut out = Vec::new();
        for c in self.children(select) {
            if is(c, "option") {
                out.push(c);
            } else if is(c, "optgroup") {
                out.extend(self.children(c).filter(|&o| is(o, "option")));
            }
        }
        out
    }

    /// The options of `select` that are selected: in a single select the
    /// last selected one, or, for a drop-down with none, the first that is
    /// not disabled (the "selectedness setting algorithm") unless script
    /// left it with none.
    #[must_use]
    pub fn selected_options(&self, select: NodeId) -> Vec<NodeId> {
        let Some(el) = self.node(select).as_element() else { return Vec::new() };
        let opts = self.select_options(select);
        let marked: Vec<NodeId> = opts.iter().copied().filter(|&o| self.option_flag(o)).collect();
        if el.attr("multiple").is_some() {
            return marked;
        }
        if let Some(&last) = marked.last() {
            return vec![last];
        }
        let drop_down = el.attr("size").and_then(|s| s.trim().parse::<u32>().ok()).is_none_or(|n| n <= 1);
        if !drop_down || self.selects_without_selection.contains(&select) {
            return Vec::new();
        }
        opts.into_iter().find(|&o| self.node(o).as_element().is_some_and(|e| e.attr("disabled").is_none())).into_iter().collect()
    }

    /// Whether option `o` is selected (in its select, if it has one).
    #[must_use]
    pub fn option_selected(&self, o: NodeId) -> bool {
        match self.select_of(o) {
            Some(s) => self.selected_options(s).contains(&o),
            None => self.option_flag(o),
        }
    }

    /// The selectedness script or an attribute change gave `o`, with its
    /// dirtiness (`None`: it still is what its `selected` attribute says).
    #[must_use]
    pub fn option_state(&self, o: NodeId) -> Option<(bool, bool)> {
        self.option_selectedness.get(&o).copied()
    }

    fn option_flag(&self, o: NodeId) -> bool {
        self.option_selectedness.get(&o).map_or_else(|| self.node(o).as_element().is_some_and(|e| e.attr("selected").is_some()), |s| s.0)
    }

    fn set_flag(&mut self, o: NodeId, selected: bool, dirty: Option<bool>) {
        let was = self.option_selectedness.get(&o).is_some_and(|s| s.1);
        self.option_selectedness.insert(o, (selected, dirty.unwrap_or(was)));
    }

    fn single(&self, select: NodeId) -> bool {
        self.node(select).as_element().is_some_and(|e| e.attr("multiple").is_none())
    }

    /// The select `o` belongs to: its parent, or its optgroup's parent.
    #[must_use]
    pub fn select_of(&self, o: NodeId) -> Option<NodeId> {
        let is = |n: NodeId, name: &str| self.node(n).as_element().is_some_and(|e| e.local_name == name);
        let p = self.node(o).parent()?;
        if is(p, "select") {
            return Some(p);
        }
        let g = self.node(p).parent()?;
        (is(p, "optgroup") && is(g, "select")).then_some(g)
    }

    /// `option.selected = v`: `o` becomes dirty; in a single select,
    /// selecting it deselects the others.
    pub fn set_option_selected(&mut self, o: NodeId, selected: bool) {
        self.version += 1;
        if let Some(s) = self.select_of(o) {
            self.selects_without_selection.remove(&s);
            if selected && self.single(s) {
                for x in self.select_options(s) {
                    self.set_flag(x, false, None);
                }
            }
        }
        self.set_flag(o, selected, Some(true));
    }

    /// Selects only `o` in `select`, or nothing (`selectedIndex`, `value`):
    /// `o` becomes dirty.
    pub fn select_only(&mut self, select: NodeId, o: Option<NodeId>) {
        self.version += 1;
        for x in self.select_options(select) {
            if Some(x) == o {
                self.set_flag(x, true, Some(true));
            } else {
                self.set_flag(x, false, None);
            }
        }
        if o.is_some() {
            self.selects_without_selection.remove(&select);
        } else {
            self.selects_without_selection.insert(select);
        }
    }

    /// `o`'s `selected` attribute was set or removed: an option that is not
    /// dirty follows it (and, selected, deselects the rest of a single
    /// select).
    pub fn option_attribute_changed(&mut self, o: NodeId) {
        if self.option_selectedness.get(&o).is_some_and(|s| s.1) {
            return;
        }
        self.version += 1;
        let on = self.node(o).as_element().is_some_and(|e| e.attr("selected").is_some());
        if let Some(s) = self.select_of(o)
            && on
            && self.single(s)
        {
            for x in self.select_options(s) {
                self.set_flag(x, false, None);
            }
            self.selects_without_selection.remove(&s);
        }
        self.set_flag(o, on, Some(false));
    }

    /// Forgets script's selections in `select` (form reset, HTML §4.10.7).
    pub fn reset_select(&mut self, select: NodeId) {
        self.version += 1;
        for x in self.select_options(select) {
            self.option_selectedness.remove(&x);
        }
        self.selects_without_selection.remove(&select);
    }

    // ---- shadow trees, slots and templates -------------------------------

    /// Attaches a shadow root to `host` (or returns the one it has), with
    /// `mode` (`open`/`closed`) recorded as its `mode` attribute.
    pub fn attach_shadow(&mut self, host: NodeId, mode: &str) -> NodeId {
        if let Some(&r) = self.shadow_roots.get(&host) {
            return r;
        }
        let r = self.create_element(SHADOW_ROOT, vec![Attribute::new("mode", mode)]);
        self.version += 1;
        self.shadow_roots.insert(host, r);
        self.shadow_hosts.insert(r, host);
        r
    }

    /// `host`'s shadow root.
    #[must_use]
    pub fn shadow_root(&self, host: NodeId) -> Option<NodeId> {
        self.shadow_roots.get(&host).copied()
    }

    /// A shadow root's host.
    #[must_use]
    pub fn shadow_host(&self, root: NodeId) -> Option<NodeId> {
        self.shadow_hosts.get(&root).copied()
    }

    /// Whether any element has a shadow root.
    #[must_use]
    pub fn has_shadow_trees(&self) -> bool {
        !self.shadow_roots.is_empty()
    }

    /// The root of `node`'s tree: the document, a shadow root, a fragment
    /// or a detached node.
    #[must_use]
    pub fn tree_root(&self, node: NodeId) -> NodeId {
        let mut n = node;
        while let Some(p) = self.node(n).parent {
            n = p;
        }
        n
    }

    /// The node at the top of everything that holds `node`: its tree's
    /// root, then through a shadow root to its host and through a
    /// template's contents to the `<template>`, up to the document or a
    /// detached node. Script frees the wrappers of a tree whose top is not
    /// the document together (ADR-0075).
    #[must_use]
    pub fn owner_root(&self, node: NodeId) -> NodeId {
        let mut n = node;
        loop {
            let r = self.tree_root(n);
            if let Some(h) = self.shadow_host(r) {
                n = h;
            } else if let Some(&t) = self.template_owners.get(&r) {
                n = t;
            } else {
                return r;
            }
        }
    }

    /// `node` and every node it holds: descendants, shadow trees and
    /// templates' contents, in no particular order (ADR-0075).
    #[must_use]
    pub fn owned_nodes(&self, node: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![node];
        while let Some(n) = stack.pop() {
            out.push(n);
            stack.extend(self.children(n));
            if let Some(r) = self.shadow_root(n) {
                stack.push(r);
            }
            if let Some(&f) = self.template_contents.get(&n) {
                stack.push(f);
            }
        }
        out
    }

    /// Frees what the document keeps for the nodes of a tree script can no
    /// longer reach (ADR-0076): `root` must be detached and hold itself
    /// (its [`Document::owner_root`]). Their decoded images, canvases and
    /// other per-node state are dropped, and each becomes an empty comment
    /// with no links; the ids stay allocated. Gives the nodes released, none if `root` is not
    /// such a tree.
    pub fn release_tree(&mut self, root: NodeId) -> Vec<NodeId> {
        if root == self.root() || self.owner_root(root) != root {
            return Vec::new();
        }
        let nodes = self.owned_nodes(root);
        for &n in &nodes {
            self.canvases.remove(&n);
            self.images.remove(&n);
            self.open_popovers.remove(&n);
            self.adopted_sheets.remove(&n);
            self.option_selectedness.remove(&n);
            self.selects_without_selection.remove(&n);
            if let Some(r) = self.shadow_roots.remove(&n) {
                self.shadow_hosts.remove(&r);
            }
            if let Some(f) = self.template_contents.remove(&n) {
                self.template_owners.remove(&f);
            }
            // One shared, empty, unlinked node stands for every released
            // one: a slot then costs a pointer.
            self.nodes[n.index()] = std::sync::Arc::clone(&RELEASED);
        }
        self.version += 1;
        nodes
    }

    /// The shadow root whose tree contains `node`, if any.
    #[must_use]
    pub fn containing_shadow_root(&self, node: NodeId) -> Option<NodeId> {
        let r = self.tree_root(node);
        self.shadow_hosts.contains_key(&r).then_some(r)
    }

    /// The parent in the shadow-including tree: a shadow root's parent is
    /// its host.
    #[must_use]
    pub fn composed_parent(&self, node: NodeId) -> Option<NodeId> {
        self.node(node).parent.or_else(|| self.shadow_host(node))
    }

    /// Whether `node` is in the document, crossing shadow roots to their
    /// hosts.
    #[must_use]
    pub fn is_connected(&self, node: NodeId) -> bool {
        let mut n = node;
        loop {
            let r = self.tree_root(n);
            if r == self.root() {
                return true;
            }
            match self.shadow_host(r) {
                Some(h) => n = h,
                None => return false,
            }
        }
    }

    /// The `<template>`'s content fragment, created on first use.
    pub fn template_content(&mut self, template: NodeId) -> NodeId {
        if let Some(&f) = self.template_contents.get(&template) {
            return f;
        }
        let f = self.create_element(FRAGMENT, Vec::new());
        self.template_contents.insert(template, f);
        self.template_owners.insert(f, template);
        f
    }

    /// The `<template>`'s content fragment, if it has one.
    #[must_use]
    pub fn template_content_of(&self, template: NodeId) -> Option<NodeId> {
        self.template_contents.get(&template).copied()
    }

    /// The slot name a node asks for (`slot` attribute; `""` for the
    /// default slot), or `None` when it is not slottable.
    fn slot_name_of(&self, node: NodeId) -> Option<&str> {
        match &self.node(node).data {
            NodeData::Element(e) => Some(e.attr("slot").unwrap_or("")),
            NodeData::Text(_) => Some(""),
            _ => None,
        }
    }

    /// The slot `node` (a child of a shadow host) is assigned to: the
    /// first `<slot>` in tree order of the host's shadow tree with its
    /// name (DOM §4.2.2.3 "find a slot", named assignment).
    #[must_use]
    pub fn assigned_slot(&self, node: NodeId) -> Option<NodeId> {
        let host = self.node(node).parent?;
        let root = self.shadow_root(host)?;
        let want = self.slot_name_of(node)?;
        self.descendants(root)
            .find(|&n| self.node(n).as_element().is_some_and(|e| e.local_name == "slot" && e.attr("name").unwrap_or("") == want))
    }

    /// A `<slot>`'s assigned nodes, in tree order (DOM §4.2.2.3 "find
    /// slottables"); empty for a slot outside a shadow tree.
    #[must_use]
    pub fn assigned_nodes(&self, slot: NodeId) -> Vec<NodeId> {
        let Some(root) = self.containing_shadow_root(slot) else { return Vec::new() };
        let Some(host) = self.shadow_host(root) else { return Vec::new() };
        let name = self.node(slot).as_element().and_then(|e| e.attr("name")).unwrap_or("");
        // Only the first slot with this name receives.
        let first = self
            .descendants(root)
            .find(|&n| self.node(n).as_element().is_some_and(|e| e.local_name == "slot" && e.attr("name").unwrap_or("") == name));
        if first != Some(slot) {
            return Vec::new();
        }
        self.children(host).filter(|&c| self.slot_name_of(c) == Some(name)).collect()
    }

    /// Children in the flat tree (CSS Scoping 1 §2.2), what renders: a
    /// shadow host's shadow tree replaces its children, and a `<slot>`
    /// shows its assigned nodes, else its own children (fallback).
    #[must_use]
    pub fn flat_children(&self, node: NodeId) -> Vec<NodeId> {
        if let Some(r) = self.shadow_root(node) {
            return self.children(r).collect();
        }
        if !self.shadow_roots.is_empty()
            && self.node(node).as_element().is_some_and(|e| e.local_name == "slot")
            && self.containing_shadow_root(node).is_some()
        {
            let assigned = self.assigned_nodes(node);
            if !assigned.is_empty() {
                return assigned;
            }
        }
        self.children(node).collect()
    }

    /// `node` and every descendant, entering shadow trees after their
    /// host (shadow-including tree order, DOM §4.2.2.4).
    #[must_use]
    pub fn shadow_including_descendants(&self, node: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![node];
        while let Some(n) = stack.pop() {
            out.push(n);
            let mut kids: Vec<NodeId> = self.children(n).collect();
            if let Some(r) = self.shadow_root(n) {
                kids.insert(0, r);
            }
            stack.extend(kids.into_iter().rev());
        }
        out
    }

    /// The document node.
    #[must_use]
    pub fn root(&self) -> NodeId {
        NodeId(0)
    }

    /// Number of nodes ever allocated (including detached ones). Side tables
    /// indexed by [`NodeId::index`] should have this length.
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Always `false`: a document contains at least the document node.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        false
    }

    /// The id of the node at arena `index`, if it exists — the inverse of
    /// [`NodeId::index`], for handles that crossed a boundary as numbers
    /// (script bindings).
    #[must_use]
    pub fn node_id(&self, index: usize) -> Option<NodeId> {
        if index >= self.nodes.len() {
            return None;
        }
        u32::try_from(index).ok().map(NodeId)
    }

    /// Borrows a node.
    ///
    /// # Panics
    /// Panics if `id` was not created by this document.
    #[must_use]
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.index()]
    }

    /// A number that grows whenever the tree or a node's data may have
    /// changed: two reads of the same document that see the same version
    /// saw the same tree. Changes to the public maps (`canvases`,
    /// `images`, …) are not counted; use [`Document::touch`] for those.
    #[must_use]
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Counts a change made outside the tree's methods.
    pub fn touch(&mut self) {
        self.version += 1;
    }

    /// Mutably borrows a node's data. Tree links cannot be changed this way.
    pub fn data_mut(&mut self, id: NodeId) -> &mut NodeData {
        self.version += 1;
        &mut std::sync::Arc::make_mut(&mut self.nodes[id.index()]).data
    }

    fn alloc(&mut self, data: NodeData) -> NodeId {
        let id = NodeId(u32::try_from(self.nodes.len()).expect("DOM exceeds 2^32 nodes"));
        self.nodes.push(std::sync::Arc::new(Node::new(data)));
        id
    }

    /// Copies `node` of `src` and its subtree (template contents too) into
    /// this document, unattached; the copy's id. A document node becomes a
    /// fragment.
    pub fn import_node(&mut self, src: &Document, node: NodeId) -> NodeId {
        let copy = match &src.node(node).data {
            NodeData::Element(e) => self.create_foreign_element(&e.local_name, e.attributes.clone()),
            NodeData::Text(t) => self.create_text(t),
            NodeData::Comment(t) => self.create_comment(t),
            NodeData::Doctype { name, public_id, system_id } => self.create_doctype(name, public_id, system_id),
            NodeData::Document => self.create_element(FRAGMENT, Vec::new()),
        };
        for c in src.children(node).collect::<Vec<_>>() {
            let cc = self.import_node(src, c);
            self.append_child(copy, cc);
        }
        if let Some(content) = src.template_content_of(node) {
            let into = self.template_content(copy);
            for c in src.children(content).collect::<Vec<_>>() {
                let cc = self.import_node(src, c);
                self.append_child(into, cc);
            }
        }
        copy
    }

    /// The CSS text of `<style>` element `n`'s sheet: its text, or the
    /// rules script gave it through the CSSOM.
    #[must_use]
    pub fn style_sheet_text(&self, n: NodeId) -> String {
        self.sheet_overrides.get(&n).cloned().unwrap_or_else(|| self.text_content(n))
    }

    /// Creates a detached element.
    pub fn create_element(&mut self, local_name: &str, attributes: Vec<Attribute>) -> NodeId {
        self.alloc(NodeData::Element(ElementData { local_name: local_name.to_ascii_lowercase(), attributes }))
    }

    /// Creates a detached element whose name keeps its case: SVG's
    /// `clipPath`, `linearGradient` (HTML elements are lower-cased).
    pub fn create_foreign_element(&mut self, local_name: &str, attributes: Vec<Attribute>) -> NodeId {
        self.alloc(NodeData::Element(ElementData { local_name: local_name.to_owned(), attributes }))
    }

    /// Creates a detached text node.
    pub fn create_text(&mut self, text: &str) -> NodeId {
        self.alloc(NodeData::Text(text.to_owned()))
    }

    /// Creates a detached comment node.
    pub fn create_comment(&mut self, text: &str) -> NodeId {
        self.alloc(NodeData::Comment(text.to_owned()))
    }

    /// Creates a detached doctype node.
    pub fn create_doctype(&mut self, name: &str, public_id: &str, system_id: &str) -> NodeId {
        self.alloc(NodeData::Doctype { name: name.to_owned(), public_id: public_id.to_owned(), system_id: system_id.to_owned() })
    }

    /// Appends `child` as the last child of `parent`, detaching it from any
    /// previous parent first.
    pub fn append_child(&mut self, parent: NodeId, child: NodeId) {
        debug_assert_ne!(parent, child, "a node cannot be its own child");
        self.version += 1;
        self.detach(child);
        let last = self.nodes[parent.index()].last_child;
        {
            let c = std::sync::Arc::make_mut(&mut self.nodes[child.index()]);
            c.parent = Some(parent);
            c.prev_sibling = last;
        }
        match last {
            Some(last) => std::sync::Arc::make_mut(&mut self.nodes[last.index()]).next_sibling = Some(child),
            None => std::sync::Arc::make_mut(&mut self.nodes[parent.index()]).first_child = Some(child),
        }
        std::sync::Arc::make_mut(&mut self.nodes[parent.index()]).last_child = Some(child);
    }

    /// Inserts `child` into `parent` before `reference` (appends when
    /// `reference` is `None` or not a child of `parent`), detaching it from
    /// any previous parent first (DOM §4.2.3 "insert").
    pub fn insert_before(&mut self, parent: NodeId, child: NodeId, reference: Option<NodeId>) {
        let Some(reference) = reference.filter(|&r| r != child && self.nodes[r.index()].parent == Some(parent)) else {
            self.append_child(parent, child);
            return;
        };
        debug_assert_ne!(parent, child, "a node cannot be its own child");
        self.detach(child);
        let prev = self.nodes[reference.index()].prev_sibling;
        {
            let c = std::sync::Arc::make_mut(&mut self.nodes[child.index()]);
            c.parent = Some(parent);
            c.prev_sibling = prev;
            c.next_sibling = Some(reference);
        }
        std::sync::Arc::make_mut(&mut self.nodes[reference.index()]).prev_sibling = Some(child);
        match prev {
            Some(p) => std::sync::Arc::make_mut(&mut self.nodes[p.index()]).next_sibling = Some(child),
            None => std::sync::Arc::make_mut(&mut self.nodes[parent.index()]).first_child = Some(child),
        }
    }

    /// Whether `ancestor` is `node` or one of its ancestors.
    #[must_use]
    pub fn is_inclusive_ancestor(&self, ancestor: NodeId, node: NodeId) -> bool {
        let mut cur = Some(node);
        while let Some(n) = cur {
            if n == ancestor {
                return true;
            }
            cur = self.nodes[n.index()].parent;
        }
        false
    }

    /// Appends text to `parent`, merging with a trailing text node if there is
    /// one (as the HTML parser's "insert a character" step requires).
    pub fn append_text(&mut self, parent: NodeId, text: &str) {
        if let Some(last) = self.nodes[parent.index()].last_child
            && let NodeData::Text(existing) = &mut std::sync::Arc::make_mut(&mut self.nodes[last.index()]).data
        {
            existing.push_str(text);
            self.version += 1;
            return;
        }
        let t = self.create_text(text);
        self.append_child(parent, t);
    }

    /// Removes `node` from its parent. No-op if already detached.
    pub fn detach(&mut self, node: NodeId) {
        self.version += 1;
        let (parent, prev, next) = {
            let n = &self.nodes[node.index()];
            (n.parent, n.prev_sibling, n.next_sibling)
        };
        let Some(parent) = parent else { return };
        match prev {
            Some(p) => std::sync::Arc::make_mut(&mut self.nodes[p.index()]).next_sibling = next,
            None => std::sync::Arc::make_mut(&mut self.nodes[parent.index()]).first_child = next,
        }
        match next {
            Some(n) => std::sync::Arc::make_mut(&mut self.nodes[n.index()]).prev_sibling = prev,
            None => std::sync::Arc::make_mut(&mut self.nodes[parent.index()]).last_child = prev,
        }
        let n = std::sync::Arc::make_mut(&mut self.nodes[node.index()]);
        n.parent = None;
        n.prev_sibling = None;
        n.next_sibling = None;
    }

    /// Iterates over the direct children of `parent`.
    pub fn children(&self, parent: NodeId) -> Children<'_> {
        Children { doc: self, next: self.nodes[parent.index()].first_child }
    }

    /// The first child of `node`.
    #[must_use]
    pub fn first_child(&self, node: NodeId) -> Option<NodeId> {
        self.nodes[node.index()].first_child
    }

    /// The last child of `node`.
    #[must_use]
    pub fn last_child(&self, node: NodeId) -> Option<NodeId> {
        self.nodes[node.index()].last_child
    }

    /// The next sibling of `node`.
    #[must_use]
    pub fn next_sibling(&self, node: NodeId) -> Option<NodeId> {
        self.nodes[node.index()].next_sibling
    }

    /// The previous sibling of `node`.
    #[must_use]
    pub fn prev_sibling(&self, node: NodeId) -> Option<NodeId> {
        self.nodes[node.index()].prev_sibling
    }

    /// Iterates over `node` and all its descendants in tree (pre-)order.
    pub fn descendants(&self, node: NodeId) -> Descendants<'_> {
        Descendants { doc: self, root: node, next: Some(node) }
    }

    /// The nearest ancestor element (excluding `node` itself).
    #[must_use]
    pub fn parent_element(&self, node: NodeId) -> Option<NodeId> {
        let p = self.node(node).parent?;
        self.node(p).as_element().map(|_| p)
    }

    /// The previous sibling that is an element.
    #[must_use]
    pub fn prev_element_sibling(&self, node: NodeId) -> Option<NodeId> {
        let mut cur = self.prev_sibling(node);
        while let Some(c) = cur {
            if self.node(c).as_element().is_some() {
                return Some(c);
            }
            cur = self.prev_sibling(c);
        }
        None
    }

    /// The `<html>` element (first element child of the document).
    #[must_use]
    pub fn document_element(&self) -> Option<NodeId> {
        self.children(self.root()).find(|&c| self.node(c).as_element().is_some())
    }

    /// Finds the first element with the given local name, in tree order.
    #[must_use]
    pub fn find_element(&self, local_name: &str) -> Option<NodeId> {
        self.descendants(self.root()).find(|&n| self.node(n).as_element().is_some_and(|e| e.local_name == local_name))
    }

    /// The `<body>` element, if any.
    #[must_use]
    pub fn body(&self) -> Option<NodeId> {
        let html = self.document_element()?;
        self.children(html).find(|&c| self.node(c).as_element().is_some_and(|e| e.local_name == "body"))
    }

    /// The `href` of the first `<base>` element that has one, in tree
    /// order (HTML §4.2.3): what the document's relative URLs resolve
    /// against, itself resolved against the document's URL.
    #[must_use]
    pub fn base_href(&self) -> Option<&str> {
        self.descendants(self.root())
            .find_map(|n| self.node(n).as_element().filter(|e| e.local_name == "base").and_then(|e| e.attr("href")))
    }

    /// Concatenated text of all descendant text nodes (DOM `textContent`).
    #[must_use]
    pub fn text_content(&self, node: NodeId) -> String {
        self.descendants(node).filter_map(|n| self.node(n).as_text()).collect()
    }

    /// Serialises the subtree as an indented debug tree, in the format used by
    /// html5lib tests (`| <tag>` / `|   "text"`). Handy for snapshot tests.
    #[must_use]
    pub fn debug_tree(&self, node: NodeId) -> String {
        let mut out = String::new();
        self.debug_tree_into(node, 0, &mut out);
        out
    }

    fn debug_tree_into(&self, node: NodeId, depth: usize, out: &mut String) {
        use fmt::Write as _;
        let indent = "  ".repeat(depth);
        match &self.node(node).data {
            NodeData::Document => {}
            NodeData::Doctype { name, .. } => {
                let _ = writeln!(out, "| {indent}<!DOCTYPE {name}>");
            }
            NodeData::Element(e) => {
                let _ = writeln!(out, "| {indent}<{}>", e.local_name);
                for a in &e.attributes {
                    let _ = writeln!(out, "| {indent}  {}=\"{}\"", a.name, a.value);
                }
            }
            NodeData::Text(t) => {
                let _ = writeln!(out, "| {indent}\"{t}\"");
            }
            NodeData::Comment(c) => {
                let _ = writeln!(out, "| {indent}<!-- {c} -->");
            }
        }
        let child_depth = if matches!(self.node(node).data, NodeData::Document) { 0 } else { depth + 1 };
        for c in self.children(node) {
            self.debug_tree_into(c, child_depth, out);
        }
    }
}

impl fmt::Debug for Document {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.debug_tree(self.root()))
    }
}

/// Iterator over a node's children. See [`Document::children`].
pub struct Children<'a> {
    doc: &'a Document,
    next: Option<NodeId>,
}

impl Iterator for Children<'_> {
    type Item = NodeId;
    fn next(&mut self) -> Option<NodeId> {
        let cur = self.next?;
        self.next = self.doc.next_sibling(cur);
        Some(cur)
    }
}

/// Pre-order iterator over a subtree. See [`Document::descendants`].
pub struct Descendants<'a> {
    doc: &'a Document,
    root: NodeId,
    next: Option<NodeId>,
}

impl Iterator for Descendants<'_> {
    type Item = NodeId;
    fn next(&mut self) -> Option<NodeId> {
        let cur = self.next?;
        // Advance: first child, else next sibling, else climb until a sibling.
        self.next = if let Some(c) = self.doc.first_child(cur) {
            Some(c)
        } else {
            let mut n = cur;
            loop {
                if n == self.root {
                    break None;
                }
                if let Some(s) = self.doc.next_sibling(n) {
                    break Some(s);
                }
                match self.doc.node(n).parent {
                    Some(p) => n = p,
                    None => break None,
                }
            }
        };
        Some(cur)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Document, NodeId, NodeId, NodeId) {
        let mut d = Document::new();
        let html = d.create_element("HTML", vec![]);
        let body = d.create_element("body", vec![Attribute::new("class", "a  b")]);
        let p = d.create_element("p", vec![]);
        d.append_child(d.root(), html);
        d.append_child(html, body);
        d.append_child(body, p);
        (d, html, body, p)
    }

    #[test]
    fn names_are_lowercased() {
        let (d, html, ..) = sample();
        assert_eq!(d.node(html).as_element().unwrap().local_name, "html");
    }

    #[test]
    fn append_and_detach_maintain_links() {
        let (mut d, _, body, p) = sample();
        let q = d.create_element("q", vec![]);
        d.append_child(body, q);
        assert_eq!(d.children(body).collect::<Vec<_>>(), vec![p, q]);
        d.detach(p);
        assert_eq!(d.children(body).collect::<Vec<_>>(), vec![q]);
        assert_eq!(d.prev_sibling(q), None);
        d.append_child(body, p);
        assert_eq!(d.children(body).collect::<Vec<_>>(), vec![q, p]);
    }

    #[test]
    fn descendants_preorder_stays_in_subtree() {
        let (mut d, html, body, p) = sample();
        let t = d.create_text("x");
        d.append_child(p, t);
        let after = d.create_element("footer", vec![]);
        d.append_child(html, after);
        assert_eq!(d.descendants(body).collect::<Vec<_>>(), vec![body, p, t]);
    }

    #[test]
    fn append_text_merges() {
        let (mut d, _, _, p) = sample();
        d.append_text(p, "a");
        d.append_text(p, "b");
        assert_eq!(d.children(p).count(), 1);
        assert_eq!(d.text_content(p), "ab");
    }

    #[test]
    fn classes_and_body_lookup() {
        let (d, _, body, _) = sample();
        assert_eq!(d.body(), Some(body));
        let e = d.node(body).as_element().unwrap();
        assert!(e.has_class("b"));
        assert!(!e.has_class("c"));
    }

    #[test]
    fn insert_before_and_ancestry() {
        let mut d = Document::new();
        let p = d.create_element("div", vec![]);
        d.append_child(d.root(), p);
        let (a, b, c) = (d.create_text("a"), d.create_text("b"), d.create_text("c"));
        d.append_child(p, c);
        d.insert_before(p, a, Some(c));
        d.insert_before(p, b, Some(c));
        assert_eq!(d.text_content(p), "abc");
        d.insert_before(p, c, Some(a)); // move to the front
        assert_eq!(d.text_content(p), "cab");
        d.insert_before(p, a, None);
        assert_eq!(d.text_content(p), "cba");
        assert_eq!(d.prev_sibling(c), None);
        assert!(d.is_inclusive_ancestor(d.root(), b));
        d.detach(p);
        assert!(!d.is_inclusive_ancestor(d.root(), b));
    }
}
