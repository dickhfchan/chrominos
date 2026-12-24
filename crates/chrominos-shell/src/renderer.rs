//! Page threads (ADR-0037): each tab's page lives on a thread of its own,
//! as a Chrome renderer's main thread does, so the browser's thread (the
//! window's event loop) never waits for a page's scripts, style, layout or
//! paint.
//!
//! The page thread runs the page's scripts when they are due (timers,
//! responses, mail) and the input and commands the browser sends it, in
//! order. After each it publishes a [`PageView`]: what the browser reads of
//! the page (its display list and embedded content to draw, title, URL,
//! size, where elements scroll), and tells the browser through a [`Sink`]
//! what changed ([`PageEvent`]). The browser draws from the last view
//! published, and scrolls the viewport outside the page's scroll regions
//! without asking it (Chrome's threaded scrolling).

use chrominos_engine::{EmbedSnapshot, Page, PageAction, ScrollRegion, VideoFrame};
use chrominos_gfx::DisplayList;
use chrominos_net::Url;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;

/// The frames of a page's videos: id, presentation time, frame.
pub type Frames = Vec<(usize, i64, Arc<VideoFrame>)>;

/// What a page thread tells the browser.
pub enum PageEvent {
    /// What the page asked for: [`PageAction::Repaint`] when the view
    /// published draws differently, or a navigation.
    Action(PageAction),
    /// Input the page did not take scrolls the viewport by this much (a
    /// wheel turn over a scroll container at its end, an arrow key with no
    /// field focused).
    ScrollViewport(f32),
    /// The page asked to be scrolled to this offset (a fragment,
    /// `scrollTo`).
    ScrollTo(f32),
    /// Windows the page opened, navigated or closed (any tab's).
    Popups(Vec<chrominos_engine::popup::PopupRequest>),
    /// What is under the pointer, for its cursor.
    Cursor {
        /// A link.
        link: bool,
        /// A text field.
        field: bool,
    },
    /// New frames of the videos shown through layers: only the layers
    /// change.
    VideoFrames(Frames),
}

/// Where a page thread's events go: the host's id and the event.
pub type Sink = Arc<dyn Fn(u64, PageEvent) + Send + Sync>;

/// A sink that drops everything (headless use and tests).
#[must_use]
pub fn no_sink() -> Sink {
    Arc::new(|_, _| {})
}

/// What the browser reads of a page: published by its thread after each
/// change.
#[derive(Clone, Default)]
pub struct PageView {
    /// The document's URL.
    pub url: Option<Url>,
    /// The document that asked for the page's last navigation, when not
    /// the page's own (a frame's form targeting `_top`).
    pub navigation_initiator: Option<Url>,
    /// Whether the user used the page within the last 5 s: a navigation it
    /// asks for now is theirs.
    pub user_active: bool,
    /// Its title.
    pub title: String,
    /// The document's height and whether the viewport scrolls it.
    pub document_height: f32,
    pub viewport_scrolls: bool,
    /// What it draws, and what its embeds draw.
    pub list: Arc<DisplayList>,
    pub embeds: Arc<EmbedSnapshot>,
    /// The frames its videos show now.
    pub videos: Frames,
    /// Its icon, and its `<meta http-equiv=refresh>`.
    pub favicon_url: Option<Url>,
    pub meta_refresh: Option<(f32, Url)>,
    /// Where a wheel turn may scroll an element.
    pub scroll_regions: Vec<ScrollRegion>,
    /// Find in page, while open: the active match and the count.
    pub find: Option<chrominos_engine::FindResult>,
}

impl PageView {
    fn of(page: &Page) -> Self {
        Self {
            url: page.url().cloned(),
            navigation_initiator: page.navigation_initiator().cloned(),
            user_active: page.user_active(),
            title: page.title(),
            document_height: page.document_height(),
            viewport_scrolls: page.viewport_scrolls(),
            list: page.shared_display_list(),
            embeds: Arc::new(page.painter().snapshot()),
            videos: page_videos(page),
            favicon_url: page.favicon_url(),
            meta_refresh: page.meta_refresh(),
            scroll_regions: page.scroll_regions(),
            find: page.find_result(),
        }
    }

    /// Whether a wheel turn at document point `(x, y)` may scroll an
    /// element: the page decides. Elsewhere it scrolls the viewport.
    #[must_use]
    pub fn may_scroll_element(&self, x: f32, y: f32, scroll_y: f32) -> bool {
        self.scroll_regions.iter().any(|r| r.contains(x, y, scroll_y))
    }
}

/// The frames `page`'s videos show now.
fn page_videos(page: &Page) -> Frames {
    page.display_list()
        .items
        .iter()
        .filter_map(|i| match i {
            chrominos_gfx::DisplayItem::Embed { id, .. } => page.video_frame(*id).map(|(t, f)| (*id, t, f)),
            _ => None,
        })
        .collect()
}

/// Work for a page thread: what it returns is what the page asked for.
type Job = Box<dyn FnOnce(&mut Page, &Ctx) -> PageAction + Send>;

enum Msg {
    Job(Job),
    /// Scripts may have mail: look at what is due.
    Wake,
    /// Hand the page back and stop.
    Give(mpsc::Sender<Page>),
}

/// What a job can tell the browser through.
pub struct Ctx {
    id: u64,
    sink: Sink,
}

impl Ctx {
    /// Tells the browser `event`.
    pub fn post(&self, event: PageEvent) {
        (self.sink)(self.id, event);
    }
}

/// Every page thread, to wake when scripts' mail arrives.
static HOSTS: Mutex<Vec<(u64, mpsc::Sender<Msg>)>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Runs `job` on the thread of the page with host id `host`, as
/// [`PageHost::send`] does; false when there is no such page (DevTools,
/// ADR-0041, reaches pages from threads of its own).
pub fn run_on(host: u64, job: impl FnOnce(&mut Page, &Ctx) -> PageAction + Send + 'static) -> bool {
    let hosts = HOSTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    hosts.iter().find(|(id, _)| *id == host).is_some_and(|(_, tx)| tx.send(Msg::Job(Box::new(job))).is_ok())
}

/// Wakes every page thread: mail arrived for some page's or frame's
/// scripts (the engine's script waker).
pub fn wake_all() {
    for (_, tx) in HOSTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter() {
        let _ = tx.send(Msg::Wake);
    }
}

/// A page on a thread of its own: the browser's handle on it.
pub struct PageHost {
    id: u64,
    tx: mpsc::Sender<Msg>,
    view: Arc<Mutex<Arc<PageView>>>,
}

impl PageHost {
    /// The name of the page's thread (`page-N`), as the Task manager
    /// finds it.
    #[must_use]
    pub fn thread_name(&self) -> String {
        format!("page-{}", self.id)
    }

    /// Moves `page` to a thread of its own; its events go to `sink`.
    #[must_use]
    pub fn new(page: Page, sink: Sink) -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let view = Arc::new(Mutex::new(Arc::new(PageView::of(&page))));
        let (tx, rx) = mpsc::channel();
        let shared = Arc::clone(&view);
        let ctx = Ctx { id, sink };
        let spawned = std::thread::Builder::new().name(format!("page-{id}")).spawn(move || run(page, &rx, &ctx, &shared));
        if let Err(e) = spawned {
            eprintln!("page thread: {e}");
        }
        HOSTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((id, tx.clone()));
        Self { id, tx, view }
    }

    /// Tells this host's events from others'.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The view last published.
    #[must_use]
    pub fn view(&self) -> Arc<PageView> {
        Arc::clone(&self.view.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    /// Runs `job` on the page's thread, after what was sent before; what
    /// it returns is what the page asked for.
    pub fn send(&self, job: impl FnOnce(&mut Page, &Ctx) -> PageAction + Send + 'static) {
        let _ = self.tx.send(Msg::Job(Box::new(job)));
    }

    /// Runs `f` on the page's thread and waits for its result. The browser
    /// waits for the page: only for what is rare and needs an answer at
    /// once (a fragment navigation, saving the page).
    pub fn call<R: Send + 'static>(&self, f: impl FnOnce(&mut Page) -> R + Send + 'static) -> Option<R> {
        let (tx, rx) = mpsc::channel();
        self.send(move |p, _| {
            let _ = tx.send(f(p));
            PageAction::Ignored
        });
        rx.recv().ok()
    }

    /// A handle that runs jobs on the page's thread from other threads
    /// (the print preview's page asks the document it prints, ADR-0049).
    #[must_use]
    pub fn handle(&self) -> PageHandle {
        PageHandle { tx: self.tx.clone() }
    }

    /// Waits until the page has done what was sent before.
    #[cfg(test)]
    pub fn sync(&self) {
        let _ = self.call(|_| ());
    }

    /// Stops the thread and takes the page back.
    #[must_use]
    pub fn into_page(self) -> Option<Page> {
        let (tx, rx) = mpsc::channel();
        let _ = self.tx.send(Msg::Give(tx));
        drop(self);
        rx.recv().ok()
    }
}

/// [`PageHost::handle`]: jobs for a page's thread, from any thread. The
/// page lives while its host does; after that, calls return `None`.
#[derive(Clone)]
pub struct PageHandle {
    tx: mpsc::Sender<Msg>,
}

impl PageHandle {
    /// Runs `f` on the page's thread and waits for its result.
    pub fn call<R: Send + 'static>(&self, f: impl FnOnce(&mut Page) -> R + Send + 'static) -> Option<R> {
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(Msg::Job(Box::new(move |p, _| {
                let _ = tx.send(f(p));
                PageAction::Ignored
            })))
            .ok()?;
        rx.recv().ok()
    }
}

impl Drop for PageHost {
    fn drop(&mut self) {
        // The thread ends, dropping the page there, once no sender is left.
        HOSTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).retain(|(id, _)| *id != self.id);
    }
}

/// The page thread: input and commands as they come, scripts when due.
fn run(mut page: Page, rx: &mpsc::Receiver<Msg>, ctx: &Ctx, view: &Mutex<Arc<PageView>>) {
    let mut shown = page.shared_display_list();
    loop {
        let msg = match page.script_wake() {
            Some(t) => match rx.recv_timeout(t.saturating_duration_since(Instant::now())) {
                Ok(m) => Some(m),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            },
            None => match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => return,
            },
        };
        let mut actions = Vec::new();
        // The wait ran out: what was due when it began is due now (a busy
        // video player's wake is always a frame from now, so asking again
        // would put it off for ever).
        let timed_out = msg.is_none();
        let ran = match msg {
            Some(Msg::Job(job)) => {
                actions.push(job(&mut page, ctx));
                true
            }
            Some(Msg::Give(tx)) => {
                let _ = tx.send(page);
                return;
            }
            Some(Msg::Wake) | None => false,
        };
        if timed_out || page.script_wake().is_some_and(|t| t <= Instant::now()) {
            actions.push(page.poll_scripts());
        }
        let mut repaint = false;
        for a in actions {
            match a {
                PageAction::Repaint => repaint = true,
                PageAction::Ignored => {}
                other => {
                    if matches!(other, PageAction::Navigate(_) | PageAction::Post { .. }) {
                        // The view says which document asked (the referrer)
                        // before the browser starts the navigation.
                        *view.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(PageView::of(&page));
                    }
                    ctx.post(PageEvent::Action(other));
                }
            }
        }
        let scroll_to = page.take_scroll_request();
        let popups = page.take_popup_requests();
        if !popups.is_empty() {
            ctx.post(PageEvent::Popups(popups));
        }
        let list = page.shared_display_list();
        let changed = !Arc::ptr_eq(&list, &shown);
        if ran || repaint || changed || scroll_to.is_some() {
            *view.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(PageView::of(&page));
        }
        // After the view: the window clamps the position to the document
        // height it reads there, and a page that has just grown (a closed
        // overlay's page restored) was sent back to the top by the old one.
        if let Some(y) = scroll_to {
            ctx.post(PageEvent::ScrollTo(y));
        }
        if repaint || changed {
            shown = list;
            ctx.post(PageEvent::Action(PageAction::Repaint));
        }
        if page.take_video_frames() {
            let frames = page_videos(&page);
            {
                let mut v = view.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                let mut next = PageView::clone(&v);
                next.videos.clone_from(&frames);
                *v = Arc::new(next);
            }
            ctx.post(PageEvent::VideoFrames(frames));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrominos_engine::Viewport;

    type Events = Arc<Mutex<Vec<(u64, PageEvent)>>>;

    fn collect() -> (Sink, Events) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let e = Arc::clone(&events);
        (Arc::new(move |id, ev| e.lock().unwrap().push((id, ev))), events)
    }

    /// The page's scripts run on its thread: after a click, the handler's
    /// change is picked up, published and the browser told to repaint,
    /// with nothing more from the browser.
    #[test]
    fn scripts_run_and_publish_on_the_page_thread() {
        let html = "<!doctype html><title>before</title><body style='margin:0;height:100px'><script>addEventListener('click', () => { document.title = 'after'; document.body.style.background = 'red'; });</script>";
        let page = Page::from_html(html, None, Viewport::new(200, 100));
        let (sink, events) = collect();
        let host = PageHost::new(page, sink);
        let before = host.view().list.clone();
        host.send(|p, _| p.pointer_down(10.0, 10.0));
        host.send(|p, _| p.pointer_up(10.0, 10.0));
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while host.view().title != "after" && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(host.view().title, "after");
        assert!(!Arc::ptr_eq(&before, &host.view().list), "a new display list");
        assert!(events.lock().unwrap().iter().any(|(id, e)| *id == host.id() && matches!(e, PageEvent::Action(PageAction::Repaint))));
    }

    /// A page with no scripts still has its video's frames picked up:
    /// the page thread polls when the wake it slept until has come.
    #[test]
    fn a_video_plays_on_a_page_without_scripts() {
        let clip = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/pages/assets/frames-320x240-high.mp4")
            .canonicalize()
            .unwrap();
        let url = Url::from_file_path(&clip).unwrap();
        let html = format!("<!doctype html><body style='margin:0'><video src='{url}' muted autoplay></video>");
        let page = Page::from_html(&html, Some(url), Viewport::new(400, 300));
        let host = PageHost::new(page, no_sink());
        let time = || host.view().videos.first().map_or(0, |v| v.1);
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while time() < 500_000 && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(time() >= 500_000, "the published frame advances: at {} µs", time());
    }

    /// Input sent to the page is handled in order, and what it asks for
    /// reaches the browser.
    #[test]
    fn input_reaches_the_page_and_its_actions_the_browser() {
        let html = "<!doctype html><body style='margin:0'><a href='https://example.test/next' style='display:block;height:50px'>go</a>";
        let page = Page::from_html(html, Some(Url::parse("https://example.test/").unwrap()), Viewport::new(200, 100));
        let (sink, events) = collect();
        let host = PageHost::new(page, sink);
        host.send(|p, _| p.pointer_down(10.0, 10.0));
        host.send(|p, _| p.pointer_up(10.0, 10.0));
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let navigated = || {
            events
                .lock()
                .unwrap()
                .iter()
                .any(|(_, e)| matches!(e, PageEvent::Action(PageAction::Navigate(u)) if u.as_str() == "https://example.test/next"))
        };
        while !navigated() && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(navigated());
        assert_eq!(host.into_page().and_then(|p| p.url().cloned()).map(|u| u.to_string()).as_deref(), Some("https://example.test/"));
    }
}
