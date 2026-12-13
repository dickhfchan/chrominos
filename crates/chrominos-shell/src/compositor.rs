//! The compositor thread (ADR-0036, stage 3): draws and presents the
//! window's frames on the GPU apart from the main thread, as Chrome's
//! compositor thread does.
//!
//! The main thread lays out and paints, then hands each frame over as a
//! [`Commit`] (display lists shared, embedded content as a snapshot) and
//! goes back to input and scripts. This thread owns the GPU rasteriser,
//! its page tiles and the window's surfaces: it draws the newest commit
//! (older ones waiting are skipped), waits for the GPU and shows it, and
//! tells the main thread which videos it shows through layers. A scroll
//! of the viewport comes as an offset alone: the last commit is drawn
//! again there (its display list is in document coordinates; tiles move,
//! fixed and sticky content is placed for the offset), without waiting
//! for the main thread to paint.
#![allow(unsafe_code)]

use crate::app::UserEvent;
use crate::frame::{self, Commit, GpuKept};
use crate::present::{Presenter, Video};
use chrominos_engine::{VideoFrame, VideoHole};
use chrominos_gpu::GpuRaster;
use std::sync::{Arc, mpsc};
use winit::event_loop::EventLoopProxy;

/// The frames of a page's videos: id, presentation time, frame.
pub type Frames = Vec<(usize, i64, Arc<VideoFrame>)>;

enum Msg {
    Frame(Box<Commit>),
    /// New frames of the videos shown through layers: only the layers
    /// change.
    Videos(Frames),
    /// The viewport scrolled to this offset (CSS px): the last frame is
    /// drawn again there.
    Scroll(f32),
}

/// The presenter and rasteriser, moved to the compositor thread.
struct Owned(Presenter, GpuRaster);

// SAFETY: once moved, only the compositor thread uses them. The
// presenter's layers are changed in explicit Core Animation transactions,
// flushed, which Core Animation allows off the main thread; wgpu's
// device and queue may be used from any thread.
unsafe impl Send for Owned {}

/// The handle the main thread sends frames through.
pub struct Compositor {
    tx: mpsc::Sender<Msg>,
}

impl Compositor {
    /// Starts the thread with the window's presenter and a GPU rasteriser;
    /// `proxy` wakes the main thread with what it needs back.
    pub fn start(presenter: Presenter, gpu: GpuRaster, proxy: EventLoopProxy<UserEvent>) -> Self {
        let (tx, rx) = mpsc::channel();
        let owned = Owned(presenter, gpu);
        let spawned = std::thread::Builder::new().name("compositor".into()).spawn(move || {
            #[cfg(target_os = "macos")]
            // SAFETY: sets the calling thread's own class.
            unsafe {
                libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
            }
            run(&rx, owned, &proxy);
        });
        if let Err(e) = spawned {
            eprintln!("compositor thread: {e}");
        }
        Self { tx }
    }

    /// Hands a frame over.
    pub fn commit(&self, commit: Commit) {
        let _ = self.tx.send(Msg::Frame(Box::new(commit)));
    }

    /// New frames of the videos shown through layers.
    pub fn videos(&self, frames: Frames) {
        let _ = self.tx.send(Msg::Videos(frames));
    }

    /// The viewport scrolled to `scroll_y` (CSS px): the compositor draws
    /// the last frame it was handed there, without a new commit.
    pub fn scroll(&self, scroll_y: f32) {
        let _ = self.tx.send(Msg::Scroll(scroll_y));
    }
}

fn run(rx: &mpsc::Receiver<Msg>, owned: Owned, proxy: &EventLoopProxy<UserEvent>) {
    let Owned(mut presenter, mut gpu) = owned;
    let mut kept: Option<GpuKept> = None;
    let mut holes: Vec<VideoHole> = Vec::new();
    let mut frames: Frames = Vec::new();
    let mut layered: Vec<usize> = Vec::new();
    let log = std::env::var_os("CHROMINOS_LAYOUT_LOG").is_some();
    // The last frame handed over, at the scroll offset last asked for.
    let mut last: Option<Box<Commit>> = None;
    while let Ok(first) = rx.recv() {
        // All that is waiting: the newest frame, at the newest offset.
        let mut redraw = false;
        let mut take = |m: Msg| match m {
            Msg::Frame(c) => {
                frames.clone_from(&c.videos);
                last = Some(c);
                redraw = true;
            }
            Msg::Videos(v) => {
                if let Some(l) = &mut last {
                    l.videos.clone_from(&v);
                }
                frames = v;
            }
            Msg::Scroll(y) => {
                if let Some(l) = &mut last
                    && l.scroll_y != y
                {
                    l.scroll_y = y;
                    redraw = true;
                }
            }
        };
        take(first);
        while let Ok(m) = rx.try_recv() {
            take(m);
        }
        let started = std::time::Instant::now();
        if let Some(c) = last.as_deref().filter(|_| redraw) {
            let f = frame::draw_gpu(&mut gpu, &mut kept, c, true);
            holes.clone_from(&f.holes);
            let shown = presenter.present_gpu(&mut gpu, f.width, f.height, f.damage.as_deref(), |g, target, rects| {
                g.copy_into(target, rects);
                videos(&holes, &frames)
            });
            if !shown {
                eprintln!("[compositor] a frame could not be shown");
                kept = None;
            }
            if log && started.elapsed().as_millis() >= 12 {
                let rects = f.damage.as_ref().map_or_else(|| "whole".to_owned(), |d| format!("{} rects", d.len()));
                eprintln!(
                    "[paint] {} ms on the compositor thread; {}x{} px; {rects}; {:?}",
                    started.elapsed().as_millis(),
                    f.width,
                    f.height,
                    gpu.stats()
                );
            }
        } else {
            presenter.set_videos(&videos(&holes, &frames));
        }
        // The page is told which videos show through layers: their new
        // frames then need no repaint.
        let ids: Vec<usize> = holes.iter().map(|h| h.id).filter(|id| frames.iter().any(|f| f.0 == *id)).collect();
        if ids != layered {
            layered.clone_from(&ids);
            let _ = proxy.send_event(UserEvent::VideoLayers(ids));
        }
    }
}

/// The videos shown through layers: where the frame left holes, with the
/// frames to show there.
fn videos(holes: &[VideoHole], frames: &Frames) -> Vec<Video> {
    holes
        .iter()
        .filter_map(|h| {
            let (_, time, picture) = frames.iter().find(|f| f.0 == h.id)?;
            Some(Video {
                id: h.id,
                frame: [h.frame.x, h.frame.y, h.frame.w, h.frame.h],
                clip: [h.clip.x, h.clip.y, h.clip.w, h.clip.h],
                time: *time,
                picture: Arc::clone(picture),
            })
        })
        .collect()
}
