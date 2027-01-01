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
use chrominos_layout::{BoxFragment, Fragment, ImageSizes};
use chrominos_layout::{LayoutContext, LayoutResult};
use chrominos_net::{NetError, Url};
use chrominos_style::{StyleContext, StyleMap};
use chrominos_text::{FontContext, WebFonts};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Where a video was left transparent for a layer to show it (ADR-0034).
pub use chrominos_gfx::VideoHole;
/// Keeps compiled scripts on disk between runs (ADR-0029).
pub use chrominos_js::enable_bytecode_cache;
pub use chrominos_js::{enable_indexed_db, enable_local_storage, save_indexed_db, save_local_storage};
/// `chrominos.send` for the browser's own pages (ADR-0042).
pub use chrominos_js::webui;
/// Extensions: their manifests and the browser's side of `chrome.*`
/// (ADR-0060).
pub use chrominos_js::{extension_api, extensions};
/// A decoded video frame (ADR-0034).
pub use chrominos_media::Frame as VideoFrame;
pub use chrominos_media::Media as Players;
#[cfg(target_os = "linux")]
pub use chrominos_media::{DECODER_ARGUMENT, DmaBuf, decoder_process, stop_gpu as stop_gpu_video, use_gpu as use_gpu_video};
pub use chrominos_net::{NavigationContext, fixup_url};
pub use forms::{EditKey, PageAction};
pub use script::set_interactive_loads;

/// Device pixels per CSS pixel of the screen pages are shown on, times
/// 100: what inline SVG is rasterised for.
static DEVICE_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100);

/// Tells the engine the window's device scale (2.0 on Retina displays).
/// Inline `<svg>` is then rasterised at device resolution: at one bitmap
/// pixel per CSS pixel YouTube's logo and icons were scaled up and blurry
/// (FR-LAYOUT-15). `render` and the comparisons draw at 1.
pub fn set_device_scale(scale: f32) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    DEVICE_SCALE.store((scale.clamp(1.0, 4.0) * 100.0).round() as u32, std::sync::atomic::Ordering::Relaxed);
    chrominos_js::set_device_scale(scale);
    chrominos_css::media::set_device_scale(scale);
}
/// `ss.mmm` wall-clock time for trace lines (as `[msg]` lines show it).
pub use chrominos_js::clock as log_clock;
/// Registers the embedder's wake-up for script mail (a worker's or another
/// frame's message for a page): [`Page::script_wake`] only sees mail that
/// is already there, so an event loop sleeping until the next timer must
/// wake when some arrives.
pub use chrominos_js::set_mail_waker as set_script_waker;

mod anchor;
mod animations;
mod computed_style;
mod devtools;
mod find;
mod selection;
pub use find::FindResult;
mod fonts;
mod forms;
mod frames;
mod late;
mod media;
mod pointer;
mod preload;
pub mod save;
mod script;
mod script_layout;
mod svg;
mod svg_text;
mod transitions;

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

/// `CHROMINOS_LAYOUT_LOG=1`: report slow renders.
fn render_log() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CHROMINOS_LAYOUT_LOG").is_some_and(|v| v != "0"))
}

/// What pagination needs of a layout ([`PrintLayout`]).
#[derive(Default)]
struct PrintSpans {
    unbreakable: Vec<(f32, f32)>,
    starts: Vec<f32>,
    paragraphs: Vec<Vec<(f32, f32)>>,
}

impl PrintSpans {
    /// A block (or the root) and what is in it: its line boxes are a
    /// paragraph; blocks in it are paragraphs of their own.
    fn block(&mut self, f: &BoxFragment) {
        let mut lines = Vec::new();
        self.contents(f, &mut lines);
        // Fragments on one line (an <em> in a sentence) are one line box.
        lines.sort_by(|a: &(f32, f32), b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f32, f32)> = Vec::new();
        for (t, b) in lines {
            match merged.last_mut() {
                Some(last) if t < last.1 - 1.0 => last.1 = last.1.max(b),
                _ => merged.push((t, b)),
            }
        }
        if !merged.is_empty() {
            self.paragraphs.push(merged);
        }
    }

    /// `f`'s children: text adds line boxes (a fragment's line height
    /// around its baseline, the half-leading on each side, CSS 2 §10.8.1)
    /// to `lines`, inline boxes add theirs, replaced elements cannot be
    /// split, and blocks are paragraphs of their own.
    fn contents(&mut self, f: &BoxFragment, lines: &mut Vec<(f32, f32)>) {
        use chrominos_style::LineHeight;
        for c in &f.children {
            match c {
                Fragment::Box(b) => {
                    self.starts.push(b.border_box.y);
                    if b.replaced_content.is_some() {
                        self.unbreakable.push((b.border_box.y, b.border_box.y + b.border_box.height));
                    } else if matches!(b.kind, chrominos_layout::BoxKind::InlineBox { .. }) {
                        self.contents(b, lines);
                    } else {
                        self.block(b);
                    }
                }
                Fragment::Text(t) => {
                    let m = &t.metrics;
                    let content = m.ascent + m.descent;
                    let lh = match t.style.line_height {
                        LineHeight::Normal => content + m.line_gap,
                        LineHeight::Number(n) => n * t.style.font_size,
                        LineHeight::Px(px) => px,
                    };
                    let top = t.origin.1 - m.ascent - (lh - content) / 2.0;
                    self.unbreakable.push((top, top + lh));
                    self.starts.push(top);
                    lines.push((top, top + lh));
                }
                Fragment::Marker(_) => {}
            }
        }
    }
}

/// A document laid out for print ([`Page::print_layout`]).
#[derive(Clone, Debug)]
pub struct PrintLayout {
    /// Its display list, document coordinates.
    pub list: Arc<DisplayList>,
    /// The width it was laid out at.
    pub width: u32,
    /// Its height.
    pub height: f32,
    /// What a page break should not cut (ADR-0049): each line box and
    /// replaced element, top and bottom, document coordinates.
    pub unbreakable: Vec<(f32, f32)>,
    /// Where boxes and lines start: a page after a break starts at the
    /// first of them, the margin above it truncated (CSS Fragmentation 3
    /// §5.2).
    pub starts: Vec<f32>,
    /// Each block's line boxes, top to bottom (for `orphans` and
    /// `widows`).
    pub paragraphs: Vec<Vec<(f32, f32)>>,
    /// The document's title (headers and footers).
    pub title: String,
    /// The document's URL.
    pub url: Option<Url>,
}

/// A loaded document and its rendering products.
pub struct Page {
    url: Option<Url>,
    /// The document's video players (FR-MEDIA-2), shared with its scripts.
    media: chrominos_media::Media,
    /// A video shown through a layer has a new frame (ADR-0034).
    video_frames_changed: bool,
    document: Document,
    stylesheets: Vec<std::sync::Arc<Stylesheet>>,
    /// The document's `@font-face` families.
    web_fonts: Arc<WebFonts>,
    /// The [`fonts::faces_key`] of the stylesheets `web_fonts` is for.
    fonts_for: u64,
    /// The web fonts of stylesheets scripts changed, loading off the
    /// page's thread: the key of the sheets they are for, and where they
    /// arrive.
    font_load: Option<(u64, std::sync::mpsc::Receiver<WebFonts>)>,
    /// `web_fonts` came from such a load: the first load's fonts, if
    /// still on their way, are older.
    fonts_reloaded: bool,
    /// The viewport's scroll position, as the embedder shows the page.
    viewport_scroll: (f32, f32),
    /// What the page shares with its scripts' layout (FR-JS-5).
    script_layout: Option<script_layout::Shared>,
    viewport: Viewport,
    styles: StyleMap,
    /// CSS animations running on the rendered elements.
    animations: animations::Animations,
    /// The `visibility` they gave their elements in the last style pass.
    animated_visibility: HashMap<NodeId, chrominos_css::properties::Visibility>,
    /// Where DevTools protocol messages for the attached client go
    /// (ADR-0041).
    devtools: Option<std::sync::mpsc::Sender<String>>,
    /// The element DevTools highlights (Overlay.highlightNode), drawn over
    /// the page.
    devtools_highlight: Option<NodeId>,
    /// Find in page, while open (ADR-0045).
    find: Option<find::FindState>,
    /// DevTools' "select an element" mode: the pointer highlights what it
    /// is over and a press picks it, instead of reaching the page.
    devtools_inspect: bool,
    images: Images,
    /// Scroll offsets of scroll containers (Blink's `PaintLayerScrollableArea`).
    scroll_offsets: HashMap<NodeId, (f32, f32)>,
    layout: LayoutResult,
    /// Shared: a commit to the compositor thread (ADR-0036) holds it.
    display_list: Arc<DisplayList>,
    timings: Timings,
    /// The focused text control (FR-FORM-4).
    focus: Option<forms::Focus>,
    /// The focused field's selection anchor (FR-UI-28): the field and the
    /// value index the selection began at.
    field_anchor: Option<(NodeId, usize)>,
    /// The page's text selection, and whether a press is dragging it.
    selection: Option<selection::Selection>,
    selecting: bool,
    /// Shift is held for the edit under way ([`Page::edit_extending`]).
    extending: bool,
    /// Clicks in the press under way (2 a double click).
    click_count: u8,
    /// Shift, Control, Alt and Meta, as last held for a key
    /// ([`Page::set_key_modifiers`]).
    key_modifiers: [bool; 4],
    /// Parsed stylesheets by source (linked by URL, inline by a hash of
    /// their text), for restyling after scripts change the document.
    sheet_memo: HashMap<SheetKey, Vec<std::sync::Arc<Stylesheet>>>,
    /// Query containers' content-box sizes from the last layout (`@container`).
    container_sizes: HashMap<NodeId, (f32, f32)>,
    /// The last style pass, for the next (NFR-PERF-6).
    style_cache: chrominos_style::StyleCache,
    /// Laid out for print (`@media print`), while [`Page::print_layout`]
    /// runs.
    printing: bool,
    /// The last layout pass, for the next (NFR-PERF-16).
    layout_cache: chrominos_layout::LayoutCache,
    /// The focused element the styles were last computed with.
    styled_focus: Option<NodeId>,
    /// A navigation the page's scripts asked for during the load.
    load_navigation: Option<Url>,
    /// Browsing contexts of the document's `<iframe>`s.
    frames: HashMap<NodeId, frames::Frame>,
    /// How deeply this page is nested in frames (0: the tab's page).
    frame_depth: usize,
    /// The frame that has the keyboard focus.
    focused_frame: Option<NodeId>,
    /// The frame the pointer is over.
    hovered_frame: Option<NodeId>,
    /// Where the primary button went down, until it comes up.
    pressed: Option<pointer::Pressed>,
    /// `postMessage` calls to other windows not yet delivered.
    outbox: Vec<chrominos_js::OutMessage>,
    /// Controls the user changed, in order (carried to the finished page
    /// when this is a preview).
    user_edited: Vec<NodeId>,
    /// The page's live script context (user input reaches its listeners).
    script: Option<chrominos_js::ScriptSession>,
    /// Images, posters and fonts still on their way to a page shown
    /// before they arrived (NFR-PERF-27).
    late: Option<late::Late>,
    /// The window's `load` waits for `late` (an early page).
    window_load_pending: bool,
    /// When the scripts next need [`Page::poll_scripts`].
    script_wake: Option<Instant>,
    /// The script task under way in the window (NFR-PERF-12): the script
    /// thread has the document and will send it back with the outcome;
    /// `document` is the copy taken when the task began, to show and
    /// scroll meanwhile.
    script_task: Option<std::sync::mpsc::Receiver<(Document, chrominos_js::InputOutcome)>>,
    /// What a task that was waited for asked of the embedder, for the
    /// next [`Page::poll_scripts`] to return.
    deferred_action: Option<PageAction>,
    /// Where the embedder should scroll the viewport to (a navigation to
    /// a fragment), for [`Page::take_scroll_request`].
    scroll_request: Option<f32>,
    /// The last pointer move that came during a task, delivered after it.
    deferred_move: Option<(f32, f32, u16)>,
    /// When to look next whether the task under way is done.
    task_check: Instant,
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
        Self::load_with_body(url, None, viewport)
    }

    /// Fetches and renders `url`, POSTing `body` (a form submission, see
    /// [`PageAction::Post`]) when given.
    ///
    /// # Errors
    /// As [`Page::load`].
    pub fn load_with_body(url: &Url, body: Option<&str>, viewport: Viewport) -> Result<Self, EngineError> {
        Self::load_progressive(url, body, viewport, |_| {})
    }

    /// [`Page::load_with_body`], calling `first_paint` with a preview as
    /// soon as the HTML and its stylesheets have arrived, before scripts,
    /// images and web fonts finish: see [`Page::from_html_progressive`].
    ///
    /// # Errors
    /// As [`Page::load`].
    pub fn load_progressive(
        url: &Url,
        body: Option<&str>,
        viewport: Viewport,
        first_paint: impl FnMut(Page) + Send,
    ) -> Result<Self, EngineError> {
        Self::load_navigation(url, body, &NavigationContext::default(), viewport, first_paint)
    }

    /// [`Page::load_progressive`] for a navigation started as `nav` says,
    /// which sets the request's `Referer` and Fetch Metadata headers.
    ///
    /// # Errors
    /// As [`Page::load`].
    pub fn load_navigation(
        url: &Url,
        body: Option<&str>,
        nav: &NavigationContext,
        viewport: Viewport,
        first_paint: impl FnMut(Page) + Send,
    ) -> Result<Self, EngineError> {
        let res = chrominos_net::fetch_document(url, body, nav)?;
        let html = match res.mime_type.as_str() {
            "text/html" | "application/xhtml+xml" | "" => res.text(),
            m if m.starts_with("text/") => format!("<pre>{}</pre>", escape_html(&res.text())),
            m => return Err(EngineError::UnsupportedContent(m.to_owned())),
        };
        Ok(Self::from_html_progressive(&html, Some(res.url), viewport, first_paint))
    }

    /// Renders an HTML string. `base_url` resolves relative stylesheet links.
    #[must_use]
    pub fn from_html(html: &str, base_url: Option<Url>, viewport: Viewport) -> Self {
        Self::from_html_progressive(html, base_url, viewport, |_| {})
    }

    /// Renders an HTML string progressively, like Chrome's first paint
    /// (NFR-PERF-3). Subresource downloads start as soon as the HTML is
    /// parsed (the preload scanner). When the document has scripts, a
    /// preview of the pre-script DOM with its stylesheets (render-blocking,
    /// as in Chrome), but without images or web fonts, is passed to
    /// `first_paint` while the scripts run; the returned page is the
    /// finished one.
    #[must_use]
    pub fn from_html_progressive(html: &str, base_url: Option<Url>, viewport: Viewport, first_paint: impl FnMut(Page) + Send) -> Self {
        let t0 = Instant::now();
        let scripting = script::enabled();
        let mut document = chrominos_html::parse_with_scripting(html, scripting);
        #[allow(clippy::cast_precision_loss)]
        let env = MediaEnvironment { width: viewport.width as f32, height: viewport.height as f32, print: false };
        if base_url.as_ref().is_some_and(|u| matches!(u.scheme(), "http" | "https")) {
            preload::scan(&document, base_url.as_ref(), env);
        }
        // Linked stylesheets parsed once per load, shared by the preview
        // and the finished page.
        let memo = SheetMemo::default();
        let has_scripts = scripting
            && document.descendants(document.root()).any(|n| document.node(n).as_element().is_some_and(|e| e.local_name == "script"));
        let shared = script_layout::Shared::new(base_url.clone(), viewport, linked_sheet_urls(&document, base_url.as_ref()));
        let media = chrominos_media::Media::new(!script::interactive_loads());
        // Previews while scripts run: the pre-script document first, then
        // (in the window) the document as scripts have built it so far,
        // every half second at most, each with the stylesheets and the
        // images that have arrived. A preview worker builds them; it skips
        // to the newest snapshot and stops when the scripts are done, so
        // every preview is delivered before the finished page.
        let (snapshots, newest) = std::sync::mpsc::channel::<Document>();
        let scripts_done = std::sync::atomic::AtomicBool::new(false);
        let progress = (has_scripts && script::interactive_loads()).then(|| {
            let tx = snapshots.clone();
            chrominos_js::Progress(Arc::new(move |d| {
                let _ = tx.send(d);
            }))
        });
        let script::Ran { session, navigation: load_navigation, messages, scrolls, early } = std::thread::scope(|scope| {
            if has_scripts {
                let _ = snapshots.send(document.clone());
                let (base, memo, done) = (base_url.clone(), &memo, &scripts_done);
                let mut first_paint = first_paint;
                scope.spawn(move || {
                    let decoded = InterimImages::default();
                    let mut first = true;
                    loop {
                        let mut snapshot = match newest.recv_timeout(Duration::from_millis(20)) {
                            Ok(d) => d,
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if !done.load(std::sync::atomic::Ordering::Acquire) => continue,
                            Err(_) => return,
                        };
                        while let Ok(d) = newest.try_recv() {
                            snapshot = d;
                        }
                        if !first && done.load(std::sync::atomic::Ordering::Acquire) {
                            return; // the finished page is coming
                        }
                        let stylesheets = collect_stylesheets(&snapshot, base.as_ref(), memo);
                        // The first preview waits for no image; later ones
                        // show those that have arrived.
                        let images = if first { Images::default() } else { arrived_images(&snapshot, base.as_ref(), &decoded) };
                        let res = Subresources { stylesheets, web_fonts: WebFonts::new(), images, parse: Duration::ZERO };
                        // No players: a preview must not start decoders.
                        let mut preview = Self::assemble(snapshot, base.clone(), viewport, res, None, chrominos_media::Media::inert());
                        preview.update_rendering();
                        first_paint(preview);
                        first = false;
                    }
                });
            }
            let ran = if scripting { script::run(&mut document, Some(html), base_url.as_ref(), viewport, shared.handle(), media.clone(), progress) } else { script::Ran::default() };
            scripts_done.store(true, std::sync::atomic::Ordering::Release);
            ran
        });
        let parse = t0.elapsed(); // includes script execution
        let label = base_url.as_ref().map_or_else(String::new, |u| u.as_str().chars().take(90).collect::<String>());
        let short = || label.clone();
        frames::trace(|| format!("load phase: scripts done after {} ms: {}", parse.as_millis(), short()));
        // Stylesheets and images do not depend on each other: fetch both
        // at once. Web fonts need the stylesheets, so they load while
        // images do.
        //
        // A page handed over early waits for its stylesheets only, as
        // Chrome's rendering does: images, posters and fonts still on
        // their way are put in as they arrive (NFR-PERF-27).
        let mut late = None;
        let (stylesheets, web_fonts, images) = if early {
            let sheets = collect_stylesheets(&document, base_url.as_ref(), &memo);
            let images = arrived_images(&document, base_url.as_ref(), &shared.decoded());
            let on_the_way = late::Late::start(&document, base_url.as_ref(), &images, &sheets, env);
            let mut images = images;
            for n in on_the_way.pending() {
                images.sizes.entry(n).or_insert(PENDING_IMAGE);
            }
            late = Some(on_the_way);
            (sheets, WebFonts::new(), images)
        } else {
            std::thread::scope(|scope| {
                let images = scope.spawn(|| {
                    let mut images = load_images(&document, base_url.as_ref(), &shared.decoded());
                    images.posters = media::load_posters(&document, base_url.as_ref());
                    images
                });
                let sheets = collect_stylesheets(&document, base_url.as_ref(), &memo);
                let web_fonts = fonts::load_web_fonts(&sheets, &env, &document);
                (sheets, web_fonts, images.join().unwrap_or_default())
            })
        };
        frames::trace(|| format!("load phase: subresources done after {} ms: {}", t0.elapsed().as_millis(), short()));
        let mut page = Self::assemble(document, base_url, viewport, Subresources { stylesheets, web_fonts, images, parse }, session, media);
        page.load_navigation = match load_navigation {
            Some(chrominos_js::Navigation::Url(u)) => Some(u),
            // A download started during load is not a navigation.
            Some(chrominos_js::Navigation::Download(..)) => None,
            // Printing during load: Chrome prints the loaded page; not
            // here (ADR-0049).
            Some(chrominos_js::Navigation::Print) => None,
            // A form submitted by script during load: GET forms only.
            Some(chrominos_js::Navigation::SubmitForm(form, submitter)) => match page.submit(form, submitter) {
                Some(PageAction::Navigate(u)) => Some(u),
                _ => None,
            },
            None => None,
        };
        page.late = late;
        page.take_fonts_at_hand();
        page.window_load_pending = early && page.script.is_some();
        page.outbox = messages;
        page.script_layout = page.script.is_some().then_some(shared);
        page.sheet_memo = memo
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .into_iter()
            .map(|(u, s)| (SheetKey::Linked(u), s))
            .collect();
        page.update_rendering();
        for (node, x, y) in scrolls {
            page.set_scroll_offset(node, x, y);
        }
        page.sync_frames();
        frames::trace(|| format!("load phase: page ready after {} ms: {}", t0.elapsed().as_millis(), short()));
        page
    }

    fn assemble(
        document: Document,
        url: Option<Url>,
        viewport: Viewport,
        res: Subresources,
        script: Option<chrominos_js::ScriptSession>,
        media: chrominos_media::Media,
    ) -> Self {
        let Subresources { stylesheets, web_fonts, images, parse } = res;
        #[allow(clippy::cast_precision_loss)]
        let fonts_for = fonts::faces_key(&stylesheets, &MediaEnvironment { width: viewport.width as f32, height: viewport.height as f32, print: false });
        Self {
            url,
            media,
            video_frames_changed: false,
            document,
            stylesheets,
            web_fonts: Arc::new(web_fonts),
            viewport_scroll: (0.0, 0.0),
            script_layout: None,
            viewport,
            styles: StyleMap::default(),
            animations: animations::Animations::default(),
            animated_visibility: HashMap::new(),
            devtools: None,
            devtools_highlight: None,
            find: None,
            devtools_inspect: false,
            images,
            scroll_offsets: HashMap::new(),
            layout: LayoutResult::empty(0.0, 0.0),
            display_list: Arc::default(),
            timings: Timings { parse, ..Timings::default() },
            focus: None,
            field_anchor: None,
            selection: None,
            selecting: false,
            extending: false,
            click_count: 1,
            key_modifiers: [false; 4],
            user_edited: Vec::new(),
            load_navigation: None,
            frames: HashMap::new(),
            frame_depth: 0,
            focused_frame: None,
            hovered_frame: None,
            pressed: None,
            outbox: Vec::new(),
            sheet_memo: HashMap::new(),
            container_sizes: HashMap::new(),
            style_cache: chrominos_style::StyleCache::default(),
            printing: false,
            layout_cache: chrominos_layout::LayoutCache::default(),
            styled_focus: None,
            // Timers set during load may be pending: look soon.
            script_wake: script.as_ref().map(|_| Instant::now()),
            script_task: None,
            deferred_action: None,
            scroll_request: None,
            deferred_move: None,
            task_check: Instant::now(),
            late: None,
            window_load_pending: false,
            script,
            fonts_for,
            font_load: None,
            fonts_reloaded: false,
        }
    }

    /// Changes what the user is interacting with (`:hover`, `:active`,
    /// `:focus`, `:target`), and restyles if a stylesheet tests a state
    /// that changed (FR-CSS-26). Returns whether it did.
    pub(crate) fn interact(&mut self, change: impl FnOnce(&mut chrominos_dom::Interaction)) -> bool {
        use chrominos_css::selectors::state;
        let old = self.document.interaction;
        let mut new = old;
        change(&mut new);
        if new == old {
            return false;
        }
        self.document.interaction = new;
        let mut bits = 0;
        if new.hover != old.hover {
            bits |= state::HOVER;
        }
        if new.active != old.active {
            bits |= state::ACTIVE;
        }
        if new.focus != old.focus {
            bits |= state::FOCUS | state::FOCUS_VISIBLE | state::FOCUS_WITHIN;
        }
        if new.target != old.target {
            bits |= state::TARGET;
        }
        if self.style_cache.dynamic_states() & bits == 0 {
            return false;
        }
        self.update_rendering();
        true
    }

    /// Re-runs style, layout and paint (e.g. after a viewport change).
    pub fn update_rendering(&mut self) {
        self.update_rendering_once();
        // Animations of `visibility` that this pass started or stopped, or
        // that moved on since the last: once more with what they show.
        if self.take_animated_visibility() {
            self.update_rendering_once();
        }
    }

    /// Takes the `visibility` running animations give now. Returns whether
    /// it is other than the last style pass had.
    fn take_animated_visibility(&mut self) -> bool {
        let now = self.animations.visibility(Instant::now());
        let changed = now != self.animated_visibility;
        self.animated_visibility = now;
        changed
    }

    fn update_rendering_once(&mut self) {
        let started = Instant::now();
        // Videos: players for new sources, and their boxes' sizes.
        self.sync_media();
        self.styled_focus = self.document.interaction.focus;
        #[allow(clippy::cast_precision_loss)]
        let (w, h) = (self.viewport.width as f32, self.viewport.height as f32);
        let ctx = StyleContext {
            author_sheets: &self.stylesheets,
            viewport: MediaEnvironment { width: w, height: h, print: self.printing },
            scripting: script::enabled(),
            undisplayed: false,
            container_sizes: None,
            animated_visibility: Some(&self.animated_visibility),
        };
        // Images scripts loaded since the last layout size their boxes.
        self.images.sync_canvases(&self.document);
        let lctx = LayoutContext {
            fonts: FontContext::global(),
            web_fonts: Some(self.web_fonts.as_ref()),
            viewport_width: w,
            viewport_height: h,
            images: &self.images.sizes,
            cache: Some(&self.layout_cache),
        };
        let (styles, layout, timings) = style_and_layout(&self.document, &ctx, &lctx, &mut self.container_sizes, &mut self.style_cache);
        let before = std::mem::replace(&mut self.layout, layout);
        let old_styles = std::mem::replace(&mut self.styles, styles);
        // What the user is looking at, to hold in place (scroll anchoring,
        // FR-LAYOUT-22).
        let anchor = before.root.as_ref().and_then(|r| {
            let now = |f: &BoxFragment| f.node.and_then(|n| self.styles.get(n)).map_or_else(|| Arc::clone(&f.style), Arc::clone);
            anchor::Anchor::choose(r, self.viewport_scroll.1, h, &now)
        });
        (self.timings.style, self.timings.layout) = timings;
        let (was, y) = (before.document_height, self.viewport_scroll.1);
        let moved = match (&anchor, self.layout.root.as_ref()) {
            (Some(a), Some(root)) => a.moved(root),
            _ => Err(if y <= 0.0 { "at the top" } else { "nothing in view to anchor to" }),
        };
        if let Ok(by) = moved {
            let to = (y + by).clamp(0.0, (self.layout.document_height - h).max(0.0));
            if (to - y).abs() >= 0.5 {
                self.set_viewport_scroll_inner(self.viewport_scroll.0, to);
                self.scroll_request = Some(to);
            }
        }
        // A document that got shorter takes the view with it (CSSOM View
        // §5: the position stays within the scrolling area).
        let max_y = (self.layout.document_height - h).max(0.0);
        if self.layout.root.is_some() && self.viewport_scroll.1 > max_y {
            self.set_viewport_scroll_inner(self.viewport_scroll.0, max_y);
            self.scroll_request = Some(max_y);
        }
        if (self.layout.document_height - was).abs() >= 200.0 || moved.is_ok_and(|by| by.abs() >= 0.5) {
            crate::frames::trace(|| {
                let tag = |n: NodeId| self.document.node(n).as_element().map_or("?", |e| e.local_name.as_str()).to_owned();
                format!(
                    "anchor: height {was:.0} -> {:.0}, y {y:.0} -> {:.0}; {}",
                    self.layout.document_height,
                    self.viewport_scroll.1,
                    match (&anchor, moved) {
                        (Some(a), Ok(by)) => format!("<{}> node {} at {:.0} moved {by:.0}", tag(a.describe().0), a.describe().0.index(), a.describe().1),
                        (Some(a), Err(why)) => format!("not adjusted: {why} (<{}> node {} at {:.0})", tag(a.describe().0), a.describe().0.index(), a.describe().1),
                        (None, Ok(_)) => String::new(),
                        (None, Err(why)) => format!("not adjusted: {why}"),
                    }
                )
            });
        }
        let base = doc_base(&self.document, self.url.as_ref());
        self.images.sync_svgs(&self.document, &self.styles, self.layout.root.as_ref(), base.as_ref(), !script::interactive_loads(), Some(self.web_fonts.as_ref()));
        self.images.request_css(self.layout.root.as_ref(), self.url.as_ref(), !script::interactive_loads());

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
        // Animations follow the new styles, and draw where they are now.
        let now = Instant::now();
        self.animations.sync(&self.document, &self.styles, self.layout.root.as_ref(), &self.stylesheets, &MediaEnvironment { width: w, height: h, print: self.printing }, now);
        self.animations.transition(&old_styles, &self.styles, before.root.as_ref(), self.layout.root.as_ref(), now);
        self.animations.apply(self.layout.root.as_mut(), &self.styles, now);
        self.repaint();
        // `CHROMINOS_LAYOUT_LOG=1`: slow renders, by step (TESTING.md).
        let took = started.elapsed();
        if took.as_millis() >= 8 && render_log() {
            let t = &self.timings;
            eprintln!(
                "[render] {} ms: style {} ms, layout {} ms, paint {} ms, other {} ms; {} nodes",
                took.as_millis(),
                t.style.as_millis(),
                t.layout.as_millis(),
                t.paint.as_millis(),
                took.saturating_sub(t.style + t.layout + t.paint).as_millis(),
                self.document.len()
            );
        }
    }

    /// Advances the CSS animations to now, if a frame of theirs is due.
    /// Returns whether the page painted differently.
    pub(crate) fn tick_animations(&mut self) -> bool {
        let now = Instant::now();
        if !self.animations.next_wake(now).is_some_and(|t| t <= now) {
            return false;
        }
        let changed = self.animations.apply(self.layout.root.as_mut(), &self.styles, now);
        if self.take_animated_visibility() {
            self.update_rendering();
            return true;
        }
        if changed {
            self.repaint();
        }
        changed
    }

    /// When the CSS animations next change what is drawn.
    pub(crate) fn animation_wake(&self) -> Option<Instant> {
        self.animations.next_wake(Instant::now())
    }

    /// Rebuilds the display list (after a scroll offset change).
    /// Draws again the inline SVGs whose `<image>` files arrived; `true`
    /// if any did (and the page was repainted).
    pub(crate) fn take_svg_images(&mut self) -> bool {
        if !self.images.take_svg_images() {
            return false;
        }
        let base = doc_base(&self.document, self.url.as_ref());
        self.images.sync_svgs(&self.document, &self.styles, self.layout.root.as_ref(), base.as_ref(), false, Some(self.web_fonts.as_ref()));
        self.repaint();
        true
    }

    fn repaint(&mut self) {
        let t = Instant::now();
        self.images.sync_canvases(&self.document);
        let mut marks = self.find_marks();
        self.selection_marks(&mut marks);
        self.display_list = Arc::new(chrominos_paint::paint_document(&self.layout, self.document.body(), &self.images.bitmaps, &self.images.css, &self.scroll_offsets, &marks));
        if self.paint_caret() {
            // The focused field's text scrolled to show the caret.
            self.display_list =
                Arc::new(chrominos_paint::paint_document(&self.layout, self.document.body(), &self.images.bitmaps, &self.images.css, &self.scroll_offsets, &marks));
            self.paint_caret();
        }
        self.paint_devtools_highlight();
        self.timings.paint = t.elapsed();
        if self.timings.paint.as_millis() >= 8 && render_log() {
            eprintln!("[repaint] {} ms; {} display items", self.timings.paint.as_millis(), self.display_list.items.len());
        }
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
                self.wake_for_viewport();
                return true;
            }
        }
        false
    }

    /// Where a wheel turn may scroll an element rather than the viewport
    /// (Chrome's non-fast scrollable regions): the scrollports of the
    /// containers the user can scroll, as they are drawn. Elsewhere the
    /// browser scrolls the viewport without asking the page. A container
    /// inside a transform or a sticky box may be drawn anywhere: its
    /// region is everything.
    #[must_use]
    pub fn scroll_regions(&self) -> Vec<ScrollRegion> {
        let mut out = Vec::new();
        if let Some(root) = &self.layout.root {
            scroll_regions_in(root, (0.0, 0.0), false, false, &self.scroll_offsets, &mut out);
        }
        out
    }

    /// The scroll offset of an element's scroll container.
    #[must_use]
    pub fn scroll_offset(&self, node: NodeId) -> (f32, f32) {
        self.scroll_offsets.get(&node).copied().unwrap_or((0.0, 0.0))
    }

    /// Scrolls the viewport to document position `(x, y)`, within the
    /// document (`window.scrollTo()`, the root element's `scrollTop`;
    /// CSSOM View §12). The viewport is the embedder's: the page moves its
    /// own offset at once (what scripts and screenshots see) and asks the
    /// embedder to follow ([`Page::take_scroll_request`]). The embedder
    /// scrolls vertically only: `x` stays 0. Returns whether it moved.
    pub fn scroll_viewport_to(&mut self, x: f32, y: f32) -> bool {
        let _ = x;
        #[allow(clippy::cast_precision_loss)]
        let vh = self.viewport.height as f32;
        let to = y.clamp(0.0, (self.layout.document_height - vh).max(0.0));
        if (self.viewport_scroll.0, self.viewport_scroll.1) == (0.0, to) {
            return false;
        }
        crate::frames::trace(|| format!("script scrolls the viewport {:.0} -> {to:.0}", self.viewport_scroll.1));
        self.set_viewport_scroll_inner(0.0, to);
        self.scroll_request = Some(to);
        self.repaint();
        true
    }

    /// Sets an element's scroll offset (clamped to its scroll range, as
    /// `Element.scrollTo` does); the root element's scrolls the viewport
    /// ([`Page::scroll_viewport_to`]). Returns `false` if it is not a
    /// scroll container.
    pub fn set_scroll_offset(&mut self, node: NodeId, x: f32, y: f32) -> bool {
        if self.document.document_element() == Some(node) {
            return self.scroll_viewport_to(x, y); // the scrolling element's are the viewport's
        }
        let Some(f) = self.layout.root.as_ref().and_then(|r| find_fragment(r, node)).filter(|f| f.style.is_scroll_container()) else {
            return false;
        };
        let (mx, my) = scroll_range(f);
        self.scroll_offsets.insert(node, (x.clamp(0.0, mx), y.clamp(0.0, my)));
        self.repaint();
        self.wake_for_viewport();
        true
    }

    /// The viewport or a scroll position changed: the scripts' next task
    /// runs now, for its `resize` and `scroll` events (HTML §8.1.7.3).
    fn wake_for_viewport(&mut self) {
        if self.script.is_some() {
            let now = std::time::Instant::now();
            self.script_wake = Some(self.script_wake.map_or(now, |t| t.min(now)));
        }
    }

    /// Whether the user can scroll the viewport: the overflow propagated
    /// to it (CSS Overflow 3 §3.3) is not `hidden` or `clip`. `auto` and
    /// `scroll` scroll as `visible` does (Baidu sets `html { overflow-y:
    /// auto }` with `body { overflow: hidden }`).
    #[must_use]
    pub fn viewport_scrolls(&self) -> bool {
        !matches!(self.layout.viewport_overflow_y, chrominos_style::Overflow::Hidden | chrominos_style::Overflow::Clip)
    }

    /// The document laid out for print (ADR-0049): `@media print` rules
    /// apply and `screen` ones do not, at `width` CSS px (a page's
    /// printable width) and `height` (its printable height, for viewport
    /// units). The page is laid out for the screen again afterwards.
    pub fn print_layout(&mut self, width: u32, height: u32) -> PrintLayout {
        let screen = self.viewport;
        let reset = |p: &mut Self| {
            p.style_cache = chrominos_style::StyleCache::default();
            p.layout_cache = chrominos_layout::LayoutCache::default();
        };
        self.printing = true;
        reset(self);
        self.viewport = Viewport::new(width.max(1), height.max(1));
        // Without "Background graphics", as Chrome prints by default.
        chrominos_paint::set_print_economy(true);
        self.update_rendering();
        chrominos_paint::set_print_economy(false);
        let mut spans = PrintSpans::default();
        if let Some(root) = &self.layout.root {
            spans.block(root);
        }
        let PrintSpans { unbreakable, starts, paragraphs } = spans;
        let printed = PrintLayout { list: Arc::clone(&self.display_list), width: self.viewport.width, height: self.layout.document_height, unbreakable, starts, paragraphs, title: self.title(), url: self.url.clone() };
        self.printing = false;
        reset(self);
        self.viewport = screen;
        self.update_rendering();
        printed
    }

    /// Changes the viewport and re-renders if it differs.
    pub fn set_viewport(&mut self, viewport: Viewport) {
        if viewport != self.viewport {
            self.viewport = viewport;
            self.update_rendering();
            self.wake_for_viewport();
        }
    }

    /// The document position (y) the embedder should scroll its viewport
    /// to, if a navigation to a fragment asked for one since the last
    /// call.
    pub fn take_scroll_request(&mut self) -> Option<f32> {
        self.scroll_request.take()
    }

    /// Navigates to `url` if it is this document with a fragment (HTML
    /// §7.4.2.3.3): the URL changes, scripts get `hashchange`, the target
    /// is to be scrolled into view ([`Page::take_scroll_request`]) and no
    /// document is loaded. Returns `false` for any other URL.
    pub fn navigate_fragment(&mut self, url: &Url) -> bool {
        let same = |a: &Url, b: &Url| {
            let (mut a, mut b) = (a.clone(), b.clone());
            a.set_fragment(None);
            b.set_fragment(None);
            a == b
        };
        if url.fragment().is_none() || !self.url.as_ref().is_some_and(|u| same(u, url)) {
            return false;
        }
        if self.script.is_some() {
            // The scripts' document URL and history change with it.
            self.script_input(chrominos_js::UserInput::Fragment { url: url.to_string() });
        } else {
            self.url = Some(url.clone());
            self.scroll_to_fragment();
        }
        true
    }

    /// Asks the embedder to scroll to the target of the URL's fragment
    /// (HTML §7.4.6.4): the element with that id, else the `<a>` with that
    /// name; the top of the document for none or `top`. Content hidden
    /// with `hidden=until-found` around the target is revealed first.
    pub fn scroll_to_fragment(&mut self) {
        let Some(fragment) = self.url.as_ref().and_then(Url::fragment).map(str::to_owned) else { return };
        let decoded = percent_decode(&fragment);
        let doc = &self.document;
        let find = |want: &str| {
            let els = || doc.descendants(doc.root()).filter_map(|n| doc.node(n).as_element().map(|e| (n, e)));
            els()
                .find(|(_, e)| e.attr("id") == Some(want))
                .or_else(|| els().find(|(_, e)| e.local_name == "a" && e.attr("name") == Some(want)))
                .map(|(n, _)| n)
        };
        let target = if fragment.is_empty() { None } else { find(&fragment).or_else(|| find(&decoded)) };
        let named = target;
        self.interact(|i| i.target = named);
        let Some(target) = target else {
            if fragment.is_empty() || fragment.eq_ignore_ascii_case("top") {
                self.scroll_request = Some(0.0);
            }
            return;
        };
        // Reveal `hidden=until-found` ancestors (HTML §6.1).
        let mut hidden = Vec::new();
        let mut at = Some(target);
        while let Some(n) = at {
            if self.document.node(n).as_element().is_some_and(|e| e.attr("hidden").is_some_and(|v| v.eq_ignore_ascii_case("until-found"))) {
                hidden.push(n);
            }
            at = self.document.node(n).parent();
        }
        if !hidden.is_empty() {
            for n in hidden {
                self.set_attr(n, "hidden", None);
            }
            self.update_rendering();
        }
        // The target's box, or the nearest ancestor's that has one.
        fn top(f: &chrominos_layout::BoxFragment, node: NodeId) -> Option<f32> {
            if f.node == Some(node) {
                return Some(f.border_box.y);
            }
            f.children.iter().find_map(|c| match c {
                chrominos_layout::Fragment::Box(b) => top(b, node),
                _ => None,
            })
        }
        let mut at = Some(target);
        while let Some(n) = at {
            if let Some(y) = self.layout.root.as_ref().and_then(|r| top(r, n)) {
                self.scroll_request = Some(y.max(0.0));
                return;
            }
            at = self.document.node(n).parent();
        }
    }

    /// The viewport's scroll offset (CSS px).
    #[must_use]
    pub fn viewport_scroll(&self) -> (f32, f32) {
        self.viewport_scroll
    }

    /// Tells the page where the embedder scrolled its viewport to
    /// (`window.scrollX`/`scrollY`, and what scripts measure against).
    pub fn set_viewport_scroll(&mut self, x: f32, y: f32) {
        self.set_viewport_scroll_inner(x, y);
    }

    /// The embedder's wheel moved the viewport from `before` to `to`. A
    /// page that moved itself meanwhile (scroll anchoring) is not where
    /// the embedder thinks: the turn is applied to where the page is, and
    /// the embedder is told the result. Sending it to `to` showed what lay
    /// thousands of pixels on for a moment whenever a wheel turn crossed
    /// an anchoring adjustment.
    pub fn wheel_viewport_scroll(&mut self, before: f32, to: f32) {
        let at = self.viewport_scroll.1;
        if (at - before).abs() < 0.5 {
            self.set_viewport_scroll(0.0, to);
            return;
        }
        #[allow(clippy::cast_precision_loss)]
        let h = self.viewport.height as f32;
        let y = (at + to - before).clamp(0.0, (self.layout.document_height - h).max(0.0));
        crate::frames::trace(|| format!("a wheel turn {before:.0} -> {to:.0} meets a page at {at:.0}: now {y:.0}"));
        self.set_viewport_scroll_inner(0.0, y);
        self.scroll_request = Some(y);
    }

    fn set_viewport_scroll_inner(&mut self, x: f32, y: f32) {
        if self.viewport_scroll != (x, y) {
            self.viewport_scroll = (x, y);
            self.wake_for_viewport();
        }
    }

    /// Hands the page's current layout inputs to its scripts' layout,
    /// before a script task (FR-JS-5).
    pub(crate) fn share_layout_inputs(&self) {
        if let Some(shared) = &self.script_layout {
            #[allow(clippy::cast_precision_loss)]
            let anchor = self.layout.root.as_ref().and_then(|r| anchor::Anchor::choose(r, self.viewport_scroll.1, self.viewport.height as f32, &|f| Arc::clone(&f.style)));
            shared.update(|i| i.set(self.viewport, self.viewport_scroll, &self.scroll_offsets, &self.images.sizes, &self.web_fonts, anchor, &self.animated_visibility));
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

    /// The painted display list, shared: the same `Arc` until the page
    /// paints again.
    #[must_use]
    pub fn shared_display_list(&self) -> Arc<DisplayList> {
        Arc::clone(&self.display_list)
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
            // Strip and collapse ASCII whitespace (HTML §3.1.3): U+00A0 stays.
            .map(|t| self.document.text_content(t).split(|c: char| c.is_ascii_whitespace()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "))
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
    /// Frames are drawn where their `<iframe>` paints (a display-list
    /// embed), so boxes stacked above a frame cover it.
    pub fn paint_into(&self, canvas: &mut Canvas, origin_x: f32, origin_y: f32, scroll_y: f32) {
        self.painter().paint_into(canvas, origin_x, origin_y, scroll_y);
    }

    /// What painting the page needs, which threads can share: the window
    /// rasterises parts of a frame on several at once.
    #[must_use]
    pub fn painter(&self) -> Painter<'_> {
        Painter {
            list: &self.display_list,
            media: &self.media,
            posters: &self.images.posters,
            frames: self
                .frames
                .iter()
                .filter_map(|(n, f)| match &f.state {
                    frames::FrameState::Ready(page) => Some((n.index(), page.painter())),
                    _ => None,
                })
                .collect(),
        }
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

    /// The page's icon for its tab (HTML §4.6.7.8): among `<link
    /// rel=icon>` elements, a scalable one (`sizes=any`, SVG), then the
    /// one whose size is nearest 32 px (16 px at 2×), then the first;
    /// with none, `/favicon.ico` on the page's HTTP(S) origin, as browsers
    /// do.
    #[must_use]
    pub fn favicon_url(&self) -> Option<Url> {
        let doc = &self.document;
        let base = doc_base(&self.document, self.url.as_ref());
        let base = base.as_ref();
        let mut best: Option<(u32, Url)> = None;
        for n in doc.descendants(doc.root()) {
            let Some(el) = doc.node(n).as_element().filter(|e| e.local_name == "link") else { continue };
            if !el.attr("rel").is_some_and(|r| r.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case("icon"))) {
                continue;
            }
            let Some(url) = el.attr("href").filter(|h| !h.trim().is_empty()).and_then(|h| resolve(base, h)) else { continue };
            let sizes = el.attr("sizes").unwrap_or_default().to_ascii_lowercase();
            let svg = el.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("image/svg+xml")) || url.path().ends_with(".svg");
            // Lower is better.
            let score = if sizes.split_ascii_whitespace().any(|s| s == "any") || svg {
                0
            } else {
                sizes
                    .split_ascii_whitespace()
                    .filter_map(|s| s.split_once('x').and_then(|(w, _)| w.parse::<u32>().ok()))
                    .map(|w| 1 + w.abs_diff(32))
                    .min()
                    .unwrap_or(500)
            };
            if best.as_ref().is_none_or(|(b, _)| score < *b) {
                best = Some((score, url));
            }
        }
        if let Some((_, url)) = best {
            return Some(url);
        }
        let page = self.url.as_ref().filter(|u| matches!(u.scheme(), "http" | "https"))?;
        page.join("/favicon.ico").ok()
    }

    /// The page's declarative refresh, from the first valid
    /// `<meta http-equiv=refresh>` (HTML §4.2.5.3): the delay in seconds
    /// and the URL to load (the page itself if none is given).
    /// A navigation the page's scripts asked for during the load comes
    /// first, with no delay.
    #[must_use]
    pub fn meta_refresh(&self) -> Option<(f32, Url)> {
        // A navigation scripts asked for during the load acts like an
        // immediate refresh: it replaces the history entry (HTML §7.4.2.2,
        // the document was not completely loaded).
        if let Some(u) = &self.load_navigation {
            return Some((0.0, u.clone()));
        }
        let doc = &self.document;
        doc.descendants(doc.root()).find_map(|n| {
            let el = doc.node(n).as_element().filter(|e| e.local_name == "meta")?;
            if !el.attr("http-equiv")?.trim().eq_ignore_ascii_case("refresh") {
                return None;
            }
            let (delay, url) = parse_refresh(el.attr("content")?)?;
            let url = match url {
                Some(u) => resolve(doc_base(&self.document, self.url.as_ref()).as_ref(), &u)?,
                None => self.url.clone()?,
            };
            Some((delay, url))
        })
    }

    /// The viewport's size in CSS px, for hit testing sticky boxes.
    #[allow(clippy::cast_precision_loss)]
    pub(crate) fn view_size(&self) -> (f32, f32) {
        (self.viewport.width as f32, self.viewport.height as f32)
    }

    /// The `href` of the link at document position `(x, y)`, resolved
    /// against the document URL.
    #[must_use]
    pub fn link_at(&self, x: f32, y: f32) -> Option<Url> {
        self.link_target_at(x, y).map(|(u, ..)| u)
    }

    /// The link at `(x, y)` and, when it is to be downloaded (a `download`
    /// attribute on a link to the document's own origin, a `data:` or a
    /// `blob:` URL, as Chrome allows; HTML §4.6.5), the name the attribute
    /// gives it (`None` when empty), and its target (`target`, else
    /// `<base target>`).
    pub(crate) fn link_target_at(&self, x: f32, y: f32) -> Option<(Url, Option<Option<String>>, Option<String>)> {
        let root = self.layout.root.as_ref()?;
        let mut node: Option<NodeId> = hit_test(root, x, y, self.viewport_scroll, self.view_size(), &self.scroll_offsets);
        while let Some(n) = node {
            if let Some(el) = self.document.node(n).as_element()
                && el.local_name == "a"
                && let Some(href) = el.attr("href")
            {
                let url = resolve(doc_base(&self.document, self.url.as_ref()).as_ref(), href)?;
                let download = el.attr("download").filter(|_| download_allowed(self.url.as_ref(), &url)).map(|n| Some(n.trim().to_owned()).filter(|n| !n.is_empty()));
                let target = el.attr("target").map(str::to_owned).or_else(|| self.base_target());
                return Some((url, download, target));
            }
            node = self.document.node(n).parent();
        }
        None
    }
}

/// Whether a link's `download` attribute is honoured: Chrome ignores it on
/// a link to another origin (it navigates, and the response decides).
pub(crate) fn download_allowed(from: Option<&Url>, to: &Url) -> bool {
    matches!(to.scheme(), "data" | "blob") || from.is_some_and(|f| f.origin() == to.origin() || (f.scheme() == "file" && to.scheme() == "file"))
}

impl Page {
}

/// Parses a `<meta http-equiv=refresh>` `content` value (HTML §4.2.5.3,
/// "shared declarative refresh steps"): `(delay in seconds, URL or None
/// for the page itself)`.
fn parse_refresh(content: &str) -> Option<(f32, Option<String>)> {
    let s = content.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let digits = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let rest = &s[digits..];
    // Fractional parts are allowed but ignored.
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    let delay: f32 = if digits == 0 {
        if rest.len() == s.len() || !s.starts_with('.') {
            return None;
        }
        0.0
    } else {
        s[..digits].parse().ok()?
    };
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let Some(rest) = rest.strip_prefix([';', ',']) else {
        return rest.is_empty().then_some((delay, None));
    };
    let mut url = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
    if url.len() >= 3 && url[..3].eq_ignore_ascii_case("url") {
        let after = url[3..].trim_start_matches(|c: char| c.is_ascii_whitespace());
        if let Some(after) = after.strip_prefix('=') {
            url = after.trim_start_matches(|c: char| c.is_ascii_whitespace());
        }
    }
    let url = match url.chars().next() {
        Some(q @ ('"' | '\'')) => url[1..].split(q).next().unwrap_or(""),
        _ => url,
    };
    let url = url.trim_end_matches(|c: char| c.is_ascii_whitespace());
    Some((delay, (!url.is_empty()).then(|| url.to_owned())))
}

pub(crate) fn find_fragment(f: &BoxFragment, node: NodeId) -> Option<&BoxFragment> {
    if f.node == Some(node) && !matches!(f.kind, chrominos_layout::BoxKind::InlineBox { .. }) {
        return Some(f);
    }
    f.children.iter().find_map(|c| match c {
        chrominos_layout::Fragment::Box(b) => find_fragment(b, node),
        _ => None,
    })
}

/// Where each node's box is in a fragment tree (what [`find_fragment`]
/// finds), for the many lookups a script makes against one layout: a
/// search of the tree per lookup made a page that measures its elements
/// one by one quadratic (NFR-PERF-17).
#[derive(Default)]
pub(crate) struct FragmentIndex(HashMap<NodeId, Box<[u32]>>);

impl FragmentIndex {
    pub(crate) fn new(root: &BoxFragment) -> Self {
        fn walk(f: &BoxFragment, path: &mut Vec<u32>, out: &mut HashMap<NodeId, Box<[u32]>>) {
            if let Some(n) = f.node
                && !matches!(f.kind, chrominos_layout::BoxKind::InlineBox { .. })
            {
                out.entry(n).or_insert_with(|| path.as_slice().into());
            }
            for (i, c) in f.children.iter().enumerate() {
                if let chrominos_layout::Fragment::Box(b) = c {
                    path.push(u32::try_from(i).unwrap_or(u32::MAX));
                    walk(b, path, out);
                    path.pop();
                }
            }
        }
        let mut out = HashMap::new();
        walk(root, &mut Vec::new(), &mut out);
        Self(out)
    }

    /// The fragment [`find_fragment`] gives for `node` in `root`, the tree
    /// this index was made of.
    pub(crate) fn get<'a>(&self, root: &'a BoxFragment, node: NodeId) -> Option<&'a BoxFragment> {
        let mut f = root;
        for &i in self.0.get(&node)?.iter() {
            match f.children.get(i as usize)? {
                chrominos_layout::Fragment::Box(b) => f = b,
                _ => return None,
            }
        }
        Some(f)
    }
}

/// Percent-decodes a URL fragment (invalid sequences are kept as they
/// are; invalid UTF-8 is replaced).
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            #[allow(clippy::cast_possible_truncation)]
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The padding box of a fragment (the scrollport of a scroll container).
/// Styles and lays out `doc`. With `@container` rules (CSS Conditional 5
/// §6) the query containers' sizes come from layout, so the document is
/// restyled with the sizes the last layout gave and laid out again, until
/// they settle (at most three passes). `sizes` holds the sizes the last
/// call ended with and is updated: starting from them, a page whose
/// containers did not change size takes one pass. `cache` holds the last
/// call's styles: elements nothing changed for keep theirs. Returns the styles, the
/// layout and the time spent in each.
pub(crate) fn style_and_layout(
    doc: &Document,
    ctx: &StyleContext<'_>,
    lctx: &LayoutContext<'_>,
    sizes: &mut HashMap<NodeId, (f32, f32)>,
    cache: &mut chrominos_style::StyleCache,
) -> (chrominos_style::StyleMap, chrominos_layout::LayoutResult, (std::time::Duration, std::time::Duration)) {
    let (mut style_time, mut layout_time) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
    let mut pass = 0;
    loop {
        let t = Instant::now();
        let pass_ctx = StyleContext {
            author_sheets: ctx.author_sheets,
            viewport: ctx.viewport,
            scripting: ctx.scripting,
            undisplayed: ctx.undisplayed,
            container_sizes: Some(sizes),
            animated_visibility: ctx.animated_visibility,
        };
        let styles = chrominos_style::compute_styles_cached(doc, &pass_ctx, cache);
        if style_check() {
            let full = chrominos_style::compute_styles(doc, &pass_ctx);
            match styles.first_difference(doc, &full) {
                Some(n) => eprintln!(
                    "[style-check] MISMATCH at node {} <{}>",
                    n.index(),
                    doc.node(n).as_element().map_or("?", |e| e.local_name.as_str())
                ),
                None => eprintln!("[style-check] ok: {} reused, {} computed", cache.reused, cache.computed),
            }
        }
        style_time += t.elapsed();
        let t = Instant::now();
        let layout = chrominos_layout::layout_document(doc, &styles, lctx);
        if layout_check() {
            let full = chrominos_layout::layout_document(
                doc,
                &styles,
                &LayoutContext {
                    fonts: lctx.fonts,
                    web_fonts: lctx.web_fonts,
                    viewport_width: lctx.viewport_width,
                    viewport_height: lctx.viewport_height,
                    images: lctx.images,
                    cache: None,
                },
            );
            let counts = lctx.cache.map_or((0, 0), chrominos_layout::LayoutCache::counts);
            match (&layout.root, &full.root) {
                (Some(a), Some(b)) => match fragment_difference(a, b) {
                    Some(d) => eprintln!("[layout-check] MISMATCH: {d}"),
                    None => eprintln!("[layout-check] ok: {} boxes reused, {} laid out to keep", counts.0, counts.1),
                },
                (None, None) => {}
                _ => eprintln!("[layout-check] MISMATCH: one layout has no root"),
            }
        }
        layout_time += t.elapsed();
        pass += 1;
        if !styles.container_queries() {
            return (styles, layout, (style_time, layout_time));
        }
        let mut next = HashMap::new();
        if let Some(root) = &layout.root {
            container_sizes(root, lctx.viewport_width, &mut next);
        }
        let settled = next == *sizes;
        *sizes = next;
        if settled || pass == 3 {
            return (styles, layout, (style_time, layout_time));
        }
    }
}

/// `CHROMINOS_LAYOUT_CHECK=1`: every layout that used the cache is checked
/// against one that did not, and the result logged (TESTING.md).
fn layout_check() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CHROMINOS_LAYOUT_CHECK").is_some())
}

/// Where two fragment trees first differ (positions to 0.01 px), if they
/// do.
pub(crate) fn fragment_difference(a: &BoxFragment, b: &BoxFragment) -> Option<String> {
    let near = |x: f32, y: f32| (x - y).abs() <= 0.01;
    let rect = |r: &chrominos_layout::Rect, q: &chrominos_layout::Rect| {
        near(r.x, q.x) && near(r.y, q.y) && near(r.width, q.width) && near(r.height, q.height)
    };
    let here = || format!("box of node {:?} at {:?} / {:?}", a.node.map(NodeId::index), a.border_box, b.border_box);
    if a.node != b.node
        || a.kind != b.kind
        || !rect(&a.border_box, &b.border_box)
        || a.children.len() != b.children.len()
        || *a.style != *b.style
    {
        return Some(format!("{} ({} / {} children)", here(), a.children.len(), b.children.len()));
    }
    for (x, y) in a.children.iter().zip(&b.children) {
        match (x, y) {
            (Fragment::Box(x), Fragment::Box(y)) => {
                if let Some(d) = fragment_difference(x, y) {
                    return Some(d);
                }
            }
            (Fragment::Text(x), Fragment::Text(y)) => {
                if x.text != y.text || !near(x.origin.0, y.origin.0) || !near(x.origin.1, y.origin.1) {
                    return Some(format!("text {:?} at {:?} / {:?} in {}", x.text, x.origin, y.origin, here()));
                }
            }
            (Fragment::Marker(x), Fragment::Marker(y)) => {
                if !rect(&x.rect, &y.rect) {
                    return Some(format!("marker in {}", here()));
                }
            }
            _ => return Some(format!("different kinds of children in {}", here())),
        }
    }
    None
}

/// `CHROMINOS_STYLE_CHECK=1`: every cached style pass is checked against
/// a full one and the result logged (TESTING.md).
fn style_check() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CHROMINOS_STYLE_CHECK").is_some())
}

/// The content-box sizes of the query containers in a fragment tree
/// (`cb_width` is the containing block's width, for percentage padding).
fn container_sizes(f: &BoxFragment, cb_width: f32, out: &mut HashMap<NodeId, (f32, f32)>) {
    let s = &f.style;
    let pb = padding_box(f);
    let pad = s.padding.map(|p| p.resolve(cb_width));
    let content = ((pb.width - pad[1] - pad[3]).max(0.0), (pb.height - pad[0] - pad[2]).max(0.0));
    if s.container_type != chrominos_css::properties::ContainerType::Normal
        && let Some(n) = f.node
    {
        out.entry(n).or_insert(content);
    }
    for c in &f.children {
        if let chrominos_layout::Fragment::Box(b) = c {
            container_sizes(b, content.0, out);
        }
    }
}

pub(crate) fn padding_box(f: &BoxFragment) -> chrominos_layout::Rect {
    let (s, b) = (&f.style, f.border_box);
    let w = |i: usize| s.border_width[i].round();
    chrominos_layout::Rect::new(b.x + w(3), b.y + w(0), (b.width - w(1) - w(3)).max(0.0), (b.height - w(0) - w(2)).max(0.0))
}

/// How far a scroll container's contents can scroll: the scrollable
/// overflow (descendants' boxes plus the end padding, CSS Overflow 3 §2.2)
/// beyond the scrollport.
pub(crate) fn scroll_range(f: &BoxFragment) -> (f32, f32) {
    let pb = padding_box(f);
    let (mut right, mut bottom) = (pb.right(), pb.bottom());
    for c in &f.children {
        let (r, b) = extent(c);
        right = right.max(r);
        bottom = bottom.max(b);
    }
    let px = |l: chrominos_style::LengthPercentage| l.resolve(0.0);
    let (end_x, end_y) = (px(f.style.padding[1]), if f.style.clamps { 0.0 } else { px(f.style.padding[2]) });
    let mx = if f.style.overflow_x.is_scrollable() { (right + end_x - pb.right()).max(0.0) } else { 0.0 };
    let my = if f.style.overflow_y.is_scrollable() { (bottom + end_y - pb.bottom()).max(0.0) } else { 0.0 };
    (mx, my)
}

/// Right/bottom edges of a fragment's contribution to scrollable overflow.
pub(crate) fn extent(c: &chrominos_layout::Fragment) -> (f32, f32) {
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

type Offsets = HashMap<NodeId, (f32, f32)>;

/// A scrollport the user can scroll ([`Page::scroll_regions`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollRegion {
    /// In document coordinates, or in the viewport's when `fixed`.
    pub rect: chrominos_gfx::RectF,
    /// Inside a fixed box: it does not move with the viewport's scroll.
    pub fixed: bool,
}

impl ScrollRegion {
    /// Whether the point (document coordinates, `scroll_y` the viewport's
    /// offset) is inside.
    #[must_use]
    pub fn contains(&self, x: f32, y: f32, scroll_y: f32) -> bool {
        let y = if self.fixed { y - scroll_y } else { y };
        let r = self.rect;
        x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
    }
}

fn scroll_regions_in(f: &BoxFragment, shift: (f32, f32), fixed: bool, anywhere: bool, offsets: &Offsets, out: &mut Vec<ScrollRegion>) {
    use chrominos_style::{Overflow, Position};
    let fixed = fixed || f.style.position == Position::Fixed;
    let anywhere = anywhere || !f.style.transform.is_empty() || f.style.position == Position::Sticky;
    let mut shift = shift;
    if f.style.is_scroll_container()
        && let Some(node) = f.node
    {
        let user = |o: Overflow| matches!(o, Overflow::Auto | Overflow::Scroll);
        let (mx, my) = scroll_range(f);
        if (user(f.style.overflow_x) && mx > 0.0) || (user(f.style.overflow_y) && my > 0.0) {
            let rect = if anywhere {
                chrominos_gfx::RectF::new(-1.0e9, -1.0e9, 2.0e9, 2.0e9)
            } else {
                let p = padding_box(f);
                chrominos_gfx::RectF::new(p.x - shift.0, p.y - shift.1, p.width, p.height)
            };
            out.push(ScrollRegion { rect, fixed: fixed && !anywhere });
        }
        let (sx, sy) = offsets.get(&node).copied().unwrap_or((0.0, 0.0));
        shift = (shift.0 + sx, shift.1 + sy);
    }
    for c in &f.children {
        if let chrominos_layout::Fragment::Box(b) = c {
            scroll_regions_in(b, shift, fixed, anywhere, offsets, out);
        }
    }
}

/// Hit testing that honours clipping, scroll offsets and stacking (CSS 2
/// Appendix E, as [`chrominos_paint`] paints): within each stacking
/// context the topmost of its layers (positioned boxes and nested
/// contexts, from anywhere below it, by `z-index` then tree order), then
/// its normal-flow content, then its negative layers. A flex item with
/// `z-index: 1` is therefore hit before an absolutely positioned
/// `z-index: auto` box drawn over it from a cousin branch (Google's
/// sign-in field under its outline).
///
/// `scroll` and `size` are the viewport's: sticky boxes are hit where
/// they are drawn, stuck to it (Facebook's left column, under which the
/// feed was hit).
pub(crate) fn hit_test(f: &BoxFragment, x: f32, y: f32, scroll: (f32, f32), size: (f32, f32), offsets: &Offsets) -> Option<NodeId> {
    // Fixed boxes are laid out in the viewport and stay there: the point
    // for them is the viewport's (a scrolled page's top bar was not hit,
    // the content under it was).
    let hit = Hit { fixed: (x - scroll.0, y - scroll.1), view: chrominos_gfx::RectF::new(scroll.0, scroll.1, size.0, size.1), offsets };
    hit_context(f, x, y, &hit)
}

/// What a hit test carries down: the point for fixed boxes, the viewport
/// in document coordinates (for sticky boxes) and scroll offsets.
struct Hit<'a> {
    fixed: (f32, f32),
    view: chrominos_gfx::RectF,
    offsets: &'a Offsets,
}

/// A step on the way from a stacking context's root to one of its layers:
/// a box that clips (and whether it clips absolutely positioned boxes,
/// a positioned box having been passed since), or a sticky box's offset.
#[derive(Clone, Copy)]
enum Step<'f> {
    Clip(&'f BoxFragment, bool),
    Sticky(f32, f32),
}

/// The point that `f`'s transform moves to `(x, y)`; `None` when the
/// transform flattens the box to nothing.
fn untransformed(f: &BoxFragment, x: f32, y: f32) -> Option<(f32, f32)> {
    let [a, b, c, d, e, g] = chrominos_paint::transform_matrix(f);
    let det = a * d - b * c;
    if det.abs() < 1e-9 {
        return None;
    }
    let (px, py) = (x - e, y - g);
    Some(((d * px - c * py) / det, (a * py - b * px) / det))
}

fn in_rect(r: chrominos_layout::Rect, x: f32, y: f32) -> bool {
    x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
}

/// Whether `clip` (CSS 2 §11.1.2) leaves the point visible.
fn inside_css_clip(f: &BoxFragment, x: f32, y: f32) -> bool {
    chrominos_paint::css_clip(f).is_none_or(|r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)
}

/// The point in `f`'s contents' coordinates (after its scroll offset), or
/// `None` when `f` clips its overflow and the point is outside its
/// padding box.
fn enter(f: &BoxFragment, x: f32, y: f32, offsets: &Offsets) -> Option<(f32, f32)> {
    if !f.style.clips_overflow() {
        return Some((x, y));
    }
    if !in_rect(padding_box(f), x, y) {
        return None;
    }
    let (sx, sy) = f.node.and_then(|n| offsets.get(&n)).copied().unwrap_or((0.0, 0.0));
    Some((x + sx, y + sy))
}

fn box_children(f: &BoxFragment) -> impl DoubleEndedIterator<Item = &BoxFragment> {
    f.children.iter().filter_map(|c| match c {
        chrominos_layout::Fragment::Box(b) => Some(b),
        _ => None,
    })
}

/// A layer of a stacking context and the point in its coordinates
/// (`None`: a clip above it hides the point).
struct HitLayer<'f> {
    b: &'f BoxFragment,
    at: Option<(f32, f32)>,
}

/// Hit tests the stacking context `f` at `(x, y)` (in `f`'s coordinates).
fn hit_context(f: &BoxFragment, x: f32, y: f32, hit: &Hit<'_>) -> Option<NodeId> {
    let offsets = hit.offsets;
    // A transformed box (always a stacking context) is hit where it is
    // drawn: the point goes back through its transform.
    let (x, y) = if f.style.has_transform() { untransformed(f, x, y)? } else { (x, y) };
    if !inside_css_clip(f, x, y) {
        return None;
    }
    let inner = enter(f, x, y, offsets);
    let mut layers = Vec::new();
    if let Some(base) = inner {
        collect_hit_layers(f, base, &[], hit, &mut layers);
    }
    // Stable: equal `z-index` keeps tree order; `auto` sorts as 0.
    layers.sort_by_key(|l| l.b.style.used_z_index().unwrap_or(0));
    let split = layers.partition_point(|l| l.b.style.used_z_index().unwrap_or(0) < 0);
    for l in layers[split..].iter().rev() {
        if let Some(n) = hit_layer(l, hit) {
            return Some(n);
        }
    }
    if let Some((ix, iy)) = inner
        && let Some(n) = hit_flow(f, ix, iy, offsets)
    {
        return Some(n);
    }
    for l in layers[..split].iter().rev() {
        if let Some(n) = hit_layer(l, hit) {
            return Some(n);
        }
    }
    (f.border_box.contains(x, y) && hit_testable(f)).then_some(f.node).flatten()
}

fn hit_layer(l: &HitLayer<'_>, hit: &Hit<'_>) -> Option<NodeId> {
    let (x, y) = l.at?;
    let offsets = hit.offsets;
    if l.b.style.creates_stacking_context() {
        return hit_context(l.b, x, y, hit);
    }
    // A positioned `z-index: auto` box: its own flow content (its layers
    // are among its context's).
    if !inside_css_clip(l.b, x, y) {
        return None;
    }
    if let Some((ix, iy)) = enter(l.b, x, y, offsets)
        && let Some(n) = hit_flow(l.b, ix, iy, offsets)
    {
        return Some(n);
    }
    (l.b.border_box.contains(x, y) && hit_testable(l.b)).then_some(l.b.node).flatten()
}

/// The normal-flow content of `f` (not its layers), topmost first: floats
/// over in-flow boxes, later over earlier.
fn hit_flow(f: &BoxFragment, x: f32, y: f32, offsets: &Offsets) -> Option<NodeId> {
    let mut kids: Vec<&BoxFragment> = box_children(f).filter(|b| !chrominos_paint::is_layer(b)).collect();
    kids.sort_by_key(|b| b.style.is_floating()); // stable: tree order within each
    for b in kids.into_iter().rev() {
        if !inside_css_clip(b, x, y) {
            continue;
        }
        if let Some((ix, iy)) = enter(b, x, y, offsets)
            && let Some(n) = hit_flow(b, ix, iy, offsets)
        {
            return Some(n);
        }
        if b.border_box.contains(x, y) && hit_testable(b) {
            return b.node;
        }
    }
    None
}

/// The layers of the stacking context below `f`, in tree order, as
/// `chrominos_paint` collects them. `chain` holds the clipping boxes passed
/// since the context root, each with whether it also clips absolutely
/// positioned descendants (a positioned box was passed since); `base` is
/// the point in the root's contents.
fn collect_hit_layers<'f>(f: &'f BoxFragment, base: (f32, f32), chain: &[Step<'f>], hit: &Hit<'_>, out: &mut Vec<HitLayer<'f>>) {
    use chrominos_style::Position;
    let offsets = hit.offsets;
    for b in box_children(f) {
        // A fixed box escapes the scrolling and clips around it: what it
        // holds is found from the viewport's point.
        let (base, mut inner) = if b.style.position == Position::Fixed { (hit.fixed, Vec::new()) } else { (base, chain.to_vec()) };
        // A sticky box is drawn moved, and so is what it holds.
        let stuck = (b.style.position == Position::Sticky).then(|| {
            let scroller = chain.iter().rev().find_map(|s| match s {
                Step::Clip(c, _) if c.style.is_scroll_container() => Some(*c),
                _ => None,
            });
            let scroller = scroller.map(|sc| (sc, sc.node.and_then(|n| offsets.get(&n)).copied().unwrap_or((0.0, 0.0))));
            chrominos_paint::sticky_offset(b, f, scroller, hit.view)
        });
        if chrominos_paint::is_layer(b) {
            let at = match b.style.position {
                Position::Fixed => Some(hit.fixed),
                pos => {
                    // Through each clip that applies, in order; an absolute
                    // box escapes clips its containing block is outside of.
                    let abs = pos == Position::Absolute;
                    let p = chain.iter().try_fold(base, |p, s| match *s {
                        Step::Clip(c, all) if !abs || all => {
                            if inside_css_clip(c, p.0, p.1) {
                                enter(c, p.0, p.1, offsets)
                            } else {
                                None
                            }
                        }
                        Step::Clip(..) => Some(p),
                        Step::Sticky(dx, dy) => Some((p.0 - dx, p.1 - dy)),
                    });
                    p.map(|p| stuck.map_or(p, |(dx, dy)| (p.0 - dx, p.1 - dy)))
                }
            };
            out.push(HitLayer { b, at });
            if b.style.creates_stacking_context() {
                continue;
            }
            if b.style.is_positioned() {
                for s in &mut inner {
                    if let Step::Clip(_, all) = s {
                        *all = true;
                    }
                }
            }
        }
        if let Some((dx, dy)) = stuck {
            inner.push(Step::Sticky(dx, dy));
        }
        if b.style.clips_overflow() || chrominos_paint::css_clip(b).is_some() {
            inner.push(Step::Clip(b, chrominos_paint::is_layer(b)));
        }
        collect_hit_layers(b, base, &inner, hit, out);
    }
}

/// Whether a box itself can be the target of a pointer event: not
/// `pointer-events: none` (CSS UI 4 §6.2), and visible (CSS 2 §11.2:
/// hidden boxes are not hit, though their visible descendants are).
fn hit_testable(f: &BoxFragment) -> bool {
    use chrominos_css::properties::{PointerEvents, Visibility};
    f.style.pointer_events == PointerEvents::Auto && f.style.visibility == Visibility::Visible
}

/// Where a child box paints among its siblings (CSS 2 Appendix E, within
/// one parent): negative `z-index`, in-flow, floats, positioned with
/// `z-index: auto`/`0` in tree order, then positive `z-index` ascending.
pub(crate) fn paint_layer(b: &BoxFragment) -> (i8, i32) {
    let st = &b.style;
    if st.is_positioned() || st.used_z_index().is_some() {
        match st.used_z_index() {
            Some(z) if z < 0 => (0, z),
            Some(z) if z > 0 => (4, z),
            _ => (3, 0),
        }
    } else if st.is_floating() {
        (2, 0)
    } else {
        (1, 0)
    }
}

/// The document base URL (HTML §2.4.3): the first `<base href>`, resolved
/// against the document's URL `url`, or `url` itself without a usable one.
pub(crate) fn doc_base(doc: &Document, url: Option<&Url>) -> Option<Url> {
    let from_base = doc.base_href().and_then(|href| resolve(url, href.trim())).filter(|u| !matches!(u.scheme(), "data" | "javascript"));
    from_base.or_else(|| url.cloned())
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

/// Linked stylesheets (with their imports) already parsed during this
/// load, by URL.
type SheetMemo = std::sync::Mutex<HashMap<Url, Vec<std::sync::Arc<Stylesheet>>>>;

/// Where a stylesheet came from, for [`Page::sheet_memo`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SheetKey {
    Linked(Url),
    Inline(u64),
}

impl Page {
    /// Gathers the author stylesheets again after scripts changed the
    /// document, without blocking: `<style>` text is parsed once per
    /// distinct text; a linked sheet is used if it was parsed before or
    /// has arrived in the HTTP cache, and is otherwise skipped until its
    /// `load` event marks the document changed again (FR-JS-3).
    fn refresh_stylesheets(&mut self) {
        self.stylesheets = gather_stylesheets(&self.document, self.url.as_ref(), &mut self.sheet_memo);
        self.reload_fonts_if_needed();
    }

    /// Starts loading the web fonts again when the stylesheets' `@font-face`
    /// rules changed since `web_fonts` was loaded (as Chrome loads a face
    /// a stylesheet added once text needs it): off this thread, the fonts
    /// fetched before coming from their cache. [`Page::take_new_fonts`]
    /// puts them in.
    fn reload_fonts_if_needed(&mut self) {
        #[allow(clippy::cast_precision_loss)]
        let env = MediaEnvironment { width: self.viewport.width as f32, height: self.viewport.height as f32, print: self.printing };
        let key = fonts::faces_key(&self.stylesheets, &env);
        if key == self.fonts_for || self.font_load.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        frames::trace(|| format!("web fonts: the stylesheets' @font-face rules changed ({} sheets): loading them again", self.stylesheets.len()));
        let (tx, rx) = std::sync::mpsc::channel();
        let (sheets, doc) = (self.stylesheets.clone(), self.document.clone());
        std::thread::spawn(move || {
            let _ = tx.send(fonts::load_web_fonts(&sheets, &env, &doc));
        });
        self.font_load = Some((key, rx));
    }

    /// Puts in the web fonts [`Page::reload_fonts_if_needed`] loaded, if they
    /// have arrived. Returns whether the page changed.
    pub(crate) fn take_new_fonts(&mut self) -> bool {
        let Some((key, rx)) = &self.font_load else { return false };
        match rx.try_recv() {
            Ok(fonts) => {
                frames::trace(|| format!("web fonts: loaded again, {} put in", if fonts.is_empty() { "none" } else { "some" }));
                self.fonts_for = *key;
                self.font_load = None;
                self.web_fonts = Arc::new(fonts);
                self.fonts_reloaded = true;
                self.update_rendering();
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.font_load = None;
                false
            }
        }
    }
}

/// The author stylesheets of `doc` in document order, parsing each
/// `<style>` text and linked sheet once (`memo`). A linked sheet not
/// parsed before is taken from the HTTP cache, or skipped until it has
/// arrived.
pub(crate) fn gather_stylesheets(
    doc: &Document,
    base: Option<&Url>,
    memo: &mut HashMap<SheetKey, Vec<std::sync::Arc<Stylesheet>>>,
) -> Vec<std::sync::Arc<Stylesheet>> {
    let base = doc_base(doc, base);
    let base = base.as_ref();
    use std::hash::{Hash, Hasher};
    let mut sheets = Vec::new();
    let mut inline_used = std::collections::HashSet::new();
    for n in doc.descendants(doc.root()) {
        let Some(el) = doc.node(n).as_element() else { continue };
        let key = match el.local_name.as_str() {
            "style" => {
                let text = doc.text_content(n);
                let mut h = std::collections::hash_map::DefaultHasher::new();
                text.hash(&mut h);
                let key = SheetKey::Inline(h.finish());
                if !memo.contains_key(&key) {
                    let mut parsed = Vec::new();
                    push_with_imports(&mut parsed, Stylesheet::parse(&text), base, 0);
                    memo.insert(key.clone(), parsed);
                }
                inline_used.insert(key.clone());
                key
            }
            "link" if el.attr("rel").is_some_and(|r| r.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case("stylesheet"))) => {
                let Some(url) = el.attr("href").and_then(|h| resolve(base, h)) else { continue };
                let key = SheetKey::Linked(url.clone());
                if !memo.contains_key(&key) {
                    let Some(res) = chrominos_net::cached(&url) else { continue };
                    memo.insert(key.clone(), parse_linked_sheet(&res));
                }
                key
            }
            _ => continue,
        };
        sheets.extend(memo[&key].iter().cloned());
    }
    // A `<style>` text no longer in the document is parsed again if it
    // comes back: a page that rewrites its styles kept every version.
    memo.retain(|k, _| matches!(k, SheetKey::Linked(_)) || inline_used.contains(k));
    sheets
}

/// A fetched stylesheet with its imports.
pub(crate) fn parse_linked_sheet(res: &chrominos_net::Resource) -> Vec<std::sync::Arc<Stylesheet>> {
    let mut parsed = Vec::new();
    push_with_imports(&mut parsed, Stylesheet::parse(&res.text()), Some(&res.url), 0);
    parsed
}

/// The `<link rel=stylesheet>` URLs of `doc`, in document order.
pub(crate) fn linked_sheet_urls(doc: &Document, base: Option<&Url>) -> Vec<Url> {
    let base = doc_base(doc, base);
    let base = base.as_ref();
    doc.descendants(doc.root())
        .filter_map(|n| {
            let el = doc.node(n).as_element()?;
            let sheet = el.local_name == "link"
                && el.attr("rel").is_some_and(|r| r.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case("stylesheet")));
            sheet.then(|| el.attr("href").and_then(|h| resolve(base, h))).flatten()
        })
        .collect()
}

/// Gathers author stylesheets in document order: `<style>` elements and
/// `<link rel=stylesheet>`, expanding `@import`s. Linked sheets are fetched
/// concurrently (as Blink's preload scanner starts them all at once) and
/// then applied in document order.
fn collect_stylesheets(doc: &Document, base: Option<&Url>, memo: &SheetMemo) -> Vec<std::sync::Arc<Stylesheet>> {
    let base = doc_base(doc, base);
    let base = base.as_ref();
    enum Source {
        Inline(String),
        Linked(Url),
    }
    let sources: Vec<Source> = doc
        .descendants(doc.root())
        .filter_map(|n| {
            let el = doc.node(n).as_element()?;
            match el.local_name.as_str() {
                "style" => Some(Source::Inline(doc.text_content(n))),
                "link" if el.attr("rel").is_some_and(|r| r.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case("stylesheet"))) => {
                    el.attr("href").and_then(|h| resolve(base, h)).map(Source::Linked)
                }
                _ => None,
            }
        })
        .collect();
    let loaded: Vec<Vec<std::sync::Arc<Stylesheet>>> = std::thread::scope(|scope| {
        let handles: Vec<_> = sources
            .iter()
            .map(|src| {
                scope.spawn(move || {
                    let mut sheets = Vec::new();
                    match src {
                        Source::Inline(text) => push_with_imports(&mut sheets, Stylesheet::parse(text), base, 0),
                        Source::Linked(url) => {
                            if let Some(done) = memo.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(url) {
                                return done.clone();
                            }
                            if let Ok(res) = chrominos_net::fetch(url) {
                                push_with_imports(&mut sheets, Stylesheet::parse(&res.text()), Some(&res.url), 0);
                                memo.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(url.clone(), sheets.clone());
                            }
                        }
                    }
                    sheets
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    });
    loaded.into_iter().flatten().collect()
}

/// What a page loaded besides its document.
struct Subresources {
    stylesheets: Vec<std::sync::Arc<Stylesheet>>,
    web_fonts: WebFonts,
    images: Images,
    /// Parsing and script time.
    parse: Duration,
}

/// A page's painting, without the rest of the page: its display list and
/// what its embedded content (videos, frames) paints from. Unlike a
/// [`Page`], it can be shared between threads.
pub struct Painter<'a> {
    list: &'a Arc<DisplayList>,
    media: &'a chrominos_media::Media,
    posters: &'a HashMap<NodeId, Arc<Bitmap>>,
    frames: Vec<(usize, Painter<'a>)>,
}

impl Painter<'_> {
    /// Draws the page at `(origin_x, origin_y)`, scrolled by `scroll_y`
    /// (CSS px): [`Page::paint_into`].
    pub fn paint_into(&self, canvas: &mut Canvas, origin_x: f32, origin_y: f32, scroll_y: f32) {
        canvas.draw_scrolled_with(self.list, FontContext::global(), origin_x, origin_y, scroll_y, &mut |c, id, area| {
            self.paint_embed(c, id, area)
        });
    }

    /// The display list.
    #[must_use]
    pub fn list(&self) -> &DisplayList {
        self.list
    }

    /// The page's embedded content as it paints now, detached from the
    /// page: what another thread paints embeds from (ADR-0036, stage 3).
    #[must_use]
    pub fn snapshot(&self) -> EmbedSnapshot {
        let mut out = EmbedSnapshot::default();
        for item in &self.list.items {
            let chrominos_gfx::DisplayItem::Embed { id, .. } = item else { continue };
            let id = *id;
            if let Some((_, frame)) = self.frames.iter().find(|(n, _)| *n == id) {
                out.frames.insert(id, (Arc::clone(frame.list), frame.snapshot()));
            } else {
                let poster = self.posters.iter().find(|(n, _)| n.index() == id).map(|(_, b)| Arc::clone(b));
                let video = media::VideoSnapshot { playing: self.media.video_frame(id).map(|(_, f)| f), poster, known: self.media.has(id) };
                out.videos.insert(id, video);
            }
        }
        out
    }

    /// Paints the content embedded at `id` (a video, an `<iframe>`'s
    /// document) into `area` of `canvas` (CSS px): what the display list's
    /// [`chrominos_gfx::DisplayItem::Embed`] stands for.
    pub fn paint_embed(&self, canvas: &mut Canvas, id: usize, area: chrominos_gfx::RectF) {
        if !media::paint_video(self.media, self.posters, canvas, id, area)
            && let Some((_, frame)) = self.frames.iter().find(|(n, _)| *n == id)
        {
            // A frame's videos are drawn in place: the window's video
            // layers are those of the page's own videos.
            let holes = canvas.video_holes();
            canvas.set_video_holes(false);
            canvas.push_clip(area);
            frame.paint_into(canvas, area.x, area.y, 0.0);
            canvas.pop_clip();
            canvas.set_video_holes(holes);
        }
    }
}

/// A page's embedded content (videos, frames' documents) as it painted
/// when taken, detached from the page ([`Painter::snapshot`]): sent with a
/// frame to the compositor thread, which paints embeds from it
/// (ADR-0036, stage 3).
#[derive(Clone, Default)]
pub struct EmbedSnapshot {
    videos: HashMap<usize, media::VideoSnapshot>,
    frames: HashMap<usize, (Arc<DisplayList>, EmbedSnapshot)>,
}

impl EmbedSnapshot {
    /// Paints the content embedded at `id` into `area` of `canvas`, as
    /// [`Painter::paint_embed`] painted it when the snapshot was taken.
    pub fn paint_embed(&self, canvas: &mut Canvas, id: usize, area: chrominos_gfx::RectF) {
        if let Some(v) = self.videos.get(&id) {
            media::paint_video_snapshot(v, canvas, id, area);
        } else if let Some((list, inner)) = self.frames.get(&id) {
            // As [`Painter::paint_embed`]: no holes for a frame's videos.
            let holes = canvas.video_holes();
            canvas.set_video_holes(false);
            canvas.push_clip(area);
            canvas.draw_scrolled_with(list, FontContext::global(), area.x, area.y, 0.0, &mut |c, id, a| inner.paint_embed(c, id, a));
            canvas.pop_clip();
            canvas.set_video_holes(holes);
        }
    }
}

/// The size layout is given for an `<img>` whose image is still on its
/// way: no natural size, so it takes the room its `width` and `height`
/// give it, or none, and shows nothing, as in Chrome. Its alternative
/// text and the broken-image icon are for an image that failed (HTML
/// §4.8.3: "unavailable" is not "broken").
pub(crate) const PENDING_IMAGE: (f32, f32) = (0.0, 0.0);

/// Decoded images of a document, by `<img>` element.
#[derive(Default)]
struct Images {
    bitmaps: HashMap<NodeId, Arc<Bitmap>>,
    /// `<video poster>` images, shown until the video has a frame.
    posters: HashMap<NodeId, Arc<Bitmap>>,
    sizes: ImageSizes,
    /// The canvas pixels each `<canvas>` bitmap in `bitmaps` was made from.
    canvas_pixels: HashMap<NodeId, Arc<Vec<u8>>>,
    /// The script-decoded pixels each scripted `<img>` bitmap was made from.
    script_pixels: HashMap<NodeId, Arc<Vec<u8>>>,
    /// The SVG document and pixel size each inline `<svg>` bitmap was
    /// rendered from.
    svg_sources: HashMap<NodeId, (String, u32, u32)>,
    /// Decoded `url()` images of computed styles (SRS FR-PAINT-15).
    css: chrominos_paint::CssImages,
    /// URLs already requested (failures included).
    css_requested: std::collections::HashSet<Arc<str>>,
    /// Images decoded by loader threads, not yet in `css`.
    css_inbox: CssInbox,
    /// Images of inline SVG `<image>` elements by absolute URL, as the
    /// `data:` URLs written for resvg (`None`: loading, or failed).
    svg_images: HashMap<String, Option<String>>,
    /// SVG images fetched by loader threads, not yet in `svg_images`.
    svg_inbox: SvgInbox,
}

/// Where loader threads leave inline SVG `<image>` files, as `data:` URLs
/// by absolute URL (`None`: failed).
type SvgInbox = Arc<std::sync::Mutex<Vec<(String, Option<String>)>>>;

/// Fetches an inline SVG `<image>`'s file as a `data:` URL, if it is an
/// image (FR-LAYOUT-15).
fn load_svg_image(url: &Url) -> Option<String> {
    let res = chrominos_net::fetch(url).ok().filter(|r| (200..300).contains(&r.status))?;
    let mime = if res.mime_type.starts_with("image/") {
        res.mime_type.split(';').next().unwrap_or("image/png").trim().to_owned()
    } else {
        // Sniffed (servers often send `application/octet-stream`).
        let b = &res.body;
        if b.starts_with(b"\x89PNG") {
            "image/png".to_owned()
        } else if b.starts_with(&[0xff, 0xd8]) {
            "image/jpeg".to_owned()
        } else if b.starts_with(b"GIF8") {
            "image/gif".to_owned()
        } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP".as_slice()) {
            "image/webp".to_owned()
        } else {
            return None;
        }
    };
    Some(format!("data:{mime};base64,{}", base64(&res.body)))
}

/// Standard base64 (RFC 4648 §4).
fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= c.len() { char::from(A[(n >> (18 - 6 * i)) as usize & 63]) } else { '=' });
        }
    }
    out
}

/// Where loader threads leave decoded CSS images (`None`: failed).
type CssInbox = Arc<std::sync::Mutex<Vec<(Arc<str>, Option<chrominos_paint::CssImage>)>>>;

/// Fetches and decodes one CSS image: a raster format, or an SVG drawn at
/// three times its intrinsic size.
fn load_css_image(url: &Url) -> Option<chrominos_paint::CssImage> {
    let res = chrominos_net::fetch(url).ok()?;
    let (bitmap, (width, height)) = decode_image(&res)?;
    Some(chrominos_paint::CssImage { bitmap, width, height })
}

/// Fetches and decodes a mask image as CSS Masking 1 §7.1 has it: with
/// a CORS check (`mode: cors`, cookies only to the page's own origin). A
/// cross-origin image (any other file to a `file:` page, whose origin is
/// opaque) must be allowed by `Access-Control-Allow-Origin`; one that is
/// not is not drawn, as in Chrome, so the box shows nothing.
fn load_mask_image(url: &Url, page: Option<&Url>) -> Option<chrominos_paint::CssImage> {
    let same = url.scheme() == "data" || page.is_some_and(|p| p.origin().is_tuple() && p.origin() == url.origin());
    if same {
        return load_css_image(url);
    }
    let origin = page.map_or_else(|| "null".to_owned(), |p| p.origin().ascii_serialization());
    let blocked = |why: &str| {
        eprintln!(
            "[js] console.error: Access to image at '{}://{}{}' from origin '{origin}' has been blocked by CORS policy: {why}",
            url.scheme(),
            url.host_str().unwrap_or(""),
            url.path()
        );
        None
    };
    if !matches!(url.scheme(), "http" | "https") {
        return blocked("Cross origin requests are only supported for protocol schemes: http, data, https.");
    }
    let req = chrominos_net::Request {
        method: "GET".to_owned(),
        url: url.clone(),
        headers: vec![("Origin".to_owned(), origin.clone())],
        body: None,
        credentials: false,
    };
    let resp = chrominos_net::request(&req).ok()?;
    match resp.header("access-control-allow-origin").map(str::trim) {
        Some(o) if o == "*" || o == origin => {}
        Some(_) => return blocked("The 'Access-Control-Allow-Origin' header has a value that is not equal to the supplied origin."),
        None => return blocked("No 'Access-Control-Allow-Origin' header is present on the requested resource."),
    }
    if !(200..300).contains(&resp.status) {
        return None;
    }
    let mime_type = resp.header("content-type").map(|c| c.split(';').next().unwrap_or("").trim().to_ascii_lowercase()).unwrap_or_default();
    let res = chrominos_net::Resource { url: resp.url, mime_type, body: resp.body, status: resp.status, charset: None };
    let (bitmap, (width, height)) = decode_image(&res)?;
    Some(chrominos_paint::CssImage { bitmap, width, height })
}

/// A decoded image with its natural size.
type Decoded = (Arc<Bitmap>, (f32, f32));

/// Decodes a fetched image: a raster format, or an SVG document (as an
/// `<img>` or a CSS image) drawn at three times its intrinsic size, which
/// stays its natural size.
fn decode_image(res: &chrominos_net::Resource) -> Option<Decoded> {
    let head = res.body.iter().copied().skip_while(u8::is_ascii_whitespace).take(5).collect::<Vec<u8>>();
    let svg = res.mime_type.contains("svg") || head.starts_with(b"<svg") || head.starts_with(b"<?xml") || head.starts_with(b"<!--");
    if svg {
        let (b, w, h) = Bitmap::from_svg_intrinsic(&res.body, 3.0).ok()?;
        return Some((Arc::new(b), (w, h)));
    }
    let b = Bitmap::decode(&res.body).ok()?;
    #[allow(clippy::cast_precision_loss)]
    let size = (b.width() as f32, b.height() as f32);
    Some((Arc::new(b), size))
}

impl Images {
    /// Starts loading the `url()` images the laid-out boxes use that were
    /// not requested yet, resolving relative ones against `base`. With
    /// `wait`, returns once they are decoded; otherwise they arrive through
    /// [`Images::take_css`].
    fn request_css(&mut self, root: Option<&BoxFragment>, base: Option<&Url>, wait: bool) {
        // (key, url, as a mask)
        fn walk(f: &BoxFragment, out: &mut Vec<(Arc<str>, Arc<str>, bool)>) {
            for img in f.style.background_image.iter().flatten() {
                if let chrominos_style::ComputedImage::Url(u) = img {
                    out.push((Arc::clone(u), Arc::clone(u), false));
                }
            }
            for img in f.style.mask.image.iter().flatten() {
                if let chrominos_style::ComputedImage::Url(u) = img {
                    out.push((Arc::from(chrominos_paint::mask_key(u)), Arc::clone(u), true));
                }
            }
            for c in &f.children {
                if let chrominos_layout::Fragment::Box(b) = c {
                    walk(b, out);
                }
            }
        }
        let mut wanted = Vec::new();
        if let Some(r) = root {
            walk(r, &mut wanted);
        }
        wanted.retain(|(k, _, _)| self.css_requested.insert(Arc::clone(k)));
        if wanted.is_empty() {
            return;
        }
        let handles: Vec<_> = wanted
            .into_iter()
            .map(|(key, src, mask)| {
                let url = match base {
                    Some(b) => b.join(&src).ok(),
                    None => Url::parse(&src).ok(),
                };
                let inbox = Arc::clone(&self.css_inbox);
                let page = base.cloned();
                std::thread::spawn(move || {
                    let img = url.as_ref().and_then(|u| if mask { load_mask_image(u, page.as_ref()) } else { load_css_image(u) });
                    inbox.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((key, img));
                })
            })
            .collect();
        if wait {
            for h in handles {
                let _ = h.join();
            }
            self.take_css();
        }
    }

    /// Moves fetched SVG `<image>` files into place; `true` if any arrived
    /// (the inline SVGs are then to be drawn again).
    fn take_svg_images(&mut self) -> bool {
        let arrived = std::mem::take(&mut *self.svg_inbox.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        let any = arrived.iter().any(|(_, d)| d.is_some());
        self.svg_images.extend(arrived);
        any
    }

    /// Moves decoded CSS images into place; `true` if any arrived.
    fn take_css(&mut self) -> bool {
        let arrived = std::mem::take(&mut *self.css_inbox.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        let mut any = false;
        for (k, img) in arrived {
            if let Some(img) = img {
                self.css.insert(k, img);
                any = true;
            }
        }
        any
    }

    /// Renders each outer `<svg>` in the layout at its content box's size
    /// (FR-LAYOUT-15); unchanged ones keep their bitmap.
    /// `<image>` files are fetched as needed (waited for with `wait`,
    /// else drawn when [`Images::take_svg_images`] has them).
    fn sync_svgs(&mut self, doc: &Document, styles: &chrominos_style::StyleMap, root: Option<&BoxFragment>, base: Option<&Url>, wait: bool, web_fonts: Option<&WebFonts>) {
        fn walk<'f>(f: &'f BoxFragment, doc: &Document, out: &mut Vec<&'f BoxFragment>) {
            if let (Some(n), Some(_)) = (f.node, f.replaced_content)
                && doc.node(n).as_element().is_some_and(|e| e.local_name == "svg")
            {
                out.push(f);
            }
            for c in &f.children {
                if let chrominos_layout::Fragment::Box(b) = c {
                    walk(b, doc, out);
                }
            }
        }
        let mut found = Vec::new();
        if let Some(r) = root {
            walk(r, doc, &mut found);
        }
        let live: std::collections::HashSet<NodeId> = found.iter().filter_map(|f| f.node).collect();
        self.svg_sources.retain(|n, _| live.contains(n));
        for f in found {
            let (Some(node), Some(r)) = (f.node, f.replaced_content) else { continue };
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let (w, h) = (r.width.ceil().max(0.0) as u32, r.height.ceil().max(0.0) as u32);
            if w == 0 || h == 0 {
                self.bitmaps.remove(&node);
                continue;
            }
            let (known, inbox) = (&mut self.svg_images, &self.svg_inbox);
            let mut image = |href: &str| -> Option<String> {
                let url = match base {
                    Some(b) => b.join(href).ok()?,
                    None => Url::parse(href).ok()?,
                };
                if !matches!(url.scheme(), "http" | "https" | "file") {
                    return None;
                }
                let key = url.to_string();
                if let Some(have) = known.get(&key) {
                    return have.clone();
                }
                if wait {
                    let data = load_svg_image(&url);
                    known.insert(key, data.clone());
                    return data;
                }
                known.insert(key.clone(), None);
                let inbox = Arc::clone(inbox);
                std::thread::spawn(move || {
                    let data = load_svg_image(&url);
                    inbox.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((key, data));
                });
                None
            };
            #[allow(clippy::cast_precision_loss)]
            let src = svg::serialize(doc, styles, node, w as f32, h as f32, &mut image, web_fonts);
            if self.svg_sources.get(&node).is_some_and(|(s, ow, oh)| *s == src && *ow == w && *oh == h) {
                continue;
            }
            // At device resolution (the window tells us; 1 headless), a
            // whole number of bitmap pixels per CSS pixel.
            let k = DEVICE_SCALE.load(std::sync::atomic::Ordering::Relaxed).div_ceil(100).max(1);
            let k = if w.max(h) * k > 4096 { 1 } else { k };
            match Bitmap::from_svg(&src, w * k, h * k) {
                Ok(b) => {
                    self.bitmaps.insert(node, Arc::new(b));
                }
                Err(_) => {
                    self.bitmaps.remove(&node);
                }
            }
            self.svg_sources.insert(node, (src, w, h));
        }
    }

    /// Brings the bitmaps of `<canvas>` elements up to date with what
    /// script drew (FR-CANVAS-1): a canvas is painted like an image.
    fn sync_canvases(&mut self, doc: &Document) {
        self.canvas_pixels.retain(|node, _| {
            let keep = doc.canvases.contains_key(node);
            if !keep {
                self.bitmaps.remove(node);
            }
            keep
        });
        for (node, px) in &doc.canvases {
            if self.canvas_pixels.get(node).is_some_and(|old| Arc::ptr_eq(old, &px.rgba)) {
                continue;
            }
            if let Ok(b) = Bitmap::from_premultiplied(px.width, px.height, px.rgba.as_ref().clone()) {
                self.bitmaps.insert(*node, Arc::new(b));
                self.canvas_pixels.insert(*node, Arc::clone(&px.rgba));
            }
        }
        // Images scripts loaded (inserted or given a new `src` after the
        // page's own image loading): painted, and sized by their natural
        // size like any image (FR-JS-15).
        self.script_pixels.retain(|node, _| {
            let keep = doc.images.contains_key(node);
            if !keep {
                self.bitmaps.remove(node);
                self.sizes.remove(node);
            }
            keep
        });
        for (node, px) in &doc.images {
            if self.script_pixels.get(node).is_some_and(|old| Arc::ptr_eq(old, &px.rgba)) {
                continue;
            }
            if let Ok(b) = Bitmap::from_premultiplied(px.width, px.height, px.rgba.as_ref().clone()) {
                self.sizes.insert(*node, px.natural);
                self.bitmaps.insert(*node, Arc::new(b));
                self.script_pixels.insert(*node, Arc::clone(&px.rgba));
            }
        }
    }
}

/// Fetches and decodes every `<img src>` concurrently (Blink's
/// `ImageLoader` + `ImageResource`). Failures leave the element broken.
/// `decoded` holds the images the `load` event already waited for.
fn load_images(doc: &Document, base: Option<&Url>, decoded: &InterimImages) -> Images {
    let mut images = images_from(doc, base, &|u: &Url| {
        if let Some(b) = decoded.lock().ok()?.get(u.as_str()) {
            return Some(b.clone());
        }
        decode_image(&chrominos_net::fetch(u).ok()?)
    });
    // The rest are broken, now that every image has been tried: paint
    // knows them by this bitmap. They keep no natural size.
    for n in doc.shadow_including_descendants(doc.root()) {
        if doc.node(n).as_element().is_some_and(|el| el.local_name == "img") {
            images.bitmaps.entry(n).or_insert_with(chrominos_paint::broken_image_icon);
        }
    }
    images
}

/// The natural sizes of the document's images for its `load` event, which
/// they delay (HTML §8.4): each is fetched and decoded into `decoded`,
/// except a `loading=lazy` image from the network, which does not hold
/// the event back and counts only if it has arrived.
fn images_for_load(doc: &Document, base: Option<&Url>, decoded: &InterimImages) -> chrominos_layout::ImageSizes {
    let lazy: std::collections::HashSet<String> = {
        let base = doc_base(doc, base);
        doc.shadow_including_descendants(doc.root())
            .into_iter()
            .filter_map(|n| {
                let el = doc.node(n).as_element()?;
                (el.local_name == "img" && el.attr("loading").is_some_and(|v| v.trim().eq_ignore_ascii_case("lazy"))).then_some(())?;
                Some(resolve(base.as_ref(), el.attr("src")?.trim())?.as_str().to_owned())
            })
            .collect()
    };
    images_from(doc, base, &|u: &Url| {
        if let Some(b) = decoded.lock().ok()?.get(u.as_str()) {
            return Some(b.clone());
        }
        let waits = !lazy.contains(u.as_str()) || !matches!(u.scheme(), "http" | "https");
        let res = if waits { chrominos_net::fetch(u).ok()? } else { chrominos_net::cached(u)? };
        let b = decode_image(&res)?;
        decoded.lock().ok()?.insert(u.as_str().to_owned(), b.clone());
        Some(b)
    })
    .sizes
}

/// Decoded images by URL for a load's interim previews: an image is
/// decoded once, when its response has arrived.
type InterimImages = std::sync::Mutex<HashMap<String, Decoded>>;

/// The `<img>` bitmaps whose responses have already arrived, without
/// waiting or fetching (interim previews during a load).
fn arrived_images(doc: &Document, base: Option<&Url>, decoded: &InterimImages) -> Images {
    images_from(doc, base, &|u: &Url| {
        if let Some(b) = decoded.lock().ok()?.get(u.as_str()) {
            return Some(b.clone());
        }
        let b = decode_image(&chrominos_net::cached(u)?)?;
        decoded.lock().ok()?.insert(u.as_str().to_owned(), b.clone());
        Some(b)
    })
}

fn images_from(doc: &Document, base: Option<&Url>, get: &(dyn Fn(&Url) -> Option<Decoded> + Sync)) -> Images {
    let base = doc_base(doc, base);
    let base = base.as_ref();
    let requests: Vec<(NodeId, Url)> = doc
        .shadow_including_descendants(doc.root())
        .into_iter()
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
    let decoded: HashMap<&str, Decoded> = std::thread::scope(|scope| {
        let handles: Vec<_> = unique.iter().map(|u| scope.spawn(move || get(u).map(|b| (u.as_str(), b)))).collect();
        handles.into_iter().filter_map(|h| h.join().ok().flatten()).collect()
    });
    let mut images = Images::default();
    for (node, url) in &requests {
        if let Some((b, size)) = decoded.get(url.as_str()) {
            images.sizes.insert(*node, *size);
            images.bitmaps.insert(*node, Arc::clone(b));
        }
    }
    images
}

fn push_with_imports(out: &mut Vec<std::sync::Arc<Stylesheet>>, mut sheet: Stylesheet, base: Option<&Url>, depth: u8) {
    fonts::absolutize_font_urls(&mut sheet, base);
    fonts::absolutize_image_urls(&mut sheet, base);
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
    out.push(std::sync::Arc::new(sheet));
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrominos_layout::Fragment;

    #[test]
    fn rewritten_style_texts_leave_the_sheet_memo() {
        // NFR-PERF-32: only `<style>` texts still in the document are kept.
        let mut doc = chrominos_html::parse("<!doctype html><style>p { color: red }</style>");
        let style = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.local_name == "style")).expect("style");
        let mut memo = HashMap::new();
        for i in 0..20 {
            let text = doc.first_child(style).expect("text");
            if let chrominos_dom::NodeData::Text(t) = doc.data_mut(text) {
                *t = format!("p {{ margin: {i}px }}");
            }
            let sheets = gather_stylesheets(&doc, None, &mut memo);
            assert_eq!(sheets.len(), 1);
        }
        assert_eq!(memo.len(), 1, "one entry for the one <style>");
    }

    fn page(html: &str) -> Page {
        Page::from_html(html, None, Viewport::new(800, 600))
    }

    /// NFR-PERF-16: a layout that reuses the last pass's subtrees is the
    /// layout a pass from nothing gives, whatever changed in between.
    #[test]
    fn layouts_with_reuse_match_layouts_from_nothing() {
        reuse_matches_fresh(false);
    }

    /// NFR-PERF-16 in a document with shadow trees: its subtrees are kept
    /// too (by the flat tree), and the layout is the one from nothing.
    /// claude.ai has shadow trees, and every layout its scripts forced was
    /// made from nothing.
    #[test]
    fn layouts_with_shadow_trees_are_kept_and_match_layouts_from_nothing() {
        reuse_matches_fresh(true);
    }

    fn reuse_matches_fresh(shadow: bool) {
        use chrominos_dom::NodeData;
        let mut html = String::from(
            "<!doctype html><style>
               body { font: 14px sans-serif; margin: 8px }
               .w { width: 300px } .n { width: 120px } .pad { padding: 7px; border: 2px solid } .m { margin: 12px 0 } .neg { margin-top: -6px }
               .fl { float: left; width: 90px; height: 40px } .fr { float: right; width: 60px } .cl { clear: both }
               .rel { position: relative } .abs { position: absolute; top: 3px; left: 5px; width: 50px } .fix { position: fixed; bottom: 0 }
               .flex { display: flex; gap: 4px } .grow { flex: 1 } .ib { display: inline-block; width: 70px } .hid { display: none }
               .ov { overflow: hidden } .big { font-size: 22px } .cols { columns: 2 } .tall { height: 55px } td { padding: 2px; border: 1px solid }
               .grid { display: grid; grid-template-columns: 1fr 2fr } .ctr { text-align: center } li.q::before { content: '> ' }
             </style><body>",
        );
        for i in 0..14 {
            html.push_str(&format!(
                "<div><p>Paragraph {i} with <b>bold</b> and <a href=#>a link</a> and enough words to wrap over several lines in a narrow box.</p>
                 <ol><li>one {i}</li><li>two</li><li>three <span>inline</span></li></ol>
                 <div><span>left</span><div>inner block {i}</div><i>tail text</i></div>
                 <table><tr><td>a{i}</td><td>bb</td></tr><tr><td>ccc</td><td><div>d</div></td></tr></table>
                 <section><div>x</div><div>yy <em>e</em></div><div>zzz</div></section></div>"
            ));
        }
        let mut page = page(&html);
        if shadow {
            // Every third section of the body hosts a shadow tree whose
            // slots show the section's children, one of them by name.
            let doc = &mut page.document;
            let body = doc.body().unwrap();
            let hosts: Vec<NodeId> = doc.children(body).filter(|&n| doc.node(n).as_element().is_some()).step_by(3).collect();
            for (k, host) in hosts.into_iter().enumerate() {
                if let Some(first) = doc.children(host).find(|&n| doc.node(n).as_element().is_some())
                    && let NodeData::Element(e) = doc.data_mut(first)
                {
                    e.set_attr("slot", "top");
                }
                let root = doc.attach_shadow(host, "open");
                let wrap = doc.create_element("div", vec![chrominos_dom::Attribute::new("class", "pad")]);
                doc.append_child(root, wrap);
                doc.append_text(wrap, &format!("shadow {k} "));
                let top = doc.create_element("slot", vec![chrominos_dom::Attribute::new("name", "top")]);
                doc.append_child(wrap, top);
                let rest = doc.create_element("slot", Vec::new());
                doc.append_child(wrap, rest);
                let tail = doc.create_element("p", Vec::new());
                doc.append_text(tail, "the end of the shadow tree");
                doc.append_child(root, tail);
            }
            page.update_rendering();
        }
        let classes = [
            "w", "n", "pad", "m", "neg", "fl", "fr", "cl", "rel", "abs", "fix", "flex", "grow", "ib", "hid", "ov", "big", "cols", "tall",
            "grid", "ctr", "q",
        ];
        let mut state = 0x1234_5678_9abc_def1_u64;
        let mut rnd = |n: usize| {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            usize::try_from((state >> 33) % (n as u64)).unwrap()
        };
        let (mut reused, mut passes) = (0, 0);
        for step in 0..260 {
            let doc = &mut page.document;
            let body = doc.body().unwrap();
            let elements: Vec<NodeId> = doc
                .shadow_including_descendants(body)
                .into_iter()
                .filter(|&n| n != body && doc.node(n).as_element().is_some_and(|e| e.local_name != chrominos_dom::SHADOW_ROOT && e.local_name != "slot"))
                .collect();
            let n = elements[rnd(elements.len())];
            let what = rnd(10);
            match what {
                0..=4 => {
                    let class = classes[rnd(classes.len())];
                    let old = doc.node(n).as_element().and_then(|e| e.attr("class")).unwrap_or("").to_owned();
                    let new = if old.split(' ').any(|c| c == class) {
                        old.split(' ').filter(|c| *c != class).collect::<Vec<_>>().join(" ")
                    } else {
                        format!("{old} {class}")
                    };
                    if let NodeData::Element(e) = doc.data_mut(n) {
                        e.set_attr("class", new.trim());
                    }
                }
                5 => doc.append_text(n, [" more", " text that is rather longer than the rest", "!"][step % 3]),
                6 => {
                    let el = doc.create_element(["div", "span", "p", "li"][rnd(4)], Vec::new());
                    doc.append_text(el, "new");
                    let before = doc.children(n).nth(rnd(3));
                    doc.insert_before(n, el, before);
                }
                7 if elements.len() > 40 => doc.detach(n),
                8 => {
                    let to = elements[rnd(elements.len())];
                    let table_part = |x: NodeId| {
                        doc.node(x).as_element().is_some_and(|e| matches!(e.local_name.as_str(), "table" | "tbody" | "tr" | "td"))
                    };
                    if !table_part(n) && !table_part(to) && !std::iter::successors(Some(to), |&p| doc.node(p).parent()).any(|p| p == n) {
                        doc.append_child(to, n);
                    }
                }
                _ => {
                    if let NodeData::Element(e) = doc.data_mut(n) {
                        e.set_attr("style", ["width: 45%", "margin-left: 20px", "height: 30px", ""][step % 4]);
                    }
                }
            }
            page.update_rendering();
            let ctx = StyleContext { author_sheets: &page.stylesheets, viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false }, scripting: script::enabled(), undisplayed: false, container_sizes: None, animated_visibility: None };
            let styles = chrominos_style::compute_styles(&page.document, &ctx);
            let lctx = LayoutContext {
                fonts: FontContext::global(),
                web_fonts: Some(page.web_fonts.as_ref()),
                viewport_width: 800.0,
                viewport_height: 600.0,
                images: &page.images.sizes,
                cache: None,
            };
            let fresh = chrominos_layout::layout_document(&page.document, &styles, &lctx);
            if let Some(d) = fragment_difference(page.layout.root.as_ref().unwrap(), fresh.root.as_ref().unwrap()) {
                panic!("step {step} (change {what}): {d}");
            }
            assert_eq!(page.layout.document_height.to_bits(), fresh.document_height.to_bits(), "step {step}");
            reused += page.layout_cache.counts().0;
            passes += 1;
        }
        assert!(reused > passes * 20, "{reused} boxes reused in {passes} passes");
    }

    /// FR-CSS-26: `:hover`, `:active`, `:focus` and `:target` follow the
    /// pointer, the button, the focus and the URL's fragment.
    /// FR-CSS-28: preserved-space text that wraps breaks between
    /// ideographs as any text does, so both boxes are as tall.
    #[test]
    fn pre_wrap_text_breaks_between_ideographs() {
        let p = page(
            "<!doctype html><style>div { width: 100px; font: 16px sans-serif }</style>
             <div id=a>上海的一套二手房从挂牌到成交究竟要降多少价</div>
             <div id=b style='white-space: pre-wrap'>上海的一套二手房从挂牌到成交究竟要降多少价</div>",
        );
        let doc = p.document();
        let rect = |id: &str| by_id(p.layout().root.as_ref().unwrap(), doc, id).unwrap().border_box;
        let (a, b) = (rect("a"), rect("b"));
        assert!(a.height > 60.0, "{a:?}");
        assert_eq!((a.width, a.height), (b.width, b.height));
    }

    #[test]
    fn dynamic_pseudo_classes_follow_the_user() {
        let mut p = Page::from_html(
            "<!doctype html><style>
               body { margin: 0 } div { height: 50px; width: 100px }
               #a:hover { width: 200px } #b:active { width: 300px } .wrap:hover #c { width: 150px }
               #t:target { width: 400px } input { display: block } input:focus { width: 250px } form:focus-within { padding-left: 9px }
             </style>
             <div id=a></div><div id=b></div><div class=wrap><div id=c></div></div><div id=t></div>
             <form><input id=i></form>
             <p id=out>-</p>
             <script>
               const i = document.getElementById('i');
               i.focus();
               document.getElementById('out').textContent = [i.matches(':focus'), getComputedStyle(i).width, i.matches(':hover')].join(' ');
             </script>",
            Some(Url::parse("https://example.test/page#t").unwrap()),
            Viewport::new(800, 600),
        );
        fn width(p: &Page, id: &str) -> f32 {
            let n = p
                .document
                .descendants(p.document.root())
                .find(|&n| p.document.node(n).as_element().and_then(|e| e.attr("id")) == Some(id))
                .unwrap();
            find_fragment(p.layout.root.as_ref().unwrap(), n).unwrap().border_box.width
        }
        let text = |p: &Page| p.layout.root.as_ref().unwrap().text_content();
        if script::enabled() {
            assert!(text(&p).contains("true 250px false"), "{}", text(&p));
            assert!(width(&p, "i") > 250.0, "the focused input keeps its style");
        }
        p.scroll_to_fragment();
        assert_eq!(width(&p, "t"), 400.0, ":target");
        assert_eq!(width(&p, "a"), 100.0);
        assert!(matches!(p.pointer_move(10.0, 10.0, 0), PageAction::Repaint));
        assert_eq!(width(&p, "a"), 200.0, ":hover");
        assert!(matches!(p.pointer_move(20.0, 20.0, 0), PageAction::Ignored), "the same element: nothing to do");
        p.pointer_move(10.0, 120.0, 0);
        assert_eq!((width(&p, "a"), width(&p, "c")), (100.0, 150.0), "an ancestor's :hover");
        p.pointer_down(10.0, 60.0);
        assert_eq!(width(&p, "b"), 300.0, ":active");
        p.pointer_up(10.0, 60.0);
        assert_eq!(width(&p, "b"), 100.0);
        p.pointer_leave();
        assert_eq!(width(&p, "c"), 100.0);
    }

    #[test]
    fn a_script_task_does_not_hold_the_page() {
        // NFR-PERF-12: the window starts a task and goes on with a copy of
        // the document; an input waits for the task, whose changes stay.
        let mut p = page(
            "<!doctype html><title>before</title><button id=b style='width:100px;height:40px'>x</button><script>\
            let n = 0; setInterval(() => { const t = Date.now(); while (Date.now() - t < 30) {} document.body.setAttribute('data-n', ++n); }, 100);\
            document.getElementById('b').onclick = () => { document.title = 'clicked ' + document.body.hasAttribute('data-n'); };\
            </script>",
        );
        let ticks =
            |p: &Page| p.document.find_element("body").and_then(|b| p.document.node(b).as_element()?.attr("data-n").map(str::to_owned));
        let before = ticks(&p);
        std::thread::sleep(Duration::from_millis(120));
        p.share_layout_inputs();
        let began = Instant::now();
        assert!(p.start_task());
        assert!(began.elapsed() < Duration::from_millis(40), "starting waits for nothing");
        assert_eq!(ticks(&p), before, "the copy is shown meanwhile");
        assert!(p.script_wake().is_some(), "the task is looked at again");
        // A click is an input: it waits for the task.
        let _ = p.click(20.0, 20.0);
        assert!(p.script_task.is_none());
        assert_ne!(ticks(&p), before, "what the task changed is there");
        assert_eq!(p.title(), "clicked true");
    }

    #[test]
    fn css_transitions_send_their_events() {
        // FR-CSS-21. Chrome 158's events for this page, sorted; its
        // elapsed times for the interrupted transitions are a frame or
        // so later (0.13, 0.08, then 0.07 for the shortened transform),
        // as its 120 ms timer runs late and time here is exact. `#b`
        // gains the transition with the change (`width` leaves `auto`: no
        // transition; its borders follow `color`: none of their own);
        // `#c` was not rendered; `#d` has a negative delay.
        let html = "<!doctype html><style>\
            #a { width: 100px; height: 20px; opacity: 1; transition: opacity 0.2s, transform 100ms ease-in 50ms; }\
            #a.on { opacity: 0.5; transform: translateX(10px); }\
            #b { height: 20px; width: auto; }\
            #b.go { transition: all .1s; width: 50px; margin-left: 5px; color: rgb(1, 2, 3); }\
            #c { transition: left 1s; position: relative; left: 0; display: none; }\
            #c.on { left: 10px; display: block; }\
            #d { transition: padding .1s -40ms, border-color 50ms; padding: 0; border: 1px solid red; }\
            #d.on { padding: 4px 0 0 0; border-color: red blue red red; }\
            </style><div id=a></div><div id=b>x</div><div id=c></div><div id=d></div><script>\
            const $ = (i) => document.getElementById(i), log = [];\
            for (const t of ['transitionrun', 'transitionstart', 'transitionend', 'transitioncancel'])\
              document.addEventListener(t, (e) => log.push(`${e.type}:${e.target.id}:${e.propertyName}:${Math.round(e.elapsedTime * 100) / 100}:${e.bubbles}:${e.cancelable}:${e.constructor.name}`));\
            const cs = getComputedStyle($('a'));\
            log.push([cs.transitionProperty, cs.transitionDuration, cs.transitionDelay, cs.transitionTimingFunction].join('|'));\
            $('a').offsetWidth;\
            $('a').className = 'on'; $('b').className = 'go'; $('c').className = 'on'; $('d').className = 'on';\
            setTimeout(() => { $('a').className = ''; }, 120);\
            setTimeout(() => { document.title = log.sort().join(' '); }, 900);\
            </script>";
        let p = page(html);
        let e = ":true:true:TransitionEvent";
        let expected = [
            "opacity, transform|0.2s, 0.1s|0s, 0.05s|ease, ease-in".to_owned(),
            format!("transitioncancel:a:opacity:0.12{e}"),
            format!("transitioncancel:a:transform:0.07{e}"),
            format!("transitionend:a:opacity:0.18{e}"),
            format!("transitionend:a:transform:0.06{e}"),
            format!("transitionend:b:color:0.1{e}"),
            format!("transitionend:b:margin-left:0.1{e}"),
            format!("transitionend:d:border-right-color:0.05{e}"),
            format!("transitionend:d:padding-top:0.1{e}"),
            format!("transitionrun:a:opacity:0{e}"),
            format!("transitionrun:a:opacity:0{e}"),
            format!("transitionrun:a:transform:0{e}"),
            format!("transitionrun:a:transform:0{e}"),
            format!("transitionrun:b:color:0{e}"),
            format!("transitionrun:b:margin-left:0{e}"),
            format!("transitionrun:d:border-right-color:0{e}"),
            format!("transitionrun:d:padding-top:0.04{e}"),
            format!("transitionstart:a:opacity:0{e}"),
            format!("transitionstart:a:opacity:0{e}"),
            format!("transitionstart:a:transform:0{e}"),
            format!("transitionstart:a:transform:0{e}"),
            format!("transitionstart:b:color:0{e}"),
            format!("transitionstart:b:margin-left:0{e}"),
            format!("transitionstart:d:border-right-color:0{e}"),
            format!("transitionstart:d:padding-top:0.04{e}"),
        ];
        assert_eq!(p.title(), expected.join(" "));
    }

    #[test]
    fn css_animations_send_their_events() {
        // FR-CSS-29. Chrome 158's events for this page, sorted, but for
        // `animationcancel`: Chrome's came at 0.15 s, its 120 ms timer
        // running a frame or two late; here 0.1, as the animations on the
        // page from the start begin at the first restyle after the load,
        // when the 30 ms timer runs, not at the first frame. `#e` names no
        // `@keyframes`, `#f` is not rendered: no events. YouTube removed
        // its miniplayer on `animationend` of a fade and showed an empty
        // box for ever without it.
        let html = "<!doctype html><style>\
            @keyframes fade { from { opacity: 0 } to { opacity: 1 } }\
            @keyframes spin { to { transform: rotate(1turn) } }\
            #a { animation: fade 0.1s; }\
            #b.on { animation: spin 50ms 3 linear; }\
            #c { animation: fade 1s; }\
            #c.off { animation: none; }\
            #d { animation: fade .1s -40ms; }\
            #e { animation: nope .1s; }\
            #f { animation: fade .1s; display: none; }\
            #g { animation: fade 0s; }\
            </style><div id=a></div><div id=b></div><div id=c></div><div id=d></div><div id=e></div><div id=f></div><div id=g></div><script>\
            const $ = (i) => document.getElementById(i), log = [];\
            for (const t of ['animationstart', 'animationiteration', 'animationend', 'animationcancel'])\
              document.addEventListener(t, (e) => log.push(`${e.type}:${e.target.id}:${e.animationName}:${Math.round(e.elapsedTime * 100) / 100}:${e.bubbles}:${e.cancelable}:${e.constructor.name}`));\
            setTimeout(() => { $('b').className = 'on'; }, 30);\
            setTimeout(() => { $('c').className = 'off'; }, 120);\
            setTimeout(() => { document.title = log.sort().join(' '); }, 900);\
            </script>";
        let p = page(html);
        let e = ":true:true:AnimationEvent";
        let expected = [
            "animationcancel:c:fade:0.1",
            "animationend:a:fade:0.1",
            "animationend:b:spin:0.15",
            "animationend:d:fade:0.1",
            "animationend:g:fade:0",
            "animationiteration:b:spin:0.05",
            "animationiteration:b:spin:0.1",
            "animationstart:a:fade:0",
            "animationstart:b:spin:0",
            "animationstart:c:fade:0",
            "animationstart:d:fade:0.04",
            "animationstart:g:fade:0",
        ]
        .map(|s| format!("{s}{e}"));
        assert_eq!(p.title(), expected.join(" "));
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
    fn links_are_hit_where_transforms_draw_them() {
        let p = Page::from_html(
            "<!doctype html><body style='margin:0'>\
             <a href='/moved' style='display:block;width:20px;height:20px;transform:translate(100px,50px)'></a>\
             <a href='/big' style='display:block;width:20px;height:20px;transform-origin:0 0;transform:scale(3)'></a>\
             <div style='transform:rotate(90deg);transform-origin:0 0;position:absolute;left:300px;top:100px'><a href='/turned' style='display:block;width:100px;height:10px'></a></div>",
            Some(Url::parse("https://example.com/").unwrap()),
            Viewport::new(800, 600),
        );
        let at = |x: f32, y: f32| p.link_at(x, y).map(|u| u.path().to_owned());
        assert_eq!(at(110.0, 60.0).as_deref(), Some("/moved"));
        assert_eq!(at(10.0, 10.0), None, "not where it was laid out");
        assert_eq!(at(50.0, 70.0).as_deref(), Some("/big"), "scaled from its corner: 60px square from y=20");
        assert_eq!(at(295.0, 150.0).as_deref(), Some("/turned"), "a quarter turn: 10px left of the origin, 100px down");
        assert_eq!(at(350.0, 105.0), None);
    }

    #[test]
    fn fragments_scroll_without_loading_and_reveal_hidden_targets() {
        let base = Url::parse("https://example.com/page").unwrap();
        let mut p = Page::from_html(
            "<!doctype html><body style='margin:0'><div style='height:1000px'></div><h2 id='sec'>Section</h2>\
             <div style='height:500px'></div><p><a name='old'>named</a></p><div style='height:500px'></div>\
             <div id='fold' hidden='until-found'><div style='height:300px'></div><span id='deep'>found</span></div><div style='height:900px'></div>",
            Some(base.clone()),
            Viewport::new(800, 600),
        );
        assert!(!p.navigate_fragment(&Url::parse("https://example.com/other#sec").unwrap()), "another document loads");
        assert!(!p.navigate_fragment(&base), "no fragment: a reload");
        assert_eq!(p.take_scroll_request(), None);

        assert!(p.navigate_fragment(&base.join("#sec").unwrap()));
        assert_eq!(p.url().and_then(Url::fragment), Some("sec"));
        let y = p.take_scroll_request().unwrap();
        assert!((1000.0..1040.0).contains(&y), "the heading, below its margin: {y}");
        assert_eq!(p.take_scroll_request(), None, "asked once");

        assert!(p.navigate_fragment(&base.join("#old").unwrap()));
        let y = p.take_scroll_request().unwrap();
        assert!((1500.0..1600.0).contains(&y), "the <a name> after the heading: {y}");

        assert!(p.navigate_fragment(&base.join("#nothing").unwrap()));
        assert_eq!(p.take_scroll_request(), None, "no target: stay");
        assert!(p.navigate_fragment(&base.join("#top").unwrap()));
        assert_eq!(p.take_scroll_request(), Some(0.0));

        // hidden=until-found: the content takes no room until a fragment
        // targets something inside it.
        let before = p.document_height();
        assert!(p.navigate_fragment(&base.join("#deep").unwrap()));
        let y = p.take_scroll_request().unwrap();
        assert!((p.document_height() - before - 300.0) > 0.0, "revealed: {} -> {}", before, p.document_height());
        assert!(y > 2300.0, "{y}");
        let fold = p
            .document()
            .descendants(p.document().root())
            .find(|&n| p.document().node(n).as_element().is_some_and(|e| e.attr("id") == Some("fold")))
            .unwrap();
        assert_eq!(p.document().node(fold).as_element().unwrap().attr("hidden"), None);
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

    #[test]
    fn generated_content_and_clearfix() {
        let p = page(
            "<!doctype html><style>body{margin:0} .cf::after{content:'';display:block;clear:both}\
             .cf>i{float:left;width:50px;height:36px} b::before{content:'[' attr(data-n) ']'}</style>\
             <div id=cf class=cf><i></i><i></i></div><div id=next style='display:flex'>x</div><p id=p><b id=b data-n=7>t</b></p>",
        );
        // CSS 2 §8.3.1: the cleared ::after grows its parent (which stays
        // at the top) instead of pushing it down.
        assert_eq!(rect(&p, "cf"), (0.0, 0.0, 800.0, 36.0));
        assert_eq!(rect(&p, "next").1, 36.0);
        assert_eq!(rect(&p, "next").2, 800.0, "a BFC after contained floats is full width");
        let root = p.layout().root.as_ref().unwrap();
        let b = by_id(root, p.document(), "p").unwrap();
        let mut text = String::new();
        fn collect(f: &chrominos_layout::BoxFragment, out: &mut String) {
            for c in &f.children {
                match c {
                    Fragment::Text(t) => out.push_str(&t.text),
                    Fragment::Box(b) => collect(b, out),
                    Fragment::Marker(_) => {}
                }
            }
        }
        collect(b, &mut text);
        assert_eq!(text, "[7]t");
    }

    #[test]
    fn progressive_load_previews_the_pre_script_document() {
        let html = "<!doctype html><style>body{margin:0} #a{height:20px}</style><div id=a>static</div>\
                    <script>document.getElementById('a').style.height = '50px';</script>";
        let preview = std::sync::Mutex::new(None);
        let done = Page::from_html_progressive(html, None, Viewport::new(800, 600), |p| *preview.lock().unwrap() = Some(p));
        if !script::enabled() {
            return; // no scripts to wait for, so no preview
        }
        let preview = preview.into_inner().unwrap().expect("a page with scripts gets a preview");
        assert_eq!(rect(&preview, "a").3, 20.0, "the preview has the stylesheet but not the script's change");
        assert_eq!(rect(&done, "a").3, 50.0);
        // No scripts, nothing to preview.
        let called = std::sync::atomic::AtomicBool::new(false);
        let _ = Page::from_html_progressive("<p>hi", None, Viewport::new(800, 600), |_| {
            called.store(true, std::sync::atomic::Ordering::SeqCst)
        });
        assert!(!called.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn clicks_pass_through_pointer_events_none_and_respect_z_index() {
        // Baidu's search box: decorative overlays come later in tree order
        // but must not take the click (CSS UI 4 §6.2, CSS 2 Appendix E).
        let mut p = page(
            "<!doctype html><style>body{margin:0} .box{position:relative;width:300px;height:40px}\
             .over{position:absolute;inset:0} input{width:200px;height:30px}</style>\
             <div class=box><input id=a><div class=over style='pointer-events:none'></div></div>\
             <div class=box><div style='position:relative;z-index:3'><input id=b></div><div class=over style='z-index:1'></div></div>\
             <div class=box><input id=c><div class=over style='visibility:hidden'></div></div>\
             <div class=box><input id=d><div class=over></div></div>",
        );
        let focused_id = |p: &Page| p.focused_control().and_then(|n| p.document().node(n).as_element()?.attr("id").map(str::to_owned));
        for (y, id) in [(10.0, Some("a")), (50.0, Some("b")), (90.0, Some("c")), (130.0, None)] {
            p.click(20.0, y);
            assert_eq!(focused_id(&p).as_deref(), id, "click at y={y}");
        }
    }

    #[test]
    fn z_index_on_flex_items_and_across_branches_decides_the_click() {
        // Google's sign-in field: the input is a static flex item with
        // `z-index: 1`, nested one level down; the field's outline is an
        // absolutely positioned `z-index: auto` sibling of the input's
        // parent, later in tree order (CSS Flexbox 1 §4.3, CSS 2 App. E).
        let mut p = page(
            "<!doctype html><style>body{margin:0} .f{display:flex;position:relative;width:300px;height:40px}             .w{display:flex;position:relative} input{z-index:1;width:200px;height:30px}             .o{position:absolute;inset:0}</style>             <div class=f><div class=w><input id=a></div><div class=o></div></div>             <div class=f><div class=w><input id=b style='z-index:auto'></div><div class=o></div></div>             <div style='position:relative;height:40px'><div><input id=c style='z-index:1'></div><div class=o></div></div>             <div class=f><div class=w><input id=d style='z-index:-1'></div><div class=o style='pointer-events:none'></div></div>",
        );
        let focused_id = |p: &Page| p.focused_control().and_then(|n| p.document().node(n).as_element()?.attr("id").map(str::to_owned));
        // a: wins by z-index; b: no z-index, the outline is on top; c: not
        // a flex item, so `z-index` does not apply; d: a negative layer of
        // the root context, under its positioned wrappers.
        for (y, id) in [(10.0, Some("a")), (50.0, None), (90.0, None), (130.0, None)] {
            p.blur();
            p.click(20.0, y);
            assert_eq!(focused_id(&p).as_deref(), id, "click at y={y}");
        }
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

    // FR-UI-11
    #[test]
    fn favicon_is_the_best_link_or_favicon_ico() {
        let at = |html: &str, url: &str| {
            let p = Page::from_html(html, Some(Url::parse(url).unwrap()), Viewport { width: 100, height: 100 });
            p.favicon_url().map(|u| u.to_string())
        };
        let base = "https://example.test/a/page.html";
        assert_eq!(at("<p>x", base).as_deref(), Some("https://example.test/favicon.ico"));
        assert_eq!(at("<p>x", "file:///tmp/x.html"), None);
        assert_eq!(at("<link rel='shortcut icon' href='i.png'>", base).as_deref(), Some("https://example.test/a/i.png"));
        let several =
            "<link rel=icon href=/big.png sizes=192x192><link rel=icon href=/s.png sizes=32x32><link rel=apple-touch-icon href=/t.png>";
        assert_eq!(at(several, base).as_deref(), Some("https://example.test/s.png"));
        let svg = "<link rel=icon href=/s.png sizes=32x32><link rel=icon href=/v.svg type=image/svg+xml>";
        assert_eq!(at(svg, base).as_deref(), Some("https://example.test/v.svg"));
    }

    // FR-PAINT-9
    #[test]
    fn body_overflow_propagates_to_viewport() {
        let p = page("<!doctype html><body style='overflow:hidden;height:3000px'><div style='width:2000px;height:20px'></div>");
        assert!(!p.viewport_scrolls());
        let p = page("<!doctype html><body style='height:3000px'>");
        assert!(p.viewport_scrolls());
        // The root's own `auto` wins over the body's `hidden` and scrolls.
        let p = page("<!doctype html><html style='overflow-y:auto;overflow-x:hidden'><body style='overflow:hidden;height:3000px'>");
        assert!(p.viewport_scrolls());
        let p = page("<!doctype html><html style='overflow:scroll'><body style='height:3000px'>");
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

    // FR-LAYOUT-16
    #[test]
    fn a_fixed_width_is_limited_by_min_and_max_width_when_sizing_the_parent() {
        // Chrome 158's widths: an item with `width` and `min-width` (or
        // `max-width`) gives its shrink-to-fit or flex parent the limited
        // width. Gmail's Compose pill (a 20px ::before with min-width 56px)
        // was 20px narrower than its label.
        let p = page("<!doctype html><style>body{margin:0;font:14px Arial}\
            .z0{display:flex;width:248px}\
            .L3{display:flex;align-items:center;height:56px;padding:0 24px 0 0;min-width:96px;white-space:nowrap}\
            .L3:before{content:\"\";display:block;height:20px;width:20px;min-width:56px}\
            .k{display:inline-flex}.k>i{display:block;width:10px;min-width:40px;height:10px}\
            .m{display:inline-block}.m>i{display:block;width:10px;min-width:70px;height:10px}\
            .n{display:inline-block}.n>i{display:block;width:100px;max-width:30px;height:10px}\
            .g{display:inline-grid}.g>i{display:block;width:10px;min-width:40px;height:10px}</style>\
            <div class=z0><div class=L3 id=c>Compose</div></div><div><span class=k id=k><i></i>ab</span></div>\
            <div><span class=m id=m><i></i></span></div><div><span class=n id=n><i></i></span></div><div><span class=g id=g><i></i></span></div>\
            <script>const w = (i) => Math.round(document.getElementById(i).getBoundingClientRect().width);\
            document.title = [w('c'), w('k'), w('m'), w('n'), w('g')].join(',');</script>");
        assert_eq!(p.title(), "140,56,70,30,40");
    }

    // FR-LAYOUT-9 (sticky)
    #[test]
    fn sticky_boxes_are_hit_and_measured_where_they_are_drawn() {
        // Chrome 158's answers: on a page scrolled 1000px, a column stuck
        // at 56px, its link and an absolute box in it are hit there and
        // measured there; a header stuck in a scrolled fixed container
        // too. Facebook's left column took clicks for the feed under it.
        let mut p = page("<!doctype html><body style=\"margin:0\"><div style=\"display:flex\"><div style=\"width:200px\"><div id=s style=\"position:sticky;top:56px;height:300px;background:#eee\"><a id=l href=\"#x\" style=\"display:block;margin-top:20px;height:40px;background:#ccc\">x</a><div id=p style=\"position:absolute;top:100px;left:0;width:50px;height:30px;background:red\"></div></div></div><div id=feed style=\"width:300px;height:4000px;background:#def\"></div></div>\
            <div id=sc style=\"position:fixed;top:100px;left:600px;width:200px;height:200px;overflow:auto\"><div style=\"height:1000px\"><div id=h style=\"position:sticky;top:0;height:30px;background:#9c9\"></div></div></div>\
            <script>\
            scrollTo(0, 1000); document.getElementById('sc').scrollTop = 300;\
            const r = (i) => Math.round(document.getElementById(i).getBoundingClientRect().top);\
            const at = (x, y) => (document.elementFromPoint(x, y) || {}).id || 'none';\
            document.title = [r('s'), r('l'), r('p'), r('h'), at(50, 80), at(20, 170), at(250, 96), at(650, 110), at(650, 140)].join(',');\
            </script>\
            ");
        assert_eq!(p.title(), "56,56,156,100,l,p,feed,h,none");
        // The window's hit test: the link where it is drawn.
        p.set_viewport_scroll(0.0, 1000.0);
        let root = p.layout.root.as_ref().unwrap();
        let id = |name: &str| by_id(root, p.document(), name).and_then(|f| f.node);
        let at = |x: f32, y: f32| hit_test(root, x, y, p.viewport_scroll, p.view_size(), &p.scroll_offsets);
        assert_eq!(at(50.0, 1080.0), id("l"), "the link, stuck at 56..96");
        assert_eq!(at(20.0, 1170.0), id("p"), "the absolute box in the column");
        assert_eq!(at(650.0, 1110.0), id("h"), "the header stuck in the fixed container");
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

    // FR-FORM-1, FR-FORM-2 (expected values measured in Chrome)
    /// Script's choice of option, not the `selected` attribute, is what a
    /// form submits (HTML §4.10.21.4) and what the drop-down shows.
    #[test]
    fn a_select_submits_the_option_script_selected() {
        let html = "<!doctype html><body><form id=f><select id=s name=s><option>a</option><option selected>b</option><option>c</option></select>\
                    <select name=m multiple><option selected>x</option><option>y</option></select><select name=n><option>p</option></select></form>\
                    <script>document.getElementById('s').selectedIndex = 2; const m = document.querySelector('[name=m]'); m.options[0].selected = false; m.options[1].selected = true;\
                    document.querySelector('[name=n]').selectedIndex = -1;</script>";
        let p = Page::from_html(html, None, Viewport::new(400, 300));
        let doc = p.document();
        let id = |want: &str| doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some(want))).unwrap();
        let (form, s) = (id("f"), id("s"));
        assert_eq!(p.entry_list(form, None), [("s".to_owned(), "c".to_owned()), ("m".to_owned(), "y".to_owned())]);
        assert!(p.document().node(p.document().select_options(s)[1]).as_element().unwrap().attr("selected").is_some(), "the attribute stays");
    }

    #[test]
    fn form_controls_size_like_chrome() {
        let p = page(
            "<!doctype html><body style='margin:0;font:16px Arial'><input id=t><br><input id=s size=10><br><input id=b type=submit><br>\
             <textarea id=ta></textarea><br><select id=sel><option>One<option selected>Second option</select><input type=hidden id=h>\
             <div style='width:500px'><input id=blk style='display:block'></div><div id=line>x<input id=c type=checkbox>y</div>\
             <input id=tall value=x style='height:40px'><input id=pw type=password value=abc>",
        );
        let near = |id: &str, want: (f32, f32, f32, f32)| {
            let r = rect(&p, id);
            let ok = [(r.0, want.0), (r.1, want.1), (r.2, want.2), (r.3, want.3)].iter().all(|(a, b)| (a - b).abs() < 0.05);
            assert!(ok, "{id}: {r:?} != {want:?}");
        };
        // Chrome sizes text fields from different font metrics on macOS
        // and on Linux (where Arial is Liberation Sans): the widths of each.
        let mac = cfg!(target_os = "macos");
        let (field, small, area, select) = if mac { (153.0, 83.0, 183.0, 104.0) } else { (185.0, 105.0, 182.0, 108.0) };
        near("t", (0.0, 0.0, field, 21.0));
        near("s", (0.0, 21.0, small, 21.0));
        near("b", (0.0, 42.0, 57.5, 21.0));
        near("ta", (0.0, 63.0, area, 36.0));
        near("sel", (0.0, 103.0, select, 19.0));
        near("blk", (0.0, 122.0, field, 21.0));
        near("line", (0.0, 143.0, 800.0, 20.0));
        near("c", (12.0, 146.0, 13.0, 13.0));
        near("tall", (0.0, 163.0, field, 46.0));
        near("pw", (field, 175.5, field, 21.0));
        assert!(by_id(p.layout().root.as_ref().unwrap(), p.document(), "h").is_none(), "hidden inputs have no box");
    }

    // FR-FORM-3
    #[test]
    fn form_controls_paint_their_native_look() {
        let p = page(
            "<!doctype html><body style='margin:0'><input id=t value=''><input id=c type=checkbox checked style='margin:0'>\
             <input style='border:0;background:rgb(255,0,0)' value=''>",
        );
        let img = chrominos_gfx::Image::from_canvas(&p.render_viewport(0.0).unwrap());
        assert_eq!(img.pixel(1, 0), [0x76, 0x76, 0x76, 255], "1px native frame");
        assert_eq!(img.pixel(0, 0), [255, 255, 255, 255], "corner pixel left out");
        assert_eq!(img.pixel(1, 1), [255, 255, 255, 255], "inside the frame");
        let (cx, cy, _, _) = rect(&p, "c");
        assert_eq!(img.pixel(cx as u32 + 6, cy as u32 + 1), [0x00, 0x75, 0xff, 255], "checked checkbox accent fill");
        // An author-styled field paints its CSS background instead.
        let styled_x = cx as u32 + 13 + 5;
        assert_eq!(img.pixel(styled_x, 3), [255, 0, 0, 255]);
    }

    fn centre(p: &Page, id: &str) -> (f32, f32) {
        let (x, y, w, h) = rect(p, id);
        (x + w / 2.0, y + h / 2.0)
    }

    fn attr(p: &Page, id: &str, name: &str) -> Option<String> {
        let n =
            p.document().descendants(p.document().root()).find(|&n| p.document().node(n).as_element().and_then(|e| e.id()) == Some(id))?;
        p.document().node(n).as_element()?.attr(name).map(str::to_owned)
    }

    // FR-LAYOUT-15
    #[test]
    fn overflow_wrap_breaks_long_words_like_chrome() {
        // Measured in Chrome: tests/pages/033-overflow-wrap.html.
        let src = "<!doctype html><style>body{margin:8px;font:16px Arial}div{width:200px}</style>\
                   <div id=n>Short https://www.example.com/search?q=averyveryverylongqueryvalue&amp;x=1 tail</div>\
                   <div id=bw style='overflow-wrap:break-word'>Short https://www.example.com/search?q=averyveryverylongqueryvalue&amp;x=1 tail</div>\
                   <div id=f style='float:left;width:auto;overflow-wrap:anywhere'>anywhere_min_content</div>";
        let p = page(src);
        assert_eq!(rect(&p, "n").3, 72.0);
        assert_eq!(rect(&p, "bw").3, 90.0);
        // Shrink-to-fit uses the max-content width while it fits.
        assert!((rect(&p, "f").2 - 165.44).abs() < 0.1, "{:?}", rect(&p, "f"));
    }

    // FR-UI-13
    #[test]
    fn meta_refresh_is_parsed_like_chrome() {
        assert_eq!(parse_refresh("0;url=/x?a=1"), Some((0.0, Some("/x?a=1".into()))));
        assert_eq!(parse_refresh(" 5 ; URL = 'a b.html' trailing"), Some((5.0, Some("a b.html".into()))));
        assert_eq!(parse_refresh("3.5, http://e.com/"), Some((3.0, Some("http://e.com/".into()))));
        assert_eq!(parse_refresh("10"), Some((10.0, None)));
        assert_eq!(parse_refresh("x; url=y"), None);
        assert_eq!(parse_refresh("1 junk"), None);
        let base = Some(Url::parse("https://example.com/search?q=a").unwrap());
        let p = Page::from_html("<meta content=\"0;url=/retry?sei=1\" http-equiv=\"refresh\">", base.clone(), Viewport::new(100, 100));
        assert_eq!(p.meta_refresh(), Some((0.0, Url::parse("https://example.com/retry?sei=1").unwrap())));
        // With scripting on, <noscript> is raw text: its refresh is inert
        // (Baidu's no-JS redirect, FR-JS-1).
        let p = Page::from_html(
            "<noscript><meta content=\"0;url=/retry?sei=1\" http-equiv=\"refresh\"></noscript>",
            base,
            Viewport::new(100, 100),
        );
        assert_eq!(p.meta_refresh(), None);
    }

    // FR-FORM-4
    #[test]
    fn typing_into_the_preview_carries_over_to_the_finished_page() {
        // The preview is the document before its scripts; the finished page
        // has an element inserted before the controls by script.
        let base = Some(Url::parse("https://example.com/").unwrap());
        let form = "<form action='/s'><input name=q><input id=c type=checkbox name=c><input name=other></form>";
        let mut preview = Page::from_html(&format!("<!doctype html>{form}"), base.clone(), Viewport::new(800, 600));
        let mut page = Page::from_html(&format!("<!doctype html><input name=q value=injected>{form}"), base, Viewport::new(800, 600));
        let q = |p: &Page| {
            p.document()
                .descendants(p.document().root())
                .filter(|&n| p.document().node(n).as_element().is_some_and(|e| e.attr("name") == Some("q")))
                .last()
                .unwrap()
        };
        let rect = |p: &Page, n| crate::find_fragment(p.layout().root.as_ref().unwrap(), n).map(|f| f.border_box).unwrap();
        let r = rect(&preview, q(&preview));
        preview.click(r.x + 5.0, r.y + r.height / 2.0);
        preview.edit(EditKey::Text("hello".into()));
        preview.edit(EditKey::Left);
        let (cx, cy) = centre(&preview, "c");
        preview.click(cx, cy);
        let r = rect(&preview, q(&preview));
        preview.click(r.x + 5.0, r.y + r.height / 2.0);
        preview.edit(EditKey::End);

        page.adopt_user_state(&preview);
        let field = q(&page);
        assert_eq!(page.focused_control(), Some(field), "focus follows the same control");
        assert_eq!(page.document().node(field).as_element().unwrap().attr("value"), Some("hello"));
        assert!(attr(&page, "c", "checked").is_some());
        page.edit(EditKey::Text("!".into()));
        let PageAction::Navigate(url) = page.edit(EditKey::Enter) else { panic!("expected a navigation") };
        assert_eq!(url.query(), Some("q=hello%21&c=on&other="));
    }

    #[test]
    fn styles_inserted_by_script_after_load_apply() {
        let mut p = Page::from_html(
            "<!doctype html><button id=b>go</button><div id=t style='height:10px'></div><style>#t{width:50px}</style><script>             document.getElementById('b').onclick = () => {               const s = document.createElement('style'); s.textContent = '#t { width: 123px }'; document.body.appendChild(s);             };</script>",
            None,
            Viewport::new(800, 600),
        );
        assert_eq!(rect(&p, "t").2, 50.0);
        let (x, y) = centre(&p, "b");
        p.click(x, y);
        assert_eq!(rect(&p, "t").2, 123.0, "the new sheet applies after the click");
    }

    #[test]
    fn css_animations_run_and_stop() {
        use std::time::{Duration, Instant};
        // A spinner, as loading indicators are drawn, on a page without
        // scripts: it asks for frames, and each one paints it turned on.
        let mut p = Page::from_html(
            "<!doctype html><style>@keyframes spin { to { transform: rotate(360deg) } }\
             #s { width: 50px; height: 20px; background: red; animation: spin 1s linear infinite }</style><div id=s></div>",
            None,
            Viewport::new(800, 600),
        );
        let wake = p.script_wake().expect("a running animation wants frames");
        assert!(wake <= Instant::now() + Duration::from_millis(20), "the next frame is a frame away");
        let before = p.display_list().clone();
        std::thread::sleep(Duration::from_millis(120));
        p.poll_scripts();
        assert_ne!(*p.display_list(), before, "the spinner turned");
        let turned = p.display_list().clone();
        std::thread::sleep(Duration::from_millis(120));
        p.poll_scripts();
        assert_ne!(*p.display_list(), turned, "and keeps turning");

        // A finite one ends: its element shows its own style again, and the
        // page stops asking for frames.
        let mut p = Page::from_html(
            "<!doctype html><style>@keyframes spin { to { transform: rotate(90deg) } }\
             #s { width: 50px; height: 20px; background: red; animation: spin 0.1s }</style><div id=s></div>",
            None,
            Viewport::new(800, 600),
        );
        let still = Page::from_html(
            "<!doctype html><style>#s { width: 50px; height: 20px; background: red }</style><div id=s></div>",
            None,
            Viewport::new(800, 600),
        );
        let end = Instant::now() + Duration::from_secs(2);
        while p.script_wake().is_some() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
            p.poll_scripts();
        }
        assert!(p.script_wake().is_none(), "no frames wanted once it has ended");
        assert_eq!(p.display_list(), still.display_list(), "the element is back to its own transform");
    }

    #[test]
    fn css_animations_of_visibility_show_and_hide() {
        use std::time::{Duration, Instant};
        // Content held back by a delayed animation of no duration (as
        // claude.ai's sign-in form is): its text, and a child that says
        // nothing of its own; one that stays hidden says so.
        let mut p = Page::from_html(
            "<!doctype html><style>@keyframes show { to { visibility: visible } }\
             body { margin: 0 } div { height: 20px } #w { visibility: hidden; animation: show 0s linear .15s forwards }</style>\
             <div id=w><div id=a>text</div><div id=b style='visibility: hidden'>no</div></div>",
            None,
            Viewport::new(800, 600),
        );
        let vis = |p: &Page, id: &str| {
            let d = p.document();
            let n = d.descendants(d.root()).find(|&n| d.node(n).as_element().is_some_and(|e| e.attr("id") == Some(id))).unwrap();
            p.styles.get(n).unwrap().visibility == chrominos_css::properties::Visibility::Visible
        };
        assert!(!vis(&p, "w") && !vis(&p, "a"), "hidden through the delay");
        let hidden = p.display_list().clone();
        let end = Instant::now() + Duration::from_secs(5);
        while p.script_wake().is_some() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
            p.poll_scripts();
        }
        assert!(p.script_wake().is_none(), "nothing more to wait for");
        assert!(vis(&p, "w") && vis(&p, "a"), "shown, with what inherits it");
        assert!(!vis(&p, "b"), "not what hides itself");
        assert_ne!(*p.display_list(), hidden, "the text is drawn");
        p.update_rendering();
        assert!(vis(&p, "a"), "a later style pass keeps it");
        // One that does not fill gives the element back its own value.
        let mut p = Page::from_html(
            "<!doctype html><style>@keyframes show { from, to { visibility: visible } } #w { visibility: hidden; animation: show .1s }</style><div id=w>x</div>",
            None,
            Viewport::new(800, 600),
        );
        assert!(vis(&p, "w"), "shown from its start");
        let end = Instant::now() + Duration::from_secs(5);
        while p.script_wake().is_some() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
            p.poll_scripts();
        }
        assert!(!vis(&p, "w"), "hidden again after its end");
    }

    #[test]
    fn css_transitions_of_opacity_transform_and_visibility_run() {
        use chrominos_css::properties::Visibility;
        use std::time::{Duration, Instant};
        let mut p = Page::from_html(
            "<!doctype html><style>#s { width: 50px; height: 20px; background: red; opacity: 1; transition: opacity .4s linear, transform .4s linear, visibility .4s }\
             #s.off { opacity: 0; transform: translateX(100px); visibility: hidden }</style><div id=s></div>",
            None,
            Viewport::new(800, 600),
        );
        let node = {
            let d = p.document();
            d.descendants(d.root()).find(|&n| d.node(n).as_element().is_some_and(|e| e.attr("id") == Some("s"))).unwrap()
        };
        let drawn = |p: &Page| {
            let f = find_fragment(p.layout.root.as_ref().unwrap(), node).unwrap();
            let x = chrominos_paint::transform_matrix(f)[4];
            (f.style.opacity, x, f.style.visibility == Visibility::Visible)
        };
        let set_class = |p: &mut Page, c: &str| {
            if let chrominos_dom::NodeData::Element(e) = p.document.data_mut(node) {
                e.set_attr("class", c);
            }
            p.update_rendering();
        };
        assert_eq!(drawn(&p), (1.0, 0.0, true));
        assert!(p.script_wake().is_none(), "nothing runs before a change");

        // The change starts all three from where they were.
        set_class(&mut p, "off");
        let (o, x, v) = drawn(&p);
        assert!(o > 0.95 && x < 5.0 && v, "it starts from the old values: {o} {x} {v}");
        assert!(p.script_wake().is_some(), "and asks for frames");
        std::thread::sleep(Duration::from_millis(200));
        p.poll_scripts();
        let (o, x, v) = drawn(&p);
        assert!((0.2..0.8).contains(&o) && (20.0..80.0).contains(&x), "half-way: {o} {x}");
        assert!(v, "hiding waits for the end of a visibility transition");

        // Changed back half-way: from where it is, not from either end.
        set_class(&mut p, "");
        let (o2, x2, _) = drawn(&p);
        assert!((o2 - o).abs() < 0.15 && (x2 - x).abs() < 15.0, "retargeted from the current value: {o2} {x2}");
        let end = Instant::now() + Duration::from_secs(3);
        while p.script_wake().is_some() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
            p.poll_scripts();
        }
        assert!(p.script_wake().is_none(), "it ends");
        assert_eq!(drawn(&p), (1.0, 0.0, true), "at the new values");

        // To the end: hidden once it is over.
        set_class(&mut p, "off");
        let end = Instant::now() + Duration::from_secs(3);
        while p.script_wake().is_some() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
            p.poll_scripts();
        }
        let (o, x, v) = drawn(&p);
        assert!(o == 0.0 && (x - 100.0).abs() < 0.01 && !v, "ended at the new values: {o} {x} {v}");

        // Without a transition the value changes at once.
        let mut q = Page::from_html(
            "<!doctype html><style>#s { width: 50px; height: 20px; opacity: 1 } #s.off { opacity: 0 }</style><div id=s></div>",
            None,
            Viewport::new(800, 600),
        );
        let n = {
            let d = q.document();
            d.descendants(d.root()).find(|&n| d.node(n).as_element().is_some_and(|e| e.attr("id") == Some("s"))).unwrap()
        };
        if let chrominos_dom::NodeData::Element(e) = q.document.data_mut(n) {
            e.set_attr("class", "off");
        }
        q.update_rendering();
        assert_eq!(find_fragment(q.layout.root.as_ref().unwrap(), n).unwrap().style.opacity, 0.0);
        assert!(q.script_wake().is_none());
    }

    /// Polls `p` until `done(p)` or 10 s pass (frames load on threads).
    fn poll_until(p: &mut Page, done: impl Fn(&Page) -> bool) {
        poll_until_for(p, 10, done);
    }

    /// [`poll_until`] with a longer deadline, for what plays in real time:
    /// on a loaded machine (the whole workspace testing in parallel) a
    /// clip's decoding and clock take longer than the default allows.
    fn poll_until_for(p: &mut Page, secs: u64, done: impl Fn(&Page) -> bool) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
        while !done(p) && std::time::Instant::now() < end {
            p.poll_scripts();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn iframes_paint_click_and_message() {
        // The framed page: green, a button that messages the parent, and a
        // listener that answers the parent's messages.
        let inner = "<body style='margin:0;background:rgb(0,128,0)'><button id=b style='width:100px;height:40px'>x</button><script>\
            document.getElementById('b').onclick = () => parent.postMessage({clicked: true}, '*');\
            addEventListener('message', e => { if (e.data === 'ping' && e.source === parent) parent.postMessage('pong:' + e.origin, '*'); });\
            parent.postMessage('ready', '*');\
            </script>";
        let src = format!("data:text/html,{}", inner.replace('%', "%25").replace('#', "%23").replace('\'', "%27").replace(' ', "%20"));
        let html = format!(
            "<!doctype html><body style='margin:0'><iframe id=f frameborder=0 width=200 height=100 src=\"{src}\"></iframe><script>\
             const f = document.getElementById('f');\
             addEventListener('message', e => {{\
               document.title += (typeof e.data === 'object' ? 'clicked' : e.data) + ';';\
               if (e.data === 'ready' && e.source === f.contentWindow) f.contentWindow.postMessage('ping', '*');\
             }});\
             f.onload = () => {{ document.title += 'load;'; }};\
             </script>"
        );
        let mut p = Page::from_html(&html, Some(Url::parse("https://parent.test/").unwrap()), Viewport::new(400, 300));
        assert_eq!(rect(&p, "f"), (0.0, 0.0, 200.0, 100.0), "the iframe's own box, no border");
        poll_until(&mut p, |p| pixel_at(p, 0.0, 150, 80) == [0, 128, 0, 255]);
        assert_eq!(pixel_at(&p, 0.0, 150, 80), [0, 128, 0, 255], "the framed page paints into the frame");
        assert_eq!(pixel_at(&p, 0.0, 250, 80), [255, 255, 255, 255], "and only there");
        poll_until(&mut p, |p| p.title().contains("pong"));
        assert_eq!(p.title(), "ready;load;pong:https://parent.test;", "frame → parent, the iframe's load event, parent → frame → parent");
        p.click(50.0, 20.0);
        poll_until(&mut p, |p| p.title().contains("clicked"));
        assert!(p.title().ends_with("clicked;"), "a click in the frame runs the frame's handler: {}", p.title());
    }

    #[test]
    fn links_go_where_their_target_says() {
        // HTML §7.3.1.7: in a frame, `_top` and `_parent` load the page
        // above (here the tab), `_blank` a new tab; a page's link naming
        // its frame loads there. Google's account menu signs out through a
        // `_top` link, which loaded Gmail inside the menu's frame.
        let enc =
            |h: &str| format!("data:text/html,{}", h.replace('%', "%25").replace('#', "%23").replace('\'', "%27").replace(' ', "%20"));
        let inner = enc(
            "<body style='margin:0'><a style='display:block;height:30px' target=_top href='https://x.test/top'>t</a>\
             <a style='display:block;height:30px' target=_parent href='https://x.test/parent'>p</a>\
             <a style='display:block;height:30px' target=_blank href='https://x.test/blank'>b</a>\
             <script>parent.postMessage(location.protocol, '*')</script>",
        );
        let named = enc("<script>parent.postMessage('named ' + location.protocol, '*')</script>");
        let html = format!(
            "<!doctype html><body style='margin:0'><iframe name=f frameborder=0 width=200 height=100 src=\"{inner}\"></iframe>\
             <a id=n style='display:block;height:30px' target=f href=\"{named}\">n</a>\
             <a id=b style='display:block;height:30px' target=_blank href='https://x.test/new'>b</a>\
             <script>addEventListener('message', (e) => {{ document.title = e.data; }});</script>"
        );
        let mut p = Page::from_html(&html, Some(Url::parse("https://parent.test/").unwrap()), Viewport::new(400, 300));
        poll_until(&mut p, |p| p.title() == "data:");
        let url = |s: &str| Url::parse(s).unwrap();
        assert_eq!(p.click(50.0, 15.0), PageAction::Navigate(url("https://x.test/top")), "_top: the tab");
        assert_eq!(p.click(50.0, 45.0), PageAction::Navigate(url("https://x.test/parent")), "_parent: here the tab too");
        assert_eq!(p.click(50.0, 75.0), PageAction::OpenTab(url("https://x.test/blank")), "_blank in the frame: a new tab");
        let (_, top, ..) = rect(&p, "b");
        assert_eq!(p.click(50.0, top + 15.0), PageAction::OpenTab(url("https://x.test/new")), "_blank on the page: a new tab");
        let (_, top, ..) = rect(&p, "n");
        assert!(!p.click(50.0, top + 15.0).navigates(), "a link naming the frame does not leave the page");
        poll_until(&mut p, |p| p.title().starts_with("named"));
        assert_eq!(p.title(), "named data:", "and loads in the frame");
    }

    #[test]
    fn sibling_frames_find_each_other_by_name() {
        let enc =
            |h: &str| format!("data:text/html,{}", h.replace('%', "%25").replace('#', "%23").replace('\'', "%27").replace(' ', "%20"));
        let a = enc(
            "<script>addEventListener('message', e => { if (e.source === parent.frames.b) parent.postMessage(name + ' got ' + e.data, '*'); });</script>",
        );
        // A message to a frame whose document has not loaded is lost (as in
        // Chrome, where it reaches the initial about:blank document), and
        // the frames load in parallel: `b` sends until `a` has answered.
        let b = enc("<script>setInterval(() => parent.frames.a.postMessage('hi from ' + name, '*'), 200);</script>");
        let html = format!(
            "<!doctype html><iframe name=a src=\"{a}\"></iframe><iframe name=b src=\"{b}\"></iframe><script>addEventListener('message', e => {{ document.title = e.data; }});</script>"
        );
        let mut p = Page::from_html(&html, Some(Url::parse("https://parent.test/").unwrap()), Viewport::new(800, 300));
        poll_until(&mut p, |p| !p.title().is_empty());
        assert_eq!(p.title(), "a got hi from b");
    }

    #[test]
    fn a_frame_hears_from_a_worker_it_started_while_loading() {
        // reCAPTCHA's anchor: the worker starts during the frame's load,
        // with no timers pending, and posts a port to the frame at once.
        let enc = |h: &str| {
            format!(
                "data:text/html,{}",
                h.replace('%', "%25").replace('#', "%23").replace('\'', "%27").replace(' ', "%20").replace('"', "%22")
            )
        };
        let worker = "data:text/javascript,const c=new MessageChannel();postMessage('setup',[c.port2]);c.port1.onmessage=e=>c.port1.postMessage(e.data+'!')";
        let frame = enc(&format!(
            "<script>const w = new Worker(\"{worker}\"); w.onmessage = e => {{ const p = e.ports[0]; p.onmessage = m => parent.postMessage(e.data + ' ' + m.data, '*'); p.postMessage('hi'); }};</script>"
        ));
        let html = format!(
            "<!doctype html><iframe src=\"{frame}\"></iframe><script>addEventListener('message', e => {{ document.title = e.data; }});</script>"
        );
        let mut p = Page::from_html(&html, Some(Url::parse("https://parent.test/").unwrap()), Viewport::new(800, 300));
        poll_until(&mut p, |p| !p.title().is_empty());
        assert_eq!(p.title(), "setup hi!");
    }

    #[test]
    fn loaded_frames_and_mail_wake_the_page_as_the_shell_polls_it() {
        // The shell polls a page only when `script_wake()` is at or before
        // an `Instant` it took first; pending mail (here a parent's reply on
        // a port a frame handed over) must count as due, or the frame never
        // hears it (Google's reCAPTCHA waited seconds for such replies).
        let enc =
            |h: &str| format!("data:text/html,{}", h.replace('%', "%25").replace('#', "%23").replace('\'', "%27").replace(' ', "%20"));
        let frame = enc(
            "<script>const c = new MessageChannel(); c.port1.onmessage = e => parent.postMessage('frame got ' + e.data, '*'); parent.postMessage('port', '*', [c.port2]);</script>",
        );
        let html = format!(
            "<!doctype html><iframe src=\"{frame}\"></iframe><script>addEventListener('message', e => {{\
               if (e.ports[0]) e.ports[0].postMessage('reply'); else document.title = e.data; }});</script>"
        );
        let mut p = Page::from_html(&html, Some(Url::parse("https://parent.test/").unwrap()), Viewport::new(800, 300));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while p.title().is_empty() && std::time::Instant::now() < end {
            let now = std::time::Instant::now();
            if p.script_wake().is_some_and(|t| t <= now) {
                p.poll_scripts();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(p.title(), "frame got reply");
    }

    /// `<a download>` (HTML §4.6.5) downloads a link to the page's own
    /// origin, named by the attribute; Chrome ignores it on other origins,
    /// as for a script's `click()`.
    #[test]
    fn links_with_download_attributes_download() {
        let html = "<!doctype html><style>a{display:block;height:20px}</style>\
            <a id=named href=/r.zip download=' q3.zip '>a</a><a id=bare href=/r.zip download>b</a>\
            <a id=other href=https://elsewhere.test/r.zip download=x.zip>c</a><a id=plain href=/p>d</a>";
        let base = Url::parse("https://site.test/dir/").unwrap();
        let mut p = Page::from_html(html, Some(base.clone()), Viewport::new(400, 200));
        let at = |p: &Page, id| centre(p, id);
        let r = Url::parse("https://site.test/r.zip").unwrap();
        let (x, y) = at(&p, "named");
        assert_eq!(p.click(x, y), PageAction::Download { url: r.clone(), name: Some("q3.zip".into()) });
        let (x, y) = at(&p, "bare");
        assert_eq!(p.click(x, y), PageAction::Download { url: r.clone(), name: None });
        let (x, y) = at(&p, "other");
        assert_eq!(p.click(x, y), PageAction::Navigate(Url::parse("https://elsewhere.test/r.zip").unwrap()));
        let (x, y) = at(&p, "plain");
        assert_eq!(p.click(x, y), PageAction::Navigate(Url::parse("https://site.test/p").unwrap()));

        // A script's click() on such a link.
        let scripted = format!("{html}<div id=go style=height:20px onclick=\"document.getElementById('bare').click()\">e</div><script>0</script>");
        let mut p = Page::from_html(&scripted, Some(base), Viewport::new(400, 200));
        let (x, y) = at(&p, "go");
        let action = p.click(x, y);
        assert_eq!(action, PageAction::Download { url: r, name: None });
    }

    /// A `position: fixed` box stays in the viewport, so on a scrolled page
    /// it is hit at the viewport's point (Facebook's top bar could not be
    /// clicked once the feed had scrolled).
    #[test]
    fn a_fixed_box_is_hit_on_a_scrolled_page() {
        let mut p = Page::from_html(
            "<!doctype html><body style='margin:0'>\
             <div><a id=l href='https://elsewhere.test/' style='position:fixed;top:0;right:0;width:40px;height:40px;z-index:3'>menu</a></div>\
             <div style='position:relative;height:9000px'>content</div>",
            Some(Url::parse("https://page.test/").unwrap()),
            Viewport::new(400, 300),
        );
        p.set_viewport_scroll(0.0, 3000.0);
        assert_eq!(p.click(380.0, 3020.0), PageAction::Navigate(Url::parse("https://elsewhere.test/").unwrap()));
        assert!(!matches!(p.click(380.0, 20.0), PageAction::Navigate(_)), "it is not where it was laid out");
    }

    #[test]
    fn handler_attributes_in_markup_run() {
        // `<body onload>` is the window's load handler; `onclick` in markup
        // runs on a user click, before listeners added later, and
        // `return false` cancels the link's navigation.
        let mut p = Page::from_html(
            "<!doctype html><body onload=\"document.title += 'load;'\" style='margin:0'>\
             <button id=b style='display:block;width:100px;height:40px' onclick=\"document.title += 'attr:' + this.id + ';'\">x</button>\
             <a id=l href='https://elsewhere.test/' style='display:block;width:100px;height:40px' onclick='return false'>go</a>\
             <script>document.getElementById('b').addEventListener('click', () => { document.title += 'listener;'; });</script>",
            Some(Url::parse("https://page.test/").unwrap()),
            Viewport::new(400, 300),
        );
        assert_eq!(p.title(), "load;");
        let (x, y) = centre(&p, "b");
        p.click(x, y);
        assert_eq!(p.title(), "load;attr:b;listener;");
        let (x, y) = centre(&p, "l");
        assert!(!matches!(p.click(x, y), PageAction::Navigate(_)), "onclick='return false' cancels the navigation");
    }

    #[test]
    fn drags_reach_the_frame_they_began_in_and_hover_follows_the_pointer() {
        // FR-INPUT-1: Taobao's "slide to verify" bar lives in a frame and
        // needs a press, moves with the button down (which may leave the
        // frame's box) and a release, as separate events.
        let enc = |h: &str| {
            format!(
                "data:text/html,{}",
                h.replace('%', "%25").replace('#', "%23").replace('\'', "%27").replace(' ', "%20").replace('"', "%22")
            )
        };
        let frame = enc(concat!(
            "<body style='margin:0'><div id=h style='width:50px;height:50px'></div><script>",
            "const log = (s) => parent.postMessage(s, '*');",
            "const h = document.getElementById('h');",
            "h.onmousedown = (e) => log('down:' + e.clientX);",
            "addEventListener('mousemove', (e) => { if (e.buttons) log('drag:' + e.clientX); });",
            "addEventListener('mouseup', (e) => log('up:' + e.clientX));",
            "h.onmouseenter = () => log('enter');",
            "document.documentElement.onmouseleave = () => log('left');",
            "log('ready');</script>",
        ));
        // The frame's messages and the parent's own events, logged apart
        // (messages arrive after the parent's events of the same moment).
        let html = format!(
            "<!doctype html><body style='margin:0'>\
             <iframe frameborder=0 style='position:absolute;left:100px;top:0;width:200px;height:100px' src=\"{frame}\"></iframe>\
             <div id=o style='position:absolute;left:0;top:200px;width:50px;height:50px'></div>\
             <script>let n = '', m = ''; const show = () => {{ document.title = n + '|' + m; }};\
             addEventListener('message', (e) => {{ n += e.data + ';'; show(); }});\
             document.getElementById('o').onmouseover = () => {{ m += 'over-o;'; show(); }};</script>"
        );
        let mut p = Page::from_html(&html, Some(Url::parse("https://parent.test/").unwrap()), Viewport::new(800, 400));
        poll_until(&mut p, |p| p.title() == "ready;|");
        p.pointer_move(110.0, 10.0, 0); // into the frame, over #h
        p.pointer_down(110.0, 10.0);
        p.pointer_move(250.0, 10.0, 1); // still in the frame
        p.pointer_move(400.0, 10.0, 1); // outside the frame's box: still the frame's
        p.pointer_up(420.0, 10.0);
        p.pointer_move(10.0, 210.0, 0); // back in the parent, over #o
        poll_until(&mut p, |p| p.title().contains("left"));
        assert_eq!(p.title(), "ready;enter;down:10;drag:150;drag:300;up:320;left;|over-o;");
    }

    #[test]
    fn images_scripts_insert_after_load_are_painted() {
        // FR-JS-15: reCAPTCHA's challenge tiles are <img>s inserted after
        // load, each a sprite sized 300% (or 400%) of a clipping box and
        // shifted by percentages of it (CSS 2 §9.3.2: `top` resolves
        // against the containing block's height); the engine only painted
        // the images it loaded with the page. The image is 3×3 cells:
        // red green blue / yellow cyan magenta / black grey orange.
        let rgb = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAMAAAADCAIAAADZSiLoAAAAHElEQVR4nCWHQQ4AAAhAPN3PVeuAIeBp0+oONRmv9gv3yzFsagAAAABJRU5ErkJggg==";
        let tile = |pos: &str, shift: &str| {
            format!(
                "<div style='width:30px;height:30px;overflow:hidden;position:relative;float:left'><img src='{rgb}' style='position:{pos};width:300%;height:300%;{shift}'></div>"
            )
        };
        let tiles =
            [tile("relative", "top:-100%;left:-100%"), tile("absolute", "top:-100%;left:-200%"), tile("absolute", "top:-200%;left:0")]
                .concat();
        let html = format!(
            "<!doctype html><body style='margin:0'><div id=t></div><script>\
             setTimeout(() => {{ document.getElementById('t').innerHTML = \"{tiles}\"; }}, 0);\
             </script>"
        );
        let mut p = Page::from_html(&html, Some(Url::parse("https://page.test/").unwrap()), Viewport::new(200, 100));
        let deadline = Instant::now() + Duration::from_secs(5);
        while pixel_at(&p, 0.0, 15, 15) == [255, 255, 255, 255] && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            p.poll_scripts();
        }
        let near = |x: u32, want: [u8; 3]| {
            let [r, g, b, _] = pixel_at(&p, 0.0, x, 15);
            assert!(
                (i16::from(r) - i16::from(want[0])).abs() < 20
                    && (i16::from(g) - i16::from(want[1])).abs() < 20
                    && (i16::from(b) - i16::from(want[2])).abs() < 20,
                "tile at x={x}: {r},{g},{b}, want {want:?} (smoothed when scaled)"
            );
        };
        near(15, [0, 255, 255]); // relative, up 1 and left 1: the centre (cyan)
        near(45, [255, 0, 255]); // absolute, up 1 and left 2: magenta
        near(75, [0, 0, 0]); // absolute, up 2: black
        assert_eq!(pixel_at(&p, 0.0, 105, 15), [255, 255, 255, 255], "the rest is clipped");
    }

    #[test]
    fn svg_images_scripts_load_have_their_own_size() {
        // FR-JS-15: YouTube's logo is an SVG <img> its script loads; SVG
        // reached script's decoder, which reads raster formats only, so
        // the image fired `error` and stayed hidden. It loads, with the
        // SVG's own size as its natural size (its pixels are drawn at three
        // times that to stay sharp), lays out at that size, and draws at
        // it on a canvas.
        let svg = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='40' height='20'%3E\
                   %3Crect width='40' height='20' fill='red'/%3E%3C/svg%3E";
        let html = format!(
            "<!doctype html><body style='margin:0'><div id=t style='line-height:0'></div><script>\
             const i = document.createElement('img');\
             i.onerror = () => {{ document.title = 'error'; }};\
             i.onload = () => {{\
               const c = document.createElement('canvas'); c.width = 60; c.height = 30;\
               const x = c.getContext('2d'); x.drawImage(i, 0, 0);\
               const at = (px, py) => x.getImageData(px, py, 1, 1).data[3];\
               document.title = 'load ' + i.naturalWidth + 'x' + i.naturalHeight + ' canvas ' + at(39, 19) + ',' + at(41, 10) + ',' + at(20, 21);\
             }};\
             i.src = \"{svg}\"; document.getElementById('t').append(i);\
             </script>"
        );
        let mut p = Page::from_html(&html, Some(Url::parse("https://page.test/").unwrap()), Viewport::new(200, 100));
        poll_until(&mut p, |p| p.title().starts_with("load") || p.title() == "error");
        assert_eq!(p.title(), "load 40x20 canvas 255,0,0", "loads at its own size, and draws at it");
        let deadline = Instant::now() + Duration::from_secs(5);
        while pixel_at(&p, 0.0, 20, 10) == [255, 255, 255, 255] && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            p.poll_scripts();
        }
        assert_eq!(pixel_at(&p, 0.0, 20, 10)[..3], [255, 0, 0], "painted");
        assert_eq!(pixel_at(&p, 0.0, 38, 18)[..3], [255, 0, 0], "to its edge");
        assert_eq!(pixel_at(&p, 0.0, 45, 10), [255, 255, 255, 255], "40 px wide, not three times that");
        assert_eq!(pixel_at(&p, 0.0, 20, 25), [255, 255, 255, 255], "20 px high");
    }

    #[test]
    fn scripts_measure_against_the_scrolled_viewport() {
        // FR-JS-5: after the user scrolls the window (the shell tells the
        // page) and a container, client boxes move and fixed ones do not;
        // offset* stay where layout put them; pointer events carry client
        // coordinates and pageY adds the scroll back.
        let html = "<!doctype html><body style='margin:0'>\
            <div id=s style='height:100px;overflow:hidden'><div style='height:500px'></div><div id=in style='height:10px'></div></div>\
            <div id=fx style='position:fixed;top:5px;height:10px;width:10px'></div>\
            <div style='height:2000px'></div>\
            <script>document.addEventListener('click', (e) => {\
              const top = (id) => document.getElementById(id).getBoundingClientRect().top;\
              const s = document.getElementById('s');\
              document.title = [scrollY, s.scrollTop, top('in'), top('fx'), document.getElementById('in').offsetTop, e.clientY, e.pageY].join(',');\
            });</script>";
        let mut p = page(html);
        let s = by_id(p.layout().root.as_ref().unwrap(), p.document(), "s").and_then(|f| f.node).unwrap();
        assert!(p.set_scroll_offset(s, 0.0, 30.0));
        p.set_viewport_scroll(0.0, 100.0);
        p.click(20.0, 150.0); // document coordinates: 50 px below the viewport's top
        assert_eq!(p.title(), "100,30,370,5,500,50,150");
    }

    #[test]
    fn overlapping_frames_paint_in_stacking_order() {
        // reCAPTCHA's challenge (z-index: 2000000000, early in its own
        // container) overlaps its checkbox frame: frames were painted in
        // hash-map order, so the checkbox could cover the challenge.
        let frame = |color: &str| format!("data:text/html,<body style='margin:0;background:{color}'>");
        let html = format!(
            "<!doctype html><body style='margin:0'>\
             <div style='position:absolute;z-index:5;left:0;top:0'><iframe id=top frameborder=0 width=100 height=100 src=\"{}\"></iframe></div>\
             <iframe id=under frameborder=0 width=100 height=100 src=\"{}\"></iframe>\
             <iframe id=right frameborder=0 width=100 height=100 src=\"{}\"></iframe>",
            frame("rgb(0,128,0)"),
            frame("rgb(255,0,0)"),
            frame("rgb(0,0,255)")
        );
        let mut p = Page::from_html(&html, Some(Url::parse("https://parent.test/").unwrap()), Viewport::new(400, 200));
        poll_until(&mut p, |p| pixel_at(p, 0.0, 150, 50) == [0, 0, 255, 255] && pixel_at(p, 0.0, 50, 50) != [255, 255, 255, 255]);
        for _ in 0..20 {
            assert_eq!(pixel_at(&p, 0.0, 50, 50), [0, 128, 0, 255], "the stacked frame is painted over the one in flow");
            p.poll_scripts();
        }
        assert!(
            matches!(p.frame_at(50.0, 50.0), Some((n, _, _)) if p.document().node(n).as_element().and_then(|e| e.attr("id")) == Some("top")),
            "and takes the pointer"
        );
    }

    #[test]
    fn observers_report_sizes_and_intersections_with_any_root() {
        // YouTube observes with `root: document`: the check threw ("not a
        // function", a Document has no getBoundingClientRect) on every
        // frame, so nothing was ever reported.
        let html = "<!doctype html><body style='margin:0'><div id=a style='width:100px;height:50px'></div>\
            <div id=b style='margin-top:2000px;height:10px'></div><script>\
            const seen = [];\
            const a = document.getElementById('a'), b = document.getElementById('b');\
            const io = (root) => new IntersectionObserver(es => es.forEach(e => seen.push((e.target.id) + (root ? 'd' : 'v') + ':' + e.isIntersecting)), {root});\
            for (const root of [null, document]) { const o = io(root); o.observe(a); o.observe(b); }\
            new ResizeObserver(es => seen.push('size:' + es[0].contentRect.width)).observe(a);\
            setTimeout(() => { document.title = seen.sort().join(' '); }, 100);\
            </script>";
        let mut p = Page::from_html(html, None, Viewport::new(400, 300));
        poll_until(&mut p, |p| !p.title().is_empty());
        assert_eq!(p.title(), "ad:true av:true bd:false bv:false size:100");
    }

    #[test]
    fn videos_play_their_frames_and_fire_media_events() {
        // FR-MEDIA-2: the test clip's frame n is drawn with red n·255/59 and
        // n in binary along the top band; 60 frames at 30 fps.
        let clip = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/pages/assets/frames-320x240-high.mp4")
            .canonicalize()
            .unwrap();
        let html = format!(
            "<!doctype html><body style='margin:0'><video id=v src='{}' muted autoplay></video><script>\
             const v = document.getElementById('v'); const log = [];\
             for (const t of ['loadstart','durationchange','resize','loadedmetadata','progress','suspend','loadeddata','canplay','canplaythrough','play','playing','pause','seeking','seeked','ended'])\
               v.addEventListener(t, () => {{ if (!log.includes(t)) log.push(t); document.title = log.join(' '); }});\
             let clicks = 0;\
             v.addEventListener('click', () => {{\
               if (clicks++ === 0) {{ v.addEventListener('seeked', () => {{ document.title = 'at start'; }}, {{ once: true }}); v.currentTime = 0; }}\
               else {{ v.playbackRate = 0.5; v.play(); }}\
             }});\
             </script>",
            Url::from_file_path(&clip).unwrap()
        );
        let mut p = Page::from_html(&html, Some(Url::from_file_path(&clip).unwrap()), Viewport::new(400, 300));
        assert_eq!(rect(&p, "v"), (0.0, 0.0, 320.0, 240.0), "the video's own size");
        let red = |p: &Page| pixel_at(p, 0.0, 160, 200)[0];
        poll_until_for(&mut p, 60, |p| p.title().contains("ended"));
        assert_eq!(
            p.title(),
            "loadstart durationchange resize loadedmetadata progress suspend loadeddata canplay play playing canplaythrough pause ended",
            "Chrome's order for a muted autoplay video (recorded from Chrome up to canplaythrough), then the end (HTML §4.8.11.8)"
        );
        // The frame number along the top band (8 blocks of 40 px).
        let number = |p: &Page| (0..8).fold(0, |n, bit| (n << 1) | u32::from(pixel_at(p, 0.0, bit * 40 + 20, 30)[0] > 128));
        assert_eq!(number(&p), 59, "the last frame shows at the end");
        // Back to the first frame (paused, so no race with the clock),
        // then playing again: the frames advance. Half speed leaves time
        // to see it on a loaded machine.
        p.click(160.0, 120.0);
        poll_until_for(&mut p, 60, |p| p.title() == "at start" && red(p) < 100);
        let start = red(&p);
        p.click(160.0, 120.0);
        poll_until_for(&mut p, 60, |p| red(p) > start.saturating_add(80));
        let later = red(&p);
        assert!(later > start + 80, "the frames advance as it plays: red {start} then {later}");
    }

    /// A playing video in a framed page is drawn in place even where the
    /// window shows the page's own videos through layers: those layers
    /// are the page's, and a hole for a frame's video showed nothing.
    #[test]
    fn a_video_in_a_frame_is_drawn_where_videos_are_left_as_holes() {
        let clip = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/pages/assets/frames-320x240-high.mp4")
            .canonicalize()
            .unwrap();
        let dir = std::env::temp_dir().join(format!("chrominos-framed-video-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let inner = dir.join("inner.html");
        std::fs::write(
            &inner,
            format!(
                "<!doctype html><body style='margin:0'><video id=v src='{}' muted autoplay></video>                 <script>document.getElementById('v').addEventListener('ended', () => parent.postMessage('ended', '*'));</script>",
                Url::from_file_path(&clip).unwrap()
            ),
        )
        .unwrap();
        let html = format!(
            "<!doctype html><body style='margin:0'><iframe frameborder=0 width=320 height=240 src='{}'></iframe>             <script>addEventListener('message', (e) => {{ document.title = e.data; }});</script>",
            Url::from_file_path(&inner).unwrap()
        );
        let mut p = Page::from_html(&html, Some(Url::from_file_path(&inner).unwrap()), Viewport::new(400, 300));
        poll_until_for(&mut p, 60, |p| p.title() == "ended");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(p.title(), "ended");
        let mut canvas = Canvas::new(400, 300).unwrap();
        canvas.clear(chrominos_gfx::Color::WHITE);
        canvas.set_video_holes(true);
        p.paint_into(&mut canvas, 0.0, 0.0, 0.0);
        assert!(canvas.take_video_holes().is_empty(), "no hole for a frame's video");
        assert!(canvas.video_holes(), "holes are still left for the page's own videos");
        // The clip's last frame: red 255 in its lower part.
        let px = chrominos_gfx::Image::from_canvas(&canvas).pixel(160, 200);
        assert!(px[3] == 255 && px[0] > 200, "the frame's picture, not a hole: {px:?}");
    }

    /// What a streaming site asks before choosing a format: 1080p at 60
    /// frames a second plays (VideoToolbox decodes, a layer shows it);
    /// more does not.
    #[test]
    #[cfg(target_os = "macos")]
    fn sites_are_told_which_formats_play() {
        let html = "<!doctype html><body><script>\
             const t = (s) => +MediaSource.isTypeSupported(s);\
             const v = (framerate, width) => ({ type: 'media-source', video: { contentType: 'video/mp4; codecs=\"avc1.640028\"', width, height: width * 9 / 16, bitrate: 5e6, framerate } });\
             Promise.all([v(60, 1920), v(61, 1920), v(30, 3840)].map((c) => navigator.mediaCapabilities.decodingInfo(c))).then((r) => {\
               document.title = [t('video/mp4; codecs=\"avc1.64002a\"; width=1920; height=1080; framerate=60'), t('video/mp4; codecs=\"avc1.64002a\"; framerate=61'),\
                 r.map((i) => +i.supported + '' + +i.smooth).join(' '), navigator.mediaCapabilities instanceof MediaCapabilities,\
                 t('video/mp4; codecs=\"av01.0.08M.08\"'), t('video/mp4; codecs=\"av01.0.09M.10.0.110.01.01.01.0\"'),\
                 t('video/mp4; codecs=\"av01.0.09M.10.0.110.09.16.09.0\"'), t('video/mp4; codecs=\"av01.1.08M.08\"'),\
                 document.createElement('video').canPlayType('video/mp4; codecs=\"av01.0.05M.08, mp4a.40.2\"') || '-'].join(',');\
             });\
             </script>";
        let mut p = Page::from_html(html, Some(Url::parse("https://video.test/").unwrap()), Viewport::new(200, 100));
        poll_until(&mut p, |p| p.title().contains(','));
        // As Chrome answers: the codec decides; `width`, `height`,
        // `framerate` and the like are not checked. AV1 where the hardware
        // decodes it (Apple M3 and later), Main profile only.
        let av1 = if chrominos_media::av1_supported() { "1,1,1,0,probably" } else { "0,0,0,0,-" };
        assert_eq!(p.title(), format!("1,1,11 11 11,true,{av1}"));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn av1_media_sources_play() {
        // FR-MEDIA-5: Chromium's fragmented AV1 test clip (`bear-av1.mp4`),
        // appended as YouTube appends AV1 segments. Only where the
        // hardware decodes AV1 (ADR-0039).
        if !chrominos_media::av1_supported() {
            return;
        }
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets").canonicalize().unwrap();
        let base = Url::from_file_path(dir.join("x.html")).unwrap();
        let hex = std::fs::read(dir.join("bear-av1.mp4")).unwrap().iter().map(|b| format!("{b:02x}")).collect::<String>();
        let html = "<!doctype html><body style='margin:0'><video id=v muted autoplay></video><script>\
             const v = document.getElementById('v'); const log = [];\
             const note = (t) => { if (!log.includes(t)) log.push(t); document.title = log.join(' '); };\
             v.addEventListener('ended', () => note('ended:' + v.videoWidth + 'x' + v.videoHeight + ':' + (v.getVideoPlaybackQuality().totalVideoFrames > 10)));\
             v.addEventListener('error', () => note('error ' + (v.error && v.error.message)));\
             const ms = new MediaSource(); v.src = URL.createObjectURL(ms);\
             ms.addEventListener('sourceopen', () => {\
               const sb = ms.addSourceBuffer('video/mp4; codecs=\"av01.0.04M.08\"');\
               const data = new Uint8Array('HEX'.match(/../g).map((h) => parseInt(h, 16)));\
               sb.addEventListener('updateend', () => { note('buffered:' + sb.buffered.end(0).toFixed(1)); ms.endOfStream(); }, { once: true });\
               sb.appendBuffer(data);\
             });\
             </script>";
        let mut p = Page::from_html(&html.replace("HEX", &hex), Some(base), Viewport::new(400, 300));
        poll_until_for(&mut p, 60, |p| p.title().contains("ended") || p.title().contains("error"));
        assert!(p.title().starts_with("buffered:") && p.title().ends_with(":true") && !p.title().contains("ended:0x0"), "{}", p.title());
    }

    #[test]
    fn media_sources_play_appended_segments() {
        // FR-MEDIA-4: the fragmented test clip (`write_fragmented_assets`),
        // fetched and appended by script as a streaming site does.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets").canonicalize().unwrap();
        let base = Url::from_file_path(dir.join("x.html")).unwrap();
        let hex = |name: &str| std::fs::read(dir.join(name)).unwrap().iter().map(|b| format!("{b:02x}")).collect::<String>();
        let html = "<!doctype html><body style='margin:0'><video id=v muted autoplay></video><script>\
             const files = { video: 'VIDEO', audio: 'AUDIO' };\
             const v = document.getElementById('v'); const log = [];\
             const note = (t) => { if (!log.includes(t)) log.push(t); document.title = log.join(' '); };\
             for (const t of ['loadedmetadata','loadeddata','canplay','playing','ended','error']) v.addEventListener(t, () => note(t));\
             const types = ['video/mp4; codecs=\"avc1.640028\"', 'audio/mp4; codecs=\"mp4a.40.2\"', 'video/webm; codecs=\"vp9\"', 'video/mp4; codecs=\"avc1.640033\"; width=3840; height=2160', 'video/mp4; codecs=\"av01.0.08M.08\"'];\
             note('types:' + types.map((t) => +MediaSource.isTypeSupported(t)).join(''));\
             const ms = new MediaSource();\
             note('state:' + ms.readyState + ':' + ms.duration);\
             v.src = URL.createObjectURL(ms);\
             ms.addEventListener('sourceended', () => note('sourceended:' + ms.duration.toFixed(1)));\
             ms.addEventListener('sourceopen', async () => {\
               note('sourceopen:' + ms.readyState + ':' + ms.sourceBuffers.length);\
               const sb = ms.addSourceBuffer(types[0]);\
               const sa = ms.addSourceBuffer(types[1]);\
               note('buffers:' + ms.sourceBuffers.length + ':' + (ms.sourceBuffers[0] === sb) + ':' + sb.mode + ':' + sb.updating);\
               const get = (k) => new Uint8Array(files[k].match(/../g).map((h) => parseInt(h, 16))).buffer;\
               const [video, audio] = [get('video'), get('audio')];\
               const append = (b, data) => new Promise((done) => { b.addEventListener('updateend', done, { once: true }); b.appendBuffer(data); });\
               const p = append(sb, video);\
               let threw = ''; try { sb.appendBuffer(video); } catch (e) { threw = e.name; }\
               note('updating:' + sb.updating + ':' + threw);\
               await p; await append(sa, audio);\
               note('buffered:' + sb.buffered.length + ':' + sb.buffered.start(0).toFixed(1) + '-' + sb.buffered.end(0).toFixed(1) + ':' + v.buffered.end(0).toFixed(1));\
               ms.endOfStream();\
             });\
             </script>";
        let html =
            html.replace("VIDEO", &hex("frames-320x240-high.video.frag.mp4")).replace("AUDIO", &hex("frames-320x240-high.audio.frag.mp4"));
        let mut p = Page::from_html(&html, Some(base), Viewport::new(400, 300));
        poll_until_for(&mut p, 60, |p| p.title().ends_with(" ended") || p.title().contains("error"));
        // AV1 is supported where the hardware decodes it (ADR-0039); sizes
        // are not checked, as in Chrome.
        let av1 = u8::from(chrominos_media::av1_supported());
        assert_eq!(
            p.title(),
            format!(
                "types:1101{av1} state:closed:NaN sourceopen:open:0 buffers:2:true:segments:false updating:true:InvalidStateError buffered:1:0.0-2.0:2.0 sourceended:2.1 loadedmetadata loadeddata canplay playing ended"
            ),
            "MSE §2–3; H.264 and AAC-LC (and AV1 on capable hardware) are the supported types; the sound runs 0.05 s past the picture, and the end of stream makes that the duration"
        );
        assert_eq!(rect(&p, "v"), (0.0, 0.0, 320.0, 240.0), "the video's own size, from the initialization segment");
        let number = |p: &Page| (0..8).fold(0, |n, bit| (n << 1) | u32::from(pixel_at(p, 0.0, bit * 40 + 20, 30)[0] > 128));
        assert_eq!(number(&p), 59, "the last frame shows at the end");
    }

    #[test]
    fn scrolling_and_resizing_fire_scroll_and_resize_events() {
        // CSSOM View §13.1, HTML §8.1.7.3: the embedder's scroll fires
        // `scroll` at the document (seen at the window too), an element's
        // at the element; a new viewport size fires `resize` at the window
        // and is the new `innerWidth`/`innerHeight`.
        let html = "<!doctype html><body style='margin:0'><div id=box style='height:100px;overflow:auto'><div style='height:500px'></div></div>\
             <div style='height:3000px'></div><script>\
             const log = []; const note = (t) => { log.push(t); document.title = log.join(' '); };\
             document.addEventListener('scroll', () => note('doc:' + scrollY));\
             window.addEventListener('scroll', (e) => note('win:' + (e.target === document)));\
             window.addEventListener('resize', () => note('resize:' + innerWidth + 'x' + innerHeight));\
             document.getElementById('box').addEventListener('scroll', (e) => note('box:' + e.target.scrollTop + ':' + e.bubbles));\
             </script>";
        let mut p = Page::from_html(html, None, Viewport::new(400, 300));
        for _ in 0..20 {
            p.poll_scripts();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(p.title(), "", "no events before anything changes");
        p.set_viewport_scroll(0.0, 250.0);
        poll_until(&mut p, |p| !p.title().is_empty());
        assert_eq!(p.title(), "doc:250 win:true");
        let doc = &p.document;
        let bx = doc.descendants(doc.root()).find(|n| doc.node(*n).as_element().and_then(|e| e.id()) == Some("box")).unwrap();
        let at = p.layout.root.as_ref().and_then(|r| find_fragment(r, bx)).map(|f| f.border_box).unwrap();
        assert!(p.scroll_at(at.x + 10.0, at.y + 10.0, 0.0, 40.0), "the box scrolls");
        poll_until(&mut p, |p| p.title().contains("box"));
        assert_eq!(p.title(), "doc:250 win:true box:40:false");
        p.set_viewport(Viewport::new(500, 320));
        poll_until(&mut p, |p| p.title().contains("resize"));
        assert_eq!(p.title(), "doc:250 win:true box:40:false resize:500x320");
    }

    #[test]
    fn play_before_a_media_source_opens_starts_playback() {
        // HTML §4.8.11.8: play() while the load is under way leaves
        // `paused` false, and playback starts once there is data. YouTube
        // calls it between setting the next video's source and its
        // `sourceopen`; the player must then start without another play().
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets").canonicalize().unwrap();
        let base = Url::from_file_path(dir.join("x.html")).unwrap();
        let hex = |name: &str| std::fs::read(dir.join(name)).unwrap().iter().map(|b| format!("{b:02x}")).collect::<String>();
        let html = "<!doctype html><body style='margin:0'><video id=v muted></video><script>\
             const v = document.getElementById('v'); const log = [];\
             const note = (t) => { log.push(t); document.title = log.join(' '); };\
             for (const t of ['play','playing','waiting','pause','ended']) v.addEventListener(t, () => note(t));\
             const ms = new MediaSource();\
             v.src = URL.createObjectURL(ms);\
             v.play().then(() => note('resolved'));\
             ms.addEventListener('sourceopen', async () => {\
               const sb = ms.addSourceBuffer('video/mp4; codecs=\"avc1.640028\"');\
               const data = new Uint8Array('VIDEO'.match(/../g).map((h) => parseInt(h, 16))).buffer;\
               await new Promise((done) => { sb.addEventListener('updateend', done, { once: true }); sb.appendBuffer(data); });\
               ms.endOfStream();\
             });\
             </script>";
        let html = html.replace("VIDEO", &hex("frames-320x240-high.video.frag.mp4"));
        let mut p = Page::from_html(&html, Some(base), Viewport::new(400, 300));
        poll_until_for(&mut p, 60, |p| p.title().ends_with(" ended"));
        // A busy machine may stall playback: `waiting`, then `playing`
        // again (HTML §4.8.11.7), as Chrome does.
        let log = p.title().replace(" waiting playing", "");
        assert_eq!(log, "play playing resolved pause ended", "one play() plays the stream to its end");
    }

    #[test]
    fn audio_elements_load_play_and_follow_the_autoplay_policy() {
        // FR-MEDIA-3. canPlayType: Chrome's answers where the players can
        // play the type (recorded from Chrome), '' where they cannot.
        let tone = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets/tone-aac.m4a").canonicalize().unwrap();
        let html = format!(
            "<!doctype html><script>\
             const a = document.createElement('audio'); const log = [];\
             const types = ['audio/mp4', 'audio/mp4; codecs=\"mp4a.40.2\"', 'audio/mp4; codecs=\"mp4a.40\"', 'video/mp4; codecs=\"avc1.640028,mp4a.40.2\"', 'audio/mp4; codecs=\"avc1.42E01E\"', 'audio/x-m4a', 'audio/mp4; codecs=\"mp4a.40.5\"', 'audio/webm; codecs=\"opus\"'];\
             const answers = types.map((t) => a.canPlayType(t) || '-').join(' ');\
             const s = new Audio('{}');\
             for (const t of ['loadedmetadata', 'canplaythrough', 'play', 'playing', 'ended']) s.addEventListener(t, () => {{ log.push(t); report(); }});\
             let refused = '';\
             function report() {{ document.title = [answers, refused, s.duration, log.join(',')].join(' | '); }}\
             s.addEventListener('canplaythrough', () => {{\
               s.play().catch((e) => {{ refused = e.name; s.muted = true; s.currentTime = 1.8; s.play(); report(); }});\
             }}, {{ once: true }});\
             </script>",
            Url::from_file_path(&tone).unwrap()
        );
        let mut p = Page::from_html(&html, Some(Url::from_file_path(&tone).unwrap()), Viewport::new(400, 300));
        poll_until(&mut p, |p| p.title().ends_with("ended"));
        assert_eq!(
            p.title(),
            "maybe probably maybe probably - maybe - - | NotAllowedError | 2 | loadedmetadata,canplaythrough,play,playing,ended",
            "sound needs a user gesture; muted, it plays to the end"
        );
    }

    /// Flex items are laid out several times (measured, laid out,
    /// stretched); nested flex containers multiplied that until Facebook's
    /// login page never finished. Remembered item layouts keep it linear.
    #[test]
    fn deeply_nested_flex_boxes_lay_out_quickly() {
        let depth = 40;
        let open: String = (0..depth)
            .map(|i| format!("<div style='display:flex;flex-direction:{};padding:1px'>", if i % 2 == 0 { "column" } else { "row" }))
            .collect();
        let html = format!("<!doctype html><body style='margin:0'>{open}<span id=t>deep</span>{}</body>", "</div>".repeat(depth));
        let t = std::time::Instant::now();
        let p = Page::from_html(&html, None, Viewport::new(800, 600));
        let took = t.elapsed();
        assert!(took < std::time::Duration::from_secs(5), "{depth} nested flex boxes took {took:?}");
        // The text sits inside 40 one-pixel paddings.
        let (x, y, _, _) = rect(&p, "t");
        assert_eq!((x, y), (40.0, 40.0));
    }

    #[test]
    fn frames_paint_in_place_under_what_covers_them() {
        // Google's sign-in parks a 300×150 frame at the top-left with
        // `z-index: -1` under its full-page background: it showed as a
        // white box because frames were painted after the whole page.
        let frame = |color: &str| format!("data:text/html,<body style='margin:0;background:{color}'>");
        let html = format!(
            "<!doctype html><body style='margin:0;position:relative'>\
             <iframe frameborder=0 width=100 height=100 style='position:absolute;left:0;top:0;z-index:-1' src=\"{}\"></iframe>\
             <div style='height:100px;background:rgb(0,0,255)'></div>\
             <div style='position:relative;width:200px;height:100px'><iframe frameborder=0 width=200 height=100 src=\"{}\"></iframe>\
               <div style='position:absolute;left:0;top:0;width:100px;height:100px;background:rgb(0,0,255)'></div></div>\
             <div style='overflow:hidden;width:50px;height:100px'><iframe frameborder=0 width=200 height=100 src=\"{}\"></iframe></div>",
            frame("rgb(255,0,0)"),
            frame("rgb(0,128,0)"),
            frame("rgb(0,128,0)")
        );
        let mut p = Page::from_html(&html, Some(Url::parse("https://parent.test/").unwrap()), Viewport::new(400, 300));
        poll_until(&mut p, |p| pixel_at(p, 0.0, 150, 150) == [0, 128, 0, 255] && pixel_at(p, 0.0, 25, 250) == [0, 128, 0, 255]);
        for _ in 0..5 {
            p.poll_scripts();
        }
        assert_eq!(pixel_at(&p, 0.0, 50, 50), [0, 0, 255, 255], "a z-index: -1 frame is under the flow");
        assert_eq!(pixel_at(&p, 0.0, 50, 150), [0, 0, 255, 255], "a positioned box later in the tree covers a frame");
        assert_eq!(pixel_at(&p, 0.0, 150, 150), [0, 128, 0, 255], "the frame shows where uncovered");
        assert_eq!(pixel_at(&p, 0.0, 100, 250), [255, 255, 255, 255], "overflow: hidden clips a frame");
    }

    #[test]
    fn scroll_regions_are_where_the_user_can_scroll_elements() {
        let html = "<!doctype html><body style='margin:0'>\
            <div style='overflow:auto;width:200px;height:100px'><div style='height:500px'></div></div>\
            <div style='overflow:hidden;width:200px;height:100px'><div style='height:500px'></div></div>\
            <div style='overflow:auto;width:200px;height:100px'>short</div>\
            <div style='position:fixed;top:10px;left:300px;overflow:auto;width:50px;height:50px'><div style='height:500px'></div></div>\
            <div style='height:2000px'></div>";
        let p = Page::from_html(html, None, Viewport::new(400, 300));
        let r = p.scroll_regions();
        assert_eq!(r.len(), 2, "{r:?}: overflow: hidden and a box with nothing to scroll are not");
        assert_eq!((r[0].rect.x, r[0].rect.y, r[0].rect.w, r[0].rect.h, r[0].fixed), (0.0, 0.0, 200.0, 100.0, false));
        assert!(r[1].fixed);
        assert!(r[0].contains(50.0, 50.0, 0.0) && !r[0].contains(50.0, 150.0, 0.0));
        assert!(r[1].contains(310.0, 520.0, 500.0), "a fixed region moves with the viewport");
    }

    /// Painted from a snapshot of its embedded content (on the compositor
    /// thread, ADR-0036), a page with frames has the pixels it has
    /// painted from itself, and keeps them after the page moves on.
    #[test]
    fn embeds_paint_the_same_from_a_snapshot() {
        let frame = |color: &str| {
            format!(
                "data:text/html,<body style='margin:0;background:{color}'><div style='margin:10px;width:30px;height:30px;background:rgb(0,0,255)'></div>"
            )
        };
        let html = format!(
            "<!doctype html><body style='margin:0'><iframe frameborder=0 width=120 height=80 src=\"{}\"></iframe>\
             <div style='overflow:hidden;width:60px;height:60px'><iframe frameborder=0 width=200 height=100 src=\"{}\"></iframe></div>",
            frame("rgb(255,0,0)"),
            frame("rgb(0,128,0)")
        );
        let mut p = Page::from_html(&html, Some(Url::parse("https://parent.test/").unwrap()), Viewport::new(300, 200));
        poll_until(&mut p, |p| pixel_at(p, 0.0, 100, 10) == [255, 0, 0, 255] && pixel_at(p, 0.0, 50, 100) == [0, 128, 0, 255]);
        let draw = |paint: &dyn Fn(&mut Canvas, usize, chrominos_gfx::RectF), list: &DisplayList| {
            let mut c = Canvas::new(300, 200).unwrap();
            c.clear(chrominos_gfx::Color::WHITE);
            c.draw_scrolled_with(list, FontContext::global(), 0.0, 0.0, 0.0, &mut |c, id, a| paint(c, id, a));
            c.data().to_vec()
        };
        let painter = p.painter();
        let live = draw(&|c, id, a| painter.paint_embed(c, id, a), p.display_list());
        let snapshot = painter.snapshot();
        let list = p.shared_display_list();
        drop(painter);
        assert_eq!(draw(&|c, id, a| snapshot.paint_embed(c, id, a), &list), live);
        assert_eq!(&live[(15 * 300 + 15) * 4..][..4], &[0, 0, 255, 255], "a frame's own content");
    }

    #[test]
    fn a_later_positioned_sibling_covers_an_earlier_fixed_one() {
        // reCAPTCHA's challenge container holds a full-page fixed overlay
        // (a click on it closes the challenge) and then the challenge's
        // relatively positioned wrapper, all at z-index 2000000000: the
        // wrapper, later in tree order, is on top. Layout attaches the
        // fixed overlay after its in-flow siblings, so it was hit (and
        // painted) over the wrapper.
        let html = "<!doctype html><body style='margin:0'>\
            <div style='position:absolute;left:0;top:0;z-index:9'>\
              <div id=overlay style='position:fixed;left:0;top:0;width:100%;height:100%;z-index:9;background:rgb(255,0,0)'></div>\
              <div id=wrapper style='position:relative;z-index:9;width:100px;height:100px;background:rgb(0,128,0)'></div>\
            </div>\
            <script>addEventListener('click', (e) => { document.title = e.target.id; });</script>";
        let mut p = page(html);
        assert_eq!(pixel_at(&p, 0.0, 50, 50), [0, 128, 0, 255], "the wrapper is painted over the overlay");
        assert_eq!(pixel_at(&p, 0.0, 300, 300), [255, 0, 0, 255], "the overlay covers the rest");
        p.click(50.0, 50.0);
        assert_eq!(p.title(), "wrapper");
        p.click(300.0, 300.0);
        assert_eq!(p.title(), "overlay");
    }

    #[test]
    fn hidden_or_covered_frames_do_not_take_clicks() {
        // reCAPTCHA's challenge frame sits hidden over the checkbox until
        // there is a challenge; clicks must reach what is visible.
        let enc = |h: &str| {
            format!(
                "data:text/html,{}",
                h.replace('%', "%25").replace('#', "%23").replace('\'', "%27").replace(' ', "%20").replace('"', "%22")
            )
        };
        let frame = |tag: &str| {
            enc(&format!(
                "<body style='margin:0'><div id=d style='height:100px'></div><script>document.getElementById('d').onclick = () => parent.postMessage('{tag}', '*'); parent.postMessage('ready', '*')</script>"
            ))
        };
        let (hidden, covered, shown) = (frame("hidden"), frame("covered"), frame("shown"));
        let html = format!(
            "<!doctype html><body style='margin:0'>\
             <button id=a style='position:absolute;left:0;top:0;width:100px;height:50px'>a</button>\
             <iframe frameborder=0 style='position:absolute;left:0;top:0;width:200px;height:100px;visibility:hidden' src=\"{hidden}\"></iframe>\
             <iframe frameborder=0 style='position:absolute;left:0;top:200px;width:200px;height:100px' src=\"{covered}\"></iframe>\
             <button id=b style='position:absolute;left:0;top:200px;width:100px;height:50px'>b</button>\
             <iframe frameborder=0 style='position:absolute;left:300px;top:0;width:200px;height:100px' src=\"{shown}\"></iframe>\
             <script>for (const id of ['a', 'b']) document.getElementById(id).onclick = () => {{ document.title += id + ';'; }}; let ready = 0; addEventListener('message', e => {{ if (e.data === 'ready') {{ if (++ready === 3) document.title = 'ok;'; }} else document.title += e.data + ';'; }});</script>"
        );
        let mut p = Page::from_html(&html, Some(Url::parse("https://parent.test/").unwrap()), Viewport::new(800, 400));
        // Wait for all three frames: the shown one answers clicks once loaded.
        poll_until(&mut p, |p| p.title() == "ok;");
        p.click(20.0, 20.0); // the button under the hidden frame
        p.click(20.0, 220.0); // the button over the covering-order frame
        p.click(150.0, 80.0); // the hidden frame alone: nothing
        p.click(350.0, 50.0); // the visible frame
        poll_until(&mut p, |p| p.title().contains("shown"));
        assert_eq!(p.title(), "ok;a;b;shown;");
        // A hidden frame is not drawn: the button under it shows (its
        // frame paints an empty white page).
        assert_ne!(pixel_at(&p, 0.0, 90, 25), [255, 255, 255, 255], "the hidden frame's page is not painted over the button");
    }

    #[test]
    fn hidden_frames_still_load() {
        // reCAPTCHA's challenge frame waits in a hidden container.
        let frame = "data:text/html,<script>parent.postMessage(innerWidth + 'x' + innerHeight, '*')</script>";
        let html = format!(
            "<!doctype html><div style='display:none'><iframe width=400 height=580 src=\"{frame}\"></iframe></div>\
             <script>addEventListener('message', e => {{ document.title = e.data; }});</script>"
        );
        let mut p = Page::from_html(&html, Some(Url::parse("https://parent.test/").unwrap()), Viewport::new(800, 300));
        poll_until(&mut p, |p| !p.title().is_empty());
        assert_eq!(p.title(), "400x580");
    }

    #[test]
    fn target_origin_is_compared_by_origin() {
        let r = Url::parse("https://a.test/page").unwrap();
        assert!(frames::origin_allows("*", Some(&r)));
        assert!(frames::origin_allows("https://a.test", Some(&r)));
        assert!(frames::origin_allows("https://a.test/recaptcha/api2/anchor?x=1", Some(&r)));
        assert!(!frames::origin_allows("https://b.test", Some(&r)));
        assert!(!frames::origin_allows("not a url", Some(&r)));
    }

    #[test]
    fn ports_travel_from_page_to_frame_to_worker() {
        // The page sends a port into the frame (reCAPTCHA's anchor
        // handshake); the frame hands it on to a worker, which answers on it.
        let enc = |h: &str| {
            format!(
                "data:text/html,{}",
                h.replace('%', "%25").replace('#', "%23").replace('\'', "%27").replace(' ', "%20").replace('"', "%22")
            )
        };
        let worker = "data:text/javascript,onmessage=e=>e.ports[0].postMessage(e.data+'/worker')";
        let frame = enc(&format!(
            "<script>addEventListener('message', e => {{ const w = new Worker(\"{worker}\"); w.postMessage(e.data + ' ' + name, e.ports); }});</script>"
        ));
        let html = format!(
            "<!doctype html><iframe name=f src=\"{frame}\"></iframe><script>\
             const ch = new MessageChannel(); ch.port1.onmessage = e => {{ document.title = e.data; }};\
             const f = document.querySelector('iframe'); f.onload = () => f.contentWindow.postMessage('x', '*', [ch.port2]);</script>"
        );
        let mut p = Page::from_html(&html, Some(Url::parse("https://parent.test/").unwrap()), Viewport::new(800, 300));
        poll_until(&mut p, |p| !p.title().is_empty());
        assert_eq!(p.title(), "x f/worker");
    }

    #[test]
    fn user_submissions_validate_and_fire_a_cancelable_submit_event() {
        // A sign-in page that handles its form in a `submit` listener
        // (preventDefault, then fetch): clicking Next or pressing Enter
        // loaded the form's URL instead, without ever firing `submit`.
        let mut p = Page::from_html(
            "<!doctype html><form id=f action='/next'><input id=q name=q required>\
             <button id=go name=b value=v>Next</button></form><script>\
             const f = document.getElementById('f');\
             f.addEventListener('invalid', () => { document.title += 'invalid;'; }, true);\
             f.addEventListener('submit', (e) => { document.title += 'submit:' + (e.submitter ? e.submitter.id : null) + ';'; if (document.getElementById('q').value === 'js') e.preventDefault(); });\
             </script>",
            Some(Url::parse("https://example.com/").unwrap()),
            Viewport::new(800, 600),
        );
        let (bx, by) = centre(&p, "go");
        assert!(!matches!(p.click(bx, by), PageAction::Navigate(_)), "an empty required field blocks the submission");
        assert_eq!(p.title(), "invalid;");
        let (qx, qy) = centre(&p, "q");
        p.click(qx, qy);
        p.edit(EditKey::Text("js".into()));
        assert!(!matches!(p.click(bx, by), PageAction::Navigate(_)), "a canceled submit event stops the navigation");
        assert_eq!(p.title(), "invalid;submit:go;");
        p.click(qx, qy);
        assert!(!matches!(p.edit(EditKey::Enter), PageAction::Navigate(_)), "Enter fires submit too");
        assert_eq!(p.title(), "invalid;submit:go;submit:go;", "implicit submission's submitter is the first submit button");
        p.click(qx, qy);
        p.edit(EditKey::Text("x".into()));
        let PageAction::Navigate(url) = p.click(bx, by) else { panic!("an uncanceled submission navigates") };
        assert_eq!(url.as_str(), "https://example.com/next?q=jsx&b=v", "with the submitter's name and value");
    }

    #[test]
    fn typing_and_submitting_a_get_form() {
        let mut p = Page::from_html(
            "<!doctype html><form action='/search'><input id=q name=q><input type=hidden name=hl value=en>\
             <input type=submit id=go name=btnK value='Google Search'><input type=submit name=other value=x></form>",
            Some(Url::parse("https://example.com/page").unwrap()),
            Viewport::new(800, 600),
        );
        let (x, y) = centre(&p, "q");
        assert_eq!(p.click(x, y), PageAction::Repaint);
        assert!(p.focused_control().is_some());
        p.edit(EditKey::Text("rust lag".into()));
        p.edit(EditKey::Left);
        p.edit(EditKey::Text("n".into()));
        assert_eq!(attr(&p, "q", "value").as_deref(), Some("rust lang"));
        p.edit(EditKey::Home);
        p.edit(EditKey::Delete);
        p.edit(EditKey::Text("R".into()));
        p.edit(EditKey::End);
        p.edit(EditKey::Backspace);
        p.edit(EditKey::Text("g!".into()));
        assert_eq!(attr(&p, "q", "value").as_deref(), Some("Rust lang!"));
        // Enter submits with the first submit button as the submitter.
        let PageAction::Navigate(url) = p.edit(EditKey::Enter) else { panic!("expected a navigation") };
        assert_eq!(url.as_str(), "https://example.com/search?q=Rust+lang%21&hl=en&btnK=Google+Search");
        // A POST form encodes the same data set into the body.
        let mut post = Page::from_html(
            "<form method=POST action='/html/'><input id=q name=q value='a b&c'><input type=submit></form>",
            Some(Url::parse("https://example.com/html/").unwrap()),
            Viewport::new(400, 200),
        );
        post.click(centre(&post, "q").0, centre(&post, "q").1);
        assert_eq!(
            post.edit(EditKey::Enter),
            PageAction::Post { url: Url::parse("https://example.com/html/").unwrap(), body: "q=a+b%26c".into() }
        );
        // Clicking a submit button makes it the submitter.
        let PageAction::Navigate(url) = p.click(centre(&p, "go").0, centre(&p, "go").1) else { panic!("expected a navigation") };
        assert_eq!(url.query(), Some("q=Rust+lang%21&hl=en&btnK=Google+Search"));
    }

    // FR-FORM-4
    #[test]
    fn the_caret_in_a_stuck_editor_is_drawn_with_its_text() {
        // A chat's composer: stuck to the bottom of a scrolled container,
        // so drawn well above where layout put it.
        let mut p = page(
            "<!doctype html><body style='margin:0;font:16px/20px sans-serif'>\
             <div id=sc style='height:300px;overflow:auto;width:400px'><div style='height:2000px'></div>\
             <div style='position:sticky;bottom:0;background:#fff'><div contenteditable style='color:rgb(255,0,0)'><p id=edp>hi</p></div></div></div>\
             <script>document.getElementById('sc').scrollTop = 600;\
             const t = document.getElementById('edp'); t.parentNode.focus(); getSelection().collapse(t.firstChild, 2);\
             const b = t.getBoundingClientRect(); document.title = [b.x, b.y, b.height].join(',');</script>",
        );
        let v: Vec<f32> = p.title().split(',').map(|n| n.parse().unwrap()).collect();
        let (y, h) = (v[1], v[2]);
        assert!(y > 0.0 && y + h <= 300.0, "the paragraph is drawn stuck in the container: {y}");
        let carets: Vec<chrominos_gfx::RectF> = p
            .display_list()
            .items
            .iter()
            .filter_map(|i| match i {
                chrominos_gfx::DisplayItem::FillRect { rect, color } if rect.w == 1.0 && color.r == 255 && color.g == 0 => Some(*rect),
                _ => None,
            })
            .collect();
        assert_eq!(carets.len(), 1, "one caret: {carets:?}");
        let c = carets[0];
        assert!(c.y >= y && c.y + c.h <= y + h + 0.5, "the caret {c:?} is drawn on its line ({y}, {h})");
    }

    #[test]
    fn checkboxes_radios_caret_and_blur() {
        let mut p = page(
            "<!doctype html><body style='margin:0'><input id=t style='width:200px'><br><input type=checkbox id=c><br>\
             <input type=radio name=r id=r1 checked><input type=radio name=r id=r2><br><textarea id=ta></textarea>\
             <input id=d disabled><p id=elsewhere>text</p>",
        );
        let (cx, cy) = centre(&p, "c");
        p.click(cx, cy);
        assert_eq!(attr(&p, "c", "checked").as_deref(), Some(""));
        p.click(cx, cy);
        assert_eq!(attr(&p, "c", "checked"), None);
        let (rx, ry) = centre(&p, "r2");
        p.click(rx, ry);
        assert_eq!((attr(&p, "r1", "checked"), attr(&p, "r2", "checked").as_deref()), (None, Some("")));

        // Focus paints a caret at the start of the empty field.
        let (tx, ty, _, th) = rect(&p, "t");
        p.click(tx + 100.0, ty + th / 2.0);
        let img = chrominos_gfx::Image::from_canvas(&p.render_viewport(0.0).unwrap());
        let caret_x = (tx + 2.0 + 2.0) as u32; // border + padding
        assert_eq!(img.pixel(caret_x, (ty + th / 2.0) as u32), [0, 0, 0, 255], "caret");
        assert_eq!(img.pixel(caret_x + 2, (ty + th / 2.0) as u32), [255, 255, 255, 255]);

        // A textarea takes line breaks.
        let (ax, ay) = centre(&p, "ta");
        p.click(ax, ay);
        for k in [EditKey::Text("a".into()), EditKey::Enter, EditKey::Text("b".into())] {
            p.edit(k);
        }
        let ta = p.focused_control().unwrap();
        assert_eq!(p.document().text_content(ta), "a\nb");

        // Disabled fields do not take focus; clicking elsewhere blurs.
        let (dx, dy) = centre(&p, "d");
        p.click(dx, dy);
        assert_eq!(p.focused_control(), None);
        p.click(ax, ay);
        let (ex, ey) = centre(&p, "elsewhere");
        assert_eq!(p.click(ex, ey), PageAction::Repaint);
        assert_eq!(p.focused_control(), None);
        assert_eq!(p.click(ex, ey), PageAction::Ignored);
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

    /// Print layout (ADR-0049): `@media print` applies and `screen` does
    /// not, at the page's width; backgrounds paint white and white text is
    /// darkened (Chrome without "Background graphics"); the page is laid
    /// out for the screen again after.
    #[test]
    fn print_layout_uses_print_media_and_restores_the_screen() {
        use chrominos_gfx::DisplayItem;
        let mut p = page(
            "<!doctype html><title>T</title><style>body{margin:0;background:#000}             .s{height:30px} @media print{.s{display:none}.p{height:50px}} @media screen{.p{display:none}}</style>             <div class=s></div><div class=p style='color:#fff'>x</div>",
        );
        let screen_h = p.document_height();
        let printed = p.print_layout(300, 400);
        assert_eq!((printed.width, printed.title.as_str()), (300, "T"));
        assert!(printed.height >= 400.0, "laid out at the printable height");
        let colors: Vec<chrominos_gfx::Color> = printed.list.items.iter().filter_map(|i| match i {
            DisplayItem::Glyphs { color, .. } => Some(*color),
            _ => None,
        }).collect();
        assert_eq!(colors, [chrominos_gfx::Color { r: 0xab, g: 0xab, b: 0xab, a: 255 }], "white text is darkened");
        assert!(!printed.list.items.iter().any(|i| matches!(i, DisplayItem::FillRect { color, .. } if color.r == 0 && color.a == 255)), "no black background");
        assert!(printed.unbreakable.iter().any(|(t, b)| *t >= 0.0 && b > t), "the line is kept whole");
        assert_eq!(p.document_height(), screen_h, "screen layout again");
        assert!(p.display_list().items.iter().any(|i| matches!(i, DisplayItem::FillRect { color, .. } if color.r == 0 && color.a == 255)), "screen background again");
    }
}
