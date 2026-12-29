//! Layout for the page's scripts (FR-JS-5, ADR-0016): the engine's
//! [`chrominos_js::LayoutProvider`]. While a script task runs, the script
//! thread holds the document, so geometry reads lay it out there, with the
//! inputs the page shares before each task ([`Shared::update`]): the
//! viewport and its scroll position, scroll containers' offsets, image
//! sizes and web fonts. Stylesheets are gathered from the document itself,
//! as script may have added or changed them; during the load the parser's
//! linked sheets are fetched first if they have not arrived (Chrome runs no
//! script before them), while one script inserted applies once loaded.

use crate::{SheetKey, Viewport, extent, find_fragment, gather_stylesheets, hit_test, padding_box, parse_linked_sheet, scroll_range};
use chrominos_css::{MediaEnvironment, Stylesheet};
use chrominos_dom::{Document, NodeId};
use chrominos_js::{ElementBoxes, PageLayout};
use chrominos_layout::{BoxFragment, BoxKind, Fragment, ImageSizes, LayoutContext, LayoutResult, Rect};
use chrominos_style::{Position, StyleContext, StyleMap};
use chrominos_text::{FontContext, WebFonts};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use url::Url;

/// What the page shares with its scripts' layout.
pub(crate) struct Inputs {
    /// Counts the changes to what a layout depends on
    /// ([`chrominos_js::LayoutProvider::generation`]).
    generation: u64,
    base: Option<Url>,
    viewport: Viewport,
    viewport_scroll: (f32, f32),
    /// What the page's view is held to (scroll anchoring), from its
    /// layout when the task began; and where that put the viewport at
    /// the scripts' last layout, when it moved it. Scripts that change
    /// the content above the view and measure in the same task see the
    /// view where the page will put it, as in Chrome, not thousands of
    /// pixels off (Facebook paused the video in view on that).
    anchor: Option<crate::anchor::Anchor>,
    anchored: Option<f32>,
    scroll_offsets: HashMap<NodeId, (f32, f32)>,
    /// Natural sizes of the images the engine loaded (scripts' own are in
    /// the document).
    images: ImageSizes,
    /// The images decoded for the `load` event, by URL, for the finished
    /// page to use without decoding them again.
    decoded: Arc<crate::InterimImages>,
    web_fonts: Arc<WebFonts>,
    /// Parsed stylesheets, by source.
    sheets: HashMap<SheetKey, Vec<std::sync::Arc<Stylesheet>>>,
    /// The parser's linked stylesheets, fetched before the first layout
    /// during the load.
    parser_sheets: Vec<Url>,
    /// After the load: nothing is waited for.
    live: bool,
    /// Query containers' sizes from the last script layout (`@container`).
    container_sizes: HashMap<NodeId, (f32, f32)>,
    /// The last style pass, for the next.
    style_cache: chrominos_style::StyleCache,
    /// The last layout pass, for the next.
    layout_cache: chrominos_layout::LayoutCache,
    /// The styles of the last script layout: the before-change styles of
    /// the next one's transitions.
    styles: Option<Arc<StyleMap>>,
    /// The CSS animations running after the last script layout.
    animated: crate::transitions::Animated,
    /// The `visibility` the page's animations give elements now.
    animated_visibility: HashMap<NodeId, chrominos_css::properties::Visibility>,
}

/// The page's end of its scripts' layout.
#[derive(Clone)]
pub(crate) struct Shared(Arc<Mutex<Inputs>>);

impl Shared {
    pub(crate) fn new(base: Option<Url>, viewport: Viewport, parser_sheets: Vec<Url>) -> Self {
        Self(Arc::new(Mutex::new(Inputs {
            base,
            viewport,
            viewport_scroll: (0.0, 0.0),
            anchor: None,
            anchored: None,
            scroll_offsets: HashMap::new(),
            generation: 0,
            images: ImageSizes::new(),
            decoded: Arc::default(),
            web_fonts: Arc::new(WebFonts::new()),
            sheets: HashMap::new(),
            parser_sheets,
            live: false,
            container_sizes: HashMap::new(),
            style_cache: chrominos_style::StyleCache::default(),
            layout_cache: chrominos_layout::LayoutCache::default(),
            styles: None,
            animated: HashMap::new(),
            animated_visibility: HashMap::new(),
        })))
    }

    /// Changes the shared inputs (between script tasks).
    pub(crate) fn update(&self, f: impl FnOnce(&mut Inputs)) {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner));
    }

    /// The images decoded before the `load` event, by URL.
    pub(crate) fn decoded(&self) -> Arc<crate::InterimImages> {
        Arc::clone(&self.0.lock().unwrap_or_else(PoisonError::into_inner).decoded)
    }

    /// The handle for [`chrominos_js::ScriptOptions::layout`].
    pub(crate) fn handle(&self) -> chrominos_js::LayoutHandle {
        chrominos_js::LayoutHandle(Arc::new(self.clone()))
    }
}

impl Inputs {
    /// Takes the page's current state.
    pub(crate) fn set(
        &mut self,
        viewport: Viewport,
        viewport_scroll: (f32, f32),
        scroll_offsets: &HashMap<NodeId, (f32, f32)>,
        images: &ImageSizes,
        web_fonts: &Arc<WebFonts>,
        anchor: Option<crate::anchor::Anchor>,
        animated_visibility: &HashMap<NodeId, chrominos_css::properties::Visibility>,
    ) {
        self.anchor = anchor;
        self.anchored = None;
        let same = self.live
            && self.viewport == viewport
            && self.viewport_scroll == viewport_scroll
            && self.scroll_offsets == *scroll_offsets
            && self.images == *images
            && self.animated_visibility == *animated_visibility
            && Arc::ptr_eq(&self.web_fonts, web_fonts);
        if same {
            return;
        }
        self.generation += 1;
        self.viewport = viewport;
        self.viewport_scroll = viewport_scroll;
        self.scroll_offsets.clone_from(scroll_offsets);
        self.images.clone_from(images);
        self.animated_visibility.clone_from(animated_visibility);
        self.web_fonts = Arc::clone(web_fonts);
        self.live = true;
    }
}

impl chrominos_js::LayoutProvider for Shared {
    fn before_load(&self, doc: &Document) {
        let (base, decoded) = {
            let i = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            (i.base.clone(), Arc::clone(&i.decoded))
        };
        // Not under the lock: the images are fetched here.
        let sizes = crate::images_for_load(doc, base.as_ref(), &decoded);
        let mut i = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        i.images = sizes;
        i.generation += 1;
    }

    fn generation(&self) -> u64 {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).generation
    }

    fn layout(&self, doc: &Document, scrolls: &HashMap<NodeId, (f32, f32)>) -> Box<dyn PageLayout> {
        let started = std::time::Instant::now();
        let mut i = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let i = &mut *i;
        if !i.live {
            for url in std::mem::take(&mut i.parser_sheets) {
                let key = SheetKey::Linked(url.clone());
                if !i.sheets.contains_key(&key)
                    && let Ok(res) = chrominos_net::fetch(&url)
                {
                    i.sheets.insert(key, parse_linked_sheet(&res));
                }
            }
        }
        let sheets = gather_stylesheets(doc, i.base.as_ref(), &mut i.sheets);
        #[allow(clippy::cast_precision_loss)]
        let (w, h) = (i.viewport.width as f32, i.viewport.height as f32);
        let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: w, height: h, print: false }, scripting: true, undisplayed: true, container_sizes: None, animated_visibility: Some(&i.animated_visibility) };
        // Images scripts decoded size their boxes too.
        let mut images = i.images.clone();
        #[allow(clippy::cast_precision_loss)]
        images.extend(doc.images.iter().map(|(&n, px)| (n, px.natural)));
        let lctx = LayoutContext {
            fonts: FontContext::global(),
            web_fonts: Some(&i.web_fonts),
            viewport_width: w,
            viewport_height: h,
            images: &images,
            cache: Some(&i.layout_cache),
        };
        let mut sizes = std::mem::take(&mut i.container_sizes);
        let before = started.elapsed();
        let (styles, result, (style_time, layout_time)) = crate::style_and_layout(doc, &ctx, &lctx, &mut sizes, &mut i.style_cache);
        i.container_sizes = sizes;
        // Offsets script set this task, on scroll containers, within range.
        let mut offsets = i.scroll_offsets.clone();
        if let Some(root) = &result.root {
            for (&n, &(x, y)) in scrolls {
                if let Some(f) = find_fragment(root, n).filter(|f| f.style.is_scroll_container()) {
                    let (mx, my) = scroll_range(f);
                    offsets.insert(n, (x.clamp(0.0, mx), y.clamp(0.0, my)));
                }
            }
        }
        // Where script scrolled the viewport this task (the root's entry,
        // clamped by the script host), else the embedder's, moved with
        // the page's anchor.
        let scripted = doc.document_element().and_then(|r| scrolls.get(&r)).copied();
        i.anchored = None;
        if scripted.is_none()
            && let (Some(a), Some(root)) = (&i.anchor, &result.root)
            && let Ok(by) = a.moved(root)
            && by.abs() >= 0.5
        {
            i.anchored = Some((i.viewport_scroll.1 + by).clamp(0.0, (result.document_height - h).max(0.0)));
        }
        // A document that got shorter takes the view with it (CSSOM View
        // §5: the position stays within the scrolling area).
        let max_y = (result.document_height - h).max(0.0);
        if scripted.is_none() && i.anchored.unwrap_or(i.viewport_scroll.1) > max_y {
            i.anchored = Some(max_y);
        }
        let viewport_scroll = scripted.map_or((i.viewport_scroll.0, i.anchored.unwrap_or(i.viewport_scroll.1)), |(x, y)| (x, y.min(max_y)));
        let mut boxes = HashMap::new();
        if let Some(root) = &result.root {
            let view = chrominos_gfx::RectF::new(viewport_scroll.0, viewport_scroll.1, w, h);
            index(root, (0.0, 0.0), false, IDENTITY, (view, None), &offsets, &mut boxes);
        }
        let styles = Arc::new(styles);
        let mut rendered: Vec<NodeId> = boxes.keys().copied().collect();
        rendered.sort_unstable_by_key(|n| n.index());
        let transition_starts = i.styles.as_ref().map_or_else(Vec::new, |old| crate::transitions::starts(old, &styles, &rendered));
        let (animated, animation_changes) =
            crate::transitions::animation_changes(&i.animated, &styles, &rendered, &sheets, &MediaEnvironment { width: w, height: h, print: false });
        i.animated = animated;
        let wants_transitions = crate::transitions::declared(&sheets)
            || crate::transitions::has_keyframes(&sheets)
            || rendered.iter().any(|&n| styles.get(n).is_some_and(|s| crate::transitions::wanted(s)));
        i.styles = Some(Arc::clone(&styles));
        // `CHROMINOS_LAYOUT_LOG=1`: where a slow layout's time went (the
        // script host logs the total and what caused it).
        if started.elapsed().as_millis() >= 50 && std::env::var_os("CHROMINOS_LAYOUT_LOG").is_some_and(|v| v != "0") {
            let (kept, laid) = i.layout_cache.counts();
            eprintln!(
                "[layout-parts] sheets {} ms, style {} ms ({} reused, {} computed), layout {} ms ({kept} boxes reused, {laid} laid out to keep), rest {} ms; {} nodes",
                before.as_millis(),
                style_time.as_millis(),
                i.style_cache.reused,
                i.style_cache.computed,
                layout_time.as_millis(),
                (started.elapsed() - before - style_time - layout_time).as_millis(),
                doc.len(),
            );
        }
        Box::new(Laid {
            result,
            styles,
            boxes,
            fragments: std::sync::OnceLock::new(),
            scroll_offsets: offsets,
            viewport: (w, h),
            viewport_scroll,
            web_fonts: Arc::clone(&i.web_fonts),
            transition_starts,
            animation_changes,
            wants_transitions,
        })
    }

    fn viewport_scroll(&self) -> (f32, f32) {
        let i = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        (i.viewport_scroll.0, i.anchored.unwrap_or(i.viewport_scroll.1))
    }

    fn viewport_size(&self) -> Option<(f32, f32)> {
        let v = self.0.lock().unwrap_or_else(PoisonError::into_inner).viewport;
        #[allow(clippy::cast_precision_loss)]
        Some((v.width as f32, v.height as f32))
    }

    fn scroll_positions(&self) -> Vec<(NodeId, (f32, f32))> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).scroll_offsets.iter().map(|(n, o)| (*n, *o)).collect()
    }
}

/// A box of an element, where it is shown.
struct Placed {
    /// Border box in document coordinates, moved by the scroll offsets of
    /// the scroll containers around it (viewport coordinates when `fixed`).
    rect: Rect,
    /// The border box where layout put it, before any scrolling.
    laid: Rect,
    /// In a `position: fixed` subtree: it does not move with the viewport.
    fixed: bool,
}

/// The product `a · b` of two affine matrices `[a, b, c, d, e, f]`.
fn mul(a: [f32; 6], b: [f32; 6]) -> [f32; 6] {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

/// The bounding box of `r` under the affine matrix `m`.
fn transformed(r: Rect, m: [f32; 6]) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in [(r.x, r.y), (r.right(), r.y), (r.x, r.bottom()), (r.right(), r.bottom())] {
        let (tx, ty) = (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        x0 = x0.min(tx);
        y0 = y0.min(ty);
        x1 = x1.max(tx);
        y1 = y1.max(ty);
    }
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

const IDENTITY: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// The viewport in document coordinates, and the nearest scroll
/// container with its offset: what a sticky box is placed against.
type StickyView<'f> = (chrominos_gfx::RectF, Option<(&'f BoxFragment, (f32, f32))>);

/// Records every element's boxes, in tree order. `matrix` is the product
/// of the transforms of the boxes around `f`: client rectangles are of
/// the transformed boxes (CSSOM View §6.1).
///
/// `sticky` is the viewport in document coordinates and the nearest
/// scroll container with its offset: a sticky box and what it holds are
/// where they are drawn, stuck (CSSOM View gives the rectangles of the
/// boxes as positioned).
fn index<'f>(
    f: &'f BoxFragment,
    shift: (f32, f32),
    fixed: bool,
    matrix: [f32; 6],
    sticky: StickyView<'f>,
    offsets: &HashMap<NodeId, (f32, f32)>,
    out: &mut HashMap<NodeId, Vec<Placed>>,
) {
    // A fixed box escapes the scrolling of the containers around it.
    let (shift, fixed, sticky) = if f.style.position == Position::Fixed { ((0.0, 0.0), true, (sticky.0, None)) } else { (shift, fixed, sticky) };
    let matrix = if f.style.has_transform() { mul(matrix, chrominos_paint::transform_matrix(f)) } else { matrix };
    if let Some(n) = f.node
        && f.kind != BoxKind::Anonymous
    {
        let b = f.border_box;
        let t = if matrix == IDENTITY { b } else { transformed(b, matrix) };
        out.entry(n).or_default().push(Placed { rect: Rect::new(t.x + shift.0, t.y + shift.1, t.width, t.height), laid: b, fixed });
    }
    let mut inner = shift;
    let own = f.node.and_then(|n| offsets.get(&n)).copied().unwrap_or((0.0, 0.0));
    if f.style.clips_overflow() {
        inner = (inner.0 - own.0, inner.1 - own.1);
    }
    let sticky = if f.style.is_scroll_container() { (sticky.0, Some((f, own))) } else { sticky };
    for c in &f.children {
        if let Fragment::Box(b) = c {
            let at = if b.style.position == Position::Sticky {
                let (dx, dy) = chrominos_paint::sticky_offset(b, f, sticky.1, sticky.0);
                (inner.0 + dx, inner.1 + dy)
            } else {
                inner
            };
            index(b, at, fixed, matrix, sticky, offsets, out);
        }
    }
}

/// One layout of the document, for one script task.
struct Laid {
    result: LayoutResult,
    styles: Arc<StyleMap>,
    transition_starts: Vec<chrominos_js::TransitionStart>,
    animation_changes: Vec<chrominos_js::AnimationChange>,
    wants_transitions: bool,
    boxes: HashMap<NodeId, Vec<Placed>>,
    /// Where each node's box is in `result`, made at the first lookup.
    fragments: std::sync::OnceLock<crate::FragmentIndex>,
    scroll_offsets: HashMap<NodeId, (f32, f32)>,
    viewport: (f32, f32),
    viewport_scroll: (f32, f32),
    /// For SVG text (`getBBox`).
    web_fonts: Arc<WebFonts>,
}

impl Laid {
    fn index(&self) -> &crate::FragmentIndex {
        self.fragments.get_or_init(|| self.result.root.as_ref().map(crate::FragmentIndex::new).unwrap_or_default())
    }

    /// How far what is in element `node` is shown, in the viewport, from
    /// where layout put it.
    fn shown(&self, doc: &Document, node: NodeId) -> (f32, f32) {
        let mut n = Some(node);
        while let Some(e) = n {
            if let Some(p) = self.boxes.get(&e).and_then(|b| b.first()) {
                let own = self.styles.get(e).filter(|s| s.clips_overflow()).and_then(|_| self.scroll_offsets.get(&e)).copied().unwrap_or_default();
                let view = if p.fixed { (0.0, 0.0) } else { self.viewport_scroll };
                return (p.rect.x - p.laid.x - own.0 - view.0, p.rect.y - p.laid.y - own.1 - view.1);
            }
            n = doc.node(e).parent();
        }
        (-self.viewport_scroll.0, -self.viewport_scroll.1)
    }

    /// The bounding box of an element's boxes where layout put them
    /// (scrolling moves none of the `offset*` values).
    fn bounds(&self, node: NodeId) -> Option<Rect> {
        let placed = self.boxes.get(&node)?;
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in placed {
            x0 = x0.min(p.laid.x);
            y0 = y0.min(p.laid.y);
            x1 = x1.max(p.laid.right());
            y1 = y1.max(p.laid.bottom());
        }
        Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
    }

    /// `offsetParent` (CSSOM View §7): the nearest positioned ancestor,
    /// `<body>`, or, for a box that is not positioned, a `<td>`, `<th>` or
    /// `<table>`; none for the root, `<body>` and fixed boxes.
    fn offset_parent(&self, doc: &Document, node: NodeId) -> Option<NodeId> {
        let style = self.styles.get(node)?;
        let name = |n: NodeId| doc.node(n).as_element().map(|e| e.local_name.as_str());
        if matches!(name(node), Some("html" | "body")) || style.position == Position::Fixed {
            return None;
        }
        let statically = style.position == Position::Static;
        let mut a = doc.node(node).parent();
        while let Some(p) = a {
            doc.node(p).as_element()?;
            let positioned = self.styles.get(p).is_some_and(|s| s.position != Position::Static);
            if positioned || name(p) == Some("body") || (statically && matches!(name(p), Some("td" | "th" | "table"))) {
                return Some(p);
            }
            a = doc.node(p).parent();
        }
        None
    }
}

impl PageLayout for Laid {
    fn element(&self, doc: &Document, node: NodeId) -> Option<ElementBoxes> {
        let placed = self.boxes.get(&node)?;
        let (vx, vy) = self.viewport_scroll;
        let client_rects = placed
            .iter()
            .map(|p| {
                if p.fixed {
                    [p.rect.x, p.rect.y, p.rect.width, p.rect.height]
                } else {
                    [p.rect.x - vx, p.rect.y - vy, p.rect.width, p.rect.height]
                }
            })
            .collect();
        let bounds = self.bounds(node)?;
        let is_root = doc.document_element() == Some(node);

        // offset*: relative to the offset parent's padding edge, or to the
        // document for none or `<body>`.
        let offset_parent = self.offset_parent(doc, node);
        let (mut ox, mut oy) = (bounds.x, bounds.y);
        if let Some(p) = offset_parent.filter(|&p| doc.body() != Some(p))
            && let Some(pb) = self.boxes.get(&p).and_then(|v| v.first())
        {
            let bw = self.styles.get(p).map_or([0.0; 4], |s| s.border_width);
            ox = bounds.x - pb.laid.x - bw[3];
            oy = bounds.y - pb.laid.y - bw[0];
        }
        // `<body>`'s offsets are zero (CSSOM View §7).
        if doc.body() == Some(node) {
            (ox, oy) = (0.0, 0.0);
        }
        let offset = [ox, oy, bounds.width, bounds.height];

        // client* and scroll*: the padding box of its (block-level or
        // atomic) box; zero for inline boxes. The root's are the viewport's.
        let frag = self.result.root.as_ref().and_then(|r| self.index().get(r, node));
        let (client, scroll) = if is_root {
            let (sx, sy) = self.viewport_scroll;
            ([0.0, 0.0, self.viewport.0, self.viewport.1], [sx, sy, self.result.document_width, self.result.document_height])
        } else if let Some(f) = frag {
            // A table's box is its wrapper, which has no border: Chrome
            // gives its border box as the client area.
            let table =
                matches!(f.style.display, chrominos_css::properties::Display::Table | chrominos_css::properties::Display::InlineTable);
            let pb = if table { f.border_box } else { padding_box(f) };
            let bw = f.style.border_width;
            let (sx, sy) = self.scroll_offsets.get(&node).copied().unwrap_or_default();
            let (sw, sh) = scroll_size(f, pb);
            ([bw[3].round(), bw[0].round(), pb.width, pb.height], [sx, sy, sw, sh])
        } else {
            ([0.0; 4], [0.0; 4])
        };
        Some(ElementBoxes { client_rects, offset_parent, offset, client, scroll })
    }

    fn element_at(&self, x: f32, y: f32) -> Option<NodeId> {
        self.result.root.as_ref().and_then(|r| hit_test(r, x, y, self.viewport_scroll, self.viewport, &self.scroll_offsets))
    }

    fn text_rects(&self, doc: &Document, node: NodeId, start: usize, end: usize) -> Vec<[f32; 4]> {
        let Some(root) = self.result.root.as_ref() else { return Vec::new() };
        let (dx, dy) = doc.node(node).parent().map_or((0.0, 0.0), |p| self.shown(doc, p));
        crate::rich_text::pieces(root, doc, node)
            .iter()
            .filter(|p| p.at.first().is_some_and(|&a| a < end) && p.at.last().is_some_and(|&b| b > start))
            .map(|p| {
                let (a, b) = (p.x(start), p.x(end));
                [p.frag.origin.0 + a + dx, p.top() + dy, b - a, p.height()]
            })
            .collect()
    }

    fn caret_rect(&self, doc: &Document, node: NodeId, offset: usize) -> Option<[f32; 4]> {
        let r = crate::rich_text::caret(self.result.root.as_ref()?, doc, node, offset)?.rect();
        let element = if doc.node(node).as_element().is_some() { node } else { doc.node(node).parent()? };
        let (dx, dy) = self.shown(doc, element);
        Some([r.x + dx, r.y + dy, 0.0, r.h])
    }

    fn caret_at(&self, doc: &Document, scope: NodeId, x: f32, y: f32) -> Option<(NodeId, usize)> {
        crate::rich_text::nearest(self.result.root.as_ref()?, doc, scope, (x, y), &|n| self.shown(doc, n))
    }

    fn document_size(&self) -> (f32, f32) {
        (self.result.document_width, self.result.document_height)
    }

    fn transition_starts(&self) -> Vec<chrominos_js::TransitionStart> {
        self.transition_starts.clone()
    }

    fn wants_transitions(&self) -> bool {
        self.wants_transitions
    }

    fn animation_changes(&self) -> Vec<chrominos_js::AnimationChange> {
        self.animation_changes.clone()
    }

    fn computed_style(&self, doc: &Document, node: NodeId) -> Option<Vec<(&'static str, String)>> {
        crate::computed_style::Resolver {
            doc,
            styles: &self.styles,
            root: self.result.root.as_ref(),
            index: self.index(),
            viewport: self.viewport,
        }
        .resolve(node)
    }

    fn svg_bounding_box(&self, doc: &Document, node: NodeId) -> Option<[f32; 4]> {
        // The outer `<svg>` is the one with a box.
        let mut at = Some(node);
        while at.is_some_and(|n| !self.boxes.contains_key(&n)) {
            at = at.and_then(|n| doc.node(n).parent());
        }
        let outer = at.and_then(|n| self.index().get(self.result.root.as_ref()?, n)).and_then(|f| f.replaced_content).map_or((300.0, 150.0), |r| (r.width, r.height));
        crate::svg_text::bounding_box(doc, &self.styles, node, Some(&self.web_fonts), outer)
    }

    fn sized_by_image(&self, _doc: &Document, node: NodeId) -> bool {
        use chrominos_style::LengthPercentageAuto::Px;
        // Not styled (outside the document, or made since): unsure. A
        // percentage may resolve against a box sized by its content, and
        // `auto` and the content keywords take the image's size.
        self.styles.get(node).is_none_or(|s| !(matches!(s.width, Px(_)) && matches!(s.height, Px(_)) && s.width_keyword.is_none()))
    }
}

/// `scrollWidth`/`scrollHeight`: the padding box, or the content
/// overflowing it with the end padding (CSS Overflow 3 §2.2), if larger.
fn scroll_size(f: &BoxFragment, pb: Rect) -> (f32, f32) {
    let (mut right, mut bottom) = (pb.right(), pb.bottom());
    for c in &f.children {
        let (r, b) = extent(c);
        right = right.max(r);
        bottom = bottom.max(b);
    }
    let px = |l: chrominos_style::LengthPercentage| l.resolve(0.0);
    // A clamping box's content ends at the clamp: what overflows it is the
    // lines after, which take no end padding (as in Chrome).
    let (end_x, end_y) = (px(f.style.padding[1]), if f.style.clamps { 0.0 } else { px(f.style.padding[2]) });
    let w = if right > pb.right() { right + end_x - pb.x } else { pb.width };
    let h = if bottom > pb.bottom() { bottom + end_y - pb.y } else { pb.height };
    (w.max(pb.width), h.max(pb.height))
}
