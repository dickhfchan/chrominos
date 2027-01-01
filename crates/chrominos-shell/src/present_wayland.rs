//! Putting frames on screen on Wayland (ADR-0081).
//!
//! softbuffer shows the page in an opaque buffer, so a video had to be
//! drawn into it: scaled and copied on the CPU, and the page under it
//! painted again, for every frame. Here the page's buffer has alpha and a
//! playing video is a subsurface of its own behind the page, as on macOS
//! (ADR-0034): a new frame changes only that surface, and the compositor
//! scales it on the GPU.
#![allow(unsafe_code)]

use chrominos_engine::VideoFrame;
use memmap2::MmapMut;
use std::collections::HashMap;
use std::fs::File;
use std::os::fd::AsFd;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_region, wl_registry, wl_shm, wl_shm_pool, wl_subcompositor, wl_subsurface, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};

/// A rectangle of device pixels: `[x0, y0, x1, y1)`.
pub type Rect = [u32; 4];

/// Page buffers kept to alternate between: the compositor reads the one on
/// screen, and may still hold the one before it.
const PAGE_POOL: usize = 3;

/// Buffers per video. With all of them held a frame is skipped: the
/// compositor shows fewer frames than the video has.
const VIDEO_POOL: usize = 4;

/// Rows copied on one thread; larger copies are split.
const ROWS_PER_THREAD: usize = 256;

/// A video shown through a surface of its own (ADR-0034): where the page
/// left a hole for it, and the frame to show. Device pixels.
pub struct Video {
    /// The video element's node index.
    pub id: usize,
    /// The frame's rectangle.
    pub frame: [f32; 4],
    /// The clip's bounds there.
    pub clip: [f32; 4],
    /// The frame's presentation time: the surface changes when it does.
    pub time: i64,
    /// The picture.
    pub picture: Arc<VideoFrame>,
}

/// What the server told us.
#[derive(Default)]
struct State {
    /// Takes RGBA rows as they are (`xbgr8888`).
    rgbx: bool,
}

/// A buffer of 32-bit pixels shared with the compositor.
struct Shm {
    map: MmapMut,
    buffer: wl_buffer::WlBuffer,
    /// Whether the compositor still reads it.
    busy: Arc<AtomicBool>,
}

impl Shm {
    fn new(shm: &wl_shm::WlShm, qh: &QueueHandle<State>, width: u32, height: u32, format: wl_shm::Format) -> Option<Self> {
        let bytes = u64::from(width) * u64::from(height) * 4;
        let (w, h, size) = (i32::try_from(width).ok()?, i32::try_from(height).ok()?, i32::try_from(bytes).ok()?);
        if size == 0 {
            return None;
        }
        let fd = rustix::fs::memfd_create("chrominos", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
        let file = File::from(fd);
        file.set_len(bytes).ok()?;
        // SAFETY: the file is anonymous and never resized; besides this
        // process only the compositor maps it, and it only reads.
        let map = unsafe { MmapMut::map_mut(&file) }.ok()?;
        let pool = shm.create_pool(file.as_fd(), size, qh, ());
        let busy = Arc::new(AtomicBool::new(false));
        let buffer = pool.create_buffer(0, w, h, w * 4, format, qh, Arc::clone(&busy));
        pool.destroy(); // the buffer keeps the memory
        Some(Self { map, buffer, busy })
    }

    fn free(&self) -> bool {
        !self.busy.load(Ordering::Relaxed)
    }

    /// Shows it on `surface` at that surface's next commit.
    fn attach(&self, surface: &wl_surface::WlSurface) {
        self.busy.store(true, Ordering::Relaxed);
        surface.attach(Some(&self.buffer), 0, 0);
    }
}

impl Drop for Shm {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

struct Page {
    shm: Shm,
    /// What changed since it was last written: `None` for all of it.
    stale: Option<Vec<Rect>>,
}

/// A video's place: the subsurface's rectangle in surface coordinates,
/// `[x, y, width, height]`, and the part of the picture shown in it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    dest: [i32; 4],
    source: [f64; 4],
}

/// Where `frame` shows within `clip` and the `window` (device pixels), for
/// a picture of `size` at device scale `k`. Subsurfaces sit at whole
/// surface coordinates, which with a fractional scale are not whole
/// pixels: the rectangle is rounded outwards, under the page's edge of the
/// hole, and the picture moved by as much, so it does not shift.
fn place(frame: [f32; 4], clip: [f32; 4], window: (u32, u32), size: (u32, u32), k: f64) -> Option<Place> {
    let [fx, fy, fw, fh] = frame.map(f64::from);
    let [cx, cy, cw, ch] = clip.map(f64::from);
    if fw <= 0.0 || fh <= 0.0 || size.0 == 0 || size.1 == 0 || k <= 0.0 {
        return None;
    }
    let axis = |f: f64, fl: f64, c: f64, cl: f64, window: u32, picture: u32| {
        let (a, b) = (f.max(c).max(0.0), (f + fl).min(c + cl).min(f64::from(window)));
        if b <= a {
            return None;
        }
        // Never outside the window's surface, whose size is rounded.
        let (d0, d1) = ((a / k).floor(), (b / k).ceil().min((f64::from(window) / k).round()));
        if d1 <= d0 {
            return None;
        }
        // In 1/256ths, as the protocol sends it, and inside the picture:
        // a source that is not is a protocol error.
        let p = f64::from(picture);
        let at = |d: f64| ((d * k - f) / fl * p).clamp(0.0, p);
        let s0 = ((at(d0) * 256.0).floor() / 256.0).min(p - 1.0);
        let len = (((at(d1) - s0) * 256.0).floor() / 256.0).max(1.0).min(p - s0);
        #[allow(clippy::cast_possible_truncation)]
        Some((d0 as i32, (d1 - d0) as i32, s0, len))
    };
    let (x, w, sx, sw) = axis(fx, fw, cx, cw, window.0, size.0)?;
    let (y, h, sy, sh) = axis(fy, fh, cy, ch, window.1, size.1)?;
    Some(Place { dest: [x, y, w, h], source: [sx, sy, sw, sh] })
}

/// The surface of one video.
struct VideoLayer {
    surface: wl_surface::WlSurface,
    sub: wl_subsurface::WlSubsurface,
    viewport: wp_viewport::WpViewport,
    buffers: Vec<Shm>,
    size: (u32, u32),
    time: Option<i64>,
    place: Option<Place>,
    /// Moved: what it shows waits for the page's next frame, so the hole
    /// and the video move together.
    sync: bool,
}

impl Drop for VideoLayer {
    fn drop(&mut self) {
        self.viewport.destroy();
        self.sub.destroy();
        self.surface.destroy();
    }
}

/// The globals frames are made with.
struct Globals {
    shm: wl_shm::WlShm,
    compositor: wl_compositor::WlCompositor,
    subcompositor: wl_subcompositor::WlSubcompositor,
    viewporter: wp_viewporter::WpViewporter,
}

/// A window's surface and what is shown in it.
pub struct Presenter {
    videos: HashMap<usize, VideoLayer>,
    /// Videos gone from the page, shown until its frame without them is.
    retired: Vec<VideoLayer>,
    pages: Vec<Page>,
    size: (u32, u32),
    /// The page buffer on screen.
    shown: Option<usize>,
    root: wl_surface::WlSurface,
    globals: Globals,
    state: State,
    queue: EventQueue<State>,
    qh: QueueHandle<State>,
    conn: Connection,
    // Owns the surface and the connection: dropped last.
    window: Rc<winit::window::Window>,
}

impl Presenter {
    /// A presenter for `window`, or `None` where it is not a Wayland
    /// window or the server lacks what this needs (the caller then
    /// presents with softbuffer). `CHROMINOS_VIDEO_LAYERS=0` turns it off.
    pub fn new(window: &Rc<winit::window::Window>) -> Option<Self> {
        if std::env::var("CHROMINOS_VIDEO_LAYERS").is_ok_and(|v| v == "0") {
            return None;
        }
        let RawDisplayHandle::Wayland(display) = window.display_handle().ok()?.as_raw() else { return None };
        let RawWindowHandle::Wayland(handle) = window.window_handle().ok()?.as_raw() else { return None };
        // SAFETY: the `wl_display` of a live winit window, which `window`
        // keeps alive for longer than this connection.
        let conn = Connection::from_backend(unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) });
        // SAFETY: the window's own `wl_surface`, alive as long as it is.
        let id = unsafe { ObjectId::from_ptr(wl_surface::WlSurface::interface(), handle.surface.as_ptr().cast()) }.ok()?;
        let root = wl_surface::WlSurface::from_id(&conn, id).ok()?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn).ok()?;
        let qh = queue.handle();
        let globals = Globals {
            shm: globals.bind(&qh, 1..=1, ()).ok()?,
            // `damage_buffer` is from version 4.
            compositor: globals.bind(&qh, 4..=4, ()).ok()?,
            subcompositor: globals.bind(&qh, 1..=1, ()).ok()?,
            viewporter: globals.bind(&qh, 1..=1, ()).ok()?,
        };
        let mut state = State::default();
        queue.roundtrip(&mut state).ok()?; // the pixel formats
        Some(Self {
            videos: HashMap::new(),
            retired: Vec::new(),
            pages: Vec::new(),
            size: (0, 0),
            shown: None,
            root,
            globals,
            state,
            queue,
            qh,
            conn,
            window: Rc::clone(window),
        })
    }

    /// Shows a frame: `pixels` is `width`×`height` premultiplied RGBA
    /// (opaque but where videos show through), and `damage` what differs
    /// from the frame before it (`None`: all). The videos set before it
    /// move with it. Returns whether it was shown.
    pub fn present(&mut self, pixels: &[u8], width: u32, height: u32, damage: Option<&[Rect]>) -> bool {
        if pixels.len() < width as usize * height as usize * 4 || self.queue.dispatch_pending(&mut self.state).is_err() {
            return false;
        }
        let Some(at) = self.slot(width, height, damage) else { return false };
        let page = &mut self.pages[at];
        let whole = [[0, 0, width, height]];
        for r in page.stale.as_deref().unwrap_or(&whole) {
            copy(&mut page.shm.map, pixels, width as usize, height as usize, *r, true);
        }
        page.stale = Some(Vec::new());
        page.shm.attach(&self.root);
        for r in damage.unwrap_or(&whole) {
            let [x0, y0, x1, y1] = r.map(|v| i32::try_from(v).unwrap_or(i32::MAX));
            self.root.damage_buffer(x0, y0, x1 - x0, y1 - y0);
        }
        self.shown = Some(at);
        // Opaque but for the videos: the compositor need not draw what is
        // behind the window.
        let k = self.window.scale_factor();
        #[allow(clippy::cast_possible_truncation)]
        let logical = |v: u32| (f64::from(v) / k).floor() as i32;
        let region = self.globals.compositor.create_region(&self.qh, ());
        region.add(0, 0, logical(width), logical(height));
        for p in self.videos.values().filter_map(|v| v.place) {
            let [x, y, w, h] = p.dest;
            region.subtract(x, y, w, h);
        }
        self.root.set_opaque_region(Some(&region));
        region.destroy();
        self.root.commit();
        for v in self.videos.values_mut().filter(|v| v.sync) {
            v.sub.set_desync();
            v.sync = false;
        }
        self.retired.clear();
        self.conn.flush().is_ok()
    }

    /// A page buffer to write a frame into, with `damage` (`None`: all)
    /// recorded against the others.
    fn slot(&mut self, width: u32, height: u32, damage: Option<&[Rect]>) -> Option<usize> {
        if self.size != (width, height) {
            self.pages.clear();
            self.shown = None;
            self.size = (width, height);
        }
        // Every buffer is now this much further behind.
        for p in &mut self.pages {
            match (&mut p.stale, damage) {
                (Some(list), Some(new)) if list.len() + new.len() <= 32 => list.extend_from_slice(new),
                (stale, _) => *stale = None,
            }
        }
        let free = |s: &Self| (0..s.pages.len()).find(|&i| Some(i) != s.shown && s.pages[i].shm.free());
        if let Some(i) = free(self) {
            return Some(i);
        }
        if self.pages.len() < PAGE_POOL {
            let shm = Shm::new(&self.globals.shm, &self.qh, width, height, wl_shm::Format::Argb8888)?;
            self.pages.push(Page { shm, stale: None });
            return Some(self.pages.len() - 1);
        }
        // All held: ask once, then write the older one anyway rather than
        // drop the frame.
        self.queue.roundtrip(&mut self.state).ok()?;
        free(self).or_else(|| (0..self.pages.len()).find(|&i| Some(i) != self.shown))
    }

    /// Shows `videos` behind the page, which has left holes for them, and
    /// removes those no longer there. One that stayed where it was changes
    /// at once; one that is new or moved does with the next
    /// [`Presenter::present`].
    pub fn set_videos(&mut self, videos: &[Video]) {
        if self.queue.dispatch_pending(&mut self.state).is_err() {
            return;
        }
        static LOG: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("CHROMINOS_VIDEO_LOG").is_some());
        let k = self.window.scale_factor();
        let window = self.window.inner_size();
        let gone: Vec<usize> = self.videos.keys().copied().filter(|id| !videos.iter().any(|v| v.id == *id)).collect();
        self.retired.extend(gone.iter().filter_map(|id| self.videos.remove(id)));
        for v in videos {
            let size = v.picture.size();
            // Out of view: its surface goes, and comes back with the page.
            let Some(at) = place(v.frame, v.clip, (window.width, window.height), size, k) else {
                self.retired.extend(self.videos.remove(&v.id));
                continue;
            };
            let (g, qh) = (&self.globals, &self.qh);
            let layer = self.videos.entry(v.id).or_insert_with(|| {
                let surface = g.compositor.create_surface(qh, ());
                let sub = g.subcompositor.get_subsurface(&surface, &self.root, qh, ());
                sub.place_below(&self.root);
                // The page takes the input.
                let none = g.compositor.create_region(qh, ());
                surface.set_input_region(Some(&none));
                none.destroy();
                let viewport = g.viewporter.get_viewport(&surface, qh, ());
                // A subsurface starts out in step with its parent.
                VideoLayer { surface, sub, viewport, buffers: Vec::new(), size, time: None, place: None, sync: true }
            });
            let moved = layer.place != Some(at);
            if !moved && layer.time == Some(v.time) {
                continue;
            }
            if layer.size != size {
                layer.buffers.clear();
                layer.size = size;
            }
            if layer.time != Some(v.time)
                && let Some(picture) = v.picture.bitmap()
            {
                let free = layer.buffers.iter().position(Shm::free).or_else(|| {
                    if layer.buffers.len() >= VIDEO_POOL {
                        return None;
                    }
                    let format = if self.state.rgbx { wl_shm::Format::Xbgr8888 } else { wl_shm::Format::Xrgb8888 };
                    layer.buffers.push(Shm::new(&g.shm, qh, size.0, size.1, format)?);
                    Some(layer.buffers.len() - 1)
                });
                if let Some(i) = free {
                    let (w, h) = (size.0 as usize, size.1 as usize);
                    copy(&mut layer.buffers[i].map, picture.premultiplied(), w, h, [0, 0, size.0, size.1], !self.state.rgbx);
                    layer.buffers[i].attach(&layer.surface);
                    layer.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
                    layer.time = Some(v.time);
                }
                if *LOG {
                    let what = if free.is_some() { "" } else { " skipped: buffers all held" };
                    eprintln!("[video] id={} size={size:?} t={} at={at:?}{what}", v.id, v.time);
                }
            }
            if moved {
                if !layer.sync {
                    layer.sub.set_sync();
                    layer.sync = true;
                }
                layer.sub.set_position(at.dest[0], at.dest[1]);
                let [x, y, w, h] = at.source;
                layer.viewport.set_source(x, y, w, h);
                layer.viewport.set_destination(at.dest[2], at.dest[3]);
                layer.place = Some(at);
            }
            layer.surface.commit();
        }
        let _ = self.conn.flush();
    }
}

/// Copies `rect` of the RGBA `pixels` to the same place in `out`, both
/// `width`×`height`; with `swap`, as BGRA.
fn copy(out: &mut [u8], pixels: &[u8], width: usize, height: usize, rect: Rect, swap: bool) {
    let [x0, y0, x1, y1] = rect.map(|v| v as usize);
    let (x1, y1) = (x1.min(width), y1.min(height));
    let stride = width * 4;
    if x0 >= x1 || y0 >= y1 || out.len() < stride * height || pixels.len() < stride * height {
        return;
    }
    let rows = &mut out[y0 * stride..y1 * stride];
    let band = |first: usize, rows: &mut [u8]| {
        for (i, row) in rows.chunks_mut(stride).enumerate() {
            let y = first + i;
            let src = &pixels[y * stride + x0 * 4..y * stride + x1 * 4];
            let row = &mut row[x0 * 4..x1 * 4];
            if swap {
                for (d, s) in row.as_chunks_mut::<4>().0.iter_mut().zip(src.as_chunks::<4>().0) {
                    *d = [s[2], s[1], s[0], s[3]];
                }
            } else {
                row.copy_from_slice(src);
            }
        }
    };
    if (y1 - y0) * (x1 - x0) < 400_000 {
        band(y0, rows);
    } else {
        std::thread::scope(|scope| {
            for (i, part) in rows.chunks_mut(stride * ROWS_PER_THREAD).enumerate() {
                scope.spawn(move || band(y0 + i * ROWS_PER_THREAD, part));
            }
        });
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(state: &mut Self, _: &wl_shm::WlShm, event: wl_shm::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_shm::Event::Format { format } = event {
            state.rgbx |= format == wayland_client::WEnum::Value(wl_shm::Format::Xbgr8888);
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, Arc<AtomicBool>> for State {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        busy: &Arc<AtomicBool>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_buffer::Event::Release) {
            busy.store(false, Ordering::Relaxed);
        }
    }
}

delegate_noop!(State: wl_compositor::WlCompositor);
delegate_noop!(State: wl_subcompositor::WlSubcompositor);
delegate_noop!(State: wl_subsurface::WlSubsurface);
delegate_noop!(State: wl_region::WlRegion);
delegate_noop!(State: wl_shm_pool::WlShmPool);
delegate_noop!(State: wp_viewporter::WpViewporter);
delegate_noop!(State: wp_viewport::WpViewport);
// Which outputs a video is on: winit follows the window's scale.
delegate_noop!(State: ignore wl_surface::WlSurface);

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: (u32, u32) = (1800, 1290);

    #[test]
    fn a_video_on_whole_coordinates_shows_all_of_its_picture() {
        let f = [30.0, 90.0, 1200.0, 675.0];
        let p = place(f, f, WINDOW, (1280, 720), 1.5).unwrap();
        assert_eq!(p, Place { dest: [20, 60, 800, 450], source: [0.0, 0.0, 1280.0, 720.0] });
    }

    /// At scale 1.5 a pixel can lie between surface coordinates: the
    /// surface covers the hole, and the source stays inside the picture.
    #[test]
    fn a_fractional_place_covers_the_hole_and_stays_in_the_picture() {
        for x in 0..40_u8 {
            for w in [1.0, 2.0, 333.0, 821.0] {
                let f = [f32::from(x), 7.0, w, 463.0];
                let p = place(f, f, WINDOW, (1920, 1080), 1.5).unwrap();
                let (d, s) = (p.dest.map(f64::from), p.source);
                assert!(d[0] * 1.5 <= f64::from(f[0]) && (d[0] + d[2]) * 1.5 >= f64::from(f[0] + w), "{f:?} {p:?}");
                assert!(s[0] >= 0.0 && s[2] > 0.0 && s[0] + s[2] <= 1920.0 && s[1] + s[3] <= 1080.0, "{f:?} {p:?}");
            }
        }
    }

    /// Scrolled half out of a clip, or out of the window: the part in view
    /// shows the same part of the picture, and none of it none.
    #[test]
    fn a_clipped_video_shows_the_part_in_view() {
        let p = place([0.0, -100.0, 400.0, 200.0], [0.0, 0.0, 200.0, 2000.0], WINDOW, (800, 400), 1.0).unwrap();
        assert_eq!(p, Place { dest: [0, 0, 200, 100], source: [0.0, 200.0, 400.0, 200.0] });
        let low = place([0.0, 1200.0, 400.0, 200.0], [0.0, 0.0, 1800.0, 2000.0], WINDOW, (800, 400), 1.0).unwrap();
        assert_eq!(low, Place { dest: [0, 1200, 400, 90], source: [0.0, 0.0, 800.0, 180.0] });
        assert_eq!(place([0.0, -300.0, 400.0, 200.0], [0.0, 0.0, 1800.0, 2000.0], WINDOW, (800, 400), 1.0), None);
    }

    #[test]
    fn a_copy_touches_only_its_rectangle() {
        let src: Vec<u8> = (0..36).collect(); // 3×3
        let mut out = vec![0; 36];
        copy(&mut out, &src, 3, 3, [1, 1, 2, 9], true);
        let mut want = vec![0; 36];
        want[16..20].copy_from_slice(&[18, 17, 16, 19]);
        want[28..32].copy_from_slice(&[30, 29, 28, 31]);
        assert_eq!(out, want);
    }
}
