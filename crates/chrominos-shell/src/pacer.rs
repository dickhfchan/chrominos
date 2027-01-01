//! When videos shown through layers have a frame due (ADR-0081).
//!
//! The page's thread also reports new frames, between its scripts and
//! layouts; one of 100 ms would hold the picture for three frames of a
//! video. This thread asks the players' own clock instead and wakes the
//! window, which shows the frame without the page.

use crate::app::UserEvent;
use chrominos_engine::Players;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};
use winit::event_loop::EventLoopProxy;

/// How often the clock is looked at while frames come: well within a
/// frame of a 60 Hz screen.
const PLAYING: Duration = Duration::from_millis(4);
/// And when none came for [`QUIET`] (paused, or waiting for data).
const IDLE: Duration = Duration::from_millis(50);
const QUIET: Duration = Duration::from_millis(250);

#[derive(Default)]
struct Watched {
    videos: Option<(Players, Vec<usize>)>,
    stop: bool,
}

/// The thread's handle: it ends when this is dropped.
pub struct Pacer(Arc<(Mutex<Watched>, Condvar)>);

impl Pacer {
    /// Starts the thread; it waits until there is something to watch.
    pub fn start(proxy: EventLoopProxy<UserEvent>) -> Self {
        let shared = Arc::new((Mutex::new(Watched::default()), Condvar::new()));
        let theirs = Arc::clone(&shared);
        let spawned = std::thread::Builder::new().name("video-pacer".into()).spawn(move || run(&theirs, || proxy.send_event(UserEvent::VideoFrame).is_ok()));
        if let Err(e) = spawned {
            eprintln!("video pacer thread: {e}"); // the page's thread still reports frames
        }
        Self(shared)
    }

    /// Watches these players' videos, or nothing.
    pub fn watch(&self, videos: Option<(Players, Vec<usize>)>) {
        let mut w = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        let wake = videos.is_some();
        w.videos = videos;
        drop(w);
        if wake {
            self.0.1.notify_one();
        }
    }
}

impl Drop for Pacer {
    fn drop(&mut self) {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner).stop = true;
        self.0.1.notify_one();
    }
}

/// Calls `due` whenever a watched video's frame changes, until it returns
/// false or the handle is dropped.
fn run((lock, cvar): &(Mutex<Watched>, Condvar), due: impl Fn() -> bool) {
    let mut shown: Vec<Option<i64>> = Vec::new();
    let mut last = Instant::now();
    let mut w = lock.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        if w.stop {
            return;
        }
        let Some((players, ids)) = w.videos.clone() else {
            shown.clear();
            w = cvar.wait(w).unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        drop(w);
        let now: Vec<Option<i64>> = ids.iter().map(|id| players.video_frame(*id).map(|(t, _)| t)).collect();
        if now != shown {
            shown = now;
            last = Instant::now();
            if !due() {
                return;
            }
        }
        std::thread::sleep(if last.elapsed() < QUIET { PLAYING } else { IDLE });
        w = lock.lock().unwrap_or_else(PoisonError::into_inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Frames are announced while nothing polls the page.
    #[test]
    fn frames_come_due_without_the_page() {
        let clip = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets/frames-320x240-high.mp4").canonicalize().unwrap();
        let players = Players::new(true);
        players.open(1, &chrominos_net::Url::from_file_path(&clip).unwrap(), true, true);
        let shared = Arc::new((Mutex::new(Watched { videos: Some((players, vec![1])), stop: false }), Condvar::new()));
        let count = Arc::new(AtomicUsize::new(0));
        let (s, c) = (Arc::clone(&shared), Arc::clone(&count));
        let t = std::thread::spawn(move || run(&s, || c.fetch_add(1, Ordering::Relaxed) < 10_000));
        let end = Instant::now() + Duration::from_secs(10);
        while count.load(Ordering::Relaxed) < 10 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(Pacer(shared)); // the thread ends with its handle
        t.join().unwrap();
        assert!(count.load(Ordering::Relaxed) >= 10);
    }
}
