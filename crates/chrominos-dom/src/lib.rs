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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanvasPixels {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Premultiplied RGBA bytes.
    pub rgba: std::sync::Arc<Vec<u8>>,
}

/// An HTML document: the arena that owns every node.
#[derive(Clone)]
pub struct Document {
    nodes: Vec<Node>,
    /// `true` when the parser saw no (or a legacy) doctype; enables quirks.
    pub quirks_mode: bool,
    /// Bitmaps of `<canvas>` elements that script has drawn on, by element.
    pub canvases: std::collections::HashMap<NodeId, CanvasPixels>,
    /// Decoded images of `<img>` elements that scripts loaded after the
    /// page's own image loading (premultiplied RGBA), for the engine to
    /// paint.
    pub images: std::collections::HashMap<NodeId, CanvasPixels>,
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
            nodes: vec![Node::new(NodeData::Document)],
            quirks_mode: false,
            canvases: std::collections::HashMap::new(),
            images: std::collections::HashMap::new(),
        }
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

    /// Mutably borrows a node's data. Tree links cannot be changed this way.
    pub fn data_mut(&mut self, id: NodeId) -> &mut NodeData {
        &mut self.nodes[id.index()].data
    }

    fn alloc(&mut self, data: NodeData) -> NodeId {
        let id = NodeId(u32::try_from(self.nodes.len()).expect("DOM exceeds 2^32 nodes"));
        self.nodes.push(Node::new(data));
        id
    }

    /// Creates a detached element.
    pub fn create_element(&mut self, local_name: &str, attributes: Vec<Attribute>) -> NodeId {
        self.alloc(NodeData::Element(ElementData { local_name: local_name.to_ascii_lowercase(), attributes }))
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
    pub fn create_doctype(&mut self, name: &str) -> NodeId {
        self.alloc(NodeData::Doctype { name: name.to_owned() })
    }

    /// Appends `child` as the last child of `parent`, detaching it from any
    /// previous parent first.
    pub fn append_child(&mut self, parent: NodeId, child: NodeId) {
        debug_assert_ne!(parent, child, "a node cannot be its own child");
        self.detach(child);
        let last = self.nodes[parent.index()].last_child;
        {
            let c = &mut self.nodes[child.index()];
            c.parent = Some(parent);
            c.prev_sibling = last;
        }
        match last {
            Some(last) => self.nodes[last.index()].next_sibling = Some(child),
            None => self.nodes[parent.index()].first_child = Some(child),
        }
        self.nodes[parent.index()].last_child = Some(child);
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
            let c = &mut self.nodes[child.index()];
            c.parent = Some(parent);
            c.prev_sibling = prev;
            c.next_sibling = Some(reference);
        }
        self.nodes[reference.index()].prev_sibling = Some(child);
        match prev {
            Some(p) => self.nodes[p.index()].next_sibling = Some(child),
            None => self.nodes[parent.index()].first_child = Some(child),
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
            && let NodeData::Text(existing) = &mut self.nodes[last.index()].data
        {
            existing.push_str(text);
            return;
        }
        let t = self.create_text(text);
        self.append_child(parent, t);
    }

    /// Removes `node` from its parent. No-op if already detached.
    pub fn detach(&mut self, node: NodeId) {
        let (parent, prev, next) = {
            let n = &self.nodes[node.index()];
            (n.parent, n.prev_sibling, n.next_sibling)
        };
        let Some(parent) = parent else { return };
        match prev {
            Some(p) => self.nodes[p.index()].next_sibling = next,
            None => self.nodes[parent.index()].first_child = next,
        }
        match next {
            Some(n) => self.nodes[n.index()].prev_sibling = prev,
            None => self.nodes[parent.index()].last_child = prev,
        }
        let n = &mut self.nodes[node.index()];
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
            NodeData::Doctype { name } => {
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
