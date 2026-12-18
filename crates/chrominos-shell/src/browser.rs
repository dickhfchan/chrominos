//! Browser model: tabs, session history and navigation, independent of any
//! windowing toolkit (≈ Chromium's `Browser` + `NavigationController`).
//!
//! Navigations are *requested* here and *executed* elsewhere (on a loader
//! thread); results come back through [`Browser::complete`], tagged with a
//! navigation id so stale results from superseded navigations are dropped.

use crate::renderer::{PageHost, Sink};
use chrominos_engine::{Page, PageAction, Viewport};
use chrominos_net::Url;
use chrominos_ui::{BrowserUi, TabModel};

/// The built-in new-tab page.
pub const NEW_TAB_URL: &str = "chrominos://newtab/";

/// chrominos://settings: Settings, with Delete browsing data (ADR-0042).
const SETTINGS_HTML: &str = include_str!("webui/settings.html");
const PRINT_HTML: &str = include_str!("webui/print.html");
/// `chrominos://downloads` (ADR-0043).
const DOWNLOADS_HTML: &str = include_str!("webui/downloads.html");
/// `chrominos://history` (ADR-0044).
const HISTORY_HTML: &str = include_str!("webui/history.html");
const HELP_HTML: &str = include_str!("webui/help.html");
const WHATS_NEW_HTML: &str = include_str!("webui/whats_new.html");
const FEEDBACK_HTML: &str = include_str!("webui/feedback.html");
/// `chrominos://bookmarks` (ADR-0046).
const BOOKMARKS_HTML: &str = include_str!("webui/bookmarks.html");
const EXTENSIONS_HTML: &str = include_str!("webui/extensions.html");

const NEW_TAB_HTML: &str = r#"<!DOCTYPE html>
<html><head><title>New Tab</title>
<style>
  body { font-family: system-ui, sans-serif; background: #fff; color: #1f1f1f; margin: 0; }
  main { max-width: 560px; margin: 120px auto 0; text-align: center; }
  h1 { font-size: 44px; font-weight: normal; margin: 0 0 24px; color: #444; }
  p { color: #5f6368; line-height: 1.5; }
  code { background: #f1f3f4; padding: 2px 6px; }
</style></head>
<body><main>
  <h1>Chrominos</h1>
  <p>A Chromium-compatible browser engine written in Rust.</p>
  <p>Type a URL or a local file path in the address bar, or press <code>⌘L</code>.</p>
</main></body></html>"#;

/// A request for the loader to fetch and render a URL.
#[derive(Clone, Debug)]
pub struct LoadRequest {
    /// Target tab.
    pub tab_id: u64,
    /// Navigation id; results for older ids are ignored.
    pub nav_id: u64,
    /// URL to load.
    pub url: Url,
    /// Viewport to lay out for.
    pub viewport: Viewport,
    /// A form's POST body (`application/x-www-form-urlencoded`), if any.
    pub post: Option<String>,
    /// What started the navigation (its `Referer` and Fetch Metadata).
    pub context: chrominos_engine::NavigationContext,
    /// The window the tab is, when script or a link opened it
    /// (`chrominos_engine::popup`).
    pub popup: Option<u64>,
}

/// Why a load gave no page.
#[derive(Debug)]
pub enum Failure {
    /// It failed: the error page says why.
    Error(String),
    /// Its response is a download, for the download manager
    /// (`chrominos_net::download::take`, ADR-0043).
    Download(u64),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Error(e) => f.write_str(e),
            Self::Download(_) => f.write_str("the response is a download"),
        }
    }
}

/// Executes a load request (blocking). Run on a background thread.
///
/// # Errors
/// As [`execute_progressive`].
pub fn execute(req: &LoadRequest) -> Result<Page, Failure> {
    execute_progressive(req, |_| {})
}

/// [`execute`], handing an early preview (the page before its scripts,
/// images and web fonts finish) to `first_paint` while it loads.
///
/// # Errors
/// A failed load, or a response that is a download.
pub fn execute_progressive(req: &LoadRequest, first_paint: impl FnMut(Page) + Send) -> Result<Page, Failure> {
    if req.url.scheme() == "chrominos" {
        return Ok(internal_page(&req.url, req.viewport));
    }
    Page::load_navigation_in(&req.url, req.post.as_deref(), &req.context, req.popup, req.viewport, first_paint).map_err(|e| match e {
        chrominos_engine::EngineError::Net(chrominos_net::NetError::Download(id)) => Failure::Download(id),
        e => Failure::Error(e.to_string()),
    })
}

/// One of the browser's own pages (`chrominos://`, Chrome's WebUI,
/// ADR-0042).
#[must_use]
pub fn internal_page(url: &Url, viewport: Viewport) -> Page {
    let html = match url.host_str() {
        Some("settings") => SETTINGS_HTML,
        Some("downloads") => DOWNLOADS_HTML,
        Some("history") => HISTORY_HTML,
        Some("help") => HELP_HTML,
        Some("whats-new") => WHATS_NEW_HTML,
        Some("feedback") => FEEDBACK_HTML,
        Some("bookmarks") => BOOKMARKS_HTML,
        Some("extensions") => EXTENSIONS_HTML,
        Some("newtab") => NEW_TAB_HTML,
        // Only as the print preview of a tab (`Browser::print`).
        Some("print") => return error_page(url, "ERR_INVALID_URL", viewport),
        _ => return error_page(url, "ERR_INVALID_URL", viewport),
    };
    Page::from_html(html, Some(url.clone()), viewport)
}

/// An error page for a failed navigation.
#[must_use]
pub fn error_page(url: &Url, error: &str, viewport: Viewport) -> Page {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;");
    let html = format!(
        r#"<!DOCTYPE html><title>{u}</title>
<style>body{{font-family:system-ui,sans-serif;color:#202124;margin:0}}
main{{max-width:600px;margin:100px auto 0;padding:0 24px}} h1{{font-size:24px;font-weight:normal}}
p{{color:#5f6368}} code{{color:#202124;overflow-wrap:anywhere}}</style>
<main><h1>This page can’t be displayed</h1><p><code>{u}</code></p><p>{e}</p></main>"#,
        u = esc(url.as_str()),
        e = esc(error)
    );
    Page::from_html(&html, Some(url.clone()), viewport)
}

/// One tab.
pub struct Tab {
    /// Stable id.
    pub id: u64,
    /// The rendered page, once loaded, on a thread of its own (ADR-0037).
    pub page: Option<PageHost>,
    /// Session history.
    history: Vec<Url>,
    /// Index of the current entry.
    index: usize,
    /// Vertical scroll offset.
    pub scroll_y: f32,
    /// Whether a navigation is in flight.
    pub loading: bool,
    /// The window this tab is, when script or a link opened it.
    pub popup: Option<u64>,
    pending_nav: u64,
    /// Where the load under way is going.
    pending_url: Option<Url>,
    /// Whether `page` is the preview of the navigation in flight.
    previewing: bool,
    /// The current page's icon, once fetched.
    pub favicon: Option<std::sync::Arc<chrominos_gfx::Bitmap>>,
    /// The navigation whose page `favicon` belongs to.
    favicon_nav: u64,
    /// While the print preview shows in the tab's place (ADR-0049): the
    /// document's page, held aside, and where it was scrolled.
    pub printing: Option<(PageHost, f32)>,
}

impl Tab {
    /// The current URL.
    #[must_use]
    pub fn url(&self) -> Option<&Url> {
        self.history.get(self.index)
    }

    /// Takes over a URL the page changed without loading a new document
    /// (`history.pushState()`): the current entry is updated in place, so
    /// the address bar follows the page.
    pub fn sync_url_from_page(&mut self) {
        let Some(u) = self.page.as_ref().and_then(|h| h.view().url.clone()) else { return };
        if self.loading || self.printing.is_some() {
            return; // the page is a preview or about to be replaced
        }
        if let Some(cur) = self.history.get_mut(self.index)
            && *cur != u
        {
            *cur = u;
        }
    }

    /// The title shown in the tab strip.
    #[must_use]
    pub fn title(&self) -> String {
        // While printing, the document's (the preview is not a page of
        // the tab's own, as in Chrome).
        let page = self.printing.as_ref().map(|(h, _)| h).or(self.page.as_ref());
        let t = page.map(|h| h.view().title.clone()).unwrap_or_default();
        if !t.is_empty() {
            return t;
        }
        self.url().map_or_else(|| "New Tab".into(), |u| u.as_str().to_owned())
    }

    /// Whether back is possible.
    #[must_use]
    pub fn can_go_back(&self) -> bool {
        self.index > 0
    }

    /// Whether forward is possible.
    #[must_use]
    pub fn can_go_forward(&self) -> bool {
        self.index + 1 < self.history.len()
    }
}

/// All browser state.
pub struct Browser {
    /// Open tabs (never empty).
    pub tabs: Vec<Tab>,
    /// Active tab index.
    pub active: usize,
    /// Content viewport size (CSS px: the window's content area divided
    /// by `zoom`).
    pub viewport: Viewport,
    /// Page zoom: CSS px are drawn this many window px (Chrome's zoom
    /// levels, `zoom::ZOOM_LEVELS`).
    pub zoom: f32,
    /// The default page zoom (Settings › Appearance, ADR-0048): where ⌘0
    /// goes.
    pub default_zoom: f32,
    next_id: u64,
    /// Where pages' threads send their events.
    sink: Sink,
    /// The tab last shown ([`Browser::background_hidden_tabs`]).
    shown: Option<u64>,
}

/// Chrome's zoom levels (`kPresetZoomFactors`).
pub const ZOOM_LEVELS: [f32; 17] = [0.25, 0.333, 0.5, 0.667, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0];

impl Browser {
    /// Creates a browser with no tabs; call [`Browser::new_tab`].
    #[must_use]
    pub fn new(viewport: Viewport) -> Self {
        Self { tabs: Vec::new(), active: 0, viewport, zoom: 1.0, default_zoom: 1.0, next_id: 1, sink: crate::renderer::no_sink(), shown: None }
    }

    /// Sends pages' events (from their threads) to `sink`, for pages
    /// loaded from now on.
    pub fn set_sink(&mut self, sink: Sink) {
        self.sink = sink;
    }

    /// When another tab is shown, the one shown before goes to the
    /// background: its page drops its decoded images and their scaled
    /// copies, decoded again if it is shown again (ADR-0073, NFR-MEM-2), as
    /// Chrome's renderers of background tabs do. Returns the tab sent to
    /// the background, if any.
    pub fn background_hidden_tabs(&mut self) -> Option<u64> {
        let now = self.tabs.get(self.active).map(|t| t.id);
        let before = std::mem::replace(&mut self.shown, now);
        let hidden = before.filter(|b| Some(*b) != now)?;
        let page = self.tabs.iter().find(|t| t.id == hidden)?.page.as_ref()?;
        page.send(|p, _| {
            p.discard_decoded_images();
            PageAction::Ignored
        });
        Some(hidden)
    }

    /// The tab whose page is on host `id`.
    pub fn tab_of_host(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.page.as_ref().is_some_and(|h| h.id() == id))
    }

    /// The active tab's page, if loaded.
    #[must_use]
    pub fn active_page(&self) -> Option<&PageHost> {
        self.tabs.get(self.active).and_then(|t| t.page.as_ref())
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// The active tab.
    ///
    /// # Panics
    /// Panics if there are no tabs.
    #[must_use]
    pub fn active_tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    /// Opens a tab navigating to `url` and activates it.
    pub fn new_tab(&mut self, url: Url) -> LoadRequest {
        let id = self.alloc_id();
        self.tabs.push(Tab {
            id,
            page: None,
            history: Vec::new(),
            index: 0,
            scroll_y: 0.0,
            loading: false,
            popup: None,
            pending_nav: 0,
            pending_url: None,
            previewing: false,
            favicon: None,
            favicon_nav: 0,
            printing: None,
        });
        self.active = self.tabs.len() - 1;
        self.navigate(url)
    }

    /// Opens window `popup`, which a page opened (`window.open`, a link's
    /// `target`), as a new tab loading `url`, `referrer` the document
    /// that asked.
    pub fn new_popup_tab(&mut self, popup: u64, url: Url, referrer: Option<Url>, activated: bool) -> LoadRequest {
        let mut req = self.new_tab(url);
        self.tabs[self.active].popup = Some(popup);
        req.popup = Some(popup);
        req.context = chrominos_engine::NavigationContext { scripted: !activated, ..chrominos_engine::NavigationContext::from_page(referrer.as_ref()) };
        req
    }

    /// Navigates window `popup`'s tab to `url`, if it is open.
    pub fn navigate_popup(&mut self, popup: u64, url: Url, referrer: Option<Url>, activated: bool) -> Option<LoadRequest> {
        let i = self.tabs.iter().position(|t| t.popup == Some(popup))?;
        let active = self.active;
        self.active = i;
        let mut req = self.navigate(url);
        self.active = active;
        req.context = chrominos_engine::NavigationContext { scripted: !activated, ..chrominos_engine::NavigationContext::from_page(referrer.as_ref()) };
        Some(req)
    }

    /// The tab of window `popup`, if open.
    #[must_use]
    pub fn popup_tab(&self, popup: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.popup == Some(popup))
    }

    /// Closes tab `i`. Returns `false` if it was the last tab.
    pub fn close_tab(&mut self, i: usize) -> bool {
        if i >= self.tabs.len() {
            return true;
        }
        // A window a page opened: its opener sees it `closed`.
        if let Some(id) = self.tabs[i].popup {
            chrominos_engine::popup::close(id);
        }
        if self.tabs[i].printing.is_some() {
            crate::print::end();
        }
        self.tabs.remove(i);
        if self.tabs.is_empty() {
            return false;
        }
        if self.active >= self.tabs.len() || self.active > i {
            self.active = self.active.saturating_sub(1).min(self.tabs.len() - 1);
        }
        true
    }

    fn request(&mut self, url: Url) -> LoadRequest {
        // Navigating ends a print preview (Chrome closes it).
        let active = self.tabs[self.active].id;
        self.end_print(active);
        let nav_id = self.alloc_id();
        let viewport = self.viewport;
        let tab = &mut self.tabs[self.active];
        tab.loading = true;
        tab.previewing = false;
        tab.pending_nav = nav_id;
        tab.pending_url = Some(url.clone());
        LoadRequest { tab_id: tab.id, nav_id, url, viewport, post: None, context: chrominos_engine::NavigationContext::default(), popup: tab.popup }
    }

    /// Follows a page's `<meta http-equiv=refresh>` once its delay is over:
    /// replaces the current history entry with `url`, as Chrome does. Does
    /// nothing if the tab has navigated since (`nav_id` is stale) or is not
    /// the active tab.
    pub fn follow_refresh(&mut self, tab_id: u64, nav_id: u64, url: Url) -> Option<LoadRequest> {
        let tab = self.tabs.get_mut(self.active).filter(|t| t.id == tab_id && t.pending_nav == nav_id && !t.loading)?;
        let initiator = tab.page.as_ref().and_then(|h| h.view().url.clone());
        match tab.history.get_mut(tab.index) {
            Some(entry) => *entry = url.clone(),
            None => tab.history.push(url.clone()),
        }
        let mut req = self.request(url);
        req.context = chrominos_engine::NavigationContext { initiator, scripted: true, frame: false };
        Some(req)
    }

    /// Whether the active tab is already on its way to `url`: a page that
    /// asks for the same navigation again (YouTube sets `location.href`
    /// twice on its way to sign-in) gets the one under way, where Chrome
    /// would restart it, to the same end.
    #[must_use]
    pub fn already_loading(&self, url: &Url) -> bool {
        let tab = &self.tabs[self.active];
        tab.loading && tab.pending_url.as_ref() == Some(url)
    }

    /// Navigates within the active tab's document if `url` is that
    /// document with a fragment: a new history entry and a scroll, no
    /// load. Returns whether it did.
    pub fn navigate_fragment(&mut self, url: &Url) -> bool {
        let tab = &mut self.tabs[self.active];
        if tab.loading {
            return false;
        }
        // Rare, and the answer decides what loads: the browser waits for
        // the page here.
        let u = url.clone();
        let Some((true, scroll)) = tab.page.as_ref().and_then(|h| h.call(move |p| (p.navigate_fragment(&u), p.take_scroll_request())))
        else {
            return false;
        };
        if tab.history.get(tab.index) != Some(url) {
            tab.history.truncate(tab.index + 1);
            tab.history.push(url.clone());
            tab.index = tab.history.len() - 1;
        }
        if let Some(y) = scroll {
            let id = self.tabs[self.active].page.as_ref().map_or(0, PageHost::id);
            self.scroll_page_to(id, y);
        }
        true
    }

    /// Scrolls the tab whose page is on host `id` where its page asked
    /// (a fragment, `scrollTo`), clamped to the document. Returns whether
    /// it is the active tab and its offset changed.
    pub fn scroll_page_to(&mut self, id: u64, y: f32) -> bool {
        #[allow(clippy::cast_precision_loss)]
        let vh = self.viewport.height as f32;
        let active = self.tabs.get(self.active).map(|t| t.id);
        let Some(tab) = self.tab_of_host(id) else { return false };
        let Some(host) = tab.page.as_ref() else { return false };
        let v = host.view();
        // Script and fragments scroll the viewport even where the user
        // cannot (`overflow: hidden`), as in Chrome.
        let max = (v.document_height - vh).max(0.0);
        let before = tab.scroll_y;
        tab.scroll_y = y.clamp(0.0, max);
        let sy = tab.scroll_y;
        // A page that scrolled itself (script, a wheel from DevTools) is
        // there already, and may have moved on since: only a page still
        // where the tab was (a fragment, find) is moved.
        host.send(move |p, _| {
            if p.viewport_scroll().1 == before {
                p.set_viewport_scroll(0.0, sy);
            }
            PageAction::Ignored
        });
        active == Some(tab.id) && sy != before
    }

    /// Navigates the active tab as its page asked (a link, a form, a
    /// script): the page is the navigation's initiator, and the navigation
    /// the user's if they used the page just before.
    pub fn navigate_from_page(&mut self, url: Url, post: Option<String>) -> LoadRequest {
        if std::env::var_os("CHROMINOS_NAV_LOG").is_some() {
            eprintln!("[nav] the page navigates the tab to {}{} (post: {})", url.host_str().unwrap_or(""), url.path(), post.is_some());
        }
        let view = self.tabs[self.active].page.as_ref().map(PageHost::view);
        let initiator = view.as_ref().and_then(|v| v.navigation_initiator.clone().or_else(|| v.url.clone()));
        let active = view.is_some_and(|v| v.user_active);
        let mut req = match post {
            Some(body) => self.navigate_post(url, body),
            None => self.navigate(url),
        };
        req.context = chrominos_engine::NavigationContext { scripted: !active, ..chrominos_engine::NavigationContext::from_page(initiator.as_ref()) };
        req
    }

    /// Submits a POST form in the active tab. The history entry records
    /// only the URL, so going back or forward to it, or reloading, loads it
    /// with GET (Chrome would offer to resubmit instead).
    pub fn navigate_post(&mut self, url: Url, body: String) -> LoadRequest {
        let mut req = self.navigate(url);
        req.post = Some(body);
        req
    }

    /// Navigates the active tab to a new URL (truncating forward history).
    pub fn navigate(&mut self, url: Url) -> LoadRequest {
        let tab = &mut self.tabs[self.active];
        if !tab.history.is_empty() {
            tab.history.truncate(tab.index + 1);
        }
        tab.history.push(url.clone());
        tab.index = tab.history.len() - 1;
        self.request(url)
    }

    /// Goes back in the active tab.
    pub fn back(&mut self) -> Option<LoadRequest> {
        let tab = &mut self.tabs[self.active];
        if !tab.can_go_back() {
            return None;
        }
        tab.index -= 1;
        let url = tab.history[tab.index].clone();
        Some(self.request(url))
    }

    /// Goes forward in the active tab.
    pub fn forward(&mut self) -> Option<LoadRequest> {
        let tab = &mut self.tabs[self.active];
        if !tab.can_go_forward() {
            return None;
        }
        tab.index += 1;
        let url = tab.history[tab.index].clone();
        Some(self.request(url))
    }

    /// Reloads the active tab.
    #[track_caller]
    pub fn reload(&mut self) -> Option<LoadRequest> {
        if std::env::var_os("CHROMINOS_NAV_LOG").is_some() {
            eprintln!("[nav] reload asked at {}", std::panic::Location::caller());
        }
        let url = self.active_tab().url()?.clone();
        Some(self.request(url))
    }

    /// Opens the print preview over the active tab (⌘P, ADR-0049): the
    /// tab's page is held aside and `chrominos://print` shows in its place.
    /// `begin` gets a handle to the document's page before the preview
    /// loads (its script asks for the pages at once). Returns `false`
    /// when there is nothing to print (no page yet, a load under way, or
    /// already printing).
    pub fn print(&mut self, begin: impl FnOnce(crate::renderer::PageHandle)) -> bool {
        let viewport = self.viewport;
        let sink = self.sink.clone();
        let tab = &mut self.tabs[self.active];
        if tab.printing.is_some() || tab.loading {
            return false;
        }
        let Some(doc) = tab.page.take() else { return false };
        begin(doc.handle());
        let url = Url::parse("chrominos://print/").expect("valid");
        let preview = Page::from_html(PRINT_HTML, Some(url), viewport);
        tab.page = Some(PageHost::new(preview, sink));
        tab.printing = Some((doc, tab.scroll_y));
        tab.scroll_y = 0.0;
        true
    }

    /// Closes tab `tab_id`'s print preview: its page comes back as it was.
    /// Returns whether it was printing.
    pub fn end_print(&mut self, tab_id: u64) -> bool {
        let viewport = self.viewport;
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else { return false };
        let Some((doc, scroll)) = tab.printing.take() else { return false };
        crate::print::end();
        // The document may have been laid out for a window size since.
        doc.send(move |p, _| {
            p.set_viewport(viewport);
            PageAction::Ignored
        });
        tab.page = Some(doc);
        tab.scroll_y = scroll;
        true
    }

    /// Shows an early preview of navigation `nav_id` while it keeps
    /// loading (Chrome's first paint). Returns whether it was applied.
    pub fn preview(&mut self, tab_id: u64, nav_id: u64, mut page: Page) -> bool {
        let viewport = self.viewport;
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else { return false };
        if tab.pending_nav != nav_id || !tab.loading {
            return false; // superseded, or the finished page is already in
        }
        page.set_viewport(viewport);
        // A later preview of the same load keeps what the user did on the
        // one before (typing, focus, scrolling), as the finished page does.
        // (A preview has no scripts: its thread hands it back at once.)
        let before = if tab.previewing { tab.page.take().and_then(PageHost::into_page) } else { None };
        match before {
            Some(before) => {
                page.adopt_user_state(&before);
                page.set_viewport_scroll(0.0, tab.scroll_y);
            }
            None => tab.scroll_y = 0.0,
        }
        tab.page = Some(PageHost::new(page, self.sink.clone()));
        tab.previewing = true;
        true
    }

    /// Navigation `nav_id` turned out to be a download: the tab stays on
    /// the page it shows and its history as it was, as in Chrome (a
    /// download commits no navigation). Returns whether it was the tab's
    /// current navigation.
    pub fn abandon(&mut self, tab_id: u64, nav_id: u64, url: &Url) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else { return false };
        if tab.pending_nav != nav_id {
            return false;
        }
        tab.loading = false;
        tab.pending_url = None;
        let shown = tab.page.as_ref().and_then(|h| h.view().url.clone());
        if tab.index > 0 && tab.history.get(tab.index) == Some(url) && shown.as_ref() != Some(url) {
            tab.history.truncate(tab.index);
            tab.index -= 1;
        }
        true
    }

    /// Delivers a finished load. Returns `true` if it was applied.
    pub fn complete(&mut self, tab_id: u64, nav_id: u64, result: Result<Page, String>, url: &Url) -> bool {
        let viewport = self.viewport;
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else { return false };
        if tab.pending_nav != nav_id {
            return false; // superseded
        }
        tab.loading = false;
        let mut page = result.unwrap_or_else(|e| error_page(url, &e, viewport));
        page.set_viewport(viewport);
        // What the user did on the preview carries over: typing, focus,
        // scrolling (in Chrome the two are one document).
        let preview = if tab.previewing { tab.page.take().and_then(PageHost::into_page) } else { None };
        match preview {
            Some(preview) => {
                page.adopt_user_state(&preview);
                tab.scroll_y = tab.scroll_y.min((page.document_height() - viewport.height as f32).max(0.0));
            }
            None => {
                // A URL with a fragment starts at its target.
                page.scroll_to_fragment();
                let max = if page.viewport_scrolls() { (page.document_height() - viewport.height as f32).max(0.0) } else { 0.0 };
                tab.scroll_y = page.take_scroll_request().map_or(0.0, |y| y.clamp(0.0, max));
            }
        }
        page.set_viewport_scroll(0.0, tab.scroll_y);
        tab.previewing = false;
        // After HTTP redirects the entry (and the omnibox) shows where the
        // page actually came from, as in Chrome.
        if let (Some(final_url), Some(entry)) = (page.url(), tab.history.get_mut(tab.index)) {
            final_url.clone_into(entry);
        }
        tab.page = Some(PageHost::new(page, self.sink.clone()));
        if tab.favicon_nav != nav_id {
            tab.favicon = None;
        }
        true
    }

    /// Task manager › End process on a tab (ADR-0052): its page (and the
    /// page's thread) ends, and Chrome's "Aw, Snap!" page takes its place
    /// at the same URL; Reload loads it again.
    pub fn end_tab_page(&mut self, tab_id: u64) {
        let viewport = self.viewport;
        let sink = self.sink.clone();
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
        let title = tab.title();
        let page = crate::task_manager::ended_page(tab.url(), &title, viewport);
        tab.printing = None;
        tab.loading = false;
        tab.scroll_y = 0.0;
        tab.page = Some(PageHost::new(page, sink));
    }

    /// The next zoom level in or out (`steps` = 1 or -1), or 100%.
    pub fn step_zoom(&mut self, steps: i32) {
        self.zoom = if steps == 0 {
            self.default_zoom
        } else {
            let i = ZOOM_LEVELS.iter().position(|&z| (z - self.zoom).abs() < 0.01).unwrap_or(7);
            #[allow(clippy::cast_possible_wrap, clippy::cast_sign_loss)]
            let j = (i as i32 + steps).clamp(0, ZOOM_LEVELS.len() as i32 - 1) as usize;
            ZOOM_LEVELS[j]
        };
    }

    /// Sets a tab's icon, if `nav_id` is still the navigation it shows.
    pub fn set_favicon(&mut self, tab_id: u64, nav_id: u64, icon: std::sync::Arc<chrominos_gfx::Bitmap>) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id && t.pending_nav == nav_id && !t.loading) else { return false };
        tab.favicon = Some(icon);
        tab.favicon_nav = nav_id;
        true
    }

    /// Resizes the content viewport (re-laying out every loaded tab lazily:
    /// the active one now, others when activated).
    pub fn set_viewport(&mut self, viewport: Viewport) {
        self.viewport = viewport;
        if let Some(h) = self.active_page() {
            h.send(move |p, _| {
                p.set_viewport(viewport);
                PageAction::Ignored
            });
        }
    }

    /// Activates tab `i`.
    /// Shows a page of Settings (`chrominos://settings/<page>`) as Chrome's
    /// `ShowSingletonTabOverwritingNTP` does: in the Settings tab if one is
    /// open, else in the active tab if it shows the New Tab page, else in a
    /// new tab.
    pub fn show_settings(&mut self, url: Url) -> LoadRequest {
        self.show_singleton(url)
    }

    /// Shows the browser page `url` in the tab that already shows that
    /// page (same host), else as [`Browser::show_settings`] describes.
    pub fn show_singleton(&mut self, url: Url) -> LoadRequest {
        let settings = self.tabs.iter().position(|t| t.url().is_some_and(|u| u.scheme() == "chrominos" && u.host_str() == url.host_str()));
        if let Some(i) = settings {
            self.select(i);
            return self.navigate(url);
        }
        if self.active_tab().url().is_none_or(|u| u.as_str() == NEW_TAB_URL) {
            return self.navigate(url);
        }
        self.new_tab(url)
    }

    pub fn select(&mut self, i: usize) {
        if i < self.tabs.len() {
            self.active = i;
            let vp = self.viewport;
            if let Some(h) = self.tabs[i].page.as_ref() {
                h.send(move |p, _| {
                    p.set_viewport(vp);
                    PageAction::Ignored
                });
            }
        }
    }

    /// Wheel scrolling at viewport position `(x, y)`: the innermost scroll
    /// container under the pointer that can move takes it, otherwise the
    /// viewport scrolls (Chrome's scroll chaining). Outside the page's
    /// scroll regions the viewport scrolls at once; inside, the page's
    /// thread decides, and scrolls the viewport through
    /// [`crate::renderer::PageEvent::ScrollViewport`] if no element moves.
    pub fn wheel(&mut self, x: f32, y: f32, dx: f32, dy: f32) -> Scrolled {
        let tab = &mut self.tabs[self.active];
        let (scroll_y, doc_y) = (tab.scroll_y, y + tab.scroll_y);
        if let Some(h) = tab.page.as_ref()
            && h.view().may_scroll_element(x, doc_y, scroll_y)
        {
            h.send(move |p, ctx| {
                if p.scroll_at(x, doc_y, dx, dy) {
                    return PageAction::Repaint;
                }
                ctx.post(crate::renderer::PageEvent::ScrollViewport(dy));
                PageAction::Ignored
            });
            return Scrolled::Page;
        }
        if self.scroll_by(dy) { Scrolled::Viewport } else { Scrolled::Nothing }
    }

    /// Scrolls the active tab, clamped to the document; whether its offset
    /// changed.
    pub fn scroll_by(&mut self, dy: f32) -> bool {
        #[allow(clippy::cast_precision_loss)]
        let vh = self.viewport.height as f32;
        let tab = &mut self.tabs[self.active];
        let max = tab.page.as_ref().map(PageHost::view).filter(|v| v.viewport_scrolls).map_or(0.0, |v| (v.document_height - vh).max(0.0));
        let before = tab.scroll_y;
        tab.scroll_y = (tab.scroll_y + dy).clamp(0.0, max);
        // Scripts measure against the viewport (`scrollY`, client rects).
        let sy = tab.scroll_y;
        if let Some(h) = tab.page.as_ref()
            && sy != before
        {
            h.send(move |p, _| {
                p.wheel_viewport_scroll(before, sy);
                PageAction::Ignored
            });
        }
        sy != before
    }

    /// Synchronises the UI model with browser state (keeps omnibox edits
    /// while it is focused).
    pub fn sync_ui(&self, ui: &mut BrowserUi) {
        ui.tabs = self
            .tabs
            .iter()
            .map(|t| TabModel {
                title: t.title(),
                url: t.url().map(Url::to_string).unwrap_or_default(),
                loading: t.loading,
                favicon: t.favicon.clone(),
            })
            .collect();
        ui.active = self.active;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            ui.zoom_percent = (self.zoom * 100.0).round() as u32;
        }
        let tab = self.active_tab();
        ui.can_go_back = tab.can_go_back();
        ui.can_go_forward = tab.can_go_forward();
        if !ui.omnibox.focused {
            ui.omnibox.text = match tab.url() {
                Some(u) if u.as_str() == NEW_TAB_URL => String::new(),
                Some(u) => u.to_string(),
                None => String::new(),
            };
        }
    }
}

/// What a wheel turn scrolled ([`Browser::wheel`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scrolled {
    /// Nothing: at the end already.
    Nothing,
    /// The viewport: the page's display list is unchanged, and a
    /// compositor can move what it drew (ADR-0036).
    Viewport,
    /// Over a scrollable element: handed to the page's thread, which
    /// scrolls the element or, at its end, the viewport (ADR-0037).
    Page,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn load_now(b: &mut Browser, req: &LoadRequest) {
        let page = Page::from_html("<title>T</title>x", Some(req.url.clone()), req.viewport);
        assert!(b.complete(req.tab_id, req.nav_id, Ok(page), &req.url));
    }

    #[test]
    fn zoom_steps_through_chrome_levels() {
        let mut b = Browser::new(Viewport::new(800, 600));
        b.step_zoom(1);
        assert!((b.zoom - 1.1).abs() < 1e-6);
        b.step_zoom(-1);
        b.step_zoom(-1);
        assert!((b.zoom - 0.9).abs() < 1e-6);
        for _ in 0..30 {
            b.step_zoom(1);
        }
        assert!((b.zoom - 5.0).abs() < 1e-6, "clamped at 500%");
        b.step_zoom(0);
        assert!((b.zoom - 1.0).abs() < 1e-6);
    }

    #[test]
    fn history_back_forward() {
        let mut b = Browser::new(Viewport::new(800, 600));
        let r = b.new_tab(url("data:text/html,a"));
        load_now(&mut b, &r);
        let r = b.navigate(url("data:text/html,b"));
        load_now(&mut b, &r);
        assert!(b.active_tab().can_go_back());
        let r = b.back().unwrap();
        assert_eq!(r.url.as_str(), "data:text/html,a");
        load_now(&mut b, &r);
        assert!(b.active_tab().can_go_forward());
        // Navigating truncates forward history.
        let r = b.navigate(url("data:text/html,c"));
        load_now(&mut b, &r);
        assert!(!b.active_tab().can_go_forward());
    }

    // FR-UI-21: a navigation that is a download commits nothing.
    #[test]
    fn downloads_leave_the_tab_as_it_was() {
        let mut b = Browser::new(Viewport::new(800, 600));
        let r = b.new_tab(url("https://a.test/"));
        load_now(&mut b, &r);
        let d = b.navigate(url("https://a.test/file.zip"));
        assert!(b.active_tab().loading);
        assert!(b.abandon(d.tab_id, d.nav_id, &d.url));
        let tab = b.active_tab();
        assert!(!tab.loading);
        assert_eq!(tab.url().map(Url::as_str), Some("https://a.test/"));
        assert!(!tab.can_go_back(), "no history entry for the download");
        // A superseded navigation is not the tab's to abandon.
        let first = b.navigate(url("https://a.test/x.zip"));
        let _second = b.navigate(url("https://a.test/next"));
        assert!(!b.abandon(first.tab_id, first.nav_id, &first.url));
    }

    #[test]
    fn stale_results_are_dropped() {
        let mut b = Browser::new(Viewport::new(800, 600));
        let first = b.new_tab(url("data:text/html,a"));
        let second = b.navigate(url("data:text/html,b"));
        let page = Page::from_html("old", None, first.viewport);
        assert!(!b.complete(first.tab_id, first.nav_id, Ok(page), &first.url));
        load_now(&mut b, &second);
        assert!(!b.active_tab().loading);
    }

    // FR-UI-13
    #[test]
    fn meta_refresh_replaces_the_entry_unless_superseded() {
        let mut b = Browser::new(Viewport::new(800, 600));
        let r = b.new_tab(url("data:text/html,a"));
        load_now(&mut b, &r);
        let next = b.follow_refresh(r.tab_id, r.nav_id, url("data:text/html,b")).expect("refresh follows");
        load_now(&mut b, &next);
        assert!(!b.active_tab().can_go_back(), "the refresh replaced the history entry");
        // A refresh timer from an older navigation is ignored.
        assert!(b.follow_refresh(r.tab_id, r.nav_id, url("data:text/html,c")).is_none());
    }

    // FR-UI-14
    #[test]
    fn redirects_update_the_history_entry() {
        let mut b = Browser::new(Viewport::new(800, 600));
        let r = b.new_tab(url("https://google.com/"));
        let page = Page::from_html("<title>G</title>", Some(url("https://www.google.com/")), r.viewport);
        assert!(b.complete(r.tab_id, r.nav_id, Ok(page), &r.url));
        assert_eq!(b.active_tab().url().map(Url::as_str), Some("https://www.google.com/"));
    }

    /// Report an issue: Send opens a new GitHub issue with the report in
    /// its title and body (the URL, no system information unchecked).
    #[test]
    fn feedback_send_opens_a_prefilled_issue() {
        let mut p = internal_page(&url("chrominos://feedback?url=https%3A%2F%2Fa.test%2Fx"), Viewport::new(800, 600));
        let (tx, _rx) = std::sync::mpsc::channel();
        p.set_devtools(Some(tx));
        let js = "document.getElementById('desc').value = 'It broke\\nbadly'; document.getElementById('sys').checked = false; \
                  document.getElementById('desc').dispatchEvent(new Event('input')); document.getElementById('send').click()";
        let action = p.devtools_message(serde_json::json!({"id": 1, "method": "Runtime.evaluate", "params": {"expression": js}}).to_string());
        let chrominos_engine::PageAction::Navigate(to) = action else { panic!("{action:?}") };
        assert_eq!(to.as_str(), "https://github.com/dickhfchan/chrominos/issues/new?title=It%20broke&body=It%20broke%0Abadly%0A%0AURL%3A%20https%3A%2F%2Fa.test%2Fx");
    }

    #[test]
    fn errors_render_error_page() {
        let mut b = Browser::new(Viewport::new(800, 600));
        let r = b.new_tab(url("https://invalid.example/"));
        assert!(b.complete(r.tab_id, r.nav_id, Err("boom".into()), &r.url));
        let title = b.active_tab().page.as_ref().unwrap().view().title.clone();
        assert_eq!(title, "https://invalid.example/");
    }

    /// NFR-MEM-2: the tab sent to the background drops its decoded
    /// images; the one shown keeps them.
    #[test]
    fn a_background_tab_drops_its_decoded_images() {
        let image = "<img src=\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='50' height='50'%3E%3Crect width='50' height='50' fill='red'/%3E%3C/svg%3E\">";
        let mut b = Browser::new(Viewport::new(800, 600));
        let decoded = |b: &Browser, i: usize| {
            b.tabs[i].page.as_ref().unwrap().call(|p| {
                let bitmaps: Vec<bool> = p
                    .display_list()
                    .items
                    .iter()
                    .filter_map(|i| match i {
                        chrominos_gfx::DisplayItem::Image { bitmap, .. } => Some(bitmap.is_discardable() && bitmap.is_decoded()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(bitmaps.len(), 1, "the page draws its image");
                bitmaps[0]
            })
        };
        for _ in 0..2 {
            let r = b.new_tab(url("https://a.test/"));
            let page = Page::from_html(image, Some(r.url.clone()), r.viewport);
            assert!(b.complete(r.tab_id, r.nav_id, Ok(page), &r.url));
        }
        let (first, second) = (b.tabs[0].id, b.tabs[1].id);
        assert_eq!(b.background_hidden_tabs(), None, "the first tab shown");
        b.select(0);
        assert_eq!(b.background_hidden_tabs(), Some(second));
        assert_eq!(decoded(&b, 1), Some(false), "hidden");
        assert_eq!(decoded(&b, 0), Some(true), "shown");
        b.select(1);
        assert_eq!(b.background_hidden_tabs(), Some(first));
        assert_eq!(decoded(&b, 0), Some(false));
    }

    #[test]
    fn closing_tabs_keeps_valid_active_index() {
        let mut b = Browser::new(Viewport::new(800, 600));
        b.new_tab(url("data:text/html,a"));
        b.new_tab(url("data:text/html,b"));
        b.new_tab(url("data:text/html,c"));
        assert_eq!(b.active, 2);
        assert!(b.close_tab(2));
        assert_eq!(b.active, 1);
        assert!(b.close_tab(0));
        assert_eq!(b.active, 0);
        assert!(!b.close_tab(0));
    }

    #[test]
    fn new_tab_page_renders() {
        let req = LoadRequest {
            tab_id: 1,
            nav_id: 1,
            url: url(NEW_TAB_URL),
            viewport: Viewport::new(800, 600),
            post: None,
            context: chrominos_engine::NavigationContext::default(),
            popup: None,
        };
        assert_eq!(execute(&req).unwrap().title(), "New Tab");
    }
}
