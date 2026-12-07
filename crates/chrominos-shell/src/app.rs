//! The windowed browser: winit event loop, softbuffer presentation, input
//! routing and background page loading (≈ Chromium's `BrowserView` +
//! `RenderWidgetHostViewMac` input plumbing, radically simplified).
//!
//! Threading: the UI thread owns all state. Each navigation runs
//! fetch→parse→style→layout→paint on a short-lived loader thread and posts
//! the finished `Page` back as a [`UserEvent`], so the UI never blocks on the
//! network.

use crate::browser::{self, Browser, LoadRequest};
use crate::frame;
use chrominos_engine::{EditKey, Page, PageAction, Viewport};
use chrominos_net::Url;
use chrominos_ui::{BrowserUi, UiAction};
use std::num::NonZeroU32;
use std::rc::Rc;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, Window, WindowId};

/// Events posted to the UI thread.
pub enum UserEvent {
    /// A navigation finished.
    Loaded {
        /// The request that was executed.
        req: LoadRequest,
        /// The rendered page or an error message.
        result: Box<Result<Page, String>>,
    },
    /// An early preview of a navigation in progress.
    Preview {
        /// The request being executed.
        req: LoadRequest,
        /// The page before its scripts, images and web fonts finish.
        page: Box<Page>,
    },
    /// Mail arrived for a page's or frame's scripts (from a worker or
    /// another frame): the event loop wakes so `about_to_wait` polls it.
    Wake,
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
    /// The pointer is over the page (it was told when it left).
    page_hovered: bool,
}

/// Runs the browser until the window closes, with a tab for each of
/// `start_urls` (at least one).
///
/// # Errors
/// Fails if the event loop cannot be created.
pub fn run(start_urls: Vec<Url>) -> Result<(), Box<dyn std::error::Error>> {
    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    let waker = event_loop.create_proxy();
    chrominos_engine::set_script_waker(move || {
        let _ = waker.send_event(UserEvent::Wake);
    });
    let mut app = App {
        proxy: event_loop.create_proxy(),
        state: None,
        browser: Browser::new(Viewport::new(1200, 800)),
        ui: BrowserUi::default(),
        start_urls,
        modifiers: ModifiersState::empty(),
        cursor: PhysicalPosition::new(0.0, 0.0),
        page_pressed: false,
        page_hovered: false,
    };
    event_loop.run_app(&mut app)?;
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
        let (w, h) = self.css_size();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let vp = Viewport::new(w.max(1.0) as u32, (h - BrowserUi::top_height()).max(1.0) as u32);
        self.browser.set_viewport(vp);
    }

    fn start(&mut self, req: LoadRequest) {
        let proxy = self.proxy.clone();
        std::thread::Builder::new()
            .name(format!("loader-{}", req.nav_id))
            .spawn(move || {
                let early = proxy.clone();
                let preview_req = req.clone();
                let result = browser::execute_progressive(&req, move |page| {
                    let _ = early.send_event(UserEvent::Preview { req: preview_req, page: Box::new(page) });
                });
                let _ = proxy.send_event(UserEvent::Loaded { req, result: Box::new(result) });
            })
            .expect("failed to spawn loader thread");
        self.refresh();
    }

    /// Starts the timer for the loaded page's declarative refresh, if any.
    fn schedule_meta_refresh(&self, tab_id: u64, nav_id: u64) {
        let Some(tab) = self.browser.tabs.iter().find(|t| t.id == tab_id) else { return };
        let Some((delay, url)) = tab.page.as_ref().and_then(Page::meta_refresh) else { return };
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs_f32(delay.min(86_400.0)));
            let _ = proxy.send_event(UserEvent::Refresh { tab_id, nav_id, url });
        });
    }

    fn refresh(&mut self) {
        let active = self.browser.active;
        if let Some(tab) = self.browser.tabs.get_mut(active) {
            tab.sync_url_from_page();
        }
        self.browser.sync_ui(&mut self.ui);
        if let Some(s) = &self.state {
            s.window.set_title(&format!("{} - Chrominos", self.browser.active_tab().title()));
            s.window.request_redraw();
        }
    }

    fn redraw(&mut self) {
        let (w, h) = self.css_size();
        let scale = self.scale();
        let Ok(canvas) = frame::compose(&self.browser, &self.ui, w, h, scale) else { return };
        let Some(state) = &mut self.state else { return };
        let (Some(pw), Some(ph)) = (NonZeroU32::new(canvas.width()), NonZeroU32::new(canvas.height())) else { return };
        if state.surface.resize(pw, ph).is_err() {
            return;
        }
        let Ok(mut buffer) = state.surface.buffer_mut() else { return };
        for (dst, px) in buffer.iter_mut().zip(canvas.data().as_chunks::<4>().0) {
            *dst = (u32::from(px[0]) << 16) | (u32::from(px[1]) << 8) | u32::from(px[2]);
        }
        let _ = buffer.present();
    }

    fn ui_action(&mut self, action: UiAction, event_loop: &ActiveEventLoop) {
        let req = match action {
            UiAction::Back => self.browser.back(),
            UiAction::Forward => self.browser.forward(),
            UiAction::Reload => self.browser.reload(),
            UiAction::FocusOmnibox => {
                self.active_page_mut().map(Page::blur);
                self.ui.omnibox.focused = true;
                self.ui.omnibox.select_all = true;
                None
            }
            UiAction::SelectTab(i) => {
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
            // Not implemented yet: these controls are drawn for UI parity.
            UiAction::TabSearch | UiAction::Bookmark | UiAction::Profile | UiAction::Menu => None,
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

    /// The active tab's page, if loaded.
    fn active_page_mut(&mut self) -> Option<&mut Page> {
        let i = self.browser.active;
        self.browser.tabs.get_mut(i).and_then(|t| t.page.as_mut())
    }

    /// Starts the navigation a form submission asked for. Returns whether
    /// there was one.
    fn page_action(&mut self, action: PageAction) -> bool {
        let req = match action {
            PageAction::Navigate(url) => self.browser.navigate_from_page(url, None),
            PageAction::Post { url, body } => self.browser.navigate_from_page(url, Some(body)),
            PageAction::Ignored | PageAction::Repaint => return false,
        };
        self.start(req);
        true
    }

    fn click(&mut self, event_loop: &ActiveEventLoop) {
        let k = f64::from(self.scale());
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = ((self.cursor.x / k) as f32, (self.cursor.y / k) as f32);
        let (w, _) = self.css_size();
        if let Some(action) = self.ui.hit_test(w, x, y) {
            self.active_page_mut().map(Page::blur);
            self.ui_action(action, event_loop);
            return;
        }
        if y < chrominos_ui::metrics::TAB_STRIP_HEIGHT {
            // Empty tab-strip space acts as the title bar.
            if let Some(s) = &self.state {
                let _ = s.window.drag_window();
            }
            return;
        }
        self.ui.omnibox.focused = false;
        let top = BrowserUi::top_height();
        if y >= top {
            let doc_y = y - top + self.browser.active_tab().scroll_y;
            // The page handles the click: its scripts, then form controls
            // and links.
            // The press reaches the page's scripts now; the release (in
            // `release`) brings the click and its default action.
            self.page_pressed = true;
            if let Some(action) = self.active_page_mut().map(|p| p.pointer_down(x, doc_y))
                && self.page_action(action)
            {
                return;
            }
        }
        self.refresh();
    }

    /// The pointer in CSS pixels: viewport `x`, and `y` in the page's
    /// document (it may be above the page, over the browser's UI).
    fn page_point(&self) -> (f32, f32, bool) {
        let k = f64::from(self.scale());
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = ((self.cursor.x / k) as f32, (self.cursor.y / k) as f32);
        let top = BrowserUi::top_height();
        (x, y - top + self.browser.active_tab().scroll_y, y >= top)
    }

    /// The primary button came up: the page gets the release if it got
    /// the press.
    fn release(&mut self) {
        if !std::mem::take(&mut self.page_pressed) {
            return;
        }
        let (x, doc_y, _) = self.page_point();
        if let Some(action) = self.active_page_mut().map(|p| p.pointer_up(x, doc_y))
            && (self.page_action(action.clone()) || matches!(action, PageAction::Ignored))
        {
            return;
        }
        self.refresh();
    }

    /// Tells the page where the pointer is: moves over it (or anywhere
    /// during a drag that began in it), or that it left.
    fn pointer_to_page(&mut self) {
        let (x, doc_y, over_page) = self.page_point();
        let action = if over_page || self.page_pressed {
            self.page_hovered = true;
            let buttons = u16::from(self.page_pressed);
            self.active_page_mut().map(|p| p.pointer_move(x, doc_y, buttons))
        } else if std::mem::take(&mut self.page_hovered) {
            self.active_page_mut().map(Page::pointer_leave)
        } else {
            None
        };
        match action {
            Some(PageAction::Repaint) => self.refresh(),
            Some(a @ (PageAction::Navigate(_) | PageAction::Post { .. })) => {
                self.page_action(a);
            }
            _ => {}
        }
    }

    fn hover(&mut self) {
        let k = f64::from(self.scale());
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = ((self.cursor.x / k) as f32, (self.cursor.y / k) as f32);
        let (w, _) = self.css_size();
        let hovered = self.ui.hit_test(w, x, y);
        let top = BrowserUi::top_height();
        let tab = self.browser.active_tab();
        let over_link = y >= top && tab.page.as_ref().and_then(|p| p.link_at(x, y - top + tab.scroll_y)).is_some();
        let over_field = y >= top && tab.page.as_ref().is_some_and(|p| p.is_text_control_at(x, y - top + tab.scroll_y));
        if let Some(s) = &self.state {
            s.window.set_cursor(match hovered {
                Some(UiAction::FocusOmnibox) => CursorIcon::Text,
                _ if over_field => CursorIcon::Text,
                _ if over_link => CursorIcon::Pointer,
                _ => CursorIcon::Default,
            });
        }
        if hovered != self.ui.hovered {
            self.ui.hovered = hovered;
            if let Some(s) = &self.state {
                s.window.request_redraw();
            }
        }
    }

    fn key(&mut self, event: &KeyEvent, event_loop: &ActiveEventLoop) {
        let cmd = if cfg!(target_os = "macos") { self.modifiers.super_key() } else { self.modifiers.control_key() };
        #[allow(clippy::cast_precision_loss)]
        let page_step = self.browser.viewport.height as f32 * 0.875;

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
                    "a" if self.ui.omnibox.focused => {
                        self.ui.omnibox.select_all = true;
                        None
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

        if self.ui.omnibox.focused {
            match &event.logical_key {
                Key::Named(NamedKey::Enter) => {
                    let text = self.ui.omnibox.text.clone();
                    self.ui.omnibox.focused = false;
                    let url = chrominos_engine::fixup_url(&text).unwrap_or_else(|_| {
                        // Not a URL: show an explanatory error page.
                        Url::parse(&format!("data:text/html,Not a URL: {}", text.replace('#', "%23")))
                            .unwrap_or_else(|_| Url::parse("about:blank").expect("valid"))
                    });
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

        // A focused form field takes the keyboard (FR-FORM-4).
        if self.active_page_mut().is_some_and(|p| p.focused_control().is_some()) {
            let edit = match &event.logical_key {
                Key::Named(NamedKey::Backspace) => Some(EditKey::Backspace),
                Key::Named(NamedKey::Delete) => Some(EditKey::Delete),
                Key::Named(NamedKey::ArrowLeft) => Some(EditKey::Left),
                Key::Named(NamedKey::ArrowRight) => Some(EditKey::Right),
                Key::Named(NamedKey::Home | NamedKey::ArrowUp) => Some(EditKey::Home),
                Key::Named(NamedKey::End | NamedKey::ArrowDown) => Some(EditKey::End),
                Key::Named(NamedKey::Enter) => Some(EditKey::Enter),
                Key::Named(NamedKey::Escape | NamedKey::Tab) => {
                    self.active_page_mut().map(Page::blur);
                    None
                }
                _ => event.text.as_ref().filter(|t| !t.chars().any(char::is_control)).map(|t| EditKey::Text(t.to_string())),
            };
            if let Some(action) = edit.and_then(|e| self.active_page_mut().map(|p| p.edit(e)))
                && self.page_action(action)
            {
                return;
            }
            self.refresh();
            return;
        }

        let scroll = match &event.logical_key {
            Key::Named(NamedKey::ArrowDown) => Some(40.0),
            Key::Named(NamedKey::ArrowUp) => Some(-40.0),
            Key::Named(NamedKey::PageDown | NamedKey::Space) => Some(page_step),
            Key::Named(NamedKey::PageUp) => Some(-page_step),
            Key::Named(NamedKey::Home) => Some(f32::MIN),
            Key::Named(NamedKey::End) => Some(f32::MAX),
            Key::Named(NamedKey::F5) => {
                if let Some(r) = self.browser.reload() {
                    self.start(r);
                }
                None
            }
            _ => None,
        };
        if let Some(dy) = scroll {
            self.browser.scroll_by(dy);
            self.refresh();
        }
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
        self.state = Some(WindowState { window, surface, _context: context });
        self.update_viewport();
        for url in self.start_urls.clone() {
            let req = self.browser.new_tab(url);
            self.start(req);
        }
        self.browser.select(0);
    }

    /// The page event loop between inputs: runs the timers and response
    /// handlers of pages whose scripts are due, then sleeps until the next
    /// one is (FR-JS-9).
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = std::time::Instant::now();
        let active = self.browser.active;
        let mut actions = Vec::new();
        for (i, tab) in self.browser.tabs.iter_mut().enumerate() {
            if tab.loading {
                continue; // a preview has no scripts; the final page is coming
            }
            if let Some(page) = tab.page.as_mut()
                && page.script_wake().is_some_and(|t| t <= now)
            {
                let action = page.poll_scripts();
                if i == active {
                    actions.push(action);
                }
            }
        }
        let mut repaint = false;
        for action in actions {
            match action {
                PageAction::Repaint => repaint = true,
                PageAction::Ignored => {}
                other => {
                    self.page_action(other);
                }
            }
        }
        if repaint {
            self.refresh();
        }
        let next = self.browser.tabs.iter().filter(|t| !t.loading).filter_map(|t| t.page.as_ref()?.script_wake()).min();
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Wake => {} // about_to_wait polls the pages next
            UserEvent::Preview { req, page } => {
                if self.browser.preview(req.tab_id, req.nav_id, *page) {
                    self.update_viewport();
                }
                self.refresh();
            }
            UserEvent::Loaded { req, result } => {
                if std::env::var_os("CHROMINOS_MSG_LOG").is_some_and(|v| v != "0") {
                    eprintln!("[msg {}] tab {} finished loading {}", chrominos_engine::log_clock(), req.tab_id, req.url.as_str().chars().take(90).collect::<String>());
                }
                if self.browser.complete(req.tab_id, req.nav_id, *result, &req.url) {
                    self.update_viewport();
                    self.schedule_meta_refresh(req.tab_id, req.nav_id);
                }
                self.refresh();
            }
            UserEvent::Refresh { tab_id, nav_id, url } => {
                if let Some(req) = self.browser.follow_refresh(tab_id, nav_id, url) {
                    self.start(req);
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(PhysicalSize { .. }) | WindowEvent::ScaleFactorChanged { .. } => {
                self.update_viewport();
                self.refresh();
            }
            WindowEvent::RedrawRequested => self.redraw(),
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = position;
                self.hover();
                self.pointer_to_page();
            }
            WindowEvent::CursorLeft { .. } if !self.page_pressed => {
                if std::mem::take(&mut self.page_hovered)
                    && let Some(PageAction::Repaint) = self.active_page_mut().map(Page::pointer_leave)
                {
                    self.refresh();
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
                let (x, y) = ((self.cursor.x / k) as f32, (self.cursor.y / k) as f32 - BrowserUi::top_height());
                if y >= 0.0 {
                    self.browser.wheel(x, y, dx, dy);
                }
                self.refresh();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.key(&event, event_loop);
            }
            _ => {}
        }
    }
}
