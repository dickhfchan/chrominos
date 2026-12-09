//! Adapts [`chrominos_dom`] elements to the selector matcher's
//! [`chrominos_css::Element`] trait.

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
}

impl<'a> DomElement<'a> {
    /// Wraps `id`, which must be an element of `doc`.
    #[must_use]
    pub fn new(doc: &'a Document, id: NodeId) -> Self {
        debug_assert!(doc.node(id).as_element().is_some());
        Self { doc, id, featureless: false, scope: None }
    }

    /// The same element in a DOM query on `scope`, which `:scope` then
    /// matches (a document or fragment has none: `:scope` is the root).
    #[must_use]
    pub fn scoped(mut self, scope: Option<NodeId>) -> Self {
        self.scope = scope.filter(|&s| self.doc.node(s).as_element().is_some_and(|e| !e.local_name.starts_with('#')));
        self
    }

    /// A shadow host as seen by the rules of its own shadow tree.
    #[must_use]
    pub fn featureless_host(doc: &'a Document, id: NodeId) -> Self {
        Self { doc, id, featureless: true, scope: None }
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
            return Some(Self { doc: self.doc, id: p, featureless: false, scope: self.scope });
        }
        if e.local_name == chrominos_dom::SHADOW_ROOT {
            return self.doc.shadow_host(p).map(|h| Self { doc: self.doc, id: h, featureless: featureless_host, scope: self.scope });
        }
        None
    }
}

impl Element for DomElement<'_> {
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
        self.doc.prev_element_sibling(self.id).map(|id| Self { doc: self.doc, id, featureless: false, scope: self.scope })
    }

    fn next_sibling_element(&self) -> Option<Self> {
        if self.featureless {
            return None;
        }
        let mut cur = self.doc.next_sibling(self.id);
        while let Some(c) = cur {
            if self.doc.node(c).as_element().is_some() {
                return Some(Self { doc: self.doc, id: c, featureless: false, scope: self.scope });
            }
            cur = self.doc.next_sibling(c);
        }
        None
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
}
