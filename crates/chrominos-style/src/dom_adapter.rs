//! Adapts [`chrominos_dom`] elements to the selector matcher's
//! [`chrominos_css::Element`] trait.

use chrominos_css::selectors::{NamedParts, NamesBelow};
use chrominos_css::Element;
use chrominos_dom::{Document, NodeData, NodeId};

/// A DOM element viewed through the selector-matching interface.
///
/// Elements at the top of a shadow tree have the host as their parent,
/// *featureless* (CSS Scoping 1 §3.1.1): it matches only `:host` and
/// friends, and nothing above it is visible. Elements whose parent is a
/// document fragment or a script-made document have no parent element.
#[derive(Clone, Copy)]
pub struct DomElement<'a> {
    doc: &'a Document,
    id: NodeId,
    featureless: bool,
    /// The `:scope` element of a DOM query; the root otherwise.
    scope: Option<NodeId>,
    /// Sibling positions already counted, shared by the elements of one
    /// matching pass.
    indices: Option<&'a SiblingIndices>,
}

/// The position of elements among their element siblings (1-based, and
/// the number of them), counted once per parent: `:nth-child()` on every
/// child of a long list is then linear, not quadratic. Valid while the
/// document does not change.
#[derive(Default)]
pub struct SiblingIndices {
    map: std::cell::RefCell<std::collections::HashMap<NodeId, (u32, u32)>>,
    /// The answers of `:has()` arguments (by address), for each element
    /// they were tested on.
    has: std::cell::RefCell<std::collections::HashMap<(usize, NodeId), bool>>,
    /// What the elements below an element have, for `:has()`. By node
    /// index: asked for each `:has()` of each element.
    below: std::cell::RefCell<Vec<Option<Box<NamesBelow>>>>,
}

impl SiblingIndices {
    /// Whether the names on the elements below `id` can include `needs`.
    /// Computed for all of its subtree at once, so a pass that asks from
    /// the top walks it once.
    fn may_be_below(&self, doc: &Document, id: NodeId, needs: &NamedParts) -> bool {
        if let Some(Some(f)) = self.below.borrow().get(id.index()) {
            return f.may_have_all(needs);
        }
        let mut map = self.below.borrow_mut();
        if map.len() < doc.len() {
            map.resize_with(doc.len(), || None);
        }
        // Parents before children, then folded from the end up.
        let mut order = vec![(id, usize::MAX)];
        let mut i = 0;
        while i < order.len() {
            if map[order[i].0.index()].is_none() {
                order.extend(doc.children(order[i].0).filter(|&c| doc.node(c).as_element().is_some()).map(|c| (c, i)));
            }
            i += 1;
        }
        let mut found = vec![NamesBelow::default(); order.len()];
        for i in (0..order.len()).rev() {
            let (node, parent) = order[i];
            let below = **map[node.index()].get_or_insert_with(|| Box::new(found[i]));
            if let (Some(up), Some(el)) = (found.get_mut(parent), doc.node(node).as_element()) {
                up.merge(&below);
                up.add(&el.local_name, interaction_state(doc, node));
                for a in &el.attributes {
                    up.add_attr(&a.name, &a.value);
                }
            }
        }
        map[id.index()].as_ref().is_none_or(|f| f.may_have_all(needs))
    }

    fn of(&self, doc: &Document, id: NodeId) -> Option<(u32, u32)> {
        if let Some(v) = self.map.borrow().get(&id) {
            return Some(*v);
        }
        let parent = doc.node(id).parent()?;
        let kids: Vec<NodeId> = doc.children(parent).filter(|&c| doc.node(c).as_element().is_some()).collect();
        let mut map = self.map.borrow_mut();
        #[allow(clippy::cast_possible_truncation)]
        let n = kids.len() as u32;
        for (i, k) in kids.into_iter().enumerate() {
            #[allow(clippy::cast_possible_truncation)]
            map.insert(k, (i as u32 + 1, n));
        }
        map.get(&id).copied()
    }
}

impl<'a> DomElement<'a> {
    /// Wraps `id`, which must be an element of `doc`.
    #[must_use]
    pub fn new(doc: &'a Document, id: NodeId) -> Self {
        debug_assert!(doc.node(id).as_element().is_some());
        Self { doc, id, featureless: false, scope: None, indices: None }
    }

    /// The same element in a DOM query on `scope`, which `:scope` then
    /// matches (a document or fragment has none: `:scope` is the root).
    #[must_use]
    pub fn scoped(mut self, scope: Option<NodeId>) -> Self {
        self.scope = scope.filter(|&s| self.doc.node(s).as_element().is_some_and(|e| !e.local_name.starts_with('#')));
        self
    }

    /// The same element, sharing `indices` with the others of a pass over
    /// an unchanging document.
    #[must_use]
    pub fn indexed(mut self, indices: &'a SiblingIndices) -> Self {
        self.indices = Some(indices);
        self
    }

    /// A shadow host as seen by the rules of its own shadow tree.
    #[must_use]
    pub fn featureless_host(doc: &'a Document, id: NodeId) -> Self {
        Self { doc, id, featureless: true, scope: None, indices: None }
    }

    fn data(&self) -> &'a chrominos_dom::ElementData {
        self.doc.node(self.id).as_element().expect("DomElement wraps an element")
    }

    /// The element's parent in its own tree, crossing to the host
    /// (featureless) from the top of a shadow tree.
    fn parent(&self, featureless_host: bool) -> Option<Self> {
        let p = self.doc.node(self.id).parent()?;
        let e = self.doc.node(p).as_element()?;
        if !e.local_name.starts_with('#') {
            return Some(Self { doc: self.doc, id: p, featureless: false, scope: self.scope, indices: self.indices });
        }
        if e.local_name == chrominos_dom::SHADOW_ROOT {
            return self.doc.shadow_host(p).map(|h| Self {
                doc: self.doc,
                id: h,
                featureless: featureless_host,
                scope: self.scope,
                indices: self.indices,
            });
        }
        None
    }
}

impl Element for DomElement<'_> {
    /// `:checked`: options by their selectedness, which script may have
    /// set apart from the `selected` attribute.
    fn is_checked(&self) -> bool {
        let el = self.data();
        match el.local_name.as_str() {
            "option" => self.doc.option_selected(self.id),
            "input" => el.attr("checked").is_some() && el.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("checkbox") || t.eq_ignore_ascii_case("radio")),
            _ => false,
        }
    }

    fn is_scope(&self) -> bool {
        match self.scope {
            Some(s) => s == self.id,
            None => self.is_root(),
        }
    }

    fn parent_element(&self) -> Option<Self> {
        if self.featureless {
            return None;
        }
        self.parent(true)
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        if self.featureless {
            return None;
        }
        self.doc.prev_element_sibling(self.id).map(|id| Self {
            doc: self.doc,
            id,
            featureless: false,
            scope: self.scope,
            indices: self.indices,
        })
    }

    fn next_sibling_element(&self) -> Option<Self> {
        if self.featureless {
            return None;
        }
        let mut cur = self.doc.next_sibling(self.id);
        while let Some(c) = cur {
            if self.doc.node(c).as_element().is_some() {
                return Some(Self { doc: self.doc, id: c, featureless: false, scope: self.scope, indices: self.indices });
            }
            cur = self.doc.next_sibling(c);
        }
        None
    }

    fn first_child_element(&self) -> Option<Self> {
        let id = self.doc.children(self.id).find(|&c| self.doc.node(c).as_element().is_some_and(|e| !e.local_name.starts_with('#')))?;
        Some(Self { doc: self.doc, id, featureless: false, scope: self.scope, indices: self.indices })
    }

    fn is_same(&self, other: &Self) -> bool {
        self.id == other.id
    }

    fn may_contain(&self, needs: &NamedParts, beside: bool) -> bool {
        let Some(indices) = self.indices else { return true };
        let top = if beside { self.doc.node(self.id).parent() } else { Some(self.id) };
        top.is_none_or(|t| indices.may_be_below(self.doc, t, needs))
    }

    fn known_has(&self, list: usize) -> Option<bool> {
        self.indices?.has.borrow().get(&(list, self.id)).copied()
    }

    fn keep_has(&self, list: usize, holds: bool) {
        if let Some(i) = self.indices {
            i.has.borrow_mut().insert((list, self.id), holds);
        }
    }

    fn sibling_position(&self) -> Option<(u32, u32)> {
        if self.featureless {
            return None;
        }
        self.indices?.of(self.doc, self.id)
    }

    fn local_name(&self) -> &str {
        &self.data().local_name
    }

    fn attr(&self, name: &str) -> Option<&str> {
        self.data().attr(name)
    }

    fn is_empty(&self) -> bool {
        self.doc.children(self.id).all(|c| match &self.doc.node(c).data {
            NodeData::Element(_) => false,
            NodeData::Text(t) => t.is_empty(),
            _ => true,
        })
    }

    fn is_root(&self) -> bool {
        // The element under a document (or a script-made document).
        !self.featureless
            && self.doc.node(self.id).parent().is_none_or(|p| match &self.doc.node(p).data {
                NodeData::Document => true,
                NodeData::Element(e) => e.local_name == chrominos_dom::INERT_DOCUMENT,
                _ => false,
            })
    }

    fn is_featureless(&self) -> bool {
        self.featureless
    }

    fn in_own_tree(&self) -> Self {
        Self { featureless: false, ..*self }
    }

    fn composed_parent_element(&self) -> Option<Self> {
        self.parent(false)
    }

    fn is_defined(&self) -> bool {
        let n = self.local_name();
        !n.contains('-') || self.doc.defined_custom_elements.contains(n)
    }

    fn is_popover_open(&self) -> bool {
        self.doc.open_popovers.contains(&self.id)
    }

    fn state(&self) -> u8 {
        if self.featureless { 0 } else { interaction_state(self.doc, self.id) }
    }
}

/// The [`chrominos_css::selectors::state`] bits that hold for `node`, from
/// the document's [`chrominos_dom::Interaction`].
pub(crate) fn interaction_state(doc: &Document, node: NodeId) -> u8 {
    use chrominos_css::selectors::state;
    let i = doc.interaction;
    if i == chrominos_dom::Interaction::default() {
        return 0;
    }
    // Whether `node` is `from` or above it (through shadow hosts).
    let contains = |from: Option<NodeId>| {
        let mut at = from;
        while let Some(n) = at {
            if n == node {
                return true;
            }
            at = doc.node(n).parent().or_else(|| doc.shadow_host(n));
        }
        false
    };
    let mut bits = 0;
    if contains(i.hover) {
        bits |= state::HOVER;
    }
    if contains(i.active) {
        bits |= state::ACTIVE;
    }
    if i.focus == Some(node) {
        bits |= state::FOCUS;
        // Chrome shows the focus where typing goes, whatever gave it; on
        // other elements only when the keyboard gave it.
        let typing = doc.node(node).as_element().is_some_and(|e| {
            matches!(e.local_name.as_str(), "textarea" | "select")
                || e.attr("contenteditable").is_some()
                || (e.local_name == "input"
                    && !matches!(
                        e.attr("type").unwrap_or("text").to_ascii_lowercase().as_str(),
                        "button" | "submit" | "reset" | "checkbox" | "radio" | "image" | "file" | "range" | "color"
                    ))
        });
        if typing {
            bits |= state::FOCUS_VISIBLE;
        }
    }
    if contains(i.focus) {
        bits |= state::FOCUS_WITHIN;
    }
    if i.target == Some(node) {
        bits |= state::TARGET;
    }
    bits
}
