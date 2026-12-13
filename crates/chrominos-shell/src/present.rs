//! Putting frames on screen on macOS through IOSurface (ADR-0032).
//!
//! softbuffer's Core Graphics path makes a `CGImage` of the whole window
//! for every frame, which Core Animation then copies again: about 16 MB
//! twice per frame for a 2400×1700 window, whatever changed. Here the
//! window's layer shows an `IOSurface`, memory the window server reads
//! directly, and a frame copies into it only the rectangles that differ
//! from what that surface last held.
#![allow(unsafe_code)]

use chrominos_engine::VideoFrame;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject};
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CGPoint, CGRect, CGSize};
use objc2_io_surface::{
    IOSurfaceLockOptions, IOSurfaceRef, kIOSurfaceBytesPerElement, kIOSurfaceHeight, kIOSurfacePixelFormat, kIOSurfaceWidth,
};
use objc2_quartz_core::{CALayer, CATransaction, kCAFilterTrilinear, kCAGravityResize, kCAGravityTopLeft};
use std::sync::Arc;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// A rectangle of device pixels: `[x0, y0, x1, y1)`.
pub type Rect = [u32; 4];

/// Surfaces kept to alternate between: the one on screen cannot be
/// written, and the window server may still hold the one before it.
const POOL: usize = 3;

/// Rows copied on one thread; larger copies are split.
const ROWS_PER_THREAD: usize = 256;

struct Surface {
    io: CFRetained<IOSurfaceRef>,
    /// What changed since this surface was last written: `None` for all
    /// of it.
    stale: Option<Vec<Rect>>,
    /// The GPU's render target over it, once made (ADR-0036).
    gpu: Option<chrominos_gpu::SurfaceTarget>,
}

/// A video shown through a layer of its own (ADR-0034): where the page
/// left a hole for it, and the frame to show. Device pixels.
pub struct Video {
    /// The video element's node index.
    pub id: usize,
    /// The frame's rectangle.
    pub frame: [f32; 4],
    /// The clip's bounds there.
    pub clip: [f32; 4],
    /// The frame's presentation time: the layer changes when it does.
    pub time: i64,
    pub picture: Arc<VideoFrame>,
}

/// The layers of one video: a clip with the frame inside it.
struct VideoLayer {
    clip: Retained<CALayer>,
    content: Retained<CALayer>,
    time: Option<i64>,
    /// The frames shown last: the decoder reuses a frame's memory once
    /// nothing holds it, and the window server may still be reading the
    /// one before.
    held: std::collections::VecDeque<Arc<VideoFrame>>,
}

/// A window's layer and the surfaces shown in it.
pub struct Presenter {
    root: Retained<CALayer>,
    layer: Retained<CALayer>,
    /// Holds the video layers, behind `layer` (the page).
    videos: Retained<CALayer>,
    video_layers: std::collections::HashMap<usize, VideoLayer>,
    surfaces: Vec<Surface>,
    size: (u32, u32),
    /// The surface on screen.
    shown: Option<usize>,
}

impl Presenter {
    /// A presenter for `window`, or `None` where there is no AppKit view
    /// (the caller then presents with softbuffer).
    pub fn new(window: &winit::window::Window) -> Option<Self> {
        let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else { return None };
        // SAFETY: the handle of a live winit window holds a valid `NSView`,
        // and this runs on the main thread, where winit makes windows.
        let view: &NSObject = unsafe { handle.ns_view.cast().as_ref() };
        // SAFETY: `-[NSView setWantsLayer:]` takes a BOOL and returns nothing.
        let _: () = unsafe { msg_send![view, setWantsLayer: Bool::YES] };
        // SAFETY: `-[NSView layer]` returns a `CALayer` or nil.
        let root: Option<Retained<CALayer>> = unsafe { msg_send![view, layer] };
        let root = root?;
        // A layer of our own above the view's (whose contents AppKit owns),
        // with the origin at the top left as the frames have it.
        let layer = CALayer::new();
        root.addSublayer(&layer);
        layer.setAnchorPoint(CGPoint::new(0.0, 0.0));
        layer.setGeometryFlipped(true);
        // SAFETY: a constant `CALayerContentsGravity` exported by QuartzCore.
        layer.setContentsGravity(unsafe { kCAGravityTopLeft });
        layer.setOpaque(true);
        // Videos show through holes in the page: their layers are below it.
        // The root's sublayer geometry already runs from the top left (the
        // view is flipped), so the video layers are placed as the frames
        // have them; only each frame's contents are flipped, as the page's
        // are.
        let videos = CALayer::new();
        root.insertSublayer_below(&videos, Some(&layer));
        videos.setAnchorPoint(CGPoint::new(0.0, 0.0));
        Some(Self { root, layer, videos, video_layers: std::collections::HashMap::new(), surfaces: Vec::new(), size: (0, 0), shown: None })
    }

    /// Shows a frame: `pixels` is `width`×`height` premultiplied RGBA
    /// (opaque but where videos show through), and
    /// `damage` what differs from the frame before it (`None`: all).
    /// Returns whether it was shown.
    pub fn present(&mut self, pixels: &[u8], width: u32, height: u32, damage: Option<&[Rect]>) -> bool {
        if pixels.len() < width as usize * height as usize * 4 {
            return false;
        }
        let Some(at) = self.slot(width, height, damage) else { return false };
        let surface = &mut self.surfaces[at];
        let whole = [[0, 0, width, height]];
        let rects: &[Rect] = surface.stale.as_deref().unwrap_or(&whole);
        if !copy(&surface.io, pixels, width, height, rects) {
            return false;
        }
        surface.stale = Some(Vec::new());
        self.show(at);
        true
    }

    /// Shows the frame the GPU keeps (ADR-0036), `damage` what changed
    /// since the frame before (`None`: all): `draw` copies what the
    /// surface it is given lacks (`None`: all of it) into its target and
    /// returns the videos to show through it, whose layers are set before
    /// the frame is shown. Returns whether it was shown.
    pub fn present_gpu(
        &mut self,
        gpu: &mut chrominos_gpu::GpuRaster,
        width: u32,
        height: u32,
        damage: Option<&[Rect]>,
        draw: impl FnOnce(&mut chrominos_gpu::GpuRaster, &chrominos_gpu::SurfaceTarget, Option<&[Rect]>) -> Vec<Video>,
    ) -> bool {
        let Some(at) = self.slot(width, height, damage) else { return false };
        let surface = &mut self.surfaces[at];
        if surface.gpu.is_none() {
            surface.gpu = gpu.iosurface_target(&surface.io);
        }
        let Some(target) = &surface.gpu else { return false };
        let videos = draw(gpu, target, surface.stale.as_deref());
        surface.stale = Some(Vec::new());
        self.set_videos(&videos);
        self.show(at);
        true
    }

    /// A surface to write a `width`×`height` frame into, with `damage`
    /// (`None`: all) recorded against the others.
    fn slot(&mut self, width: u32, height: u32, damage: Option<&[Rect]>) -> Option<usize> {
        if width == 0 || height == 0 {
            return None;
        }
        if self.size != (width, height) {
            self.surfaces.clear();
            self.shown = None;
            self.size = (width, height);
        }
        // Every surface is now this much further behind.
        for s in &mut self.surfaces {
            match (&mut s.stale, damage) {
                (Some(list), Some(new)) if list.len() + new.len() <= 32 => list.extend_from_slice(new),
                (stale, _) => *stale = None,
            }
        }
        let free = (0..self.surfaces.len()).find(|&i| Some(i) != self.shown && !self.surfaces[i].io.is_in_use());
        Some(match free {
            Some(i) => i,
            None if self.surfaces.len() < POOL => {
                let io = new_surface(width, height)?;
                self.surfaces.push(Surface { io, stale: None, gpu: None });
                self.surfaces.len() - 1
            }
            // All held by the window server: write the oldest anyway
            // rather than drop the frame.
            None => (0..self.surfaces.len()).find(|&i| Some(i) != self.shown).unwrap_or(0),
        })
    }

    /// Puts surface `at` on screen.
    fn show(&mut self, at: usize) {
        let surface = &self.surfaces[at];
        // Without a transaction that disables actions, new contents fade
        // in over a quarter of a second.
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.layer.setFrame(self.root.bounds());
        self.layer.setContentsScale(self.root.contentsScale());
        // SAFETY: an `IOSurface` is a valid value for a layer's `contents`.
        unsafe { self.layer.setContents(Some(surface_object(&surface.io))) };
        CATransaction::commit();
        // Shown now, also from a thread without a run loop to commit it
        // (the compositor thread).
        CATransaction::flush();
        self.shown = Some(at);
    }
}

impl Presenter {
    /// Shows `videos` through layers behind the page, which has left holes
    /// for them, and removes the layers of videos no longer there. A frame
    /// is shown as the decoder left it, in IOSurface memory: nothing is
    /// copied, and Core Animation scales it on the GPU (ADR-0034).
    pub fn set_videos(&mut self, videos: &[Video]) {
        let k = self.root.contentsScale().max(1.0);
        let rect = |r: [f32; 4], ox: f32, oy: f32| {
            CGRect::new(
                CGPoint::new(f64::from(r[0] - ox) / k, f64::from(r[1] - oy) / k),
                CGSize::new(f64::from(r[2]) / k, f64::from(r[3]) / k),
            )
        };
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.videos.setFrame(self.root.bounds());
        self.video_layers.retain(|id, v| {
            let keep = videos.iter().any(|x| x.id == *id);
            if !keep {
                v.clip.removeFromSuperlayer();
            }
            keep
        });
        static LOG: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("CHROMINOS_VIDEO_LOG").is_some());
        for v in videos {
            if *LOG {
                eprintln!("[video] id={} frame={:?} clip={:?} size={:?} t={} scale={k}", v.id, v.frame, v.clip, v.picture.size(), v.time);
            }
            let entry = self.video_layers.entry(v.id).or_insert_with(|| {
                let clip = CALayer::new();
                clip.setAnchorPoint(CGPoint::new(0.0, 0.0));
                clip.setMasksToBounds(true);
                let content = CALayer::new();
                content.setAnchorPoint(CGPoint::new(0.0, 0.0));
                content.setGeometryFlipped(true);
                // SAFETY: constants exported by QuartzCore.
                unsafe {
                    content.setContentsGravity(kCAGravityResize);
                    content.setMinificationFilter(kCAFilterTrilinear);
                }
                clip.addSublayer(&content);
                self.videos.addSublayer(&clip);
                VideoLayer { clip, content, time: None, held: std::collections::VecDeque::new() }
            });
            entry.clip.setFrame(rect(v.clip, 0.0, 0.0));
            entry.content.setFrame(rect(v.frame, v.clip[0], v.clip[1]));
            if entry.time != Some(v.time)
                && let Some(io) = v.picture.surface()
            {
                // SAFETY: an `IOSurface` is a valid value for a layer's
                // `contents`.
                unsafe { entry.content.setContents(Some(surface_object(&io))) };
                entry.time = Some(v.time);
                entry.held.push_back(Arc::clone(&v.picture));
                while entry.held.len() > 3 {
                    entry.held.pop_front();
                }
            }
        }
        // The page is see-through only where it left holes.
        self.layer.setOpaque(videos.is_empty());
        CATransaction::commit();
        CATransaction::flush();
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        // What is under it (softbuffer's layer) shows again.
        self.layer.removeFromSuperlayer();
        self.videos.removeFromSuperlayer();
    }
}

/// The surface as the Objective-C object it is (`IOSurfaceRef` is
/// toll-free bridged to `IOSurface`).
fn surface_object(io: &IOSurfaceRef) -> &AnyObject {
    // SAFETY: every Core Foundation object is an Objective-C object, and
    // the reference lives as long as `io`.
    unsafe { &*std::ptr::from_ref(io).cast::<AnyObject>() }
}

/// A `width`×`height` surface of 32-bit BGRA pixels.
fn new_surface(width: u32, height: u32) -> Option<CFRetained<IOSurfaceRef>> {
    let number = |n: u32| CFNumber::new_i32(i32::try_from(n).unwrap_or(i32::MAX));
    let (w, h, bytes) = (number(width), number(height), number(4));
    let format = CFNumber::new_i32(i32::from_be_bytes(*b"BGRA"));
    // SAFETY: immutable `CFString` constants exported by IOSurface.
    let keys: [&CFString; 4] = unsafe { [kIOSurfaceWidth, kIOSurfaceHeight, kIOSurfaceBytesPerElement, kIOSurfacePixelFormat] };
    let properties = CFDictionary::<CFString, CFNumber>::from_slices(&keys, &[&*w, &*h, &*bytes, &*format]);
    // SAFETY: the dictionary holds the keys IOSurface documents, with
    // number values as it expects for each.
    unsafe { IOSurfaceRef::new(properties.as_opaque()) }
}

/// Copies `rects` of the RGBA `pixels` into the BGRA surface.
fn copy(io: &IOSurfaceRef, pixels: &[u8], width: u32, height: u32, rects: &[Rect]) -> bool {
    let (width, height) = (width as usize, height as usize);
    // SAFETY: a null seed is allowed; the surface is unlocked below on
    // every path after a successful lock.
    if unsafe { io.lock(IOSurfaceLockOptions::empty(), std::ptr::null_mut()) } != 0 {
        return false;
    }
    let stride = io.bytes_per_row();
    let ok = stride >= width * 4 && io.alloc_size() >= stride * height;
    if ok {
        // SAFETY: while locked, the base address is valid for the
        // surface's allocation, which the check above found to hold
        // `height` rows of `stride` bytes; nothing else writes it (it is
        // not the surface on screen) and the slice ends before `unlock`.
        let out = unsafe { std::slice::from_raw_parts_mut(io.base_address().as_ptr().cast::<u8>(), stride * height) };
        for r in rects {
            let (x0, y0, x1, y1) = (r[0] as usize, r[1] as usize, (r[2] as usize).min(width), (r[3] as usize).min(height));
            if x0 >= x1 || y0 >= y1 {
                continue;
            }
            let rows = &mut out[y0 * stride..y1 * stride];
            let band = |first: usize, rows: &mut [u8]| {
                for (i, row) in rows.chunks_mut(stride).enumerate() {
                    let y = first + i;
                    let src = &pixels[(y * width + x0) * 4..(y * width + x1) * 4];
                    for (d, s) in row[x0 * 4..x1 * 4].as_chunks_mut::<4>().0.iter_mut().zip(src.as_chunks::<4>().0) {
                        // Premultiplied, as Core Animation reads it: the
                        // page is transparent where videos show through.
                        *d = [s[2], s[1], s[0], s[3]];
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
    }
    // SAFETY: locked above with the same options.
    unsafe { io.unlock(IOSurfaceLockOptions::empty(), std::ptr::null_mut()) };
    ok
}
