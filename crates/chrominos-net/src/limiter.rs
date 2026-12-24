//! Per-host connection limit with priorities (SRS NFR-PERF-3): at most
//! [`PER_HOST`] requests to one host run at once, and queued requests start
//! in priority order, then first come, first served. Chrome's socket pools
//! allow 6 HTTP/1.1 connections per host and its resource scheduler
//! starts render-blocking stylesheets before scripts, fonts and images.
//! Without a limit, a page's preloads (dozens of requests to one CDN) slow
//! each other down until the stylesheets the first paint needs arrive last.
//!
//! Images, and scripts the parser does not stop for, are "delayable" as in Chrome's `ResourceScheduler`: at most
//! [`MAX_DELAYABLE`] run at once over all hosts, and only
//! [`MAX_DELAYABLE_WHILE_BLOCKING`] while stylesheets or scripts are still
//! loading or waiting. On a slow link Taobao's home page preloads about 150
//! product images at once, and its 400 KB navigation script, which the page
//! waits for, took 9 s instead of 2 s.
//!
//! That holds for HTTP/1.1 only. A host that multiplexes is told each
//! request's urgency in its `priority` header and orders the responses
//! itself, so its images are neither held back nor counted, as in Chrome.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Condvar, Mutex, OnceLock};

/// Concurrent requests per host (Chrome's `kDefaultMaxSocketsPerGroup`).
pub(crate) const PER_HOST: usize = 6;
/// Concurrent requests to a host that has answered over HTTP/2 or HTTP/3.
/// Chrome's socket-pool limit is for HTTP/1.1 connections; on a
/// multiplexed connection requests are streams, bounded by the server's
/// `SETTINGS_MAX_CONCURRENT_STREAMS` (100 is the usual value, RFC 9113
/// §6.5.2 recommends at least that). Holding such a host to six starves
/// it: Facebook keeps several streaming responses open for minutes, and
/// the feed's further requests waited behind them forever.
pub(crate) const PER_MULTIPLEXED_HOST: usize = 100;
/// Images in flight over all hosts (Chrome's
/// `kDefaultMaxNumDelayableRequestsPerClient`).
pub(crate) const MAX_DELAYABLE: usize = 10;
/// Images in flight while a stylesheet or script is loading or waiting.
pub(crate) const MAX_DELAYABLE_WHILE_BLOCKING: usize = 2;

/// Request priority, most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// Documents and stylesheets: they block rendering.
    Highest,
    /// Something is waiting for this response now.
    High,
    /// Scripts and fonts found by the preload scanner.
    Medium,
    /// Images, and `async` and `defer` scripts.
    Low,
}

#[derive(Default)]
struct Host {
    active: usize,
    /// The host has answered over HTTP/2 or HTTP/3.
    multiplexed: bool,
    /// Waiting tickets: (priority, arrival order).
    queue: BTreeSet<(Priority, u64)>,
}

#[derive(Default)]
struct State {
    hosts: HashMap<String, Host>,
    next_ticket: u64,
    /// Stylesheets, documents and preloaded scripts running or queued.
    blocking: usize,
    /// Images running.
    delayable: usize,
}

const fn is_blocking(p: Priority) -> bool {
    matches!(p, Priority::Highest | Priority::Medium)
}

fn limiter() -> &'static (Mutex<State>, Condvar) {
    static L: OnceLock<(Mutex<State>, Condvar)> = OnceLock::new();
    L.get_or_init(Default::default)
}

/// A running request's slot; released on drop.
pub(crate) struct Permit {
    host: String,
    priority: Priority,
    /// Counted among the delayable requests running.
    delayable: bool,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let (lock, cvar) = limiter();
        let mut st = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if is_blocking(self.priority) {
            st.blocking -= 1;
        }
        if self.delayable {
            st.delayable -= 1;
        }
        if let Some(h) = st.hosts.get_mut(&self.host) {
            h.active -= 1;
            if h.active == 0 && h.queue.is_empty() && !h.multiplexed {
                st.hosts.remove(&self.host);
            }
        }
        cvar.notify_all();
    }
}

/// Waits for a slot to `host`.
pub(crate) fn acquire(host: &str, priority: Priority) -> Permit {
    let (lock, cvar) = limiter();
    let mut st = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let ticket = (priority, st.next_ticket);
    st.next_ticket += 1;
    st.hosts.entry(host.to_owned()).or_default().queue.insert(ticket);
    if is_blocking(priority) {
        st.blocking += 1;
    }
    loop {
        let delayable_cap = if st.blocking > 0 { MAX_DELAYABLE_WHILE_BLOCKING } else { MAX_DELAYABLE };
        let has_room = st.delayable < delayable_cap;
        let h = st.hosts.get_mut(host).expect("present while queued");
        let delayable = priority == Priority::Low && !h.multiplexed;
        let room = !delayable || has_room;
        let cap = if h.multiplexed { PER_MULTIPLEXED_HOST } else { PER_HOST };
        if room && h.active < cap && h.queue.first() == Some(&ticket) {
            h.queue.remove(&ticket);
            h.active += 1;
            if delayable {
                st.delayable += 1;
            }
            return Permit { host: host.to_owned(), priority, delayable };
        }
        st = cvar.wait(st).unwrap_or_else(std::sync::PoisonError::into_inner);
    }
}

/// Notes that `host` answered over a multiplexed protocol (HTTP/2 or
/// HTTP/3): from now on its requests are streams of one connection, not
/// connections of a pool, and are no longer held to [`PER_HOST`].
pub(crate) fn mark_multiplexed(host: &str) {
    let (lock, cvar) = limiter();
    let mut st = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let h = st.hosts.entry(host.to_owned()).or_default();
    if !h.multiplexed {
        h.multiplexed = true;
        cvar.notify_all();
    }
}

/// Whether `host` has answered over HTTP/2 or HTTP/3.
#[cfg(test)]
pub(crate) fn is_multiplexed(host: &str) -> bool {
    let (lock, _) = limiter();
    lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner).hosts.get(host).is_some_and(|h| h.multiplexed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    /// The limiter is process-wide: its tests take turns.
    static SERIAL: Mutex<()> = Mutex::new(());

    #[test]
    fn at_most_six_per_host_and_urgent_first() {
        let _turn = SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let host = "limit.test";
        // Fill the host.
        let mut held: Vec<Permit> = (0..PER_HOST).map(|_| acquire(host, Priority::Medium)).collect();
        let order = Arc::new(Mutex::new(Vec::new()));
        let spawn = |p: Priority, name: &'static str| {
            let order = Arc::clone(&order);
            std::thread::spawn(move || {
                let _permit = acquire(host, p);
                order.lock().unwrap().push(name);
                std::thread::sleep(Duration::from_millis(20));
            })
        };
        let image = spawn(Priority::Low, "image");
        std::thread::sleep(Duration::from_millis(30));
        let css = spawn(Priority::Highest, "css");
        std::thread::sleep(Duration::from_millis(30));
        assert!(order.lock().unwrap().is_empty(), "the host is full");
        // Another host is not affected (an image would be: scripts are
        // loading).
        drop(acquire("other.test", Priority::High));
        // One slot frees up: the stylesheet takes it, though the image
        // queued first.
        drop(held.pop());
        css.join().unwrap();
        drop(held);
        image.join().unwrap();
        assert_eq!(*order.lock().unwrap(), ["css", "image"]);
    }

    /// Images wait while scripts load (2 at a time over all hosts), then
    /// run 10 at a time.
    #[test]
    fn images_are_delayed_while_scripts_load() {
        let _turn = SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let script = acquire("cdn-a.limit.test", Priority::Medium);
        let images: Vec<Permit> = (0..2).map(|i| acquire(&format!("img{i}.limit.test"), Priority::Low)).collect();
        let started = Arc::new(Mutex::new(0));
        let waiting = {
            let started = Arc::clone(&started);
            std::thread::spawn(move || {
                let _p = acquire("img9.limit.test", Priority::Low);
                *started.lock().unwrap() += 1;
            })
        };
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(*started.lock().unwrap(), 0, "a third image waits for the script");
        drop(script);
        waiting.join().unwrap();
        // With nothing blocking, up to 10 run at once.
        let more: Vec<Permit> = (0..7).map(|i| acquire(&format!("more{i}.limit.test"), Priority::Low)).collect();
        assert_eq!(more.len() + images.len(), 9);
    }

    /// Images to a host that multiplexes start at once, whatever else is
    /// loading, and take no room from an HTTP/1.1 host's images.
    #[test]
    fn a_multiplexed_hosts_images_are_not_delayed() {
        let _turn = SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let host = "h2-images.limit.test";
        assert!(!is_multiplexed(host));
        mark_multiplexed(host);
        assert!(is_multiplexed(host));
        let script = acquire(host, Priority::Medium);
        let images: Vec<Permit> = (0..30).map(|_| acquire(host, Priority::Low)).collect();
        let others: Vec<Permit> = (0..2).map(|_| acquire("h1-images.limit.test", Priority::Low)).collect();
        drop((script, images, others));
        assert_eq!(limiter().0.lock().unwrap().delayable, 0);
    }

    #[test]
    fn a_multiplexed_host_runs_more_than_six_at_once() {
        let _turn = SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let host = "h2.limit.test";
        let held: Vec<Permit> = (0..PER_HOST).map(|_| acquire(host, Priority::High)).collect();
        // The seventh waits while the host is taken for HTTP/1.1 …
        let (tx, rx) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let p = acquire("h2.limit.test", Priority::High);
            tx.send(()).unwrap();
            p
        });
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err(), "a seventh request ran on an HTTP/1.1 host");
        // … and starts once the host is known to multiplex.
        mark_multiplexed(host);
        assert!(rx.recv_timeout(Duration::from_secs(2)).is_ok(), "a multiplexed host held to six");
        let more: Vec<Permit> = (0..20).map(|_| acquire(host, Priority::High)).collect();
        drop((held, more, waiter.join().unwrap()));
    }
}
