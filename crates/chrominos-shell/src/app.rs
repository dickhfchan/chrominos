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
use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use chrominos_ui::{BrowserUi, UiAction};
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
        /// The rendered page or an error message.
        result: Result<Page, String>,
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
    start_url: Url,
    modifiers: ModifiersState,
    cursor: PhysicalPosition<f64>,
}

/// Runs the browser until the window closes.
///
/// # Errors
/// Fails if the event loop cannot be created.
pub fn run(start_url: Url) -> Result<(), Box<dyn std::error::Error>> {
    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    let mut app = App {
        proxy: event_loop.create_proxy(),
        state: None,
        browser: Browser::new(Viewport::new(1200, 800)),
        ui: BrowserUi::default(),
        start_url,
        modifiers: ModifiersState::empty(),
        cursor: PhysicalPosition::new(0.0, 0.0),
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
                let result = browser::execute(&req);
                let _ = proxy.send_event(UserEvent::Loaded { req, result });
            })
            .expect("failed to spawn loader thread");
        self.refresh();
    }

    fn refresh(&mut self) {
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

    fn click(&mut self, event_loop: &ActiveEventLoop) {
        let k = f64::from(self.scale());
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = ((self.cursor.x / k) as f32, (self.cursor.y / k) as f32);
        let (w, _) = self.css_size();
        if let Some(action) = self.ui.hit_test(w, x, y) {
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
            let tab = self.browser.active_tab();
            if let Some(url) = tab.page.as_ref().and_then(|p| p.link_at(x, y - top + tab.scroll_y)) {
                let req = self.browser.navigate(url);
                self.start(req);
                return;
            }
        }
        self.refresh();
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
        if let Some(s) = &self.state {
            s.window.set_cursor(match hovered {
                Some(UiAction::FocusOmnibox) => CursorIcon::Text,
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
        let req = self.browser.new_tab(self.start_url.clone());
        self.start(req);
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Loaded { req, result } => {
                if self.browser.complete(req.tab_id, req.nav_id, result, &req.url) {
                    self.update_viewport();
                }
                self.refresh();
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
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                self.click(event_loop);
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
