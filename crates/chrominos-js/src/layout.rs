//! Layout for scripts (FR-JS-5, CSSOM View §6–7, ADR-0016).
//!
//! Scripts read geometry synchronously: `getBoundingClientRect()`,
//! `offsetWidth`, `clientHeight`, `scrollTop`, `elementFromPoint()`. Layout
//! lives above this crate (`chrominos-layout` is a sibling in layer 2), so
//! the embedder supplies it as a [`LayoutProvider`] in
//! [`crate::ScriptOptions::layout`] (dependency inversion, as
//! `chrominos-css` does with `selectors::Element`). The provider lays out
//! the document the script thread holds, with the embedder's stylesheets,
//! fonts, image sizes and scroll positions; the host keeps the result until
//! script changes the document or the task ends (Blink's "update style and
//! layout tree" before a layout read).

use chrominos_dom::{Document, NodeId};
use std::collections::HashMap;
use std::sync::Arc;

/// Lays out a document for its scripts. Called on the script thread, with
/// the document the scripts hold.
pub trait LayoutProvider: Send + Sync {
    /// Styles and lays out `doc` as the embedder would show it now, with
    /// the scroll offsets script set during this task (`scrolls`, clamped
    /// to each scroll container's range) over the embedder's.
    fn layout(&self, doc: &Document, scrolls: &HashMap<NodeId, (f32, f32)>) -> Box<dyn PageLayout>;
    /// The viewport's scroll position (`window.scrollX`/`scrollY`).
    fn viewport_scroll(&self) -> (f32, f32);
    /// The viewport's size in CSS px (`innerWidth`/`innerHeight`), when
    /// the embedder's may change; `None` keeps the one the scripts
    /// started with.
    fn viewport_size(&self) -> Option<(f32, f32)> {
        None
    }
    /// The scroll positions the embedder gave scroll containers (a wheel
    /// over them), by element.
    fn scroll_positions(&self) -> Vec<(NodeId, (f32, f32))> {
        Vec::new()
    }
    /// Styles and lays out `doc`, the document of a same-origin frame
    /// whose window is a realm of this runtime (ADR-0070), with its own
    /// stylesheets (relative to `base`) at the frame's viewport size
    /// (its `<iframe>`'s content box), its viewport scrolled to `scroll`.
    /// `None` when the embedder lays out no frames.
    fn layout_frame(&self, _doc: &Document, _base: Option<&url::Url>, _viewport: (f32, f32), _scroll: (f32, f32)) -> Option<Box<dyn PageLayout>> {
        None
    }
    /// Called once, before the window's `load` event: the event waits for
    /// the document's images (HTML §8.4 "delay the load event"), so the
    /// layouts its listeners ask for are of the page with its images.
    fn before_load(&self, _doc: &Document) {}
    /// A number that changes whenever something a layout depends on,
    /// other than the document, changed: the viewport, a scroll position,
    /// an image's size, the fonts, a stylesheet. While it and the
    /// document's version stay the same, a layout stays valid across
    /// tasks. The default changes on every call: never reuse.
    fn generation(&self) -> u64 {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }
    /// For a `<link rel=stylesheet>` the page's load fetches itself (the
    /// parser's), how to get the response the load fetched, so the link's
    /// `load` event and `sheet` use that response rather than requesting
    /// it again: Blink does not load a resource twice for one document
    /// before its `load` event has finished (`ResourceFetcher`), whatever
    /// HTTP says about reusing it. Run off the script thread.
    fn parser_sheet(&self, _url: &url::Url) -> Option<SheetLoader> {
        None
    }
}

/// How to get a stylesheet's response ([`LayoutProvider::parser_sheet`]).
pub type SheetLoader = Box<dyn FnOnce() -> Result<chrominos_net::Resource, String> + Send>;

/// One layout of a document, queried by element.
pub trait PageLayout {
    /// The boxes of `node`, or `None` when it generates none
    /// (`display: none`, not connected, not an element).
    fn element(&self, doc: &Document, node: NodeId) -> Option<ElementBoxes>;
    /// The topmost element at document position `(x, y)` that takes
    /// pointer events (`document.elementFromPoint`).
    fn element_at(&self, x: f32, y: f32) -> Option<NodeId>;
    /// The document's scrollable size (`documentElement.scrollWidth` /
    /// `scrollHeight`).
    fn document_size(&self) -> (f32, f32);
    /// The resolved values of `node`'s properties as `(name, value)`
    /// pairs, serialised as CSS (`getComputedStyle`, CSSOM §9), or `None`
    /// when it has no computed style (not an element, not connected).
    fn computed_style(&self, doc: &Document, node: NodeId) -> Option<Vec<(&'static str, String)>>;
    /// The bounding box `[x, y, width, height]` of an SVG graphics element
    /// in its own user space (`getBBox()`), or `None` when it shows
    /// nothing or is not rendered.
    fn svg_bounding_box(&self, _doc: &Document, _node: NodeId) -> Option<[f32; 4]> {
        None
    }
    /// Whether `node`'s box may change size with its image's natural size
    /// (an `<img>` whose `width` or `height` is not a length): only then
    /// does an image arriving make the layout stale. True when unsure.
    fn sized_by_image(&self, doc: &Document, node: NodeId) -> bool {
        let _ = (doc, node);
        true
    }
    /// The CSS transitions this layout's styles start, against those of
    /// the provider's layout before it (CSS Transitions 1 §3).
    fn transition_starts(&self) -> Vec<TransitionStart> {
        Vec::new()
    }
    /// Whether the document's styles ask for transitions at all: only
    /// then is it restyled, unasked, after a script changed it.
    fn wants_transitions(&self) -> bool {
        false
    }
}

/// A CSS transition that starts: `property` of `node` changes over
/// `duration` seconds, after `delay` seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct TransitionStart {
    /// The element.
    pub node: NodeId,
    /// The longhand property.
    pub property: &'static str,
    /// `transition-duration`, in seconds (not negative).
    pub duration: f32,
    /// `transition-delay`, in seconds.
    pub delay: f32,
    /// `transition-timing-function`, as CSS text.
    pub easing: String,
    /// The value before and the value after, as comparable keys (a
    /// transition back to where a running one began is shortened, §3.1).
    pub from: String,
    /// See `from`.
    pub to: String,
}

/// An element's geometry, in CSS px.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ElementBoxes {
    /// Border boxes of its fragments (one per line for an inline box),
    /// relative to the viewport: `getClientRects()`.
    pub client_rects: Vec<[f32; 4]>,
    /// `offsetParent`.
    pub offset_parent: Option<NodeId>,
    /// `offsetLeft`, `offsetTop`, `offsetWidth`, `offsetHeight`.
    pub offset: [f32; 4],
    /// `clientLeft`, `clientTop`, `clientWidth`, `clientHeight`.
    pub client: [f32; 4],
    /// `scrollLeft`, `scrollTop`, `scrollWidth`, `scrollHeight`.
    pub scroll: [f32; 4],
}

/// A [`LayoutProvider`] to hand to the script thread.
#[derive(Clone)]
pub struct LayoutHandle(pub Arc<dyn LayoutProvider>);

impl std::fmt::Debug for LayoutHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LayoutHandle")
    }
}

/// The layout of a copy of a frame's document, read with the ids of the
/// original's nodes (ADR-0070): a frame document is a subtree of the
/// page's arena, laid out as a document of its own.
pub(crate) struct MappedLayout {
    /// The copy that was laid out.
    pub doc: Document,
    /// Original node → its copy.
    pub to_copy: HashMap<NodeId, NodeId>,
    /// Copy → the original node.
    pub from_copy: HashMap<NodeId, NodeId>,
    /// The copy's layout.
    pub inner: Box<dyn PageLayout>,
}

impl MappedLayout {
    /// Copies the children of `root` (a document node of `doc`'s arena)
    /// into a document of their own, recording which node is which. A
    /// document without a doctype is in quirks mode (`about:blank`).
    pub(crate) fn copy(doc: &Document, root: NodeId) -> (Document, HashMap<NodeId, NodeId>, HashMap<NodeId, NodeId>) {
        let mut copy = Document::new();
        let top = copy.root();
        let mut to_copy = HashMap::new();
        let mut from_copy = HashMap::new();
        to_copy.insert(root, top);
        from_copy.insert(top, root);
        let mut stack = Vec::new();
        for c in doc.children(root).collect::<Vec<_>>() {
            let n = copy.import_node(doc, c);
            copy.append_child(top, n);
            stack.push((c, n));
        }
        copy.quirks_mode = !doc.children(root).any(|c| matches!(doc.node(c).data, chrominos_dom::NodeData::Doctype { .. }));
        while let Some((o, c)) = stack.pop() {
            to_copy.insert(o, c);
            from_copy.insert(c, o);
            if let Some(t) = doc.sheet_overrides.get(&o) {
                copy.sheet_overrides.insert(c, t.clone());
            }
            let (ok, ck): (Vec<NodeId>, Vec<NodeId>) = (doc.children(o).collect(), copy.children(c).collect());
            if ok.len() == ck.len() {
                stack.extend(ok.into_iter().zip(ck));
            }
        }
        // Sheets adopted by the frame's document.
        if let Some(t) = doc.adopted_sheets.get(&root) {
            copy.adopted_sheets.insert(top, t.clone());
        }
        (copy, to_copy, from_copy)
    }
}

impl PageLayout for MappedLayout {
    fn element(&self, _doc: &Document, node: NodeId) -> Option<ElementBoxes> {
        let mut b = self.inner.element(&self.doc, *self.to_copy.get(&node)?)?;
        b.offset_parent = b.offset_parent.and_then(|p| self.from_copy.get(&p).copied());
        Some(b)
    }
    fn element_at(&self, x: f32, y: f32) -> Option<NodeId> {
        self.inner.element_at(x, y).and_then(|n| self.from_copy.get(&n).copied())
    }
    fn document_size(&self) -> (f32, f32) {
        self.inner.document_size()
    }
    fn computed_style(&self, _doc: &Document, node: NodeId) -> Option<Vec<(&'static str, String)>> {
        self.inner.computed_style(&self.doc, *self.to_copy.get(&node)?)
    }
    fn svg_bounding_box(&self, _doc: &Document, node: NodeId) -> Option<[f32; 4]> {
        self.inner.svg_bounding_box(&self.doc, *self.to_copy.get(&node)?)
    }
}
