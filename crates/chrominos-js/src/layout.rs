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
}

/// One layout of a document, queried by element.
pub trait PageLayout {
    /// The boxes of `node`, or `None` when it generates none
    /// (`display: none`, not connected, not an element).
    fn element(&self, doc: &Document, node: NodeId) -> Option<ElementBoxes>;
    /// The topmost element at document position `(x, y)` that takes
    /// pointer events (`document.elementFromPoint`).
    fn element_at(&self, x: f32, y: f32) -> Option<NodeId>;
    /// The rectangles of characters `start..end` (UTF-16 offsets) of text
    /// node `node`, one per line or run, relative to the viewport
    /// (`Range.getClientRects()`).
    fn text_rects(&self, _doc: &Document, _node: NodeId, _start: usize, _end: usize) -> Vec<[f32; 4]> {
        Vec::new()
    }
    /// The caret at a boundary point, relative to the viewport, without a
    /// width.
    fn caret_rect(&self, _doc: &Document, _node: NodeId, _offset: usize) -> Option<[f32; 4]> {
        None
    }
    /// The boundary point inside `scope` nearest to viewport position
    /// `(x, y)`: in text, or in an empty block.
    fn caret_at(&self, _doc: &Document, _scope: NodeId, _x: f32, _y: f32) -> Option<(NodeId, usize)> {
        None
    }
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
    /// The CSS animations this layout's styles start or stop, against
    /// those of the provider's layout before it (CSS Animations 1 §4).
    fn animation_changes(&self) -> Vec<AnimationChange> {
        Vec::new()
    }
}

/// A CSS animation that starts on an element or stops before its end.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationChange {
    /// The element.
    pub node: NodeId,
    /// The `@keyframes` name.
    pub name: String,
    /// Its timing when it starts; `None` when it is taken away.
    pub start: Option<AnimationTiming>,
}

/// When a CSS animation's events fall, in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimationTiming {
    /// `animation-duration` (not negative).
    pub duration: f32,
    /// `animation-delay`.
    pub delay: f32,
    /// `animation-iteration-count` (may be infinite).
    pub iterations: f32,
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
