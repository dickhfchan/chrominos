//! # chrominos-engine
//!
//! The rendering pipeline as one façade — the role Blink's `LocalFrameView`
//! / `Document::UpdateStyleAndLayout` + `cc` play for a Chromium tab:
//!
//! ```text
//!  fetch ─► HTML parse ─► collect CSS ─► style ─► layout ─► paint ─► raster
//!  (net)     (html)        (css, net)    (style)  (layout)  (paint)   (gfx)
//! ```
//!
//! [`Page`] owns the products of each stage and re-runs the downstream
//! stages when the viewport changes.
//!
//! ```no_run
//! use chrominos_engine::{Page, Viewport};
//! let page = Page::from_html("<h1>Hello</h1>", None, Viewport::new(800, 600));
//! let canvas = page.render_viewport(0.0).unwrap();
//! canvas.save_png(std::path::Path::new("hello.png")).unwrap();
//! ```

use chrominos_css::{CssRule, MediaEnvironment, Stylesheet};
use chrominos_dom::{Document, NodeId};
use chrominos_gfx::{Bitmap, Canvas, DisplayList, GfxError};
use chrominos_layout::{BoxFragment, ImageSizes};
use chrominos_layout::{LayoutContext, LayoutResult};
use chrominos_net::{NetError, Url};
use chrominos_style::{StyleContext, StyleMap};
use chrominos_text::FontContext;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use chrominos_net::fixup_url;

/// Viewport size in CSS px (= device px; DSF 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Viewport {
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

impl Viewport {
    /// Creates a viewport.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

/// Time spent in each pipeline stage, for profiling and the shell's
/// debug overlay.
#[derive(Clone, Copy, Debug, Default)]
pub struct Timings {
    /// HTML parsing.
    pub parse: Duration,
    /// Style resolution.
    pub style: Duration,
    /// Layout.
    pub layout: Duration,
    /// Paint (display-list building).
    pub paint: Duration,
}

/// A loaded document and its rendering products.
pub struct Page {
    url: Option<Url>,
    document: Document,
    stylesheets: Vec<Stylesheet>,
    viewport: Viewport,
    styles: StyleMap,
    images: Images,
    /// Scroll offsets of scroll containers (Blink's `PaintLayerScrollableArea`).
    scroll_offsets: HashMap<NodeId, (f32, f32)>,
    layout: LayoutResult,
    display_list: DisplayList,
    timings: Timings,
}

impl std::fmt::Debug for Page {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Page")
            .field("url", &self.url.as_ref().map(Url::as_str))
            .field("viewport", &self.viewport)
            .field("display_items", &self.display_list.len())
            .finish_non_exhaustive()
    }
}

/// Errors from loading a page.
#[derive(Debug)]
pub enum EngineError {
    /// Fetching the main resource failed.
    Net(NetError),
    /// The resource is not something we can render.
    UnsupportedContent(String),
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineError::Net(e) => write!(f, "{e}"),
            EngineError::UnsupportedContent(m) => write!(f, "cannot display content of type {m}"),
        }
    }
}

impl std::error::Error for EngineError {}

impl From<NetError> for EngineError {
    fn from(e: NetError) -> Self {
        EngineError::Net(e)
    }
}

impl Page {
    /// Fetches and renders `url`.
    ///
    /// # Errors
    /// Fails if the main resource cannot be fetched or is not text.
    pub fn load(url: &Url, viewport: Viewport) -> Result<Self, EngineError> {
        let res = chrominos_net::fetch(url)?;
        let html = match res.mime_type.as_str() {
            "text/html" | "application/xhtml+xml" | "" => res.text(),
            m if m.starts_with("text/") => format!("<pre>{}</pre>", escape_html(&res.text())),
            m => return Err(EngineError::UnsupportedContent(m.to_owned())),
        };
        Ok(Self::from_html(&html, Some(res.url), viewport))
    }

    /// Renders an HTML string. `base_url` resolves relative stylesheet links.
    #[must_use]
    pub fn from_html(html: &str, base_url: Option<Url>, viewport: Viewport) -> Self {
        let t0 = Instant::now();
        let document = chrominos_html::parse(html);
        let parse = t0.elapsed();
        let stylesheets = collect_stylesheets(&document, base_url.as_ref());
        let images = load_images(&document, base_url.as_ref());
        let mut page = Self {
            url: base_url,
            document,
            stylesheets,
            viewport,
            styles: StyleMap::default(),
            images,
            scroll_offsets: HashMap::new(),
            layout: LayoutResult::empty(0.0, 0.0),
            display_list: DisplayList::default(),
            timings: Timings { parse, ..Timings::default() },
        };
        page.update_rendering();
        page
    }

    /// Re-runs style, layout and paint (e.g. after a viewport change).
    pub fn update_rendering(&mut self) {
        #[allow(clippy::cast_precision_loss)]
        let (w, h) = (self.viewport.width as f32, self.viewport.height as f32);
        let t = Instant::now();
        let ctx = StyleContext { author_sheets: &self.stylesheets, viewport: MediaEnvironment { width: w, height: h } };
        self.styles = chrominos_style::compute_styles(&self.document, &ctx);
        self.timings.style = t.elapsed();

        let t = Instant::now();
        let lctx = LayoutContext { fonts: FontContext::global(), viewport_width: w, viewport_height: h, images: &self.images.sizes };
        self.layout = chrominos_layout::layout_document(&self.document, &self.styles, &lctx);
        self.timings.layout = t.elapsed();

        // Keep scroll offsets within the new scroll ranges.
        let mut offsets = std::mem::take(&mut self.scroll_offsets);
        if let Some(root) = &self.layout.root {
            offsets.retain(|node, off| {
                let Some(f) = find_fragment(root, *node).filter(|f| f.style.is_scroll_container()) else { return false };
                let (mx, my) = scroll_range(f);
                *off = (off.0.clamp(0.0, mx), off.1.clamp(0.0, my));
                true
            });
        }
        self.scroll_offsets = offsets;
        self.repaint();
    }

    /// Rebuilds the display list (after a scroll offset change).
    fn repaint(&mut self) {
        let t = Instant::now();
        self.display_list = chrominos_paint::paint_document(&self.layout, self.document.body(), &self.images.bitmaps, &self.scroll_offsets);
        self.timings.paint = t.elapsed();
    }

    /// Scrolls the innermost scroll container under document position
    /// `(x, y)` that can move in the requested direction, bubbling outwards
    /// as Chrome's scroll chaining does. Returns `false` if no container
    /// moved (the caller should then scroll the viewport).
    pub fn scroll_at(&mut self, x: f32, y: f32, dx: f32, dy: f32) -> bool {
        let Some(root) = &self.layout.root else { return false };
        let mut chain = Vec::new();
        scroll_containers_at(root, x, y, &self.scroll_offsets, &mut chain);
        for (node, (mx, my), hidden) in chain.into_iter().rev() {
            // `overflow: hidden` is scrollable by script, not by the user.
            if hidden {
                continue;
            }
            let cur = self.scroll_offsets.get(&node).copied().unwrap_or((0.0, 0.0));
            let next = ((cur.0 + dx).clamp(0.0, mx), (cur.1 + dy).clamp(0.0, my));
            if next != cur {
                self.scroll_offsets.insert(node, next);
                self.repaint();
                return true;
            }
        }
        false
    }

    /// The scroll offset of an element's scroll container.
    #[must_use]
    pub fn scroll_offset(&self, node: NodeId) -> (f32, f32) {
        self.scroll_offsets.get(&node).copied().unwrap_or((0.0, 0.0))
    }

    /// Sets an element's scroll offset (clamped to its scroll range, as
    /// `Element.scrollTo` does). Returns `false` if it is not a scroll
    /// container.
    pub fn set_scroll_offset(&mut self, node: NodeId, x: f32, y: f32) -> bool {
        let Some(f) = self.layout.root.as_ref().and_then(|r| find_fragment(r, node)).filter(|f| f.style.is_scroll_container()) else {
            return false;
        };
        let (mx, my) = scroll_range(f);
        self.scroll_offsets.insert(node, (x.clamp(0.0, mx), y.clamp(0.0, my)));
        self.repaint();
        true
    }

    /// Whether the viewport scrolls (`overflow: hidden` on the root or
    /// `<body>` stops it).
    #[must_use]
    pub fn viewport_scrolls(&self) -> bool {
        !self.layout.viewport_overflow_y.clips()
    }

    /// Changes the viewport and re-renders if it differs.
    pub fn set_viewport(&mut self, viewport: Viewport) {
        if viewport != self.viewport {
            self.viewport = viewport;
            self.update_rendering();
        }
    }

    /// The current viewport.
    #[must_use]
    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// The document URL.
    #[must_use]
    pub fn url(&self) -> Option<&Url> {
        self.url.as_ref()
    }

    /// The parsed document.
    #[must_use]
    pub fn document(&self) -> &Document {
        &self.document
    }

    /// The layout result (fragment tree).
    #[must_use]
    pub fn layout(&self) -> &LayoutResult {
        &self.layout
    }

    /// The painted display list (document coordinates).
    #[must_use]
    pub fn display_list(&self) -> &DisplayList {
        &self.display_list
    }

    /// Per-stage timings of the last update.
    #[must_use]
    pub fn timings(&self) -> Timings {
        self.timings
    }

    /// The document title (`<title>` text with whitespace collapsed).
    #[must_use]
    pub fn title(&self) -> String {
        self.document
            .find_element("title")
            .map(|t| self.document.text_content(t).split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_default()
    }

    /// Scrollable document height in px.
    #[must_use]
    pub fn document_height(&self) -> f32 {
        self.layout.document_height
    }

    /// Paints the visible part of the document into `canvas`, whose top-left
    /// corresponds to document position `(0, scroll_y)`, offset by
    /// `(origin_x, origin_y)` on the canvas.
    pub fn paint_into(&self, canvas: &mut Canvas, origin_x: f32, origin_y: f32, scroll_y: f32) {
        canvas.draw_scrolled(&self.display_list, FontContext::global(), origin_x, origin_y, scroll_y);
    }

    /// Renders the viewport to a new canvas.
    ///
    /// # Errors
    /// Fails for a zero-sized viewport.
    pub fn render_viewport(&self, scroll_y: f32) -> Result<Canvas, GfxError> {
        let mut c = Canvas::new(self.viewport.width, self.viewport.height)?;
        c.clear(chrominos_gfx::Color::WHITE);
        self.paint_into(&mut c, 0.0, 0.0, scroll_y);
        Ok(c)
    }

    /// The `href` of the link at document position `(x, y)`, resolved
    /// against the document URL.
    #[must_use]
    pub fn link_at(&self, x: f32, y: f32) -> Option<Url> {
        let root = self.layout.root.as_ref()?;
        let mut node: Option<NodeId> = hit_test(root, x, y, &self.scroll_offsets);
        while let Some(n) = node {
            if let Some(el) = self.document.node(n).as_element()
                && el.local_name == "a"
                && let Some(href) = el.attr("href")
            {
                return resolve(self.url.as_ref(), href);
            }
            node = self.document.node(n).parent();
        }
        None
    }
}

fn find_fragment(f: &BoxFragment, node: NodeId) -> Option<&BoxFragment> {
    if f.node == Some(node) && !matches!(f.kind, chrominos_layout::BoxKind::InlineBox { .. }) {
        return Some(f);
    }
    f.children.iter().find_map(|c| match c {
        chrominos_layout::Fragment::Box(b) => find_fragment(b, node),
        _ => None,
    })
}

/// The padding box of a fragment (the scrollport of a scroll container).
fn padding_box(f: &BoxFragment) -> chrominos_layout::Rect {
    let (s, b) = (&f.style, f.border_box);
    let w = |i: usize| s.border_width[i].round();
    chrominos_layout::Rect::new(b.x + w(3), b.y + w(0), (b.width - w(1) - w(3)).max(0.0), (b.height - w(0) - w(2)).max(0.0))
}

/// How far a scroll container's contents can scroll: the scrollable
/// overflow (descendants' boxes plus the end padding, CSS Overflow 3 §2.2)
/// beyond the scrollport.
fn scroll_range(f: &BoxFragment) -> (f32, f32) {
    let pb = padding_box(f);
    let (mut right, mut bottom) = (pb.right(), pb.bottom());
    for c in &f.children {
        let (r, b) = extent(c);
        right = right.max(r);
        bottom = bottom.max(b);
    }
    let px = |l: chrominos_style::LengthPercentage| l.resolve(0.0);
    let (end_x, end_y) = (px(f.style.padding[1]), px(f.style.padding[2]));
    let mx = if f.style.overflow_x.is_scrollable() { (right + end_x - pb.right()).max(0.0) } else { 0.0 };
    let my = if f.style.overflow_y.is_scrollable() { (bottom + end_y - pb.bottom()).max(0.0) } else { 0.0 };
    (mx, my)
}

/// Right/bottom edges of a fragment's contribution to scrollable overflow.
fn extent(c: &chrominos_layout::Fragment) -> (f32, f32) {
    use chrominos_layout::Fragment;
    match c {
        Fragment::Box(b) if b.style.position == chrominos_style::Position::Fixed => (f32::MIN, f32::MIN),
        Fragment::Box(b) if b.style.clips_overflow() => (b.border_box.right(), b.border_box.bottom()),
        Fragment::Box(b) => {
            b.children.iter().map(extent).fold((b.border_box.right(), b.border_box.bottom()), |a, e| (a.0.max(e.0), a.1.max(e.1)))
        }
        Fragment::Text(t) => (t.origin.0 + t.run.width, t.origin.1 + t.metrics.descent),
        Fragment::Marker(m) => (m.rect.right(), m.rect.bottom()),
    }
}

/// Scroll containers containing `(x, y)`, outermost first: (element, scroll
/// range, user-scrollable is false).
fn scroll_containers_at(f: &BoxFragment, x: f32, y: f32, offsets: &HashMap<NodeId, (f32, f32)>, out: &mut Vec<(NodeId, (f32, f32), bool)>) {
    let (mut x, mut y) = (x, y);
    if f.style.clips_overflow() {
        if !padding_box(f).contains(x, y) {
            return;
        }
        if let Some(node) = f.node
            && f.style.is_scroll_container()
        {
            let hidden = f.style.overflow_x != chrominos_style::Overflow::Scroll
                && f.style.overflow_x != chrominos_style::Overflow::Auto
                && f.style.overflow_y != chrominos_style::Overflow::Scroll
                && f.style.overflow_y != chrominos_style::Overflow::Auto;
            out.push((node, scroll_range(f), hidden));
            let (sx, sy) = offsets.get(&node).copied().unwrap_or((0.0, 0.0));
            x += sx;
            y += sy;
        }
    }
    for c in f.children.iter().rev() {
        if let chrominos_layout::Fragment::Box(b) = c {
            let before = out.len();
            scroll_containers_at(b, x, y, offsets, out);
            if out.len() > before {
                return;
            }
        }
    }
}

/// Hit testing that honours clipping and scroll offsets.
fn hit_test(f: &BoxFragment, x: f32, y: f32, offsets: &HashMap<NodeId, (f32, f32)>) -> Option<NodeId> {
    let (mut cx, mut cy) = (x, y);
    if f.style.clips_overflow() {
        let inside = padding_box(f).contains(x, y);
        if inside && let Some((sx, sy)) = f.node.and_then(|n| offsets.get(&n)) {
            cx += sx;
            cy += sy;
        }
        if !inside {
            return if f.border_box.contains(x, y) { f.node } else { None };
        }
    }
    for c in f.children.iter().rev() {
        if let chrominos_layout::Fragment::Box(b) = c
            && let Some(n) = hit_test(b, cx, cy, offsets)
        {
            return Some(n);
        }
    }
    if f.border_box.contains(x, y) { f.node } else { None }
}

fn resolve(base: Option<&Url>, href: &str) -> Option<Url> {
    match base {
        Some(b) => b.join(href).ok(),
        None => Url::parse(href).ok(),
    }
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Gathers author stylesheets in document order: `<style>` elements and
/// `<link rel=stylesheet>` (fetched synchronously), expanding `@import`s.
fn collect_stylesheets(doc: &Document, base: Option<&Url>) -> Vec<Stylesheet> {
    let mut sheets = Vec::new();
    for n in doc.descendants(doc.root()) {
        let Some(el) = doc.node(n).as_element() else { continue };
        match el.local_name.as_str() {
            "style" => push_with_imports(&mut sheets, Stylesheet::parse(&doc.text_content(n)), base, 0),
            "link" => {
                let is_sheet = el.attr("rel").is_some_and(|r| r.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case("stylesheet")));
                if !is_sheet {
                    continue;
                }
                let Some(url) = el.attr("href").and_then(|h| resolve(base, h)) else { continue };
                if let Ok(res) = chrominos_net::fetch(&url) {
                    push_with_imports(&mut sheets, Stylesheet::parse(&res.text()), Some(&res.url), 0);
                }
            }
            _ => {}
        }
    }
    sheets
}

/// Decoded images of a document, by `<img>` element.
#[derive(Default)]
struct Images {
    bitmaps: HashMap<NodeId, Arc<Bitmap>>,
    sizes: ImageSizes,
}

/// Fetches and decodes every `<img src>` concurrently (Blink's
/// `ImageLoader` + `ImageResource`). Failures leave the element broken.
fn load_images(doc: &Document, base: Option<&Url>) -> Images {
    let requests: Vec<(NodeId, Url)> = doc
        .descendants(doc.root())
        .filter_map(|n| {
            let el = doc.node(n).as_element()?;
            (el.local_name == "img").then_some(())?;
            let src = el.attr("src")?.trim();
            if src.is_empty() {
                return None;
            }
            Some((n, resolve(base, src)?))
        })
        .collect();
    // Decode each distinct URL once.
    let mut unique: Vec<&Url> = requests.iter().map(|(_, u)| u).collect();
    unique.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    unique.dedup();
    let decoded: HashMap<&str, Arc<Bitmap>> = std::thread::scope(|scope| {
        let handles: Vec<_> = unique
            .iter()
            .map(|u| {
                scope.spawn(move || {
                    let res = chrominos_net::fetch(u).ok()?;
                    Bitmap::decode(&res.body).ok().map(|b| (u.as_str(), Arc::new(b)))
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok().flatten()).collect()
    });
    let mut images = Images::default();
    for (node, url) in &requests {
        if let Some(b) = decoded.get(url.as_str()) {
            #[allow(clippy::cast_precision_loss)]
            images.sizes.insert(*node, (b.width() as f32, b.height() as f32));
            images.bitmaps.insert(*node, Arc::clone(b));
        }
    }
    images
}

fn push_with_imports(out: &mut Vec<Stylesheet>, sheet: Stylesheet, base: Option<&Url>, depth: u8) {
    if depth < 4 {
        for rule in &sheet.rules {
            if let CssRule::Import { url, .. } = rule
                && let Some(u) = resolve(base, url)
                && let Ok(res) = chrominos_net::fetch(&u)
            {
                push_with_imports(out, Stylesheet::parse(&res.text()), Some(&res.url), depth + 1);
            }
        }
    }
    out.push(sheet);
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrominos_layout::Fragment;

    fn page(html: &str) -> Page {
        Page::from_html(html, None, Viewport::new(800, 600))
    }

    fn find_box<'a>(f: &'a chrominos_layout::BoxFragment, doc: &Document, tag: &str) -> Option<&'a chrominos_layout::BoxFragment> {
        if f.node.and_then(|n| doc.node(n).as_element()).is_some_and(|e| e.local_name == tag) {
            return Some(f);
        }
        f.children.iter().find_map(|c| match c {
            Fragment::Box(b) => find_box(b, doc, tag),
            Fragment::Text(_) | Fragment::Marker(_) => None,
        })
    }

    #[test]
    fn body_margin_collapses_with_h1() {
        let p = page("<!doctype html><h1>Title</h1>");
        let root = p.layout().root.as_ref().unwrap();
        let body = find_box(root, p.document(), "body").unwrap();
        let h1 = find_box(root, p.document(), "h1").unwrap();
        assert_eq!(body.border_box.x, 8.0);
        assert!((h1.border_box.y - 21.44).abs() < 0.01, "h1 at {}", h1.border_box.y);
        assert!((body.border_box.y - h1.border_box.y).abs() < 0.01, "body/h1 top margins collapse");
        assert_eq!(h1.border_box.width, 784.0);
    }

    #[test]
    fn sibling_margins_collapse() {
        let p = page(
            "<!doctype html><body style='margin:0'><div style='margin-bottom:30px;height:10px'></div><div id=b style='margin-top:20px;height:10px'></div>",
        );
        let root = p.layout().root.as_ref().unwrap();
        let body = find_box(root, p.document(), "body").unwrap();
        let Fragment::Box(second) = &body.children[1] else { panic!() };
        assert_eq!(second.border_box.y, 40.0);
    }

    #[test]
    fn auto_margins_center() {
        let p = page("<!doctype html><body style='margin:0'><div style='width:200px;margin:0 auto;height:1px'></div>");
        let root = p.layout().root.as_ref().unwrap();
        let div = find_box(root, p.document(), "div").unwrap();
        assert_eq!(div.border_box.x, 300.0);
    }

    #[test]
    fn text_wraps_into_multiple_lines() {
        let words = "lorem ipsum dolor sit amet ".repeat(40);
        let p = page(&format!("<!doctype html><p>{words}</p>"));
        let root = p.layout().root.as_ref().unwrap();
        let para = find_box(root, p.document(), "p").unwrap();
        assert!(para.border_box.height > 50.0, "height {}", para.border_box.height);
        for c in &para.children {
            if let Fragment::Text(t) = c {
                assert!(t.origin.0 + t.run.width <= 8.0 + 784.0 + 0.5, "text overflows line");
            }
        }
    }

    #[test]
    fn display_none_and_title() {
        let p = page("<!doctype html><title> My  Page </title><div style='display:none'>x</div>");
        assert_eq!(p.title(), "My Page");
        let root = p.layout().root.as_ref().unwrap();
        assert!(find_box(root, p.document(), "div").is_none());
    }

    #[test]
    fn renders_pixels() {
        let p = page("<!doctype html><body style='margin:0;background:#00f'><div style='width:10px;height:10px;background:red'></div>");
        let c = p.render_viewport(0.0).unwrap();
        let img = chrominos_gfx::Image::from_canvas(&c);
        assert_eq!(img.pixel(5, 5), [255, 0, 0, 255]);
        assert_eq!(img.pixel(50, 50), [0, 0, 255, 255], "body background propagates to canvas");
    }

    #[test]
    fn link_hit_testing() {
        let p = Page::from_html(
            "<!doctype html><body style='margin:0'><a href='/next' style='display:block;height:20px'>go</a>",
            Some(Url::parse("https://example.com/a/b").unwrap()),
            Viewport::new(800, 600),
        );
        assert_eq!(p.link_at(5.0, 5.0).unwrap().as_str(), "https://example.com/next");
        assert!(p.link_at(5.0, 50.0).is_none());
    }

    #[test]
    fn inline_block_shrinks_to_fit() {
        let p = page("<!doctype html><span style='display:inline-block;padding:4px;border:1px solid'>hi</span>");
        let root = p.layout().root.as_ref().unwrap();
        let span = find_box(root, p.document(), "span").unwrap();
        assert!(span.border_box.width < 40.0, "width {}", span.border_box.width);
    }

    fn by_id<'a>(f: &'a chrominos_layout::BoxFragment, doc: &Document, id: &str) -> Option<&'a chrominos_layout::BoxFragment> {
        if f.node.and_then(|n| doc.node(n).as_element()).and_then(|e| e.id()) == Some(id) {
            return Some(f);
        }
        f.children.iter().find_map(|c| match c {
            Fragment::Box(b) => by_id(b, doc, id),
            Fragment::Text(_) | Fragment::Marker(_) => None,
        })
    }

    fn rect(p: &Page, id: &str) -> (f32, f32, f32, f32) {
        let r = by_id(p.layout().root.as_ref().unwrap(), p.document(), id).unwrap().border_box;
        (r.x, r.y, r.width, r.height)
    }

    // FR-LAYOUT-8
    #[test]
    fn floats_stack_wrap_and_clear() {
        let p = page(
            "<!doctype html><style>div{height:20px}</style>\
             <div id=a style='float:left;width:100px'></div>\
             <div id=b style='float:left;width:100px'></div>\
             <div id=c style='float:right;width:50px;height:50px'></div>\
             <div id=d style='clear:left'></div>",
        );
        assert_eq!(rect(&p, "a"), (8.0, 8.0, 100.0, 20.0));
        assert_eq!(rect(&p, "b"), (108.0, 8.0, 100.0, 20.0));
        assert_eq!(rect(&p, "c"), (742.0, 8.0, 50.0, 50.0));
        assert_eq!(rect(&p, "d").1, 28.0, "cleared below the left floats only");
    }

    // FR-LAYOUT-8
    #[test]
    fn floats_follow_collapsed_margins_and_shorten_lines() {
        let p = page(
            "<!doctype html><div id=f style='float:left;width:300px;height:30px'></div>\
             <p id=p>text text text text</p>",
        );
        // The float is placed after body's margin collapses with p's (16px).
        assert_eq!(rect(&p, "f").1, 16.0);
        let text_x = p.layout().root.as_ref().unwrap().text_content();
        assert!(text_x.contains("text"));
        let para = by_id(p.layout().root.as_ref().unwrap(), p.document(), "p").unwrap();
        let first_text = para.children.iter().find_map(|c| match c {
            Fragment::Text(t) => Some(t.origin.0),
            _ => None,
        });
        assert_eq!(first_text, Some(308.0), "the line starts beside the float");
    }

    // FR-LAYOUT-8
    #[test]
    fn bfc_roots_contain_floats() {
        let p = page("<!doctype html><div id=r style='display:flow-root'><div style='float:left;height:70px;width:10px'></div></div>");
        assert_eq!(rect(&p, "r").3, 70.0);
    }

    // FR-LAYOUT-9
    #[test]
    fn absolute_and_relative_positioning() {
        let p = page(
            "<!doctype html><div id=cb style='position:relative;left:10px;top:5px;width:400px;height:200px;border:5px solid'>\
             <div id=a style='position:absolute;right:10px;bottom:20px;width:50px;height:30px'></div>\
             <div id=s style='position:absolute;width:10px;height:10px'></div></div>",
        );
        // Relative offset moves the box but not the flow.
        assert_eq!(rect(&p, "cb"), (18.0, 13.0, 410.0, 210.0));
        // Inset from the padding box of the containing block.
        assert_eq!(rect(&p, "a"), (18.0 + 5.0 + 400.0 - 10.0 - 50.0, 13.0 + 5.0 + 200.0 - 20.0 - 30.0, 50.0, 30.0));
        // All-auto insets: the static position.
        assert_eq!((rect(&p, "s").0, rect(&p, "s").1), (23.0, 18.0));
    }

    // FR-LAYOUT-9
    #[test]
    fn fixed_content_does_not_scroll() {
        let p = page(
            "<!doctype html><body style='margin:0;height:2000px'>\
             <div style='position:fixed;top:0;left:0;width:20px;height:20px;background:red'></div>",
        );
        let canvas = p.render_viewport(500.0).unwrap();
        let img = chrominos_gfx::Image::from_canvas(&canvas);
        assert_eq!(img.pixel(5, 5), [255, 0, 0, 255]);
    }

    // FR-LAYOUT-10
    #[test]
    fn flex_grow_shrink_and_justify() {
        let p = page(
            "<!doctype html><div style='display:flex;width:600px;margin:0'>\
             <div id=a style='flex:1'></div><div id=b style='flex:2;max-width:250px'></div><div id=c style='width:100px'></div></div>",
        );
        // 500px free: a and b grow 1:2 (166.7 / 333.3), b is capped at 250 and
        // frozen, a takes the rest.
        assert_eq!(rect(&p, "b").2, 250.0);
        assert_eq!(rect(&p, "a").2, 250.0);
        assert_eq!(rect(&p, "c").0, 8.0 + 500.0);
        let p = page(
            "<!doctype html><div style='display:flex;width:300px;justify-content:space-between;align-items:center;height:50px'>\
             <div id=a style='width:50px;height:10px'></div><div id=b style='width:50px;height:20px'></div></div>",
        );
        assert_eq!(rect(&p, "b").0, 8.0 + 250.0);
        assert_eq!(rect(&p, "a").1, 8.0 + 20.0, "centred on the cross axis");
    }

    // FR-LAYOUT-10
    #[test]
    fn flex_items_shrink_to_min_content_and_stretch() {
        let p = page(
            "<!doctype html><div style='display:flex;width:100px'>\
             <div id=a style='width:200px'>Supercalifragilistic</div><div id=b style='width:200px'></div></div>",
        );
        let (a, b) = (rect(&p, "a"), rect(&p, "b"));
        assert!(a.2 > 50.0, "automatic minimum size keeps the long word: {}", a.2);
        assert_eq!(b.3, a.3, "stretched to the line's cross size");
    }

    // FR-LAYOUT-10
    #[test]
    fn flex_column_wrap_and_order() {
        let p = page(
            "<!doctype html><div style='display:flex;flex-direction:column;width:100px'>\
             <div id=a style='height:10px;order:1'></div><div id=b style='height:20px'></div></div>",
        );
        assert_eq!(rect(&p, "b").1, 8.0);
        assert_eq!(rect(&p, "a").1, 28.0, "order puts a after b");
        assert_eq!(rect(&p, "a").2, 100.0, "stretched across");
        let p = page(
            "<!doctype html><div style='display:flex;flex-wrap:wrap;width:100px;gap:5px'>\
             <div id=a style='width:60px;height:10px'></div><div id=b style='width:60px;height:10px'></div></div>",
        );
        assert_eq!((rect(&p, "b").0, rect(&p, "b").1), (8.0, 8.0 + 10.0 + 5.0), "wrapped onto a second line");
    }

    // FR-PAINT-9
    #[test]
    fn overflow_clips_and_scrolls() {
        let mut p = page(
            "<!doctype html><body style='margin:0'>\
             <div id=s style='overflow:auto;width:100px;height:100px'>\
               <div style='height:100px;background:rgb(255,0,0)'></div><div style='height:150px;background:rgb(0,0,255)'></div>\
             </div><div id=after style='height:10px'></div>",
        );
        assert_eq!(rect(&p, "after").1, 100.0, "overflowing content does not push following content");
        let px = |p: &Page, x: u32, y: u32| chrominos_gfx::Image::from_canvas(&p.render_viewport(0.0).unwrap()).pixel(x, y);
        assert_eq!(px(&p, 50, 50), [255, 0, 0, 255]);
        assert_eq!(px(&p, 50, 150), [255, 255, 255, 255], "clipped below the scrollport");
        // Wheel over the scroller scrolls it (range = 250 - 100).
        assert!(p.scroll_at(50.0, 50.0, 0.0, 120.0));
        assert_eq!(px(&p, 50, 50), [0, 0, 255, 255], "scrolled by 120");
        assert!(p.scroll_at(50.0, 50.0, 0.0, 1000.0));
        let node = by_id(p.layout().root.as_ref().unwrap(), p.document(), "s").unwrap().node.unwrap();
        assert_eq!(p.scroll_offset(node), (0.0, 150.0), "clamped to the scroll range");
        assert!(!p.scroll_at(50.0, 50.0, 0.0, 10.0), "at the end: chains to the viewport");
        assert!(!p.scroll_at(50.0, 150.0, 0.0, -10.0), "outside the scroller");
    }

    // FR-PAINT-9
    #[test]
    fn absolute_boxes_escape_clips_below_their_containing_block() {
        let p = page(
            "<!doctype html><body style='margin:0'>\
             <div style='overflow:hidden;width:50px;height:50px'><div style='position:absolute;left:60px;top:0;width:20px;height:20px;background:rgb(255,0,0)'></div></div>\
             <div style='position:relative;overflow:hidden;width:50px;height:50px'><div style='position:absolute;left:60px;top:0;width:20px;height:20px;background:rgb(0,0,255)'></div></div>",
        );
        let img = chrominos_gfx::Image::from_canvas(&p.render_viewport(0.0).unwrap());
        assert_eq!(img.pixel(65, 5), [255, 0, 0, 255], "containing block is the ICB: not clipped");
        assert_eq!(img.pixel(65, 55), [255, 255, 255, 255], "positioned clipping ancestor: clipped");
    }

    // FR-PAINT-9
    #[test]
    fn body_overflow_propagates_to_viewport() {
        let p = page("<!doctype html><body style='overflow:hidden;height:3000px'><div style='width:2000px;height:20px'></div>");
        assert!(!p.viewport_scrolls());
        let p = page("<!doctype html><body style='height:3000px'>");
        assert!(p.viewport_scrolls());
    }

    /// The sticky probe page from `docs/testing/TESTING.md` §5; Chrome's
    /// measured positions are the expected values below.
    const STICKY_PAGE: &str = "<!doctype html><body style='margin:0'>\
        <div style='height:300px'><div style='position:sticky;top:10px;height:40px;background:rgb(255,0,0)'></div></div>\
        <div style='height:1500px'><div style='height:100px'></div><div style='position:sticky;top:0;height:30px;background:rgb(0,0,255)'></div>\
          <div style='position:sticky;bottom:20px;height:30px;background:rgb(0,128,0);margin-top:900px'></div></div>\
        <div id=sc style='overflow:auto;height:200px;width:200px;border:5px solid rgb(0,0,0);padding:10px;margin-top:20px'>\
          <div style='height:50px'></div><div style='position:sticky;top:5px;height:20px;background:rgb(255,165,0)'></div><div style='height:600px'></div></div>\
        <div style='height:2000px'></div>";

    fn pixel_at(p: &Page, scroll_y: f32, x: u32, y: u32) -> [u8; 4] {
        chrominos_gfx::Image::from_canvas(&p.render_viewport(scroll_y).unwrap()).pixel(x, y)
    }

    // FR-LAYOUT-9 (sticky)
    #[test]
    fn sticky_against_the_viewport_matches_chrome() {
        let p = page(STICKY_PAGE);
        let (red, blue, green, white) = ([255, 0, 0, 255], [0, 0, 255, 255], [0, 128, 0, 255], [255, 255, 255, 255]);
        // Chrome: h1 at 10 (scroll 0), 110 (scroll 100), 260 (scroll 280,
        // limited by its 300px section).
        assert_eq!(pixel_at(&p, 0.0, 5, 12), red);
        assert_eq!(pixel_at(&p, 0.0, 5, 5), white, "top:10px applies at scroll 0");
        assert_eq!(pixel_at(&p, 100.0, 5, 12), red);
        assert_eq!(pixel_at(&p, 280.0, 5, 0), red, "doc 260..300 → viewport -20..20");
        assert_eq!(pixel_at(&p, 280.0, 5, 22), white);
        // Chrome: h2 at 1000 and b2 at 1330 (its static position) at scroll 1000.
        assert_eq!(pixel_at(&p, 1000.0, 5, 15), blue);
        assert_eq!(pixel_at(&p, 1000.0, 5, 345), green);
        // b2 at scroll 700: pulled up to 1300 - 20 - 30 = 1250.
        assert_eq!(pixel_at(&p, 700.0, 5, 565), green);
        assert_eq!(pixel_at(&p, 700.0, 5, 585), white, "1250..1280 → viewport 550..580");
    }

    // FR-LAYOUT-9 (sticky)
    #[test]
    fn sticky_in_a_scroll_container_matches_chrome() {
        let mut p = page(STICKY_PAGE);
        let sc = by_id(p.layout().root.as_ref().unwrap(), p.document(), "sc").unwrap();
        let (node, top) = (sc.node.unwrap(), sc.border_box.y);
        assert_eq!(top, 1820.0);
        let orange = [255, 165, 0, 255];
        // Chrome: 65px below the border-box top at scroll 0, 35 at 30, and
        // 20 (= 5 border + 10 padding + 5 top) at 100 and 400.
        for (scroll, expected) in [(0.0, 65.0), (30.0, 35.0), (100.0, 20.0), (400.0, 20.0)] {
            assert!(p.set_scroll_offset(node, 0.0, scroll));
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let y = (expected + 10.0) as u32;
            assert_eq!(pixel_at(&p, 1800.0, 30, 20 + y), orange, "scrollTop {scroll}");
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let above = (expected - 1.0) as u32;
            assert_ne!(pixel_at(&p, 1800.0, 30, 20 + above), orange, "scrollTop {scroll}");
        }
    }

    // FR-PAINT-10
    #[test]
    fn opacity_composites_as_a_group() {
        let p = page(
            "<!doctype html><body style='margin:0'><div style='opacity:0.5'>\
             <div style='width:40px;height:40px;background:rgb(255,0,0)'></div>\
             <div style='width:40px;height:40px;background:rgb(255,0,0);margin-top:-20px'></div></div>",
        );
        let img = chrominos_gfx::Image::from_canvas(&p.render_viewport(0.0).unwrap());
        let a = img.pixel(10, 10);
        assert!(a[0] == 255 && (126..=130).contains(&a[1]), "50% red over white: {a:?}");
        assert_eq!(img.pixel(10, 30), a, "overlap composited once, as a group");
    }

    // FR-PAINT-11
    #[test]
    fn transforms_paint_and_contain_fixed_boxes() {
        let p = page(
            "<!doctype html><body style='margin:0'>\
             <div style='position:absolute;left:100px;top:100px;width:40px;height:20px;transform:translate(-50%,-50%);background:rgb(255,0,0)'></div>\
             <div id=t style='margin-top:200px;width:100px;height:100px;transform:rotate(90deg)'>\
               <div id=f style='position:fixed;left:0;top:0;width:10px;height:10px;background:rgb(0,0,255)'></div></div>",
        );
        let img = chrominos_gfx::Image::from_canvas(&p.render_viewport(0.0).unwrap());
        assert_eq!(img.pixel(81, 91), [255, 0, 0, 255], "translate(-50%, -50%) centres the box on (100, 100)");
        assert_eq!(img.pixel(79, 91), [255, 255, 255, 255]);
        // The fixed box's containing block is the transformed div: laid out
        // at its top-left (0, 200), then rotated 90° about (50, 250).
        assert_eq!((rect(&p, "f").0, rect(&p, "f").1), (0.0, 200.0));
        assert_eq!(img.pixel(95, 205), [0, 0, 255, 255], "rotated with its ancestor");
        assert_eq!(img.pixel(5, 205), [255, 255, 255, 255]);
    }

    /// A page in a temp directory next to a 40×20 green PNG `img.png`.
    fn page_with_image(body: &str) -> Page {
        let dir = std::env::temp_dir().join(format!("chrominos-img-{}-{}", std::process::id(), body.len()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = chrominos_gfx::Image { width: 40, height: 20, rgba: [0, 200, 0, 255].repeat(800) };
        img.save_png(&dir.join("img.png")).unwrap();
        let base = Url::from_file_path(dir.join("index.html")).unwrap();
        Page::from_html(&format!("<!doctype html><body style='margin:0'>{body}"), Some(base), Viewport::new(400, 300))
    }

    // FR-LAYOUT-14
    #[test]
    fn images_have_natural_size_and_paint() {
        let p = page_with_image(
            "<img id=a src=img.png><img id=b src=img.png width=80><img id=c src=img.png style='display:block;max-width:20px'>",
        );
        assert_eq!(rect(&p, "a").2, 40.0);
        assert_eq!(rect(&p, "a").3, 20.0);
        assert_eq!((rect(&p, "b").2, rect(&p, "b").3), (80.0, 40.0), "width attribute keeps the ratio");
        assert_eq!((rect(&p, "c").2, rect(&p, "c").3), (20.0, 10.0), "max-width keeps the ratio");
        let img = chrominos_gfx::Image::from_canvas(&p.render_viewport(0.0).unwrap());
        let (x, y) = (rect(&p, "a").0 + 5.0, rect(&p, "a").1 + 5.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let px = img.pixel(x as u32, y as u32);
        assert_eq!(px, [0, 200, 0, 255]);
    }

    // FR-LAYOUT-14
    #[test]
    fn broken_images() {
        let p = page_with_image("<p><img id=a src=missing.png alt='Alt text'></p><p><img id=b src=missing.png alt=''></p>");
        assert!(p.layout().root.as_ref().unwrap().text_content().contains("Alt text"), "alt text is rendered");
        assert_eq!(rect(&p, "b").2, 0.0, "empty alt: no box");
    }

    // FR-LAYOUT-13
    #[test]
    fn vertical_align_of_images() {
        let p = page_with_image(
            "<div style='line-height:20px'><img id=t src=img.png width=40 height=60 style='vertical-align:top'>\
             <img id=b src=img.png style='vertical-align:bottom'></div>",
        );
        let (t, b) = (rect(&p, "t"), rect(&p, "b"));
        assert_eq!(t.1, 0.0, "top-aligned at the line top");
        assert_eq!(b.1 + b.3, 60.0, "bottom-aligned at the bottom of the 60px line");
    }

    // FR-PAINT-7
    #[test]
    fn z_index_orders_painting() {
        let p = page(
            "<!doctype html><body style='margin:0'>\
             <div style='position:absolute;z-index:2;width:20px;height:20px;background:red'></div>\
             <div style='position:absolute;z-index:1;width:20px;height:20px;background:blue'></div>\
             <div style='position:absolute;z-index:-1;width:40px;height:40px;background:lime'></div>",
        );
        let img = chrominos_gfx::Image::from_canvas(&p.render_viewport(0.0).unwrap());
        assert_eq!(img.pixel(5, 5), [255, 0, 0, 255], "z-index 2 on top");
        assert_eq!(img.pixel(30, 30), [0, 255, 0, 255], "negative z-index still above the canvas");
    }
}
