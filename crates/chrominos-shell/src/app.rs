//! The windowed browser: winit event loop, softbuffer presentation, input
//! routing and background page loading (≈ Chromium's `BrowserView` +
//! `RenderWidgetHostViewMac` input plumbing, radically simplified).
//!
//! Threading: the UI thread owns the browser's state. Each navigation runs
//! fetch→parse→style→layout→paint on a short-lived loader thread and posts
//! the finished `Page` back as a [`UserEvent`], so the UI never blocks on the
//! network. A loaded page then lives on a thread of its own
//! ([`crate::renderer`], ADR-0037): input goes to it as messages, and what
//! it asks for comes back as [`UserEvent::Page`].

use crate::browser::{self, Browser, LoadRequest};
use crate::frame;
use crate::renderer::{PageEvent, PageHost};
use chrominos_engine::{EditKey, Page, PageAction, Viewport};
use chrominos_net::Url;
use chrominos_ui::{BrowserUi, MenuCommand, UiAction};
use std::num::NonZeroU32;
use std::rc::Rc;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, Window, WindowId};

/// Events posted to the UI thread.
pub enum UserEvent {
    /// A navigation finished.
    Loaded {
        /// The request that was executed.
        req: LoadRequest,
        /// The rendered page, or why there is none.
        result: Box<Result<Page, crate::browser::Failure>>,
    },
    /// A download started, progressed or ended (ADR-0043).
    Downloads,
    /// The history page opens these in new background tabs (ADR-0044).
    OpenTabs(Vec<Url>),
    /// Bookmarks changed (the star follows).
    Bookmarks,
    /// A setting changed (ADR-0048).
    Prefs,
    /// Settings › Downloads › Change: show the folder chooser.
    ChooseDownloadDir,
    /// A second passed with the Task manager open: sample it again.
    TaskManagerTick,
    /// Tab `tab`'s print preview ended (ADR-0049).
    Print {
        /// The tab printed.
        tab: u64,
        /// Cancelled, or the PDF to save or print.
        outcome: crate::print::Outcome,
    },
    /// A link's download got its response: save it, asking where first
    /// if the setting says so.
    Download(chrominos_net::download::Incoming, Option<String>),
    /// An early preview of a navigation in progress.
    Preview {
        /// The request being executed.
        req: LoadRequest,
        /// The page before its scripts, images and web fonts finish.
        page: Box<Page>,
    },
    /// A tab's icon was fetched and decoded.
    Favicon {
        /// The tab.
        tab_id: u64,
        /// The navigation whose page named the icon.
        nav_id: u64,
        /// The icon, at 32×32 or its own size.
        icon: std::sync::Arc<chrominos_gfx::Bitmap>,
    },
    /// The compositor thread shows these videos of the active page
    /// through layers (ADR-0034, ADR-0036): their new frames need no
    /// repaint.
    #[cfg(target_os = "macos")]
    VideoLayers(Vec<usize>),
    /// A video shown through a layer has a new frame due (ADR-0081).
    #[cfg(target_os = "linux")]
    VideoFrame,
    /// A page's thread tells the browser something (ADR-0037).
    Page {
        /// Its host ([`PageHost::id`]).
        host: u64,
        /// What.
        event: PageEvent,
    },
    /// DevTools asked for a navigation (Page.navigate) or, without a URL,
    /// a reload (Page.reload) in a tab.
    DevToolsNavigate {
        /// The tab.
        tab: u64,
        /// Where to go; `None` reloads.
        url: Option<Url>,
    },
    /// A tab's docked DevTools drew a new picture.
    DevToolsFrame {
        /// The tab.
        tab: u64,
    },
    /// What the window shows of extensions changed (ADR-0062).
    Extensions,
    /// `chrominos://extensions`' "Load unpacked": show the folder chooser.
    LoadUnpacked,
    /// An extension asked for a tab to be made, changed, closed or
    /// reloaded (`chrome.tabs`).
    ExtensionTabs(chrominos_engine::extension_api::BrowserRequest),
    /// An extension's popup page loaded.
    PopupLoaded {
        /// The extension.
        ext: String,
        /// Its page, laid out at the popup's size.
        page: Box<Page>,
    },
    /// The popup drew a new picture.
    PopupFrame {
        /// The popup's host.
        host: u64,
        /// Its size in CSS px.
        size: (u32, u32),
        /// What it drew.
        frame: Option<std::sync::Arc<chrominos_gfx::Bitmap>>,
    },
    /// A page's `<meta http-equiv=refresh>` delay ran out.
    Refresh {
        /// The tab.
        tab_id: u64,
        /// The navigation that loaded the refreshing page.
        nav_id: u64,
        /// Where to go.
        url: Url,
    },
}

struct WindowState {
    window: Rc<Window>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    /// The frame on screen, repainted where the next one differs.
    frame: Option<frame::Retained>,
    /// The damage of the frames presented through softbuffer, newest
    /// first (`None`: all of it), to bring a buffer of some age up to date.
    damage_history: Vec<Option<Vec<[u32; 4]>>>,
    /// macOS: frames go to the window's layer through IOSurface
    /// (ADR-0032); Linux: to the Wayland surface, videos behind it
    /// (ADR-0081). softbuffer is what is left if that fails.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    presenter: Option<crate::present::Presenter>,
    /// macOS, with `CHROMINOS_GPU=1`: the compositor thread, which draws
    /// frames on the GPU and presents them (ADR-0036); it then holds the
    /// presenter.
    #[cfg(target_os = "macos")]
    compositor: Option<crate::compositor::Compositor>,
    /// Says when the videos shown through layers have a frame due.
    #[cfg(target_os = "linux")]
    pacer: crate::pacer::Pacer,
    // Must outlive the surface.
    _context: softbuffer::Context<Rc<Window>>,
}

struct App {
    proxy: EventLoopProxy<UserEvent>,
    state: Option<WindowState>,
    browser: Browser,
    ui: BrowserUi,
    /// The pages to open, one tab each (the first is shown).
    start_urls: Vec<Url>,
    modifiers: ModifiersState,
    cursor: PhysicalPosition<f64>,
    /// The primary button went down in the page and is still down: the
    /// page gets the moves and the release wherever the pointer goes.
    page_pressed: bool,
    /// The last press on the page (when and where) and its click count:
    /// presses close in time and place count up (a double click).
    last_press: Option<(std::time::Instant, f32, f32, u8)>,
    /// Wheel movement over the "Bookmark all tabs" tree not yet a row.
    all_tabs_wheel: f32,
    /// The window's name (⋮ › More tools › Name window…): shown as its
    /// title in place of the tab's, as Chrome's `user_title`.
    window_name: String,
    /// The Task manager's window, while open (ADR-0052).
    task_manager: Option<crate::task_manager::TaskManager>,
    /// Its last click (when and which row), for double clicks.
    task_click: Option<(std::time::Instant, usize)>,
    /// The pointer is over the page (it was told when it left).
    page_hovered: bool,
    /// The cursor the page last asked for where the pointer is.
    page_cursor: CursorIcon,
    /// The DevTools server, once started (ADR-0041).
    devtools: Option<(chrominos_devtools::Server, std::sync::Arc<crate::devtools::ShellBackend>)>,
    /// `--auto-open-devtools-for-tabs`: open DevTools once the first page
    /// has loaded.
    open_devtools: bool,
    /// DevTools docked beside the page (ADR-0041).
    dock: crate::dock::Dock,
    /// A download was started in this window (the toolbar shows its
    /// button from then on, as Chrome does).
    downloaded: bool,
    /// The page whose title history has, and that title: a later title
    /// the page sets goes to history too.
    titled: Option<(u64, Url, String)>,
    /// The last query searched for, offered when the find bar opens again
    /// (Chrome's find pasteboard).
    last_find: String,
    /// The extension popup open: its extension and page (ADR-0062).
    popup: Option<(String, PageHost)>,
}

/// Runs the browser until the window closes, with a tab for each of
/// `start_urls` (at least one).
///
/// # Errors
/// Fails if the event loop cannot be created.
/// Where the window keeps what it remembers (none in Incognito).
pub struct Profile {
    /// The download list (ADR-0043).
    pub downloads: Option<std::path::PathBuf>,
    /// Browsing history (ADR-0044).
    pub history: Option<std::path::PathBuf>,
    /// Bookmarks, in Chrome's format (ADR-0046).
    pub bookmarks: Option<std::path::PathBuf>,
    /// The profile folder, where extensions are kept (ADR-0062).
    pub extensions: Option<std::path::PathBuf>,
    /// `--load-extension`: unpacked extensions for this run only.
    pub load_extensions: Vec<std::path::PathBuf>,
}

pub fn run(start_urls: Vec<Url>, debugging_port: Option<u16>, open_devtools: bool, profile: Profile) -> Result<(), Box<dyn std::error::Error>> {
    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    let waker = event_loop.create_proxy();
    crate::downloads::init(profile.downloads, Box::new(move || {
        let _ = waker.send_event(UserEvent::Downloads);
    }));
    let opener = event_loop.create_proxy();
    crate::history::init(profile.history, Box::new(move |urls| {
        let _ = opener.send_event(UserEvent::OpenTabs(urls));
    }));
    let told = event_loop.create_proxy();
    crate::bookmarks::init(profile.bookmarks, Box::new(move || {
        let _ = told.send_event(UserEvent::Bookmarks);
    }));
    let told = event_loop.create_proxy();
    crate::prefs::on_change(Box::new(move || {
        let _ = told.send_event(UserEvent::Prefs);
    }));
    let told = event_loop.create_proxy();
    crate::dialogs::on_request(Box::new(move || {
        let _ = told.send_event(UserEvent::ChooseDownloadDir);
    }));
    let told = event_loop.create_proxy();
    let pick = event_loop.create_proxy();
    crate::extensions::init(
        profile.extensions,
        Box::new(move || {
            let _ = told.send_event(UserEvent::Extensions);
        }),
        Box::new(move || {
            let _ = pick.send_event(UserEvent::LoadUnpacked);
        }),
    );
    for dir in &profile.load_extensions {
        if let Err(e) = crate::extensions::load_for_run(dir) {
            eprintln!("[extensions] {}: {e}", dir.display());
        }
    }
    let tabs = std::sync::Mutex::new(event_loop.create_proxy());
    chrominos_engine::extension_api::set_browser(move |r| {
        let _ = tabs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).send_event(UserEvent::ExtensionTabs(r));
    });
    chrominos_engine::webui::set_handler(crate::extensions::webui);
    // Mail for scripts wakes the pages' threads, not the browser's.
    chrominos_engine::set_script_waker(crate::renderer::wake_all);
    let mut browser = Browser::new(Viewport::new(1200, 800));
    browser.default_zoom = crate::prefs::default_zoom();
    browser.zoom = browser.default_zoom;
    let pages = event_loop.create_proxy();
    browser.set_sink(std::sync::Arc::new(move |host, event| {
        let _ = pages.send_event(UserEvent::Page { host, event });
    }));
    let mut app = App {
        proxy: event_loop.create_proxy(),
        state: None,
        browser,
        ui: BrowserUi::default(),
        start_urls,
        modifiers: ModifiersState::empty(),
        cursor: PhysicalPosition::new(0.0, 0.0),
        page_pressed: false,
        last_press: None,
        all_tabs_wheel: 0.0,
        window_name: String::new(),
        task_manager: None,
        task_click: None,
        page_hovered: false,
        page_cursor: CursorIcon::Default,
        devtools: None,
        open_devtools,
        dock: crate::dock::Dock::new(event_loop.create_proxy()),
        downloaded: false,
        titled: None,
        last_find: String::new(),
        popup: None,
    };
    if let Some(port) = debugging_port {
        app.start_devtools(port);
    }
    let ran = event_loop.run_app(&mut app);
    crate::dock::shutdown();
    ran?;
    Ok(())
}

impl App {
    fn scale(&self) -> f32 {
        #[allow(clippy::cast_possible_truncation)]
        self.state.as_ref().map_or(1.0, |s| s.window.scale_factor() as f32)
    }

    /// Window size in CSS px.
    fn css_size(&self) -> (f32, f32) {
        let Some(s) = &self.state else { return (1200.0, 800.0) };
        let size = s.window.inner_size();
        let k = self.scale();
        #[allow(clippy::cast_precision_loss)]
        (size.width as f32 / k, size.height as f32 / k)
    }

    fn update_viewport(&mut self) {
        chrominos_engine::set_device_scale(self.scale());
        let vp = self.wanted_viewport();
        self.browser.set_viewport(vp);
    }

    /// The page's viewport: the window below the chrome, less docked
    /// DevTools, at the zoom.
    fn wanted_viewport(&self) -> Viewport {
        let (w, h) = self.css_size();
        let w = w - self.pane_width().unwrap_or(0.0);
        let z = self.browser.zoom;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Viewport::new((w / z).max(1.0) as u32, ((h - self.ui.content_top()) / z).max(1.0) as u32)
    }

    /// The docked DevTools pane's width, if the active tab has it open.
    fn pane_width(&self) -> Option<f32> {
        let (w, _) = self.css_size();
        let tab = self.browser.tabs.get(self.browser.active)?.id;
        self.dock.is_open(tab).then(|| self.dock.width(w))
    }

    /// The pane as the chrome draws it, and its front-end sized to it.
    fn sync_dock(&mut self) {
        let (w, h) = self.css_size();
        let Some(tab) = self.browser.tabs.get(self.browser.active).map(|t| t.id) else { return };
        self.ui.devtools = self.pane_width().map(|width| chrominos_ui::DevToolsPane { width, window_height: h, frame: self.dock.frame(tab) });
        if let Some(pane) = &self.ui.devtools {
            let c = pane.content(w, self.ui.content_top());
            self.dock.sync(tab, c.w, c.h, self.scale());
        } else {
            self.dock.sync(tab, 0.0, 0.0, self.scale());
        }
    }

    /// Where the pointer is over docked DevTools: on the divider, or at a
    /// point (CSS px) in the front-end.
    fn over_dock(&self) -> Option<Option<(f32, f32)>> {
        let k = f64::from(self.scale());
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = ((self.cursor.x / k) as f32, (self.cursor.y / k) as f32);
        let (w, _) = self.css_size();
        let pane = self.ui.devtools.as_ref()?;
        let r = pane.rect(w, self.ui.content_top());
        if self.ui.menu_open || y < r.y {
            return None;
        }
        if (x - r.x).abs() <= 3.0 {
            return Some(None);
        }
        let c = pane.content(w, self.ui.content_top());
        (x >= c.x).then_some(Some((x - c.x, y - c.y)))
    }

    fn start(&mut self, req: LoadRequest) {
        let proxy = self.proxy.clone();
        std::thread::Builder::new()
            .name(format!("loader-{}", req.nav_id))
            .spawn(move || {
                // Scripts started here belong to this tab (extensions
                // see which, ADR-0060).
                chrominos_engine::extension_api::set_thread_tab(Some(req.tab_id));
                let early = proxy.clone();
                let preview_req = req.clone();
                let result = browser::execute_progressive(&req, move |page| {
                    let _ = early.send_event(UserEvent::Preview { req: preview_req.clone(), page: Box::new(page) });
                });
                let _ = proxy.send_event(UserEvent::Loaded { req, result: Box::new(result) });
            })
            .expect("failed to spawn loader thread");
        self.refresh();
    }

    /// Fetches and decodes the loaded page's icon off the UI thread
    /// (through the HTTP cache, like any subresource). A missing or
    /// undecodable icon leaves the globe.
    fn fetch_favicon(&self, tab_id: u64, nav_id: u64) {
        let Some(tab) = self.browser.tabs.iter().find(|t| t.id == tab_id) else { return };
        let Some(url) = tab.page.as_ref().and_then(|h| h.view().favicon_url.clone()) else { return };
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let Ok(res) = chrominos_net::fetch(&url) else { return };
            if !(200..300).contains(&res.status) {
                return;
            }
            let svg = res.mime_type == "image/svg+xml" || res.body.trim_ascii_start().starts_with(b"<");
            let icon =
                if svg { chrominos_gfx::Bitmap::from_svg(&res.text(), 32, 32) } else { chrominos_gfx::Bitmap::decode_icon(&res.body, 32) };
            if let Ok(icon) = icon {
                let _ = proxy.send_event(UserEvent::Favicon { tab_id, nav_id, icon: std::sync::Arc::new(icon) });
            }
        });
    }

    /// Starts the timer for the loaded page's declarative refresh, if any.
    fn schedule_meta_refresh(&self, tab_id: u64, nav_id: u64) {
        let Some(tab) = self.browser.tabs.iter().find(|t| t.id == tab_id) else { return };
        let Some((delay, url)) = tab.page.as_ref().and_then(|h| h.view().meta_refresh.clone()) else { return };
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs_f32(delay.min(86_400.0)));
            let _ = proxy.send_event(UserEvent::Refresh { tab_id, nav_id, url });
        });
    }

    /// The viewport scrolled: the compositor thread moves what it drew from
    /// the last frame it was handed, without a new one (ADR-0036, stage 3:
    /// the page's display list is in document coordinates); otherwise the
    /// window repaints.
    fn viewport_scrolled(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(c) = self.state.as_ref().and_then(|s| s.compositor.as_ref()) {
            c.scroll(self.browser.active_tab().scroll_y);
            return;
        }
        self.refresh();
    }

    /// Gives the videos shown through layers the frames due now.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn show_videos(&mut self) {
        if let Some(state) = self.state.as_mut()
            && let (Some(p), Some(f)) = (state.presenter.as_mut(), state.frame.as_ref())
        {
            p.set_videos(&videos(&self.browser, f.video_holes()));
        }
    }

    fn refresh(&mut self) {
        let active = self.browser.active;
        if let Some(tab) = self.browser.tabs.get_mut(active) {
            tab.sync_url_from_page();
        }
        self.browser.sync_ui(&mut self.ui);
        self.record_title();
        self.ui.bookmarked = self.browser.active_tab().url().is_some_and(|u| crate::bookmarks::lookup(u.as_str()).is_some());
        self.sync_bookmark_bar();
        // The tabs open, for "Continue where you left off".
        crate::prefs::set_session(self.browser.tabs.iter().filter_map(|t| t.url()).filter(|u| u.as_str() != browser::NEW_TAB_URL).map(ToString::to_string).collect());
        if let Some(bar) = &mut self.ui.find {
            bar.result = self.browser.active_page().and_then(|h| h.view().find).map(|r| (r.active, r.total));
        }
        self.ui.downloads = crate::downloads::button(self.downloaded);
        self.sync_extensions();
        let tabs: Vec<u64> = self.browser.tabs.iter().map(|t| t.id).collect();
        self.dock.retain(&tabs);
        self.sync_dock();
        if self.wanted_viewport() != self.browser.viewport {
            self.update_viewport();
        }
        self.publish_targets();
        if let Some(s) = &self.state {
            let incognito = if std::env::var_os("CHROMINOS_INCOGNITO").is_some() { " (Incognito)" } else { "" };
            let title = if self.window_name.is_empty() { self.browser.active_tab().title() } else { self.window_name.clone() };
            s.window.set_title(&format!("{title} - Chrominos{incognito}"));
            s.window.request_redraw();
        }
    }

    fn redraw(&mut self) {
        let (w, h) = self.css_size();
        let scale = self.scale();
        let Some(state) = &mut self.state else { return };
        let started = std::time::Instant::now();
        // Videos show through layers of their own where the window has a
        // presenter for them (ADR-0034, ADR-0081).
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let video_holes = state.presenter.is_some();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let video_holes = false;
        // The compositor thread draws and shows it (ADR-0036).
        #[cfg(target_os = "macos")]
        if let Some(c) = &state.compositor {
            c.commit(frame::Commit::new(&self.browser, &self.ui, w, h, scale));
            state.frame = None;
            return;
        }
        if frame::Retained::compose(&mut state.frame, &self.browser, &self.ui, w, h, scale, video_holes).is_err() {
            return;
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if let (Some(p), Some(f)) = (state.presenter.as_mut(), state.frame.as_ref()) {
            // Before the page: a hole never shows what is behind the
            // window.
            p.set_videos(&videos(&self.browser, f.video_holes()));
            #[cfg(target_os = "linux")]
            {
                let ids: Vec<usize> = f.video_holes().iter().map(|h| h.id).collect();
                let view = self.browser.active_page().map(crate::renderer::PageHost::view);
                state.pacer.watch(view.filter(|_| !ids.is_empty()).map(|v| (v.players.clone(), ids)));
            }
        }
        let Some(canvas) = state.frame.as_ref().map(frame::Retained::canvas) else { return };
        let (Some(pw), Some(ph)) = (NonZeroU32::new(canvas.width()), NonZeroU32::new(canvas.height())) else { return };
        let drawn = started.elapsed();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let shown = {
            let damage = state.frame.as_ref().and_then(frame::Retained::damage);
            let shown = state.presenter.as_mut().is_some_and(|p| p.present(canvas.data(), pw.get(), ph.get(), damage));
            if !shown && state.presenter.take().is_some() {
                // This frame has holes where its videos are; the next has
                // them drawn in.
                state.frame = None;
                state.window.request_redraw();
                return;
            }
            shown
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let shown = false;
        let mut composed = started.elapsed();
        if !shown {
            if state.surface.resize(pw, ph).is_err() {
                return;
            }
            let Ok(mut buffer) = state.surface.buffer_mut() else { return };
            // Only what changed since this buffer was last shown is copied
            // and presented (its age: frames since then), else all of it.
            let damage = state.frame.as_ref().and_then(frame::Retained::damage).map(<[_]>::to_vec);
            state.damage_history.insert(0, damage);
            state.damage_history.truncate(4);
            let age = usize::from(buffer.age());
            let rects: Option<Vec<[u32; 4]>> = (age > 0 && age <= state.damage_history.len())
                .then(|| {
                    state.damage_history[..age].iter().try_fold(Vec::new(), |mut all, d| {
                        d.as_ref().map(|d| {
                            all.extend_from_slice(d);
                            all
                        })
                    })
                })
                .flatten();
            let src = canvas.data().as_chunks::<4>().0;
            let width = pw.get() as usize;
            match &rects {
                Some(rects) => {
                    for &[x0, y0, x1, y1] in rects {
                        for y in y0 as usize..y1 as usize {
                            let row = y * width;
                            for x in x0 as usize..x1 as usize {
                                let px = src[row + x];
                                buffer[row + x] = (u32::from(px[0]) << 16) | (u32::from(px[1]) << 8) | u32::from(px[2]);
                            }
                        }
                    }
                }
                None => {
                    for (dst, px) in buffer.iter_mut().zip(src) {
                        *dst = (u32::from(px[0]) << 16) | (u32::from(px[1]) << 8) | u32::from(px[2]);
                    }
                }
            }
            composed = started.elapsed();
            let _ = match &rects {
                Some(rects) => {
                    let damage: Vec<softbuffer::Rect> = rects
                        .iter()
                        .filter_map(|&[x0, y0, x1, y1]| {
                            Some(softbuffer::Rect {
                                x: x0,
                                y: y0,
                                width: NonZeroU32::new(x1.checked_sub(x0)?)?,
                                height: NonZeroU32::new(y1.checked_sub(y0)?)?,
                            })
                        })
                        .collect();
                    if damage.is_empty() { buffer.present() } else { buffer.present_with_damage(&damage) }
                }
                None => buffer.present(),
            };
        }
        // Slow frames, with the layout log (TESTING.md).
        static LOG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if started.elapsed().as_millis() >= 12 && *LOG.get_or_init(|| std::env::var_os("CHROMINOS_LAYOUT_LOG").is_some()) {
            let rects = state
                .frame
                .as_ref()
                .and_then(frame::Retained::damage)
                .map_or_else(|| "whole".to_owned(), |d| format!("{} rects {:?}", d.len(), d));
            eprintln!(
                "[paint] {} ms, of which {} ms to draw and {} ms to copy; {pw}x{ph} px; {rects}",
                started.elapsed().as_millis(),
                drawn.as_millis(),
                (composed - drawn).as_millis()
            );
        }
    }

    fn ui_action(&mut self, action: UiAction, event_loop: &ActiveEventLoop) {
        let req = match action {
            // Chrome opens its download bubble; Chrominos, the page it
            // links to.
            UiAction::Downloads => Some(self.browser.show_singleton(Url::parse("chrominos://downloads").expect("valid"))),
            UiAction::FindField => {
                if let Some(bar) = &mut self.ui.find {
                    bar.field.focused = true;
                }
                self.ui.omnibox.focused = false;
                self.blur_page();
                None
            }
            UiAction::FindPrevious => {
                self.find_step(-1);
                None
            }
            UiAction::FindNext => {
                self.find_step(1);
                None
            }
            UiAction::FindClose => {
                self.close_find();
                None
            }
            UiAction::Back => self.browser.back(),
            UiAction::Forward => self.browser.forward(),
            UiAction::Reload => self.browser.reload(),
            UiAction::FocusOmnibox => {
                self.blur_page();
                self.ui.omnibox.focused = true;
                self.ui.omnibox.select_all = true;
                None
            }
            UiAction::SelectTab(i) => {
                // The find bar belongs to the tab it was opened in.
                if i != self.browser.active {
                    self.close_find();
                }
                self.browser.select(i);
                self.ui.omnibox.focused = false;
                None
            }
            UiAction::CloseTab(i) => {
                if !self.browser.close_tab(i) {
                    event_loop.exit();
                }
                None
            }
            UiAction::Menu => {
                if self.ui.menu_open {
                    self.ui.close_menu();
                } else {
                    self.ui.menu_open = true;
                }
                None
            }
            UiAction::Command(c) => {
                // A submenu opens, a greyed-out command does nothing.
                let Some(c) = self.ui.menu_click(c) else {
                    self.refresh();
                    return;
                };
                match self.menu_command(c, event_loop) {
                    Some(r) => Some(r),
                    None => {
                        self.refresh();
                        return;
                    }
                }
            }
            // Not implemented yet: these controls are drawn for UI parity.
            UiAction::Bookmark => {
                if self.ui.bookmark_bubble.is_some() {
                    self.close_bubble(false);
                } else {
                    self.bookmark_tab();
                }
                None
            }
            UiAction::Bubble => None,
            UiAction::Bar(_) | UiAction::BarEmpty | UiAction::BarMenuItem(_) => {
                let (w, _) = self.css_size();
                self.bar_action(action, w)
            }
            UiAction::BubbleName => {
                if let Some(b) = &mut self.ui.bookmark_bubble {
                    b.name.focused = true;
                    b.folder_open = false;
                }
                None
            }
            UiAction::BubbleFolder => {
                if let Some(b) = &mut self.ui.bookmark_bubble {
                    b.folder_open = !b.folder_open;
                }
                None
            }
            UiAction::BubbleFolderChoice(i) => {
                if let Some(b) = &mut self.ui.bookmark_bubble {
                    if let Some(f) = b.folders.get(i) {
                        b.folder = f.0;
                    }
                    b.folder_open = false;
                }
                None
            }
            UiAction::BubbleRemove => {
                self.close_bubble(true);
                None
            }
            UiAction::BubbleDone => {
                self.close_bubble(false);
                None
            }
            UiAction::Qr => None,
            UiAction::QrClose => {
                self.ui.qr_bubble = None;
                None
            }
            UiAction::QrField => {
                if let Some(b) = &mut self.ui.qr_bubble {
                    b.field.focused = true;
                }
                None
            }
            UiAction::QrCopy => {
                self.qr_copy();
                None
            }
            UiAction::QrDownload => {
                self.qr_download();
                None
            }
            UiAction::Prompt => None,
            UiAction::PromptField => {
                if let Some(p) = &mut self.ui.prompt {
                    p.field.focused = true;
                }
                None
            }
            UiAction::PromptCancel => {
                self.ui.prompt = None;
                None
            }
            UiAction::PromptOk => {
                self.prompt_ok();
                None
            }
            UiAction::AllTabsDialog => None,
            UiAction::AllTabsName => {
                if let Some(d) = &mut self.ui.bookmark_all {
                    d.name.focused = true;
                }
                None
            }
            UiAction::AllTabsFolder(i) => {
                if let Some(d) = &mut self.ui.bookmark_all
                    && let Some(f) = d.folders.get(i)
                {
                    d.folder = f.0;
                }
                None
            }
            UiAction::AllTabsNewFolder => {
                if let Some(d) = &mut self.ui.bookmark_all {
                    d.new_folder();
                }
                None
            }
            UiAction::AllTabsCancel => {
                self.ui.bookmark_all = None;
                None
            }
            UiAction::AllTabsSave => {
                self.save_all_tabs();
                None
            }
            UiAction::TabSearch | UiAction::Profile => None,
            UiAction::Extensions => {
                self.close_popup();
                self.ui.extensions.menu_open = !self.ui.extensions.menu_open;
                None
            }
            UiAction::ExtensionAction(i) => {
                self.ui.extensions.menu_open = false;
                self.extension_clicked(i);
                None
            }
            UiAction::ExtensionPin(i) => {
                if let Some(e) = self.ui.extensions.items.get(i) {
                    crate::extensions::pin(&e.id, !e.pinned);
                }
                None
            }
            UiAction::ManageExtensions => {
                self.ui.extensions.menu_open = false;
                Some(self.browser.show_singleton(Url::parse("chrominos://extensions").expect("valid")))
            }
            UiAction::ExtensionsPanel | UiAction::ExtensionPopup => None,
            UiAction::NewTab => {
                let url = Url::parse(browser::NEW_TAB_URL).expect("valid built-in URL");
                let req = self.browser.new_tab(url);
                self.ui.omnibox.focused = true;
                self.ui.omnibox.select_all = true;
                Some(req)
            }
        };
        if !matches!(action, UiAction::FocusOmnibox | UiAction::NewTab) {
            self.ui.omnibox.focused = false;
        }
        match req {
            Some(r) => self.start(r),
            None => self.refresh(),
        }
    }

    /// Runs an app-menu command; a navigation it starts is returned.
    fn menu_command(&mut self, c: MenuCommand, event_loop: &ActiveEventLoop) -> Option<LoadRequest> {
        match c {
            MenuCommand::BookmarkThisTab => {
                self.bookmark_tab();
                None
            }
            // Help (ADR-0053): Chrominos's own pages, in a tab of their own.
            MenuCommand::HelpCenter => Some(self.browser.show_singleton(Url::parse("chrominos://help").expect("valid"))),
            MenuCommand::WhatsNew => Some(self.browser.show_singleton(Url::parse("chrominos://whats-new").expect("valid"))),
            MenuCommand::ReportIssue => Some(self.report_issue()),
            MenuCommand::TaskManager => {
                self.ui.menu_open = false;
                self.open_task_manager(event_loop);
                None
            }
            MenuCommand::QrCode => {
                self.ui.menu_open = false;
                self.close_bubble(false);
                let url = self.browser.active_tab().url().map(ToString::to_string).unwrap_or_default();
                self.ui.qr_bubble = Some(chrominos_ui::QrBubble::new(&url));
                None
            }
            MenuCommand::NameWindow => {
                self.ui.menu_open = false;
                self.ui.omnibox.focused = false;
                self.blur_page();
                self.ui.prompt = Some(chrominos_ui::Prompt::name_window(&self.window_name));
                None
            }
            MenuCommand::BookmarkAllTabs => {
                self.bookmark_all_tabs();
                None
            }
            MenuCommand::ShowBookmarksBar => {
                crate::prefs::set_show_bookmarks_bar(!crate::prefs::show_bookmarks_bar());
                self.refresh();
                None
            }
            MenuCommand::BookmarkManager => Some(self.browser.show_singleton(Url::parse("chrominos://bookmarks").expect("valid"))),
            MenuCommand::Extensions => Some(self.browser.show_singleton(Url::parse("chrominos://extensions").expect("valid"))),
            MenuCommand::Find => {
                self.open_find();
                None
            }
            MenuCommand::Print => {
                self.print();
                None
            }
            MenuCommand::Cut | MenuCommand::Copy => {
                self.copy(c == MenuCommand::Cut);
                None
            }
            MenuCommand::Paste => {
                self.paste();
                None
            }
            MenuCommand::History => Some(self.browser.show_singleton(Url::parse("chrominos://history").expect("valid"))),
            MenuCommand::Downloads => Some(self.browser.show_singleton(Url::parse("chrominos://downloads").expect("valid"))),
            MenuCommand::Settings => Some(self.browser.show_settings(Url::parse("chrominos://settings").expect("valid"))),
            MenuCommand::About => Some(self.browser.show_settings(Url::parse("chrominos://settings/help").expect("valid"))),
            MenuCommand::DeleteBrowsingData => Some(self.browser.show_settings(Url::parse("chrominos://settings/clearBrowserData").expect("valid"))),
            MenuCommand::NewTab => {
                self.ui_action(UiAction::NewTab, event_loop);
                None
            }
            MenuCommand::NewWindow => {
                // One window per process: a new window is a new process.
                spawn_window(&[]);
                None
            }
            MenuCommand::Incognito => {
                // Nothing kept on disk: cookies, localStorage and the HTTP
                // cache live in memory and go with the window.
                spawn_window(&[("CHROMINOS_COOKIES", "0"), ("CHROMINOS_CACHE", "0"), ("CHROMINOS_INCOGNITO", "1")]);
                None
            }
            MenuCommand::ZoomIn | MenuCommand::ZoomOut | MenuCommand::ZoomReset => {
                self.set_zoom(match c {
                    MenuCommand::ZoomIn => 1,
                    MenuCommand::ZoomOut => -1,
                    _ => 0,
                });
                None
            }
            MenuCommand::FullScreen => {
                if let Some(s) = &self.state {
                    let full = s.window.fullscreen().is_some();
                    s.window.set_fullscreen((!full).then_some(winit::window::Fullscreen::Borderless(None)));
                }
                None
            }
            MenuCommand::SavePage => {
                self.save_page();
                None
            }
            MenuCommand::DevTools => {
                self.open_devtools();
                None
            }
            MenuCommand::CopyLink => {
                let url = self.browser.active_tab().url().map(ToString::to_string);
                if let Some(url) = url
                    && let Err(e) = arboard::Clipboard::new().and_then(|mut c| c.set_text(url)) {
                        eprintln!("[shell] copying the link failed: {e}");
                    }
                None
            }
            // Greyed out in the menu (`MenuCommand::enabled`).
            _ => None,
        }
    }

    /// Starts the DevTools server on `port` if it is not running.
    fn start_devtools(&mut self, port: u16) {
        if self.devtools.is_some() {
            return;
        }
        match crate::devtools::ShellBackend::start(port, self.proxy.clone()) {
            Ok(d) => {
                self.devtools = Some(d);
                self.publish_targets();
            }
            Err(e) => eprintln!("[shell] DevTools could not start: {e}"),
        }
    }

    /// Tells the DevTools server which tabs there are and their pages.
    fn publish_targets(&self) {
        let Some((_, backend)) = &self.devtools else { return };
        let targets = self
            .browser
            .tabs
            .iter()
            .map(|t| chrominos_devtools::Target {
                id: crate::devtools::target_id(t.id),
                title: t.title(),
                url: t.url().map(ToString::to_string).unwrap_or_default(),
                page: t.page.as_ref().map_or(0, PageHost::id),
            })
            .collect();
        backend.publish(targets);
    }

    /// More tools → Developer tools (⌥⌘I): opens or closes Chrome's
    /// DevTools front-end, docked beside the active tab's page
    /// (ADR-0041).
    fn open_devtools(&mut self) {
        self.start_devtools(9222);
        let Some((server, _)) = &self.devtools else { return };
        let tab = self.browser.active_tab().id;
        let url = server.frontend_url(&crate::devtools::target_id(tab));
        self.dock.toggle(tab, url, self.scale());
        self.dock.focused = self.dock.is_open(tab);
        self.update_viewport();
        self.refresh();
    }

    /// Zooms the page in (`1`), out (`-1`) or back to 100% (`0`), keeping
    /// the same part of the document at the top.
    fn set_zoom(&mut self, steps: i32) {
        self.browser.step_zoom(steps);
        self.update_viewport();
        let _ = self.browser.scroll_by(0.0);
        self.refresh();
    }

    /// Sends `job` to the active tab's page thread, if it has a page.
    fn to_active_page(&self, job: impl FnOnce(&mut Page, &crate::renderer::Ctx) -> PageAction + Send + 'static) {
        if let Some(h) = self.browser.active_page() {
            h.send(job);
        }
    }

    /// Takes the keyboard focus from the page's field.
    fn blur_page(&self) {
        self.to_active_page(|p, _| if p.blur() { PageAction::Repaint } else { PageAction::Ignored });
    }

    /// What a page's thread told the browser.
    fn page_event(&mut self, host: u64, event: PageEvent) {
        if self.popup.as_ref().is_some_and(|(_, h)| h.id() == host) {
            self.popup_event(event);
            return;
        }
        // A scroll the page asked for applies to its tab, active or not.
        if let PageEvent::ScrollTo(y) = event {
            // With the page's new frame, not the compositor's last one
            // moved: a page scrolls itself with a change to its content
            // (scroll anchoring), and the old frame at the new offset is
            // other content altogether.
            if self.browser.scroll_page_to(host, y) {
                self.refresh();
            }
            return;
        }
        // Otherwise only the active tab's page is listened to (an old
        // document's, or a background tab's, is not).
        if self.browser.active_page().map(PageHost::id) != Some(host) {
            return;
        }
        match event {
            PageEvent::Action(PageAction::Repaint) => self.refresh(),
            PageEvent::Action(a) => {
                self.page_action(a);
            }
            PageEvent::ScrollViewport(dy) => {
                if self.browser.scroll_by(dy) {
                    self.viewport_scrolled();
                }
            }
            PageEvent::Cursor { link, field } => {
                self.page_cursor = if field {
                    CursorIcon::Text
                } else if link {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                };
                self.hover();
            }
            PageEvent::VideoFrames(frames) => {
                #[cfg(target_os = "macos")]
                if let Some(c) = self.state.as_ref().and_then(|s| s.compositor.as_ref()) {
                    c.videos(frames);
                    return;
                }
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                self.show_videos();
                let _ = frames;
            }
            PageEvent::ScrollTo(_) => {}
        }
    }

    /// Starts the navigation a form submission asked for. Returns whether
    /// there was one.
    fn page_action(&mut self, action: PageAction) -> bool {
        // Web pages cannot open the browser's own pages, as Chrome refuses
        // them chrome:// ("Not allowed to load local resource").
        let target = match &action {
            PageAction::Navigate(url) | PageAction::Post { url, .. } | PageAction::OpenTab(url) => Some(url.scheme() == "chrominos"),
            _ => None,
        };
        if target == Some(true) && self.browser.active_tab().url().is_none_or(|u| u.scheme() != "chrominos") {
            eprintln!("[shell] Not allowed to load local resource: a web page asked for a chrominos:// page");
            return false;
        }
        let req = match action {
            PageAction::Navigate(url) if self.browser.already_loading(&url) => return false,
            PageAction::Navigate(url) if self.browser.navigate_fragment(&url) => {
                self.refresh();
                return true;
            }
            PageAction::Navigate(url) => self.browser.navigate_from_page(url, None),
            PageAction::Post { url, body } => self.browser.navigate_from_page(url, Some(body)),
            PageAction::Download { url, name } => {
                self.download_link(url, name);
                return true;
            }
            PageAction::Print => {
                self.print();
                return true;
            }
            PageAction::OpenTab(url) => self.browser.new_tab(url),
            // Unwrapped by the top page; should one arrive, it is the tab's.
            PageAction::Leave { action, .. } => return self.page_action(*action),
            PageAction::Ignored | PageAction::Repaint => return false,
        };
        self.start(req);
        true
    }

    /// The bookmarks bar: shown on every page after ⇧⌘B, and on the New
    /// Tab page whenever there are bookmarks (as Chrome shows it).
    fn sync_bookmark_bar(&mut self) {
        let ntp = self.browser.active_tab().url().is_none_or(|u| u.as_str() == browser::NEW_TAB_URL);
        let (items, all_bookmarks, any) = crate::bookmarks::bar();
        let shown = crate::prefs::show_bookmarks_bar() || (ntp && any && crate::prefs::bookmarks_bar_on_new_tab_page());
        let menu = self.ui.bookmark_bar.take().and_then(|b| b.menu);
        self.ui.bookmark_bar = shown.then_some(chrominos_ui::BookmarkBar { items, all_bookmarks, menu });
    }

    /// Opens a bookmark from the bar: here, or with ⌘ in a background tab.
    fn open_bookmark(&mut self, id: u64) -> Option<LoadRequest> {
        if let Some(bar) = &mut self.ui.bookmark_bar {
            bar.menu = None;
        }
        let url = Url::parse(&crate::bookmarks::url_of(id)?).ok()?;
        if self.modifiers.super_key() {
            let active = self.browser.active;
            let req = self.browser.new_tab(url);
            self.start(req);
            self.browser.select(active);
            self.refresh();
            return None;
        }
        Some(self.browser.navigate(url))
    }

    /// A click on the bookmarks bar or its drop-down.
    fn bar_action(&mut self, action: UiAction, width: f32) -> Option<LoadRequest> {
        use chrominos_ui::BarTarget;
        let bar = self.ui.bookmark_bar.as_mut()?;
        match action {
            UiAction::Bar(target) => {
                if bar.menu.as_ref().is_some_and(|(open, _)| *open == target) {
                    bar.menu = None;
                    return None;
                }
                let rows = match target {
                    BarTarget::Item(i) => match bar.items.get(i)? {
                        item if item.folder => crate::bookmarks::children(item.id),
                        item => {
                            let id = item.id;
                            return self.open_bookmark(id);
                        }
                    },
                    BarTarget::Overflow => bar.overflowed(width),
                    BarTarget::AllBookmarks => crate::bookmarks::all_bookmarks(),
                    // Chrome's apps page has no counterpart here.
                    BarTarget::Apps => return None,
                };
                bar.menu = Some((target, rows));
                None
            }
            UiAction::BarMenuItem(i) => {
                let (target, rows) = bar.menu.as_ref()?;
                let item = rows.get(i)?.clone();
                if item.folder {
                    // The folder's items take the drop-down's place.
                    bar.menu = Some((*target, crate::bookmarks::children(item.id)));
                    return None;
                }
                self.open_bookmark(item.id)
            }
            _ => {
                bar.menu = None;
                None
            }
        }
    }

    /// ⌘D or the star: bookmarks the page in the Bookmarks bar ("Bookmark
    /// added") or, if it is already bookmarked, shows it ("Edit
    /// bookmark"), in the bubble.
    fn bookmark_tab(&mut self) {
        let tab = self.browser.active_tab();
        let Some(url) = tab.url().cloned() else { return };
        let title = tab.title();
        let (id, name, folder, added) = match crate::bookmarks::lookup(url.as_str()) {
            Some((id, name, folder)) => (id, name, folder, false),
            None => match crate::bookmarks::add(crate::bookmarks::BAR, &title, url.as_str()) {
                Some(id) => (id, title, crate::bookmarks::BAR, true),
                None => return,
            },
        };
        self.ui.menu_open = false;
        self.ui.omnibox.focused = false;
        self.ui.bookmark_bubble = Some(chrominos_ui::BookmarkBubble {
            id,
            added,
            name: chrominos_ui::Omnibox { text: name, focused: true, select_all: true },
            folders: crate::bookmarks::folders(),
            folder,
            folder_open: false,
        });
        self.refresh();
    }

    /// The QR code as pixels (RGBA), `side` px square.
    fn qr_pixels(&self) -> Option<(chrominos_gfx::Canvas, u32)> {
        let code = self.ui.qr_bubble.as_ref()?.code.as_ref()?;
        let (list, side) = chrominos_ui::qr_image(code);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let px = side as u32;
        let mut canvas = chrominos_gfx::Canvas::new(px, px).ok()?;
        canvas.draw_display_list(&list, chrominos_text::FontContext::global(), 0.0, 0.0);
        Some((canvas, px))
    }

    /// Create QR code › Copy: the image to the clipboard.
    fn qr_copy(&mut self) {
        let Some((canvas, _)) = self.qr_pixels() else { return };
        if !canvas.png().is_ok_and(|png| crate::dialogs::copy_png(&png)) {
            eprintln!("[shell] copying the QR code failed");
        }
    }

    /// Create QR code › Download: `qrcode_<host>.png` in the download
    /// folder, listed in Downloads.
    fn qr_download(&mut self) {
        let Some((canvas, _)) = self.qr_pixels() else { return };
        let Some(text) = self.ui.qr_bubble.as_ref().map(|b| b.field.text.clone()) else { return };
        let name = chrominos_ui::qr_file_name(&text);
        if crate::downloads::save_generated(&text, &name, |path| canvas.save_png(path).is_ok()).is_some() {
            self.downloaded = true;
        }
        self.refresh();
    }

    /// Help › Report an issue… (⌥⇧I): the report form, with the page's URL
    /// filled in (not for the browser's own pages).
    fn report_issue(&mut self) -> LoadRequest {
        let mut url = Url::parse("chrominos://feedback").expect("valid");
        if let Some(page) = self.browser.active_tab().url().filter(|u| u.scheme() != "chrominos") {
            url.query_pairs_mut().append_pair("url", page.as_str());
        }
        self.browser.show_singleton(url)
    }

    /// ⋮ › More tools › Task manager: its window, or brings it forward.
    fn open_task_manager(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(t) = &self.task_manager {
            t.window.focus_window();
            return;
        }
        let proxy = std::sync::Mutex::new(self.proxy.clone());
        let tick = move || proxy.lock().unwrap_or_else(std::sync::PoisonError::into_inner).send_event(UserEvent::TaskManagerTick).is_ok();
        self.task_manager = crate::task_manager::TaskManager::open(event_loop, tick);
        self.sample_tasks();
    }

    /// Samples the Task manager's values and draws it.
    fn sample_tasks(&mut self) {
        let tabs: Vec<(u64, String, Option<String>)> = self.browser.tabs.iter().map(|t| (t.id, t.title(), t.page.as_ref().map(PageHost::thread_name))).collect();
        if let Some(t) = &mut self.task_manager {
            t.s.sample(&tabs);
            t.window.request_redraw();
        }
    }

    /// An event in the Task manager's window.
    fn task_manager_event(&mut self, event: &WindowEvent) {
        use crate::task_manager::Task;
        let Some(t) = &mut self.task_manager else { return };
        match event {
            WindowEvent::CloseRequested => {
                self.task_manager = None;
                self.task_click = None;
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => t.window.request_redraw(),
            WindowEvent::RedrawRequested => t.redraw(),
            WindowEvent::CursorMoved { position, .. } => {
                let k = t.window.scale_factor();
                #[allow(clippy::cast_possible_truncation)]
                let p = ((position.x / k) as f32, (position.y / k) as f32);
                t.cursor = p;
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                let (w, h) = t.size();
                match t.s.view.hit(w, h, t.cursor.0, t.cursor.1) {
                    Some(chrominos_ui::TaskHit::Row(i)) => {
                        t.s.view.selected = Some(i);
                        t.window.request_redraw();
                        // A double click on a tab shows it, as in Chrome.
                        let now = std::time::Instant::now();
                        let double = self.task_click.is_some_and(|(at, row)| row == i && now.duration_since(at).as_millis() < 500);
                        self.task_click = Some((now, i));
                        if double && let Some(&Task::Tab(id)) = t.s.tasks.get(i) {
                            if let Some(index) = self.browser.tabs.iter().position(|tab| tab.id == id) {
                                self.browser.select(index);
                            }
                            if let Some(s) = &self.state {
                                s.window.focus_window();
                            }
                            self.refresh();
                        }
                    }
                    Some(chrominos_ui::TaskHit::EndProcess) if t.s.view.can_end() => {
                        let task = t.s.view.selected.and_then(|i| t.s.tasks.get(i)).copied();
                        match task {
                            Some(Task::Tab(id)) => {
                                self.browser.end_tab_page(id);
                                self.refresh();
                            }
                            Some(Task::Process(pid)) => crate::task_manager::end_process(pid),
                            Some(Task::Browser) | None => {}
                        }
                        self.sample_tasks();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// OK in a prompt: "Name this window" names the window (blank: the
    /// tab's title again).
    fn prompt_ok(&mut self) {
        let Some(p) = self.ui.prompt.take() else { return };
        match p.kind {
            chrominos_ui::PromptKind::NameWindow => self.window_name = p.field.text.trim().to_owned(),
        }
        self.refresh();
    }

    /// ⇧⌘D, ⋮ › Bookmarks and lists › Bookmark all tabs…: Chrome's dialog
    /// for a new folder ("New folder", selected) in the bookmarks bar.
    fn bookmark_all_tabs(&mut self) {
        self.ui.menu_open = false;
        self.ui.omnibox.focused = false;
        self.close_bubble(false);
        self.blur_page();
        self.ui.bookmark_all = Some(chrominos_ui::BookmarkAllDialog {
            name: chrominos_ui::Omnibox { text: "New folder".to_owned(), focused: true, select_all: true },
            folders: crate::bookmarks::folders(),
            folder: crate::bookmarks::BAR,
            scroll: 0,
        });
        self.refresh();
    }

    /// Save in "Bookmark all tabs": the folders made with New folder on
    /// the way to the chosen one, the named folder in it, and a bookmark
    /// for each tab, in tab order.
    fn save_all_tabs(&mut self) {
        let Some(d) = self.ui.bookmark_all.as_ref() else { return };
        let name = d.name.text.trim().to_owned();
        if name.is_empty() {
            return; // Save is disabled
        }
        let d = self.ui.bookmark_all.take().expect("open");
        let (parent, path) = d.destination();
        let tabs: Vec<(String, String)> = self.browser.tabs.iter().filter_map(|t| t.url().map(|u| (t.title(), u.to_string()))).collect();
        crate::bookmarks::add_all(parent, &path, &name, &tabs);
        self.refresh();
    }

    /// Closes the bubble, keeping its name and folder, or removing the
    /// bookmark.
    fn close_bubble(&mut self, remove: bool) {
        let Some(b) = self.ui.bookmark_bubble.take() else { return };
        if remove {
            crate::bookmarks::remove(b.id);
        } else {
            crate::bookmarks::edit(b.id, &b.name.text, None);
            crate::bookmarks::move_to(b.id, b.folder);
        }
        self.refresh();
    }

    /// Whether the find bar's field has the keyboard.
    fn find_focused(&self) -> bool {
        self.ui.find.as_ref().is_some_and(|b| b.field.focused)
    }

    /// ⌘F: opens the find bar (with the last query, selected, as Chrome
    /// offers it) or focuses it again, and searches.
    fn open_find(&mut self) {
        let last = self.last_find.clone();
        let bar = self.ui.find.get_or_insert_with(|| chrominos_ui::FindBar { field: chrominos_ui::Omnibox { text: last, ..Default::default() }, result: None });
        bar.field.focused = true;
        bar.field.select_all = true;
        self.ui.omnibox.focused = false;
        self.ui.menu_open = false;
        self.blur_page();
        self.find_step(0);
    }

    /// Searches the active page for the bar's query: `step` 0 for a new
    /// or changed query, 1 for the next match, -1 for the previous.
    fn find_step(&mut self, step: i32) {
        let Some(bar) = &self.ui.find else { return };
        let query = bar.field.text.clone();
        self.last_find.clone_from(&query);
        self.to_active_page(move |p, _| p.find(&query, step));
        self.refresh();
    }

    /// Closes the find bar; the page's marks go.
    fn close_find(&mut self) {
        if self.ui.find.take().is_some() {
            self.to_active_page(|p, _| p.stop_finding());
        }
        self.refresh();
    }

    /// A tab committed a page: history gets a visit (ADR-0044).
    fn record_visit(&mut self, tab_id: u64) {
        let Some(tab) = self.browser.tabs.iter().find(|t| t.id == tab_id) else { return };
        let Some(url) = tab.page.as_ref().and_then(|h| h.view().url.clone()) else { return };
        let title = tab.page.as_ref().map(|h| h.view().title.clone()).unwrap_or_default();
        crate::history::add_visit(&url, &title);
        self.titled = Some((tab_id, url, title));
    }

    /// The last page recorded changed its title: so does its visit.
    fn record_title(&mut self) {
        let Some((tab_id, url, title)) = &mut self.titled else { return };
        let Some(tab) = self.browser.tabs.iter().find(|t| t.id == *tab_id) else { return };
        let Some(view) = tab.page.as_ref().map(|h| h.view()) else { return };
        if tab.loading || view.url.as_ref() != Some(url) || view.title == *title {
            return;
        }
        view.title.clone_into(title);
        crate::history::set_title(url, title);
    }

    /// Saves a download: into the download folder, or where the save panel
    /// says when "Ask where to save each file" is on (cancelling drops it).
    fn save_download(&mut self, incoming: chrominos_net::download::Incoming, name: Option<&str>) {
        let chosen = if crate::prefs::prompt_for_download() {
            let suggested = crate::downloads::name_for(&incoming, name);
            match crate::dialogs::save_file(&crate::prefs::download_dir(), &suggested) {
                Some(path) => Some(path),
                None => return,
            }
        } else {
            None
        };
        crate::downloads::start(incoming, name, chosen);
        self.refresh();
    }

    /// Follows a link with a `download` attribute: the request is made
    /// off the UI thread, and its response downloaded whatever its type.
    fn download_link(&mut self, url: Url, name: Option<String>) {
        let initiator = self.browser.active_tab().url().cloned();
        let nav = chrominos_engine::NavigationContext::from_page(initiator.as_ref());
        self.downloaded = true;
        let proxy = self.proxy.clone();
        std::thread::spawn(move || match chrominos_net::download::start(&url, &nav) {
            Ok(incoming) => {
                let _ = proxy.send_event(UserEvent::Download(incoming, name));
            }
            Err(e) => eprintln!("[downloads] {url}: {e}"),
        });
        self.refresh();
    }

    fn click(&mut self, event_loop: &ActiveEventLoop) {
        let k = f64::from(self.scale());
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = ((self.cursor.x / k) as f32, (self.cursor.y / k) as f32);
        let (w, _) = self.css_size();
        let action = self.ui.hit_test(w, x, y);
        // A click off the extensions menu closes it, and off the popup
        // closes that, as Chrome's bubbles close.
        if self.ui.extensions.menu_open && !matches!(action, Some(UiAction::Extensions | UiAction::ExtensionAction(_) | UiAction::ExtensionPin(_) | UiAction::ManageExtensions | UiAction::ExtensionsPanel)) {
            self.ui.extensions.menu_open = false;
            self.refresh();
        }
        if action == Some(UiAction::ExtensionPopup) {
            self.popup_pointer(x, y, Some(true));
            return;
        }
        if self.popup.is_some() && !matches!(action, Some(UiAction::ExtensionAction(_) | UiAction::Extensions)) {
            self.close_popup();
            self.refresh();
        }
        // A click anywhere else closes the bookmark bubble (keeping it).
        if self.ui.bookmark_bubble.is_some()
            && !matches!(
                action,
                Some(UiAction::Bubble | UiAction::BubbleName | UiAction::BubbleFolder | UiAction::BubbleFolderChoice(_) | UiAction::BubbleRemove | UiAction::BubbleDone | UiAction::Bookmark)
            )
        {
            self.close_bubble(false);
        }
        if self.ui.qr_bubble.is_some() && !matches!(action, Some(UiAction::Qr | UiAction::QrClose | UiAction::QrField | UiAction::QrCopy | UiAction::QrDownload)) {
            self.ui.qr_bubble = None;
            self.refresh();
        }
        if self.ui.bookmark_bar.as_ref().is_some_and(|b| b.menu.is_some()) && !matches!(action, Some(UiAction::Bar(_) | UiAction::BarMenuItem(_))) {
            if let Some(bar) = &mut self.ui.bookmark_bar {
                bar.menu = None;
            }
            self.refresh();
        }
        if let Some(action) = action {
            self.blur_page();
            self.ui_action(action, event_loop);
            return;
        }
        if self.ui.menu_open {
            return; // inside the menu, off any command
        }
        match self.over_dock() {
            Some(None) => {
                self.dock.resizing = true;
                return;
            }
            Some(Some((dx, dy))) => {
                self.blur_page();
                self.ui.omnibox.focused = false;
                self.dock.focused = true;
                self.dock.pressed = true;
                self.dock.mouse(self.browser.active_tab().id, "mousePressed", dx, dy, self.modifiers);
                self.refresh();
                return;
            }
            None => self.dock.focused = false,
        }
        if y < chrominos_ui::metrics::TAB_STRIP_HEIGHT {
            // Empty tab-strip space acts as the title bar.
            if let Some(s) = &self.state {
                let _ = s.window.drag_window();
            }
            return;
        }
        self.ui.omnibox.focused = false;
        if let Some(bar) = &mut self.ui.find {
            bar.field.focused = false;
        }
        let top = self.ui.content_top();
        if y >= top {
            let (x, doc_y) = self.to_page(x, y);
            // The page handles the click: its scripts, then form controls
            // and links.
            // The press reaches the page's scripts now; the release (in
            // `release`) brings the click and its default action.
            self.page_pressed = true;
            // macOS's double-click interval (0.5 s by default), within 4 px.
            let now = std::time::Instant::now();
            let clicks = match self.last_press {
                Some((t, px, py, n)) if now.duration_since(t).as_millis() < 500 && (px - x).abs() < 4.0 && (py - doc_y).abs() < 4.0 => if n >= 3 { 1 } else { n + 1 },
                _ => 1,
            };
            self.last_press = Some((now, x, doc_y, clicks));
            self.to_active_page(move |p, _| {
                p.set_click_count(clicks);
                p.pointer_down(x, doc_y)
            });
        }
        self.refresh();
    }

    /// The pointer in CSS pixels: viewport `x`, and `y` in the page's
    /// document (it may be above the page, over the browser's UI).
    fn page_point(&self) -> (f32, f32, bool) {
        let k = f64::from(self.scale());
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = ((self.cursor.x / k) as f32, (self.cursor.y / k) as f32);
        let top = self.ui.content_top();
        let (px, py) = self.to_page(x, y);
        (px, py, y >= top)
    }

    /// A window point (CSS px) in the active page's document coordinates,
    /// undoing the zoom.
    fn to_page(&self, x: f32, y: f32) -> (f32, f32) {
        let z = self.browser.zoom;
        (x / z, (y - self.ui.content_top()) / z + self.browser.active_tab().scroll_y)
    }

    /// The primary button came up: the page gets the release if it got
    /// the press.
    fn release(&mut self) {
        self.dock.resizing = false;
        if std::mem::take(&mut self.dock.pressed) {
            let k = f64::from(self.scale());
            #[allow(clippy::cast_possible_truncation)]
            let (x, y) = ((self.cursor.x / k) as f32, (self.cursor.y / k) as f32);
            let (w, _) = self.css_size();
            if let Some(c) = self.ui.devtools.as_ref().map(|p| p.content(w, self.ui.content_top())) {
                self.dock.mouse(self.browser.active_tab().id, "mouseReleased", x - c.x, y - c.y, self.modifiers);
            }
            return;
        }
        if self.popup.is_some() {
            let k = f64::from(self.scale());
            #[allow(clippy::cast_possible_truncation)]
            let (x, y) = ((self.cursor.x / k) as f32, (self.cursor.y / k) as f32);
            self.popup_pointer(x, y, Some(false));
        }
        if !std::mem::take(&mut self.page_pressed) {
            return;
        }
        let (x, doc_y, _) = self.page_point();
        self.to_active_page(move |p, _| p.pointer_up(x, doc_y));
    }

    /// Tells the page where the pointer is: moves over it (or anywhere
    /// during a drag that began in it), or that it left.
    fn pointer_to_page(&mut self) {
        if self.popup.is_some() {
            let k = f64::from(self.scale());
            #[allow(clippy::cast_possible_truncation)]
            let (x, y) = ((self.cursor.x / k) as f32, (self.cursor.y / k) as f32);
            if self.popup_pointer(x, y, None) {
                return;
            }
        }
        let (x, doc_y, over_page) = self.page_point();
        let over_page = over_page && self.over_dock().is_none() && !self.dock.pressed;
        if over_page || self.page_pressed {
            self.page_hovered = true;
            let buttons = u16::from(self.page_pressed);
            // The cursor for what is under the pointer comes back with it.
            self.to_active_page(move |p, ctx| {
                let action = p.pointer_move(x, doc_y, buttons);
                ctx.post(PageEvent::Cursor { link: p.link_at(x, doc_y).is_some(), field: p.is_text_control_at(x, doc_y) });
                action
            });
        } else if std::mem::take(&mut self.page_hovered) {
            self.to_active_page(|p, _| p.pointer_leave());
        }
    }

    fn hover(&mut self) {
        let k = f64::from(self.scale());
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = ((self.cursor.x / k) as f32, (self.cursor.y / k) as f32);
        let (w, _) = self.css_size();
        let hovered = self.ui.hit_test(w, x, y);
        let top = self.ui.content_top();
        let in_page = y >= top && !self.ui.menu_open && self.browser.active_page().is_some();
        let dock = self.over_dock();
        let in_page = in_page && dock.is_none();
        if let Some(s) = &self.state {
            s.window.set_cursor(match hovered {
                None if dock == Some(None) || self.dock.resizing => CursorIcon::ColResize,
                Some(UiAction::FocusOmnibox) => CursorIcon::Text,
                // What the page last said is under the pointer.
                None if in_page => self.page_cursor,
                _ => CursorIcon::Default,
            });
        }
        if self.ui.set_hovered(hovered)
            && let Some(s) = &self.state {
                s.window.request_redraw();
            }
    }

    /// ⌘S: writes the page as it is now (after its scripts) with the
    /// resources the cache holds, for offline debugging (TESTING §4), to
    /// `$CHROMINOS_SAVE_DIR` or `~/Downloads/chrominos/<host>-<time>/`.
    /// ⌘C and ⌘X, and Find and edit › Copy and Cut (FR-UI-28): the
    /// address bar's or the find bar's selection, else the page's (a
    /// field's selection, which Cut also deletes, or the page's text
    /// selection). Nothing selected copies nothing, as in Chrome.
    fn copy(&mut self, cut: bool) {
        let put = |text: String| {
            if let Err(e) = arboard::Clipboard::new().and_then(|mut c| c.set_text(text)) {
                eprintln!("[shell] copying failed: {e}");
                return false;
            }
            true
        };
        if self.ui.omnibox.focused {
            if self.ui.omnibox.select_all && !self.ui.omnibox.text.is_empty() && put(self.ui.omnibox.text.clone()) && cut {
                self.ui.omnibox.backspace();
            }
            self.refresh();
            return;
        }
        if self.find_focused() {
            return;
        }
        let Some(page) = self.browser.active_page() else { return };
        // The browser waits for the page's thread: what it has selected now.
        let Some((text, in_field)) = page.call(|p| p.selected_text().map(|t| (t, p.focused_control().is_some()))).flatten() else { return };
        if put(text) && cut {
            self.to_active_page(move |p, _| if in_field { p.edit(EditKey::Delete) } else { p.cut() });
        }
    }

    /// ⌘V and Find and edit › Paste: into the address bar, the find bar or
    /// the page's focused field (replacing its selection).
    fn paste(&mut self) {
        let text = arboard::Clipboard::new().and_then(|mut c| c.get_text()).unwrap_or_default();
        if text.is_empty() {
            return;
        }
        let line: String = text.lines().map(str::trim).collect::<Vec<_>>().join(" ");
        if self.find_focused() {
            if let Some(bar) = &mut self.ui.find {
                bar.field.insert(line.trim());
            }
            self.find_step(0);
        } else if self.ui.omnibox.focused {
            self.ui.omnibox.insert(line.trim());
        } else {
            // A text field drops the line breaks; a textarea keeps them.
            self.to_active_page(move |p, _| p.paste(text));
        }
        self.refresh();
    }

    /// ⌘P: the print preview over the active tab (ADR-0049).
    fn print(&mut self) {
        // The system's paper, looked up here on the main thread.
        let _ = crate::dialogs::default_paper();
        let tab = self.browser.active_tab().id;
        let proxy = std::sync::Mutex::new(self.proxy.clone());
        let done = std::sync::Arc::new(move |outcome| {
            let _ = proxy.lock().unwrap_or_else(std::sync::PoisonError::into_inner).send_event(UserEvent::Print { tab, outcome });
        });
        if !self.browser.print(|doc| crate::print::begin(doc, done)) {
            return;
        }
        self.ui.find = None;
        self.refresh();
    }

    /// The print preview ended: the tab's page comes back, and the PDF is
    /// saved where the user says (Chrome's save panel, named after the
    /// title) or sent to the printer (`lp`).
    fn end_print(&mut self, tab: u64, outcome: crate::print::Outcome) {
        if !self.browser.end_print(tab) {
            return;
        }
        self.refresh();
        match outcome {
            crate::print::Outcome::Cancel => {}
            crate::print::Outcome::Save(bytes, title) => {
                let name = format!("{}.pdf", crate::print::file_stem(&title));
                if let Some(path) = crate::dialogs::save_file(&crate::prefs::download_dir(), &name) {
                    match std::fs::write(&path, bytes) {
                        Ok(()) => eprintln!("[shell] saved the PDF to {}", path.display()),
                        Err(e) => eprintln!("[shell] saving the PDF failed: {e}"),
                    }
                }
            }
            crate::print::Outcome::Print(bytes, printer) => {
                if let Err(e) = crate::print::send_to_printer(&bytes, &printer) {
                    eprintln!("[shell] printing failed: {e}");
                }
            }
        }
    }

    fn save_page(&self) {
        let Some(page) = self.browser.active_page() else {
            eprintln!("[shell] nothing to save: the tab has no page yet");
            return;
        };
        let host = page.view().url.as_ref().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_else(|| "page".to_owned());
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let dir = std::env::var_os("CHROMINOS_SAVE_DIR").map_or_else(
            || std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Downloads").join("chrominos"),
            std::path::PathBuf::from,
        );
        // The browser waits for the page's thread: a save is rare.
        let to = dir.join(format!("{host}-{secs}"));
        match page.call(move |p| chrominos_engine::save::save_page(p, &to).map_err(|e| e.to_string())) {
            Some(Ok(path)) => eprintln!("[shell] saved page to {}", path.display()),
            Some(Err(e)) => eprintln!("[shell] saving the page failed: {e}"),
            None => eprintln!("[shell] saving the page failed: its thread is gone"),
        }
    }

    fn key(&mut self, event: &KeyEvent, event_loop: &ActiveEventLoop) {
        let cmd = if cfg!(target_os = "macos") { self.modifiers.super_key() } else { self.modifiers.control_key() };
        #[allow(clippy::cast_precision_loss)]
        let page_step = self.browser.viewport.height as f32 * 0.875;

        // A prompt is modal: typing goes to its field.
        if let Some(p) = &mut self.ui.prompt {
            match &event.logical_key {
                Key::Named(NamedKey::Enter) if !cmd => self.prompt_ok(),
                Key::Named(NamedKey::Escape) if !cmd => self.ui.prompt = None,
                Key::Named(NamedKey::Backspace) if !cmd => p.field.backspace(),
                Key::Character(c) if cmd && c.as_str() == "a" => p.field.select_all = true,
                Key::Character(c) if cmd && c.as_str() == "v" => {
                    let text = arboard::Clipboard::new().and_then(|mut c| c.get_text()).unwrap_or_default();
                    p.field.insert(text.lines().next().unwrap_or("").trim());
                }
                _ if !cmd => {
                    if let Some(text) = &event.text
                        && !text.chars().any(char::is_control)
                    {
                        p.field.insert(text);
                    }
                }
                _ => {}
            }
            self.refresh();
            return;
        }
        // The "Bookmark all tabs" dialog is modal: typing goes to its name.
        if let Some(d) = &mut self.ui.bookmark_all {
            match &event.logical_key {
                Key::Named(NamedKey::Enter) if !cmd => self.save_all_tabs(),
                Key::Named(NamedKey::Escape) if !cmd => self.ui.bookmark_all = None,
                Key::Named(NamedKey::Backspace) if !cmd => d.name.backspace(),
                Key::Character(c) if cmd && c.as_str() == "a" => d.name.select_all = true,
                Key::Character(c) if cmd && c.as_str() == "v" => {
                    let text = arboard::Clipboard::new().and_then(|mut c| c.get_text()).unwrap_or_default();
                    d.name.insert(text.lines().next().unwrap_or("").trim());
                }
                _ if !cmd => {
                    if let Some(text) = &event.text
                        && !text.chars().any(char::is_control)
                    {
                        d.name.insert(text);
                    }
                }
                _ => {}
            }
            self.refresh();
            return;
        }

        // ⌥⌘I and ⌥⌘J: Developer tools (by key position: Option changes
        // the character).
        if cmd
            && self.modifiers.alt_key()
            && event.state.is_pressed()
            && matches!(event.physical_key, winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyI | winit::keyboard::KeyCode::KeyJ))
        {
            self.open_devtools();
            return;
        }
        // ⌥⇧I: Help › Report an issue… (by key position, as Option
        // changes the character).
        if !cmd
            && self.modifiers.alt_key()
            && self.modifiers.shift_key()
            && event.physical_key == winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyI)
        {
            let r = self.report_issue();
            self.start(r);
            return;
        }
        // Docked DevTools has the keyboard, but for the browser's own
        // shortcuts; paste comes from the clipboard as text.
        if self.dock.focused && !self.ui.omnibox.focused {
            let tab = self.browser.active_tab().id;
            let browser_key = cmd && matches!(&event.logical_key, Key::Character(c) if matches!(c.as_str(), "t" | "w" | "q" | "l" | "r" | "[" | "]" | "s" | "n"));
            if !browser_key {
                if cmd && matches!(&event.logical_key, Key::Character(c) if c.as_str() == "v") {
                    let text = arboard::Clipboard::new().and_then(|mut c| c.get_text()).unwrap_or_default();
                    self.dock.insert_text(tab, &text);
                } else {
                    self.dock.key(tab, event, self.modifiers);
                }
                return;
            }
        }
        // ⌘,: Settings.
        if cmd && event.logical_key == Key::Character(",".into()) {
            if let Some(r) = self.menu_command(MenuCommand::Settings, event_loop) {
                self.start(r);
            }
            return;
        }
        // ⇧⌘B: show or hide the bookmarks bar.
        if cmd && self.modifiers.shift_key() && !self.modifiers.alt_key() && event.physical_key == winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyB) {
            if let Some(r) = self.menu_command(MenuCommand::ShowBookmarksBar, event_loop) {
                self.start(r);
            }
            return;
        }
        if event.logical_key == Key::Named(NamedKey::Escape)
            && let Some(bar) = &mut self.ui.bookmark_bar
            && bar.menu.take().is_some()
        {
            self.refresh();
            return;
        }
        // ⇧⌘D: bookmark all tabs.
        if cmd && self.modifiers.shift_key() && !self.modifiers.alt_key() && event.physical_key == winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyD) {
            self.bookmark_all_tabs();
            return;
        }
        // ⌘D: bookmark this tab; ⌥⌘B: Bookmark manager.
        if cmd && !self.modifiers.shift_key() && !self.modifiers.alt_key() && event.physical_key == winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyD) {
            self.bookmark_tab();
            self.refresh();
            return;
        }
        if cmd && self.modifiers.alt_key() && event.physical_key == winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyB) {
            if let Some(r) = self.menu_command(MenuCommand::BookmarkManager, event_loop) {
                self.start(r);
            }
            return;
        }
        // Typing goes to the QR bubble's field once clicked; Esc closes it.
        if let Some(b) = &mut self.ui.qr_bubble {
            if event.logical_key == Key::Named(NamedKey::Escape) {
                self.ui.qr_bubble = None;
                self.refresh();
                return;
            }
            if b.field.focused {
                match &event.logical_key {
                    Key::Named(NamedKey::Backspace) if !cmd => b.field.backspace(),
                    Key::Character(c) if cmd && c.as_str() == "a" => b.field.select_all = true,
                    Key::Character(c) if cmd && c.as_str() == "v" => {
                        let text = arboard::Clipboard::new().and_then(|mut c| c.get_text()).unwrap_or_default();
                        b.field.insert(text.lines().next().unwrap_or("").trim());
                    }
                    _ if !cmd => {
                        if let Some(text) = &event.text
                            && !text.chars().any(char::is_control)
                        {
                            b.field.insert(text);
                        }
                    }
                    _ => return,
                }
                b.update();
                self.refresh();
                return;
            }
        }
        // Typing goes to the bookmark bubble's name while it is open.
        if !cmd && let Some(b) = &mut self.ui.bookmark_bubble {
            match &event.logical_key {
                Key::Named(NamedKey::Enter) => self.close_bubble(false),
                Key::Named(NamedKey::Escape) => self.close_bubble(false),
                Key::Named(NamedKey::Backspace) => {
                    b.name.backspace();
                    self.refresh();
                }
                _ => {
                    if let Some(text) = &event.text
                        && !text.chars().any(char::is_control)
                    {
                        b.name.insert(text);
                        self.refresh();
                    }
                }
            }
            return;
        }
        // ⌘F: Find; ⌘G and ⇧⌘G: next and previous match.
        if cmd && !self.modifiers.alt_key() && event.physical_key == winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyF) {
            self.open_find();
            return;
        }
        if cmd && !self.modifiers.alt_key() && event.physical_key == winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyG) {
            if self.ui.find.is_none() {
                self.open_find();
            }
            self.find_step(if self.modifiers.shift_key() { -1 } else { 1 });
            return;
        }
        // ⌘Y: History.
        if cmd && !self.modifiers.alt_key() && !self.modifiers.shift_key() && event.physical_key == winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyY) {
            if let Some(r) = self.menu_command(MenuCommand::History, event_loop) {
                self.start(r);
            }
            return;
        }
        // ⌥⌘L: Downloads.
        if cmd && self.modifiers.alt_key() && event.physical_key == winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyL) {
            if let Some(r) = self.menu_command(MenuCommand::Downloads, event_loop) {
                self.start(r);
            }
            return;
        }
        // ⇧⌘⌫: Delete browsing data.
        if cmd && self.modifiers.shift_key() && event.logical_key == Key::Named(NamedKey::Backspace) {
            if let Some(r) = self.menu_command(MenuCommand::DeleteBrowsingData, event_loop) {
                self.start(r);
            }
            return;
        }
        if cmd {
            let req = match &event.logical_key {
                Key::Character(c) => match c.as_str() {
                    "l" => {
                        self.ui_action(UiAction::FocusOmnibox, event_loop);
                        return;
                    }
                    "r" => self.browser.reload(),
                    "[" => self.browser.back(),
                    "]" => self.browser.forward(),
                    "t" => {
                        self.ui_action(UiAction::NewTab, event_loop);
                        return;
                    }
                    "w" => {
                        let active = self.browser.active;
                        self.ui_action(UiAction::CloseTab(active), event_loop);
                        return;
                    }
                    "q" => {
                        event_loop.exit();
                        return;
                    }
                    "s" => {
                        self.save_page();
                        return;
                    }
                    "p" if !self.modifiers.shift_key() && !self.modifiers.alt_key() => {
                        if event.state.is_pressed() && !event.repeat {
                            self.print();
                        }
                        return;
                    }
                    "=" | "+" | "-" | "0" => {
                        self.set_zoom(match c.as_str() {
                            "-" => -1,
                            "0" => 0,
                            _ => 1,
                        });
                        return;
                    }
                    "a" if self.find_focused() => {
                        if let Some(bar) = &mut self.ui.find {
                            bar.field.select_all = true;
                        }
                        None
                    }
                    "a" if self.ui.omnibox.focused => {
                        self.ui.omnibox.select_all = true;
                        None
                    }
                    // In editable content the page has these first (its
                    // undo, bold…; select all is of the editor alone).
                    "a" | "b" | "i" | "u" | "z" | "A" | "B" | "I" | "U" | "Z" => {
                        if event.state.is_pressed() {
                            let letter = c.to_ascii_lowercase();
                            let mods = (self.modifiers.shift_key(), self.modifiers.control_key(), self.modifiers.alt_key(), self.modifiers.super_key());
                            self.to_active_page(move |p, _| {
                                if p.in_editor() {
                                    p.set_key_modifiers(mods.0, mods.1, mods.2, mods.3);
                                    let action = p.edit(EditKey::Key(letter));
                                    p.set_key_modifiers(false, false, false, false);
                                    action
                                } else if letter == "a" {
                                    p.select_all()
                                } else {
                                    PageAction::Ignored
                                }
                            });
                        }
                        None
                    }
                    "c" | "x" => {
                        if event.state.is_pressed() {
                            self.copy(c.as_str() == "x");
                        }
                        return;
                    }
                    "v" => {
                        if event.state.is_pressed() {
                            self.paste();
                        }
                        return;
                    }
                    _ => None,
                },
                _ => None,
            };
            match req {
                Some(r) => self.start(r),
                None => self.refresh(),
            }
            return;
        }

        if self.ui.menu_open && event.logical_key == Key::Named(NamedKey::Escape) {
            self.ui.menu_escape();
            self.refresh();
            return;
        }
        if self.find_focused() {
            match &event.logical_key {
                Key::Named(NamedKey::Enter) => self.find_step(if self.modifiers.shift_key() { -1 } else { 1 }),
                Key::Named(NamedKey::Escape) => self.close_find(),
                Key::Named(NamedKey::Backspace) => {
                    if let Some(bar) = &mut self.ui.find {
                        bar.field.backspace();
                    }
                    self.find_step(0);
                }
                _ => {
                    if let Some(text) = &event.text
                        && !text.chars().any(char::is_control)
                    {
                        if let Some(bar) = &mut self.ui.find {
                            bar.field.insert(text);
                        }
                        self.find_step(0);
                    }
                }
            }
            return;
        }
        // Esc closes the find bar from the page too.
        if self.ui.find.is_some() && !self.ui.omnibox.focused && event.logical_key == Key::Named(NamedKey::Escape) {
            self.close_find();
            return;
        }
        if self.ui.omnibox.focused {
            match &event.logical_key {
                Key::Named(NamedKey::Enter) => {
                    let text = self.ui.omnibox.text.clone();
                    self.ui.omnibox.focused = false;
                    let Some(url) = omnibox_target(&text) else { return };
                    let req = self.browser.navigate(url);
                    self.start(req);
                }
                Key::Named(NamedKey::Escape) => {
                    self.ui.omnibox.focused = false;
                    self.refresh();
                }
                Key::Named(NamedKey::Backspace) => {
                    self.ui.omnibox.backspace();
                    self.refresh();
                }
                _ => {
                    if let Some(text) = &event.text
                        && !text.chars().any(char::is_control)
                    {
                        self.ui.omnibox.insert(text);
                        self.refresh();
                    }
                }
            }
            return;
        }

        if event.logical_key == Key::Named(NamedKey::F5) {
            if let Some(r) = self.browser.reload() {
                self.start(r);
            }
            return;
        }
        // The page's thread decides, in order with the clicks before (a
        // click may have focused a field): a focused form field takes the
        // keyboard (FR-FORM-4); otherwise the keys that scroll scroll the
        // viewport.
        let edit = match &event.logical_key {
            Key::Named(NamedKey::Backspace) => Some(EditKey::Backspace),
            Key::Named(NamedKey::Delete) => Some(EditKey::Delete),
            Key::Named(NamedKey::ArrowLeft) => Some(EditKey::Left),
            Key::Named(NamedKey::ArrowRight) => Some(EditKey::Right),
            Key::Named(NamedKey::Home | NamedKey::ArrowUp) => Some(EditKey::Home),
            Key::Named(NamedKey::End | NamedKey::ArrowDown) => Some(EditKey::End),
            Key::Named(NamedKey::Enter) => Some(EditKey::Enter),
            _ => event.text.as_ref().filter(|t| !t.chars().any(char::is_control)).map(|t| EditKey::Text(t.to_string())),
        };
        // The key as the page's scripts see it when no form field has the
        // focus (UI Events §5): its own name (a field moves its caret to
        // the start for ArrowUp; the page is told ArrowUp).
        let page_key = match &event.logical_key {
            Key::Named(NamedKey::ArrowUp) => Some(EditKey::Key("ArrowUp".to_owned())),
            Key::Named(NamedKey::ArrowDown) => Some(EditKey::Key("ArrowDown".to_owned())),
            Key::Named(NamedKey::Home) => Some(EditKey::Home),
            Key::Named(NamedKey::End) => Some(EditKey::End),
            Key::Named(NamedKey::PageUp) => Some(EditKey::Key("PageUp".to_owned())),
            Key::Named(NamedKey::PageDown) => Some(EditKey::Key("PageDown".to_owned())),
            Key::Named(NamedKey::Escape) => Some(EditKey::Key("Escape".to_owned())),
            Key::Named(NamedKey::Tab) => Some(EditKey::Key("Tab".to_owned())),
            _ => edit.clone(),
        };
        let mods = (self.modifiers.shift_key(), self.modifiers.control_key(), self.modifiers.alt_key(), self.modifiers.super_key());
        let blur = matches!(event.logical_key, Key::Named(NamedKey::Escape | NamedKey::Tab));
        let scroll = match &event.logical_key {
            Key::Named(NamedKey::ArrowDown) => Some(40.0),
            Key::Named(NamedKey::ArrowUp) => Some(-40.0),
            Key::Named(NamedKey::PageDown | NamedKey::Space) => Some(page_step),
            Key::Named(NamedKey::PageUp) => Some(-page_step),
            Key::Named(NamedKey::Home) => Some(f32::MIN),
            Key::Named(NamedKey::End) => Some(f32::MAX),
            _ => None,
        };
        // An open extension popup has the keyboard; Escape closes it.
        if let Some((_, h)) = &self.popup {
            if event.logical_key == Key::Named(NamedKey::Escape) {
                self.close_popup();
                self.refresh();
            } else {
                h.send(move |p, _| if p.focused_control().is_some() { edit.map_or(PageAction::Ignored, |e| p.edit(e)) } else { PageAction::Ignored });
            }
            return;
        }
        if self.browser.active_page().is_none() {
            if let Some(dy) = scroll
                && self.browser.scroll_by(dy)
            {
                self.viewport_scrolled();
            }
            return;
        }
        let shift = self.modifiers.shift_key();
        self.to_active_page(move |p, ctx| {
            p.set_key_modifiers(mods.0, mods.1, mods.2, mods.3);
            if p.focused_control().is_some() {
                if blur {
                    return if p.blur() { PageAction::Repaint } else { PageAction::Ignored };
                }
                return edit.map_or(PageAction::Ignored, |e| if shift { p.edit_extending(e) } else { p.edit(e) });
            }
            // The page sees the key first; the browser scrolls only when
            // the page left the key to it.
            let action = page_key.map_or(PageAction::Ignored, |k| p.edit(k));
            if action == PageAction::Ignored
                && let Some(dy) = scroll
            {
                ctx.post(PageEvent::ScrollViewport(dy));
            }
            action
        });
    }
}

/// Extensions in the window (ADR-0062): the toolbar's buttons, the
/// popup, and `chrome.tabs` asking for tabs.
impl App {
    /// The toolbar's extensions as the active tab sees them, and the tabs
    /// as extensions see them.
    fn sync_extensions(&mut self) {
        let tab = self.browser.active_tab().id;
        let items = crate::extensions::toolbar(Some(tab));
        self.ui.extensions.pinned_order = crate::extensions::pinned_order(&items);
        if let Some(p) = &self.popup
            && let Some(i) = items.iter().position(|e| e.id == p.0)
            && let Some(up) = &mut self.ui.extensions.popup
        {
            up.item = i;
        }
        // An extension turned off or removed takes its popup with it.
        if self.popup.as_ref().is_some_and(|p| !items.iter().any(|e| e.id == p.0)) {
            self.close_popup();
        }
        self.ui.extensions.items = items;
        let (w, h) = self.css_size();
        let top = self.ui.content_top();
        let tabs = self
            .browser
            .tabs
            .iter()
            .zip(&self.ui.tabs)
            .enumerate()
            .map(|(index, (t, m))| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let (width, height) = (w as u32, (h - top).max(0.0) as u32);
                chrominos_engine::extension_api::TabInfo {
                    id: t.id,
                    window_id: 1,
                    index,
                    url: m.url.clone(),
                    title: m.title.clone(),
                    active: index == self.browser.active,
                    loading: m.loading,
                    width,
                    height,
                    fav_icon_url: t.page.as_ref().and_then(|p| p.view().favicon_url.as_ref().map(ToString::to_string)),
                }
            })
            .collect();
        chrominos_engine::extension_api::update_tabs(tabs);
        self.report_window();
    }

    /// The browser window as `chrome.windows` sees it (one window, id 1,
    /// its bounds in CSS pixels).
    fn report_window(&self) {
        let Some(s) = &self.state else { return };
        let w = &s.window;
        let k = f64::from(self.scale());
        let pos = w.outer_position().unwrap_or_default();
        let size = w.outer_size();
        let state = if w.is_minimized() == Some(true) {
            "minimized"
        } else if w.fullscreen().is_some() {
            "fullscreen"
        } else if w.is_maximized() {
            "maximized"
        } else {
            "normal"
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        chrominos_engine::extension_api::update_window(chrominos_engine::extension_api::WindowInfo {
            id: 1,
            left: (f64::from(pos.x) / k).round() as i32,
            top: (f64::from(pos.y) / k).round() as i32,
            width: (f64::from(size.width) / k).round() as u32,
            height: (f64::from(size.height) / k).round() as u32,
            focused: w.has_focus(),
            state: state.to_owned(),
        });
    }

    /// Extension `i`'s button (or its row in the menu): its popup, or
    /// `action.onClicked` when it has none.
    fn extension_clicked(&mut self, i: usize) {
        let Some(id) = self.ui.extensions.items.get(i).map(|e| e.id.clone()) else { return };
        let was = self.popup.as_ref().map(|p| p.0.clone());
        self.close_popup();
        // A second click on the button closes its popup.
        if was.as_deref() == Some(id.as_str()) {
            return;
        }
        let tab = self.browser.active_tab().id;
        let Some(url) = crate::extensions::popup_url(&id, Some(tab)) else {
            chrominos_engine::extension_api::action_clicked(&id, tab);
            return;
        };
        let proxy = self.proxy.clone();
        let _ = std::thread::Builder::new().name(format!("popup-{id}")).spawn(move || {
            chrominos_engine::extension_api::set_thread_tab(None);
            let Ok(mut page) = Page::load(&url, Viewport::new(25, 25)) else { return };
            crate::extensions::fit_popup(&mut page);
            let _ = proxy.send_event(UserEvent::PopupLoaded { ext: id, page: Box::new(page) });
        });
    }

    /// The popup page loaded: it shows under its button.
    fn show_popup(&mut self, ext: String, page: Page) {
        let Some(item) = self.ui.extensions.items.iter().position(|e| e.id == ext) else { return };
        self.close_popup();
        let v = page.viewport();
        let proxy = self.proxy.clone();
        let host = PageHost::new(page, std::sync::Arc::new(move |host, event| {
            let _ = proxy.send_event(UserEvent::Page { host, event });
        }));
        #[allow(clippy::cast_precision_loss)]
        let size = (v.width as f32, v.height as f32);
        self.ui.extensions.popup = Some(chrominos_ui::ExtensionPopup { item, size, frame: None });
        self.popup = Some((ext, host));
        self.paint_popup();
        self.refresh();
    }

    /// Asks the popup's thread for a new picture, at the content's size.
    fn paint_popup(&self) {
        let Some((_, h)) = &self.popup else { return };
        let (proxy, host, scale) = (self.proxy.clone(), h.id(), self.scale());
        h.send(move |p, _| {
            let size = crate::extensions::fit_popup(p);
            let frame = crate::extensions::paint_popup(p, scale);
            let _ = proxy.send_event(UserEvent::PopupFrame { host, size, frame });
            PageAction::Ignored
        });
    }

    fn close_popup(&mut self) {
        // The page's thread ends with its host, as a popup's renderer
        // closes with its bubble.
        self.popup = None;
        self.ui.extensions.popup = None;
    }

    /// What the popup's thread told the browser.
    fn popup_event(&mut self, event: PageEvent) {
        match event {
            PageEvent::Action(PageAction::Repaint) => self.paint_popup(),
            // `window.close()` and links: a link opens in a new tab, as
            // from Chrome's popups.
            PageEvent::Action(PageAction::Navigate(url)) => {
                let req = self.browser.new_tab(url);
                self.close_popup();
                self.start(req);
            }
            PageEvent::Cursor { link, .. } => {
                if let Some(s) = &self.state {
                    s.window.set_cursor(if link { CursorIcon::Pointer } else { CursorIcon::Default });
                }
            }
            _ => {}
        }
    }

    /// The pointer at window `(x, y)` over the popup: a press (`Some(true)`),
    /// a release (`Some(false)`) or a move. Returns whether it was over
    /// the popup.
    fn popup_pointer(&mut self, x: f32, y: f32, press: Option<bool>) -> bool {
        let (w, _) = self.css_size();
        let Some(r) = self.ui.popup_rect(w) else { return false };
        let Some((_, h)) = &self.popup else { return false };
        let (px, py) = (x - r.x, y - r.y);
        let inside = r.contains(x, y);
        match press {
            Some(true) => h.send(move |p, _| p.pointer_down(px, py)),
            Some(false) => h.send(move |p, _| p.pointer_up(px, py)),
            None if inside => h.send(move |p, ctx| {
                let action = p.pointer_move(px, py, 0);
                ctx.post(PageEvent::Cursor { link: p.link_at(px, py).is_some(), field: p.is_text_control_at(px, py) });
                action
            }),
            None => {}
        }
        inside
    }

    /// `chrome.tabs.create`, `update`, `remove` and `reload`.
    fn extension_tabs(&mut self, r: chrominos_engine::extension_api::BrowserRequest, event_loop: &ActiveEventLoop) {
        let props = &r.args["props"];
        let index_of = |b: &Browser, id: Option<u64>| match id {
            Some(id) => b.tabs.iter().position(|t| t.id == id),
            None => Some(b.active),
        };
        let url = props["url"].as_str().and_then(|u| Url::parse(u).ok());
        let result = match r.op.as_str() {
            "create" => {
                let before = self.browser.active;
                let url = url.unwrap_or_else(|| Url::parse(browser::NEW_TAB_URL).expect("valid"));
                let req = self.browser.new_tab(url.clone());
                let id = req.tab_id;
                self.start(req);
                if props["active"] == false {
                    self.browser.select(before);
                }
                self.sync_extensions();
                let mut tab = chrominos_engine::extension_api::tab(id, &r.ext).unwrap_or(serde_json::Value::Null);
                // Chrome's answer before the load commits.
                tab["pendingUrl"] = serde_json::json!(url.as_str());
                tab["status"] = serde_json::json!("loading");
                tab["url"] = serde_json::json!("");
                Ok(tab)
            }
            "update" | "reload" => match index_of(&self.browser, r.args["tabId"].as_u64()) {
                None => Err(format!("No tab with id: {}.", r.args["tabId"])),
                Some(i) => {
                    let id = self.browser.tabs[i].id;
                    let before = self.browser.active;
                    self.browser.select(i);
                    let req = if r.op == "reload" { self.browser.reload() } else { url.map(|u| self.browser.navigate(u)) };
                    if let Some(req) = req {
                        self.start(req);
                    }
                    if r.op == "reload" || props["active"] != true {
                        self.browser.select(before);
                    }
                    Ok(serde_json::json!(id))
                }
            },
            "remove" => {
                let ids: Vec<u64> = r.args["tabIds"].as_array().map(|a| a.iter().filter_map(serde_json::Value::as_u64).collect()).unwrap_or_default();
                match ids.iter().find(|id| !self.browser.tabs.iter().any(|t| t.id == **id)) {
                    Some(bad) => Err(format!("No tab with id: {bad}.")),
                    None => {
                        for id in ids {
                            if let Some(i) = self.browser.tabs.iter().position(|t| t.id == id)
                                && !self.browser.close_tab(i)
                            {
                                event_loop.exit();
                            }
                        }
                        Ok(serde_json::Value::Null)
                    }
                }
            }
            "openPopup" => match self.ui.extensions.items.iter().position(|e| e.id == r.ext) {
                Some(i) => {
                    if self.popup.as_ref().is_none_or(|p| p.0 != r.ext) {
                        self.extension_clicked(i);
                    }
                    Ok(serde_json::Value::Null)
                }
                None => Err("Could not find an active browser window.".into()),
            },
            // `chrome.windows.update` on the one window.
            "windowUpdate" => {
                if let Some(s) = &self.state {
                    let w = &s.window;
                    let k = f64::from(self.scale());
                    match props["state"].as_str() {
                        Some("minimized") => w.set_minimized(true),
                        Some("maximized") => w.set_maximized(true),
                        Some("fullscreen" | "locked-fullscreen") => w.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None))),
                        Some("normal") => {
                            w.set_fullscreen(None);
                            w.set_maximized(false);
                            w.set_minimized(false);
                        }
                        _ => {}
                    }
                    let pos = w.outer_position().unwrap_or_default();
                    let num = |key: &str| props[key].as_f64();
                    if num("left").is_some() || num("top").is_some() {
                        let x = num("left").map_or(f64::from(pos.x), |v| v * k);
                        let y = num("top").map_or(f64::from(pos.y), |v| v * k);
                        w.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
                    }
                    if num("width").is_some() || num("height").is_some() {
                        // The frame's size: what it adds around the content stays.
                        let (outer, inner) = (w.outer_size(), w.inner_size());
                        let (dw, dh) = (f64::from(outer.width) - f64::from(inner.width), f64::from(outer.height) - f64::from(inner.height));
                        let width = num("width").map_or(f64::from(inner.width), |v| v * k - dw);
                        let height = num("height").map_or(f64::from(inner.height), |v| v * k - dh);
                        let _ = w.request_inner_size(PhysicalSize::new(width.max(1.0), height.max(1.0)));
                    }
                    if props["focused"] == true {
                        w.focus_window();
                    }
                    if props["drawAttention"] == true {
                        w.request_user_attention(Some(winit::window::UserAttentionType::Informational));
                    }
                }
                self.report_window();
                Ok(serde_json::Value::Null)
            }
            // `chrome.windows.remove`: the window closes with its tabs.
            "windowRemove" => {
                (r.done)(Ok(serde_json::Value::Null));
                event_loop.exit();
                return;
            }
            _ => Err("Unknown operation".into()),
        };
        (r.done)(result);
        self.refresh();
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Chrominos")
            .with_inner_size(LogicalSize::new(1200.0, 860.0))
            .with_min_inner_size(LogicalSize::new(400.0, 300.0));
        // Like Chrome on macOS: no separate title bar; the tab strip extends
        // under the (transparent) title bar, beside the traffic lights.
        #[cfg(target_os = "macos")]
        let attrs = {
            use winit::platform::macos::WindowAttributesExtMacOS;
            attrs.with_titlebar_transparent(true).with_title_hidden(true).with_fullsize_content_view(true)
        };
        // See-through where videos are behind the page (ADR-0081); what is
        // opaque is said with each frame. Not on X11, where softbuffer
        // shows frames without alpha.
        #[cfg(target_os = "linux")]
        let attrs = attrs.with_transparent(winit::platform::wayland::ActiveEventLoopExtWayland::is_wayland(event_loop));
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Rc::new(w),
            Err(e) => {
                eprintln!("failed to create window: {e}");
                event_loop.exit();
                return;
            }
        };
        let context = softbuffer::Context::new(Rc::clone(&window)).expect("softbuffer context");
        let surface = softbuffer::Surface::new(&context, Rc::clone(&window)).expect("softbuffer surface");
        #[cfg(target_os = "macos")]
        let mut presenter = crate::present::Presenter::new(&window);
        #[cfg(target_os = "linux")]
        let presenter = crate::present::Presenter::new(&window);
        #[cfg(target_os = "linux")]
        if presenter.is_none() {
            window.set_transparent(false);
        }
        #[cfg(target_os = "macos")]
        let compositor = if presenter.is_some() && std::env::var("CHROMINOS_GPU").is_ok_and(|v| v != "0") {
            match chrominos_gpu::GpuRaster::new() {
                Some(g) => {
                    eprintln!("GPU rasterisation on the compositor thread: {}", g.adapter());
                    presenter.take().map(|p| crate::compositor::Compositor::start(p, g, self.proxy.clone()))
                }
                None => {
                    eprintln!("GPU rasterisation: no adapter; drawing on the CPU");
                    None
                }
            }
        } else {
            None
        };
        self.state = Some(WindowState {
            window,
            surface,
            frame: None,
            damage_history: Vec::new(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            presenter,
            #[cfg(target_os = "macos")]
            compositor,
            #[cfg(target_os = "linux")]
            pacer: crate::pacer::Pacer::start(self.proxy.clone()),
            _context: context,
        });
        self.update_viewport();
        for url in self.start_urls.clone() {
            let req = self.browser.new_tab(url);
            self.start(req);
        }
        self.browser.select(0);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        // The last tab was closed and the window is closing: what is still
        // queued (a second click on the close button) has no tab to go to.
        if self.browser.tabs.is_empty() {
            event_loop.exit();
            return;
        }
        match event {
            UserEvent::Page { host, event } => self.page_event(host, event),
            #[cfg(target_os = "linux")]
            UserEvent::VideoFrame => self.show_videos(),
            #[cfg(target_os = "macos")]
            UserEvent::VideoLayers(ids) => {
                self.to_active_page(move |p, _| {
                    p.set_video_layers(&ids);
                    PageAction::Ignored
                });
            }
            UserEvent::Preview { req, page } => {
                if self.browser.preview(req.tab_id, req.nav_id, *page) {
                    self.update_viewport();
                }
                self.refresh();
            }
            UserEvent::Downloads | UserEvent::Bookmarks => self.refresh(),
            UserEvent::Prefs => {
                // Pages at the default zoom follow a new default, as in
                // Chrome.
                let zoom = crate::prefs::default_zoom();
                if (self.browser.zoom - self.browser.default_zoom).abs() < 0.001 && (zoom - self.browser.zoom).abs() >= 0.001 {
                    self.browser.zoom = zoom;
                    self.browser.default_zoom = zoom;
                    self.update_viewport();
                }
                self.browser.default_zoom = zoom;
                self.refresh();
            }
            UserEvent::Print { tab, outcome } => self.end_print(tab, outcome),
            UserEvent::TaskManagerTick => self.sample_tasks(),
            UserEvent::Extensions => self.refresh(),
            UserEvent::LoadUnpacked => {
                let start = std::env::var_os("HOME").map_or_else(|| std::path::PathBuf::from("/"), std::path::PathBuf::from);
                if let Some(dir) = crate::dialogs::choose_folder(&start) {
                    let _ = crate::extensions::load_unpacked(&dir);
                }
                self.refresh();
            }
            UserEvent::ExtensionTabs(r) => self.extension_tabs(r, event_loop),
            UserEvent::PopupLoaded { ext, page } => self.show_popup(ext, *page),
            UserEvent::PopupFrame { host, size, frame } => {
                if self.popup.as_ref().is_some_and(|(_, h)| h.id() == host)
                    && let Some(p) = &mut self.ui.extensions.popup
                {
                    #[allow(clippy::cast_precision_loss)]
                    let size = (size.0 as f32, size.1 as f32);
                    p.size = size;
                    p.frame = frame;
                    if let Some(s) = &self.state {
                        s.window.request_redraw();
                    }
                }
            }
            UserEvent::ChooseDownloadDir => {
                if let Some(dir) = crate::dialogs::choose_folder(&crate::prefs::download_dir()) {
                    crate::prefs::set_download_dir(&dir);
                }
            }
            UserEvent::Download(incoming, name) => self.save_download(incoming, name.as_deref()),
            UserEvent::OpenTabs(urls) => {
                // In the background, as Chrome opens them.
                let active = self.browser.active;
                for url in urls {
                    let req = self.browser.new_tab(url);
                    self.start(req);
                }
                self.browser.select(active);
                self.refresh();
            }
            UserEvent::Loaded { req, result } if matches!(*result, Err(crate::browser::Failure::Download(_))) => {
                let Err(crate::browser::Failure::Download(id)) = *result else { unreachable!() };
                self.browser.abandon(req.tab_id, req.nav_id, &req.url);
                if let Some(incoming) = chrominos_net::download::take(id) {
                    self.downloaded = true;
                    self.save_download(incoming, None);
                }
                self.refresh();
            }
            UserEvent::Loaded { req, result } => {
                let result = (*result).map_err(|e| e.to_string());
                let committed = result.is_ok();
                if std::env::var_os("CHROMINOS_MSG_LOG").is_some_and(|v| v != "0") {
                    eprintln!(
                        "[msg {}] tab {} finished loading {}",
                        chrominos_engine::log_clock(),
                        req.tab_id,
                        req.url.as_str().chars().take(90).collect::<String>()
                    );
                }
                if self.browser.complete(req.tab_id, req.nav_id, result, &req.url) {
                    if committed {
                        self.record_visit(req.tab_id);
                    }
                    // The open find bar searches the new page.
                    if self.ui.find.is_some() && self.browser.active_tab().id == req.tab_id {
                        self.find_step(0);
                    }
                    self.update_viewport();
                    if std::mem::take(&mut self.open_devtools) {
                        self.refresh();
                        self.open_devtools();
                    }
                    self.schedule_meta_refresh(req.tab_id, req.nav_id);
                    self.fetch_favicon(req.tab_id, req.nav_id);
                    // CHROMINOS_SAVE_ON_LOAD=1: save each page once loaded (TESTING §4).
                    if std::env::var_os("CHROMINOS_SAVE_ON_LOAD").is_some_and(|v| v != "0") && self.browser.active_tab().id == req.tab_id {
                        self.save_page();
                    }
                }
                self.refresh();
            }
            UserEvent::Favicon { tab_id, nav_id, icon } => {
                if self.browser.set_favicon(tab_id, nav_id, icon) {
                    self.refresh();
                }
            }
            UserEvent::DevToolsNavigate { tab, url } => {
                if let Some(i) = self.browser.tabs.iter().position(|t| t.id == tab) {
                    self.browser.select(i);
                    let req = match url {
                        Some(u) => Some(self.browser.navigate(u)),
                        None => self.browser.reload(),
                    };
                    if let Some(r) = req {
                        self.start(r);
                    }
                }
            }
            UserEvent::DevToolsFrame { tab } => {
                if tab == self.browser.active_tab().id {
                    self.sync_dock();
                    if let Some(s) = &self.state {
                        s.window.request_redraw();
                    }
                }
            }
            UserEvent::Refresh { tab_id, nav_id, url } => {
                if let Some(req) = self.browser.follow_refresh(tab_id, nav_id, url) {
                    self.start(req);
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        // The last tab was closed and the window is closing: what is still
        // queued (a second click on the close button) has no tab to go to.
        if self.browser.tabs.is_empty() {
            event_loop.exit();
            return;
        }
        if self.task_manager.as_ref().is_some_and(|t| t.window.id() == id) {
            self.task_manager_event(&event);
            return;
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(PhysicalSize { .. }) | WindowEvent::ScaleFactorChanged { .. } => {
                self.update_viewport();
                self.refresh();
                self.report_window();
            }
            WindowEvent::Focused(_) | WindowEvent::Moved(_) => self.report_window(),
            WindowEvent::RedrawRequested => self.redraw(),
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = position;
                if self.dock.resizing {
                    let (w, _) = self.css_size();
                    #[allow(clippy::cast_possible_truncation)]
                    let x = (position.x / f64::from(self.scale())) as f32;
                    self.dock.drag_divider(x, w);
                    self.update_viewport();
                    self.refresh();
                    return;
                }
                self.hover();
                self.pointer_to_page();
                let tab = self.browser.active_tab().id;
                if self.dock.pressed {
                    let (w, _) = self.css_size();
                    let k = f64::from(self.scale());
                    #[allow(clippy::cast_possible_truncation)]
                    let (x, y) = ((position.x / k) as f32, (position.y / k) as f32);
                    if let Some(c) = self.ui.devtools.as_ref().map(|p| p.content(w, self.ui.content_top())) {
                        self.dock.mouse(tab, "mouseMoved", x - c.x, y - c.y, self.modifiers);
                    }
                } else if let Some(Some((x, y))) = self.over_dock() {
                    self.dock.mouse(tab, "mouseMoved", x, y, self.modifiers);
                }
            }
            WindowEvent::CursorLeft { .. } if !self.page_pressed => {
                if std::mem::take(&mut self.page_hovered) {
                    self.to_active_page(|p, _| p.pointer_leave());
                }
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                self.click(event_loop);
            }
            WindowEvent::MouseInput { state: ElementState::Released, button: MouseButton::Left, .. } => {
                self.release();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                #[allow(clippy::cast_possible_truncation)]
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (-x * 40.0, -y * 40.0),
                    MouseScrollDelta::PixelDelta(p) => {
                        let k = f64::from(self.scale());
                        (-(p.x / k) as f32, -(p.y / k) as f32)
                    }
                };
                let k = f64::from(self.scale());
                #[allow(clippy::cast_possible_truncation)]
                let (x, y) = ((self.cursor.x / k) as f32, (self.cursor.y / k) as f32);
                if let Some(d) = &mut self.ui.bookmark_all {
                    // The dialog's tree scrolls by rows; nothing else does.
                    self.all_tabs_wheel += dy;
                    #[allow(clippy::cast_possible_truncation)]
                    let rows = (self.all_tabs_wheel / 28.0).trunc() as i32;
                    if rows != 0 {
                        #[allow(clippy::cast_precision_loss)]
                        let used = rows as f32 * 28.0;
                        self.all_tabs_wheel -= used;
                        d.scroll_by(rows);
                        self.refresh();
                    }
                } else if let Some(Some((x, y))) = self.over_dock() {
                    self.dock.wheel(self.browser.active_tab().id, x, y, dx, dy, self.modifiers);
                } else if y >= self.ui.content_top() && !self.ui.menu_open {
                    let z = self.browser.zoom;
                    let (px, py) = self.to_page(x, y);
                    match self.browser.wheel(px, py - self.browser.active_tab().scroll_y, dx / z, dy / z) {
                        crate::browser::Scrolled::Viewport => self.viewport_scrolled(),
                        // The page's thread scrolls it and says so.
                        crate::browser::Scrolled::Page | crate::browser::Scrolled::Nothing => {}
                    }
                } else {
                    self.refresh();
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.key(&event, event_loop);
            }
            WindowEvent::KeyboardInput { event, .. } if self.dock.focused => {
                self.dock.key(self.browser.active_tab().id, &event, self.modifiers);
            }
            _ => {}
        }
    }
}

/// The videos of the active page the window shows through layers: where
/// its last frame left holes for them, with the frames to show now.
/// The page is told which they are, so their new frames need no repaint.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn videos(browser: &Browser, holes: &[chrominos_engine::VideoHole]) -> Vec<crate::present::Video> {
    let Some(page) = browser.active_page() else { return Vec::new() };
    let view = page.view();
    let out: Vec<crate::present::Video> = holes
        .iter()
        .filter_map(|h| {
            // The frame due now: the page's thread may be behind.
            let (_, time, picture) = view.videos.iter().find(|f| f.0 == h.id)?;
            let (time, picture) = view.players.video_frame(h.id).unwrap_or_else(|| (*time, std::sync::Arc::clone(picture)));
            Some(crate::present::Video {
                id: h.id,
                frame: [h.frame.x, h.frame.y, h.frame.w, h.frame.h],
                clip: [h.clip.x, h.clip.y, h.clip.w, h.clip.h],
                time,
                picture,
            })
        })
        .collect();
    let ids: Vec<usize> = out.iter().map(|v| v.id).collect();
    page.send(move |p, _| {
        p.set_video_layers(&ids);
        PageAction::Ignored
    });
    out
}

/// Starts another Chrominos process (one window per process) with extra
/// environment variables.
fn spawn_window(env: &[(&str, &str)]) {
    let started = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).envs(env.iter().copied()).spawn());
    if let Err(e) = started {
        eprintln!("[shell] opening a new window failed: {e}");
    }
}

/// Where the omnibox takes `text` (Chrome's `AutocompleteInput`
/// classification, simplified): a URL or something that looks like a host,
/// else a search with the chosen engine (ADR-0048). Words with spaces,
/// a single word without a dot, port or scheme ("rust", but not
/// "localhost"), and `?`-prefixed text search.
fn omnibox_target(text: &str) -> Option<Url> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let forced = t.strip_prefix('?');
    let looks_like_url = forced.is_none()
        && !t.contains(char::is_whitespace)
        && (t.contains('.') || t.contains(':') || t.contains('/') || t.eq_ignore_ascii_case("localhost"));
    // "host:port…" is a host and port, not a scheme (Chrome's fixup).
    let host_port = t.split_once(':').is_some_and(|(host, rest)| {
        !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') && rest.chars().take_while(char::is_ascii_digit).count() > 0 && rest.trim_start_matches(|c: char| c.is_ascii_digit()).chars().next().is_none_or(|c| c == '/' || c == '?' || c == '#')
    });
    if host_port && let Ok(url) = Url::parse(&format!("http://{t}")) {
        return Some(url);
    }
    if looks_like_url && let Ok(url) = chrominos_engine::fixup_url(t) {
        return Some(url);
    }
    Url::parse(&crate::prefs::search_url(forced.unwrap_or(t))).ok()
}

#[cfg(test)]
mod omnibox_tests {
    use super::omnibox_target;

    /// As Chrome classifies what is typed: hosts and URLs go there, words
    /// are searched.
    #[test]
    fn words_are_searched_and_hosts_are_visited() {
        let go = |t: &str| omnibox_target(t).map(|u| u.to_string()).unwrap_or_default();
        assert_eq!(go("example.com"), "https://example.com/");
        assert_eq!(go("localhost:8000/x"), "http://localhost:8000/x");
        assert_eq!(go("https://a.test/b?c"), "https://a.test/b?c");
        assert_eq!(go("rust"), "https://www.google.com/search?q=rust");
        assert_eq!(go("what is rust"), "https://www.google.com/search?q=what+is+rust");
        assert_eq!(go("?example.com"), "https://www.google.com/search?q=example.com");
        assert!(omnibox_target("  ").is_none());
    }
}
