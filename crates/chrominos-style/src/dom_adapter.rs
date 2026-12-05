//! Adapts [`chrominos_dom`] elements to the selector matcher's
//! [`chrominos_css::Element`] trait.

use chrominos_css::Element;
use chrominos_dom::{Document, NodeData, NodeId};

/// A DOM element viewed through the selector-matching interface.
#[derive(Clone, Copy)]
pub struct DomElement<'a> {
    doc: &'a Document,
    id: NodeId,
}

impl<'a> DomElement<'a> {
    /// Wraps `id`, which must be an element of `doc`.
    #[must_use]
    pub fn new(doc: &'a Document, id: NodeId) -> Self {
        debug_assert!(doc.node(id).as_element().is_some());
        Self { doc, id }
    }

    fn data(&self) -> &'a chrominos_dom::ElementData {
        self.doc.node(self.id).as_element().expect("DomElement wraps an element")
    }
}

impl Element for DomElement<'_> {
    fn parent_element(&self) -> Option<Self> {
        self.doc.parent_element(self.id).map(|id| Self { doc: self.doc, id })
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.doc.prev_element_sibling(self.id).map(|id| Self { doc: self.doc, id })
    }

    fn next_sibling_element(&self) -> Option<Self> {
        let mut cur = self.doc.next_sibling(self.id);
        while let Some(c) = cur {
            if self.doc.node(c).as_element().is_some() {
                return Some(Self { doc: self.doc, id: c });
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
}
