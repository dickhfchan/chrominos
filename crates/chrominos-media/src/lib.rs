//! # chrominos-media
//!
//! Media playback for `<video>` and `<audio>` (SRS FR-MEDIA-2, -3): MP4
//! files with H.264 video, decoded by the platform decoder (VideoToolbox
//! on macOS, ADR-0021; elsewhere the GPU through VA-API on
//! Linux, ADR-0082, or OpenH264, in software) and shown at the
//! playback clock's time, and AAC
//! sound, decoded in Rust and played through the default output device
//! in step with that clock.
//!
//! [`Media`] is one document's set of players, keyed by the media
//! element's node index. The engine opens players for the elements it
//! finds and paints their current frames; scripts (through the host) read
//! their state, play, pause and seek them and set their volume. Each
//! player decodes its picture on one thread, a few frames ahead of the
//! clock, and its sound on another, half a second ahead.

mod audio;
mod demux;
#[cfg(target_os = "linux")]
mod dmabuf;
#[cfg(not(target_os = "macos"))]
mod h264;
mod mse;
mod output;
#[cfg(not(target_os = "macos"))]
mod soft264;
mod source;
#[cfg(vaapi)]
mod gpu_process;
#[cfg(vaapi)]
mod vaapi;
#[cfg(target_os = "macos")]
mod videotoolbox;

#[cfg(target_os = "linux")]
pub use dmabuf::{DmaBuf, Plane};
#[cfg(target_os = "macos")]
use videotoolbox as h264;

/// Whether AV1 video decodes here: in hardware, on Apple M3 and later
/// (ADR-0039). Sites are offered AV1 only then, as Chrome does on macOS.
#[must_use]
pub fn av1_supported() -> bool {
    #[cfg(target_os = "macos")]
    return videotoolbox::av1_supported();
    #[cfg(not(target_os = "macos"))]
    false
}

/// Decodes videos opened from here on with the GPU of this render node
/// (`/dev/dri/renderD…`), where it takes them, for a window that shows
/// [`Frame::dmabuf`]. Without this call, in a build without libavcodec or
/// with `CHROMINOS_HWVIDEO=0` the CPU decodes.
#[cfg(target_os = "linux")]
pub fn use_gpu(node: &std::path::Path) {
    #[cfg(vaapi)]
    if std::env::var("CHROMINOS_HWVIDEO").is_ok_and(|v| v == "0") {
        gpu_process::stop();
    } else {
        gpu_process::use_node(node);
    }
    #[cfg(not(vaapi))]
    let _ = node;
}

/// The argument a program that calls [`use_gpu`] is started again with, to
/// decode: its `main` then calls [`decoder_process`].
#[cfg(target_os = "linux")]
pub const DECODER_ARGUMENT: &str = "--video-decoder";

/// Decodes for the process that started this one, until it ends.
#[cfg(target_os = "linux")]
pub fn decoder_process() {
    #[cfg(vaapi)]
    gpu_process::serve();
}

/// Decodes videos opened from here on with the CPU: the window cannot
/// show what the GPU decodes.
#[cfg(target_os = "linux")]
pub fn stop_gpu() {
    #[cfg(vaapi)]
    gpu_process::stop();
}

use chrominos_gfx::Bitmap;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use url::Url;

/// Frames decoded ahead of the clock.
const AHEAD: usize = 6;

/// One decoded picture. On macOS it stays in the decoder's IOSurface
/// memory, which the window shows through a layer without copying it
/// (ADR-0034); an RGBA bitmap is made from it only when something draws
/// it in software (a screenshot, a video inside an opacity or transform
/// layer), once.
pub struct Frame {
    #[cfg(target_os = "macos")]
    buffer: videotoolbox::PixelBuffer,
    /// On Linux, a picture the GPU decoded, in its memory (ADR-0082).
    #[cfg(vaapi)]
    gpu: Option<gpu_process::GpuPicture>,
    bitmap: std::sync::OnceLock<Option<Arc<Bitmap>>>,
}

impl Frame {
    #[cfg(target_os = "macos")]
    fn new(buffer: videotoolbox::PixelBuffer) -> Self {
        Self { buffer, bitmap: std::sync::OnceLock::new() }
    }

    /// A picture decoded in software is already a bitmap (opaque, so its
    /// premultiplied form is itself).
    #[cfg(not(target_os = "macos"))]
    fn new(buffer: h264::Buffer) -> Self {
        match buffer {
            h264::Buffer::Rgba(p) => Self {
                #[cfg(vaapi)]
                gpu: None,
                bitmap: std::sync::OnceLock::from(Bitmap::from_premultiplied(p.width, p.height, p.data).ok().map(Arc::new)),
            },
            #[cfg(vaapi)]
            h264::Buffer::Gpu(picture) => Self { gpu: Some(picture), bitmap: std::sync::OnceLock::new() },
        }
    }

    /// The picture as an RGBA bitmap, made on first use.
    #[must_use]
    pub fn bitmap(&self) -> Option<Arc<Bitmap>> {
        self.bitmap
            .get_or_init(|| {
                #[cfg(target_os = "macos")]
                {
                    let (w, h, rgba) = self.buffer.to_rgba()?;
                    Bitmap::from_premultiplied(w, h, rgba).ok().map(Arc::new)
                }
                #[cfg(vaapi)]
                if let Some(p) = &self.gpu {
                    return Bitmap::from_premultiplied(p.size.0, p.size.1, p.to_rgba()?).ok().map(Arc::new);
                }
                #[cfg(not(target_os = "macos"))]
                None
            })
            .clone()
    }

    /// Width and height in pixels.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        #[cfg(target_os = "macos")]
        return self.buffer.size();
        #[cfg(vaapi)]
        if let Some(p) = &self.gpu {
            return p.size;
        }
        #[cfg(not(target_os = "macos"))]
        self.bitmap().map_or((0, 0), |b| (b.width(), b.height()))
    }

    /// Which GPU memory holds the picture, where the GPU decoded it. The
    /// same value is the same memory for as long as the process runs. The
    /// frame must be kept alive while it is shown: the decoder reuses the
    /// memory of frames nothing holds.
    #[cfg(target_os = "linux")]
    #[must_use]
    pub fn memory(&self) -> Option<(u64, u32)> {
        #[cfg(vaapi)]
        return self.gpu.as_ref().map(|p| p.memory);
        #[cfg(not(vaapi))]
        None
    }

    /// That memory, to hand to the compositor.
    #[cfg(target_os = "linux")]
    #[must_use]
    pub fn dmabuf(&self) -> Option<&DmaBuf> {
        #[cfg(vaapi)]
        return self.gpu.as_ref().map(|p| &p.dmabuf);
        #[cfg(not(vaapi))]
        None
    }

    /// The IOSurface holding the picture, for a layer to show. The frame
    /// must be kept alive while it is shown: the decoder reuses the
    /// memory of frames it no longer holds.
    #[cfg(target_os = "macos")]
    #[must_use]
    pub fn surface(&self) -> Option<objc2_core_foundation::CFRetained<objc2_io_surface::IOSurfaceRef>> {
        self.buffer.surface()
    }
}

/// What script sees of a player (HTML §4.8.11).
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    /// `readyState`: 0 nothing, 1 metadata, 2 the current frame, 4 enough
    /// to play through (the whole file is here).
    pub ready_state: u8,
    /// `currentTime`, seconds.
    pub time: f64,
    /// `duration`, seconds (NaN before the metadata).
    pub duration: f64,
    /// `videoWidth`.
    pub width: u32,
    /// `videoHeight`.
    pub height: u32,
    /// `paused`.
    pub paused: bool,
    /// `ended`.
    pub ended: bool,
    /// `seeking`: the frame for a new position is not decoded yet.
    pub seeking: bool,
    /// Why the resource failed (fetch, format or decoder), if it did.
    pub error: Option<String>,
    /// Frames decoded so far (`getVideoPlaybackQuality().totalVideoFrames`;
    /// none are dropped: they are decoded ahead and shown as they come).
    pub frames: u64,
}

/// What changed since [`Media::take_changes`] was last called.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// A player's shown frame changed: paint again.
    pub repaint: bool,
    /// A player's video size became known: lay out again.
    pub relayout: bool,
    /// A player shown through a layer has a new frame: update the layer,
    /// without repainting the page.
    pub frames: bool,
}

#[derive(Default)]
struct State {
    /// The file has a video track (else it is sound only).
    has_video: bool,
    width: u32,
    height: u32,
    duration: Option<f64>,
    error: Option<String>,
    /// Decoded frames by presentation time (µs).
    frames: BTreeMap<i64, Arc<Frame>>,
    /// How many frames have been decoded (`totalVideoFrames`).
    decoded: u64,
    /// Every sample has been decoded.
    eof: bool,
    /// Every frame presented before this time (µs) has been decoded:
    /// samples still to decode all present later. B-frames arrive out of
    /// presentation order, so a decoded later frame does not mean the ones
    /// before it are here.
    complete_until: i64,
    /// Playback requested (`paused` is false).
    playing: bool,
    /// Media time when the clock last started or stopped.
    base: f64,
    /// When the clock started, while it runs.
    started: Option<Instant>,
    looping: bool,
    ended: bool,
    /// Bumped on each seek; the decoder restarts from the sync sample
    /// before `seek_to`.
    seek_gen: u64,
    seek_to: f64,
    stop: bool,
    /// `volume`, 0 to 1.
    volume: f32,
    /// `muted`: players start muted until script says otherwise.
    muted: bool,
    /// The file is still arriving and too little of it is here to play
    /// on: the clock waits until [`BUFFER`] seconds past the position
    /// are (ADR-0079).
    buffering: bool,
}

impl State {
    /// Whether the frame for the current position is decoded.
    fn ready(&self) -> bool {
        self.duration.is_some() && (!self.has_video || (!self.frames.is_empty() && (self.eof || self.complete_until > micros(self.time()))))
    }

    /// The media time now, without side effects.
    fn time(&self) -> f64 {
        let t = self.base + self.started.map_or(0.0, |s| s.elapsed().as_secs_f64());
        self.duration.map_or(t, |d| t.min(d))
    }

    /// Starts the clock once playback is wanted and the frame is here.
    fn run_clock(&mut self) {
        if self.playing && self.started.is_none() && self.ready() && !self.buffering {
            self.started = Some(Instant::now());
        }
    }

    /// Applies the end of the media (stop, or loop), and stalls the clock
    /// while the decoder is behind it (buffering: `paused` stays false).
    fn check_end(&mut self) {
        let Some(d) = self.duration else { return };
        if self.started.is_some() && (!self.ready() || self.buffering) && self.time() < d {
            self.base = self.time();
            self.started = None;
        }
        self.run_clock();
        if self.started.is_some() && self.time() >= d {
            if self.looping && d > 0.0 {
                self.seek(0.0);
                self.started = Some(Instant::now());
            } else {
                self.base = d;
                self.started = None;
                self.playing = false;
                self.ended = true;
            }
        }
    }

    fn seek(&mut self, t: f64) {
        let t = self.duration.map_or(t, |d| t.clamp(0.0, d)).max(0.0);
        self.base = t;
        if self.started.is_some() {
            self.started = Some(Instant::now());
        }
        self.ended = false;
        self.seek_gen += 1;
        self.seek_to = t;
        // Until the decoder restarts there, no frame is known to be right.
        self.frames.clear();
        self.eof = false;
        self.complete_until = i64::MIN;
    }

    /// The frame shown at the current time: the last one presented at or
    /// before it (the first one before playback reaches it).
    fn frame_key(&self) -> Option<i64> {
        let t = micros(self.time()).min(self.complete_until.saturating_sub(1));
        self.frames.range(..=t).next_back().or_else(|| self.frames.range(..self.complete_until).next()).map(|(k, _)| *k)
    }

    fn ready_state(&self) -> u8 {
        if self.duration.is_none() {
            0
        } else if !self.has_video {
            // Sound decodes far faster than it plays, from a file that is
            // all here.
            4
        } else if self.frame_key().is_none() || self.seeking() {
            1
        } else if self.eof || self.frames.range(micros(self.time())..).count() >= 2 {
            4
        } else {
            2
        }
    }

    /// Whether the frame for the position is still being decoded.
    fn seeking(&self) -> bool {
        self.has_video && self.seek_gen > 0 && self.complete_until <= micros(self.seek_to)
    }
}

fn micros(t: f64) -> i64 {
    #[allow(clippy::cast_possible_truncation)]
    let m = (t * 1_000_000.0).round() as i64;
    m
}

struct Player {
    url: Url,
    shared: Arc<(Mutex<State>, Condvar)>,
    /// The frame last reported painted, and the size last reported.
    shown: Option<i64>,
    sized: Option<(u32, u32)>,
    /// The buffers of a player fed by a `MediaSource` (FR-MEDIA-4).
    source: Option<Arc<Mutex<mse::Store>>>,
}

impl Player {
    /// A player for `url`; `audible` lets it open the sound output.
    fn open(url: Url, autoplay: bool, looping: bool, audible: bool) -> Self {
        let state = State { playing: autoplay, looping, volume: 1.0, muted: true, ..State::default() };
        let shared = Arc::new((Mutex::new(state), Condvar::new()));
        let worker = Arc::clone(&shared);
        let u = url.clone();
        let _ = std::thread::Builder::new().name("media-decode".into()).spawn(move || decode_loop(&u, &worker, audible, HEAD));
        Self { url, shared, shown: None, sized: None, source: None }
    }

    /// A player fed by a `MediaSource`'s buffers.
    fn open_source(autoplay: bool, audible: bool) -> Self {
        let state = State { playing: autoplay, volume: 1.0, muted: true, ..State::default() };
        let shared = Arc::new((Mutex::new(state), Condvar::new()));
        let store = Arc::new(Mutex::new(mse::Store::default()));
        {
            let (worker, source) = (Arc::clone(&shared), Arc::clone(&store));
            let _ = std::thread::Builder::new().name("media-decode".into()).spawn(move || mse::video_loop(&worker, &source));
        }
        if audible {
            let (worker, source) = (Arc::clone(&shared), Arc::clone(&store));
            let _ = std::thread::Builder::new()
                .name("media-sound".into())
                .spawn(move || mse::sound_loop(&worker, &source, output::Output::open));
        }
        Self { url: Url::parse("about:mediasource").expect("a valid URL"), shared, shown: None, sized: None, source: Some(store) }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.shared.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn wake(&self) {
        self.shared.1.notify_all();
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.lock().stop = true;
        self.wake();
    }
}

/// How many resources that nothing plays yet are fetched at once.
const PRELOADS: usize = 2;

/// Fetches under way: `(for players that play, for the others)`.
static FETCHING: Mutex<(usize, usize)> = Mutex::new((0, 0));

/// A player's turn to fetch its resource. One that plays (`play()` was
/// called, or `autoplay`) fetches at once; the others, which only show a
/// first frame and a duration, go [`PRELOADS`] at a time and not while one
/// that plays is being fetched. A page of many videos (a feed's, each
/// `preload="metadata"`) otherwise shares the connection among all of
/// them, and the one the user started waits for the rest. (The others
/// fetch only the start of their files, ADR-0079.)
struct Turn {
    playing: bool,
}

impl Turn {
    /// The turn of a player that plays, which never waits.
    fn playing() -> Self {
        FETCHING.lock().unwrap_or_else(std::sync::PoisonError::into_inner).0 += 1;
        Self { playing: true }
    }

    /// Waits for `shared`'s turn; `None` when the player was dropped first.
    fn wait(shared: &Arc<(Mutex<State>, Condvar)>) -> Option<Self> {
        let (lock, cvar) = &**shared;
        let mut s = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if s.stop {
                return None;
            }
            {
                let mut f = FETCHING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if s.playing {
                    f.0 += 1;
                    return Some(Self { playing: true });
                }
                if f.0 == 0 && f.1 < PRELOADS {
                    f.1 += 1;
                    return Some(Self { playing: false });
                }
            }
            // `play()` and the drop wake it; a freed turn is looked for.
            s = cvar.wait_timeout(s, Duration::from_millis(50)).unwrap_or_else(std::sync::PoisonError::into_inner).0;
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut f = FETCHING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.playing { f.0 -= 1 } else { f.1 -= 1 }
    }
}

/// How much of a resource is fetched for a player that does not play yet:
/// enough, for most files, to tell its size and duration and show its
/// first frame (HTML §4.8.11.5: `preload="metadata"`, and what Chrome
/// fetches for `auto` too until playback is near).
const HEAD: usize = 256 * 1024;

/// Seconds of a file still arriving that must be here, past the position,
/// before the clock starts, or starts again after it ran out of data.
/// Without it a file that arrives slower than it plays shows a frame at a
/// time as each arrives. (Chrome likewise waits for a few seconds of data
/// after an underflow.)
const BUFFER: f64 = 3.0;

/// Fetches `url` into `buffer` as it arrives (ADR-0079): the first
/// [`Buffer::wanted`](source::Buffer::wanted) bytes, then, once the player
/// plays, the rest. Fetching stops between the two (the response is
/// dropped, and asked for again from where it stopped with `Range`), and
/// when the player is dropped.
fn fetch_loop(url: &Url, buffer: &Arc<source::Buffer>, shared: &Arc<(Mutex<State>, Condvar)>) {
    let (lock, cvar) = &**shared;
    // Once it plays, all of it is fetched, also through a later pause.
    let mut all = false;
    // Whether the part wanted is here; `None` when the player was dropped.
    let enough = |all: &mut bool| {
        let s = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *all |= s.playing;
        (!s.stop).then(|| !*all && buffer.have() >= buffer.wanted())
    };
    loop {
        // Until more of it is wanted.
        loop {
            match enough(&mut all) {
                None => return buffer.finish(Err("the player was closed".into())),
                Some(false) => break,
                Some(true) => {
                    let s = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    drop(cvar.wait_timeout(s, Duration::from_millis(50)));
                }
            }
        }
        let Some(mut turn) = Turn::wait(shared) else { return buffer.finish(Err("the player was closed".into())) };
        let from = buffer.have();
        let request = chrominos_net::Request {
            method: "GET".into(),
            url: url.clone(),
            headers: vec![("Range".into(), format!("bytes={from}-"))],
            body: None,
            credentials: true,
        };
        let mut response = match chrominos_net::request_streaming(&request) {
            Ok(r) => r,
            Err(e) => return buffer.finish(Err(format!("network error: {e}"))),
        };
        let header = |name: &str| response.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.trim());
        // `Content-Range: bytes 0-99/1234`, or the whole of it.
        let total = match response.status {
            206 => header("content-range").and_then(|r| r.rsplit('/').next()?.parse::<usize>().ok()),
            200..=299 => {
                buffer.restart();
                header("content-length").and_then(|l| l.parse().ok())
            }
            status => return buffer.finish(Err(format!("HTTP {status}"))),
        };
        if let Some(total) = total {
            buffer.size(total);
        }
        loop {
            match enough(&mut all) {
                None => return buffer.finish(Err("the player was closed".into())),
                Some(true) if !buffer.all_here() => break, // the rest when it plays
                _ => {}
            }
            // What started to play no longer waits for the others.
            if all && !turn.playing {
                turn = Turn::playing();
            }
            match response.next_chunk() {
                Ok(Some(chunk)) => buffer.push(&chunk),
                Ok(None) => return buffer.finish(Ok(())),
                Err(e) => return buffer.finish(Err(format!("network error: {e}"))),
            }
        }
    }
}

/// Fetches and demuxes `url`, starts its sound (when `audible`), and
/// decodes its picture, keeping [`AHEAD`] frames past the clock, until the
/// player is dropped. A window's player asks for `head` bytes at first.
fn decode_loop(url: &Url, shared: &Arc<(Mutex<State>, Condvar)>, audible: bool, head: usize) {
    let (lock, cvar) = &**shared;
    let fail = |msg: String| {
        let mut s = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        s.error = Some(msg);
        cvar.notify_all();
    };
    let stopped = || lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner).stop;
    // A window's page fetches a resource as its player needs it (see
    // `fetch_loop`); elsewhere (a screenshot, a test) it is fetched whole.
    let buffer = if audible && matches!(url.scheme(), "http" | "https") {
        let buffer = source::Buffer::pending(head);
        let (u, b, worker) = (url.clone(), Arc::clone(&buffer), Arc::clone(shared));
        let _ = std::thread::Builder::new().name("media-fetch".into()).spawn(move || fetch_loop(&u, &b, &worker));
        buffer
    } else {
        match chrominos_net::fetch(url) {
            Ok(r) if (200..300).contains(&r.status) || r.status == 0 => source::Buffer::whole(r.body),
            Ok(r) => return fail(format!("HTTP {}", r.status)),
            Err(e) => return fail(format!("network error: {e}")),
        }
    };
    // The tracks open once the file's header is here: with what was
    // asked for at first, or with more (a long file's header, or one at
    // the file's end).
    let (video, sound) = loop {
        let (have, complete) = (buffer.have(), buffer.complete());
        let opened = demux::Track::open(&buffer).and_then(|video| {
            // A damaged sound track leaves the picture playing.
            match audio::AudioTrack::open_in(&buffer) {
                Ok(sound) => Ok((video, sound)),
                Err(e) if video.is_some() && complete => {
                    eprintln!("[media] {url}: no sound: {e}");
                    Ok((video, None))
                }
                Err(e) => Err(e),
            }
        });
        match opened {
            Ok(tracks) => break tracks,
            Err(e) if complete => return fail(buffer.failed().unwrap_or(e)),
            Err(_) => {
                let more = (have * 2).max(have + head);
                buffer.want(more);
                while !buffer.wait_for(more, Duration::from_millis(50)) {
                    if stopped() {
                        return;
                    }
                }
            }
        }
    };
    let sound_duration = sound.as_ref().map(|t| t.duration);
    let Some(mut track) = video else {
        let Some(sound) = sound else { return fail("no H.264 or AAC track".into()) };
        {
            let mut s = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            s.duration = Some(sound.duration);
            s.run_clock();
            cvar.notify_all();
        }
        if audible {
            sound_loop(sound, shared, output::Output::open);
        }
        return;
    };
    let mut decoder = match h264::Decoder::new(&track.sps, &track.pps, track.nal_length_size, track.timescale) {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    {
        {
            let mut s = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            s.has_video = true;
            // The longer track sets the duration, as in Chrome.
            (s.width, s.height, s.duration) =
                (track.width, track.height, Some(sound_duration.map_or(track.duration, |d| d.max(track.duration))));
            cvar.notify_all();
        }
        if audible && let Some(sound) = sound {
            let shared = Arc::clone(shared);
            let _ = std::thread::Builder::new().name("media-sound".into()).spawn(move || sound_loop(sound, &shared, output::Output::open));
        }
        let mut generation = u64::MAX;
        let mut next = 0usize;
        lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner).buffering = track.pending();
        loop {
            let (index, data, now) = {
                let mut s = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                loop {
                    if s.stop {
                        return;
                    }
                    // Before the seek check: reaching the end of a looping
                    // video seeks back to the start.
                    s.check_end();
                    if s.seek_gen != generation {
                        generation = s.seek_gen;
                        // OpenH264 holds pictures back for reordering:
                        // those of the old position must not come out.
                        #[cfg(not(target_os = "macos"))]
                        if let Err(e) = decoder.reset() {
                            s.error = Some(e);
                            cvar.notify_all();
                            return;
                        }
                        next = track.sync_before(s.seek_to);
                        s.frames.clear();
                        s.eof = false;
                        s.complete_until = i64::MIN;
                    }
                    // A file still arriving: the clock runs only with
                    // some seconds of it in hand.
                    if !track.pending() {
                        s.buffering = false;
                    } else if s.buffering {
                        s.buffering = track.data(track.through(s.time() + BUFFER)).is_none();
                    }
                    let now = micros(s.time());
                    // Drop frames before the one on screen.
                    if let Some(shown) = s.frames.range(..=now).next_back().map(|(k, _)| *k) {
                        s.frames.retain(|k, _| *k >= shown);
                    }
                    if !s.eof && next < track.samples.len() && s.frames.range(now..).count() < AHEAD {
                        let data = track.data(next);
                        if data.is_some() || !track.pending() {
                            break (next, data, now);
                        }
                        // The sample has not arrived. The clock waits for
                        // it (`check_end`), and a player with no frame to
                        // show asks for more of the file.
                        s.buffering = true;
                        if !s.ready() && buffer.have() >= buffer.wanted() {
                            buffer.want(buffer.have() + head);
                        }
                    }
                    s = cvar.wait_timeout(s, Duration::from_millis(15)).unwrap_or_else(std::sync::PoisonError::into_inner).0;
                }
            };
            next += 1;
            let sample = track.samples[index].clone();
            // A frame that ends before the position (decoded from the sync
            // sample before a seek's target) is dropped at once: decode it
            // for its references only.
            let show = micros(track.seconds(sample.pts + sample.duration)) > now;
            let decoded = data.and_then(|d| decoder.decode(&d, sample.dts, sample.pts, sample.duration, show).ok());
            #[cfg_attr(target_os = "macos", allow(unused_mut))]
            let mut pictures: Vec<_> = decoded.into_iter().flatten().collect();
            // The last sample: the pictures still held for reordering.
            #[cfg(not(target_os = "macos"))]
            if next >= track.samples.len() {
                pictures.extend(decoder.flush());
            }
            let mut s = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if s.seek_gen != generation {
                continue; // a seek started meanwhile: this frame is stale
            }
            for p in pictures {
                let key = micros(track.seconds(p.pts));
                s.frames.insert(key, Arc::new(Frame::new(p.buffer)));
                s.decoded += 1;
            }
            // B-frames reorder within a few pictures: the earliest of the
            // next samples bounds what is still to come, and of the
            // pictures the decoder still holds.
            s.complete_until = track.samples[next.min(track.samples.len())..]
                .iter()
                .take(32)
                .map(|x| micros(track.seconds(x.pts)))
                .min()
                .unwrap_or(i64::MAX);
            #[cfg(not(target_os = "macos"))]
            if let Some(held) = decoder.earliest_held() {
                s.complete_until = s.complete_until.min(micros(track.seconds(held)));
            }
            if next >= track.samples.len() {
                s.eof = true;
            }
            s.run_clock();
            cvar.notify_all();
        }
    }
}

/// Sound ahead of the clock, in seconds.
const SOUND_AHEAD: f64 = 0.5;

/// Decodes `track` into the sound output's queue, [`SOUND_AHEAD`] of the
/// clock, and tells the queue the clock and volume, until the player is
/// dropped. The output (from `open`) opens the first time there is
/// something to hear.
fn sound_loop(mut track: audio::AudioTrack, shared: &Arc<(Mutex<State>, Condvar)>, open: impl Fn() -> Result<output::Output, String>) {
    let (lock, cvar) = &**shared;
    let mut out: Option<(output::Output, audio::Resampler)> = None;
    let mut failed = false;
    let mut generation = u64::MAX;
    let mut next = 0usize;
    loop {
        let (clock, gain, seek_gen, now) = {
            let mut s = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if s.stop {
                return;
            }
            s.check_end();
            (s.started.map(|t| (s.base, t)), if s.muted { 0.0 } else { s.volume }, s.seek_gen, s.time())
        };
        if out.is_none() && !failed && clock.is_some() && gain > 0.0 {
            match open() {
                Ok(o) => {
                    let r = audio::Resampler::new(track.rate, track.channels, o.rate, o.channels);
                    out = Some((o, r));
                    generation = u64::MAX; // start decoding at the clock
                }
                Err(e) => {
                    eprintln!("[media] {e}");
                    failed = true;
                }
            }
        }
        if let Some((o, resampler)) = &mut out {
            let restart = seek_gen != generation;
            {
                let mut q = o.queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                (q.clock, q.gain) = (clock, gain);
                if restart {
                    q.clear();
                }
            }
            if restart {
                generation = seek_gen;
                track.reset();
                resampler.reset();
                next = track.packet_before(now);
            }
            // Decode outside the queue's lock: the device reads it.
            while next < track.len() && o.queue.lock().is_ok_and(|q| q.samples.is_empty() || q.end() < now + SOUND_AHEAD) {
                let decoded = track.decode(next);
                if decoded.is_none() && track.pending() {
                    break; // the packet has not arrived yet
                }
                next += 1;
                let Some((time, pcm)) = decoded else { continue };
                let mut q = o.queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if q.samples.is_empty() {
                    q.start = time;
                }
                resampler.push(&pcm, &mut q.samples);
            }
        }
        let s = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        drop(cvar.wait_timeout(s, Duration::from_millis(20)));
    }
}

/// One document's media players, shared by the engine and its scripts.
#[derive(Clone, Default)]
pub struct Media {
    inner: Arc<Mutex<Registry>>,
}

impl std::fmt::Debug for Media {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Media").field("players", &self.registry().players.len()).finish()
    }
}

#[derive(Default)]
struct Registry {
    players: HashMap<usize, Player>,
    /// Players script opened, which [`Media::retain`] keeps.
    pinned: std::collections::HashSet<usize>,
    /// Opening a player waits for its first frame (page loads that end in
    /// a screenshot), up to a limit.
    blocking: bool,
    /// Opens nothing (a load's preview paint).
    inert: bool,
    /// Players shown through layers ([`Media::set_layered`]).
    layered: std::collections::HashSet<usize>,
}

impl Media {
    /// A new set. With `blocking`, [`Media::open`] waits until the first
    /// frame is decoded or the resource fails, as a screenshot of a loaded
    /// page should show it.
    #[must_use]
    pub fn new(blocking: bool) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Registry {
                players: HashMap::new(),
                pinned: std::collections::HashSet::new(),
                blocking,
                inert: false,
                layered: std::collections::HashSet::new(),
            })),
        }
    }

    /// A set that opens no players: videos stay empty boxes. For the paint
    /// shown while a page's scripts still run.
    #[must_use]
    pub fn inert() -> Self {
        let m = Self::new(false);
        m.registry().inert = true;
        m
    }

    fn registry(&self) -> MutexGuard<'_, Registry> {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Makes `key` play `url` (resource selection), keeping its player if
    /// it already plays that URL. `autoplay` starts playback once enough is
    /// decoded; `looping` restarts at the end. The first frame shows before
    /// playback, as Chrome paints it once decoded. In a blocking set this
    /// waits for that frame (also when script opened the player first).
    pub fn open(&self, key: usize, url: &Url, autoplay: bool, looping: bool) {
        let mut r = self.registry();
        // A `blob:` URL names a `MediaSource`, which script attaches
        // ([`Media::open_source`]): nothing to fetch.
        if r.inert || url.scheme() == "blob" {
            return;
        }
        let shared = match r.players.get(&key) {
            Some(p) if p.url == *url => {
                p.lock().looping = looping;
                Arc::clone(&p.shared)
            }
            _ => {
                let player = Player::open(url.clone(), autoplay, looping, !r.blocking);
                let shared = Arc::clone(&player.shared);
                r.players.insert(key, player);
                shared
            }
        };
        let blocking = r.blocking;
        drop(r);
        if blocking {
            let (lock, cvar) = &*shared;
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut s = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            while !s.ready() && s.error.is_none() && Instant::now() < deadline {
                s = cvar.wait_timeout(s, Duration::from_millis(20)).unwrap_or_else(std::sync::PoisonError::into_inner).0;
            }
        }
    }

    /// Drops `key`'s player (the element loads something else).
    pub fn close(&self, key: usize) {
        let mut r = self.registry();
        r.players.remove(&key);
        r.pinned.remove(&key);
    }

    /// Gives `key` a player fed by a `MediaSource` (MSE §2.4.1, attaching
    /// to a media element), replacing any other.
    pub fn open_source(&self, key: usize, autoplay: bool) {
        let mut r = self.registry();
        if r.inert {
            return;
        }
        let audible = !r.blocking;
        r.players.insert(key, Player::open_source(autoplay, audible));
    }

    fn source<T>(&self, key: usize, f: impl FnOnce(&mut mse::Store, i64) -> T) -> Option<T> {
        let r = self.registry();
        let p = r.players.get(&key)?;
        let now = micros(p.lock().time());
        let out = f(&mut p.source.as_ref()?.lock().unwrap_or_else(std::sync::PoisonError::into_inner), now);
        p.wake();
        Some(out)
    }

    /// `addSourceBuffer()`: a buffer for a video or an audio track; its
    /// index.
    pub fn source_add_buffer(&self, key: usize, video: bool) -> Option<usize> {
        self.source(key, |s, _| {
            let mut b = mse::Buffer::default();
            b.video = video;
            s.buffers.push(b);
            s.buffers.len() - 1
        })
    }

    /// `appendBuffer()`: parses `bytes` into `buffer`'s coded frames,
    /// `offset` seconds later than the stream says (`timestampOffset`).
    ///
    /// # Errors
    /// The bytes are not the ISO BMFF stream of a track the buffer plays
    /// (the append error algorithm follows).
    pub fn source_append(&self, key: usize, buffer: usize, bytes: &[u8], offset: f64) -> Result<(), String> {
        self.source(key, |s, now| {
            s.ended = false;
            s.buffers.get_mut(buffer).ok_or("no such buffer")?.append(bytes, micros(offset), now)
        })
        .unwrap_or_else(|| Err("no media source".into()))
    }

    /// `SourceBuffer.remove(start, end)`, seconds.
    pub fn source_remove(&self, key: usize, buffer: usize, start: f64, end: f64) {
        self.source(key, |s, _| {
            if let Some(b) = s.buffers.get_mut(buffer) {
                b.remove(micros(start), if end.is_finite() { micros(end) } else { i64::MAX });
            }
        });
    }

    /// `SourceBuffer.buffered`, or with no buffer named
    /// `HTMLMediaElement.buffered`: ranges in seconds.
    #[must_use]
    pub fn source_ranges(&self, key: usize, buffer: Option<usize>) -> Vec<(f64, f64)> {
        self.source(key, |s, _| match buffer {
            Some(b) => s.buffers.get(b).map(mse::Buffer::ranges).unwrap_or_default(),
            None => s.ranges(),
        })
        .unwrap_or_default()
    }

    /// `MediaSource.duration = d`, and `endOfStream()` with `ended`.
    pub fn source_state(&self, key: usize, duration: Option<f64>, ended: bool) {
        self.source(key, |s, _| {
            if duration.is_some() {
                s.duration = duration;
            }
            s.ended = ended;
        });
    }

    /// Drops the players of elements not in `keep`, except those script
    /// opened ([`Media::pin`]).
    pub fn retain(&self, keep: &std::collections::HashSet<usize>) {
        let mut r = self.registry();
        let pinned = std::mem::take(&mut r.pinned);
        r.players.retain(|k, _| keep.contains(k) || pinned.contains(k));
        r.pinned = pinned;
    }

    /// Keeps `key`'s player while the document lives, in or out of the
    /// tree: script opened it.
    pub fn pin(&self, key: usize) {
        self.registry().pinned.insert(key);
    }

    /// Whether `key` has a player.
    #[must_use]
    pub fn has(&self, key: usize) -> bool {
        self.registry().players.contains_key(&key)
    }

    fn with<T>(&self, key: usize, f: impl FnOnce(&mut State) -> T) -> Option<T> {
        let r = self.registry();
        let p = r.players.get(&key)?;
        let out = {
            let mut s = p.lock();
            s.check_end();
            f(&mut s)
        };
        p.wake();
        Some(out)
    }

    /// Starts (or resumes) playback; from the start if it had ended.
    pub fn play(&self, key: usize) {
        self.with(key, |s| {
            if s.ended {
                s.seek(0.0);
            }
            s.playing = true;
            s.run_clock();
        });
    }

    /// Pauses playback at the current time.
    pub fn pause(&self, key: usize) {
        self.with(key, |s| {
            s.base = s.time();
            s.started = None;
            s.playing = false;
        });
    }

    /// Moves the playback position to `t` seconds. A blocking set (page
    /// loads that end in a screenshot) waits for the frame there.
    pub fn seek(&self, key: usize, t: f64) {
        let moved = self.with(key, |s| {
            let moved = (t - s.time()).abs() > 1e-9;
            s.seek(t);
            moved
        });
        if moved == Some(true) && self.registry().blocking {
            let deadline = Instant::now() + Duration::from_secs(10);
            while self.status(key).is_some_and(|s| s.seeking && s.error.is_none()) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// Sets the volume (0 to 1) and whether the sound is muted.
    pub fn set_volume(&self, key: usize, volume: f64, muted: bool) {
        #[allow(clippy::cast_possible_truncation)]
        let volume = volume.clamp(0.0, 1.0) as f32;
        self.with(key, |s| (s.volume, s.muted) = (volume, muted));
    }

    /// Sets whether playback loops.
    pub fn set_loop(&self, key: usize, looping: bool) {
        self.with(key, |s| s.looping = looping);
    }

    /// The player's state, for script.
    #[must_use]
    pub fn status(&self, key: usize) -> Option<Status> {
        self.with(key, |s| Status {
            ready_state: s.ready_state(),
            time: s.time(),
            duration: s.duration.unwrap_or(f64::NAN),
            width: s.width,
            height: s.height,
            paused: !s.playing,
            ended: s.ended,
            seeking: s.seeking(),
            error: s.error.clone(),
            frames: s.decoded,
        })
    }

    /// The video's size in pixels, once known.
    #[must_use]
    pub fn size(&self, key: usize) -> Option<(u32, u32)> {
        self.with(key, |s| s.duration.map(|_| (s.width, s.height))).flatten()
    }

    /// The frame to show now.
    #[must_use]
    pub fn frame(&self, key: usize) -> Option<Arc<Bitmap>> {
        self.video_frame(key)?.1.bitmap()
    }

    /// The frame shown now and its presentation time (µs), which changes
    /// when the next one is due.
    #[must_use]
    pub fn video_frame(&self, key: usize) -> Option<(i64, Arc<Frame>)> {
        self.with(key, |s| s.frame_key().and_then(|k| s.frames.get(&k).map(|f| (k, Arc::clone(f))))).flatten()
    }

    /// The players whose frames the window shows through layers of their
    /// own (ADR-0034): a new frame of theirs needs no repaint, so
    /// [`Media::take_changes`] reports it as [`Changes::frames`] instead.
    pub fn set_layered(&self, keys: &[usize]) {
        let mut r = self.registry();
        r.layered.clear();
        r.layered.extend(keys.iter().copied());
    }

    /// What changed since the last call: a new frame to paint, a size to
    /// lay out.
    pub fn take_changes(&self) -> Changes {
        let mut r = self.registry();
        let mut c = Changes::default();
        let layered = std::mem::take(&mut r.layered);
        for (key, p) in &mut r.players {
            let (frame, sized) = {
                let mut s = p.lock();
                s.check_end();
                (s.frame_key(), s.duration.map(|_| (s.width, s.height)))
            };
            if frame != p.shown {
                // A layer's player repaints only to appear or disappear.
                if layered.contains(key) && frame.is_some() && p.shown.is_some() {
                    c.frames = true;
                } else {
                    c.repaint = true;
                }
                p.shown = frame;
            }
            // Also when a source's next segments are of another size.
            if sized.is_some() && sized != p.sized {
                p.sized = sized;
                c.relayout = true;
            }
        }
        r.layered = layered;
        c
    }

    /// When the players next need the engine: soon while one plays or is
    /// still loading. `None` when all are idle.
    #[must_use]
    pub fn next_wake(&self) -> Option<Instant> {
        let r = self.registry();
        let busy = r.players.values().any(|p| {
            let s = p.lock();
            // A source's player waits on script for its data: nothing to
            // poll for until it plays or its first frame is due.
            if p.source.is_some() {
                return s.started.is_some() || (s.duration.is_some() && p.shown != s.frame_key());
            }
            s.started.is_some() || (s.error.is_none() && (!s.ready() || s.seeking()))
        });
        busy.then(|| Instant::now() + Duration::from_millis(16))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What plays is fetched first: players that only preload go
    /// `PRELOADS` at a time, one that plays does not wait for them, and
    /// they do not start while it is being fetched.
    #[test]
    fn a_playing_player_fetches_before_those_that_preload() {
        let player = |playing: bool| Arc::new((Mutex::new(State { playing, ..State::default() }), Condvar::new()));
        let waits = |p: &Arc<(Mutex<State>, Condvar)>| {
            let (p, (tx, rx)) = (Arc::clone(p), std::sync::mpsc::channel());
            std::thread::spawn(move || {
                let _ = tx.send(Turn::wait(&p).is_some());
            });
            rx
        };
        let held: Vec<Turn> = (0..PRELOADS).map(|_| Turn::wait(&player(false)).expect("a turn")).collect();
        // The preload turns are taken: another preloading player waits.
        let third = player(false);
        let rx = waits(&third);
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err(), "a third preload waits");
        // One that plays goes at once.
        let playing = Turn::wait(&player(true)).expect("a turn");
        // A freed preload turn is not taken while that fetch is under way.
        drop(held);
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err(), "preloads wait for the playing fetch");
        drop(playing);
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(true), "then the preload goes");
        // `play()` on a waiting player lets it through; a dropped one stops waiting.
        let _all: Vec<Turn> = (0..PRELOADS).map(|_| Turn::wait(&player(false)).expect("a turn")).collect();
        let (started, dropped) = (player(false), player(false));
        let (rx_started, rx_dropped) = (waits(&started), waits(&dropped));
        started.0.lock().unwrap().playing = true;
        started.1.notify_all();
        assert_eq!(rx_started.recv_timeout(Duration::from_secs(5)), Ok(true));
        dropped.0.lock().unwrap().stop = true;
        dropped.1.notify_all();
        assert_eq!(rx_dropped.recv_timeout(Duration::from_secs(5)), Ok(false));
    }

    /// ADR-0079: a window's player fetches the start of its file, which
    /// gives its duration and first frame, and the rest only once it
    /// plays, asking from where it stopped; a closed player stops
    /// fetching. The server sends 1 KB every 50 ms, so how far into the
    /// file it got tells when the player stopped reading. (The fixture's
    /// first pictures are 12 KB into its 15 KB, after all of its sound.)
    #[test]
    fn a_player_fetches_the_start_and_the_rest_when_it_plays() {
        use std::io::{Read as _, Write as _};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets/frames-320x240-high-aac.faststart.mp4");
        let file = Arc::new(std::fs::read(path).unwrap());
        let (reached, ranges) = (Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(Vec::new())));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        {
            let (file, reached, ranges) = (Arc::clone(&file), Arc::clone(&reached), Arc::clone(&ranges));
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let (Ok(mut stream), file, reached, ranges) = (stream, Arc::clone(&file), Arc::clone(&reached), Arc::clone(&ranges)) else {
                        continue;
                    };
                    std::thread::spawn(move || {
                        let mut request = Vec::new();
                        let mut byte = [0u8; 1];
                        while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n == 1) {
                            request.push(byte[0]);
                        }
                        let request = String::from_utf8_lossy(&request).to_ascii_lowercase();
                        let from: usize = request
                            .lines()
                            .find_map(|l| l.strip_prefix("range: bytes="))
                            .and_then(|r| r.trim().trim_end_matches('-').parse().ok())
                            .unwrap_or(0);
                        ranges.lock().unwrap().push(from);
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{}\r\nConnection: close\r\n\r\n",
                            file.len() - from,
                            file.len() - 1,
                            file.len()
                        );
                        if stream.write_all(head.as_bytes()).is_err() {
                            return;
                        }
                        let mut at = from;
                        for piece in file[from..].chunks(1024) {
                            if stream.write_all(piece).and_then(|()| stream.flush()).is_err() {
                                return;
                            }
                            at += piece.len();
                            reached.fetch_max(at, Ordering::SeqCst);
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    });
                }
            });
        }
        let open = |name: &str| {
            let shared = Arc::new((Mutex::new(State { volume: 1.0, muted: true, ..State::default() }), Condvar::new()));
            let (url, worker) = (Url::parse(&format!("http://127.0.0.1:{port}/{name}.mp4")).unwrap(), Arc::clone(&shared));
            std::thread::spawn(move || decode_loop(&url, &worker, true, 4096));
            shared
        };
        let until = |what: &str, done: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !done() {
                assert!(Instant::now() < deadline, "{what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let player = open("a");
        let state = || player.0.lock().unwrap();
        until("the first frame, from the start of the file", &|| state().ready());
        {
            let s = state();
            assert_eq!((s.width, s.height, s.error.clone()), (320, 240, None));
            assert!((s.duration.unwrap() - 2.0).abs() < 0.01);
        }
        // Paused, it reads no further: the server is cut off.
        std::thread::sleep(Duration::from_millis(400));
        let before = reached.load(Ordering::SeqCst);
        assert!(before < file.len(), "all {before} bytes were sent before play()");
        assert!(ranges.lock().unwrap().len() > 1, "more was asked for until the first frame was here");
        // Playing fetches the rest, from where the first response stopped,
        // and plays while it arrives.
        state().playing = true;
        player.1.notify_all();
        until("it plays to the end", &|| {
            let mut s = state();
            s.check_end();
            s.ended
        });
        assert_eq!(state().error, None);
        let asked = ranges.lock().unwrap().clone();
        assert_eq!(asked[0], 0);
        assert!(asked.len() > 1 && asked[1..].iter().all(|from| *from >= 4096), "the rest is asked for by range: {asked:?}");
        // A player closed while its file arrives stops fetching it.
        let closed = open("b");
        closed.0.lock().unwrap().playing = true;
        closed.1.notify_all();
        until("its response starts", &|| closed.0.lock().unwrap().duration.is_some());
        reached.store(0, Ordering::SeqCst);
        closed.0.lock().unwrap().stop = true;
        closed.1.notify_all();
        std::thread::sleep(Duration::from_millis(500));
        let after = reached.load(Ordering::SeqCst);
        assert!(after < file.len(), "all {after} bytes were sent to a closed player");
    }

    /// A file that runs out of data mid-play holds the clock until
    /// enough of it is here again, and a paused player is not started.
    #[test]
    fn the_clock_waits_while_the_file_buffers() {
        let mut s = State { playing: true, duration: Some(10.0), ..State::default() };
        s.run_clock();
        assert!(s.started.is_some(), "sound-only and ready: it runs");
        s.buffering = true;
        s.check_end();
        assert!(s.started.is_none() && s.playing && !s.ended, "held, not paused");
        s.run_clock();
        assert!(s.started.is_none());
        s.buffering = false;
        s.check_end();
        assert!(s.started.is_some(), "it goes on once the data is here");
    }

    /// AV1 decodes in hardware on Apple M3 and later (ADR-0039).
    #[test]
    #[cfg(target_os = "macos")]
    fn av1_decodes_on_apple_m3_and_later() {
        let chip = std::process::Command::new("sysctl")
            .args(["-n", "machdep.cpu.brand_string"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        let generation: u32 = chip.trim().strip_prefix("Apple M").and_then(|r| r.chars().next()).and_then(|c| c.to_digit(10)).unwrap_or(0);
        if generation >= 3 {
            assert!(av1_supported(), "{chip}");
        }
    }

    fn clip() -> Url {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets/frames-320x240-high.mp4");
        Url::from_file_path(path.canonicalize().unwrap()).unwrap()
    }

    /// The frame number the test clip draws into its top band (8 blocks,
    /// MSB first; white is a set bit).
    fn frame_number(b: &Bitmap) -> u32 {
        let (w, h) = (b.width() as usize, b.height() as usize);
        let px = b.pixels();
        (0..8).fold(0, |n, bit| {
            let (x, y) = (bit * (w / 8) + w / 16, h / 8);
            (n << 1) | u32::from(px[(y * w + x) * 4] > 128)
        })
    }

    /// A `MediaSource`'s player (FR-MEDIA-4): nothing until the
    /// initialization segment, the first frame once its segment is
    /// appended, a stall at the end of what is buffered, the end after
    /// `endOfStream()`.
    #[test]
    fn plays_appended_segments() {
        let wait = |m: &Media, what: &str, f: &dyn Fn(&Status) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let s = m.status(1).unwrap();
                if f(&s) {
                    return s;
                }
                assert!(Instant::now() < deadline, "{what}: {s:?}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let segments = mse::tests::fragmented("frames-320x240-high.mp4", mp4::MediaType::H264, 15);
        assert_eq!(segments.len(), 5, "an initialization segment and four of 15 frames");
        let m = Media::new(true);
        m.open_source(1, false);
        let v = m.source_add_buffer(1, true).unwrap();
        assert_eq!(m.status(1).unwrap().ready_state, 0);
        m.source_state(1, Some(2.0), false);
        m.source_append(1, v, &segments[0], 0.0).unwrap();
        let s = wait(&m, "metadata", &|s| s.ready_state >= 1);
        assert_eq!((s.width, s.height, s.duration, s.paused), (320, 240, 2.0, true));
        assert!(m.source_ranges(1, None).is_empty());
        m.source_append(1, v, &segments[1], 0.0).unwrap();
        wait(&m, "the first frame", &|s| s.ready_state >= 2);
        assert_eq!(frame_number(&m.frame(1).unwrap()), 0);
        // Fifteen frames in decoding order: B-frames reach a little past
        // the half second.
        let end = match m.source_ranges(1, Some(v))[..] {
            [(start, end)] if start == 0.0 && (0.5..0.6).contains(&end) => end,
            ref other => panic!("{other:?}"),
        };
        // Playback runs to the end of what is buffered and waits there.
        m.play(1);
        let s = wait(&m, "the stall", &|s| s.time > 0.4 && s.ready_state <= 2);
        assert!(s.time <= end + 1e-6 && !s.paused && !s.ended, "{s:?}");
        std::thread::sleep(Duration::from_millis(60));
        assert!(m.status(1).unwrap().time <= end + 1e-6, "the clock waits for data");
        for seg in &segments[2..] {
            m.source_append(1, v, seg, 0.0).unwrap();
        }
        assert_eq!(m.source_ranges(1, None), [(0.0, 2.0)]);
        m.source_state(1, None, true);
        // A seek into the last segment shows its frame.
        m.seek(1, 1.6);
        wait(&m, "the seek", &|s| !s.seeking && s.ready_state >= 2);
        assert!(frame_number(&m.frame(1).unwrap()) >= 48);
        let s = wait(&m, "the end", &|s| s.ended);
        assert!((s.time - 2.0).abs() < 1e-6 && s.paused);
        // An append the buffer cannot take is an error to script.
        assert!(m.source_append(1, v, &mse::tests::fragmented("frames-320x240-high-aac.mp4", mp4::MediaType::AAC, 20)[0], 0.0).is_err());
    }

    #[test]
    fn decodes_high_profile_b_frames_in_presentation_order_and_seeks() {
        let m = Media::new(true);
        m.open(1, &clip(), false, false);
        let s = m.status(1).unwrap();
        assert_eq!((s.width, s.height, s.paused, s.error.clone()), (320, 240, true, None));
        assert!((s.duration - 2.0).abs() < 0.01, "60 frames at 30 fps: {}", s.duration);
        assert_eq!(frame_number(&m.frame(1).unwrap()), 0, "the first frame shows before playback");
        // Seeking lands on the frame presented at that time, whichever
        // order the B-frames were decoded in.
        for (t, n) in [(1.0, 30), (0.51, 15), (1.95, 58), (0.1, 3)] {
            m.seek(1, t);
            let deadline = Instant::now() + Duration::from_secs(5);
            while m.status(1).unwrap().seeking && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(frame_number(&m.frame(1).unwrap()), n, "frame at {t}s");
        }
        // Playing runs the clock; the end stops it.
        m.seek(1, 1.9);
        m.play(1);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !m.status(1).unwrap().ended && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let s = m.status(1).unwrap();
        assert!(s.ended && s.paused && (s.time - 2.0).abs() < 1e-9, "{s:?}");
        assert_eq!(frame_number(&m.frame(1).unwrap()), 59);
    }

    fn asset(name: &str) -> Url {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets").join(name);
        Url::from_file_path(path.canonicalize().unwrap()).unwrap()
    }

    #[test]
    fn video_with_sound_and_sound_only_files_play() {
        let m = Media::new(true);
        m.open(1, &asset("frames-320x240-high-aac.mp4"), false, false);
        m.open(2, &asset("tone-aac.m4a"), false, false);
        let (v, a) = (m.status(1).unwrap(), m.status(2).unwrap());
        assert_eq!((v.width, v.height, v.error.clone()), (320, 240, None));
        assert!((v.duration - 2.0).abs() < 0.01, "{}", v.duration);
        assert_eq!((a.width, a.height, a.ready_state, a.error.clone()), (0, 0, 4, None));
        assert!((a.duration - 2.0).abs() < 1e-3, "{}", a.duration);
        assert!(m.frame(2).is_none(), "no picture");
        // The sound-only player runs the clock to its end.
        m.seek(2, 1.8);
        assert!(!m.status(2).unwrap().seeking, "nothing to decode before showing");
        m.play(2);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !m.status(2).unwrap().ended && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let a = m.status(2).unwrap();
        assert!(a.ended && a.paused && (a.time - 2.0).abs() < 1e-3, "{a:?}");
    }

    /// The sound heard follows the clock: the test tone is 440 Hz before
    /// 1 s and 880 Hz after, so the pitch at each moment says which media
    /// time is playing. The test plays the device's part itself.
    #[test]
    fn sound_follows_the_clock_through_seeks_and_pauses() {
        let bytes = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets/tone-aac.m4a")).unwrap();
        let track = audio::AudioTrack::open(bytes).unwrap().unwrap();
        let state = State { duration: Some(track.duration), volume: 1.0, muted: false, ..State::default() };
        let shared = Arc::new((Mutex::new(state), Condvar::new()));
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = Arc::clone(&shared);
        std::thread::spawn(move || {
            sound_loop(track, &worker, move || {
                let o = output::Output::detached(48000, 2);
                let _ = tx.send(Arc::clone(&o.queue));
                Ok(o)
            });
        });
        let set = |f: &dyn Fn(&mut State)| {
            f(&mut shared.0.lock().unwrap());
            shared.1.notify_all();
        };
        // Play from 0.3 s.
        set(&|s| {
            s.seek(0.3);
            s.playing = true;
            s.run_clock();
        });
        let queue = rx.recv_timeout(Duration::from_secs(5)).expect("the output opens once there is sound to hear");
        // 100 ms of what the device would play now, at 48 kHz stereo.
        let listen = || {
            std::thread::sleep(Duration::from_millis(150)); // let the decoder fill the queue
            let mut buf = vec![0.0f32; 9600];
            queue.lock().unwrap().fill(&mut buf, Instant::now());
            let left: Vec<f32> = buf.iter().step_by(2).copied().collect();
            let crossings = left.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
            let peak = left.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            (crossings * 10, peak)
        };
        let (hz, peak) = listen();
        assert!((hz as i64 - 440).abs() <= 20 && peak > 0.45, "at ~0.45 s: {hz} Hz, peak {peak}");
        // Seek past 1 s: the next sound is the 880 Hz part.
        set(&|s| s.seek(1.4));
        let (hz, _) = listen();
        assert!((hz as i64 - 880).abs() <= 20, "after seeking to 1.4 s: {hz} Hz");
        // Seek back.
        set(&|s| s.seek(0.2));
        let (hz, _) = listen();
        assert!((hz as i64 - 440).abs() <= 20, "after seeking back to 0.2 s: {hz} Hz");
        // Paused: silence, and the sound waits where the clock stopped.
        set(&|s| {
            s.base = s.time();
            s.started = None;
            s.playing = false;
        });
        let (_, peak) = listen();
        assert!(peak == 0.0, "paused: {peak}");
        // Muted while playing: silence.
        set(&|s| {
            s.playing = true;
            s.run_clock();
            s.muted = true;
        });
        let (_, peak) = listen();
        assert!(peak == 0.0, "muted: {peak}");
        // Volume scales it.
        set(&|s| (s.muted, s.volume) = (false, 0.5));
        let (_, peak) = listen();
        assert!((peak - 0.25).abs() < 0.03, "half volume: {peak}");
        shared.0.lock().unwrap().stop = true;
    }

    /// Reaching the end of a looping video starts it again, every time.
    #[test]
    fn looping_videos_keep_playing() {
        let m = Media::new(true);
        m.open(1, &clip(), false, true);
        m.seek(1, 1.7);
        m.play(1);
        // Three passes over the end of the 2 s clip, at 0.3 s from its end.
        let mut last = 1.7;
        let mut wraps = 0;
        let deadline = Instant::now() + Duration::from_secs(5);
        while wraps < 3 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
            let t = m.status(1).unwrap().time;
            if t < last - 1.0 {
                wraps += 1;
                // Jump ahead to the end again, so the test stays short.
                m.seek(1, 1.8);
                last = 1.8;
            } else {
                last = t;
            }
        }
        assert_eq!(wraps, 3, "the clock wrapped each time");
        let s = m.status(1).unwrap();
        assert!(!s.ended && !s.paused && s.error.is_none(), "{s:?}");
        // The decoder is alive: a seek still decodes its frame.
        m.seek(1, 1.0);
        let deadline = Instant::now() + Duration::from_secs(5);
        while m.status(1).unwrap().seeking && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let n = frame_number(&m.frame(1).unwrap());
        assert!((30..=33).contains(&n), "frame {n} near 1 s");
    }

    #[test]
    fn a_missing_file_fails() {
        let m = Media::new(true);
        m.open(1, &Url::parse("file:///nonexistent/clip.mp4").unwrap(), false, false);
        assert!(m.status(1).unwrap().error.is_some());
    }
}
