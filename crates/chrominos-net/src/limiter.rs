//! Per-host connection limit with priorities (SRS NFR-PERF-3): at most
//! [`PER_HOST`] requests to one host run at once, and queued requests start
//! in priority order, then first come, first served. Chrome's socket pools
//! allow 6 HTTP/1.1 connections per host and its resource scheduler
//! starts render-blocking stylesheets before scripts, fonts and images.
//! Without a limit, a page's preloads (dozens of requests to one CDN) slow
//! each other down until the stylesheets the first paint needs arrive last.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Condvar, Mutex, OnceLock};

/// Concurrent requests per host (Chrome's `kDefaultMaxSocketsPerGroup`).
pub(crate) const PER_HOST: usize = 6;

/// Request priority, most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// Documents and stylesheets: they block rendering.
    Highest,
    /// Something is waiting for this response now.
    High,
    /// Scripts and fonts found by the preload scanner.
    Medium,
    /// Images.
    Low,
}

#[derive(Default)]
struct Host {
    active: usize,
    /// Waiting tickets: (priority, arrival order).
    queue: BTreeSet<(Priority, u64)>,
}

#[derive(Default)]
struct State {
    hosts: HashMap<String, Host>,
    next_ticket: u64,
}

fn limiter() -> &'static (Mutex<State>, Condvar) {
    static L: OnceLock<(Mutex<State>, Condvar)> = OnceLock::new();
    L.get_or_init(Default::default)
}

/// A running request's slot; released on drop.
pub(crate) struct Permit {
    host: String,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let (lock, cvar) = limiter();
        let mut st = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(h) = st.hosts.get_mut(&self.host) {
            h.active -= 1;
            if h.active == 0 && h.queue.is_empty() {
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
    loop {
        let h = st.hosts.get_mut(host).expect("present while queued");
        if h.active < PER_HOST && h.queue.first() == Some(&ticket) {
            h.queue.remove(&ticket);
            h.active += 1;
            return Permit { host: host.to_owned() };
        }
        st = cvar.wait(st).unwrap_or_else(std::sync::PoisonError::into_inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn at_most_six_per_host_and_urgent_first() {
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
        // Another host is not affected.
        drop(acquire("other.test", Priority::Low));
        // One slot frees up: the stylesheet takes it, though the image
        // queued first.
        drop(held.pop());
        css.join().unwrap();
        drop(held);
        image.join().unwrap();
        assert_eq!(*order.lock().unwrap(), ["css", "image"]);
    }
}
